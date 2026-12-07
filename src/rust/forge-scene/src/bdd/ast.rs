//! Typed BDD AST nodes and feature JSON Schema.

/// A step as written, with its 1-based line number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub line: usize,
    pub text: String,
}

/// `Given`: a capability of the subject, e.g. "a dog can have an owner".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capability(pub Step);

/// `When`: a state or binding, e.g. "it has no collar but is chipped".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State(pub Step);

/// `Then`: an observable behaviour, e.g. "a shelter scan finds its owner".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Behavior(pub Step);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scenario {
    pub title: String,
    pub line: usize,
    pub capabilities: Vec<Capability>,
    pub states: Vec<State>,
    pub behaviors: Vec<Behavior>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Feature {
    pub title: String,
    pub narrative: Vec<String>,
    pub scenarios: Vec<Scenario>,
}

impl Feature {
    /// The AST in the JSON shape described by `schemas/feature.schema.json`.
    pub fn to_json(&self) -> serde_json::Value {
        use serde_json::json;
        let step = |s: &Step| json!({ "line": s.line, "text": s.text });
        json!({
            "feature": self.title,
            "narrative": self.narrative,
            "scenarios": self.scenarios.iter().map(|scenario| json!({
                "title": scenario.title,
                "line": scenario.line,
                "given": scenario.capabilities.iter().map(|c| json!({"capability": step(&c.0)})).collect::<Vec<_>>(),
                "when": scenario.states.iter().map(|s| json!({"state": step(&s.0)})).collect::<Vec<_>>(),
                "then": scenario.behaviors.iter().map(|b| json!({"behavior": step(&b.0)})).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        })
    }
}

/// The JSON Schema for parsed features.
pub const FEATURE_SCHEMA: &str = include_str!("../../schemas/feature.schema.json");
