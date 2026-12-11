//! Verify role credentials and the narrow broker network paths without contacting a cluster.
#[path = "../../../tests/support/jetstream_chart.rs"]
mod chart;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[test]
#[ignore = "requires the installed Helm client"]
fn rendered_role_credentials_and_namespaces_match_both_sides_of_the_broker_route() {
    let docs = chart::documents();
    let mut credentials = BTreeMap::new();
    let mut distinct = BTreeSet::new();
    for doc in docs.iter().filter(|doc| doc["kind"] == "Secret") {
        let name = doc["metadata"]["name"].as_str().unwrap();
        let ns = doc["metadata"]["namespace"].as_str().unwrap();
        let secret = doc["data"]["password"].as_str().unwrap();
        assert!(!secret.is_empty());
        assert!(credentials.insert((ns, name), &doc["data"]).is_none());
        if ns == "cicd" {
            assert!(
                distinct.insert(secret),
                "two broker users share one verifier"
            );
        } else {
            assert!(name.starts_with("forge-jetstream-release-"));
        }
    }
    let policy = docs
        .iter()
        .find(|d| d["metadata"]["name"] == "forge-jetstream-isolation")
        .unwrap();
    let from = policy["spec"]["ingress"][0]["from"].as_array().unwrap();
    let mut remotes = BTreeSet::new();
    for (role, ns) in [
        ("portal", "mission-control"),
        ("mcp", "mission-control"),
        ("source-agent", "mission-control"),
        ("ci", "cicd"),
        ("pg-proxy", "database"),
        ("event-relay", "cicd"),
        ("branch-guardian", "cicd"),
        ("github-observer", "cicd"),
    ] {
        let secret = format!("forge-jetstream-release-{role}");
        let canonical = credentials[&("cicd", secret.as_str())];
        assert!(
            canonical == credentials[&(ns, secret.as_str())],
            "subscriber credential differs from its broker account"
        );
        if ns != "cicd" {
            remotes.insert((ns, secret));
        }
        let pod = json!({"matchLabels":{"app.kubernetes.io/name":format!("forge-release-{role}"),"forge.thedevex.com/release-consumer":role}});
        let ns_selector = |n: &str| json!({"matchLabels":{"kubernetes.io/metadata.name":n}});
        assert!(from.contains(&json!({"namespaceSelector":ns_selector(ns),"podSelector":pod})));
        let egress = docs
            .iter()
            .find(|d| {
                d["kind"] == "NetworkPolicy"
                    && d["metadata"]["name"] == format!("forge-release-{role}-broker")
            })
            .unwrap();
        assert_eq!(egress["metadata"]["namespace"], ns);
        assert_eq!(egress["spec"]["podSelector"], pod);
        let rules = egress["spec"]["egress"].as_array().unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(
            rules[0],
            json!({"to":[{"namespaceSelector":ns_selector("cicd"),"podSelector":{"matchLabels":{"app.kubernetes.io/name":"forge-jetstream"}}}],
            "ports":[{"protocol":"TCP","port":4222}]})
        );
        assert_eq!(
            rules[1]["to"][0]["namespaceSelector"],
            ns_selector("kube-system")
        );
        assert_eq!(
            rules[1]["to"][0]["podSelector"],
            json!({"matchLabels":{"k8s-app":"kube-dns"}})
        );
        assert!(rules[1]["ports"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["port"] == 53));
    }
    let placed: BTreeSet<_> = credentials
        .keys()
        .filter(|(ns, _)| *ns != "cicd")
        .map(|(ns, name)| (*ns, name.to_string()))
        .collect();
    assert_eq!(placed, remotes);
    assert_eq!(
        from.iter()
            .filter(|entry| entry.get("namespaceSelector").is_some())
            .count(),
        8
    );
    assert!(from
        .iter()
        .all(|entry| entry.get("namespaceSelector").is_none()
            || entry.get("podSelector").is_some_and(Value::is_object)));
}
