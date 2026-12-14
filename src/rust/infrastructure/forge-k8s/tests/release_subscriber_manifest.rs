//! Verify role credentials and the narrow broker network paths without contacting a cluster.
#[path = "../../../tests/support/jetstream_chart.rs"]
mod chart;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

const NATS_SERVER_CONF_TEMPLATE: &str =
    include_str!("../../../../resources/deploy/k8s/charts/forge-jetstream/files/nats-server.conf");
const JETSTREAM_WORKSPACE_TPL: &str = include_str!(
    "../../../../resources/deploy/k8s/charts/forge-jetstream/templates/_workspace.tpl"
);
const RELEASE_ROLES_JSON: &str = include_str!(
    "../../../../resources/deploy/k8s/charts/forge-jetstream/files/release-roles.json"
);
const OWNED_RELEASE_CONSUMERS_JSON: &str = include_str!(
    "../../../../resources/deploy/k8s/charts/forge-jetstream/files/owned-release-consumers.json"
);

const EXPECTED_RELEASE_ROLES: [&str; 9] = [
    "portal",
    "mcp",
    "source-agent",
    "ci",
    "pg-proxy",
    "event-relay",
    "branch-guardian",
    "github-observer",
    "github-ingress",
];

#[test]
fn release_subscriber_template_grants_stager_inbox_for_all_eight_roles() {
    let mut configured_roles = BTreeSet::new();
    for raw in [RELEASE_ROLES_JSON, OWNED_RELEASE_CONSUMERS_JSON] {
        let entries: Vec<Value> = serde_json::from_str(raw).expect("parse release roles json");
        for entry in entries {
            configured_roles.insert(
                entry["name"]
                    .as_str()
                    .expect("release role name")
                    .to_owned(),
            );
        }
    }
    let expected: BTreeSet<String> = EXPECTED_RELEASE_ROLES
        .iter()
        .map(|r| (*r).to_owned())
        .collect();
    assert_eq!(configured_roles, expected);
    assert!(
        NATS_SERVER_CONF_TEMPLATE.contains("# release subscriber accounts"),
        "nats-server.conf must retain the release subscriber accounts anchor"
    );
    let (_, release_users_block) = JETSTREAM_WORKSPACE_TPL
        .split_once("define \"forge-jetstream.release-users\"")
        .expect("missing forge-jetstream.release-users template");
    let (release_users_block, _) = release_users_block
        .split_once("define \"forge-jetstream.roles\"")
        .expect("missing forge-jetstream.roles template");
    assert!(
        release_users_block.contains(
            "subscribe: [\"_INBOX.FORGE.RELEASE.{{ upper $role }}.>\", \"_INBOX.stager.{{ $role }}.>\"]"
        ),
        "release-users template must grant both _INBOX.FORGE.RELEASE.<ROLE>.> and _INBOX.stager.<role>.>"
    );
}

#[test]
#[ignore = "requires the installed Helm client"]
fn rendered_role_credentials_and_namespaces_match_both_sides_of_the_broker_route() {
    let docs = chart::documents();
    let rendered_nats_conf = docs
        .iter()
        .find(|d| d["kind"] == "ConfigMap" && d["metadata"]["name"] == "forge-jetstream")
        .expect("missing forge-jetstream ConfigMap")["data"]["nats-server.conf"]
        .as_str()
        .expect("missing rendered nats-server.conf");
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
        ("github-ingress", "cicd"),
    ] {
        let secret = format!("forge-jetstream-release-{role}");
        let canonical = credentials[&("cicd", secret.as_str())];
        assert!(
            canonical == credentials[&(ns, secret.as_str())],
            "subscriber credential differs from its broker account"
        );
        let user_block = rendered_nats_conf
            .split_once(&format!("user: \"release-{role}\""))
            .unwrap_or_else(|| {
                panic!("rendered nats-server.conf missing user block for release-{role}")
            })
            .1
            .split_once('}')
            .expect("unclosed permissions block for release user")
            .0;
        let subscribe = user_block
            .lines()
            .find(|line| line.contains("subscribe:"))
            .unwrap_or_else(|| panic!("release-{role} block missing subscribe line"))
            .trim();
        assert_eq!(
            subscribe,
            format!(
                "subscribe: [\"_INBOX.FORGE.RELEASE.{}.>\", \"_INBOX.stager.{role}.>\"]",
                role.to_ascii_uppercase()
            ),
            "release-{role} subscribe grants drifted"
        );
        if ns != "cicd" {
            remotes.insert((ns, secret));
        }
        let pod = json!({"matchLabels":{"app.kubernetes.io/name":format!("forge-release-{role}"),"forge.thedevex.com/release-consumer":role}});
        let ns_selector = |n: &str| json!({"matchLabels":{"kubernetes.io/metadata.name":n}});
        assert!(from.contains(&json!({"namespaceSelector":ns_selector(ns),"podSelector":pod})));
        if ns != "cicd" {
            let runtime_stager_pod = json!({
                "matchLabels": {
                    "app.kubernetes.io/name": format!("forge-{role}"),
                    "forge.thedevex.com/role": role,
                    "forge.thedevex.com/jetstream-client": "true"
                }
            });
            assert!(
                from.contains(&json!({"namespaceSelector": ns_selector(ns), "podSelector": runtime_stager_pod})),
                "missing cross-namespace runtime stager ingress rule for {ns}/forge-{role}"
            );
        }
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
        13
    );
    assert!(from
        .iter()
        .all(|entry| entry.get("namespaceSelector").is_none()
            || entry.get("podSelector").is_some_and(Value::is_object)));
}
