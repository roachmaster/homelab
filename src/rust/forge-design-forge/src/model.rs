//! Pure domain models and typed error contracts for `forge-design-forge`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// One CRC/UML-style design card loaded from `<design>/<card>.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    pub id: String,
    pub kind: String,
    pub file: String,
    pub summary: String,
    pub responsibilities: Vec<String>,
    #[serde(default)]
    pub invariants: Vec<String>,
    pub signature: String,
    #[serde(default)]
    pub pattern: Option<String>,
    #[serde(default)]
    pub idioms: Option<String>,
    #[serde(default)]
    pub glossary: Vec<String>,
    #[serde(default)]
    pub collaborators: Vec<String>,
}

/// Optional `crate.json` manifest specification inside a design store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrateSpec {
    pub package: String,
    #[serde(default = "default_edition")]
    pub edition: String,
    #[serde(default)]
    pub dependencies: Vec<String>,
}

fn default_edition() -> String {
    "2021".to_string()
}

/// Rules document (`rules.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RulesDoc {
    pub rules: Vec<String>,
}

/// Loaded in-memory design store (cards, glossary, house rules, optional crate spec).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesignStore {
    pub cards: BTreeMap<String, Card>,
    pub glossary: BTreeMap<String, String>,
    pub rules: Vec<String>,
    pub crate_spec: Option<CrateSpec>,
}

/// One chat message in a completion request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

/// Mechanical hallucination tripwire categories checked on every LLM reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HallucinationKind {
    Loop,
    Truncated,
    Invented,
}

impl HallucinationKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Loop => "loop",
            Self::Truncated => "truncated",
            Self::Invented => "invented",
        }
    }
}

/// Structured JSONL log record appended to `out/llm-log.jsonl`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LlmLogRecord {
    pub ts: String,
    pub label: String,
    pub outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elapsed_s: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_tokens: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resp_chars: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slot_erase_ok: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
}

/// Outcome for one generated target card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GenerationItemReport {
    pub target: String,
    pub file: String,
    pub wrote: bool,
    pub blocked_reason: Option<String>,
    pub lines: usize,
    pub approx_packet_tokens: usize,
    pub over_unit_cap: bool,
    pub note: String,
}

/// Aggregate result of a `generate` run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GenerationReport {
    pub items: Vec<GenerationItemReport>,
}

/// Result of a single `repair` round.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepairReport {
    pub target: String,
    pub file: String,
    pub lines: usize,
}

/// Typed error surface for `forge-design-forge`.
#[derive(Clone, Debug, PartialEq)]
pub enum DesignForgeError {
    Config(String),
    MissingCard(String),
    Io(String),
    Parse(String),
    Timeout {
        elapsed_secs: f64,
    },
    Hallucination {
        kind: HallucinationKind,
        detail: String,
        elapsed_secs: f64,
    },
    Transport(String),
}

impl DesignForgeError {
    pub fn retryable_kind(&self) -> Option<(&'static str, f64)> {
        match self {
            Self::Timeout { elapsed_secs } => Some(("timeout", *elapsed_secs)),
            Self::Hallucination {
                kind, elapsed_secs, ..
            } => Some((kind.as_str(), *elapsed_secs)),
            _ => None,
        }
    }
}

impl fmt::Display for DesignForgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(msg) => write!(f, "configuration error: {msg}"),
            Self::MissingCard(id) => write!(f, "design card not found: {id}"),
            Self::Io(msg) => write!(f, "I/O error: {msg}"),
            Self::Parse(msg) => write!(f, "parse error: {msg}"),
            Self::Timeout { elapsed_secs } => write!(f, "no response within {elapsed_secs:.0}s"),
            Self::Hallucination { kind, detail, .. } => write!(f, "{}: {detail}", kind.as_str()),
            Self::Transport(msg) => write!(f, "LLM transport error: {msg}"),
        }
    }
}

impl std::error::Error for DesignForgeError {}
