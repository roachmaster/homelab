use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::InstanceProvider;
use forge_repo_tools::{
    register_repo_tools_with, validate_packages, CoreLayerFinding, ImportFinding,
    PortalStyleReport, ProcessExecReport, RepoFsRequest, RepoFsResponse, RepoProcRequest,
    RepoProcResponse, RepoToolError, RepoToolsConfig, RepoToolsService, TestSummary,
};
use forge_scene::bdd::{verify, Steps};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const FEATURE: &str = include_str!("../features/forge_repo_guards.feature");

#[derive(Clone, Default)]
struct MemFs {
    files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
}

impl MemFs {
    fn insert(&self, path: &str, content: &str) {
        self.files
            .lock()
            .unwrap()
            .insert(PathBuf::from(path), content.as_bytes().to_vec());
    }
}

impl IoClient for MemFs {
    type Request = RepoFsRequest;
    type Response = RepoFsResponse;
    type Error = RepoToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut map = self.files.lock().unwrap();
        match request {
            RepoFsRequest::ReadBytes(p) => map
                .get(&p)
                .cloned()
                .map(RepoFsResponse::Bytes)
                .ok_or_else(|| RepoToolError::Io(format!("missing {}", p.display()))),
            RepoFsRequest::WriteBytes { path, bytes } => {
                map.insert(path, bytes);
                Ok(RepoFsResponse::Unit)
            }
            RepoFsRequest::IsFile(p) => Ok(RepoFsResponse::Bool(map.contains_key(&p))),
            RepoFsRequest::IsDir(p) => Ok(RepoFsResponse::Bool(
                map.keys().any(|k| k.starts_with(&p) && k != &p),
            )),
            RepoFsRequest::ListDir(p) => {
                let mut entries = BTreeSet::new();
                for k in map.keys() {
                    if let Ok(rel) = k.strip_prefix(&p) {
                        if let Some(first) = rel.components().next() {
                            entries.insert(first.as_os_str().to_string_lossy().into_owned());
                        }
                    }
                }
                Ok(RepoFsResponse::Entries(entries.into_iter().collect()))
            }
            RepoFsRequest::WalkFiles { root, skip_dirs } => {
                let mut out = Vec::new();
                for k in map.keys() {
                    if let Ok(rel) = k.strip_prefix(&root) {
                        let skip = rel.components().any(|c| {
                            let s = c.as_os_str().to_string_lossy();
                            skip_dirs.iter().any(|d| d == s.as_ref())
                        });
                        if !skip {
                            out.push(k.clone());
                        }
                    }
                }
                Ok(RepoFsResponse::Paths(out))
            }
            other => Err(RepoToolError::Io(format!(
                "unsupported in test MemFs: {other:?}"
            ))),
        }
    }
}

#[derive(Clone, Default)]
struct OkProc;

impl IoClient for OkProc {
    type Request = RepoProcRequest;
    type Response = RepoProcResponse;
    type Error = RepoToolError;

    fn execute(&self, _request: Self::Request) -> Result<Self::Response, Self::Error> {
        Ok(RepoProcResponse {
            exit_code: 0,
            stdout: Vec::new(),
            stderr: Vec::new(),
        })
    }
}

fn make_svc(fs: MemFs) -> Result<RepoToolsService<MemFs, OkProc>, String> {
    let group = register_repo_tools_with(RepoToolsConfig::for_repo_root("/repo"), fs, OkProc)
        .map_err(|e| e.to_string())?;
    let frozen = Registry::new()
        .register(group)
        .map_err(|e| e.to_string())?
        .freeze()
        .map_err(|e| e.to_string())?;
    let ((), factories) = frozen.into_factories();
    let singleton = factories
        .service
        .into_singleton()
        .map_err(|e| e.to_string())?;
    let svc = singleton.acquire().map_err(|e| e.to_string())?.clone();
    Ok(svc)
}

#[derive(Default)]
struct World {
    fs: MemFs,
    import_findings: Vec<ImportFinding>,
    layer_findings: Vec<CoreLayerFinding>,
    process_report: Option<ProcessExecReport>,
    style_report: Option<PortalStyleReport>,
    metadata_pkgs: BTreeMap<String, Value>,
    dep_result: Option<Result<(), RepoToolError>>,
    summary_zero_err: bool,
    summary_ignored_err: bool,
    summary_clean: Option<TestSummary>,
}

fn steps() -> Steps<World> {
    Steps::<World>::new()
        .given(
            "a caller can supply an in-memory Rust crate with a broken import and a private item",
            |w, _| {
                w.fs.insert(
                    "/repo/src/rust/demo/Cargo.toml",
                    "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
                );
                w.fs.insert(
                    "/repo/src/rust/demo/src/lib.rs",
                    "mod inner;\npub mod outer;\n",
                );
                w.fs.insert("/repo/src/rust/demo/src/inner.rs", "struct PrivateItem;\n");
                w.fs.insert(
                    "/repo/src/rust/demo/src/outer.rs",
                    "use crate::inner::PrivateItem;\nuse crate::nonexistent::Thing;\n",
                );
                Ok(())
            },
        )
        .given(
            "a caller can supply an in-memory crate with broken syntax and a feature-gated unreachable pub",
            |w, _| {
                w.fs.insert(
                    "/repo/src/rust/demo/Cargo.toml",
                    "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
                );
                w.fs.insert(
                    "/repo/src/rust/demo/src/lib.rs",
                    "#[cfg(feature = \"opt\")]\nmod gated;\nmod syntax_err;\n",
                );
                w.fs.insert(
                    "/repo/src/rust/demo/src/gated.rs",
                    "pub fn hidden_pub() {}\n",
                );
                w.fs.insert("/repo/src/rust/demo/src/syntax_err.rs", "fn bad(\n");
                Ok(())
            },
        )
        .when("the caller runs the workspace import checker", |w, _| {
            let svc = make_svc(w.fs.clone())?;
            w.import_findings = svc.check_imports(None).map_err(|e| e.to_string())?;
            Ok(())
        })
        .then(
            "the import report records an R1 unresolved error and an R2 visibility violation",
            |w, _| {
                let has_r1 = w.import_findings.iter().any(|f| f.rule == "R1");
                let has_r2 = w.import_findings.iter().any(|f| f.rule == "R2");
                if has_r1 && has_r2 {
                    Ok(())
                } else {
                    Err(format!(
                        "expected R1 and R2 findings, got {:?}",
                        w.import_findings
                    ))
                }
            },
        )
        .then(
            "the import report records an R0 parse failure and an R4 reachability warning",
            |w, _| {
                let has_r0 = w
                    .import_findings
                    .iter()
                    .any(|f| f.rule == "R0" && f.level == "error");
                let has_r4 = w
                    .import_findings
                    .iter()
                    .any(|f| f.rule == "R4" && f.message.contains("hidden_pub"));
                if has_r0 && has_r4 {
                    Ok(())
                } else {
                    Err(format!(
                        "expected R0 and R4 findings, got {:?}",
                        w.import_findings
                    ))
                }
            },
        )
        .given(
            "a caller can supply an in-memory forge-core tree where provider imports task",
            |w, _| {
                w.fs.insert(
                    "/repo/src/rust/kernel/forge-core/Cargo.toml",
                    "[package]\nname = \"forge-core\"\nversion = \"0.1.0\"\n",
                );
                w.fs.insert(
                    "/repo/src/rust/kernel/forge-core/src/lib.rs",
                    "pub mod access;\npub mod bootstrap;\npub mod bridge;\npub mod command;\npub mod ingress;\npub mod io_client;\npub mod provider;\npub mod task;\n",
                );
                for m in [
                    "access",
                    "bootstrap",
                    "bridge",
                    "command",
                    "ingress",
                    "io_client",
                ] {
                    w.fs.insert(&format!("/repo/src/rust/kernel/forge-core/src/{m}.rs"), "");
                }
                w.fs.insert("/repo/src/rust/kernel/forge-core/src/task.rs", "pub struct Job;\n");
                w.fs.insert(
                    "/repo/src/rust/kernel/forge-core/src/provider.rs",
                    "use crate::task::Job;\n",
                );
                Ok(())
            },
        )
        .when("the caller runs the core layer check", |w, _| {
            let svc = make_svc(w.fs.clone())?;
            w.layer_findings = svc.check_core_layers(None).map_err(|e| e.to_string())?;
            Ok(())
        })
        .then(
            "the layer report rejects the forbidden provider to task edge",
            |w, _| {
                if w.layer_findings
                    .iter()
                    .any(|f| f.message.contains("forbidden core layer edge: provider -> task"))
                {
                    Ok(())
                } else {
                    Err(format!("unexpected layer findings: {:?}", w.layer_findings))
                }
            },
        )
        .given(
            "a caller can supply an in-memory crate containing a raw Command spawn outside allowlisted adapters",
            |w, _| {
                w.fs.insert("/repo/src/rust/forge-sample/Cargo.toml", "[package]\nname=\"forge-sample\"\n");
                w.fs.insert(
                    "/repo/src/rust/forge-sample/src/policy.rs",
                    "pub fn bad() { std::process::Command::new(\"ls\"); }\n",
                );
                Ok(())
            },
        )
        .given(
            "a caller can supply an in-memory crate with an aliased spawn after cfg test and a broken file",
            |w, _| {
                w.fs.insert("/repo/src/rust/forge-sample/Cargo.toml", "[package]\nname=\"forge-sample\"\n");
                w.fs.insert(
                    "/repo/src/rust/forge-sample/src/lib.rs",
                    "pub mod sneaky;\npub mod broken;\n",
                );
                w.fs.insert(
                    "/repo/src/rust/forge-sample/src/sneaky.rs",
                    "use std::process::Command as Cmd;\n#[cfg(test)]\nmod tests { fn ok() { let _ = std::process::Command::new(\"ls\"); } }\npub fn bad() { let _ = Cmd :: new(\"id\"); }\n",
                );
                w.fs.insert(
                    "/repo/src/rust/forge-sample/src/broken.rs",
                    "pub fn unclosed(\n",
                );
                Ok(())
            },
        )
        .when("the caller runs the process exec guard", |w, _| {
            let svc = make_svc(w.fs.clone())?;
            w.process_report = Some(svc.check_process_exec(None).map_err(|e| e.to_string())?);
            Ok(())
        })
        .then(
            "the process exec report rejects the unapproved subprocess site",
            |w, _| {
                let rep = w.process_report.as_ref().ok_or("missing report")?;
                if rep
                    .errors
                    .iter()
                    .any(|e| e.contains("Unapproved raw Command::new"))
                {
                    Ok(())
                } else {
                    Err(format!("expected unapproved error, got {:?}", rep.errors))
                }
            },
        )
        .then(
            "the process exec report flags both the aliased spawn and the syntax error",
            |w, _| {
                let rep = w.process_report.as_ref().ok_or("missing report")?;
                let has_alias = rep
                    .errors
                    .iter()
                    .any(|e| e.contains("forge-sample/src/sneaky.rs"));
                let has_syntax = rep
                    .errors
                    .iter()
                    .any(|e| e.contains("Syntax error scanning forge-sample/src/broken.rs"));
                if has_alias && has_syntax {
                    Ok(())
                } else {
                    Err(format!(
                        "expected sneaky + broken syntax error, got {:?}",
                        rep.errors
                    ))
                }
            },
        )
        .given(
            "a caller can supply an in-memory portal YAML file with duplicate keys and CRLF endings",
            |w, _| {
                w.fs.insert(
                    "/repo/src/rust/applications/forge-portal-web/ui/theme.yaml",
                    "color: blue\r\ncolor: red\r\n",
                );
                Ok(())
            },
        )
        .when("the caller runs the portal style check", |w, _| {
            let svc = make_svc(w.fs.clone())?;
            w.style_report = Some(svc.run_portal_style_check().map_err(|e| e.to_string())?);
            Ok(())
        })
        .then(
            "the style report flags both the duplicate key and the CRLF violation",
            |w, _| {
                let rep = w.style_report.as_ref().ok_or("missing style report")?;
                let has_dup = rep
                    .errors
                    .iter()
                    .any(|e| e.contains("duplicate YAML mapping key"));
                let has_crlf = rep.errors.iter().any(|e| e.contains("CRLF"));
                if has_dup && has_crlf {
                    Ok(())
                } else {
                    Err(format!(
                        "expected duplicate + CRLF errors, got {:?}",
                        rep.errors
                    ))
                }
            },
        )
        .given(
            "a caller can supply workspace metadata containing a core to forge-clients dependency",
            |w, _| {
                w.metadata_pkgs.insert(
                    "forge-core".into(),
                    json!({
                        "dependencies": [{
                            "name": "forge-clients",
                            "kind": null,
                            "path": "/repo/src/rust/kernel/forge-clients",
                            "optional": false
                        }]
                    }),
                );
                Ok(())
            },
        )
        .when("the caller validates the package dependency graph", |w, _| {
            w.dep_result = Some(validate_packages(
                &w.metadata_pkgs,
                Path::new("/repo/src/rust"),
            ));
            Ok(())
        })
        .then("the dependency validator refuses the forbidden edge", |w, _| {
            match &w.dep_result {
                Some(Err(_)) => Ok(()),
                other => Err(format!("expected Err, got {other:?}")),
            }
        })
        .given(
            "a caller can supply cargo test logs with zero executed or ignored cases",
            |w, _| {
                w.fs.insert(
                    "/repo/zero.log",
                    "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n",
                );
                w.fs.insert(
                    "/repo/ignored.log",
                    "test result: ok. 4 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out\n",
                );
                w.fs.insert(
                    "/repo/clean.log",
                    "test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n",
                );
                Ok(())
            },
        )
        .when("the caller runs the test summary guard", |w, _| {
            let svc = make_svc(w.fs.clone())?;
            w.summary_zero_err = svc
                .check_test_summary_file(Path::new("/repo/zero.log"), 1, 0)
                .is_err();
            w.summary_ignored_err = svc
                .check_test_summary_file(Path::new("/repo/ignored.log"), 1, 0)
                .is_err();
            w.summary_clean = Some(
                svc.check_test_summary_file(Path::new("/repo/clean.log"), 1, 0)
                    .map_err(|e| e.to_string())?,
            );
            Ok(())
        })
        .then(
            "the summary guard refuses silent skips while accepting clean runs",
            |w, _| {
                let clean = w
                    .summary_clean
                    .as_ref()
                    .filter(|s| s.passed == 4 && s.ignored == 0)
                    .is_some();
                if w.summary_zero_err && w.summary_ignored_err && clean {
                    Ok(())
                } else {
                    Err(format!(
                        "unexpected summary results: zero={} ignored={} clean={:?}",
                        w.summary_zero_err, w.summary_ignored_err, w.summary_clean
                    ))
                }
            },
        )
}

#[test]
fn bdd_forge_repo_guards() {
    let report = verify(FEATURE, &steps()).expect("forge_repo_guards.feature must pass");
    assert_eq!(report.scenarios, 8);
}
