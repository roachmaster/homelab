//! Mission Control's socket-activated TCP route to the K3s PostgreSQL Service.

use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::{Path, PathBuf};

use forge_clients::fs::{FsOps, FsRequest, FsResponse};
use forge_core::io_client::IoClient;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::K8sError;
use crate::mcp_release::{invalid, read_json, small_file};
use crate::port::{K3sRequest, K3sResponse, KubectlOutput};

const MANAGED: &str = "# Managed by Forge from the Mission Control PostgreSQL declaration.\n";
const SYSTEMD_DIR: &str = "/etc/systemd/system";
const SOCKET: &str = "forge-postgres-k3s-tcp.socket";
const SERVICE: &str = "forge-postgres-k3s-tcp.service";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnitAction {
    Verify(PathBuf),
    Reload,
    Start,
    Enable,
    RefreshProxy,
}

impl UnitAction {
    pub(crate) fn argv(&self) -> Result<Vec<String>, K8sError> {
        let systemctl = |args: &[&str]| {
            ["/usr/bin/systemctl", "--no-ask-password"]
                .into_iter()
                .chain(args.iter().copied())
                .map(str::to_owned)
                .collect()
        };
        Ok(match self {
            Self::Verify(stage) => {
                crate::validation::validate_no_parent_traversal("systemd staging", stage)?;
                [
                    "/usr/bin/systemd-analyze".into(),
                    "verify".into(),
                    stage.join(SOCKET).to_string_lossy().into_owned(),
                    stage.join(SERVICE).to_string_lossy().into_owned(),
                ]
                .to_vec()
            }
            Self::Reload => systemctl(&["daemon-reload"]),
            Self::Start => systemctl(&["start", SOCKET]),
            Self::Enable => systemctl(&["enable", SOCKET]),
            Self::RefreshProxy => systemctl(&["try-restart", SERVICE]),
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Values {
    host_tcp_forward: Declaration,
    service: Ports,
    config: PostgresConfig,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Declaration {
    listen: SocketAddrV4,
    source: Ipv4Addr,
    namespace: String,
    service: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ports {
    #[serde(rename = "type")]
    kind: String,
    port: u16,
    target_port: u16,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PostgresConfig {
    pg_hba_config: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Plan,
    Apply,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    listen: SocketAddrV4,
    backend: SocketAddrV4,
    namespace: String,
    service: String,
}

type Client<'a> = dyn IoClient<Request = K3sRequest, Response = K3sResponse, Error = K8sError> + 'a;

fn execute(
    client: &Client<'_>,
    request: K3sRequest,
    command: &str,
) -> Result<K3sResponse, K8sError> {
    let result = client.execute(request)?;
    if result.exit_code != 0 {
        return Err(K8sError::CommandFailed {
            command: command.into(),
            exit_code: result.exit_code,
            stderr: result.stderr,
        });
    }
    Ok(result)
}

fn inspect(
    client: &Client<'_>,
    declaration: &Declaration,
    resource: String,
    selector: Option<String>,
) -> Result<Value, K8sError> {
    let result = execute(
        client,
        K3sRequest::KubectlGet {
            resource,
            namespace: Some(declaration.namespace.clone()),
            all_namespaces: false,
            selector,
            output: Some(KubectlOutput::Json),
        },
        "inspect PostgreSQL Service",
    )?;
    read_json(&result.stdout)
}

fn has_port(ports: &Value, port: u16) -> bool {
    ports.as_array().is_some_and(|ports| {
        ports
            .iter()
            .any(|item| item["port"] == port && item["protocol"] == "TCP")
    })
}

fn discover(client: &Client<'_>, declaration: &Declaration) -> Result<Report, K8sError> {
    let service = inspect(
        client,
        declaration,
        format!("service/{}", declaration.service),
        None,
    )?;
    let spec = &service["spec"];
    let port = declaration.listen.port();
    let backend = spec["clusterIP"]
        .as_str()
        .and_then(|address| address.parse::<Ipv4Addr>().ok())
        .filter(Ipv4Addr::is_private)
        .ok_or_else(|| invalid("PostgreSQL has no private IPv4 ClusterIP"))?;
    if spec["type"] != "ClusterIP"
        || spec["selector"]["app.kubernetes.io/name"] != "postgres"
        || spec["selector"]["app.kubernetes.io/instance"] != declaration.service
        || spec["externalIPs"]
            .as_array()
            .is_some_and(|ips| !ips.is_empty())
        || !has_port(&spec["ports"], port)
    {
        return Err(invalid("unexpected PostgreSQL Service contract"));
    }
    let slices = inspect(
        client,
        declaration,
        "endpointslices".into(),
        Some(format!(
            "kubernetes.io/service-name={}",
            declaration.service
        )),
    )?;
    let ready = slices["items"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|slice| {
            has_port(&slice["ports"], port)
                && slice["endpoints"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|endpoint| {
                        endpoint["conditions"]["ready"] == true
                            && endpoint["targetRef"]["kind"] == "Pod"
                    })
        });
    if !ready {
        return Err(K8sError::NotReady(
            "PostgreSQL Service has no ready TCP endpoint".into(),
        ));
    }
    Ok(Report {
        listen: declaration.listen,
        backend: SocketAddrV4::new(backend, port),
        namespace: declaration.namespace.clone(),
        service: declaration.service.clone(),
    })
}

fn unit_files(report: &Report) -> [(&'static str, String); 2] {
    [
        (SOCKET, format!(
            "{MANAGED}[Unit]\nDescription=Local TCP socket for Forge PostgreSQL on K3s\n\n[Socket]\nListenStream={}\n\n[Install]\nWantedBy=sockets.target\n",
            report.listen
        )),
        (SERVICE, format!(
            "{MANAGED}[Unit]\nDescription=Forward PostgreSQL TCP to the K3s Service\nAfter=k3s.service {SOCKET}\nRequires={SOCKET}\n\n[Service]\nType=notify\nExecStart=/usr/lib/systemd/systemd-socket-proxyd --exit-idle-time=60s {}\nDynamicUser=yes\nNoNewPrivileges=yes\nProtectSystem=strict\nProtectHome=yes\nPrivateTmp=yes\nRestrictAddressFamilies=AF_INET AF_UNIX\n",
            report.backend
        )),
    ]
}

fn install(fs: &dyn FsOps, client: &Client<'_>, report: &Report) -> Result<(), K8sError> {
    let root = Path::new(SYSTEMD_DIR);
    let mut changed = Vec::new();
    for (name, contents) in unit_files(report) {
        let path = root.join(name);
        if fs.exists(path.clone())? {
            let current = small_file(fs, &path, 16 * 1024)?;
            if current == contents.as_bytes() {
                continue;
            }
            if !current.starts_with(MANAGED.as_bytes()) {
                return Err(invalid("refusing to replace an unmanaged systemd unit"));
            }
        }
        changed.push((name, contents));
    }
    let run = |action| {
        execute(
            client,
            K3sRequest::TcpForwardUnit(action),
            "configure PostgreSQL TCP forwarding",
        )
    };
    if !changed.is_empty() {
        let FsResponse::Path(stage) = fs.execute(FsRequest::CreateTempDir {
            parent: Some(root.into()),
            prefix: "forge-postgres-tcp".into(),
        })?
        else {
            return Err(K8sError::Io("expected systemd staging directory".into()));
        };
        let publish = || -> Result<(), K8sError> {
            for (name, contents) in unit_files(report) {
                fs.write_bytes(stage.join(name), contents.into_bytes())?;
            }
            run(UnitAction::Verify(stage.clone()))?;
            for (name, _) in &changed {
                fs.execute(FsRequest::Rename {
                    from: stage.join(name),
                    to: root.join(name),
                })?;
            }
            Ok(())
        };
        let result = publish();
        let cleanup = fs.execute(FsRequest::RemoveDirAll(stage));
        result?;
        cleanup?;
    }
    run(UnitAction::Reload)?;
    run(UnitAction::Start)?;
    run(UnitAction::Enable)?;
    if changed.iter().any(|(name, _)| *name == SERVICE) {
        run(UnitAction::RefreshProxy)?;
    }
    Ok(())
}

pub(crate) fn run(
    fs: &dyn FsOps,
    client: &Client<'_>,
    file: &Path,
    action: Action,
) -> Result<Report, K8sError> {
    let values: Values = serde_yaml_ng::from_slice(&small_file(fs, file, 32 * 1024)?)
        .map_err(|_| invalid("invalid PostgreSQL hostTcpForward declaration"))?;
    let declaration = values.host_tcp_forward;
    let hba = format!(
        "host forge_agent forge_gpu_worker,muse_events {}/32 scram-sha-256",
        declaration.source
    );
    if declaration.listen != SocketAddrV4::new(Ipv4Addr::LOCALHOST, 5432)
        || declaration.namespace != "database"
        || declaration.service != "postgres16"
        || !declaration.source.is_private()
        || values.service.kind != "ClusterIP"
        || values.service.port != 5432
        || values.service.target_port != 5432
        || !values
            .config
            .pg_hba_config
            .lines()
            .any(|line| line.trim() == hba)
    {
        return Err(invalid(
            "declaration must preserve the private PostgreSQL TCP route and SCRAM role rule",
        ));
    }
    if action == Action::Apply {
        let host = execute(client, K3sRequest::Hostname, "check TCP forward host")?;
        if host.stdout_str().trim() != "mission-control" {
            return Err(invalid(
                "the TCP forward can only be applied on Mission Control",
            ));
        }
    }
    let report = discover(client, &declaration)?;
    if action == Action::Apply {
        let sql = format!(
            r"
DO $forge$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_hba_file_rules WHERE error IS NOT NULL)
       OR NOT EXISTS (
           SELECT 1 FROM pg_hba_file_rules
           WHERE type = 'host' AND database = ARRAY['forge_agent']
             AND user_name = ARRAY['forge_gpu_worker', 'muse_events']
             AND address = '{}' AND netmask = '255.255.255.255'
             AND auth_method = 'scram-sha-256'
       ) THEN
        RAISE EXCEPTION 'the declared PostgreSQL SCRAM rule has not reached the target pod';
    END IF;
    IF NOT pg_reload_conf() THEN
        RAISE EXCEPTION 'PostgreSQL did not accept the configuration reload';
    END IF;
END
$forge$;
",
            declaration.source
        );
        execute(
            client,
            K3sRequest::PostgresSchema {
                database: "postgres".into(),
                pod: format!("{}-0", declaration.service),
                sql: sql.into_bytes(),
                budget: crate::port::PostgresSchemaBudget::Mutate,
            },
            "reload the declared PostgreSQL TCP authentication rule",
        )?;
        install(fs, client, &report)?;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_publish_only_the_declared_loopback_socket_and_cluster_ip() {
        let values: Values = serde_yaml_ng::from_str(include_str!(
            "../../../../resources/deploy/k8s/environments/mission-control/postgres16.yaml"
        ))
        .unwrap();
        let report = Report {
            listen: values.host_tcp_forward.listen,
            backend: "10.43.133.75:5432".parse().unwrap(),
            namespace: values.host_tcp_forward.namespace,
            service: values.host_tcp_forward.service,
        };

        let [(socket, socket_contents), (service, service_contents)] = unit_files(&report);
        assert_eq!(socket, "forge-postgres-k3s-tcp.socket");
        assert_eq!(service, "forge-postgres-k3s-tcp.service");
        let listeners: Vec<_> = socket_contents
            .lines()
            .filter(|line| line.starts_with("ListenStream="))
            .collect();
        assert_eq!(listeners, ["ListenStream=127.0.0.1:5432"]);
        assert!(service_contents.contains(
            "ExecStart=/usr/lib/systemd/systemd-socket-proxyd --exit-idle-time=60s 10.43.133.75:5432"
        ));
        let request = crate::k3s::args::build_k3s_process_request(
            &crate::config::K3sConfig::default(),
            &K3sRequest::TcpForwardUnit(UnitAction::Start),
        )
        .unwrap();
        assert_eq!(
            request.argv,
            ["/usr/bin/systemctl", "--no-ask-password", "start", socket]
        );
        assert_eq!(request.stdin, forge_clients::process::StdinPolicy::Null);
    }
}

#[cfg(test)]
#[path = "tcp_forward_test.rs"]
mod workflow_tests;
