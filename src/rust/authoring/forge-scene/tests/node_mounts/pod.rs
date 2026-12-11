//! Execute the rendered Pod's ordered argv and volume mounts in disposable Linux namespaces.
//! The OS supplies cp, sha256sum and mount permissions. A real Kubelet owns the protected smoke.
use forge_clients::process::{Config, ProcessResponse, ProcessService, SystemProcessClient};
use forge_core::task::Task;
use forge_k8s::config::K8sConfig;
use forge_k8s::helm::parse::parse_rendered_documents;
use forge_k8s::helm::tasks::{HelmTemplateInput, HelmTemplateTask};
use forge_k8s::port::CliHelmClient;
use forge_work::canonical::sha256_hex;
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use uuid::Uuid;

pub(super) struct Pod {
    pub spec: Value,
    pub root: PathBuf,
    pub digest: String,
    process: Arc<ProcessService>,
    sources: std::collections::BTreeMap<String, PathBuf>,
}

pub(super) struct Observation {
    pub name: String,
    pub result: ProcessResponse,
}

fn string(value: &Value) -> &str {
    value.as_str().expect("rendered manifest string")
}

pub(super) fn checkout() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .unwrap()
}

fn render(
    release: &str,
    namespace: &str,
    process: &Arc<ProcessService>,
    set_values: std::collections::BTreeMap<String, String>,
    set_string_values: std::collections::BTreeMap<String, String>,
) -> (Value, Value) {
    let mut helm = K8sConfig::default().helm;
    helm.chart_root = checkout().join("src/resources/deploy/k8s/charts");
    helm.kubeconfig_path = None;
    let rendered = HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, process.clone()))
        .run(HelmTemplateInput {
            release: release.into(),
            namespace: namespace.into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![checkout().join(format!(
                "src/resources/deploy/k8s/environments/mission-control/{release}.yaml"
            ))],
            set_string_values,
            set_values,
        })
        .expect("render Mission Control runtime declaration");
    let docs: Vec<Value> = parse_rendered_documents(&rendered.manifest_yaml)
        .unwrap()
        .into_iter()
        .map(|doc| serde_json::to_value(doc).unwrap())
        .collect();
    let resource = |kind| {
        docs.iter()
            .find(|r| r["kind"] == kind && r["metadata"]["name"] == release)
            .unwrap()
    };
    let spec = resource("Deployment")["spec"]["template"]["spec"].clone();
    let config = resource("ConfigMap")["data"].clone();
    (spec, config)
}

impl Default for Pod {
    fn default() -> Self {
        let root = std::env::temp_dir().join(format!("forge-node-stage-{}", Uuid::new_v4()));
        let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
            Config::default(),
        )));
        let digest = sha256_hex(&fs::read("/usr/bin/echo").unwrap());
        let (spec, config) = render(
            "forge-pg-proxy",
            "database",
            &process,
            [("release.owned".into(), "false".into())].into(),
            [
                (
                    "release.commit".into(),
                    "48f17e71533d4337de8dbbe26de58061c55f329c".into(),
                ),
                (
                    "release.binaryPath".into(),
                    "/opt/homelab-forge/releases/forge-runtime-48f17e71533d4337de8dbbe26de58061c55f329c/bin/forge-pg-proxy".into(),
                ),
                ("release.sha256".into(), digest.clone()),
            ]
            .into(),
        );
        for name in [
            "runtime",
            "declaration",
            "private",
            "configuration-input",
            "database-socket",
        ] {
            fs::create_dir_all(root.join(name)).unwrap();
        }
        fs::copy("/usr/bin/echo", root.join("release")).unwrap();
        fs::write(
            root.join("declaration/checksum"),
            string(&config["checksum"]),
        )
        .unwrap();
        fs::write(
            root.join("configuration-input/config.json"),
            string(&config["config.json"]),
        )
        .unwrap();
        fs::write(root.join("configuration-input/operator.token"), "fixture").unwrap();
        Self {
            sources: [
                "runtime",
                "declaration",
                "private",
                "configuration-input",
                "database-socket",
                "release",
            ]
            .into_iter()
            .map(|name| (name.to_owned(), root.join(name)))
            .collect(),
            spec,
            root,
            digest,
            process,
        }
    }
}

impl Drop for Pod {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Pod {
    /// Project the portal's actual hostPath tree into an owned disposable host.
    pub(super) fn portal() -> Self {
        let root = std::env::temp_dir().join(format!("forge-portal-receipts-{}", Uuid::new_v4()));
        let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
            Config::default(),
        )));
        let (spec, _) = render(
            "forge-portal",
            "mission-control",
            &process,
            Default::default(),
            Default::default(),
        );
        let mut sources = std::collections::BTreeMap::new();
        for volume in spec["volumes"].as_array().unwrap() {
            let name = string(&volume["name"]);
            let path = if let Some(path) = volume["hostPath"]["path"].as_str() {
                let relative = Path::new(path).strip_prefix("/").unwrap();
                assert!(relative
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_))));
                let path = root.join("host").join(relative);
                match string(&volume["hostPath"]["type"]) {
                    "File" => {
                        fs::create_dir_all(path.parent().unwrap()).unwrap();
                        fs::write(&path, b"disposable host file").unwrap();
                    }
                    "Directory" => fs::create_dir_all(&path).unwrap(),
                    kind => panic!("unsupported portal hostPath type {kind}"),
                }
                path
            } else if volume.get("persistentVolumeClaim").is_some()
                || volume["emptyDir"].is_object()
                || volume["configMap"].is_object()
            {
                let path = root.join("volumes").join(name);
                fs::create_dir_all(&path).unwrap();
                path
            } else {
                panic!("unsupported portal volume {volume}");
            };
            assert!(sources.insert(name.to_owned(), path).is_none());
        }
        Self {
            spec,
            root,
            process,
            sources,
            digest: String::new(),
        }
    }

    pub fn init(&self) -> &[Value] {
        self.spec["initContainers"].as_array().unwrap()
    }
    pub fn role(&self) -> &Value {
        self.spec["containers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "forge")
            .unwrap()
    }

    /// Run one container declared in the template; the optional argv is used only for OS permission probes.
    pub fn run(
        &self,
        container: &Value,
        probe: Option<&[&str]>,
    ) -> Result<ProcessResponse, String> {
        let context = &self.spec["securityContext"];
        let uid = context["runAsUser"].as_u64().ok_or("missing runAsUser")?;
        let gid = context["runAsGroup"].as_u64().ok_or("missing runAsGroup")?;
        let security = &container["securityContext"];
        if uid == 0
            || context["runAsNonRoot"] != true
            || security["allowPrivilegeEscalation"] != false
            || security["capabilities"]["drop"] != serde_json::json!(["ALL"])
        {
            return Err("unexpected role privilege boundary".into());
        }
        let mut call = self
            .process
            .call("bwrap")
            .args(["--die-with-parent", "--unshare-all", "--clearenv", "--uid"])
            .arg(uid.to_string())
            .arg("--gid")
            .arg(gid.to_string())
            .args([
                "--cap-drop",
                "ALL",
                "--ro-bind",
                "/usr",
                "/usr",
                "--symlink",
                "usr/bin",
                "/bin",
                "--symlink",
                "usr/lib",
                "/lib",
                "--symlink",
                "usr/lib64",
                "/lib64",
                "--setenv",
                "LC_ALL",
                "C",
            ]);
        for mount in container["volumeMounts"]
            .as_array()
            .ok_or("missing mounts")?
        {
            let volume = string(&mount["name"]);
            if mount.get("subPath").is_some() {
                return Err(format!("unsupported mount subPath: {mount}"));
            }
            let source = self
                .sources
                .get(volume)
                .ok_or_else(|| format!("unknown rendered volume {volume}"))?;
            call = call
                .arg(if mount["readOnly"] == true {
                    "--ro-bind"
                } else {
                    "--bind"
                })
                .arg(source.to_string_lossy().into_owned())
                .arg(string(&mount["mountPath"]));
        }
        if security["readOnlyRootFilesystem"] == true {
            call = call.args(["--remount-ro", "/"]);
        }
        let vars = container["env"].as_array().into_iter().flatten();
        let mut argv: Vec<String> = container["command"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(container["args"].as_array().into_iter().flatten())
            .map(|arg| string(arg).to_owned())
            .collect();
        for var in vars {
            let key = string(&var["name"]);
            let v = string(&var["value"]);
            call = call.args(["--setenv", key, v]);
            for arg in &mut argv {
                *arg = arg.replace(&format!("$({key})"), v);
            }
        }
        if let Some(probe) = probe {
            argv = probe.iter().map(|a| a.to_string()).collect();
        }
        let result = call
            .arg("--")
            .args(argv)
            .execute()
            .map_err(|e| e.to_string())?;
        if result.timed_out || !result.cleanup_confirmed {
            return Err("namespace process did not stop cleanly".into());
        }
        Ok(result)
    }

    pub fn start(&self) -> Result<Vec<Observation>, String> {
        let mut receipts = Vec::new();
        for c in self.init().iter().chain(std::iter::once(self.role())) {
            let result = self.run(c, None)?;
            let failed = !result.status.success();
            receipts.push(Observation {
                name: string(&c["name"]).to_owned(),
                result,
            });
            if failed {
                break;
            }
        }
        Ok(receipts)
    }
}
