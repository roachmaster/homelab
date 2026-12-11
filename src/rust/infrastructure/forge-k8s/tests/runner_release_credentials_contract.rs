//! Host provisioning must mint the three release credentials the runner already
//! loads, keep them pairwise disjoint, and publish the global release root.

use std::{fs, path::PathBuf};

const RELEASE_TOKENS: [&str; 3] = [
    "release-publish.token",
    "service-stager.token",
    "mac-node-artifact-fetch.token",
];

const PRIOR_CREDENTIALS: [&str; 6] = [
    "token",
    "drive-packet.token",
    "github-observer.token",
    "github-observer.hmac",
    "github-ingress.token",
    "github-ingress.hmac",
];

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .expect("canonicalize repo root")
}

fn runner_dir() -> PathBuf {
    repo_root().join("src/resources/deploy/mission-control/agent-runner")
}

fn peers_for(script: &str, token: &str) -> Vec<String> {
    let marker = format!("ensure_disjoint_token \"$secrets/{token}\"");
    let line = script
        .lines()
        .find(|line| line.contains(&marker))
        .unwrap_or_else(|| panic!("setup-runner.sh does not mint {token}"));
    line.split_whitespace()
        .skip(1)
        .filter_map(|arg| {
            arg.strip_prefix("\"$secrets/")
                .and_then(|rest| rest.strip_suffix('"'))
        })
        .skip(1)
        .map(str::to_owned)
        .collect()
}

#[test]
fn setup_runner_mints_disjoint_release_tokens_and_units_load_them() {
    let script = fs::read_to_string(runner_dir().join("setup-runner.sh")).unwrap();
    assert!(
        script.contains("ensure_disjoint_token()"),
        "release tokens must reuse the disjoint helper"
    );
    let mut minted = Vec::new();
    for token in RELEASE_TOKENS {
        let peers = peers_for(&script, token);
        for prior in PRIOR_CREDENTIALS {
            assert!(
                peers.iter().any(|peer| peer == prior),
                "{token} must be disjoint from existing credential {prior}"
            );
        }
        for earlier in &minted {
            assert!(
                peers.iter().any(|peer| peer == earlier),
                "{token} must be disjoint from {earlier}"
            );
        }
        minted.push(token.to_owned());
    }

    for unit in [
        "forge-agent-runner.service",
        "forge-agent-runner-dispatch.service",
    ] {
        let text = fs::read_to_string(runner_dir().join(unit)).unwrap();
        assert!(
            text.contains("Environment=FORGE_RELEASE_GLOBAL_ROOT=/global-release"),
            "{unit} must set FORGE_RELEASE_GLOBAL_ROOT"
        );
        for token in RELEASE_TOKENS {
            let entry = format!("LoadCredential={token}:/etc/homelab-forge/agent-runner/{token}");
            assert!(text.contains(&entry), "{unit} missing {entry}");
        }
    }
}
