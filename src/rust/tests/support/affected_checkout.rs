//! Invoke the installed binary outside its build checkout against two real Git commits.
use forge_clients::process::{Config, EnvPolicy, ProcessService, SystemProcessClient};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub struct Workspace {
    pub root: PathBuf,
    process: ProcessService,
}
impl Default for Workspace {
    fn default() -> Self {
        let root = std::env::temp_dir().join(format!(
            "forge-affected-cli-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        Self {
            root,
            process: ProcessService::from_io(SystemProcessClient::new(Config::default())),
        }
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
impl Workspace {
    pub fn write(&self, name: &str, content: &str) {
        let path = self.root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    pub fn run(&self, exe: &str, args: &[&str], cwd: &Path) -> Vec<u8> {
        let result = self
            .process
            .call(exe)
            .args(args.iter().copied())
            .cwd(cwd)
            .env(EnvPolicy::InheritWith(
                [
                    (
                        "CARGO_TARGET_DIR".into(),
                        self.root.join("output").to_str().unwrap().into(),
                    ),
                    (
                        "AFFECTED_PLAN_OUT".into(),
                        self.root.join("output/plan.yaml").to_str().unwrap().into(),
                    ),
                    ("CARGO_ENCODED_RUSTFLAGS".into(), String::new()),
                    ("ALLOW_GLOBAL".into(), "0".into()),
                    ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
                    ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
                    ("GIT_AUTHOR_NAME".into(), "Fixture".into()),
                    ("GIT_AUTHOR_EMAIL".into(), "fixture@example.invalid".into()),
                    ("GIT_COMMITTER_NAME".into(), "Fixture".into()),
                    (
                        "GIT_COMMITTER_EMAIL".into(),
                        "fixture@example.invalid".into(),
                    ),
                ]
                .into(),
            ))
            .execute()
            .unwrap();
        assert!(
            result.status.success() && result.cleanup_confirmed && !result.timed_out,
            "{exe} {args:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        result.stdout
    }
    pub fn commit(&self) {
        self.run("git", &["add", "--all"], &self.root);
        self.run("git", &["commit", "-qm", "fixture"], &self.root);
    }
    fn package(&self, name: &str, deps: &[&str], source: &str) {
        let deps = deps
            .iter()
            .map(|d| format!("{d}={{path='../{d}'}}\n"))
            .collect::<String>();
        self.write(
            &format!("src/rust/{name}/Cargo.toml"),
            &format!(
                "[package]\nname='{name}'\nversion='0.1.0'\nedition='2021'\n[dependencies]\n{deps}"
            ),
        );
        self.write(&format!("src/rust/{name}/src/lib.rs"), source);
    }
}

pub fn checkout(w: &Workspace) {
    w.run("git", &["init", "-q"], &w.root);
    w.write(".gitignore", "/output/\n");
    w.write("src/rust/Cargo.toml","[workspace]\nresolver='2'\nmembers=['forge-core','leaf','middle','application','unrelated']\n");
    w.package("forge-core", &[], "pub const ROOT:u64=1;");
    w.package("leaf",&["forge-core"],r#"pub const VALUE:&str=include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../docs/compiled.md"));"#);
    w.package("middle", &["leaf"], "pub const TEXT:&str=leaf::VALUE;");
    w.package("application", &["middle"], "pub use middle::TEXT;");
    w.write(
        "src/rust/application/src/main.rs",
        "fn main(){print!(\"{}\",application::TEXT);}",
    );
    w.package("unrelated", &[], "pub const OTHER:u64=1;");
    w.write("docs/compiled.md", "original");
    w.run(
        "cargo",
        &["generate-lockfile", "--offline"],
        &w.root.join("src/rust"),
    );
    w.run(
        "cargo",
        &["build", "--offline", "--locked", "--workspace"],
        &w.root.join("src/rust"),
    );
    w.commit();
}
