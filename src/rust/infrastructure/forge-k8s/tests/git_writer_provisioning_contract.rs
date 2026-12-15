//! The host provisions GitHub tokens for workspace-control. Writer Jobs get no key.
use std::{fs, path::Path};

#[test]
fn setup_provisions_per_agent_github_tokens_without_deploy_keys() {
    let deploy = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../src/resources/deploy");
    let runner = deploy.join("mission-control/agent-runner");
    assert!(!runner
        .join("provision-git-writer-secrets.sh")
        .try_exists()
        .unwrap());
    let setup = fs::read_to_string(runner.join("setup-runner.sh")).unwrap();
    for retired in ["git-writer", "FORGE_GIT_WRITERS_DIR", "id_ed25519"] {
        assert!(
            !setup.contains(retired),
            "runner still provisions {retired}"
        );
    }

    let (_, body) = setup
        .split_once("for proxy_agent in codex grok agy muse; do")
        .unwrap();
    let (tokens, _) = body.split_once("    done").unwrap();
    for required in [
        "github-tokens/$proxy_agent.token",
        r#"proxy_token=$(<"$proxy_token_file")"#,
        r#"printf '%s' "$proxy_token" |"#,
        r#"create secret generic "forge-$proxy_agent-github-token""#,
        "--namespace cicd --type=Opaque --from-file=token=/dev/stdin",
        "kubectl apply -f -",
    ] {
        assert!(tokens.contains(required), "missing token step {required}");
    }
}
