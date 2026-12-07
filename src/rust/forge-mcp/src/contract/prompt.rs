//! Static MCP prompt templates.

/// The task-authoring prompt template: assignment and acceptance
/// criteria as two separate blocks (Forge house format).
pub const TASK_AUTHORING_PROMPT: &str = "\
Author a Forge task. Return exactly two separate blocks, in order:\n\
\n\
1. Assignment — one code block containing only the task description: \
the problem, the evidence for it, and what to build or change.\n\
2. Acceptance criteria — one code block containing only the verifiable \
conditions the finished work must meet.\n\
\n\
Never blend the two into a single block. Write the prompt for the full \
plan-to-implement flow unless the user asked for design only.";
