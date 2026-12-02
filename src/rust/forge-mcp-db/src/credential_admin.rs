//! Authenticated local adapter for the metadata-routed Forge dispatch gateway.

use std::fs::{self, Permissions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::time::Duration;

use forge_core::bridge::DispatchError;
use forge_core::ingress::{Envelope, Header};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};

use crate::credential_command::{
    bridge, Context, CredentialBridge, Delivery, Handoff, Kind, Request, Response,
};
use crate::credential_store::{CredentialStore, StoreError};

const PATH: &str = "/forge/v1/dispatch";
const HEADER_LIMIT: u64 = 8192;
const BODY_LIMIT: usize = 8192;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireRequest<T> {
    payload: T,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListBody {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateBody {
    name: String,
    #[serde(default = "default_create_ttl")]
    ttl_days: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RotateBody {
    id: String,
    #[serde(default = "default_rotation_ttl")]
    ttl_days: i64,
    #[serde(default = "default_overlap")]
    overlap_hours: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FinishRotationBody {
    id: String,
    rotation_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevokeBody {
    id: String,
}

fn default_create_ttl() -> i64 {
    90
}

fn default_rotation_ttl() -> i64 {
    30
}

fn default_overlap() -> i64 {
    1
}

type HttpFailure = (u16, &'static str);
const BAD: HttpFailure = (400, "invalid credential request");

fn decode<T: DeserializeOwned>(body: &[u8]) -> Result<T, HttpFailure> {
    // Serde structs also accept arrays. Keep this wire contract object-only,
    // then decode the original bytes so duplicate fields still fail.
    let wire: Value = serde_json::from_slice(body).map_err(|_| BAD)?;
    if !wire.get("payload").is_some_and(Value::is_object) {
        return Err(BAD);
    }
    serde_json::from_slice::<WireRequest<T>>(body)
        .map(|request| request.payload)
        .map_err(|_| BAD)
}

fn request(
    reader: &mut BufReader<&UnixStream>,
    handoff_dir: &Path,
) -> Result<Envelope<Request>, HttpFailure> {
    let mut header = (&mut *reader).take(HEADER_LIMIT);
    let mut line = String::new();
    header.read_line(&mut line).map_err(|_| BAD)?;
    let mut parts = line.strip_suffix("\r\n").ok_or(BAD)?.split(' ');
    let (method, path) = match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(method), Some(path), Some("HTTP/1.1"), None) => (method.to_owned(), path.to_owned()),
        _ => return Err(BAD),
    };
    let mut host = None;
    let mut length = None;
    let mut content_type = None;
    let mut destination = None;
    let mut envelope_version = None;
    let mut contract_version = None;
    let mut request_id = None;
    let mut correlation_id = None;
    loop {
        line.clear();
        header.read_line(&mut line).map_err(|_| BAD)?;
        let value = line.strip_suffix("\r\n").ok_or(BAD)?;
        if value.is_empty() {
            break;
        }
        let (name, value) = value.split_once(':').ok_or(BAD)?;
        if name.is_empty()
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^`_|~".contains(&byte))
            || value
                .bytes()
                .any(|byte| byte.is_ascii_control() && byte != b'\t')
        {
            return Err(BAD);
        }
        let value = value.trim_matches([' ', '\t']);
        match name.to_ascii_lowercase().as_str() {
            "host" if host.is_none() => host = Some(value.to_owned()),
            "content-length" if length.is_none() => {
                length = Some(value.parse::<usize>().map_err(|_| BAD)?)
            }
            "content-type" if content_type.is_none() => content_type = Some(value.to_owned()),
            "forge-destination" if destination.is_none() => destination = Some(value.to_owned()),
            "forge-envelope-version" if envelope_version.is_none() => {
                envelope_version = Some(value.to_owned())
            }
            "forge-contract-version" if contract_version.is_none() => {
                contract_version = Some(value.to_owned())
            }
            "forge-request-id" if request_id.is_none() => request_id = Some(value.to_owned()),
            "forge-correlation-id" if correlation_id.is_none() => {
                correlation_id = Some(value.to_owned())
            }
            "host" | "content-length" | "content-type" | "transfer-encoding" | "expect"
            | "origin" => return Err(BAD),
            name if name.starts_with("forge-") => return Err(BAD),
            _ => {}
        }
    }
    if host.as_deref() != Some("localhost") {
        return Err(BAD);
    }
    if path != PATH {
        return Err((404, "credential route not found"));
    }
    if method != "POST" {
        return Err((405, "method not allowed"));
    }
    if envelope_version.as_deref() != Some("1") || contract_version.as_deref() != Some("1") {
        return Err(BAD);
    }
    let kind = Kind::from_destination(destination.as_deref().ok_or(BAD)?)
        .ok_or((404, "credential destination not found"))?;
    let request_id = request_id.filter(|id| !id.contains(',')).ok_or(BAD)?;
    let mut header = Header::new(kind.route(), request_id).map_err(|_| BAD)?;
    if let Some(id) = correlation_id {
        if id.contains(',') {
            return Err(BAD);
        }
        header = header.with_correlation_id(id).map_err(|_| BAD)?;
    }
    let length = length.unwrap_or(0);
    if length > BODY_LIMIT {
        return Err((413, "credential request body too large"));
    }
    if length == 0 {
        return Err(BAD);
    }
    if content_type.as_deref() != Some("application/json") {
        return Err((415, "expected application/json"));
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).map_err(|_| BAD)?;

    let handoff = || Handoff::Directory(handoff_dir.to_path_buf());
    let payload = match kind {
        Kind::Create => {
            let input: CreateBody = decode(&body)?;
            Request::Create {
                name: input.name,
                ttl_days: input.ttl_days,
                scopes: Vec::new(),
                handoff: handoff(),
            }
        }
        Kind::List => {
            let ListBody {} = decode(&body)?;
            Request::List
        }
        Kind::Rotate => {
            let input: RotateBody = decode(&body)?;
            Request::Rotate {
                id: input.id,
                ttl_days: input.ttl_days,
                overlap_hours: input.overlap_hours,
                handoff: handoff(),
            }
        }
        Kind::FinishRotation => {
            let input: FinishRotationBody = decode(&body)?;
            Request::FinishRotation {
                id: input.id,
                rotation_id: input.rotation_id,
            }
        }
        Kind::Revoke => {
            let input: RevokeBody = decode(&body)?;
            Request::Revoke { id: input.id }
        }
    };
    Ok(Envelope::new(header, payload))
}

fn dispatch(envelope: Envelope<Request>, bridge: &CredentialBridge, ctx: &Context) -> (u16, Value) {
    let create = envelope.header.route() == &Kind::Create.route();
    match bridge
        .dispatch(envelope, ctx)
        .map(|response| response.payload)
    {
        Ok(Response::Issued {
            metadata,
            delivery: Delivery::File(path),
        }) => (
            if create { 201 } else { 200 },
            json!({"credential": metadata, "handoff_file": path}),
        ),
        Ok(Response::Listed(items)) => (200, json!({"credentials": items})),
        Ok(Response::Finished { retired_previous }) => {
            (200, json!({"retired_previous": retired_previous}))
        }
        Ok(Response::Revoked { metadata, .. }) => (200, json!({"credential": metadata})),
        Err(DispatchError::Admission(_)) => (403, json!({"error":"access denied"})),
        Err(DispatchError::Handler(error)) => {
            let status = match error {
                StoreError::Invalid(_) => 400,
                StoreError::Missing => 404,
                StoreError::Conflict(_) => 409,
                StoreError::Storage | StoreError::CommitUncertain => 500,
            };
            (status, json!({"error":error.to_string()}))
        }
        _ => (500, json!({"error":"credential dispatch failed"})),
    }
}

fn handle(
    mut socket: UnixStream,
    bridge: &CredentialBridge,
    ctx: &Context,
    handoff_dir: &Path,
) -> io::Result<()> {
    socket.set_read_timeout(Some(Duration::from_secs(3)))?;
    socket.set_write_timeout(Some(Duration::from_secs(3)))?;
    let (status, response) = match request(&mut BufReader::new(&socket), handoff_dir) {
        Ok(envelope) => dispatch(envelope, bridge, ctx),
        Err((status, error)) => (status, json!({"error":error})),
    };
    let reason = match status {
        200 => "OK",
        201 => "Created",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        _ => "Internal Server Error",
    };
    let response = response.to_string();
    write!(socket, "HTTP/1.1 {status} {reason}\r\n")?;
    if status == 405 {
        write!(socket, "Allow: POST\r\n")?;
    }
    write!(socket, "Content-Type: application/json\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len())
}

/// Run the admin adapter separately from the TCP MCP reader.
pub fn serve(socket: &Path, store: CredentialStore) -> io::Result<()> {
    let parent = socket
        .parent()
        .filter(|parent| socket.is_absolute() && parent != &Path::new("/"))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected an absolute admin socket path",
            )
        })?;
    let metadata = fs::symlink_metadata(parent)?;
    if !nix::unistd::geteuid().is_root()
        || !metadata.is_dir()
        || metadata.uid() != 0
        || metadata.mode() & 0o777 != 0o700
        || parent.canonicalize()? != parent
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "admin socket requires a root-owned 0700 directory",
        ));
    }
    for ancestor in parent.ancestors() {
        let info = fs::symlink_metadata(ancestor)?;
        if !info.is_dir() || info.uid() != 0 || info.mode() & 0o022 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "admin socket ancestors must be protected from other writers",
            ));
        }
    }
    let listener = UnixListener::bind(socket)?;
    fs::set_permissions(socket, Permissions::from_mode(0o600))?;
    let bridge = bridge();
    let mut ctx = Context::socket(store);
    for stream in listener.incoming() {
        let stream = stream?;
        let peer =
            nix::sys::socket::getsockopt(&stream, nix::sys::socket::sockopt::PeerCredentials)
                .ok()
                .map(|peer| peer.uid());
        ctx.set_peer_uid(peer);
        let _ = handle(stream, &bridge, &ctx, parent);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_rejects_unauthorized_and_mismatched_requests_before_store_io() {
        let never = Path::new("/not-used-by-rejected-credential-requests");
        let mut context = Context::socket(CredentialStore::new(
            never.join("tokens.json"),
            "irrelevant".into(),
        ));
        let bridge = bridge();
        let new = || Request::Create {
            name: "test".into(),
            ttl_days: 30,
            scopes: Vec::new(),
            handoff: Handoff::Directory(never.to_path_buf()),
        };
        let create = Header::new(Kind::Create.route(), "denied").unwrap();
        assert_eq!(
            dispatch(Envelope::new(create, new()), &bridge, &context).0,
            403
        );

        context.set_peer_uid(Some(0));
        let wrong = Header::new(Kind::List.route(), "wrong-route").unwrap();
        assert!(matches!(
            bridge.dispatch(Envelope::new(wrong, new()), &context),
            Err(DispatchError::PayloadMismatch(_))
        ));
        assert!(!never.exists());
    }

    fn parse(
        method: &str,
        destination: &str,
        body: &str,
    ) -> Result<Envelope<Request>, HttpFailure> {
        let (server, mut client) = UnixStream::pair().unwrap();
        write!(
            client,
            "{method} {PATH} HTTP/1.1\r\nHost: localhost\r\nForge-Destination: {destination}\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Request-Id: test\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ).unwrap();
        request(&mut BufReader::new(&server), Path::new("/unused"))
    }

    #[test]
    fn metadata_selects_a_single_typed_strategy() {
        let rotation = r#"{"payload":{"id":"aaaaaaaaaaaa"}}"#;
        let finish = r#"{"payload":{"id":"aaaaaaaaaaaa","rotation_id":"generation"}}"#;
        for (destination, body, kind) in [
            (
                "agent-credentials.create",
                r#"{"payload":{"name":"agent"}}"#,
                Kind::Create,
            ),
            ("agent-credentials.list", r#"{"payload":{}}"#, Kind::List),
            ("agent-credentials.rotate", rotation, Kind::Rotate),
            (
                "agent-credentials.finish-rotation",
                finish,
                Kind::FinishRotation,
            ),
            ("agent-credentials.revoke", rotation, Kind::Revoke),
        ] {
            let envelope = parse("POST", destination, body).unwrap();
            assert_eq!(envelope.header.route(), &kind.route());
            assert!(forge_core::ingress::Payload::kind(&envelope.payload) == kind);
        }
        assert!(matches!(
            parse("POST", "agent-credentials.rotate", finish),
            Err((400, _))
        ));
        assert!(matches!(
            parse("POST", "agent-credentials.finish-rotation", rotation),
            Err((400, _))
        ));
        assert!(matches!(
            parse("GET", "agent-credentials.list", r#"{"payload":{}}"#),
            Err((405, _))
        ));
        assert!(matches!(
            parse("POST", "agent-credentials.update", finish),
            Err((404, _))
        ));
        assert!(matches!(
            parse(
                "POST",
                "agent-credentials.revoke",
                r#"{"destination":"agent-credentials.rotate","payload":{"id":"aaaaaaaaaaaa"}}"#
            ),
            Err((400, _))
        ));
        for body in [
            r#"[["aaaaaaaaaaaa"]]"#,
            r#"{"payload":["aaaaaaaaaaaa"]}"#,
            r#"{"payload":{"id":"aaaaaaaaaaaa"},"payload":{"id":"bbbbbbbbbbbb"}}"#,
        ] {
            assert!(matches!(
                parse("POST", "agent-credentials.revoke", body),
                Err((400, _))
            ));
        }
    }

    #[test]
    fn http_admission_rejects_duplicate_framing_and_browser_origin() {
        for headers in [
            "Content-Length: 0\r\nContent-Length: 0\r\n",
            "Origin: https://example.test\r\n",
            "Forge-Destination: agent-credentials.list\r\n",
            "Transfer-Encoding: chunked\r\n",
        ] {
            let (server, mut client) = UnixStream::pair().unwrap();
            write!(
                client,
                "POST {PATH} HTTP/1.1\r\nHost: localhost\r\nForge-Destination: agent-credentials.list\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Request-Id: test\r\n{headers}\r\n"
            )
            .unwrap();
            assert!(matches!(
                request(&mut BufReader::new(&server), Path::new("/unused")),
                Err((400, _))
            ));
        }
    }
}
