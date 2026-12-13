//! Render explicitly directed component dependencies onto ordered DAG columns.

use super::report::{ClaimPhase, ResourceReport};
use super::schema::{object, values};
use crate::ports::DocError;
use forge_template::{Schema, Template, Value};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

const TEMPLATE: &str = include_str!("../../resources/k3s/dag.svg.forge");
const CARD_WIDTH: i64 = 216;
const CARD_HEIGHT: i64 = 61;
const COLUMN_PITCH: i64 = 256;
const ROW_PITCH: i64 = 72;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Graph {
    schema_version: u32,
    title: Option<String>,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Node {
    id: String,
    label: String,
    kind: Kind,
    namespace: Option<String>,
    resource: Option<String>,
    rank: u8,
    row: u8,
}

#[derive(Clone, Copy, Deserialize)]
enum Kind {
    External,
    Deployment,
    StatefulSet,
    Claim,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edge {
    from: String,
    to: String,
    kind: EdgeKind,
    label: String,
}

#[derive(Deserialize)]
enum EdgeKind {
    Service,
    Storage,
}

pub(super) fn render(report: &ResourceReport, topology: &[u8]) -> Result<String, DocError> {
    if topology.len() > 64 * 1024 {
        return Err(invalid("topology exceeds 64 KiB"));
    }
    let graph: Graph = serde_json::from_slice(topology)
        .map_err(|_| invalid("malformed or unsupported graph fields"))?;
    let context = graph.context(report)?;
    Template::parse(TEMPLATE)
        .and_then(|template| template.render(&context, &schema()))
        .map_err(super::template_error)
}

impl Graph {
    fn context(&self, report: &ResourceReport) -> Result<Value, DocError> {
        if self.schema_version != 1
            || self.nodes.is_empty()
            || self.nodes.len() > 60
            || self.edges.len() > 120
        {
            return Err(invalid("invalid graph version or size"));
        }
        if self.title.as_deref().is_some_and(|title| !label(title, 42)) {
            return Err(invalid("invalid diagram title"));
        }
        let mut by_id = BTreeMap::new();
        let mut cells = BTreeSet::new();
        for node in &self.nodes {
            let mapped = node.namespace.as_deref().zip(node.resource.as_deref());
            let identity_valid = match node.kind {
                Kind::External => node.namespace.is_none() && node.resource.is_none(),
                _ => mapped.is_some_and(|(ns, name)| slug(ns) && slug(name)),
            };
            if !slug(&node.id)
                || !label(&node.label, 26)
                || !identity_valid
                || node.rank > 8
                || node.row > 20
                || by_id.insert(node.id.as_str(), node).is_some()
                || !cells.insert((node.rank, node.row))
            {
                return Err(invalid("invalid or duplicate node identity or position"));
            }
        }

        let mut edges = Vec::new();
        let mut endpoints = BTreeSet::new();
        let mut channels = BTreeMap::new();
        for edge in &self.edges {
            let from = by_id
                .get(edge.from.as_str())
                .ok_or_else(|| invalid("unknown edge source"))?;
            let to = by_id
                .get(edge.to.as_str())
                .ok_or_else(|| invalid("unknown edge target"))?;
            if from.rank >= to.rank {
                return Err(invalid("edges must advance to a later DAG rank"));
            }
            if !label(&edge.label, 100) || !endpoints.insert((&edge.from, &edge.to)) {
                return Err(invalid("invalid or duplicate edge"));
            }
            let index = channels.entry(to.rank).or_insert(0);
            edges.push(edge.value(from, to, *index));
            *index += 1;
        }

        let max_rank = self.nodes.iter().map(|node| node.rank).max().unwrap_or(0);
        let max_row = self.nodes.iter().map(|node| node.row).max().unwrap_or(0);
        let width = (64 + i64::from(max_rank) * COLUMN_PITCH + CARD_WIDTH).max(760);
        let height = 116 + i64::from(max_row) * ROW_PITCH + CARD_HEIGHT + 24;
        let has_storage = self
            .edges
            .iter()
            .any(|edge| matches!(edge.kind, EdgeKind::Storage));
        Ok(values([
            (
                "title",
                Value::Text(
                    self.title
                        .clone()
                        .unwrap_or_else(|| "Mission Control · Component dependency DAG".to_owned()),
                ),
            ),
            ("has_storage", Value::Bool(has_storage)),
            (
                "direction_x",
                Value::Int(if has_storage { 391 } else { 194 }),
            ),
            ("width", Value::Int(width)),
            ("height", Value::Int(height)),
            ("captured", Value::Text(report.captured_at_utc.clone())),
            (
                "summary",
                Value::Text(format!(
                    "Nodes: {} · Directed edges: {}",
                    self.nodes.len(),
                    self.edges.len()
                )),
            ),
            (
                "nodes",
                Value::List(self.nodes.iter().map(|node| node.value(report)).collect()),
            ),
            ("edges", Value::List(edges)),
        ]))
    }
}

impl Node {
    fn x(&self) -> i64 {
        32 + i64::from(self.rank) * COLUMN_PITCH
    }

    fn y(&self) -> i64 {
        116 + i64::from(self.row) * ROW_PITCH
    }

    fn value(&self, report: &ResourceReport) -> Value {
        let namespace = self.namespace.as_deref().unwrap_or("outside cluster");
        let kind = match self.kind {
            Kind::External => "Client",
            Kind::Deployment => "Deployment",
            Kind::StatefulSet => "StatefulSet",
            Kind::Claim => "PVC",
        };
        let name = self.resource.as_deref().unwrap_or(&self.id);
        let snapshot = report.namespaces.iter().find(|item| item.name == namespace);
        let status = match self.kind {
            Kind::External => "External entry point".to_owned(),
            Kind::Claim => snapshot
                .and_then(|ns| ns.claims.iter().find(|claim| claim.name == name))
                .map(|claim| {
                    match claim.phase {
                        ClaimPhase::Bound => "Bound",
                        ClaimPhase::Pending => "Pending",
                        ClaimPhase::Lost => "Lost",
                        ClaimPhase::Unknown => "Unknown",
                    }
                    .to_owned()
                })
                .unwrap_or_else(|| "Not in snapshot".to_owned()),
            Kind::Deployment | Kind::StatefulSet => snapshot
                .and_then(|ns| {
                    let workloads = if matches!(self.kind, Kind::Deployment) {
                        &ns.deployments
                    } else {
                        &ns.statefulsets
                    };
                    workloads.iter().find(|workload| workload.name == name)
                })
                .map(|workload| format!("{}/{} replicas ready", workload.ready, workload.desired))
                .unwrap_or_else(|| "Not in snapshot".to_owned()),
        };
        let class = match self.kind {
            Kind::External => "external",
            Kind::Claim => "claim",
            Kind::Deployment | Kind::StatefulSet => "workload",
        };
        values([
            ("x", Value::Int(self.x())),
            ("y", Value::Int(self.y())),
            ("label", Value::Text(self.label.clone())),
            ("type_label", Value::Text(format!("{namespace} · {kind}"))),
            ("title", Value::Text(format!("{kind} {namespace}/{name}"))),
            ("status", Value::Text(status)),
            ("class", Value::Text(class.into())),
        ])
    }
}

impl Edge {
    fn value(&self, from: &Node, to: &Node, channel: i64) -> Value {
        let x1 = from.x() + CARD_WIDTH;
        let y1 = from.y() + CARD_HEIGHT / 2;
        let x2 = to.x();
        let y2 = to.y() + CARD_HEIGHT / 2;
        let bend = x2 - 13 - (channel % 4) * 5;
        let path = format!("M{x1} {y1}H{bend}V{y2}H{}", x2 - 7);
        let head = format!("M{x2} {y2}l-8 -4v8Z");
        let style = match self.kind {
            EdgeKind::Service => "service",
            EdgeKind::Storage => "storage",
        };
        values([
            (
                "label",
                Value::Text(format!("{} → {}: {}", from.label, to.label, self.label)),
            ),
            ("path", Value::Text(path)),
            ("head", Value::Text(head)),
            ("class", Value::Text(style.into())),
        ])
    }
}

fn slug(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 253
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'.')
        })
}

fn label(value: &str, max: usize) -> bool {
    !value.trim().is_empty()
        && value.len() <= max
        && value.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
}

fn invalid(message: &str) -> DocError {
    DocError::Validation(format!("Invalid K3s DAG: {message}"))
}

fn schema() -> Schema {
    let node = object([
        ("x", Schema::Int),
        ("y", Schema::Int),
        ("label", Schema::Text),
        ("type_label", Schema::Text),
        ("title", Schema::Text),
        ("status", Schema::Text),
        ("class", Schema::Text),
    ]);
    let edge = object([
        ("label", Schema::Text),
        ("path", Schema::Text),
        ("head", Schema::Text),
        ("class", Schema::Text),
    ]);
    object([
        ("title", Schema::Text),
        ("has_storage", Schema::Bool),
        ("direction_x", Schema::Int),
        ("width", Schema::Int),
        ("height", Schema::Int),
        ("captured", Schema::Text),
        ("summary", Schema::Text),
        ("nodes", Schema::List(Box::new(node))),
        ("edges", Schema::List(Box::new(edge))),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &[u8] =
        br#"{"schema_version":1,"captured_at_utc":"2026-12-13T13:22:40Z","namespaces":[
        {"name":"database","deployments":[],"pods":[],
         "statefulsets":[{"name":"postgres16","desired":1,"ready":1}],
         "claims":[{"name":"data-postgres16-0","phase":"Bound"}]}
    ]}"#;

    const GRAPH: &str = r#"{"schema_version":1,"nodes":[
        {"id":"postgres","label":"PostgreSQL","kind":"StatefulSet","namespace":"database",
         "resource":"postgres16","rank":0,"row":0},
        {"id":"data","label":"PostgreSQL data","kind":"Claim","namespace":"database",
         "resource":"data-postgres16-0","rank":1,"row":0}
    ],"edges":[{"from":"postgres","to":"data","kind":"Storage","label":"Mount claim"}]}"#;

    #[test]
    fn claim_is_an_independent_node_with_a_mount_edge() {
        let report = ResourceReport::parse(REPORT).unwrap();
        let image = render(&report, GRAPH.as_bytes()).unwrap();
        assert!(image.contains("Nodes: 2 · Directed edges: 1"));
        assert!(image.contains("PostgreSQL → PostgreSQL data: Mount claim"));
        assert!(image.contains("Bound"));
        assert!(image.contains("1/1 replicas ready"));
    }

    #[test]
    fn reverse_edges_and_unknown_targets_fail_validation() {
        let report = ResourceReport::parse(REPORT).unwrap();
        let backwards = GRAPH.replace(
            "\"from\":\"postgres\",\"to\":\"data\"",
            "\"from\":\"data\",\"to\":\"postgres\"",
        );
        let unknown = GRAPH.replace("\"to\":\"data\"", "\"to\":\"missing\"");
        assert!(render(&report, backwards.as_bytes())
            .unwrap_err()
            .to_string()
            .contains("later DAG rank"));
        assert!(render(&report, unknown.as_bytes())
            .unwrap_err()
            .to_string()
            .contains("unknown edge target"));
    }
}
