use super::super::*;
#[test]
fn presence_is_bounded_typed_unique_and_requires_honest_timestamps() {
    let connection = McpConnection {
        agent_id: "dot".into(),
        label: "Dot".into(),
        state: McpConnectionState::Never,
        last_seen_at: None,
    };
    let mut report = McpPresenceReport {
        version: 1,
        agents: vec![connection.clone()],
    };
    assert!(report.is_valid());
    report.agents[0].state = McpConnectionState::Online;
    assert!(!report.is_valid());
    report.agents[0].last_seen_at = Some("2026-11-27T12:00:00Z".into());
    assert!(report.is_valid());
    report.agents[0].last_seen_at = Some("2026-02-30T12:00:00Z".into());
    assert!(!report.is_valid());
    report.agents = vec![connection.clone(), connection.clone()];
    assert!(!report.is_valid());
    report.agents = (0..17)
        .map(|i| McpConnection {
            agent_id: format!("agent-{i}"),
            ..connection.clone()
        })
        .collect();
    assert!(!report.is_valid());
    report.agents = vec![connection];
    report.version = 2;
    assert!(!report.is_valid());
    assert!(serde_json::from_str::<McpConnection>(
        r#"{"agent_id":"dot","label":"Dot","state":"offline","last_seen_at":null}"#
    )
    .is_err());
    assert!(serde_json::from_str::<McpConnection>(
        r#"{"agent_id":"dot","label":"Dot","state":"never"}"#
    )
    .is_err());
}
