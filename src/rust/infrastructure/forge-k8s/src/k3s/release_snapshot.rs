//! Stage a detached release source and all locked dependencies for the build Job.

use super::operator_process::{checked, named_flags};
use forge_clients::fs::{FsOps, FsRequest, FsResponse};
use forge_clients::process::{EnvPolicy, ProcessOps};
use std::path::{Path, PathBuf};
use std::time::Duration;

const ROOT: &str = "/mnt/data/homelab-build";
const WORKSPACES: [&str; 6] = [
    "applications",
    "interfaces",
    "authoring",
    "ci",
    "runtime",
    "infrastructure",
];

fn validate(commit: &str, name: &str) -> Result<(), String> {
    if commit.len() != 40 || !commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("commit must be a full 40-hex SHA".into());
    }
    if !name.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return Err("snapshot name must match [A-Za-z0-9][A-Za-z0-9-]*".into());
    }
    Ok(())
}

fn git<'a>(process: &'a dyn ProcessOps, cwd: &Path) -> forge_clients::process::ProcessCall<'a> {
    process
        .call("git")
        .cwd(cwd)
        .env(EnvPolicy::Cleared {
            retain: ["PATH", "LANG", "LC_ALL"].map(str::to_owned).to_vec(),
            set: [
                ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
                ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
                ("GIT_TERMINAL_PROMPT".into(), "0".into()),
            ]
            .into(),
        })
        .bounded_timeout(Duration::from_secs(600))
}

fn prepare(
    process: &dyn ProcessOps,
    repository: &Path,
    commit: &str,
    staging: &Path,
) -> Result<(), String> {
    let source = staging.join("source");
    let output = staging.join("output");
    std::fs::create_dir(&source).map_err(|err| err.to_string())?;
    checked(git(process, &source).args(["init", "--quiet"]))?;
    let repository = repository.to_str().ok_or("repository path must be UTF-8")?;
    checked(git(process, &source).args([
        "fetch",
        "--quiet",
        "--no-tags",
        "--depth=1",
        "--",
        repository,
        commit,
    ]))?;
    checked(git(process, &source).args(["checkout", "--quiet", "--detach", commit]))?;

    std::fs::create_dir(source.join("src/rust/target"))
        .map_err(|err| format!("cannot create empty source target mountpoint: {err}"))?;
    std::fs::create_dir_all(output.join("target")).map_err(|err| err.to_string())?;
    std::fs::create_dir(output.join("cargo")).map_err(|err| err.to_string())?;
    let cargo_home = output
        .join("cargo")
        .to_str()
        .ok_or("staging path must be UTF-8")?
        .to_owned();
    for workspace in WORKSPACES {
        checked(
            process
                .call("cargo")
                .args(["fetch", "--locked", "--manifest-path"])
                .arg(format!("src/rust/{workspace}/Cargo.toml"))
                .cwd(&source)
                .env(EnvPolicy::InheritWith(
                    [("CARGO_HOME".into(), cargo_home.clone())].into(),
                ))
                .bounded_timeout(Duration::from_secs(1800)),
        )
        .map_err(|err| format!("{workspace} dependency fetch failed: {err}"))?;
    }
    Ok(())
}

/// Execute `release-snapshot stage --commit SHA --name NAME` from a clean checkout.
/// The final directory appears only after all six locked fetches complete.
pub fn run(args: &[String], fs: &dyn FsOps, process: &dyn ProcessOps) -> Result<PathBuf, String> {
    let Some((action, args)) = args.split_first() else {
        return Err("expected release-snapshot stage".into());
    };
    if action != "stage" {
        return Err("expected release-snapshot stage".into());
    }
    let flags = named_flags(args, &["--commit", "--name"])?;
    let commit = flags.get("--commit").ok_or("missing --commit")?;
    let name = flags.get("--name").ok_or("missing --name")?;
    validate(commit, name)?;
    let commit = commit.to_ascii_lowercase();
    let cwd = std::env::current_dir().map_err(|err| err.to_string())?;
    stage(&cwd, &Path::new(ROOT).join(name), &commit, fs, process)
}

fn stage(
    cwd: &Path,
    destination: &Path,
    commit: &str,
    fs: &dyn FsOps,
    process: &dyn ProcessOps,
) -> Result<PathBuf, String> {
    let repository = checked(git(process, cwd).args(["rev-parse", "--show-toplevel"]))?;
    let repository = PathBuf::from(
        String::from_utf8(repository.stdout)
            .map_err(|err| err.to_string())?
            .trim_end_matches('\n'),
    );
    let status = checked(git(process, &repository).args([
        "status",
        "--porcelain=v1",
        "--untracked-files=all",
        "--ignore-submodules=none",
    ]))?;
    if !status.stdout.is_empty() {
        return Err("snapshot staging requires a clean checkout".into());
    }
    checked(git(process, &repository).args(["cat-file", "-e", &format!("{commit}^{{commit}}")]))?;

    if !matches!(destination.symlink_metadata(), Err(err) if err.kind() == std::io::ErrorKind::NotFound)
    {
        return Err(format!(
            "snapshot destination is unavailable: {}",
            destination.display()
        ));
    }
    let FsResponse::Path(staging) = fs
        .execute(FsRequest::CreateTempDir {
            parent: destination.parent().map(Path::to_path_buf),
            prefix: ".release-snapshot".into(),
        })
        .map_err(|err| err.to_string())?
    else {
        return Err("unexpected staging directory response".into());
    };
    let result = prepare(process, &repository, commit, &staging)
        .and_then(|()| std::fs::rename(&staging, destination).map_err(|err| err.to_string()));
    if let Err(err) = result {
        fs.execute(FsRequest::RemoveDirAll(staging))
            .map_err(|cleanup| format!("{err}; staging cleanup failed: {cleanup}"))?;
        return Err(err);
    }
    Ok(destination.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_clients::fs::{FsConfig, FsService, SystemFsClient};
    use forge_clients::process::{ProcessService, SystemProcessClient, boot::Config};

    #[test]
    fn rejects_unpinned_commits_and_paths() {
        let commit = "6f36bfa1a5da78206ef744ac8862c71678fc41d8";
        assert!(validate(commit, "publisher-1").is_ok());
        assert!(validate("main", "publisher-1").is_err());
        assert!(validate(commit, "../publisher-1").is_err());
    }

    #[test]
    fn stages_pinned_checkout_with_six_locked_manifests_and_rejects_dirty_source() {
        let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
        let process = ProcessService::from_io(SystemProcessClient::new(Config::default()));
        let FsResponse::Path(root) = fs
            .execute(FsRequest::CreateTempDir {
                parent: None,
                prefix: "release-snapshot-fixture".into(),
            })
            .unwrap()
        else {
            panic!("fixture directory missing");
        };
        let result = exercise_snapshot(&root, &fs, &process);
        fs.execute(FsRequest::RemoveDirAll(root)).unwrap();
        result.unwrap();
    }

    fn exercise_snapshot(
        root: &Path,
        fs: &dyn FsOps,
        process: &dyn ProcessOps,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let repository = root.join("repo");
        std::fs::create_dir(&repository)?;
        checked(git(process, &repository).args(["init", "--quiet"]))?;
        for workspace in WORKSPACES {
            let package = repository.join("src/rust").join(workspace);
            std::fs::create_dir_all(package.join("src"))?;
            std::fs::write(package.join("src/lib.rs"), "")?;
            std::fs::write(
                package.join("Cargo.toml"),
                format!(
                    "[package]\nname = {workspace:?}\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n"
                ),
            )?;
            std::fs::write(
                package.join("Cargo.lock"),
                format!("version = 4\n\n[[package]]\nname = {workspace:?}\nversion = \"0.1.0\"\n"),
            )?;
        }
        std::fs::write(repository.join(".gitignore"), "/src/rust/target/\n")?;
        checked(git(process, &repository).args(["add", "."]))?;
        checked(git(process, &repository).args([
            "-c",
            "user.name=Forge Fixture",
            "-c",
            "user.email=forge@example.invalid",
            "commit",
            "--quiet",
            "-m",
            "snapshot fixture",
        ]))?;
        let head = checked(git(process, &repository).args(["rev-parse", "HEAD"]))?;
        let head = std::str::from_utf8(&head.stdout)?.trim();
        let output = root.join("snapshot");
        std::fs::write(repository.join("dirty"), "untracked")?;
        assert_eq!(
            stage(&repository, &output, head, fs, process).unwrap_err(),
            "snapshot staging requires a clean checkout"
        );
        assert!(!output.exists());
        std::fs::remove_file(repository.join("dirty"))?;
        stage(&repository, &output, head, fs, process)?;
        let source = output.join("source");
        let pinned = checked(git(process, &source).args(["rev-parse", "HEAD"]))?;
        assert_eq!(std::str::from_utf8(&pinned.stdout)?.trim(), head);
        assert!(
            std::fs::read_dir(source.join("src/rust/target"))?
                .next()
                .is_none()
        );
        assert!(output.join("output/cargo").is_dir());
        assert!(output.join("output/target").is_dir());
        let status = checked(git(process, &source).args(["status", "--porcelain=v1"]))?;
        assert!(status.stdout.is_empty());
        assert!(stage(&repository, &output, head, fs, process).is_err());
        Ok(())
    }
}
