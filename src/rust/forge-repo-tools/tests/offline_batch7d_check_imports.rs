use forge_repo_tools::check_imports::check_workspace_imports;
use forge_repo_tools::ports::SystemRepoFs;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);
impl TempDir {
    fn new() -> std::io::Result<Self> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "forge-repo-7d-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&path)?;
        Ok(Self(path))
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn bin_cmd() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_forge-repo"));
    cmd.stdin(Stdio::null());
    if let Ok(profile) = std::env::var("LLVM_PROFILE_FILE") {
        cmd.env("LLVM_PROFILE_FILE", profile);
    }
    cmd
}

#[test]
fn check_workspace_imports_scans_visibility_globs_reexports_and_cli_subcommands() {
    let dir = TempDir::new().unwrap();
    let rust = dir.path().join("src/rust");
    fs::create_dir_all(rust.join("pkg_a/src/inner")).unwrap();
    fs::create_dir_all(rust.join("pkg_b/src")).unwrap();
    fs::write(
        rust.join("Cargo.toml"),
        "[workspace]\nmembers = [\"pkg_a\", \"pkg_b\"]\n",
    )
    .unwrap();
    fs::write(
        rust.join("pkg_a/Cargo.toml"),
        "[package]\nname = \"pkg_a\"\nversion = \"0.1.0\"\n[dependencies]\n",
    )
    .unwrap();
    fs::write(
        rust.join("pkg_a/src/lib.rs"),
        r#"
mod inner;
mod secret;
pub mod pubmod;
mod ghost;
pub use inner::*;
pub use inner::hidden_item;
pub(crate) fn crate_helper() {}
pub fn unreachable_fn() {}
macro_rules! render_template { () => {} }
"#,
    )
    .unwrap();
    fs::write(
        rust.join("pkg_a/src/secret.rs"),
        "pub fn never_reexported() {}\n",
    )
    .unwrap();
    fs::write(
        rust.join("pkg_a/src/inner/mod.rs"),
        r#"
pub(in crate::inner) struct Scoped;
pub(super) struct SuperItem;
pub struct HiddenItem;
fn private_only() {}
pub use crate::pubmod::{self, PublicThing};
"#,
    )
    .unwrap();
    fs::write(
        rust.join("pkg_a/src/pubmod.rs"),
        "pub struct PublicThing;\npub fn pub_fn() {}\n",
    )
    .unwrap();
    fs::write(
        rust.join("pkg_b/Cargo.toml"),
        "[package]\nname = \"pkg_b\"\nversion = \"0.1.0\"\n[dependencies]\npkg_a = { path = \"../pkg_a\" }\n",
    )
    .unwrap();
    fs::write(
        rust.join("pkg_b/src/lib.rs"),
        "use pkg_a::PublicThing;\nuse pkg_a::pubmod::PublicThing as ThingAlias;\npub fn run() { let _ = (core::any::type_name::<PublicThing>(), core::any::type_name::<ThingAlias>()); }\n",
    )
    .unwrap();

    let findings = check_workspace_imports(&SystemRepoFs, &rust).unwrap();
    assert!(findings.iter().any(|f| f.rule == "R7"));
    assert!(findings.iter().any(|f| f.rule == "R4"));

    // Also invoke forge-repo check subcommands on this temporary workspace root.
    for args in [
        &["check-file-lines", "--root", ""][..],
        &["check-imports", "--root", ""][..],
        &["check-process-exec", "--root", ""][..],
    ] {
        let mut actual: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
        *actual.last_mut().unwrap() = rust.to_string_lossy().into_owned();
        let _ = bin_cmd().args(&actual).output().unwrap();
    }
}
