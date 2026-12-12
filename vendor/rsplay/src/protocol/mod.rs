// SPDX-FileCopyrightText: 2026 Uncore <https://github.com/uncor3>
// SPDX-License-Identifier: GPL-3.0-or-later

pub mod handlers;
pub mod rtsp;

use std::{collections::HashMap, sync::Arc};

use bytes::{Buf, BytesMut};
use log::{debug, error, info, warn};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_util::sync::CancellationToken;

use crate::{
    config::ServerConfig,
    crypto::PairingIdentity,
    types::{AudioHandler, VideoHandler},
};

pub use handlers::ConnectionHandler;
pub use rtsp::{RtspRequest, RtspResponse};

/// Run the main RTSP/HTTP server listening for AirPlay client control connections.
pub async fn run_rtsp_server(
    listener: TcpListener,
    config: ServerConfig,
    video_handler: Arc<dyn VideoHandler>,
    audio_handler: Arc<dyn AudioHandler>,
    pairing_identity: Arc<PairingIdentity>,
    cancellation: CancellationToken,
) {
    info!(
        "AirPlay RTSP server listening on {}",
        listener.local_addr().unwrap()
    );

    loop {
        tokio::select! {
            _ = cancellation.cancelled() => {
                debug!("RTSP server listener loop cancelled");
                break;
            }
            res = listener.accept() => {
                match res {
                    Ok((stream, peer_addr)) => {
                        info!("RTSP client connected from {peer_addr}");
                        let config = config.clone();
                        let video_handler = video_handler.clone();
                        let audio_handler = audio_handler.clone();
                        let pairing_identity = pairing_identity.clone();
                        let client_cancel = cancellation.child_token();

                        tokio::spawn(async move {
                            audio_handler.on_client_connected(&peer_addr.to_string());
                            handle_client_connection(
                                stream,
                                peer_addr,
                                config,
                                video_handler,
                                audio_handler.clone(),
                                pairing_identity,
                                client_cancel,
                            ).await;
                            audio_handler.on_client_disconnected(&peer_addr.to_string());
                        });
                    }
                    Err(e) => {
                        error!("RTSP accept error: {e}");
                    }
                }
            }
        }
    }

    info!("AirPlay RTSP server stopped");
}

async fn handle_client_connection(
    mut stream: TcpStream,
    peer_addr: std::net::SocketAddr,
    config: ServerConfig,
    video_handler: Arc<dyn VideoHandler>,
    audio_handler: Arc<dyn AudioHandler>,
    pairing_identity: Arc<PairingIdentity>,
    cancellation: CancellationToken,
) {
    let mut handler = ConnectionHandler::new(
        peer_addr,
        config,
        video_handler,
        audio_handler,
        pairing_identity,
    );
    let mut buf = BytesMut::with_capacity(4096);

    loop {
        // Read incoming RTSP data
        tokio::select! {
            _ = cancellation.cancelled() => break,
            res = stream.read_buf(&mut buf) => {
                match res {
                    Ok(0) => {
                        debug!("RTSP client disconnected ({peer_addr})");
                        break;
                    }
                    Ok(_) => {},
                    Err(e) => {
                        debug!("RTSP stream read error from {peer_addr}: {e}");
                        break;
                    }
                }
            }
        }

        // Parse requests from buffer
        while !buf.is_empty() {
            // Find end of first line (\r\n)
            let first_line_end = match buf.windows(2).position(|w| w == b"\r\n") {
                Some(p) => p,
                None => {
                    // Incomplete request line; wait for more bytes from socket
                    break;
                }
            };

            // httparse only accepts HTTP/1.x, but Apple devices send RTSP/1.0.
            // Rewrite RTSP/ to HTTP/ in-place in the request line so httparse succeeds.
            if let Some(pos) = buf[..first_line_end]
                .windows(5)
                .position(|w| w.eq_ignore_ascii_case(b"RTSP/"))
            {
                buf[pos..pos + 4].copy_from_slice(b"HTTP");
            }

            let mut headers = [httparse::EMPTY_HEADER; 64];
            let mut req = httparse::Request::new(&mut headers);

            let status = match req.parse(&buf) {
                Ok(s) => s,
                Err(e) => {
                    warn!(
                        "RTSP parse error from {peer_addr}: {e} (buffer: {:?})",
                        String::from_utf8_lossy(&buf[..buf.len().min(128)])
                    );
                    return;
                }
            };

            let header_len = match status {
                httparse::Status::Complete(len) => len,
                httparse::Status::Partial => {
                    // Need more bytes to complete the headers
                    break;
                }
            };

            let method = req.method.unwrap_or("").to_string();
            let uri = req.path.unwrap_or("").to_string();

            let mut header_map = HashMap::new();
            let mut content_length = 0usize;

            for h in req.headers {
                let name = h.name.to_lowercase();
                let val = String::from_utf8_lossy(h.value).to_string();
                if name == "content-length" {
                    content_length = val.parse().unwrap_or(0);
                }
                header_map.insert(name, val);
            }

            // Check if full body has arrived
            if buf.len() < header_len + content_length {
                // Wait for more body bytes
                break;
            }

            // Extract body
            let body = buf[header_len..header_len + content_length].to_vec();
            buf.advance(header_len + content_length);

            let rtsp_req = RtspRequest {
                method,
                uri,
                headers: header_map,
                body,
            };

            let response = handler.handle_request(&rtsp_req).await;
            let resp_bytes = response.to_bytes();

            if let Err(e) = stream.write_all(&resp_bytes).await {
                error!("Failed to write RTSP response to {peer_addr}: {e}");
                return;
            }
        }
    }
}
