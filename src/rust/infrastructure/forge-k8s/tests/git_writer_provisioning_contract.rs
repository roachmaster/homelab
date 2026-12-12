//! Contract tests for `provision-git-writer-secrets.sh` (per-agent SSH deploy keys).
//!
//! Uses only temporary synthetic Ed25519 keypairs (never real credentials) and
//! bounded `SystemProcessClient` execution to prove that provisioning:
//! 1. Fails closed when any agent key directory, private key, or public key is missing.
//! 2. Fails closed when any private key is group/world accessible (`0644`, `0640`, `0604`).
//! 3. Fails closed when a key file is corrupt/unparseable or `.pub` does not match `id_ed25519`.
//! 4. Fails closed when two agents share either identical private key files or
//!    different private key files (e.g. different comment/checkint) with the same
//!    public-key fingerprint.
//! 5. Succeeds in `--dry-run` mode on four distinct `0600`/`0400` keypairs,
//!    reporting all four Secrets with the exact key set `{id_ed25519, known_hosts, config}`
//!    and never leaking key material to stdout/stderr.
//! 6. Invokes `--kubectl` with the exact Secret key set `{id_ed25519, known_hosts, config}`,
//!    pinned GitHub ed25519 `known_hosts`, and pinned OpenSSH `config`, without leaking
//!    key material to stdout/stderr.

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

const PINNED_GITHUB_KNOWN_HOSTS: &str =
    "github.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";

const PINNED_SSH_CONFIG_LINES: [&str; 6] = [
    "Host github.com",
    "User git",
    "IdentityFile /home/forge/.ssh/id_ed25519",
    "IdentitiesOnly yes",
    "StrictHostKeyChecking yes",
    "UserKnownHostsFile /home/forge/.ssh/known_hosts",
];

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

    fn write_keypair(&self, agent: &str, kp: &SyntheticKeypair, priv_mode: u32) {
        let dir = self.0.join(agent);
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let priv_path = dir.join("id_ed25519");
        let pub_path = dir.join("id_ed25519.pub");
        fs::write(&priv_path, &kp.private_pem).unwrap();
        fs::set_permissions(&priv_path, fs::Permissions::from_mode(priv_mode)).unwrap();
        fs::write(&pub_path, &kp.public_line).unwrap();
        fs::set_permissions(&pub_path, fs::Permissions::from_mode(0o644)).unwrap();
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone)]
struct SyntheticKeypair {
    seed32: [u8; 32],
    pub32: [u8; 32],
    private_pem: String,
    public_line: String,
    pub_blob_b64: String,
    priv_body_needle: String,
}

fn b64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn push_ssh_str(buf: &mut Vec<u8>, data: &[u8]) {
    buf.extend_from_slice(&(data.len() as u32).to_be_bytes());
    buf.extend_from_slice(data);
}

fn encode_openssh_ed25519(
    seed32: [u8; 32],
    pub32: [u8; 32],
    checkint: u32,
    comment: &str,
) -> SyntheticKeypair {
    let mut pub_blob = Vec::new();
    push_ssh_str(&mut pub_blob, b"ssh-ed25519");
    push_ssh_str(&mut pub_blob, &pub32);

    let mut priv_block = Vec::new();
    priv_block.extend_from_slice(&checkint.to_be_bytes());
    priv_block.extend_from_slice(&checkint.to_be_bytes());
    push_ssh_str(&mut priv_block, b"ssh-ed25519");
    push_ssh_str(&mut priv_block, &pub32);
    let mut sk64 = Vec::with_capacity(64);
    sk64.extend_from_slice(&seed32);
    sk64.extend_from_slice(&pub32);
    push_ssh_str(&mut priv_block, &sk64);
    push_ssh_str(&mut priv_block, comment.as_bytes());
    let mut pad = 1u8;
    while priv_block.len() % 8 != 0 {
        priv_block.push(pad);
        pad += 1;
    }

    let mut raw = Vec::new();
    raw.extend_from_slice(b"openssh-key-v1\0");
    push_ssh_str(&mut raw, b"none");
    push_ssh_str(&mut raw, b"none");
    push_ssh_str(&mut raw, b"");
    raw.extend_from_slice(&1u32.to_be_bytes());
    push_ssh_str(&mut raw, &pub_blob);
    push_ssh_str(&mut raw, &priv_block);

    let b64 = b64_encode(&raw);
    let mut private_pem = String::from("-----BEGIN OPENSSH PRIVATE KEY-----\n");
    for chunk in b64.as_bytes().chunks(70) {
        private_pem.push_str(std::str::from_utf8(chunk).unwrap());
        private_pem.push('\n');
    }
    private_pem.push_str("-----END OPENSSH PRIVATE KEY-----\n");

    let pub_blob_b64 = b64_encode(&pub_blob);
    let public_line = format!("ssh-ed25519 {pub_blob_b64} {comment}\n");
    let priv_body_needle = b64[24..56].to_string();

    SyntheticKeypair {
        seed32,
        pub32,
        private_pem,
        public_line,
        pub_blob_b64,
        priv_body_needle,
    }
}

fn generate_ed25519_keypair(comment: &str, checkint: u32) -> SyntheticKeypair {
    let process = ProcessService::from_io(SystemProcessClient::new(Config::default()));
    let mut env_set = BTreeMap::new();
    env_set.insert("PATH".into(), "/usr/bin:/bin".into());

    let gen = process
        .execute(ProcessRequest {
            argv: vec![
                "/usr/bin/openssl".into(),
                "genpkey".into(),
                "-algorithm".into(),
                "ED25519".into(),
                "-outform".into(),
                "DER".into(),
            ],
            cwd: None,
            env: EnvPolicy::Cleared {
                retain: Vec::new(),
                set: env_set.clone(),
            },
            stdin: StdinPolicy::Null,
            stdio: StdioPolicy::Capture {
                max_stdout: Some(4096),
                max_stderr: Some(4096),
                discard_stderr: false,
            },
            timeout: TimeoutPolicy::Bounded(Duration::from_secs(10)),
            teardown: TeardownPolicy::KillChild,
            credentials: None,
        })
        .expect("openssl genpkey ED25519");
    assert_eq!(gen.status.code(), Some(0), "openssl genpkey failed");
    assert_eq!(gen.stdout.len(), 48, "expected 48-byte PKCS#8 Ed25519 DER");
    let mut seed32 = [0u8; 32];
    seed32.copy_from_slice(&gen.stdout[16..48]);

    let pub_out = process
        .execute(ProcessRequest {
            argv: vec![
                "/usr/bin/openssl".into(),
                "pkey".into(),
                "-inform".into(),
                "DER".into(),
                "-pubout".into(),
                "-outform".into(),
                "DER".into(),
            ],
            cwd: None,
            env: EnvPolicy::Cleared {
                retain: Vec::new(),
                set: env_set,
            },
            stdin: StdinPolicy::Bytes(gen.stdout),
            stdio: StdioPolicy::Capture {
                max_stdout: Some(4096),
                max_stderr: Some(4096),
                discard_stderr: false,
            },
            timeout: TimeoutPolicy::Bounded(Duration::from_secs(10)),
            teardown: TeardownPolicy::KillChild,
            credentials: None,
        })
        .expect("openssl pkey -pubout");
    assert_eq!(pub_out.status.code(), Some(0), "openssl pkey failed");
    assert_eq!(
        pub_out.stdout.len(),
        44,
        "expected 44-byte SPKI Ed25519 DER"
    );
    let mut pub32 = [0u8; 32];
    pub32.copy_from_slice(&pub_out.stdout[12..44]);

    encode_openssh_ed25519(seed32, pub32, checkint, comment)
}

fn run_script(script: &Path, args: &[String]) -> (i32, String, String) {
    let process = ProcessService::from_io(SystemProcessClient::new(Config::default()));
    let mut env_set = BTreeMap::new();
    env_set.insert("PATH".into(), "/usr/bin:/bin".into());
    let mut argv = vec![
        "/usr/bin/env".into(),
        "bash".into(),
        script.to_string_lossy().into_owned(),
    ];
    argv.extend_from_slice(args);
    let out = process
        .execute(ProcessRequest {
            argv,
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
            timeout: TimeoutPolicy::Bounded(Duration::from_secs(15)),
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

fn run_dry_run(script: &Path, source_dir: &Path) -> (i32, String, String) {
    run_script(
        script,
        &[
            "--source-dir".into(),
            source_dir.to_string_lossy().into_owned(),
            "--namespace".into(),
            "cicd".into(),
            "--dry-run".into(),
        ],
    )
}

fn assert_no_key_leak(stdout: &str, stderr: &str, keypairs: &[&SyntheticKeypair]) {
    assert!(
        !stdout.contains("BEGIN OPENSSH PRIVATE KEY")
            && !stderr.contains("BEGIN OPENSSH PRIVATE KEY"),
        "provisioning output must never leak private key PEM headers"
    );
    for kp in keypairs {
        assert!(
            !stdout.contains(&kp.priv_body_needle)
                && !stderr.contains(&kp.priv_body_needle)
                && !stdout.contains(&kp.pub_blob_b64)
                && !stderr.contains(&kp.pub_blob_b64),
            "provisioning output must never leak SSH key material"
        );
    }
}

#[test]
fn provision_git_writer_secrets_enforces_four_distinct_ssh_deploy_keys() {
    let script = repo_root()
        .join("src/resources/deploy/mission-control/agent-runner/provision-git-writer-secrets.sh");
    assert!(script.is_file(), "missing provisioning script");

    // 0. Provisioning script retains zero legacy netrc references and pins GitHub host key + ssh config.
    let raw_script = fs::read_to_string(&script).unwrap();
    assert!(
        !raw_script.contains("netrc"),
        "provisioning script must not retain legacy netrc references"
    );
    assert!(raw_script.contains(PINNED_GITHUB_KNOWN_HOSTS));
    for line in PINNED_SSH_CONFIG_LINES {
        assert!(
            raw_script.contains(line),
            "provisioning script missing pinned ssh config directive `{line}`"
        );
    }

    let kp_codex = generate_ed25519_keypair("forge-writer-codex", 0x1111_2222);
    let kp_grok = generate_ed25519_keypair("forge-writer-grok", 0x3333_4444);
    let kp_agy = generate_ed25519_keypair("forge-writer-agy", 0x5555_6666);
    let kp_muse = generate_ed25519_keypair("forge-writer-muse", 0x7777_8888);
    let all_kps = [&kp_codex, &kp_grok, &kp_agy, &kp_muse];

    // 1. Fails closed when any agent directory, private key, or public key is missing.
    let missing_agent = TempDir::new("missing-agent");
    missing_agent.write_keypair("codex", &kp_codex, 0o600);
    missing_agent.write_keypair("grok", &kp_grok, 0o600);
    missing_agent.write_keypair("agy", &kp_agy, 0o600);
    let (code, stdout, stderr) = run_dry_run(&script, &missing_agent.0);
    assert_ne!(code, 0, "missing muse SSH key directory must fail");
    assert!(
        stderr.contains("missing SSH key directory for agent 'muse'"),
        "unexpected stderr: {stderr}"
    );
    assert_no_key_leak(&stdout, &stderr, &all_kps);

    let missing_pub = TempDir::new("missing-pub");
    for (agent, kp) in [
        ("codex", &kp_codex),
        ("grok", &kp_grok),
        ("agy", &kp_agy),
        ("muse", &kp_muse),
    ] {
        missing_pub.write_keypair(agent, kp, 0o600);
    }
    fs::remove_file(missing_pub.0.join("grok/id_ed25519.pub")).unwrap();
    let (code, stdout, stderr) = run_dry_run(&script, &missing_pub.0);
    assert_ne!(code, 0, "missing .pub file must fail");
    assert!(
        stderr.contains("missing SSH public key for agent 'grok'"),
        "unexpected stderr: {stderr}"
    );
    assert_no_key_leak(&stdout, &stderr, &all_kps);

    // 2. Fails closed on group/world-accessible private key permissions (0644, 0640, 0604).
    for mode in [0o644u32, 0o640, 0o604] {
        let bad_perm = TempDir::new(&format!("bad-perm-{mode:o}"));
        for (agent, kp) in [
            ("codex", &kp_codex),
            ("grok", &kp_grok),
            ("agy", &kp_agy),
            ("muse", &kp_muse),
        ] {
            let m = if agent == "agy" { mode } else { 0o600 };
            bad_perm.write_keypair(agent, kp, m);
        }
        let (code, stdout, stderr) = run_dry_run(&script, &bad_perm.0);
        assert_ne!(
            code, 0,
            "group/world-accessible private key ({mode:o}) must fail"
        );
        assert!(
            stderr.contains("unsafe permissions"),
            "unexpected stderr for mode {mode:o}: {stderr}"
        );
        assert_no_key_leak(&stdout, &stderr, &all_kps);
    }

    // 3. Fails closed on corrupt/unparseable private key.
    let corrupt_priv = TempDir::new("corrupt-priv");
    for (agent, kp) in [
        ("codex", &kp_codex),
        ("grok", &kp_grok),
        ("agy", &kp_agy),
        ("muse", &kp_muse),
    ] {
        corrupt_priv.write_keypair(agent, kp, 0o600);
    }
    fs::write(
        corrupt_priv.0.join("codex/id_ed25519"),
        "-----BEGIN OPENSSH PRIVATE KEY-----\nnot-valid-key-material\n-----END OPENSSH PRIVATE KEY-----\n",
    )
    .unwrap();
    fs::set_permissions(
        corrupt_priv.0.join("codex/id_ed25519"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let (code, stdout, stderr) = run_dry_run(&script, &corrupt_priv.0);
    assert_ne!(code, 0, "corrupt private key must fail");
    assert!(
        stderr.contains("cannot parse SSH keypair for agent 'codex'"),
        "unexpected stderr: {stderr}"
    );
    assert_no_key_leak(&stdout, &stderr, &all_kps);

    // 4. Fails closed when `.pub` does not match `id_ed25519`.
    let mismatch = TempDir::new("mismatched-pub");
    for (agent, kp) in [
        ("codex", &kp_codex),
        ("grok", &kp_grok),
        ("agy", &kp_agy),
        ("muse", &kp_muse),
    ] {
        mismatch.write_keypair(agent, kp, 0o600);
    }
    fs::write(mismatch.0.join("agy/id_ed25519.pub"), &kp_codex.public_line).unwrap();
    let (code, stdout, stderr) = run_dry_run(&script, &mismatch.0);
    assert_ne!(code, 0, "mismatched .pub must fail");
    assert!(
        stderr.contains("SSH public key does not match private key for agent 'agy'"),
        "unexpected stderr: {stderr}"
    );
    assert_no_key_leak(&stdout, &stderr, &all_kps);

    // 5. Fails closed when two agents have identical private key files.
    let dup_file = TempDir::new("dup-file");
    dup_file.write_keypair("codex", &kp_codex, 0o600);
    dup_file.write_keypair("grok", &kp_codex, 0o600);
    dup_file.write_keypair("agy", &kp_agy, 0o600);
    dup_file.write_keypair("muse", &kp_muse, 0o600);
    let (code, stdout, stderr) = run_dry_run(&script, &dup_file.0);
    assert_ne!(code, 0, "identical SSH private key files must fail");
    assert!(
        stderr.contains("duplicate git-writer SSH private key file"),
        "unexpected stderr: {stderr}"
    );
    assert_no_key_leak(&stdout, &stderr, &all_kps);

    // 6. Fails closed when two agents have DIFFERENT private key file bytes
    //    (different OpenSSH checkint + comment) backed by the SAME Ed25519 keypair
    //    (identical public-key fingerprint).
    let kp_codex_reencoded = encode_openssh_ed25519(
        kp_codex.seed32,
        kp_codex.pub32,
        0xDEAD_BEEF,
        "forge-writer-agy-alias",
    );
    assert_ne!(
        kp_codex.private_pem, kp_codex_reencoded.private_pem,
        "fixture must have distinct raw PEM bytes"
    );
    let dup_fp = TempDir::new("dup-fingerprint");
    dup_fp.write_keypair("codex", &kp_codex, 0o600);
    dup_fp.write_keypair("grok", &kp_grok, 0o600);
    dup_fp.write_keypair("agy", &kp_codex_reencoded, 0o600);
    dup_fp.write_keypair("muse", &kp_muse, 0o600);
    let (code, stdout, stderr) = run_dry_run(&script, &dup_fp.0);
    assert_ne!(
        code, 0,
        "duplicate public-key fingerprint across agents must fail"
    );
    assert!(
        stderr.contains("duplicate git-writer SSH key fingerprint"),
        "unexpected stderr: {stderr}"
    );
    assert_no_key_leak(
        &stdout,
        &stderr,
        &[&kp_codex, &kp_codex_reencoded, &kp_grok, &kp_muse],
    );

    // 7. Passes `--dry-run` on four distinct keypairs (mix of 0600 and 0400) without leaking key material.
    let valid = TempDir::new("valid");
    valid.write_keypair("codex", &kp_codex, 0o600);
    valid.write_keypair("grok", &kp_grok, 0o400);
    valid.write_keypair("agy", &kp_agy, 0o600);
    valid.write_keypair("muse", &kp_muse, 0o400);
    let (code, stdout, stderr) = run_dry_run(&script, &valid.0);
    assert_eq!(
        code, 0,
        "four distinct SSH keypairs must pass dry-run: {stderr}"
    );
    for agent in ["codex", "grok", "agy", "muse"] {
        assert!(
            stdout.contains(&format!(
                "OK dry-run: Secret/forge-{agent}-git-writer (namespace=cicd, source={}/{agent}/id_ed25519, keys=id_ed25519,known_hosts,config, distinct=true)",
                valid.0.display()
            )),
            "missing dry-run confirmation with exact key set for {agent}: {stdout}"
        );
    }
    assert_no_key_leak(&stdout, &stderr, &all_kps);

    // 8. Non-dry-run with a mock `--kubectl` proves exact Secret names, namespace,
    //    exact key set `{id_ed25519, known_hosts, config}`, pinned `known_hosts`,
    //    and pinned SSH `config` contents without leaking key material.
    let mock_dir = TempDir::new("mock-kubectl");
    let record_file = mock_dir.0.join("kubectl-calls.log");
    let captured_known_hosts = mock_dir.0.join("captured-known_hosts");
    let captured_config = mock_dir.0.join("captured-config");
    let mock_kubectl = mock_dir.0.join("fake-kubectl.sh");
    fs::write(
        &mock_kubectl,
        format!(
            r#"#!/usr/bin/env bash
set -euo pipefail
if [[ "${{1:-}}" == "create" ]]; then
    printf 'CREATE:%s\n' "$*" >> "{record}"
    for arg in "$@"; do
        case "$arg" in
            --from-file=known_hosts=*)
                cat "${{arg#--from-file=known_hosts=}}" > "{kh}"
                ;;
            --from-file=config=*)
                cat "${{arg#--from-file=config=}}" > "{cfg}"
                ;;
        esac
    done
    printf 'apiVersion: v1\nkind: Secret\n'
elif [[ "${{1:-}}" == "apply" ]]; then
    cat >/dev/null
    printf 'APPLY:%s\n' "$*" >> "{record}"
else
    exit 99
fi
"#,
            record = record_file.display(),
            kh = captured_known_hosts.display(),
            cfg = captured_config.display(),
        ),
    )
    .unwrap();
    fs::set_permissions(&mock_kubectl, fs::Permissions::from_mode(0o700)).unwrap();

    let (code, stdout, stderr) = run_script(
        &script,
        &[
            "--source-dir".into(),
            valid.0.to_string_lossy().into_owned(),
            "--namespace".into(),
            "cicd".into(),
            "--kubectl".into(),
            mock_kubectl.to_string_lossy().into_owned(),
        ],
    );
    assert_eq!(code, 0, "mock kubectl provisioning must succeed: {stderr}");
    assert_no_key_leak(&stdout, &stderr, &all_kps);

    let log = fs::read_to_string(&record_file).unwrap();
    let create_lines: Vec<&str> = log.lines().filter(|l| l.starts_with("CREATE:")).collect();
    assert_eq!(
        create_lines.len(),
        4,
        "must create exactly 4 Secrets: {log}"
    );
    for (idx, agent) in ["codex", "grok", "agy", "muse"].iter().enumerate() {
        let line = create_lines[idx];
        assert!(
            line.contains(&format!(
                "secret generic forge-{agent}-git-writer --namespace cicd"
            )),
            "unexpected create invocation for {agent}: {line}"
        );
        let from_files: Vec<&str> = line
            .split_whitespace()
            .filter(|tok| tok.starts_with("--from-file="))
            .collect();
        let keys: Vec<&str> = from_files
            .iter()
            .map(|tok| {
                tok.strip_prefix("--from-file=")
                    .unwrap()
                    .split_once('=')
                    .unwrap()
                    .0
            })
            .collect();
        assert_eq!(
            keys,
            vec!["id_ed25519", "known_hosts", "config"],
            "Secret forge-{agent}-git-writer must contain exact key set"
        );
        assert!(
            from_files[0].ends_with(&format!("/{agent}/id_ed25519")),
            "id_ed25519 must reference {agent}'s private key: {}",
            from_files[0]
        );
    }

    let kh_text = fs::read_to_string(&captured_known_hosts).unwrap();
    assert_eq!(kh_text.trim(), PINNED_GITHUB_KNOWN_HOSTS);
    let cfg_text = fs::read_to_string(&captured_config).unwrap();
    for directive in PINNED_SSH_CONFIG_LINES {
        assert!(
            cfg_text.contains(directive),
            "captured ssh config missing `{directive}`:\n{cfg_text}"
        );
    }
}
