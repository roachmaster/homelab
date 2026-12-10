//! Validation and non-rewriting release command contracts.

use super::*;
#[path = "../../../../../tests/support/runtime_artifact_pod.rs"]
mod observation;

const MAIN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn remote(output: &str) -> K3sResponse {
    K3sResponse {
        exit_code: 0,
        stdout: output.as_bytes().to_vec(),
        stderr: String::new(),
    }
}

#[test]
fn observes_only_one_canonical_release_ref() {
    assert_eq!(read_head(remote(""), RELEASE_REF).unwrap(), None);
    assert_eq!(
        read_head(remote(&format!("{MAIN}\t{RELEASE_REF}\n")), RELEASE_REF).unwrap(),
        Some(MAIN.into())
    );
    assert!(read_head(
        remote(&format!(
            "{MAIN}\t{RELEASE_REF}\n{MAIN}\trefs/heads/other\n"
        )),
        RELEASE_REF
    )
    .is_err());
    assert!(read_head(remote(&format!("{MAIN}\trefs/heads/main\n")), RELEASE_REF).is_err());
}

#[test]
fn release_push_can_only_advance_the_configured_ref_without_force() {
    let config = K3sConfig::default();
    assert!(git_request(
        &config,
        &K3sRequest::RuntimeReleaseAdvance {
            commit: "--force".into()
        }
    )
    .is_err());
    let request = git_request(
        &config,
        &K3sRequest::RuntimeReleaseAdvance {
            commit: MAIN.into(),
        },
    )
    .unwrap();
    assert!(request.argv.ends_with(&[
        "push".into(),
        "--porcelain".into(),
        REMOTE.into(),
        format!("{MAIN}:{RELEASE_REF}")
    ]));
    assert!(request.argv.iter().all(|arg| !arg.contains("--force")));
}

#[test]
fn healthy_replay_requires_the_exact_read_only_binary_mount() {
    use serde_json::json;
    let input = Input {
        role: crate::runtime_release::RuntimeRole::Ci,
        artifact: "/artifact".into(),
        commit: MAIN.into(),
        sha256: "a".repeat(64),
    };
    let image = "localhost/forge-base:rust-1.97.1-bookworm-v2";
    let spec = observation::pod("ci", "forge-ci-service", "ci", "binaries", MAIN, image);
    let mut deployment = json!({"items":[{
        "metadata":{"name":"ci","namespace":"cicd","generation":1,"annotations":{
            "meta.helm.sh/release-name":"ci","meta.helm.sh/release-namespace":"cicd"}},
        "spec":{"template":{"metadata":{"annotations":{"forge.thedevex.com/release-commit":MAIN,
            "forge.thedevex.com/release-sha256":input.sha256,"forge.thedevex.com/release-claim-uid":"claim-id"}},
            "spec":spec}},
        "status":{"observedGeneration":1,"availableReplicas":1,"readyReplicas":1,"updatedReplicas":1,"replicas":1}}]});
    let healthy = |observed: &serde_json::Value| {
        already_activated(
            observed, "ci", "cicd", "binaries", &input, "claim-id", image,
        )
    };
    assert!(healthy(&deployment));
    for (key, value) in [
        ("subPath", json!("releases/old/bin/forge-ci-service")),
        ("name", json!("other")),
        ("readOnly", json!(false)),
        ("mountPath", json!("/unused")),
        ("subPathExpr", json!("$(REV)")),
    ] {
        let mut changed = deployment.clone();
        changed["items"][0]["spec"]["template"]["spec"]["initContainers"][0]["volumeMounts"][0]
            [key] = value;
        assert!(!healthy(&changed), "{key}");
    }
    for (path, value) in [
        ("/volumes/1/emptyDir", json!(null)),
        ("/volumes/2/configMap/name", json!("unrelated")),
        ("/initContainers/0/image", json!("other")),
        ("/initContainers/0/args/2", json!("/another-binary")),
        ("/initContainers/0/env/0/value", json!("other-role")),
        ("/initContainers/1/command", json!(["true"])),
        ("/initContainers/1/volumeMounts/0/readOnly", json!(false)),
        ("/containers/0/readinessProbe", json!(null)),
        (
            "/containers/0/readinessProbe",
            json!({"tcpSocket":{"port":8792}}),
        ),
        (
            "/containers/0/readinessProbe/exec/command",
            json!(["/usr/bin/true"]),
        ),
        ("/containers/0/command", json!(["/other"])),
        (
            "/containers/0/securityContext/readOnlyRootFilesystem",
            json!(false),
        ),
        ("/containers/0/volumeMounts/0/readOnly", json!(false)),
    ] {
        let mut changed = deployment.clone();
        *changed["items"][0]["spec"]["template"]["spec"]
            .pointer_mut(path)
            .unwrap() = value;
        assert!(!healthy(&changed), "{path}");
    }
    for changes in [
        json!({"name":"late-writer","volumeMounts":[{"name":"runtime","mountPath":"/other"}]}),
        json!({"name":"late-writer","volumeMounts":[{"name":"runtime","mountPath":"/other","readOnly":false}]}),
    ] {
        let mut changed = deployment.clone();
        changed["items"][0]["spec"]["template"]["spec"]["initContainers"]
            .as_array_mut()
            .unwrap()
            .push(changes);
        assert!(!healthy(&changed));
    }
    let mut unavailable = deployment.clone();
    unavailable["items"][0]["status"]["availableReplicas"] = json!(0);
    assert!(!healthy(&unavailable));
    deployment["items"][0]["spec"]["template"]["spec"]["initContainers"] = json!([]);
    assert!(!healthy(&deployment));
}
