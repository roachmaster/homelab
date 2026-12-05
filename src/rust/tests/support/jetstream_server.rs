//! Isolated JetStream listener, generated credentials and owned on-disk store for protected suites.
use forge_clients::jetstream::Credentials;
use forge_clients::process::{
    Config as ProcessConfig, EnvPolicy, ProcessHandle, ProcessService, ProcessSessionConfig,
    ProcessSessionOps, StreamSpawnRequest, SystemProcessClient, SystemProcessSession,
};
use forge_core::task::Task;
use forge_k8s::{
    config::K8sConfig,
    helm::{
        parse::parse_rendered_documents,
        tasks::{HelmTemplateInput, HelmTemplateTask},
    },
    port::CliHelmClient,
};
use std::{
    collections::BTreeMap,
    fs,
    net::SocketAddr,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub struct Broker {
    dir: PathBuf,
    child: Option<Box<dyn ProcessHandle>>,
    passwords: BTreeMap<String, String>,
}
impl Drop for Broker {
    fn drop(&mut self) {
        let stopped = self.child.as_mut().is_none_or(|p| {
            p.terminate_and_reap(Duration::from_secs(2), Duration::from_secs(5))
                .unwrap_or(false)
        });
        if stopped {
            fs::remove_dir_all(&self.dir).expect("clean owned broker store");
        } else if !std::thread::panicking() {
            panic!("disposable JetStream stop is unconfirmed");
        }
    }
}
impl Broker {
    pub fn start() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .canonicalize()
            .unwrap();
        let mut helm = K8sConfig::default().helm;
        helm.chart_root = root.join("deploy/k8s/charts");
        helm.kubeconfig_path = None;
        let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
            ProcessConfig::default(),
        )));
        let result = HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, process))
            .run(HelmTemplateInput {
                release: "forge-jetstream".into(),
                namespace: "cicd".into(),
                chart_dir: "forge-jetstream".into(),
                values_files: vec![
                    root.join("deploy/k8s/environments/mission-control/forge-jetstream.yaml")
                ],
                set_values: Default::default(),
                set_string_values: Default::default(),
            })
            .unwrap();
        let docs = parse_rendered_documents(&result.manifest_yaml).unwrap();
        let template = docs.iter().find(|d| d["kind"] == "ConfigMap").unwrap()["data"]
            ["nats-server.conf"]
            .as_str()
            .unwrap();
        let dir = std::env::temp_dir().join(format!(
            "forge-js-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let mut b = Self {
            dir,
            child: None,
            passwords: BTreeMap::new(),
        };
        let mut config = template
            .replace("0.0.0.0:4222", "127.0.0.1:-1")
            .replace("http: \"127.0.0.1:8222\"", "")
            .replace("\"/data/jetstream\"", "\"store\"");
        assert!(
            config.contains("listen: \"127.0.0.1:-1\"")
                && config.contains("store_dir: \"store\"")
                && !config.contains("0.0.0.0")
                && !config.contains("8222")
        );
        config.push_str("\nports_file_dir: \".\"\n");
        fs::write(b.dir.join("server.conf"), config).unwrap();
        for d in docs.iter().filter(|d| d["kind"] == "Secret") {
            let name = d["metadata"]["name"]
                .as_str()
                .unwrap()
                .strip_prefix("forge-jetstream-")
                .unwrap();
            // Rendering generates fresh random bytes; we use the printable encoding as this fixture's password.
            let password = d["data"]["password"].as_str().unwrap();
            b.passwords.insert(name.to_owned(), password.into());
        }
        b.resume();
        b
    }
    /// Stop the owned process and retire its ephemeral port record.
    pub fn pause(&mut self) {
        let child = self.child.as_mut().expect("owned broker must be running");
        assert!(
            child
                .terminate_and_reap(Duration::from_secs(2), Duration::from_secs(5))
                .unwrap(),
            "broker stop must be confirmed"
        );
        self.child = None;
        for file in fs::read_dir(&self.dir).unwrap() {
            let file = file.unwrap();
            if file.path().extension().is_some_and(|x| x == "ports") {
                fs::remove_file(file.path()).unwrap();
            }
        }
    }
    /// Reopen the same durable store with the original generated identities.
    pub fn resume(&mut self) {
        assert!(self.child.is_none());
        let env = self
            .passwords
            .iter()
            .map(|(name, pw)| {
                (
                    format!(
                        "FORGE_JS_{}_PASSWORD",
                        name.replace('-', "_").to_ascii_uppercase()
                    ),
                    pw.clone(),
                )
            })
            .collect();
        self.child = Some(
            SystemProcessSession::new(ProcessSessionConfig)
                .spawn(StreamSpawnRequest {
                    argv: vec![
                        "/usr/local/bin/nats-server".into(),
                        "-c".into(),
                        "server.conf".into(),
                    ],
                    cwd: Some(self.dir.clone()),
                    env: EnvPolicy::Cleared {
                        retain: vec![],
                        set: env,
                    },
                    piped_stdin: false,
                    credentials: None,
                })
                .expect("protected runner requires the qualified nats-server binary"),
        );
    }
    pub fn endpoint(&mut self) -> String {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(
                self.child.as_mut().unwrap().try_wait().unwrap().is_none(),
                "fixture broker exited before reporting an endpoint"
            );
            for file in fs::read_dir(&self.dir).unwrap().flatten() {
                if file.path().extension().is_some_and(|e| e == "ports") {
                    if let Ok(v) =
                        serde_json::from_slice::<serde_json::Value>(&fs::read(file.path()).unwrap())
                    {
                        let uri = v["nats"][0]
                            .as_str()
                            .expect("owned NATS listening endpoint");
                        let address: SocketAddr =
                            uri.strip_prefix("nats://").unwrap().parse().unwrap();
                        assert!(address.ip().is_loopback() && address.port() != 0);
                        return uri.to_owned();
                    }
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for the owned broker listener"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    pub fn credentials(&self, user: &str) -> Credentials {
        Credentials {
            username: user.into(),
            password: self.passwords[user].clone(),
        }
    }
}
