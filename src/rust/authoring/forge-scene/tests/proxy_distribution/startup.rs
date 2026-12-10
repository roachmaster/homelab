//! The same registrar, SHA checks, atomic symlinks, and local execution used by the Pod.
use super::{err, World};
use forge_clients::git::GitClient;
use forge_k8s::agent_bundle::{bootstrap_pod, Mounts};
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use forge_work::canonical::sha256_hex;
use std::{fs, path::PathBuf};

const SOURCE: &str = include_str!("../../features/agent_proxy_distribution.feature");
const STARTUP: [&str; 5] = [
    "Startup copies the latest stable binaries atomically through the symlink",
    "Publishing a new stable version does not change running proxies",
    "Flipping the symlink is the whole binary upgrade",
    "Unreadable global binaries fall back to a previously staged local copy",
    "A moved branch tip never blocks a proxy startup",
];

impl World {
    fn published(&mut self) -> Result<(), String> {
        self.install("stable")?;
        self.promote("stable")
    }
    fn retain_selection(&mut self) -> Result<(), String> {
        self.start()?;
        self.previous = self.executed.clone();
        self.previous_selection = Some(self.selection.clone());
        self.selection = self.root.join("another-pod");
        fs::create_dir(&self.selection).map_err(err)
    }
    fn local(&self, version: &str) -> Result<(), String> {
        let bundle = self
            .selected
            .as_ref()
            .ok_or("bootstrap returned no bundle")?;
        ensure(
            bundle.version == version
                && bundle.root.starts_with(&self.binaries)
                && self.executed.as_ref() == Some(&bundle.root.join("bin/forge-agent-proxy"))
                && fs::canonicalize(self.selection.join("current")).map_err(err)? == bundle.root,
            "pod command did not execute the selected local version",
        )?;
        for name in ["codex", "forge-workspace-job", "forge-agent-proxy"] {
            let bytes = fs::read(bundle.root.join("bin").join(name)).map_err(err)?;
            ensure(
                std::str::from_utf8(&bytes).map_err(err)?.lines().nth(1)
                    == Some(format!("# fixture version {version}").as_str()),
                "mixed local executable versions",
            )?;
        }
        Ok(())
    }
    fn git(&self, args: &[&str]) -> Result<String, String> {
        let dir = self.root.join("workspace/homelab");
        fs::create_dir_all(&dir).map_err(err)?;
        let mut flags = vec![
            "-c",
            "user.email=fixture@forge.invalid",
            "-c",
            "user.name=Fixture",
            "-c",
            "commit.gpgsign=false",
        ];
        flags.extend_from_slice(args);
        String::from_utf8(GitClient::default().run_bytes(&dir, &flags).map_err(err)?)
            .map(|text| text.trim().to_owned())
            .map_err(err)
    }
    fn compare_manifest(&self) -> Result<(), String> {
        let root = &self.selected.as_ref().ok_or("missing selection")?.root;
        let bytes = fs::read(root.join("manifest.json")).map_err(err)?;
        let entries: serde_json::Value = serde_json::from_slice(&bytes).map_err(err)?;
        ensure(
            root.file_name().and_then(|v| v.to_str()) == Some(sha256_hex(&bytes).as_str()),
            "local directory does not name the verified manifest",
        )?;
        for entry in entries["files"].as_array().ok_or("no files")? {
            let path = entry["path"].as_str().ok_or("missing path")?;
            ensure(
                entry["sha256"] == sha256_hex(&fs::read(root.join(path)).map_err(err)?),
                "copied bytes differ",
            )?;
        }
        Ok(())
    }
}

#[test]
fn production_init_selects_one_version_and_executes_the_local_copy() {
    let steps=Steps::<World>::new()
        .given("the global binaries PVC can expose versioned agent and proxy binaries behind a \"latest\" symlink",|w,_|w.published())
        .given("the proxy pod can stage files onto its own long-term PVC",|w,_|fs::create_dir_all(&w.binaries).map_err(err))
        .when("the proxy pod starts",|w,_|w.start())
        .then("the pod copies the stable Forge and agent CLI binaries resolved by \"latest\" via a temporary path and atomic rename",|w,_|{
            w.local("stable")?;
            ensure(fs::read_dir(&w.binaries).map_err(err)?.count()==2 && fs::canonicalize(w.binaries.join("active")).map_err(err)?==w.selected.as_ref().unwrap().root,"unexpected staging debris or incomplete activation")
        })
        .then("the pod verifies the copied bytes against the selected version directory manifest before execution",|w,_|{
            w.compare_manifest()?;
            let old=w.executed.clone();
            w.install("broken")?; w.promote("broken")?;
            let vendor = w.global.join("broken/codex/bin/codex");
            fs::remove_file(&vendor).map_err(err)?;
            fs::write(vendor, b"corrupted").map_err(err)?;
            ensure(w.start().is_err() && old==w.executed,"corruption reached execution")?;
            w.local("stable")
        })
        .then("the running process executes its own local PVC copy rather than the shared global PVC file",|w,_|w.local("stable"))
        .given("a publisher can write a new version directory to the global binaries PVC before updating \"latest\"",|w,_|{
            w.published()?; w.install("next-version")
        })
        .when("a proxy pod starts while \"latest\" still targets the previous stable directory",|w,_|w.retain_selection())
        .then("the pod copies the version named by the \"latest\" symlink",|w,_|{
            ensure(fs::read_link(w.global.join("latest")).map_err(err)?==PathBuf::from("stable") && w.selected.as_ref().unwrap().version=="stable","unpromoted bytes staged")
        })
        .then("the unpromoted version directory is ignored and running proxy pods continue undisturbed",|w,_|{
            w.promote("next-version")?; w.start()?;
            let old=fs::canonicalize(w.previous_selection.as_ref().unwrap().join("current/bin/forge-agent-proxy")).map_err(err)?;
            ensure(Some(&old)==w.previous.as_ref() && w.executed.as_ref()!=Some(&old) && fs::read_to_string(&old).map_err(err)?.contains("# fixture version stable\n"),"a running pod changed version")
        })
        .given("an operator or release job can atomically repoint the \"latest\" symlink to a newer verified directory",|w,_|{
            w.published()?; w.retain_selection()?; w.install("v2")?; w.promote("v2")
        })
        .when("a proxy pod next starts or refreshes its binary between tasks",|w,_|w.start())
        .then("the pod stages and runs the newer version's binaries on its own PVC",|w,_|w.local("v2"))
        .then("no Helm chart value, checksum field, or commit pin changes anywhere",|w,_|{
            ensure(w.previous!=w.executed && w.selected.as_ref().unwrap().version=="v2" && declarations::assignment("codex")? == ("codex".into(),"feature/codex".into()), "static assignment failed to select the upgrade")
        })
        .given("a returning proxy pod can retain its last verified binaries on its own long-term PVC",|w,_|{
            w.published()?; w.retain_selection()
        })
        .when("the proxy pod restarts while the global \"latest\" target is unreadable or missing",|w,_|{
            w.promote("missing")?; w.start()?;
            let selection=w.root.join("fresh-pod");
            fs::create_dir(&selection).map_err(err)?;
            w.fresh_refused=bootstrap_pod("codex","feature/codex",Mounts{distribution:&w.global,binaries:&w.root.join("fresh-workspace/binaries"),selection:&selection}, &mut Vec::new()).is_err() && !selection.join("current").exists();
            Ok(())
        })
        .then("a returning pod starts from its existing verified local PVC copy and records a degraded binary refresh warning",|w,_|{
            w.local("stable")?;
            ensure(w.selected.as_ref().unwrap().degraded && w.executed==w.previous && w.warnings==b"degraded binary refresh: using verified local version stable\n","missing fallback receipt or warning")
        })
        .then("a brand-new pod with no prior local copy fails startup closed before accepting work",|w,_|ensure(w.fresh_refused,"fresh pod produced a runnable selection"))
        .given("an assigned feature branch can advance after the Helm release was installed",|w,_|{
            w.published()?;w.git(&["init","-q","-b","feature/codex"])?;
            w.git(&["commit","-qm","installed","--allow-empty"])?;w.before_branch=w.git(&["rev-parse","HEAD"])?;Ok(())
        })
        .when("the proxy pod starts after the branch tip has moved",|w,_|{
            w.git(&["commit","-qm","new feature work","--allow-empty"])?;w.after_branch=w.git(&["rev-parse","HEAD"])?;w.start()
        })
        .then("the pod starts cleanly on the current branch state",|w,_|{
            w.local("stable")?;ensure(w.before_branch!=w.after_branch && w.git(&["rev-parse","HEAD"])?==w.after_branch && w.git(&["branch","--show-current"])?=="feature/codex","stale or changed checkout")
        })
        .then("no exact-commit value in the chart or values file is consulted first",|w,_|{
            ensure(declarations::assignment("codex")?.1==w.git(&["branch","--show-current"])? && w.warnings.is_empty(), "unexpected deployment pin or degraded startup")
        });
    assert_eq!(
        verify_scenarios(SOURCE, &steps, &STARTUP)
            .unwrap()
            .scenarios,
        STARTUP.len()
    );
}
#[path = "declarations.rs"]
mod declarations;

#[test]
#[ignore = "requires the installed Helm client to resolve both Pod and PVC declarations"]
fn a_replacement_bootstraps_from_the_same_assigned_checkout_and_cache() {
    let steps = Steps::<World>::new()
        .given(
            "Forge can bind an agent identity to one feature branch and one persistent claim",
            |w, _| {
                let (agent, branch) = declarations::assignment("codex")?;
                let docs = declarations::render_agent(&agent)?;
                let get = |kind: &str| {
                    docs.iter()
                        .find(|d| d["kind"] == kind)
                        .ok_or("missing installed object")
                };
                let claim = get("PersistentVolumeClaim")?;
                let name = claim["metadata"]["name"]
                    .as_str()
                    .ok_or("claim has no name")?;
                let pod = &get("Deployment")?["spec"]["template"]["spec"];
                let workspace = pod["volumes"]
                    .as_sequence()
                    .ok_or("no volumes")?
                    .iter()
                    .find(|v| v["name"] == "workspace")
                    .ok_or("no workspace")?;
                let proxy = pod["containers"]
                    .as_sequence()
                    .ok_or("no containers")?
                    .iter()
                    .find(|c| c["name"] == "smoke")
                    .ok_or("missing proxy")?;
                ensure(
                    name == "forge-codex-proxy-smoke-workspace"
                        && workspace["persistentVolumeClaim"]["claimName"] == name
                        && claim["metadata"]["annotations"]["helm.sh/resource-policy"] == "keep"
                        && proxy["volumeMounts"]
                            .as_sequence()
                            .unwrap()
                            .iter()
                            .any(|v| {
                                v["name"] == "workspace"
                                    && v["mountPath"] == "/workspace"
                                    && v["readOnly"] == true
                            })
                        && proxy["env"].as_sequence().unwrap().iter().any(|v| {
                            v["name"] == "FORGE_AGENT_BRANCH" && v["value"] == branch.as_str()
                        })
                        && pod["initContainers"][0]["name"] == "stage-proxy-tools"
                        && pod["initContainers"]
                            .as_sequence()
                            .unwrap()
                            .iter()
                            .any(|c| {
                                c["name"] == "stage-verified-bundle"
                                    && c["volumeMounts"]
                                        .as_sequence()
                                        .unwrap()
                                        .iter()
                                        .any(|v| {
                                            v["name"] == "workspace"
                                                && v["subPath"] == "binaries"
                                                && v["mountPath"] == "/workspace/binaries"
                                        })
                            }),
                    "assigned proxy/initializer do not share the retained claim",
                )?;
                w.git(&["init", "-q", "-b", &branch])?;
                fs::write(
                    w.root.join("workspace/homelab/independent.txt"),
                    b"checkpoint",
                )
                .map_err(err)?;
                w.git(&["add", "independent.txt"])?;
                w.git(&["commit", "-qm", "preserved independent commit"])?;
                w.before_branch = w.git(&["rev-parse", "HEAD"])?;
                w.published()?;
                w.retain_selection()
            },
        )
        .when("the proxy starts or K3s replaces its pod", |w, _| w.start())
        .then(
            "the agent has its assigned branch and binary cache on the same dedicated claim",
            |w, _| {
                w.local("stable")?;
                ensure(
                    w.selection != *w.previous_selection.as_ref().unwrap()
                        && w.executed == w.previous
                        && w.git(&["branch", "--show-current"])? == "feature/codex"
                        && w.git(&["rev-parse", "HEAD"])? == w.before_branch
                        && w.git(&["show", "HEAD:independent.txt"])? == "checkpoint",
                    "replacement changed the checkout or selected a different cache",
                )
            },
        );
    verify_scenarios(
        include_str!("../../features/forge_edge_agent_proxies_workspaces.feature"),
        &steps,
        &["A replacement proxy reuses the agent's branch and cache"],
    )
    .unwrap();
}
