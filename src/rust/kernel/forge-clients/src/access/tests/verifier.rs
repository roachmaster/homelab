//! Signed synthetic assertions, with only their public key stored in the repository.
use crate::access::{AccessPrincipal, AccessVerifier};
use serde_json::{json, Value};
fn fixtures() -> Value {
    serde_json::from_str(include_str!(
        "../../../../../tests/fixtures/cloudflare-access.json"
    ))
    .unwrap()
}
#[test]
fn identity_requires_a_signed_application_token_for_the_configured_origin() {
    let f = fixtures();
    let policy = AccessVerifier::from_bytes(&serde_json::to_vec(&f["policy"]).unwrap()).unwrap();
    let check = |name: &str, now| policy.verify_at(f[name].as_str().unwrap(), now);
    let now = 1800000000;
    assert_eq!(
        check("person", now),
        Some(AccessPrincipal::Person("human-fixture".into()))
    );
    assert_eq!(
        check("service", now),
        Some(AccessPrincipal::Service("fixture.access".into()))
    );
    for name in [
        "wrong_app",
        "wrong_issuer",
        "global_session",
        "no_subject",
        "unknown_key",
        "wrong_alg",
        "future",
    ] {
        assert_eq!(check(name, now), None, "{name}");
    }
    assert_eq!(check("person", 4102444800), None);
    assert_eq!(check("person", 1699999999), None);
    let token = f["person"].as_str().unwrap();
    assert!(policy.admit([token, token].into_iter()).is_none());
    let (message, _) = token.rsplit_once('.').unwrap();
    assert!(policy.verify_at(&format!("{message}.AAAA"), now).is_none());
}
#[test]
fn a_malformed_operator_keyset_cannot_enable_an_origin() {
    let f = fixtures();
    for (ptr, v) in [
        ("/team_name", json!("a/b")),
        ("/audience", json!("missing")),
        ("/jwks/keys", json!([])),
        ("/jwks/keys/0/use", json!("enc")),
        ("/jwks/keys/0/n", json!("bad")),
        ("/jwks/keys/0/kty", json!("oct")),
        (
            "/jwks/keys",
            json!([
                f["policy"]["jwks"]["keys"][0],
                f["policy"]["jwks"]["keys"][0]
            ]),
        ),
    ] {
        let mut doc = f["policy"].clone();
        *doc.pointer_mut(ptr).unwrap() = v;
        assert!(
            AccessVerifier::from_bytes(&serde_json::to_vec(&doc).unwrap()).is_err(),
            "{ptr}"
        );
    }
}

#[test]
fn a_portal_assertion_must_name_the_configured_single_operator() {
    let f = fixtures();
    let mut policy = f["policy"].clone();
    for (subject, admitted) in [
        (None, false),
        (Some("other-operator"), false),
        (Some("human-fixture"), true),
    ] {
        policy["operator_subject"] = json!(subject);
        let verifier = AccessVerifier::from_bytes(&serde_json::to_vec(&policy).unwrap()).unwrap();
        assert_eq!(
            verifier.admits_operator(f["person"].as_str().into_iter()),
            admitted
        );
        assert!(!verifier.admits_operator(f["service"].as_str().into_iter()));
    }
}
