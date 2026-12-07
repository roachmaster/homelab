//! The portal health and admission probe (PortalProbe in portal_release_actor.py).

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::portal_release_actor::config::{canonical, decode, sha};

type DispatchResponse = (u32, Map<String, Value>, Option<String>);

/// The portal health/admission probe port.
pub trait Probe: Send {
    fn check(&mut self, inventory: &Value, project: &str) -> Result<Map<String, Value>, String>;
}

pub type ProbeFactory = std::sync::Arc<dyn Fn(&str, u32) -> Box<dyn Probe> + Send + Sync>;

pub fn portal_probe_factory() -> ProbeFactory {
    std::sync::Arc::new(|origin: &str, port: u32| {
        Box::new(PortalProbe::new(origin, port)) as Box<dyn Probe>
    })
}

pub struct PortalProbe {
    origin: String,
    port: u32,
    host: String,
    session: Option<(String, String)>,
}

impl PortalProbe {
    pub fn new(origin: &str, port: u32) -> PortalProbe {
        PortalProbe {
            origin: origin.to_string(),
            port,
            host: "portal.thedevex.com".to_string(),
            session: None,
        }
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        data: Option<&[u8]>,
        extra_headers: &[(String, String)],
    ) -> Result<(u32, Vec<u8>, Option<String>), String> {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port as u16))
            .map_err(|error| error.to_string())?;
        stream
            .set_read_timeout(Some(Duration::from_secs(15)))
            .map_err(|error| error.to_string())?;
        let mut headers = vec![
            ("Host".to_string(), self.host.clone()),
            ("Origin".to_string(), self.origin.clone()),
            ("Connection".to_string(), "close".to_string()),
        ];
        for (name, value) in extra_headers {
            headers.retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
            headers.push((name.clone(), value.clone()));
        }
        if let Some(data) = data {
            headers.push(("Content-Length".to_string(), data.len().to_string()));
        }
        let mut request = format!("{method} {path} HTTP/1.1\r\n");
        for (name, value) in &headers {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        request.push_str("\r\n");
        stream
            .write_all(request.as_bytes())
            .and_then(|_| {
                if let Some(data) = data {
                    stream.write_all(data)?;
                }
                stream.flush()
            })
            .map_err(|error| error.to_string())?;
        let mut raw = Vec::new();
        stream
            .take(8 * 1024 * 1024 + 1)
            .read_to_end(&mut raw)
            .map_err(|error| error.to_string())?;
        if raw.len() > 8 * 1024 * 1024 {
            return Err("Oversized portal probe".to_string());
        }
        let split = raw
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .ok_or_else(|| "Invalid portal response".to_string())?;
        let head = String::from_utf8_lossy(&raw[..split]).into_owned();
        let status: u32 = head
            .split_whitespace()
            .nth(1)
            .and_then(|value| value.parse().ok())
            .ok_or_else(|| "Invalid portal response".to_string())?;
        let cookie = head.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            if name.trim().eq_ignore_ascii_case("set-cookie") {
                Some(value.trim().to_string())
            } else {
                None
            }
        });
        Ok((status, raw[split + 4..].to_vec(), cookie))
    }

    fn dispatch(
        &mut self,
        kind: &str,
        destination: &str,
        fields: Option<&Map<String, Value>>,
        session: bool,
        changes: Option<&std::collections::BTreeMap<String, String>>,
    ) -> Result<DispatchResponse, String> {
        let identifier = format!("release-{}", uuid_hex());
        let mut headers: Vec<(String, String)> = vec![
            ("Content-Type".to_string(), "application/json".to_string()),
            ("Forge-Envelope-Version".to_string(), "1".to_string()),
            ("Forge-Contract-Version".to_string(), "1".to_string()),
            ("Forge-Destination".to_string(), destination.to_string()),
            ("Forge-Request-Id".to_string(), identifier.clone()),
        ];
        if session {
            if let Some((cookie, csrf)) = &self.session {
                headers.push(("Cookie".to_string(), cookie.clone()));
                headers.push(("Forge-CSRF".to_string(), csrf.clone()));
            }
        }
        if let Some(changes) = changes {
            for (name, value) in changes {
                headers.retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
                headers.push((name.clone(), value.clone()));
            }
        }
        let mut body = Map::new();
        body.insert("kind".to_string(), Value::String(kind.to_string()));
        body.insert("request_id".to_string(), Value::String(identifier.clone()));
        if let Some(fields) = fields {
            for (key, value) in fields {
                body.insert(key.clone(), value.clone());
            }
        }
        let (status, raw, cookie) = self.request(
            "POST",
            "/forge/v1/dispatch",
            Some(&canonical(&Value::Object(body))),
            &headers,
        )?;
        let value: Map<String, Value> = if matches!(status, 200 | 202) {
            decode(&raw)?.as_object().cloned().unwrap_or_default()
        } else {
            Map::new()
        };
        if matches!(status, 200 | 202)
            && (value.get("protocol_version") != Some(&json!(1))
                || value
                    .get("event")
                    .and_then(|event| event.get("request_id"))
                    .and_then(Value::as_str)
                    != Some(identifier.as_str()))
        {
            return Err("Uncorrelated portal response".to_string());
        }
        Ok((status, value, cookie))
    }
}

fn uuid_hex() -> String {
    let mut bytes = [0u8; 16];
    if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
        let _ = file.read_exact(&mut bytes);
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl Probe for PortalProbe {
    fn check(&mut self, inventory: &Value, project: &str) -> Result<Map<String, Value>, String> {
        if !self.origin.starts_with("https://portal.thedevex.com")
            || self.origin != "https://portal.thedevex.com"
        {
            return Err("Unexpected portal origin".to_string());
        }
        let inventory = inventory
            .as_object()
            .ok_or("Portal served another asset bundle")?;
        for name in crate::portal_release_actor::config::CORE {
            let (status, raw, _) = self.request("GET", &format!("/{name}"), None, &[])?;
            let expected = inventory
                .get(&format!("assets/{name}"))
                .and_then(|item| item.get("sha256"))
                .and_then(Value::as_str)
                .ok_or("Portal served another asset bundle")?;
            if status != 200 || sha(&raw) != expected {
                return Err("Portal served another asset bundle".to_string());
            }
        }
        let (status, value, cookie) =
            self.dispatch("resume", "ui.session.resume", None, false, None)?;
        let event = value.get("event").cloned().unwrap_or(Value::Null);
        let cookie = cookie.ok_or("Portal admission failed")?;
        let cookie_pair = cookie.split(';').next().unwrap_or("").to_string();
        let csrf = value
            .get("csrf")
            .and_then(Value::as_str)
            .map(str::to_string);
        if status != 200
            || event.get("kind").and_then(Value::as_str) != Some("paired")
            || csrf.is_none()
            || !cookie_pair.starts_with("forge_ui=")
            || !cookie_pair["forge_ui=".len()..]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            || cookie_pair.len() <= "forge_ui=".len()
        {
            return Err("Portal admission failed".to_string());
        }
        let attributes: std::collections::BTreeSet<&str> =
            cookie.split(';').skip(1).map(|part| part.trim()).collect();
        if ![
            "HttpOnly",
            "Secure",
            "SameSite=Strict",
            "Path=/forge/v1/dispatch",
        ]
        .iter()
        .all(|required| attributes.contains(required))
        {
            return Err("Portal cookie boundary changed".to_string());
        }
        self.session = Some((cookie_pair, csrf.unwrap()));
        let (status, value, _) =
            self.dispatch("work_catalog", "ide.work.catalog", None, true, None)?;
        if status != 200
            || value
                .get("event")
                .and_then(|event| event.get("kind"))
                .and_then(Value::as_str)
                != Some("work_catalog")
        {
            return Err("Portal Work API unavailable".to_string());
        }
        let projects = value
            .get("event")
            .and_then(|event| event.get("projects"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if !projects.iter().any(|entry| {
            entry.get("alias").and_then(Value::as_str) == Some(project)
                || entry.get("project_alias").and_then(Value::as_str) == Some(project)
        }) {
            return Err("Portal project scope changed".to_string());
        }
        let negatives: [(std::collections::BTreeMap<String, String>, bool, u32); 4] = [
            (
                std::collections::BTreeMap::from_iter([(
                    "Origin".to_string(),
                    "https://invalid.example".to_string(),
                )]),
                true,
                400,
            ),
            (
                std::collections::BTreeMap::from_iter([(
                    "Host".to_string(),
                    "invalid.example".to_string(),
                )]),
                true,
                400,
            ),
            (std::collections::BTreeMap::new(), false, 401),
            (
                std::collections::BTreeMap::from_iter([(
                    "Forge-CSRF".to_string(),
                    "invalid".to_string(),
                )]),
                true,
                401,
            ),
        ];
        for (changes, use_session, expected) in &negatives {
            let (status, _, _) = self.dispatch(
                "work_catalog",
                "ide.work.catalog",
                None,
                *use_session,
                Some(changes),
            )?;
            if status != *expected {
                return Err("Portal negative admission probe failed".to_string());
            }
        }
        let mut result = Map::new();
        result.insert(
            "assets".to_string(),
            json!(crate::portal_release_actor::config::CORE.len()),
        );
        result.insert("resume".to_string(), json!(true));
        result.insert("work_catalog".to_string(), json!(true));
        result.insert("negative_admission".to_string(), json!(4));
        Ok(result)
    }
}
