//! Bounded Cargo compilation and release inventory assembly for the PVC publisher.

use super::pvc::{AbiManifest, PvcBundle, SharedLibrary, WireContracts};
use super::sha256_bytes;
use crate::error::K8sError;
use crate::mcp_release::invalid;
use forge_clients::fs::{FsOps, FsRequest, FsResponse};
use forge_clients::process::{ProcessOps, StdioPolicy};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildPolicy {
    pub abi_epoch: u32,
    pub min_compatible_abi_epoch: u32,
    pub coupled_roles: Vec<Vec<String>>,
    pub targets: Vec<BuildTarget>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildTarget {
    pub workspace: String,
    pub package: String,
    pub artifact: String,
    pub roles: Vec<String>,
    #[serde(default)]
    pub shared_library: bool,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default)]
    pub no_default_features: bool,
}

pub struct ReleaseBuilder<'a> {
    pub fs: &'a dyn FsOps,
    pub process: &'a dyn ProcessOps,
    pub source: &'a Path,
    pub target: &'a Path,
}

impl ReleaseBuilder<'_> {
    pub fn build(
        &self,
        policy: &BuildPolicy,
        commit: String,
        promotion_seq: u64,
    ) -> Result<PvcBundle, K8sError> {
        if commit.len() != 40
            || !commit
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            || promotion_seq == 0
        {
            return Err(invalid(
                "release requires the admitted full commit and positive sequence",
            ));
        }
        let version = format!("{promotion_seq:06}-{}", &commit[..8]);
        let compiler = self.run("rustc", ["-vV"])?;
        let field = |prefix: &str| {
            compiler
                .lines()
                .find_map(|line| line.strip_prefix(prefix))
                .map(str::to_owned)
                .ok_or_else(|| invalid("missing rustc identity field"))
        };
        let mut bundle = PvcBundle {
            abi: AbiManifest {
                schema_version: 1,
                version,
                promotion_seq,
                commit,
                rustc_version: field("release: ")?,
                target_triple: field("host: ")?,
                abi_epoch: policy.abi_epoch,
                min_compatible_abi_epoch: policy.min_compatible_abi_epoch,
                contracts: WireContracts {
                    forge_envelope_version: 1,
                    forge_dispatch_contract_version: 1,
                    portal_wasm_protocol_version: 0,
                    portal_wasm_abi_sha256: String::new(),
                },
                shared_libraries: BTreeMap::new(),
                coupled_roles: policy.coupled_roles.clone(),
            },
            files: BTreeMap::new(),
            roles: BTreeMap::new(),
        };

        for item in &policy.targets {
            if ![&item.workspace, &item.package, &item.artifact]
                .into_iter()
                .all(|name| slug(name))
                || item.roles.is_empty()
                || (item.shared_library && !item.artifact.ends_with(".so"))
            {
                return Err(invalid("invalid native release target"));
            }
            let manifest = format!("src/rust/{}/Cargo.toml", item.workspace);
            let mut cargo_args = vec![
                "build",
                "--locked",
                "--offline",
                "--release",
                "--manifest-path",
                &manifest,
                "-p",
                &item.package,
            ];
            if item.shared_library {
                cargo_args.push("--lib");
            } else {
                cargo_args.extend(["--bin", &item.artifact]);
            }
            if item.no_default_features {
                cargo_args.push("--no-default-features");
            }
            let features = item.features.join(",");
            if !features.is_empty() {
                cargo_args.extend(["--features", &features]);
            }
            self.run("cargo", cargo_args)?;
            let source = self.target.join("release").join(&item.artifact);
            let directory = if item.shared_library {
                let library = self.library_contract(&source)?;
                bundle
                    .abi
                    .shared_libraries
                    .insert(item.artifact.clone(), library);
                "lib"
            } else {
                "bin"
            };
            add(
                &mut bundle,
                format!("{directory}/{}", item.artifact),
                source,
                &item.roles,
            )?;
        }

        let output = self.run(
            "cargo",
            [
                "run",
                "--locked",
                "--offline",
                "--release",
                "--manifest-path",
                "src/rust/authoring/Cargo.toml",
                "-p",
                "forge-repo-tools",
                "--bin",
                "forge-repo",
                "--",
                "release-assets",
            ],
        )?;
        let assets = output
            .lines()
            .rev()
            .find_map(|line| line.strip_prefix("ASSETS "))
            .map(PathBuf::from)
            .ok_or_else(|| invalid("release build omitted web assets directory"))?;
        let manifest = self.fs.read_bytes(assets.join("manifest.json"))?;
        let portal: PortalAssetManifest =
            serde_json::from_slice(&manifest).map_err(|e| K8sError::Parse(e.to_string()))?;
        bundle.abi.contracts.portal_wasm_protocol_version = portal.abi_version;
        bundle.abi.contracts.portal_wasm_abi_sha256 = sha256_bytes(
            &self.fs.read_bytes(
                self.source
                    .join("src/rust/applications/forge-portal-web/tests/wasm_abi.mjs"),
            )?,
        );
        for wasm in ["studio.wasm", "scout-playtest.wasm"] {
            if !self.fs.is_file(assets.join(wasm))? {
                return Err(invalid("release build omitted Studio or playtest WASM"));
            }
        }
        let FsResponse::Paths(paths) = self.fs.execute(FsRequest::WalkFiles {
            root: assets.clone(),
            skip_dirs: Vec::new(),
        })?
        else {
            return Err(invalid("web asset inventory unavailable"));
        };
        // These generated entry points share worker glue and cooked assets. Each
        // role gets a complete deployable tree with its original manifest.
        for (directory, role) in [("portal", "portal"), ("studio", "studio")] {
            for path in &paths {
                let rel = path
                    .strip_prefix(&assets)
                    .ok()
                    .and_then(Path::to_str)
                    .ok_or_else(|| invalid("invalid web asset path"))?;
                add(
                    &mut bundle,
                    format!("web/{directory}/{rel}"),
                    path.clone(),
                    &[role.into()],
                )?;
            }
        }
        Ok(bundle)
    }

    fn library_contract(&self, library: &Path) -> Result<SharedLibrary, K8sError> {
        let path = library
            .to_str()
            .ok_or_else(|| invalid("non-UTF8 shared library path"))?;
        let dynamic = self.run("readelf", ["-d", path])?;
        let soname = dynamic
            .lines()
            .find(|line| line.contains("(SONAME)"))
            .and_then(|line| line.split_once('['))
            .and_then(|(_, name)| name.strip_suffix(']'))
            .ok_or_else(|| invalid("shared library must declare an ELF SONAME"))?;
        let symbols = self.run("nm", ["-D", "--defined-only", "-P", path])?;
        let exports: BTreeSet<_> = symbols
            .lines()
            .map(|line| {
                let mut fields = line.split_ascii_whitespace();
                match (fields.next(), fields.next()) {
                    (Some(name), Some(kind)) => Ok(format!("{kind} {name}\n")),
                    _ => Err(invalid("invalid dynamic symbol record")),
                }
            })
            .collect::<Result<_, _>>()?;
        if exports.is_empty() {
            return Err(invalid("shared library exports no dynamic symbols"));
        }
        Ok(SharedLibrary {
            soname: soname.into(),
            exported_symbols_sha256: sha256_bytes(
                exports.into_iter().collect::<String>().as_bytes(),
            ),
        })
    }

    fn run<'a>(
        &self,
        program: &str,
        args: impl IntoIterator<Item = &'a str>,
    ) -> Result<String, K8sError> {
        let result = self
            .process
            .call(program)
            .args(args)
            .cwd(self.source)
            .stdio(StdioPolicy::Capture {
                max_stdout: Some(4 * 1024 * 1024),
                max_stderr: Some(256 * 1024),
                discard_stderr: false,
            })
            .bounded_timeout(Duration::from_secs(3600))
            .execute()?;
        if !result.status.success() || result.timed_out || !result.cleanup_confirmed {
            return Err(K8sError::Process(format!(
                "{program} failed: {}",
                String::from_utf8_lossy(&result.stderr)
            )));
        }
        if result.stdout_truncated {
            return Err(invalid("release build stdout exceeded its capture limit"));
        }
        String::from_utf8(result.stdout).map_err(|e| K8sError::Parse(e.to_string()))
    }
}

#[derive(Deserialize)]
struct PortalAssetManifest {
    abi_version: u32,
}

fn slug(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with(['.', '-'])
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn add(
    bundle: &mut PvcBundle,
    path: String,
    source: PathBuf,
    roles: &[String],
) -> Result<(), K8sError> {
    if bundle.files.insert(path.clone(), source).is_some() {
        return Err(invalid("duplicate release artifact"));
    }
    for role in roles {
        bundle
            .roles
            .entry(role.clone())
            .or_default()
            .push(path.clone());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_clients::fs::{FsService, MemoryFsClient};
    use forge_clients::process::{
        ExitStatus, ProcessError, ProcessRequest, ProcessResponse, ProcessService,
    };
    use forge_core::io_client::IoClient;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    type Invocation = (&'static str, Vec<&'static str>, &'static str);
    struct Script(Mutex<VecDeque<Invocation>>);

    impl IoClient for Script {
        type Request = ProcessRequest;
        type Response = ProcessResponse;
        type Error = ProcessError;

        fn execute(&self, request: ProcessRequest) -> Result<ProcessResponse, ProcessError> {
            let (program, args, stdout) = self
                .0
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected command");
            assert_eq!(request.argv[0], program);
            assert_eq!(&request.argv[1..], args);
            Ok(ProcessResponse::completed(
                ExitStatus::Exited(0),
                stdout.as_bytes().to_vec(),
                vec![],
            ))
        }
    }

    #[test]
    fn release_build_collects_native_web_and_library_abi_inventory() {
        let fs = FsService::from_io(MemoryFsClient::new());
        for (path, contents) in [
            ("/target/assets/manifest.json", r#"{"abi_version":19}"#),
            ("/target/assets/app.wasm", "portal"),
            ("/target/assets/studio.wasm", "studio"),
            ("/target/assets/scout-playtest.wasm", "scout"),
            (
                "/checkout/src/rust/applications/forge-portal-web/tests/wasm_abi.mjs",
                "wire-contract",
            ),
        ] {
            fs.write_bytes(path.into(), contents.as_bytes().to_vec())
                .unwrap();
        }
        let process = ProcessService::from_io(Script(Mutex::new(VecDeque::from([
            (
                "rustc",
                vec!["-vV"],
                "release: 1.97.1\nhost: x86_64-unknown-linux-gnu\n",
            ),
            (
                "cargo",
                vec![
                    "build",
                    "--locked",
                    "--offline",
                    "--release",
                    "--manifest-path",
                    "src/rust/runtime/Cargo.toml",
                    "-p",
                    "forge-app",
                    "--bin",
                    "forge-app",
                ],
                "",
            ),
            (
                "cargo",
                vec![
                    "build",
                    "--locked",
                    "--offline",
                    "--release",
                    "--manifest-path",
                    "src/rust/runtime/Cargo.toml",
                    "-p",
                    "forge-plugin",
                    "--lib",
                ],
                "",
            ),
            (
                "readelf",
                vec!["-d", "/target/release/libforge_plugin.so"],
                "0x000e (SONAME) Library soname: [libforge_plugin.so.12]",
            ),
            (
                "nm",
                vec![
                    "-D",
                    "--defined-only",
                    "-P",
                    "/target/release/libforge_plugin.so",
                ],
                "write T 40 4\nread T 10 5",
            ),
            (
                "cargo",
                vec![
                    "run",
                    "--locked",
                    "--offline",
                    "--release",
                    "--manifest-path",
                    "src/rust/authoring/Cargo.toml",
                    "-p",
                    "forge-repo-tools",
                    "--bin",
                    "forge-repo",
                    "--",
                    "release-assets",
                ],
                "ASSETS /target/assets\n",
            ),
        ]))));
        let policy = serde_yaml_ng::from_str(r#"
abi_epoch: 12
min_compatible_abi_epoch: 12
coupled_roles: [[portal, studio]]
targets:
  - {workspace: runtime, package: forge-app, artifact: forge-app, roles: [portal]}
  - {workspace: runtime, package: forge-plugin, artifact: libforge_plugin.so, roles: [portal], shared_library: true}
"#).unwrap();
        let bundle = ReleaseBuilder {
            fs: &fs,
            process: &process,
            source: Path::new("/checkout"),
            target: Path::new("/target"),
        }
        .build(&policy, "a".repeat(40), 148)
        .unwrap();
        assert_eq!(bundle.abi.version, "000148-aaaaaaaa");
        assert_eq!(bundle.abi.rustc_version, "1.97.1");
        assert_eq!(bundle.abi.contracts.portal_wasm_protocol_version, 19);
        assert_eq!(
            bundle.abi.shared_libraries["libforge_plugin.so"],
            SharedLibrary {
                soname: "libforge_plugin.so.12".into(),
                exported_symbols_sha256: sha256_bytes(b"T read\nT write\n"),
            }
        );
        for path in [
            "bin/forge-app",
            "lib/libforge_plugin.so",
            "web/portal/app.wasm",
            "web/studio/studio.wasm",
            "web/studio/scout-playtest.wasm",
        ] {
            assert!(bundle.files.contains_key(path), "{path}");
        }
    }
}
