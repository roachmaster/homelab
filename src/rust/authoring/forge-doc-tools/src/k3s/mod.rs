//! Pure rendering of an allowlisted, point-in-time K3s workload report.

mod capture;
mod components;
mod dag;
mod report;
mod schema;

pub(crate) use capture::{capture, now_utc_iso};

use crate::ports::DocError;
use forge_template::{Template, Value};
use report::{Namespace, Phase, ResourceReport};
use schema::{diagram_schema, values};

const SVG_TEMPLATE: &str = include_str!("../../resources/k3s/workloads.svg.forge");

pub(crate) fn render(bytes: &[u8]) -> Result<String, DocError> {
    let report = ResourceReport::parse(bytes)?;
    let template = Template::parse(SVG_TEMPLATE).map_err(template_error)?;
    template
        .render(&context(&report), &diagram_schema())
        .map_err(template_error)
}

pub(crate) fn render_components(bytes: &[u8]) -> Result<String, DocError> {
    components::render(&ResourceReport::parse(bytes)?)
}

pub(crate) fn render_dag(bytes: &[u8], topology: &[u8]) -> Result<String, DocError> {
    dag::render(&ResourceReport::parse(bytes)?, topology)
}

fn template_error(error: forge_template::TemplateError) -> DocError {
    DocError::Validation(format!("K3s diagram template: {error}"))
}

fn context(report: &ResourceReport) -> Value {
    let deployments = report.namespaces.iter().flat_map(|ns| &ns.deployments);
    let deployment_count = deployments.clone().count();
    let fully_ready = deployments
        .filter(|deployment| deployment.ready >= deployment.desired)
        .count();
    let pods = report
        .namespaces
        .iter()
        .map(|ns| ns.pods.len())
        .sum::<usize>();
    let summary = format!(
        "{} namespaces   /   {fully_ready} of {deployment_count} deployments meet ready target   /   {pods} pods",
        report.namespaces.len()
    );

    let mut bottom = [152, 152];
    let mut cards = Vec::new();
    for namespace in &report.namespaces {
        let column = usize::from(bottom[1] < bottom[0]);
        let (card, height) = card(namespace, 32 + column as i64 * 572, bottom[column]);
        cards.push(card);
        bottom[column] += height + 16;
    }
    let footer = bottom[0].max(bottom[1]) + 10;
    values([
        ("height", Value::Int(footer + 26)),
        ("footer_y", Value::Int(footer)),
        ("captured", Value::Text(report.captured_at_utc.clone())),
        ("summary", Value::Text(summary)),
        ("namespaces", Value::List(cards)),
    ])
}

fn card(namespace: &Namespace, x: i64, y: i64) -> (Value, i64) {
    let mut counts = [0; 5];
    let mut issues = Vec::new();
    let mut other_workloads = Vec::new();
    for pod in &namespace.pods {
        match pod.phase {
            Phase::Running => counts[0] += 1,
            Phase::Succeeded => counts[1] += 1,
            Phase::Failed => counts[2] += 1,
            Phase::Pending => counts[3] += 1,
            Phase::Unknown => counts[4] += 1,
        }
        let issue = match pod.phase {
            Phase::Running if !pod.ready => Some("POD NOT READY"),
            Phase::Failed => Some("POD FAILED"),
            Phase::Pending => Some("POD PENDING"),
            Phase::Unknown => Some("POD UNKNOWN"),
            _ => None,
        };
        if let Some(issue) = issue {
            issues.push((&pod.name, issue));
        } else if pod.phase == Phase::Running {
            match pod.controller_kind.as_deref() {
                Some("ReplicaSet" | "Job") => {}
                Some("StatefulSet") => other_workloads.push((&pod.name, "STATEFUL POD")),
                Some("DaemonSet") => other_workloads.push((&pod.name, "DAEMON POD")),
                _ => other_workloads.push((&pod.name, "OTHER POD")),
            }
        }
    }
    let [running, succeeded, failed, pending, unknown] = counts;
    let pod_counts = format!(
        "Pods   {running} running   {succeeded} succeeded   {failed} failed   {pending} pending   {unknown} unknown"
    );

    let mut rows = Vec::new();
    for deployment in &namespace.deployments {
        let tone = if deployment.ready >= deployment.desired {
            "ready"
        } else {
            "attention"
        };
        let detail = format!("DEPLOY  {}/{}", deployment.ready, deployment.desired);
        add_row(&mut rows, &deployment.name, &detail, tone);
    }
    for (name, detail) in other_workloads {
        add_row(&mut rows, name, detail, "neutral");
    }
    for (name, detail) in issues {
        add_row(&mut rows, name, detail, "attention");
    }
    let height = 78 + rows.len() as i64 * 27;
    let card = values([
        ("x", Value::Int(x)),
        ("y", Value::Int(y)),
        ("height", Value::Int(height)),
        ("name", Value::Text(namespace.name.clone())),
        ("pod_counts", Value::Text(pod_counts)),
        ("rows", Value::List(rows)),
    ]);
    (card, height)
}

fn add_row(rows: &mut Vec<Value>, name: &str, detail: &str, tone: &str) {
    let label = if name.len() > 43 {
        format!("{}…", &name[..42])
    } else {
        name.to_owned()
    };
    rows.push(values([
        ("y", Value::Int(69 + rows.len() as i64 * 27)),
        ("label", Value::Text(label)),
        ("detail", Value::Text(detail.to_owned())),
        ("name", Value::Text(name.to_owned())),
        ("tone", Value::Text(tone.to_owned())),
    ]));
}

#[cfg(test)]
mod tests {
    use super::render;

    const REPORT: &str = r#"{
      "schema_version": 1,
      "captured_at_utc": "2026-12-13T13:14:59Z",
      "namespaces": [
        {"name":"empty","deployments":[],"pods":[]},
        {"name":"cicd","deployments":[{"name":"planner","desired":2,"ready":1}],"pods":[
          {"name":"broker-0","phase":"Running","ready":true,"controller_kind":"StatefulSet"},
          {"name":"job-error","phase":"Failed","ready":false,"controller_kind":"Job"},
          {"name":"job-finished","phase":"Succeeded","ready":false,"controller_kind":"Job"}
        ]}
      ]
    }"#;

    #[test]
    fn workload_diagram_preserves_empty_namespaces_and_highlights_failures() {
        let svg = render(REPORT.as_bytes()).unwrap();
        for label in [
            "0 of 1 deployments meet ready target",
            "3 pods",
            ">empty</text>",
            "planner · DEPLOY  1/2",
            "broker-0 · STATEFUL POD",
            "job-error · POD FAILED",
            "1 running   1 succeeded   1 failed",
        ] {
            assert!(svg.contains(label), "missing {label}");
        }
        assert!(!svg.contains("job-finished"));
    }

    #[test]
    fn unknown_report_versions_and_fields_are_rejected() {
        assert!(render(
            REPORT
                .replace("\"schema_version\": 1", "\"schema_version\": 2")
                .as_bytes()
        )
        .is_err());
        assert!(render(
            REPORT
                .replace("\"name\":\"empty\"", "\"name\":\"empty\",\"extra\":true")
                .as_bytes()
        )
        .is_err());
    }
}
