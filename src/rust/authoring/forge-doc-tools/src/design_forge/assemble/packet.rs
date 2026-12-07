//! Context-packet assembly for a design card and its collaborators.

use crate::design_forge::model::{Card, DesignForgeError, DesignStore};

/// Standing system prompt for design-packet code generation.
pub const SYSTEM_PROMPT: &str = "You are a code generator working from a design packet.\n\
Output ONLY the complete Rust source file for the target: no markdown fences, no commentary, no explanation.\n\
Implement the target's public signature exactly as given. Use collaborator interfaces exactly as given; do not invent methods, fields or types for them.\n\
If anything you need (a type, an interface, a rule) is NOT in the packet, output exactly one line:\n\
NEED: <what is missing>\n\
and nothing else.";

/// Standing Round-2 clarification appended when the model answers NEED-only.
pub const ANSWER: &str = "\n\n# Answer to your context request\n\
Everything you asked for is already in this packet, under \"Collaborator interfaces\".\n\
Collaborator implementations are deliberately withheld: program against their signatures only.\n\
Import the traits you call methods on. Generate the file now; do not repeat the NEED.";

/// Build the smallest honest context packet for `target_id`.
pub fn build_packet(target_id: &str, store: &DesignStore) -> Result<String, DesignForgeError> {
    let card = store
        .cards
        .get(target_id)
        .ok_or_else(|| DesignForgeError::MissingCard(target_id.to_string()))?;
    Ok(format_packet(card, store))
}

/// Build a lean repair packet (house rules + target card only; no collaborators or glossary).
pub fn build_lean_repair_packet(
    target_id: &str,
    store: &DesignStore,
) -> Result<String, DesignForgeError> {
    let card = store
        .cards
        .get(target_id)
        .ok_or_else(|| DesignForgeError::MissingCard(target_id.to_string()))?;
    let mut lean = card.clone();
    lean.collaborators.clear();
    lean.glossary.clear();
    let mut lean_store = DesignStore {
        cards: Default::default(),
        glossary: Default::default(),
        rules: store.rules.clone(),
        crate_spec: None,
    };
    lean_store.cards.insert(target_id.to_string(), lean.clone());
    Ok(format_packet(&lean, &lean_store))
}

fn format_packet(card: &Card, store: &DesignStore) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push("# House rules".to_string());
    for rule in &store.rules {
        lines.push(format!("- {rule}"));
    }
    lines.push(String::new());

    let terms: Vec<(&str, &str)> = card
        .glossary
        .iter()
        .filter_map(|t| store.glossary.get(t).map(|m| (t.as_str(), m.as_str())))
        .collect();
    if !terms.is_empty() {
        lines.push("# Domain language (only the terms this class touches)".to_string());
        for (term, meaning) in terms {
            lines.push(format!("- {term}: {meaning}"));
        }
        lines.push(String::new());
    }

    lines.push(format!(
        "# Target: {} ({}) -> write the file {}",
        card.id, card.kind, card.file
    ));
    lines.push(format!("Summary: {}", card.summary));
    lines.push("Responsibilities:".to_string());
    for resp in &card.responsibilities {
        lines.push(format!("- {resp}"));
    }
    if !card.invariants.is_empty() {
        lines.push("Invariants:".to_string());
        for inv in &card.invariants {
            lines.push(format!("- {inv}"));
        }
    }
    lines.push(format!(
        "Public signature to implement exactly:\n{}",
        card.signature
    ));
    if let Some(pattern) = &card.pattern {
        if !pattern.is_empty() {
            lines.push(format!(
                "Decided pattern for this file (implement with this structure):\n{pattern}"
            ));
        }
    }
    if let Some(idioms) = &card.idioms {
        if !idioms.is_empty() {
            lines.push(format!(
                "External-crate idioms (exact signatures - use these, do not guess crate APIs):\n{idioms}"
            ));
        }
    }
    let collabs: Vec<&Card> = card
        .collaborators
        .iter()
        .filter_map(|cid| store.cards.get(cid))
        .collect();
    if !collabs.is_empty() {
        lines.push(String::new());
        lines.push(
            "# Collaborator interfaces (signatures only, no implementations exist in this packet)"
                .to_string(),
        );
        for collab in collabs {
            lines.push(format!("## {}: {}", collab.id, collab.summary));
            lines.push(collab.signature.clone());
        }
    }

    let mut out = lines.join("\n");
    out.push('\n');
    out
}
