//! Camera Roll photo/video import via local Wi-Fi HTTP server + terminal QR code.

use std::{
    net::{IpAddr, UdpSocket},
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result, ensure};
use qrcode::{Color, QrCode};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Notify,
};

/// Detect the active LAN IPv4 address using a non-transmitting UDP route probe.
pub fn detect_lan_ip() -> Result<IpAddr> {
    let sock = UdpSocket::bind("0.0.0.0:0").context("binding UDP socket for LAN IP probe")?;
    sock.connect("1.1.1.1:80")
        .or_else(|_| sock.connect("8.8.8.8:80"))
        .context("probing default route for LAN IP")?;
    Ok(sock.local_addr()?.ip())
}

/// Render a QR code into compact UTF-8 half-block lines (`█`, `▀`, `▄`, ` `) with a 2-module quiet zone.
pub fn render_qr_halfblocks(url: &str) -> Result<Vec<String>> {
    let code = QrCode::new(url.as_bytes()).context("encoding QR code")?;
    let width = code.width();
    let pad = 2usize;
    let total = width + pad * 2;

    let is_dark = |x: isize, y: isize| -> bool {
        if x < 0 || y < 0 || x >= width as isize || y >= width as isize {
            false
        } else {
            code[(x as usize, y as usize)] == Color::Dark
        }
    };

    let mut lines = Vec::with_capacity(total.div_ceil(2));
    let mut row = 0usize;
    while row < total {
        let mut line = String::with_capacity(total);
        for col in 0..total {
            let x = col as isize - pad as isize;
            let y_top = row as isize - pad as isize;
            let y_bot = y_top + 1;

            let top = is_dark(x, y_top);
            let bot = if row + 1 < total {
                is_dark(x, y_bot)
            } else {
                false
            };

            let ch = match (top, bot) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            };
            line.push(ch);
        }
        lines.push(line);
        row += 2;
    }
    Ok(lines)
}

fn mime_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("heic" | "heif") => "image/heic",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("mp4" | "m4v") => "video/mp4",
        Some("mov") => "video/quicktime",
        _ => "application/octet-stream",
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Active local HTTP server + QR metadata for Camera Roll import.
#[derive(Clone, Debug)]
pub struct QrImportServer {
    pub url: String,
    pub local_url: String,
    pub port: u16,
    pub token: String,
    pub qr_lines: Vec<String>,
    pub file_count: usize,
    cancel: Arc<Notify>,
    download_done: Arc<Notify>,
    download_done_flag: Arc<std::sync::atomic::AtomicBool>,
}

impl QrImportServer {
    /// Stop the background HTTP listener.
    pub fn stop(&self) {
        self.cancel.notify_waiters();
    }

    /// Wait until at least one file download (`/raw/<idx>` or `/download/<idx>`) completes.
    pub async fn wait_for_download(&self) {
        use std::sync::atomic::Ordering;
        loop {
            let notified = self.download_done.notified();
            if self.download_done_flag.load(Ordering::Acquire) {
                return;
            }
            notified.await;
            if self.download_done_flag.load(Ordering::Acquire) {
                return;
            }
        }
    }
}

fn sanitize_header_filename(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_control() || matches!(c, '"' | '\\' | ';' | '\r' | '\n') {
                '_'
            } else {
                c
            }
        })
        .collect()
}

fn query_has_valid_token(path: &str, expected: &str) -> bool {
    let Some((_, query)) = path.split_once('?') else {
        return false;
    };
    let Some(provided) = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("t="))
    else {
        return false;
    };
    let a = provided.as_bytes();
    let b = expected.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

async fn handle_http_client(
    mut socket: tokio::net::TcpStream,
    files: &[PathBuf],
    base_url: &str,
    token: &str,
    download_done: &Notify,
    download_done_flag: &std::sync::atomic::AtomicBool,
) {
    let peer = socket.peer_addr().ok();
    const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
    let mut raw_buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 2048];
    let read_res = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let n = socket.read(&mut chunk).await?;
            if n == 0 {
                break;
            }
            raw_buf.extend_from_slice(&chunk[..n]);
            if raw_buf[0] == 0x16 {
                break;
            }
            if raw_buf.windows(4).any(|w| w == b"\r\n\r\n")
                || raw_buf.len() >= MAX_HTTP_HEADER_BYTES
            {
                break;
            }
        }
        Ok::<(), std::io::Error>(())
    })
    .await;
    if read_res.is_err() || raw_buf.is_empty() {
        return;
    }
    if raw_buf[0] == 0x16 {
        eprintln!("[qr-import] TLS ClientHello received from {peer:?} (Safari tried HTTPS on HTTP port)");
        return;
    }
    let req = String::from_utf8_lossy(&raw_buf);
    let path = req
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("/");
    let path_no_query = path.split('?').next().unwrap_or(path);
    eprintln!("[qr-import] {peer:?} -> {path_no_query}");

    if !query_has_valid_token(path, token) {
        let _ = socket
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain\r\nContent-Length: 9\r\nConnection: close\r\n\r\nForbidden")
            .await;
        let _ = socket.flush().await;
        return;
    }

    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    if path_no_query == "/list.json" || path_no_query == "/manifest.json" {
        let urls: Vec<String> = (0..files.len())
            .map(|i| format!("{base_url}/raw/{i}?t={token}&v={ts}"))
            .collect();
        let items: Vec<serde_json::Value> = urls
            .iter()
            .map(|u| serde_json::json!({ "path": u }))
            .collect();
        let body = serde_json::to_string(&serde_json::json!({ "files": urls, "items": items }))
            .unwrap_or_else(|_| "{\"files\":[],\"items\":[]}".into());
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nCache-Control: no-store, no-cache, must-revalidate, max-age=0\r\nPragma: no-cache\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = socket.write_all(resp.as_bytes()).await;
        let _ = socket.flush().await;
        return;
    }

    if let Some(rest) = path_no_query
        .strip_prefix("/raw/")
        .or_else(|| path_no_query.strip_prefix("/download/"))
    {
        let is_download = path_no_query.starts_with("/download/");
        let idx_str = rest.split('/').next().unwrap_or("");
        if let Ok(idx) = idx_str.parse::<usize>()
            && let Some(file_path) = files.get(idx)
            && let Ok(bytes) = tokio::fs::read(file_path).await
        {
            let filename = sanitize_header_filename(
                file_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("media.bin"),
            );
            let mime = mime_for_path(file_path);
            let disp = if is_download {
                format!("attachment; filename=\"{filename}\"")
            } else {
                format!("inline; filename=\"{filename}\"")
            };
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nCache-Control: no-store, no-cache, must-revalidate, max-age=0\r\nPragma: no-cache\r\nContent-Disposition: {disp}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            );
            let _ = socket.write_all(header.as_bytes()).await;
            let _ = socket.write_all(&bytes).await;
            let _ = socket.flush().await;
            if is_download {
                download_done_flag.store(true, std::sync::atomic::Ordering::Release);
                download_done.notify_waiters();
            }
            return;
        }
        let _ = socket
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nNot Found")
            .await;
        return;
    }

    let mut cards = String::new();
    for (idx, p) in files.iter().enumerate() {
        let name = html_escape(
            p.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("media"),
        );
        let mime = mime_for_path(p);
        let preview = if mime.starts_with("video/") {
            format!("<video controls playsinline preload=\"metadata\" src=\"/raw/{idx}?t={token}&v={ts}\" style=\"max-width:100%;border-radius:10px\"></video>")
        } else if mime.starts_with("image/") {
            format!("<img src=\"/raw/{idx}?t={token}&v={ts}\" style=\"max-width:100%;border-radius:10px\" />")
        } else {
            String::new()
        };
        cards.push_str(&format!(
            "<div style=\"margin:16px 0;padding:12px;background:#1e1e1e;border-radius:12px\">\
             <div style=\"margin-bottom:8px;font-weight:600\">{name}</div>\
             {preview}\
             <div style=\"margin-top:8px\"><a href=\"/download/{idx}?t={token}\" style=\"color:#4da6ff\">Download / Save</a></div>\
             </div>"
        ));
    }

    let _ = base_url;
    let html = format!(
        "<!doctype html><html><head><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>LiTunes Camera Roll Import</title></head>\
         <body style=\"font-family:-apple-system,sans-serif;background:#111;color:#eee;padding:16px;max-width:640px;margin:auto\">\
         <h2>LiTunes Camera Roll Import ({})</h2>\
         <p style=\"color:#aaa\">Tap &amp; hold an image to <b>Save to Photos</b>, or tap <b>Download / Save</b> below:</p>\
         {cards}</body></html>",
        files.len()
    );
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store, no-cache, must-revalidate, max-age=0\r\nPragma: no-cache\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        html.len(),
        html
    );
    let _ = socket.write_all(resp.as_bytes()).await;
    let _ = socket.flush().await;
}

/// Start a local Wi-Fi HTTP server for Camera Roll import and generate its terminal QR code.
pub async fn start_qr_import_server(
    files: Vec<PathBuf>,
    preferred_port: u16,
) -> Result<QrImportServer> {
    ensure!(!files.is_empty(), "no local files selected for QR Camera Roll import");
    for f in &files {
        ensure!(f.is_file(), "not a regular file: {}", f.display());
    }

    let listener = match TcpListener::bind(("0.0.0.0", preferred_port)).await {
        Ok(l) => l,
        Err(_) if preferred_port != 0 => TcpListener::bind(("0.0.0.0", 0))
            .await
            .context("binding QR HTTP listener")?,
        Err(e) => return Err(e).context("binding QR HTTP listener"),
    };
    let port = listener.local_addr()?.port();
    let ip = detect_lan_ip().unwrap_or(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let token = uuid::Uuid::new_v4().simple().to_string()[..24].to_string();
    let local_url = format!("http://{ip}:{port}/?t={token}&v={ts}");
    let url = local_url.clone();
    let base_url = format!("http://{ip}:{port}");
    let qr_lines = render_qr_halfblocks(&url)?;
    let cancel = Arc::new(Notify::new());
    let cancel_bg = cancel.clone();
    let download_done = Arc::new(Notify::new());
    let download_bg = download_done.clone();
    let download_done_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let download_flag_bg = download_done_flag.clone();
    let files_arc = Arc::new(files);
    let file_count = files_arc.len();
    let token_bg = token.clone();

    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = cancel_bg.notified() => break,
                accepted = listener.accept() => {
                    let Ok((socket, _)) = accepted else { break };
                    let files_req = files_arc.clone();
                    let url_req = base_url.clone();
                    let tok_req = token_bg.clone();
                    let done_req = download_bg.clone();
                    let flag_req = download_flag_bg.clone();
                    tokio::spawn(async move {
                        handle_http_client(socket, &files_req, &url_req, &tok_req, &done_req, &flag_req).await;
                    });
                }
            }
        }
    });

    Ok(QrImportServer {
        url,
        local_url,
        port,
        token,
        qr_lines,
        file_count,
        cancel,
        download_done,
        download_done_flag,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_qr_halfblocks_with_quiet_zone() {
        let lines = render_qr_halfblocks("http://192.168.1.10:8080").unwrap();
        assert!(lines.len() >= 10);
        let first = &lines[0];
        assert!(first.chars().all(|c| matches!(c, '█' | '▀' | '▄' | ' ')));
        assert!(first.starts_with("  "));
    }

    #[tokio::test]
    async fn serves_selected_file_over_loopback() {
        let tmp = std::env::temp_dir().join("litunes_qr_test.jpg");
        std::fs::write(&tmp, b"fake-jpeg-bytes").expect("write temp jpeg");
        let srv = start_qr_import_server(vec![tmp.clone()], 0)
            .await
            .expect("start qr server");
        assert_eq!(srv.file_count, 1);
        assert_eq!(srv.token.len(), 24);
        assert!(srv.url.contains(&format!("t={}", srv.token)));

        // Unauthenticated requests must be rejected with 403 Forbidden.
        for bad_req in [
            "GET /raw/0 HTTP/1.1\r\nHost: localhost\r\n\r\n",
            "GET /list.json?t=wrongtoken HTTP/1.1\r\nHost: localhost\r\n\r\n",
        ] {
            let mut s = tokio::net::TcpStream::connect(("127.0.0.1", srv.port))
                .await
                .expect("connect loopback");
            s.write_all(bad_req.as_bytes()).await.expect("send bad req");
            let mut resp = Vec::new();
            s.read_to_end(&mut resp).await.expect("read 403");
            assert!(String::from_utf8_lossy(&resp).contains("403 Forbidden"));
        }

        // Valid token serves /list.json with tokenized URLs.
        let mut s_list = tokio::net::TcpStream::connect(("127.0.0.1", srv.port))
            .await
            .expect("connect list");
        let list_req = format!("GET /list.json?t={} HTTP/1.1\r\nHost: localhost\r\n\r\n", srv.token);
        s_list.write_all(list_req.as_bytes()).await.expect("send list");
        let mut list_resp = Vec::new();
        s_list.read_to_end(&mut list_resp).await.expect("read list");
        let list_text = String::from_utf8_lossy(&list_resp);
        assert!(list_text.contains("200 OK"));
        assert!(list_text.contains(&format!("t={}", srv.token)));

        // Valid token serves /raw/0.
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", srv.port))
            .await
            .expect("connect raw");
        let raw_req = format!("GET /raw/0?t={} HTTP/1.1\r\nHost: localhost\r\n\r\n", srv.token);
        stream.write_all(raw_req.as_bytes()).await.expect("send raw");
        let mut resp = Vec::new();
        stream.read_to_end(&mut resp).await.expect("read raw");
        let text = String::from_utf8_lossy(&resp);
        assert!(text.contains("200 OK"));
        assert!(text.contains("image/jpeg"));
        assert!(text.ends_with("fake-jpeg-bytes"));

        srv.stop();
        let _ = std::fs::remove_file(&tmp);
    }
}
