//! Dry-run contract tests for `provision-git-writer-secrets.sh`.
//!
//! Uses only temporary synthetic fixture tokens (never real credentials) and
//! bounded `SystemProcessClient` execution to prove that provisioning:
//! 1. Fails closed when any agent credential file is missing.
//! 2. Fails closed when two agents have identical credential files.
//! 3. Fails closed when two agents have different files/logins but share the
//!    same `github.com` password token.
//! 4. Fails closed on placeholder tokens or unsafe permissions.
//! 5. Succeeds on four distinct `0600` operator-supplied fixtures without
//!    leaking secret contents to stdout/stderr.

use forge_clients::process::{
    boot::Config, EnvPolicy, ProcessOps, ProcessRequest, ProcessService, StdinPolicy, StdioPolicy,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .expect("canonicalize repo root")
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "forge-git-writer-prov-{label}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        Self(dir)
    }

    fn write_netrc(&self, agent: &str, content: &str, mode: u32) {
        let path = self.0.join(format!("{agent}.netrc"));
        fs::write(&path, content).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run_dry_run(script: &Path, source_dir: &Path) -> (i32, String, String) {
    let process = ProcessService::from_io(SystemProcessClient::new(Config::default()));
    let mut env_set = BTreeMap::new();
    env_set.insert("PATH".into(), "/usr/bin:/bin".into());
    let out = process
        .execute(ProcessRequest {
            argv: vec![
                "/usr/bin/env".into(),
                "bash".into(),
                script.to_string_lossy().into_owned(),
                "--source-dir".into(),
                source_dir.to_string_lossy().into_owned(),
                "--namespace".into(),
                "cicd".into(),
                "--dry-run".into(),
            ],
            cwd: Some(repo_root()),
            env: EnvPolicy::Cleared {
                retain: Vec::new(),
                set: env_set,
            },
            stdin: StdinPolicy::Null,
            stdio: StdioPolicy::Capture {
                max_stdout: Some(65536),
                max_stderr: Some(65536),
                discard_stderr: false,
            },
            timeout: TimeoutPolicy::Bounded(Duration::from_secs(10)),
            teardown: TeardownPolicy::KillChild,
            credentials: None,
        })
        .expect("run provision-git-writer-secrets.sh");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn provision_git_writer_secrets_enforces_four_distinct_operator_credentials() {
    let script = repo_root()
        .join("src/resources/deploy/mission-control/agent-runner/provision-git-writer-secrets.sh");
    assert!(script.is_file(), "missing provisioning script");

    // 1. Fails when one of the four agent files is missing.
    let missing = TempDir::new("missing");
    for (agent, tok) in [
        ("codex", "fixture_token_codex_9a8b7c6d"),
        ("grok", "fixture_token_grok_1e2f3a4b"),
        ("agy", "fixture_token_agy_5c6d7e8f"),
    ] {
        missing.write_netrc(
            agent,
            &format!("machine github.com\nlogin forge-{agent}-bot\npassword {tok}\n"),
            0o600,
        );
    }
    let (code, _, stderr) = run_dry_run(&script, &missing.0);
    assert_ne!(code, 0, "missing muse credential must fail");
    assert!(
        stderr.contains("missing operator-supplied credential file for agent 'muse'"),
        "unexpected stderr: {stderr}"
    );

    // 2. Fails when two agents have identical files.
    let dup_file = TempDir::new("dup-file");
    let shared =
        "machine github.com\nlogin forge-shared-bot\npassword fixture_shared_tok_11111111\n";
    dup_file.write_netrc("codex", shared, 0o600);
    dup_file.write_netrc("grok", shared, 0o600);
    dup_file.write_netrc(
        "agy",
        "machine github.com\nlogin forge-agy-bot\npassword fixture_agy_tok_22222222\n",
        0o600,
    );
    dup_file.write_netrc(
        "muse",
        "machine github.com\nlogin forge-muse-bot\npassword fixture_muse_tok_33333333\n",
        0o600,
    );
    let (code, _, stderr) = run_dry_run(&script, &dup_file.0);
    assert_ne!(code, 0, "identical credential files must fail");
    assert!(
        stderr.contains("duplicate git-writer credential file"),
        "unexpected stderr: {stderr}"
    );
    assert!(!stderr.contains("fixture_shared_tok_11111111"));

    // 3. Fails when two agents have different files/logins/comments but share the same password token.
    let dup_tok = TempDir::new("dup-token");
    dup_tok.write_netrc(
        "codex",
        "# codex comment\nmachine github.com login forge-codex-bot password fixture_reused_tok_99999999\n",
        0o600,
    );
    dup_tok.write_netrc(
        "grok",
        "machine github.com\n  login forge-grok-bot\n  password fixture_grok_tok_44444444\n",
        0o600,
    );
    dup_tok.write_netrc(
        "agy",
        "machine github.com\n  login forge-agy-bot\n  password fixture_reused_tok_99999999\n",
        0o600,
    );
    dup_tok.write_netrc(
        "muse",
        "machine github.com\n  login forge-muse-bot\n  password fixture_muse_tok_55555555\n",
        0o600,
    );
    let (code, _, stderr) = run_dry_run(&script, &dup_tok.0);
    assert_ne!(
        code, 0,
        "shared GitHub password token across agents must fail"
    );
    assert!(
        stderr.contains("duplicate git-writer GitHub token"),
        "unexpected stderr: {stderr}"
    );
    assert!(!stderr.contains("fixture_reused_tok_99999999"));

    // 4. Fails on unsafe permissions (0644).
    let bad_perm = TempDir::new("bad-perm");
    for (agent, tok) in [
        ("codex", "fixture_tok_codex_aaaa1111"),
        ("grok", "fixture_tok_grok_bbbb2222"),
        ("agy", "fixture_tok_agy_cccc3333"),
        ("muse", "fixture_tok_muse_dddd4444"),
    ] {
        let mode = if agent == "agy" { 0o644 } else { 0o600 };
        bad_perm.write_netrc(
            agent,
            &format!("machine github.com\nlogin forge-{agent}-bot\npassword {tok}\n"),
            mode,
        );
    }
    let (code, _, stderr) = run_dry_run(&script, &bad_perm.0);
    assert_ne!(code, 0, "group/world-readable netrc must fail");
    assert!(
        stderr.contains("unsafe permissions"),
        "unexpected stderr: {stderr}"
    );

    // 5. Fails closed on Codex's multi-record bypass: two agents share the FIRST
    //    (effective) `machine github.com` credential while the second agent appends
    //    a decoy `machine github.com` record with a unique token.
    let multi_record = TempDir::new("multi-record-bypass");
    multi_record.write_netrc(
        "codex",
        "machine github.com\n  login forge-codex-bot\n  password fixture_effective_shared_77777777\n",
        0o600,
    );
    multi_record.write_netrc(
        "grok",
        "machine github.com\n  login forge-grok-bot\n  password fixture_grok_tok_44444444\n",
        0o600,
    );
    multi_record.write_netrc(
        "agy",
        concat!(
            "machine github.com\n  login forge-agy-bot\n  password fixture_effective_shared_77777777\n",
            "machine github.com\n  login forge-agy-decoy\n  password fixture_decoy_unique_88888888\n",
        ),
        0o600,
    );
    multi_record.write_netrc(
        "muse",
        "machine github.com\n  login forge-muse-bot\n  password fixture_muse_tok_55555555\n",
        0o600,
    );
    let (code, stdout, stderr) = run_dry_run(&script, &multi_record.0);
    assert_ne!(
        code, 0,
        "multi-record netrc attempting to hide shared effective first credential must fail"
    );
    assert!(
        stderr.contains("exactly one unambiguous 'machine github.com' record"),
        "unexpected stderr: {stderr}"
    );
    assert!(
        !stdout.contains("fixture_effective_shared_77777777")
            && !stderr.contains("fixture_effective_shared_77777777")
            && !stdout.contains("fixture_decoy_unique_88888888")
            && !stderr.contains("fixture_decoy_unique_88888888"),
        "provisioning output must never leak credential tokens"
    );

    // 6. Fails closed on `default` shadowing record or duplicate `password` field within one record.
    for (label, agy_netrc) in [
        (
            "default-shadow",
            concat!(
                "default login forge-shared password fixture_effective_shared_77777777\n",
                "machine github.com login forge-agy-bot password fixture_decoy_unique_88888888\n",
            ),
        ),
        (
            "dup-password-field",
            "machine github.com login forge-agy-bot password fixture_effective_shared_77777777 password fixture_decoy_unique_88888888\n",
        ),
    ] {
        let dir = TempDir::new(label);
        dir.write_netrc(
            "codex",
            "machine github.com login forge-codex-bot password fixture_effective_shared_77777777\n",
            0o600,
        );
        dir.write_netrc(
            "grok",
            "machine github.com login forge-grok-bot password fixture_grok_tok_44444444\n",
            0o600,
        );
        dir.write_netrc("agy", agy_netrc, 0o600);
        dir.write_netrc(
            "muse",
            "machine github.com login forge-muse-bot password fixture_muse_tok_55555555\n",
            0o600,
        );
        let (code, stdout, stderr) = run_dry_run(&script, &dir.0);
        assert_ne!(code, 0, "{label} must fail closed");
        assert!(
            stderr.contains("exactly one unambiguous 'machine github.com' record"),
            "{label} unexpected stderr: {stderr}"
        );
        assert!(
            !stdout.contains("fixture_effective_shared_77777777")
                && !stderr.contains("fixture_effective_shared_77777777")
                && !stdout.contains("fixture_decoy_unique_88888888")
                && !stderr.contains("fixture_decoy_unique_88888888"),
            "{label} must never leak credential tokens"
        );
    }

    // 7. Fails closed on quoted/unquoted duplicate pair (Codex residual: curl strips
    //    double quotes around `"secret"` and sends the same Basic credentials as `secret`)
    //    as well as any non-bare token (standalone quotes, backslashes, inline `#`, CRLF).
    for (label, codex_pw, agy_netrc, secret_needle) in [
        (
            "quoted-unquoted-duplicate-pair",
            "fixture_quoted_dup_66666666",
            "machine github.com\n  login forge-agy-bot\n  password \"fixture_quoted_dup_66666666\"\n",
            "fixture_quoted_dup_66666666",
        ),
        (
            "standalone-quoted-password",
            "fixture_codex_bare_11111111",
            "machine github.com\n  login forge-agy-bot\n  password \"fixture_unique_quoted_22222222\"\n",
            "fixture_unique_quoted_22222222",
        ),
        (
            "backslash-in-password",
            "fixture_codex_bare_11111111",
            "machine github.com\n  login forge-agy-bot\n  password fixture_back\\slash_33333333\n",
            "fixture_back",
        ),
        (
            "inline-hash-comment",
            "fixture_codex_bare_11111111",
            "machine github.com login forge-agy-bot password fixture_inline_hash_44444444 #comment\n",
            "fixture_inline_hash_44444444",
        ),
        (
            "crlf-duplicate-pair",
            "fixture_crlf_dup_55555555",
            "machine github.com\r\nlogin forge-agy-bot\r\npassword fixture_crlf_dup_55555555\r\n",
            "fixture_crlf_dup_55555555",
        ),
    ] {
        let dir = TempDir::new(label);
        dir.write_netrc(
            "codex",
            &format!("machine github.com\nlogin forge-codex-bot\npassword {codex_pw}\n"),
            0o600,
        );
        dir.write_netrc(
            "grok",
            "machine github.com\nlogin forge-grok-bot\npassword fixture_grok_tok_44444444\n",
            0o600,
        );
        dir.write_netrc("agy", agy_netrc, 0o600);
        dir.write_netrc(
            "muse",
            "machine github.com\nlogin forge-muse-bot\npassword fixture_muse_tok_55555555\n",
            0o600,
        );
        let (code, stdout, stderr) = run_dry_run(&script, &dir.0);
        assert_ne!(code, 0, "{label} must fail closed");
        assert!(
            stderr.contains("must use unambiguous bare tokens"),
            "{label} unexpected stderr: {stderr}"
        );
        assert!(
            !stdout.contains(secret_needle) && !stderr.contains(secret_needle),
            "{label} must never leak credential tokens"
        );
    }

    // 8. Passes on four distinct 0600 operator-supplied credentials without leaking secrets.
    let valid = TempDir::new("valid");
    let tokens = [
        ("codex", "fixture_tok_codex_aaaa1111"),
        ("grok", "fixture_tok_grok_bbbb2222"),
        ("agy", "fixture_tok_agy_cccc3333"),
        ("muse", "fixture_tok_muse_dddd4444"),
    ];
    for (agent, tok) in tokens {
        valid.write_netrc(
            agent,
            &format!("machine github.com\nlogin forge-{agent}-bot\npassword {tok}\n"),
            0o600,
        );
    }
    let (code, stdout, stderr) = run_dry_run(&script, &valid.0);
    assert_eq!(
        code, 0,
        "four distinct fixtures must pass dry-run: {stderr}"
    );
    for (agent, tok) in tokens {
        assert!(
            stdout.contains(&format!("OK dry-run: Secret/forge-{agent}-git-writer")),
            "missing dry-run confirmation for {agent}: {stdout}"
        );
        assert!(
            !stdout.contains(tok) && !stderr.contains(tok),
            "provisioning output must never leak credential tokens"
        );
    }
}
