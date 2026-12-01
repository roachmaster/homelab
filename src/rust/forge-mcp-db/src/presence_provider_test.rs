use super::*;

#[test]
fn subject_and_agent_patterns() {
    assert!(is_subject("static:0123456789ab"));
    assert!(is_subject("oauth:hmcpc_0123456789abcdef"));
    assert!(!is_subject("static:xyz"));
    assert!(is_agent_id("claude-1"));
    assert!(!is_agent_id("Claude"));
    assert!(!is_agent_id(""));
}
