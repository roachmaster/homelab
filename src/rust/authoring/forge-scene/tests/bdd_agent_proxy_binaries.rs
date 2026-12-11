//! Run the proxy init boundary with real files. The OS permission case runs as
//! an unprivileged user. Kubernetes mount enforcement is a protected smoke check.
use forge_clients::process::{boot::Config, ProcessService, SystemProcessClient, UnixCredentials};
use forge_k8s::agent_bundle::{bootstrap_pod, Mounts, SelectedBundle};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::canonical::sha256_hex;
use std::{
    fs,
    os::unix::fs::{symlink, MetadataExt, PermissionsExt},
    path::PathBuf,
};
use uuid::Uuid;

struct World {
    root: PathBuf,
    global: PathBuf,
    binaries: PathBuf,
    selection: PathBuf,
    executed: Option<PathBuf>,
    refusals: Vec<bool>,
    digest: String,
    selected: Option<SelectedBundle>,
    warnings: Vec<u8>,
    previous: Option<PathBuf>,
    previous_selection: Option<PathBuf>,
    before_branch: String,
    after_branch: String,
    fresh_refused: bool,
}
impl Default for World {
    fn default() -> Self {
        let root = std::env::temp_dir().join(format!("forge-bundle-scene-{}", Uuid::new_v4()));
        Self {
            global: root.join("publisher"),
            binaries: root.join("workspace/binaries"),
            selection: root.join("pod"),
            root,
            executed: None,
            refusals: vec![],
            digest: String::new(),
            selected: None,
            warnings: vec![],
            previous: None,
            previous_selection: None,
            before_branch: String::new(),
            after_branch: String::new(),
            fresh_refused: false,
        }
    }
}
impl Drop for World {
    fn drop(&mut self) {
        for path in [&self.global, &self.global.join("stable/codex/bin")] {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}
impl World {
    fn seed(&mut self) -> Result<(), String> {
        self.install("stable")?;
        self.promote("stable")?;
        fs::set_permissions(&self.global, fs::Permissions::from_mode(0o555)).map_err(err)
    }
    fn install(&mut self, version: &str) -> Result<(), String> {
        let dir = self.global.join(version).join("codex");
        fs::create_dir_all(dir.join("bin")).map_err(err)?;
        fs::create_dir_all(&self.selection).map_err(err)?;
        let file = format!("#!/bin/sh\n# fixture version {version}\nprintf '%s\\n' \"$0\"\n");
        self.digest = sha256_hex(file.as_bytes());
        let mut entries = Vec::new();
        for name in [
            "forge-agent-proxy",
            "forge-workspace-job",
            "codex",
            "codex-code-mode-host",
        ] {
            let path = format!("bin/{name}");
            fs::write(dir.join(&path), &file).map_err(err)?;
            fs::set_permissions(dir.join(&path), fs::Permissions::from_mode(0o555)).map_err(err)?;
            entries.push(serde_json::json!({"path":path,"sha256":self.digest}));
        }
        fs::write(
            dir.join("manifest.json"),
            serde_json::json!({"version":version,"agent":"codex","files":entries}).to_string(),
        )
        .map_err(err)?;
        Ok(())
    }
    fn promote(&self, version: &str) -> Result<(), String> {
        let next = self.global.join("next");
        symlink(version, &next).map_err(err)?;
        fs::rename(next, self.global.join("latest")).map_err(err)
    }
    fn start(&mut self) -> Result<(), String> {
        let process = ProcessService::from_io(SystemProcessClient::new(Config::default()));
        self.warnings.clear();
        let result = bootstrap_pod(
            "codex",
            "feature/codex",
            Mounts {
                distribution: &self.global,
                binaries: &self.binaries,
                selection: &self.selection,
            },
            &mut self.warnings,
        )?;
        self.selected = Some(result);
        let exe = self.selection.join("current/bin/forge-agent-proxy");
        let response = process
            .call(exe.to_str().unwrap())
            .bounded_timeout(std::time::Duration::from_secs(5))
            .execute()
            .map_err(err)?;
        ensure(
            response.status.success() && !response.timed_out && response.cleanup_confirmed,
            "local process failed",
        )?;
        self.executed = Some(
            fs::canonicalize(std::str::from_utf8(&response.stdout).map_err(err)?.trim())
                .map_err(err)?,
        );
        Ok(())
    }
}
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[test]
fn proxy_starts_from_local_bundle_and_shared_files_refuse_writes() {
    let steps=Steps::<World>::new()
        .given("an agent proxy can mount the shared agent binaries PVC read-only alongside its own writable PVC",|w,_|w.seed())
        .given("Kubernetes can enforce a read-only mount for the shared agent binaries PVC on every proxy pod",|w,_|w.seed())
        .when("the proxy starts and resolves the \"latest\" symlink",|w,_|w.start())
        .when("a process inside an agent proxy attempts to overwrite a shared binary or repoint \"latest\"",|w,_|{
            let exe = w.global.join("stable/codex/bin/forge-agent-proxy");
            let latest = w.global.join("latest");
            let unprivileged = fs::metadata(&w.root).map_err(err)?.uid() == 0;
            let process = ProcessService::from_io(SystemProcessClient::new(Config::default()));
            let overwrite = process.call("/usr/bin/truncate").args(["-s","0",exe.to_str().unwrap()]);
            #[cfg(target_os = "macos")]
            let ln_bin = "/bin/ln";
            #[cfg(not(target_os = "macos"))]
            let ln_bin = "/usr/bin/ln";
            let repoint = process.call(ln_bin).args(["-sfn","invalid",latest.to_str().unwrap()]);
            for call in [overwrite,repoint] {
                let call = if unprivileged {call.credentials(UnixCredentials::uid_gid_only(65534,65534))} else {call};
                let result=call.env(forge_clients::process::EnvPolicy::InheritWith([("LC_ALL".into(),"C".into())].into())).bounded_timeout(std::time::Duration::from_secs(5)).execute().map_err(err)?;
                let stderr = String::from_utf8_lossy(&result.stderr);
                w.refusals.push(!result.status.success() && !result.timed_out && result.cleanup_confirmed && (stderr.contains("Permission denied") || stderr.contains("Operation not permitted")));
            }
            Ok(())
        })
        .then("the proxy copies the verified binaries onto its own PVC and executes its local copy",|w,_|{
            let active=fs::canonicalize(w.binaries.join("active")).map_err(err)?;
            let exe=w.executed.as_ref().ok_or("no local process receipt")?;
            ensure(w.selected.as_ref().is_some_and(|s| !s.degraded && s.version == "stable") && *exe==active.join("bin/forge-agent-proxy")&&active.starts_with(&w.binaries)
                && ["forge-agent-proxy","forge-workspace-job","codex","codex-code-mode-host"].iter().all(|name|fs::read(active.join("bin").join(name)).is_ok_and(|bytes|sha256_hex(&bytes)==w.digest)),"wrong bytes or executable source")
        })
        .then("the write is refused before altering the shared binaries volume",|w,_|{
            ensure(w.refusals==[true;2] && fs::read_link(w.global.join("latest")).map_err(err)?==std::path::Path::new("stable")
                && sha256_hex(&fs::read(w.global.join("stable/codex/bin/forge-agent-proxy")).map_err(err)?)==w.digest,"publisher bytes or pointer changed")
        });
    assert_eq!(
        verify(
            include_str!("../features/forge_edge_agent_proxies_binaries_pvc.feature"),
            &steps
        )
        .unwrap()
        .scenarios,
        2
    );
}

#[path = "proxy_distribution/startup.rs"]
mod distribution;
