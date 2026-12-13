//! Mission Control component roles with readiness from the captured inventory.

use super::report::{ClaimPhase, Deployment, Namespace, ResourceReport};
use super::schema::{object, values};
use crate::ports::DocError;
use forge_template::{Schema, Template, Value};

const TEMPLATE: &str = include_str!("../../resources/k3s/components.svg.forge");

pub(super) fn render(report: &ResourceReport) -> Result<String, DocError> {
    let apps = namespace(report, "mission-control");
    let database = namespace(report, "database");
    let ci = namespace(report, "cicd");
    let system = namespace(report, "kube-system");

    let roles = [
        ("portal", deployment(apps, "forge-portal")),
        ("source_agent", deployment(apps, "forge-source-agent")),
        ("mcp", deployment(apps, "forge-mcp")),
        ("firewall", deployment(apps, "forge-host-firewall")),
        ("pg_proxy", deployment(database, "forge-pg-proxy")),
        ("pg_manager", deployment(database, "postgres-manager")),
        ("postgres", statefulset(database, "postgres16")),
        ("relay", deployment(ci, "forge-event-relay")),
        ("jetstream", statefulset(ci, "forge-jetstream")),
        ("guardian", deployment(ci, "forge-branch-guardian")),
        ("orchestrator", deployment(ci, "forge-release-orchestrator")),
        ("planner", deployment(ci, "forge-ci-planner")),
        ("dns", deployment(system, "coredns")),
        ("provisioner", deployment(system, "local-path-provisioner")),
        ("metrics", deployment(system, "metrics-server")),
    ];
    let context = values([
        ("captured", Value::Text(report.captured_at_utc.clone())),
        (
            "roles",
            Value::Object(
                roles
                    .into_iter()
                    .map(|(name, resource)| (name.into(), status(resource)))
                    .collect(),
            ),
        ),
        ("apps_storage", Value::Text(storage(apps))),
        ("database_storage", Value::Text(storage(database))),
        ("ci_storage", Value::Text(storage(ci))),
        (
            "postgres_claim",
            Value::Text(claim(database, "data-postgres16-0")),
        ),
        (
            "jetstream_claim",
            Value::Text(claim(ci, "data-forge-jetstream-0")),
        ),
        (
            "agent_proxies",
            Value::Text(group(ci, "-proxy-smoke", "agent proxies")),
        ),
        (
            "workbenches",
            Value::Text(group(ci, "-workbench", "workbenches")),
        ),
        ("cronjobs", Value::Text(cronjobs(ci))),
    ]);
    let schema = object([
        ("captured", Schema::Text),
        (
            "roles",
            Schema::Object {
                fields: roles
                    .into_iter()
                    .map(|(name, _)| {
                        (
                            name.into(),
                            forge_template::Field {
                                schema: object([("label", Schema::Text), ("tone", Schema::Text)]),
                                required: true,
                            },
                        )
                    })
                    .collect(),
                allow_unknown: false,
            },
        ),
        ("apps_storage", Schema::Text),
        ("database_storage", Schema::Text),
        ("ci_storage", Schema::Text),
        ("postgres_claim", Schema::Text),
        ("jetstream_claim", Schema::Text),
        ("agent_proxies", Schema::Text),
        ("workbenches", Schema::Text),
        ("cronjobs", Schema::Text),
    ]);
    Template::parse(TEMPLATE)
        .and_then(|template| template.render(&context, &schema))
        .map_err(super::template_error)
}

fn namespace<'a>(report: &'a ResourceReport, name: &str) -> Option<&'a Namespace> {
    report
        .namespaces
        .iter()
        .find(|namespace| namespace.name == name)
}

fn deployment<'a>(namespace: Option<&'a Namespace>, name: &str) -> Option<&'a Deployment> {
    namespace?
        .deployments
        .iter()
        .find(|resource| resource.name == name)
}

fn statefulset<'a>(namespace: Option<&'a Namespace>, name: &str) -> Option<&'a Deployment> {
    namespace?
        .statefulsets
        .iter()
        .find(|resource| resource.name == name)
}

fn status(resource: Option<&Deployment>) -> Value {
    let (label, tone) = match resource {
        Some(item) if item.desired == 0 => ("Scaled to zero".to_owned(), "absent"),
        Some(item) => (
            format!("{}/{} replicas ready", item.ready, item.desired),
            if item.ready >= item.desired {
                "ready"
            } else {
                "attention"
            },
        ),
        None => ("Not in snapshot".to_owned(), "absent"),
    };
    values([
        ("label", Value::Text(label)),
        ("tone", Value::Text(tone.into())),
    ])
}

fn storage(namespace: Option<&Namespace>) -> String {
    let claims = namespace.map_or(&[][..], |ns| ns.claims.as_slice());
    let bound = claims
        .iter()
        .filter(|item| item.phase == ClaimPhase::Bound)
        .count();
    let pending = claims
        .iter()
        .filter(|item| item.phase == ClaimPhase::Pending)
        .count();
    format!(
        "PVCs  ·  {bound} bound  /  {pending} pending  /  {} total",
        claims.len()
    )
}

fn claim(namespace: Option<&Namespace>, name: &str) -> String {
    let phase = namespace
        .and_then(|ns| ns.claims.iter().find(|item| item.name == name))
        .map(|item| match item.phase {
            ClaimPhase::Bound => "Bound",
            ClaimPhase::Pending => "Pending",
            ClaimPhase::Lost => "Lost",
            ClaimPhase::Unknown => "Unknown",
        })
        .unwrap_or("Not in snapshot");
    format!("Data PVC · {phase}")
}

fn group(namespace: Option<&Namespace>, suffix: &str, label: &str) -> String {
    let resources = namespace
        .into_iter()
        .flat_map(|ns| &ns.deployments)
        .filter(|item| item.name.ends_with(suffix));
    let total = resources.clone().count();
    let ready = resources
        .filter(|item| item.desired > 0 && item.ready >= item.desired)
        .count();
    format!("{ready}/{total} {label} ready")
}

fn cronjobs(namespace: Option<&Namespace>) -> String {
    let count = namespace.map_or(0, |ns| ns.cronjobs.len());
    format!("{count} CronJobs")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn component_readiness_and_claim_status_come_from_the_report() {
        let report = ResourceReport::parse(
            br#"{
            "schema_version": 1, "captured_at_utc": "2026-12-13T13:00:00Z",
            "namespaces": [{"name": "database", "deployments": [], "pods": [],
                "statefulsets": [{"name": "postgres16", "desired": 2, "ready": 1}],
                "claims": [{"name": "data-postgres16-0", "phase": "Pending"}]
            }]
        }"#,
        )
        .unwrap();
        let svg = render(&report).unwrap();
        assert!(svg.contains("1/2 replicas ready"));
        assert!(svg.contains("Data PVC · Pending"));
        assert!(svg.contains("0 bound  /  1 pending  /  1 total"));
        assert!(svg.contains("Not in snapshot"));
    }
}
