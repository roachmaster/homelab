use super::*;
use std::cell::Cell;

const HOST: &str = "mcp.fixture.example";
const FALLBACK: &str = "http://localhost:8791";
const GATEWAY: &str = "http://10.43.0.241:8791";

fn declaration() -> TunnelDeclaration {
    TunnelDeclaration {
        access: AccessApplication {
            team_name: "fixture-team".into(),
            audience: "a".repeat(64),
        },
        account: "11111111111111111111111111111111".into(),
        tunnel: "5a5a6326-dcaa-4068-afcc-4c1fef0a720d".into(),
        hostname: HOST.into(),
        namespace: "database".into(),
        service: "fixture-gateway".into(),
        expected_origin: FALLBACK.into(),
        gateway_origin: GATEWAY.into(),
    }
}

fn topology() -> Value {
    json!({
        "ingress":[
            {"hostname":HOST,"service":FALLBACK,
                "originRequest":{"httpHostHeader":"localhost:8791","noHappyEyeballs":true,"access":{"required":true,"teamName":"fixture-team","audTag":["a".repeat(64)]}}},
            {"hostname":"portal.fixture.example","service":"http://localhost:9000"},
            {"service":"http_status:404"}
        ],
        "warp-routing":{"enabled":false}
    })
}

#[test]
fn tunnel_dry_run_reports_dispatch_transition_without_replacement() {
    let reads = Cell::new(0);
    let observed = topology();
    let report = reconcile_origin(
        declaration(),
        false,
        false,
        || {
            reads.set(reads.get() + 1);
            Ok(observed.clone())
        },
        |_| panic!("dry run must not replace ingress"),
    )
    .unwrap();
    assert_eq!(
        report,
        TunnelReport {
            hostname: HOST.into(),
            old_origin: FALLBACK.into(),
            desired_origin: GATEWAY.into(),
            changed: false,
        }
    );
    assert_eq!(reads.get(), 1);
}

#[test]
fn tunnel_stages_one_dispatch_route_and_rollback_restores_the_prior_snapshot() {
    let old = topology();
    let reads = Cell::new(0);
    let mut staged = Value::Null;
    let report = reconcile_origin(
        declaration(),
        true,
        false,
        || {
            reads.set(reads.get() + 1);
            Ok(old.clone())
        },
        |sent| {
            assert_eq!(reads.get(), 2);
            assert_eq!(sent["ingress"][0]["hostname"], HOST);
            assert_eq!(sent["ingress"][0]["service"], GATEWAY);
            assert!(sent["ingress"][0]["path"]
                .as_str()
                .unwrap()
                .contains("/forge/v1/dispatch"));
            assert_eq!(
                &sent["ingress"].as_array().unwrap()[1..],
                old["ingress"].as_array().unwrap()
            );
            assert_eq!(sent["warp-routing"], old["warp-routing"]);
            staged = sent.clone();
            Ok(sent)
        },
    )
    .unwrap();
    assert!(report.changed);
    let replay = reconcile_origin(
        declaration(),
        true,
        false,
        || Ok(staged.clone()),
        |_| panic!("identical replay must not write"),
    )
    .unwrap();
    assert!(!replay.changed);
    assert_eq!(replay.old_origin, GATEWAY);

    let rollback = reconcile_origin(
        declaration(),
        true,
        true,
        || Ok(staged.clone()),
        |sent| {
            assert_eq!(sent, old);
            Ok(sent)
        },
    )
    .unwrap();
    assert!(rollback.changed);
    assert_eq!(rollback.desired_origin, FALLBACK);
}

#[test]
fn changed_ingress_and_unconfirmed_replacement_fail_closed() {
    let old = topology();
    let mut changed = old.clone();
    changed["ingress"][1]["service"] = json!("http://localhost:9001");
    let mut responses = [old.clone(), changed].into_iter();
    let report = reconcile_origin(
        declaration(),
        true,
        false,
        || Ok(responses.next().expect("unexpected extra read")),
        |_| panic!("snapshot drift forbids replacement"),
    );
    assert_eq!(
        report,
        Err(invalid(
            "the tunnel configuration changed during this operation"
        ))
    );
    assert!(responses.next().is_none());

    let report = reconcile_origin(
        declaration(),
        true,
        false,
        || Ok(old.clone()),
        |_| Ok(old.clone()),
    );
    assert_eq!(
        report,
        Err(K8sError::HttpProbe(
            "Cloudflare returned a different tunnel route".into()
        ))
    );
}

#[test]
fn a_legacy_route_upgrade_protects_dispatch_and_oauth_with_one_write_through_rollback() {
    let mut original = topology();
    original["ingress"][0]["originRequest"]
        .as_object_mut()
        .unwrap()
        .remove("access");
    let mut legacy = original["ingress"][0].clone();
    legacy["service"] = json!(GATEWAY);
    legacy["path"] = json!(DISPATCH_PATH);
    original["ingress"]
        .as_array_mut()
        .unwrap()
        .insert(0, legacy);
    let mut captured = None;
    let report = reconcile_origin(
        declaration(),
        true,
        false,
        || Ok(original.clone()),
        |sent| {
            captured = Some(sent.clone());
            Ok(sent)
        },
    )
    .unwrap();
    assert!(report.changed);
    assert_eq!(report.old_origin, GATEWAY);
    let protected = captured.unwrap();
    let required = declaration().access.policy().unwrap();
    assert_eq!(protected["ingress"][0]["originRequest"]["access"], required);
    assert_eq!(protected["ingress"][1]["originRequest"]["access"], required);
    assert_eq!(
        protected["ingress"][0]["originRequest"]["httpHostHeader"],
        HOST
    );
    assert_eq!(
        protected["ingress"][1]["originRequest"]["httpHostHeader"],
        "localhost:8791"
    );
    assert_eq!(protected["ingress"][2], original["ingress"][2]);
    assert!(
        !reconcile_origin(
            declaration(),
            true,
            false,
            || Ok(protected.clone()),
            |_| panic!("duplicate write")
        )
        .unwrap()
        .changed
    );
    let report = reconcile_origin(
        declaration(),
        true,
        true,
        || Ok(protected.clone()),
        |sent| {
            assert_eq!(sent["ingress"].as_array().unwrap().len(), 3);
            assert_eq!(sent["ingress"][0]["service"], FALLBACK);
            assert_eq!(sent["ingress"][0]["originRequest"]["access"], required);
            Ok(sent)
        },
    )
    .unwrap();
    assert!(report.changed);
}

#[test]
fn wrong_application_or_shadowed_fallback_prevents_publication_and_a_stripped_policy_fails_readback(
) {
    for scope in ["audience", "team", "inherited", "wildcard", "catchall"] {
        let mut old = topology();
        match scope {
            "audience" => {
                old["ingress"][0]["originRequest"]["access"]["audTag"] = json!(["b".repeat(64)])
            }
            "team" => {
                old["ingress"][0]["originRequest"]["access"]["teamName"] = json!("wrong-team")
            }
            "inherited" => {
                old["ingress"][0]["originRequest"]
                    .as_object_mut()
                    .unwrap()
                    .remove("access");
                old["originRequest"] = json!({"access":{"required":true,"teamName":"other","audTag":["a".repeat(64)]}});
            }
            "wildcard" => old["ingress"].as_array_mut().unwrap().insert(
                0,
                json!({"hostname":"*.fixture.example","service":"http://localhost:8000"}),
            ),
            "catchall" => old["ingress"]
                .as_array_mut()
                .unwrap()
                .insert(0, json!({"service":"http_status:404"})),
            _ => unreachable!(),
        }
        assert!(
            reconcile_origin(
                declaration(),
                true,
                false,
                || Ok(old.clone()),
                |_| panic!("invalid {scope} wrote to tunnel")
            )
            .is_err(),
            "{scope}"
        );
    }
    let old = topology();
    for rule in [0, 1] {
        let result = reconcile_origin(
            declaration(),
            true,
            false,
            || Ok(old.clone()),
            |mut observed| {
                observed["ingress"][rule]["originRequest"]
                    .as_object_mut()
                    .unwrap()
                    .remove("access");
                Ok(observed)
            },
        );
        assert!(result.is_err(), "provider removed Access from rule {rule}");
    }
}
