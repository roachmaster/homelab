use super::*;
use std::cell::Cell;

const HOST: &str = "mcp.fixture.example";
const FALLBACK: &str = "http://localhost:8791";
const GATEWAY: &str = "http://10.43.0.241:8791";

fn declaration() -> TunnelDeclaration {
    TunnelDeclaration {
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
                "originRequest":{"httpHostHeader":"localhost:8791","noHappyEyeballs":true}},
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
