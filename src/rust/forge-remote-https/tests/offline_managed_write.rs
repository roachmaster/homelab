//! Offline integration tests for `forge-remote-https` gateway limits, `NodeCodec`,
//! and (`managed-writes` feature) `ManagedCodec` + `register_managed_write_client`.

use forge_core::ingress::{Envelope, Header, Response, RouteKey};
use forge_remote::{NodeCall, NodeCommand, NodeInfo, NodeReply, RemoteError, Target};
use forge_remote_https::gateway::{GatewayCodec, GatewayLimits, NodeCodec, RequestMetadata};
use forge_remote_https::{register_client, ClientConfig, Credentials, Limits};

fn sample_header(dest: &str, ver: u16, req_id: &str) -> Header {
    Header::new(RouteKey::new(dest, ver).unwrap(), req_id).unwrap()
}

fn sample_target() -> Target {
    Target::new("node-1", "inc-1").unwrap()
}

#[test]
fn gateway_limits_and_node_codec_validate_offline() {
    assert!(GatewayLimits::default().validate().is_ok());
    let mut bad = GatewayLimits::default();
    bad.max_request_bytes = 10;
    assert!(bad.validate().is_err());

    let bad_cfg = ClientConfig::MutualTls {
        address: "127.0.0.1:0".parse().unwrap(),
        server_name: "bad name with spaces".into(),
        target: sample_target(),
        roots: vec![],
        credentials: Credentials {
            certificate_chain: vec![],
            private_key_pkcs8: vec![],
        },
        limits: Limits {
            max_body_bytes: 10,
            connection_timeout: std::time::Duration::from_secs(5),
        },
    };
    assert!(register_client("client", bad_cfg).is_err());

    let codec = NodeCodec;
    let header = sample_header("node.info", 1, "req-n1");
    let meta = RequestMetadata {
        target: sample_target(),
        header: header.clone(),
        expires_unix_ms: 1_000_000,
    };
    assert!(codec.decode(meta, b"{bad").is_err());
    let err_encoded = codec.encode(Err(RemoteError::Forbidden), 4096).unwrap();
    assert!(!err_encoded.is_empty());

    let call = NodeCall {
        target: sample_target(),
        request: Envelope::new(header.clone(), NodeCommand::Info),
        expires_unix_ms: 1_000_000,
    };
    assert_eq!(call.target.node(), "node-1");

    let reply = NodeReply {
        responder: sample_target(),
        response: Response {
            header: (&header).into(),
            payload: NodeInfo {
                node: "node-1".into(),
                target_os: "linux".into(),
                target_arch: "x86_64".into(),
            },
        },
    };
    let ok_encoded = codec.encode(Ok(reply), 4096).unwrap();
    assert!(!ok_encoded.is_empty());
}

#[cfg(feature = "managed-writes")]
#[test]
fn managed_codec_decode_encode_and_client_registration_cover_valid_and_error_paths() {
    use forge_ide::managed_edit::{
        ManagedCommand, ManagedResponse, ManagedWriteRequest, IDE_MANAGED_WRITE,
    };
    use forge_remote_https::managed_write::{
        register_managed_write_client, ManagedCall, ManagedCodec, ManagedReply,
    };
    let codec = ManagedCodec;
    let req = ManagedWriteRequest {
        project: "homelab".into(),
        command: ManagedCommand::Status {
            owner: "leonardo".into(),
            operation: "op-1".into(),
        },
    };
    let raw = serde_json::to_vec(&req).unwrap();
    let header = sample_header(IDE_MANAGED_WRITE, 1, "req-1");
    let meta = RequestMetadata {
        target: sample_target(),
        header: header.clone(),
        expires_unix_ms: 9_999_999,
    };

    let decoded: ManagedCall = codec.decode(meta.clone(), &raw).unwrap();
    assert_eq!(decoded.target, sample_target());
    assert_eq!(decoded.expires_unix_ms, 9_999_999);

    let bad_route = RequestMetadata {
        target: sample_target(),
        header: sample_header("ide.other", 1, "req-2"),
        expires_unix_ms: 1000,
    };
    assert_eq!(
        codec.decode(bad_route, &raw).err(),
        Some(RemoteError::UnknownRoute)
    );

    let bad_ver = RequestMetadata {
        target: sample_target(),
        header: sample_header(IDE_MANAGED_WRITE, 2, "req-3"),
        expires_unix_ms: 1000,
    };
    assert_eq!(
        codec.decode(bad_ver, &raw).err(),
        Some(RemoteError::UnknownRoute)
    );

    let big = vec![b' '; 65_537];
    assert_eq!(
        codec.decode(meta.clone(), &big).err(),
        Some(RemoteError::Limit)
    );

    assert_eq!(
        codec.decode(meta.clone(), b"{not json").err(),
        Some(RemoteError::InvalidRequest)
    );
    let bad_proj = serde_json::to_vec(&ManagedWriteRequest {
        project: "bad/alias".into(),
        command: ManagedCommand::Status {
            owner: "leonardo".into(),
            operation: "op-2".into(),
        },
    })
    .unwrap();
    assert_eq!(
        codec.decode(meta, &bad_proj).err(),
        Some(RemoteError::InvalidRequest)
    );

    let reply = ManagedReply {
        responder: sample_target(),
        response: Response {
            header: (&header).into(),
            payload: ManagedResponse::Status { receipt: None },
        },
    };
    let ok_bytes = codec.encode(Ok(reply), 4096).unwrap();
    let ok_val: serde_json::Value = serde_json::from_slice(&ok_bytes).unwrap();
    assert_eq!(ok_val["wire_version"], serde_json::json!(1));
    assert_eq!(ok_val["result"]["outcome"], serde_json::json!("success"));

    let err_bytes = codec.encode(Err(RemoteError::Forbidden), 4096).unwrap();
    let err_val: serde_json::Value = serde_json::from_slice(&err_bytes).unwrap();
    assert_eq!(err_val["result"]["outcome"], serde_json::json!("error"));

    assert_eq!(
        codec.encode(Err(RemoteError::Forbidden), 4).err(),
        Some(RemoteError::Limit)
    );

    let bad_cfg = ClientConfig::MutualTls {
        address: "127.0.0.1:0".parse().unwrap(),
        server_name: "bad host".into(),
        target: sample_target(),
        roots: vec![],
        credentials: Credentials {
            certificate_chain: vec![],
            private_key_pkcs8: vec![],
        },
        limits: Limits {
            max_body_bytes: 10,
            connection_timeout: std::time::Duration::from_secs(5),
        },
    };
    assert!(register_managed_write_client("mw", bad_cfg).is_err());
}
