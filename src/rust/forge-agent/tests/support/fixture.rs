//! Disposable project trees and ephemeral credentials. Nothing is installed.
use super::harness::{binary, run, Server};
use rcgen::{
    BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use serde_json::{json, Value};
use std::{
    fs,
    net::SocketAddr,
    path::PathBuf,
    process::Output,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

static SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub struct Fixture {
    pub root: PathBuf,
    pub project: PathBuf,
}
impl Fixture {
    pub fn new() -> Self {
        let id = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "forge-agent-process-{}-{id}-{stamp}",
            std::process::id()
        ));
        fs::create_dir(&root).expect("create unique owned fixture");
        let fixture = Self {
            project: root.join("workspace"),
            root,
        };
        fs::create_dir(&fixture.project).unwrap();
        fs::create_dir(fixture.project.join("src")).unwrap();
        fs::write(fixture.project.join("src/lib.rs"), b"pub struct Widget;\npub trait View { fn show(&self); }\nimpl View for Widget { fn show(&self) {} }\npub fn inspect_me() {}\n").unwrap();
        fs::write(
            fixture.project.join("README.md"),
            b"A trusted process-test project.\n",
        )
        .unwrap();
        fs::create_dir(fixture.project.join("target")).unwrap();
        fs::write(fixture.project.join("target/excluded.rs"), b"not Rust").unwrap();
        fixture.certificates();
        fixture
    }
    fn certificates(&self) {
        let mut ca = CertificateParams::new(Vec::<String>::new()).unwrap();
        ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        ca.key_usages = vec![
            KeyUsagePurpose::KeyCertSign,
            KeyUsagePurpose::DigitalSignature,
        ];
        let key = KeyPair::generate().unwrap();
        let certificate = ca.self_signed(&key).unwrap();
        self.write("ca.der", certificate.der());
        let issuer = Issuer::new(ca, key);
        for (name, usage, dns) in [
            ("server", ExtendedKeyUsagePurpose::ServerAuth, "localhost"),
            ("client", ExtendedKeyUsagePurpose::ClientAuth, "reader"),
            (
                "stranger",
                ExtendedKeyUsagePurpose::ClientAuth,
                "other-reader",
            ),
        ] {
            let mut params = CertificateParams::new(vec![dns.into()]).unwrap();
            params.extended_key_usages = vec![usage];
            params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
            let key = KeyPair::generate().unwrap();
            let certificate = params.signed_by(&key, &issuer).unwrap();
            self.write(&format!("{name}.der"), certificate.der());
            let path = self.write(&format!("{name}.key.der"), &key.serialize_der());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
            }
            #[cfg(not(unix))]
            let _ = path;
        }
    }
    pub fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.root.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }
    pub fn config(&self, name: &str, value: &Value) -> PathBuf {
        self.write(name, &serde_json::to_vec(value).unwrap())
    }
    pub fn credentials(&self, name: &str) -> Value {
        json!({"chain":[self.root.join(format!("{name}.der"))],
               "key":self.root.join(format!("{name}.key.der")),
               "roots":[self.root.join("ca.der")]})
    }
    pub fn limits(&self) -> Value {
        // Match production defaults for happy paths; dedicated deadline tests
        // override this explicitly instead of racing normal work against 1s.
        json!({"request_bytes":4096,"response_bytes":4*1024*1024,"timeout_ms":5000,"poll_ms":50})
    }
    pub fn server_config(&self) -> Value {
        json!({"mode":"server", "bind":"127.0.0.1:0", "node":"test-node", "incarnation":"test-host",
            "allow_non_loopback":false, "credentials":self.credentials("server"),
            "peers":[{"certificate":self.root.join("client.der"),"subject":"reader","node_info":true,"projects":["workspace"]}],
            "projects":[{"alias":"workspace","root":self.project}], "limits":self.limits()})
    }
    pub fn client_config(&self, address: SocketAddr) -> Value {
        json!({"mode":"client", "credentials":self.credentials("client"),
            "nodes":[{"name":"lab","address":address,"server_name":"localhost","node":"test-node","incarnation":"test-host"}],
            "limits":self.limits()})
    }
    pub fn start(&self, config: &Value, max_connections: Option<usize>) -> Server {
        let path = self.config("server.json", config);
        Server::start(&path, max_connections)
    }
    pub fn client(&self, config: &Value, operation: &str, alias: Option<&str>) -> Output {
        let path = self.config("client.json", config);
        let mut command = binary();
        command
            .arg(operation)
            .arg("--config")
            .arg(path)
            .args(["--node", "lab"]);
        if let Some(alias) = alias {
            command.args(["--project", alias]);
        }
        run(command, Duration::from_secs(10))
    }
    #[cfg(unix)]
    pub fn tls(
        &self,
        address: SocketAddr,
    ) -> rustls::StreamOwned<rustls::ClientConnection, std::net::TcpStream> {
        use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName};
        use std::sync::Arc;
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(CertificateDer::from(
                fs::read(self.root.join("ca.der")).unwrap(),
            ))
            .unwrap();
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_client_auth_cert(
            vec![CertificateDer::from(
                fs::read(self.root.join("client.der")).unwrap(),
            )],
            PrivatePkcs8KeyDer::from(fs::read(self.root.join("client.key.der")).unwrap()).into(),
        )
        .unwrap();
        let connection = rustls::ClientConnection::new(
            Arc::new(config),
            ServerName::try_from("localhost").unwrap(),
        )
        .unwrap();
        let socket =
            std::net::TcpStream::connect_timeout(&address, Duration::from_secs(2)).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut stream = rustls::StreamOwned::new(connection, socket);
        while stream.conn.is_handshaking() {
            stream.conn.complete_io(&mut stream.sock).unwrap();
        }
        stream
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // Only this newly created, uniquely named fixture is removed.
        let _ = fs::remove_dir_all(&self.root);
    }
}
