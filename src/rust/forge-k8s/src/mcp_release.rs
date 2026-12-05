//! Restricted verifier provisioning and existing Cloudflare Tunnel origin updates.

use crate::error::K8sError;
use crate::port::{K3sRequest, K3sResponse, KubectlOutput};
use crate::validation::validate_dns_label;
use forge_clients::fs::{FsOps, FsRequest, FsResponse};
use forge_core::io_client::IoClient;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verifiers {
    pub namespace: String,
    pub name: String,
    pub file: PathBuf,
}

pub fn publish_verifiers(
    fs: &dyn FsOps,
    k3s: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    input: Verifiers,
) -> Result<(), K8sError> {
    validate_dns_label("namespace", &input.namespace)?;
    validate_dns_label("secret", &input.name)?;
    if input.name != "forge-mcp-verifiers" {
        return Err(invalid("expected the dedicated forge-mcp-verifiers Secret"));
    }
    let file = small_file(fs, &input.file, 128 * 1024)?;
    let contents =
        std::str::from_utf8(&file).map_err(|_| invalid("expected a Forge token verifier file"))?;
    let store: Value = serde_json::from_slice(&file)
        .map_err(|_| invalid("expected a Forge token verifier file"))?;
    if !verifier_store(&store) {
        return Err(invalid("expected a Forge token verifier file"));
    }
    let existing = k3s
        .execute(K3sRequest::KubectlGet {
            resource: format!("secret/{}", input.name),
            namespace: Some(input.namespace.clone()),
            all_namespaces: false,
            selector: None,
            output: Some(KubectlOutput::Json),
        })
        .map_err(|_| K8sError::Io("verifier Secret lookup failed".into()))?;
    if existing.exit_code == 0 {
        let managed = serde_json::from_slice::<Value>(&existing.stdout)
            .ok()
            .is_some_and(|doc| {
                doc.pointer("/metadata/labels/forge.thedevex.com~1managed")
                    .and_then(Value::as_str)
                    == Some("mcp-verifier")
            });
        if !managed {
            return Err(K8sError::Admission(
                "existing verifier Secret is owned by another controller".into(),
            ));
        }
    } else if !existing.stderr.contains("(NotFound)") {
        return Err(K8sError::Io("verifier Secret lookup failed".into()));
    }
    let manifest = json!({
        "apiVersion": "v1",
        "kind": "Secret",
        "metadata": {
            "namespace": input.namespace, "name": input.name,
            "labels": {"forge.thedevex.com/managed": "mcp-verifier"}
        },
        "type": "Opaque",
        "stringData": {"tokens.json": contents}
    });
    let response = k3s
        .execute(K3sRequest::KubectlApplyManifest {
            manifest_yaml: manifest.to_string(),
        })
        .map_err(|_| K8sError::Io("verifier Secret apply failed".into()))?;
    if response.exit_code != 0 {
        return Err(K8sError::Io("verifier Secret apply failed".into()));
    }
    Ok(())
}

fn verifier_store(store: &Value) -> bool {
    const RECORD_FIELDS: &[&str] = &[
        "id",
        "name",
        "sha256",
        "salt",
        "scopes",
        "created_at",
        "expires_at",
        "revoked_at",
        "rotated_at",
        "rotation_id",
        "rotation_finished_at",
        "previous",
    ];
    let hex = |value: &Value, length| {
        value.as_str().is_some_and(|s| {
            s.len() == length
                && s.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
    };
    let verifier = |record: &Value| {
        hex(&record["sha256"], 64) && record.get("salt").is_none_or(|salt| hex(salt, 32))
    };
    let mut ids = std::collections::BTreeSet::new();
    store.as_object().is_some_and(|root| root.len() == 2)
        && store["version"] == 1
        && store["tokens"].as_array().is_some_and(|tokens| {
            tokens.iter().all(|record| {
                record.as_object().is_some_and(|object| {
                    object
                        .keys()
                        .all(|key| RECORD_FIELDS.contains(&key.as_str()))
                }) && hex(&record["id"], 12)
                    && ids.insert(record["id"].as_str().unwrap_or_default())
                    && verifier(record)
                    && record["name"].is_string()
                    && record["scopes"].as_array().is_some_and(|scopes| {
                        !scopes.is_empty() && scopes.iter().all(|scope| scope == "read")
                    })
                    && record.get("previous").is_none_or(|previous| {
                        previous.as_object().is_some_and(|object| {
                            object
                                .keys()
                                .all(|key| ["sha256", "salt", "expires_at"].contains(&key.as_str()))
                        }) && previous["expires_at"].is_string()
                            && verifier(previous)
                    })
            })
        })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TunnelInput {
    pub file: PathBuf,
    pub token_file: PathBuf,
    pub provider_file: Option<PathBuf>,
    pub apply: bool,
    pub restore: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TunnelIdentity {
    access: AccessApplication,
    account: String,
    tunnel: String,
}

/// Per-application public identity recorded when the Access application is created.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccessApplication {
    team_name: String,
    audience: String,
}
impl AccessApplication {
    fn policy(&self) -> Result<Value, K8sError> {
        validate_dns_label("Cloudflare Access team", &self.team_name)?;
        if self.audience.len() != 64
            || !self
                .audience
                .bytes()
                .all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f'))
        {
            return Err(invalid("supply the MCP Access application's audience tag"));
        }
        Ok(json!({"required":true,"teamName":self.team_name,"audTag":[self.audience]}))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TunnelDeclaration {
    access: AccessApplication,
    account: String,
    tunnel: String,
    hostname: String,
    namespace: String,
    service: String,
    expected_origin: String,
    gateway_origin: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunnelReport {
    pub hostname: String,
    pub old_origin: String,
    pub desired_origin: String,
    pub changed: bool,
}

pub fn tunnel_origin(
    fs: &dyn FsOps,
    k3s: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    input: TunnelInput,
    allowed_namespaces: &[String],
) -> Result<TunnelReport, K8sError> {
    let declaration: TunnelDeclaration = if let Some(provider) = &input.provider_file {
        let plan = crate::load_balancer::Declaration::load(fs, &input.file, allowed_namespaces)?;
        let identity: TunnelIdentity = serde_yaml_ng::from_slice(&small_file(fs, provider, 8192)?)
            .map_err(|_| invalid("invalid Cloudflare tunnel identity file"))?;
        TunnelDeclaration {
            access: identity.access,
            account: identity.account,
            tunnel: identity.tunnel,
            hostname: plan.hostname,
            namespace: plan.namespace,
            service: plan.service,
            expected_origin: plan.fallback_origin,
            gateway_origin: plan.origin,
        }
    } else {
        serde_yaml_ng::from_slice(&small_file(fs, &input.file, 8192)?)
            .map_err(|_| invalid("invalid tunnel origin declaration"))?
    };
    declaration.access.policy()?;
    validate_dns_label("namespace", &declaration.namespace)?;
    validate_dns_label("service", &declaration.service)?;
    if !allowed_namespaces.contains(&declaration.namespace) {
        return Err(K8sError::Admission(
            "tunnel origin namespace is not allowed".into(),
        ));
    }
    if declaration.account.len() != 32
        || !declaration.account.bytes().all(|b| b.is_ascii_hexdigit())
        || declaration.account.bytes().all(|b| b == b'0')
        || declaration.tunnel.len() != 36
        || declaration
            .tunnel
            .split('-')
            .map(str::len)
            .ne([8, 4, 4, 4, 12])
        || !declaration
            .tunnel
            .bytes()
            .all(|b| b.is_ascii_hexdigit() || b == b'-')
        || declaration.hostname.split('.').count() < 2
        || declaration
            .hostname
            .split('.')
            .any(|part| validate_dns_label("hostname", part).is_err())
        || !declaration.expected_origin.starts_with("http://")
    {
        return Err(invalid(
            "invalid Cloudflare account, tunnel, hostname or expected origin",
        ));
    }
    let origin = declaration.gateway_origin.as_str();
    let ip = origin
        .strip_prefix("http://")
        .and_then(|s| s.strip_suffix(":8791"))
        .and_then(|s| s.parse::<Ipv4Addr>().ok())
        .filter(Ipv4Addr::is_private)
        .ok_or_else(|| invalid("gateway_origin must be a private IPv4 HTTP origin on port 8791"))?;
    if !input.restore {
        let service = get(
            k3s,
            &declaration.namespace,
            &format!("service/{}", declaration.service),
        )?;
        crate::load_balancer::verify_gateway_service(&service, ip, &declaration.hostname)?;
        let endpoints = get(
            k3s,
            &declaration.namespace,
            &format!("endpoints/{}", declaration.service),
        )?;
        let ready = endpoints["subsets"].as_array().is_some_and(|sets| {
            sets.iter().any(|set| {
                set["addresses"]
                    .as_array()
                    .is_some_and(|items| !items.is_empty())
            })
        });
        if !ready {
            return Err(K8sError::NotReady(
                "MCP gateway has no ready endpoints".into(),
            ));
        }
        if input.apply {
            probe_dispatch(&declaration.gateway_origin, &declaration.hostname)?;
        }
    }
    let token = small_file(fs, &input.token_file, 4096)?;
    let token = std::str::from_utf8(&token)
        .map_err(|_| invalid("invalid Cloudflare API token"))?
        .trim();
    if token.is_empty()
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    {
        return Err(invalid("invalid Cloudflare API token"));
    }
    let url = format!(
        "https://api.cloudflare.com/client/v4/accounts/{}/cfd_tunnel/{}/configurations",
        declaration.account, declaration.tunnel,
    );
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .into();
    let bearer = format!("Bearer {token}");
    reconcile_origin(
        declaration,
        input.apply,
        input.restore,
        || cloudflare(agent.get(&url).header("Authorization", &bearer).call()),
        |config| {
            let body = json!({"config": config}).to_string();
            cloudflare(
                agent
                    .put(&url)
                    .header("Authorization", &bearer)
                    .header("Content-Type", "application/json")
                    .send(body.as_bytes()),
            )
        },
    )
}

fn reconcile_origin(
    declaration: TunnelDeclaration,
    apply: bool,
    restore: bool,
    mut current: impl FnMut() -> Result<Value, K8sError>,
    replace: impl FnOnce(Value) -> Result<Value, K8sError>,
) -> Result<TunnelReport, K8sError> {
    let snapshot = current()?;
    let managed_origin = snapshot["ingress"].as_array().is_some_and(|rules| {
        rules
            .iter()
            .any(|r| r["hostname"] == declaration.hostname && r["path"] == DISPATCH_PATH)
    });
    let old_origin = if managed_origin {
        declaration.gateway_origin.clone()
    } else {
        declaration.expected_origin.clone()
    };
    let mut config = snapshot.clone();
    let needs_update = update_origin(&mut config, &declaration, restore)?;
    let changed = apply && needs_update;
    if changed {
        // Cloudflare replaces the configuration as a whole. A second read
        // detects a change made while this request was preparing its update.
        if current()? != snapshot {
            return Err(invalid(
                "the tunnel configuration changed during this operation",
            ));
        }
        let mut observed = replace(config)?;
        if update_origin(&mut observed, &declaration, restore)? {
            return Err(K8sError::HttpProbe(
                "Cloudflare returned a different tunnel route".into(),
            ));
        }
    }
    let desired = if restore {
        declaration.expected_origin
    } else {
        declaration.gateway_origin
    };
    Ok(TunnelReport {
        hostname: declaration.hostname,
        old_origin,
        desired_origin: desired,
        changed,
    })
}

fn probe_dispatch(origin: &str, hostname: &str) -> Result<(), K8sError> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(5)))
        .build()
        .into();
    let mut checked = agent
        .post(format!("{origin}{}", crate::load_balancer::DISPATCH))
        .header("Host", hostname)
        .header("Content-Type", "application/json")
        .send("{}")
        .map_err(|_| K8sError::NotReady("MCP dispatch is not reachable from this node".into()))?;
    let status = checked.status();
    let body = checked
        .body_mut()
        .with_config()
        .limit(1024)
        .read_to_vec()
        .ok()
        .and_then(|data| serde_json::from_slice::<Value>(&data).ok());
    if status != ureq::http::StatusCode::FORBIDDEN
        || body != Some(json!({"error":"ingress_identity_required"}))
    {
        return Err(K8sError::NotReady(
            "MCP origin did not require its Access application identity".into(),
        ));
    }
    Ok(())
}

fn cloudflare(
    response: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<Value, K8sError> {
    let mut response =
        response.map_err(|_| K8sError::HttpProbe("Cloudflare API unavailable".into()))?;
    if !response.status().is_success() {
        return Err(K8sError::HttpProbe(format!(
            "Cloudflare API rejected the request ({})",
            response.status().as_u16()
        )));
    }
    let raw = response
        .body_mut()
        .with_config()
        .limit(1024 * 1024)
        .read_to_vec()
        .map_err(|_| K8sError::Parse("unreadable Cloudflare configuration".into()))?;
    let mut value: Value = serde_json::from_slice(&raw)
        .map_err(|_| K8sError::Parse("unreadable Cloudflare configuration".into()))?;
    if value["success"] != true || !value["result"]["config"].is_object() {
        return Err(K8sError::Parse(
            "Cloudflare returned no tunnel configuration".into(),
        ));
    }
    Ok(value["result"]["config"].take())
}

const DISPATCH_PATH: &str = "^/forge/v1/dispatch$";

fn origin_options(rule: &mut Value) -> Result<&mut serde_json::Map<String, Value>, K8sError> {
    if rule["originRequest"].is_null() {
        rule["originRequest"] = json!({});
    }
    rule["originRequest"]
        .as_object_mut()
        .ok_or_else(|| invalid("invalid tunnel origin request settings"))
}

fn update_origin(
    config: &mut Value,
    declared: &TunnelDeclaration,
    restore: bool,
) -> Result<bool, K8sError> {
    let policy = declared.access.policy()?;
    let inherited = config.pointer("/originRequest/access").cloned();
    let rules = config
        .get_mut("ingress")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| invalid("the existing tunnel has no ingress rules"))?;
    let mut root = None;
    let mut managed = None;
    for (index, rule) in rules
        .iter()
        .enumerate()
        .filter(|(_, rule)| rule["hostname"] == declared.hostname)
    {
        match rule["path"].as_str() {
            None | Some("") => {
                if root.replace(index).is_some() || rule["service"] != declared.expected_origin {
                    return Err(invalid(
                        "the existing MCP fallback origin differs from the declaration",
                    ));
                }
            }
            Some(DISPATCH_PATH) => {
                if managed.replace(index).is_some() || rule["service"] != declared.gateway_origin {
                    return Err(invalid("an unmanaged Forge dispatch route already exists"));
                }
            }
            Some(_) => {
                return Err(invalid(
                    "review the existing path-specific rules before staging this hostname",
                ))
            }
        }
    }
    let root = root.ok_or_else(|| invalid("the tunnel has no matching MCP hostname fallback"))?;
    if !restore && managed.is_some_and(|index| index != 0) {
        return Err(invalid(
            "the managed dispatch rule is shadowed by earlier rules",
        ));
    }
    // cloudflared evaluates ingress in order, including catch-all and wildcard hosts.
    if rules[..root].iter().any(|r| match r["hostname"].as_str() {
        None | Some("") | Some("*") => true,
        Some(host) => host
            .strip_prefix("*.")
            .is_some_and(|suffix| declared.hostname.ends_with(&format!(".{suffix}"))),
    }) {
        return Err(invalid(
            "an earlier tunnel rule can shadow the protected MCP fallback",
        ));
    }
    let mut legacy = rules[root].clone();
    legacy["path"] = json!(DISPATCH_PATH);
    legacy["service"] = json!(declared.gateway_origin);
    let mut previous = legacy.clone();
    origin_options(&mut previous)?.insert("httpHostHeader".into(), json!(declared.hostname));
    let mut fallback = rules[root].clone();
    let options = origin_options(&mut fallback)?;
    if options
        .get("access")
        .or(inherited.as_ref())
        .is_some_and(|existing| existing != &policy)
    {
        return Err(invalid(
            "the fallback Access policy differs from the declared MCP application",
        ));
    }
    options.insert("access".into(), policy.clone());
    let mut desired = previous.clone();
    desired["originRequest"]["access"] = policy;
    let root_changed = rules[root] != fallback;
    if let Some(index) = managed {
        if rules[index] != desired && rules[index] != previous && rules[index] != legacy {
            return Err(invalid(
                "the dispatch rule differs from the Forge-managed route",
            ));
        }
        let changed = restore || root_changed || rules[index] != desired;
        rules[root] = fallback;
        if restore {
            rules.remove(index);
        } else {
            rules[index] = desired;
        }
        return Ok(changed);
    }
    rules[root] = fallback;
    if restore {
        return Ok(root_changed);
    }
    rules.insert(0, desired);
    Ok(true)
}

fn get(
    k3s: &impl IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError>,
    namespace: &str,
    resource: &str,
) -> Result<Value, K8sError> {
    let response = k3s.execute(K3sRequest::KubectlGet {
        resource: resource.into(),
        namespace: Some(namespace.into()),
        all_namespaces: false,
        selector: None,
        output: Some(KubectlOutput::Json),
    })?;
    if response.exit_code != 0 {
        return Err(K8sError::NotReady(format!("{resource} is unavailable")));
    }
    read_json(&response.stdout)
}

pub(crate) fn read_json(bytes: &[u8]) -> Result<Value, K8sError> {
    serde_json::from_slice(bytes).map_err(|_| K8sError::Parse("invalid Kubernetes response".into()))
}

pub(crate) fn small_file(fs: &dyn FsOps, path: &Path, limit: usize) -> Result<Vec<u8>, K8sError> {
    if !fs.is_file(path.to_path_buf())? {
        return Err(invalid("expected a regular input file"));
    }
    match fs.execute(FsRequest::FileLen(path.to_path_buf()))? {
        FsResponse::Len(len) if len <= limit as u64 => {}
        _ => return Err(invalid("input file exceeds the size limit")),
    }
    let contents = fs.read_bytes(path.to_path_buf())?;
    if contents.len() > limit {
        return Err(invalid("input file exceeds the size limit"));
    }
    Ok(contents)
}

pub(crate) fn invalid(message: &str) -> K8sError {
    K8sError::Validation(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_origin_probe_requires_the_exact_route_to_challenge() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpListener;

        for (response, content, success) in [
            (
                "403 Forbidden",
                r#"{"error":"ingress_identity_required"}"#,
                true,
            ),
            ("403 Forbidden", r#"{"error":"invalid_grant"}"#, false),
            (
                "401 Unauthorized\r\nWWW-Authenticate: Bearer realm=\"forge\"",
                "",
                false,
            ),
            ("200 OK", "", false),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let origin = format!("http://{}", listener.local_addr().unwrap());
            let thread = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&mut socket);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert_eq!(line, "POST /forge/v1/dispatch HTTP/1.1\r\n");
                let mut host = false;
                loop {
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                    host |= line.trim().eq_ignore_ascii_case("host: mcp.example.com");
                    assert!(!line.to_ascii_lowercase().starts_with("authorization:"));
                }
                assert!(host);
                let mut body = [0; 2];
                reader.read_exact(&mut body).unwrap();
                assert_eq!(&body, b"{}");
                write!(
                    socket,
                    "HTTP/1.1 {response}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{content}",content.len()
                )
                .unwrap();
            });
            assert_eq!(probe_dispatch(&origin, "mcp.example.com").is_ok(), success);
            thread.join().unwrap();
        }
    }

    #[test]
    fn stages_only_the_dispatch_path_and_preserves_the_existing_origin() {
        let mut config = json!({"ingress": [
            {"hostname": "mcp.example.com", "service": "http://localhost:8791", "originRequest": {"httpHostHeader": "localhost:8791", "noHappyEyeballs": true}},
            {"hostname": "other.example.com", "service": "http://localhost:1234"},
            {"service": "http_status:404"}
        ], "warp-routing": {"enabled":false}});
        config["ingress"][0]["originRequest"]["access"] =
            json!({"required":true,"teamName":"fixture-team","audTag":["a".repeat(64)]});
        let original = config.clone();
        let declaration = TunnelDeclaration {
            access: AccessApplication {
                team_name: "fixture-team".into(),
                audience: "a".repeat(64),
            },
            hostname: "mcp.example.com".into(),
            gateway_origin: "http://10.43.0.241:8791".into(),
            expected_origin: "http://localhost:8791".into(),
            account: String::new(),
            tunnel: String::new(),
            namespace: String::new(),
            service: String::new(),
        };
        assert!(update_origin(&mut config, &declaration, false).unwrap());
        assert_eq!(config["ingress"][0]["path"], DISPATCH_PATH);
        assert_eq!(config["ingress"][0]["service"], declaration.gateway_origin);
        assert_eq!(
            config["ingress"][0]["originRequest"]["httpHostHeader"],
            "mcp.example.com"
        );
        assert_eq!(
            config["ingress"][0]["originRequest"]["noHappyEyeballs"],
            true
        );
        let mut modified = config.clone();
        modified["ingress"][0]["originRequest"]["noHappyEyeballs"] = json!(false);
        assert!(update_origin(&mut modified, &declaration, true).is_err());
        assert_eq!(config["ingress"][1], original["ingress"][0]);
        assert_eq!(config["ingress"][2], original["ingress"][1]);
        assert!(!update_origin(&mut config, &declaration, false).unwrap());
        assert!(update_origin(&mut config, &declaration, true).unwrap());
        assert_eq!(config, original);
        assert!(!update_origin(&mut config, &declaration, true).unwrap());
    }
}

#[cfg(test)]
#[path = "tunnel_reconcile_test.rs"]
mod tunnel_reconcile_tests;
