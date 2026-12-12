// SPDX-FileCopyrightText: 2026 Uncore <https://github.com/uncor3>
// SPDX-License-Identifier: GPL-3.0-or-later

//! TCP video mirror stream receiver (UxPlay raop_rtp_mirror.c).

use std::{sync::Arc, time::Duration};

use bytes::Bytes;
use log::{debug, error, info, warn};
use tokio::{io::AsyncReadExt, net::TcpListener};
use tokio_util::sync::CancellationToken;

use crate::{
    crypto::VideoCipher,
    mirror::buffer::MirrorBuffer,
    ntp::NtpClock,
    types::{PacketKind, VideoPacket, VideoSession},
};

const VIDEO_HEADER_LEN: usize = 128;
const MAX_VIDEO_PAYLOAD_LEN: usize = 32 * 1024 * 1024; // 32MB safety limit
const READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Run the video mirror stream listener and connection handler.
pub async fn run_mirror_receiver(
    listener: TcpListener,
    mut cipher: VideoCipher,
    mut session: Box<dyn VideoSession>,
    ntp_clock: Arc<NtpClock>,
    cancellation: CancellationToken,
) {
    let (mut stream, addr) = tokio::select! {
        _ = cancellation.cancelled() => return,
        res = listener.accept() => match res {
            Ok(pair) => pair,
            Err(e) => {
                error!("Mirror TCP accept failed: {e}");
                return;
            }
        }
    };

    info!("AirPlay video mirror client connected from {addr}");
    let mut mirror_buf = MirrorBuffer::new();
    let mut header = [0u8; VIDEO_HEADER_LEN];
    let mut suspended = false;

    loop {
        tokio::select! {
            _ = cancellation.cancelled() => {
                debug!("Video mirror receiver cancelled");
                break;
            }
            res = tokio::time::timeout(READ_TIMEOUT, stream.read_exact(&mut header)) => {
                match res {
                    Ok(Ok(_)) => {},
                    Ok(Err(e)) => {
                        debug!("Mirror stream closed during header read: {e}");
                        break;
                    }
                    Err(_) => {
                        warn!("Mirror stream read timed out after {:?}", READ_TIMEOUT);
                        break;
                    }
                }
            }
        }

        let payload_len = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let packet_type = u16::from_le_bytes([header[4], header[5]]);
        let remote_timestamp = u64::from_le_bytes([
            header[8], header[9], header[10], header[11], header[12], header[13], header[14],
            header[15],
        ]);

        if payload_len == 0 {
            continue;
        }
        if payload_len > MAX_VIDEO_PAYLOAD_LEN {
            error!("Mirror stream payload exceeds maximum limit ({payload_len} bytes)");
            break;
        }

        let mut payload = vec![0u8; payload_len];
        match tokio::time::timeout(READ_TIMEOUT, stream.read_exact(&mut payload)).await {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => {
                debug!("Mirror stream closed during payload read: {e}");
                break;
            }
            Err(_) => {
                warn!("Mirror stream payload read timed out");
                break;
            }
        }

        // Process according to packet type
        match packet_type {
            // Type 1: Unencrypted SPS / PPS parameter sets + screen dimensions
            1 => {
                let marker = header[6];
                if !suspended && matches!(marker, 0x56 | 0x5e) {
                    suspended = true;
                    session.on_video_pause();
                    debug!("AirPlay video stream suspended");
                } else if suspended && matches!(marker, 0x16 | 0x1e) {
                    suspended = false;
                    session.on_video_resume();
                    debug!("AirPlay video stream resumed");
                }

                if let Some((w, h)) = MirrorBuffer::parse_dimensions(&header) {
                    debug!("Mirror display dimensions changed: {w}x{h}");
                    session.on_resolution_changed(w, h);
                }

                if let Some((kind, annex_b_params)) = mirror_buf.parse_parameter_sets(&payload) {
                    let local_ts = ntp_clock.remote_to_local_time(remote_timestamp);
                    session.on_video(VideoPacket {
                        kind,
                        timestamp: local_ts,
                        payload: annex_b_params,
                    });
                }
            }
            // Type 0 or 0x1000 (4096): Video payload (P-frame or IDR keyframe)
            0 | 4096 => {
                let is_keyframe = packet_type == 4096 || (header[5] & 0x10) != 0;

                // Decrypt in-place using streaming AES-CTR
                cipher.decrypt(&mut payload);

                if payload.len() < 5 {
                    warn!("Ignored decrypted video packet shorter than one NAL header");
                    continue;
                }
                let declared_nal_len =
                    u32::from_be_bytes(payload[..4].try_into().expect("length was checked"))
                        as usize;
                if declared_nal_len == 0
                    || declared_nal_len > payload.len() - 4
                    || payload[4] & 0x80 != 0
                {
                    warn!(
                        "Video AES-CTR output failed UxPlay NAL validation: packet={} bytes, declared NAL={}, prefix={:02x?}",
                        payload.len(),
                        declared_nal_len,
                        &payload[..payload.len().min(8)]
                    );
                    continue;
                }

                // Convert AVCC length prefixes to Annex-B start codes
                let annex_b_bytes = mirror_buf.format_nal_units(&mut payload, is_keyframe);
                let local_ts = ntp_clock.remote_to_local_time(remote_timestamp);

                session.on_video(VideoPacket {
                    kind: PacketKind::Payload,
                    timestamp: local_ts,
                    payload: annex_b_bytes,
                });
            }
            // Type 5: Binary plist / streaming report
            5 => {
                let local_ts = ntp_clock.remote_to_local_time(remote_timestamp);
                session.on_video(VideoPacket {
                    kind: PacketKind::Plist,
                    timestamp: local_ts,
                    payload: Bytes::from(payload),
                });
            }
            other => {
                debug!("Ignored video packet type {other:#06x} ({payload_len} bytes)");
            }
        }
    }

    info!("AirPlay video mirror stream ended");
    session.on_video_end();
}
