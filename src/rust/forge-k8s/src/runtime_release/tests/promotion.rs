//! Validation and non-rewriting release command contracts.

use super::*;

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
