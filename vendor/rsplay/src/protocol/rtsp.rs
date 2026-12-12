// SPDX-FileCopyrightText: 2026 Uncore <https://github.com/uncor3>
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct RtspRequest {
    pub method: String,
    pub uri: String,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

impl RtspRequest {
    pub fn cseq(&self) -> Option<&str> {
        self.headers.get("cseq").map(|s| s.as_str())
    }

    pub fn content_type(&self) -> Option<&str> {
        self.headers.get("content-type").map(|s| s.as_str())
    }
}

pub struct RtspResponse {
    pub status_code: u16,
    pub status_text: &'static str,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl RtspResponse {
    pub fn ok(cseq: Option<&str>) -> Self {
        let mut resp = Self {
            status_code: 200,
            status_text: "OK",
            headers: vec![("Server".into(), "AirTunes/220.68".into())],
            body: Vec::new(),
        };
        if let Some(cs) = cseq {
            resp.headers.push(("CSeq".into(), cs.into()));
            resp.headers
                .push(("Audio-Jack-Status".into(), "connected; type=digital".into()));
        }
        resp
    }

    pub fn not_found(cseq: Option<&str>) -> Self {
        let mut resp = Self {
            status_code: 404,
            status_text: "Not Found",
            headers: vec![("Server".into(), "AirTunes/220.68".into())],
            body: Vec::new(),
        };
        if let Some(cs) = cseq {
            resp.headers.push(("CSeq".into(), cs.into()));
        }
        resp
    }

    pub fn parameter_not_understood(cseq: Option<&str>) -> Self {
        let mut resp = Self {
            status_code: 451,
            status_text: "Parameter not understood",
            headers: vec![("Server".into(), "AirTunes/220.68".into())],
            body: Vec::new(),
        };
        if let Some(cs) = cseq {
            resp.headers.push(("CSeq".into(), cs.into()));
        }
        resp
    }

    pub fn header(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((key.into(), value.into()));
        self
    }

    pub fn body(mut self, content_type: &str, body: Vec<u8>) -> Self {
        self.headers
            .push(("Content-Type".into(), content_type.into()));
        self.headers
            .push(("Content-Length".into(), body.len().to_string()));
        self.body = body;
        self
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = format!("RTSP/1.0 {} {}\r\n", self.status_code, self.status_text);
        for (k, v) in &self.headers {
            out.push_str(&format!("{k}: {v}\r\n"));
        }
        out.push_str("\r\n");
        let mut bytes = out.into_bytes();
        bytes.extend_from_slice(&self.body);
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::RtspResponse;

    #[test]
    fn serializes_volume_parameter_response_like_uxplay() {
        let response = RtspResponse::ok(Some("5"))
            .body("text/parameters", b"volume: 0.0\r\n".to_vec())
            .to_bytes();
        let text = String::from_utf8(response).unwrap();

        assert!(text.starts_with("RTSP/1.0 200 OK\r\n"));
        assert!(text.contains("CSeq: 5\r\n"));
        assert!(text.contains("Content-Type: text/parameters\r\n"));
        assert!(text.contains("Content-Length: 13\r\n"));
        assert!(text.ends_with("\r\n\r\nvolume: 0.0\r\n"));
    }

    #[test]
    fn serializes_missing_parameter_content_type_as_451() {
        let response = RtspResponse::parameter_not_understood(Some("8")).to_bytes();
        let text = String::from_utf8(response).unwrap();

        assert!(text.starts_with("RTSP/1.0 451 Parameter not understood\r\n"));
        assert!(text.contains("CSeq: 8\r\n"));
    }
}
