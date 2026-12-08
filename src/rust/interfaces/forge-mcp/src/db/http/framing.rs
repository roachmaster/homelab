//! Request framing and keep-alive body alignment.

use super::server::{BodyResult, Conn};
use crate::db::app::MAX_BODY_BYTES;
use crate::db::auth::header_get;
use std::io::{BufRead, Read};

impl Conn {
    pub(super) fn read_request(&mut self) -> bool {
        let mut line = String::new();
        match self.reader.read_line(&mut line) {
            Ok(0) | Err(_) => return false,
            Ok(_) => {}
        }
        let mut parts = line.trim_end().split(' ');
        let (Some(method), Some(path)) = (parts.next(), parts.next()) else {
            return false;
        };
        self.method = method.to_string();
        self.path = path.to_string();
        self.headers = Vec::new();
        loop {
            let mut header_line = String::new();
            match self.reader.read_line(&mut header_line) {
                Ok(0) | Err(_) => return false,
                Ok(_) => {}
            }
            let header_line = header_line.trim_end();
            if header_line.is_empty() {
                break;
            }
            if self.headers.len() > 256 {
                return false;
            }
            if let Some((name, value)) = header_line.split_once(':') {
                self.headers
                    .push((name.trim().to_string(), value.trim().to_string()));
            }
        }
        true
    }

    /// consume_request_body(): drain Content-Length bytes so a
    /// reused keep-alive connection stays aligned.
    pub(super) fn consume_body(&mut self) -> BodyResult {
        if let Some(result) = &self.body_cache {
            return result.clone();
        }
        let result = self.read_body();
        if result.0.is_none() {
            self.close_connection = true;
        }
        self.body_cache = Some(result.clone());
        result
    }

    fn read_body(&mut self) -> BodyResult {
        let transfer = header_get(&self.headers, "Transfer-Encoding")
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        if !transfer.is_empty() && transfer != "identity" {
            return (None, Some("missing"));
        }
        let Some(raw_length) = header_get(&self.headers, "Content-Length") else {
            return (Some(Vec::new()), None);
        };
        let Ok(length) = raw_length.trim().parse::<i64>() else {
            return (None, Some("missing"));
        };
        if length < 0 || length as usize > MAX_BODY_BYTES {
            return (None, Some("too_large"));
        }
        let mut data = vec![0u8; length as usize];
        match self.reader.read_exact(&mut data) {
            Ok(()) => (Some(data), None),
            Err(_) => (None, Some("unreadable")),
        }
    }
}
