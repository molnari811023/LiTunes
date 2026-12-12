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
    pub port: u16,
    pub qr_lines: Vec<String>,
    pub file_count: usize,
    cancel: Arc<Notify>,
    download_done: Arc<Notify>,
}

impl QrImportServer {
    /// Stop the background HTTP listener.
    pub fn stop(&self) {
        self.cancel.notify_waiters();
    }

    /// Wait until at least one file download (`/raw/<idx>` or `/download/<idx>`) completes.
    pub async fn wait_for_download(&self) {
        self.download_done.notified().await;
    }
}

async fn handle_http_client(
    mut socket: tokio::net::TcpStream,
    files: &[PathBuf],
    base_url: &str,
    download_done: &Notify,
) {
    let peer = socket.peer_addr().ok();
    let mut buf = [0u8; 2048];
    let Ok(n) = socket.read(&mut buf).await else {
        return;
    };
    if n > 0 && buf[0] == 0x16 {
        eprintln!("[qr-import] TLS ClientHello received from {peer:?} (Safari tried HTTPS on HTTP port)");
        return;
    }
    let req = String::from_utf8_lossy(&buf[..n]);
    let path = req
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("/");
    let path_no_query = path.split('?').next().unwrap_or(path);
    eprintln!("[qr-import] {peer:?} -> {path}");

    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    if path_no_query == "/list.json" || path_no_query == "/manifest.json" {
        let urls: Vec<String> = (0..files.len())
            .map(|i| format!("{base_url}/raw/{i}?v={ts}"))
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
            let filename = file_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("media.bin");
            let mime = mime_for_path(file_path);
            let disp = if is_download {
                format!("attachment; filename=\"{}\"", filename.replace('"', "_"))
            } else {
                format!("inline; filename=\"{}\"", filename.replace('"', "_"))
            };
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nCache-Control: no-store, no-cache, must-revalidate, max-age=0\r\nPragma: no-cache\r\nContent-Disposition: {disp}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            );
            let _ = socket.write_all(header.as_bytes()).await;
            let _ = socket.write_all(&bytes).await;
            let _ = socket.flush().await;
            download_done.notify_waiters();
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
            format!("<video controls playsinline preload=\"metadata\" src=\"/raw/{idx}?v={ts}\" style=\"max-width:100%;border-radius:10px\"></video>")
        } else if mime.starts_with("image/") {
            format!("<img src=\"/raw/{idx}?v={ts}\" style=\"max-width:100%;border-radius:10px\" />")
        } else {
            String::new()
        };
        cards.push_str(&format!(
            "<div style=\"margin:16px 0;padding:12px;background:#1e1e1e;border-radius:12px\">\
             <div style=\"margin-bottom:8px;font-weight:600\">{name}</div>\
             {preview}\
             <div style=\"margin-top:8px\"><a href=\"/download/{idx}\" style=\"color:#4da6ff\">Download / Save</a></div>\
             </div>"
        ));
    }

    let install_shortcut_url = "https://www.icloud.com/shortcuts/37cb534a653744a88e3bff00dc3eab75";
    let list_url = format!("{base_url}/list.json?v={ts}");
    let html = format!(
        "<!doctype html><html><head><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>LiTunes Camera Roll Import</title></head>\
         <body style=\"font-family:-apple-system,sans-serif;background:#111;color:#eee;padding:16px;max-width:640px;margin:auto\">\
         <h2>LiTunes Camera Roll Import ({})</h2>\
         <p style=\"color:#aaa\">Save all files to <b>Photos</b> in one tap with Apple Shortcuts, or tap &amp; hold an image below:</p>\
         <p style=\"display:flex;flex-wrap:wrap;gap:10px\">\
           <a href=\"{install_shortcut_url}\" style=\"display:inline-block;padding:12px 16px;background:#30d158;color:#000;text-decoration:none;border-radius:10px;font-weight:700\">1. Install Shortcut (1x)</a>\
           <button onclick=\"runShortcut()\" style=\"padding:12px 16px;background:#0a84ff;color:#fff;border:0;border-radius:10px;font-weight:700;font-size:15px;cursor:pointer\">2. Run \"LiTunes Import\" (Save All)</button>\
         </p>\
         <script>\
         function copyFallback(t){{\
           const el=document.createElement('textarea');el.value=t;el.style.position='fixed';el.style.opacity='0';\
           document.body.appendChild(el);el.focus();el.select();try{{document.execCommand('copy');}}catch(e){{}}el.remove();\
         }}\
         async function runShortcut(){{\
           const u='{list_url}';\
           if(navigator.clipboard&&navigator.clipboard.writeText){{try{{await navigator.clipboard.writeText(u);}}catch(e){{copyFallback(u);}}}}else{{copyFallback(u);}}\
           window.location.href='shortcuts://run-shortcut?name=LiTunes%20Import';\
         }}\
         </script>\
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
    let url = format!("http://{ip}:{port}/?v={ts}");
    let base_url = format!("http://{ip}:{port}");
    let qr_lines = render_qr_halfblocks(&url)?;
    let cancel = Arc::new(Notify::new());
    let cancel_bg = cancel.clone();
    let download_done = Arc::new(Notify::new());
    let download_bg = download_done.clone();
    let files_arc = Arc::new(files);
    let file_count = files_arc.len();

    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = cancel_bg.notified() => break,
                accepted = listener.accept() => {
                    let Ok((socket, _)) = accepted else { break };
                    let files_req = files_arc.clone();
                    let url_req = base_url.clone();
                    let done_req = download_bg.clone();
                    tokio::spawn(async move {
                        handle_http_client(socket, &files_req, &url_req, &done_req).await;
                    });
                }
            }
        }
    });

    Ok(QrImportServer {
        url,
        port,
        qr_lines,
        file_count,
        cancel,
        download_done,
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
        std::fs::write(&tmp, b"fake-jpeg-bytes").unwrap();
        let srv = start_qr_import_server(vec![tmp.clone()], 0).await.unwrap();
        assert_eq!(srv.file_count, 1);

        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", srv.port))
            .await
            .unwrap();
        stream
            .write_all(b"GET /raw/0 HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();
        let mut resp = Vec::new();
        stream.read_to_end(&mut resp).await.unwrap();
        let text = String::from_utf8_lossy(&resp);
        assert!(text.contains("200 OK"));
        assert!(text.contains("image/jpeg"));
        assert!(text.ends_with("fake-jpeg-bytes"));

        srv.stop();
        let _ = std::fs::remove_file(&tmp);
    }
}
