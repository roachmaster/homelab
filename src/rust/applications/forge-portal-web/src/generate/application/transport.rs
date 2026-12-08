//! Typed transport bindings and timers for the Forge IDE worker.
use crate::generate::{
    HeaderBinding, RequestBinding, RequestPolicy, TimerBinding, Transport, WorkspaceCheckpoint,
};

pub fn ide_transport() -> Transport {
    let common = vec![
        HeaderBinding::literal("Forge-Envelope-Version", "1"),
        HeaderBinding::literal("Forge-Contract-Version", "1"),
    ];
    let mut pair = common.clone();
    pair.push(HeaderBinding::literal(
        "Forge-Destination",
        "ui.session.open",
    ));
    pair.push(HeaderBinding::field("Forge-Request-Id", "request_id"));
    let mut resume = common.clone();
    resume.push(HeaderBinding::literal(
        "Forge-Destination",
        "ui.session.resume",
    ));
    resume.push(HeaderBinding::field("Forge-Request-Id", "request_id"));
    let mut inspect = common.clone();
    inspect.extend([
        HeaderBinding::field("Forge-Destination", "request.destination"),
        HeaderBinding::field("Forge-Request-Id", "request.token.request_id"),
        HeaderBinding::field("Forge-Target-Node", "request.target_node"),
        HeaderBinding::field("Forge-Target-Incarnation", "request.target_incarnation"),
        HeaderBinding::field("Forge-Expires-Unix-Ms", "request.expires_unix_ms"),
    ]);
    let mut edit_write = common.clone();
    edit_write.push(HeaderBinding::literal(
        "Forge-Destination",
        "ide.edit_write",
    ));
    edit_write.push(HeaderBinding::field(
        "Forge-Request-Id",
        "request.request_id",
    ));
    let mut bindings = vec![
        RequestBinding {
            kind: "pair".into(),
            request_id: "request_id".into(),
            headers: pair,
            csrf: false,
            timeout_ms: None,
            deadline: None,
            error_events: vec![],
            accept_events: vec!["paired".into(), "pair_failed".into()],
            policy: RequestPolicy::default(),
        },
        RequestBinding {
            kind: "resume".into(),
            request_id: "request_id".into(),
            headers: resume,
            csrf: false,
            // A returning tab can be queued behind its interrupted inference.
            timeout_ms: Some(30_000),
            deadline: None,
            error_events: vec![],
            accept_events: vec!["paired".into(), "pair_failed".into()],
            policy: RequestPolicy::default(),
        },
        RequestBinding {
            kind: "inspect".into(),
            request_id: "request.token.request_id".into(),
            headers: inspect.clone(),
            csrf: true,
            timeout_ms: None,
            deadline: Some("request.expires_unix_ms".into()),
            error_events: vec![],
            accept_events: vec!["result".into()],
            policy: RequestPolicy::default(),
        },
        RequestBinding {
            kind: "source".into(),
            request_id: "request.token.request_id".into(),
            headers: inspect,
            csrf: true,
            timeout_ms: None,
            deadline: Some("request.expires_unix_ms".into()),
            error_events: vec![],
            accept_events: vec!["source_result".into()],
            policy: RequestPolicy::default(),
        },
        RequestBinding {
            kind: "edit_write".into(),
            request_id: "request.request_id".into(),
            headers: edit_write,
            csrf: true,
            timeout_ms: Some(26_000),
            deadline: None,
            error_events: vec![],
            accept_events: vec!["edit_write_result".into()],
            policy: RequestPolicy {
                expire_session_on_denial: true,
                ..RequestPolicy::default()
            },
        },
    ];
    for (kind, destination, success_event, error_event, mutating) in [
        (
            "work_catalog",
            "ide.work.catalog",
            "work_catalog",
            "work_failed",
            false,
        ),
        (
            "work_submit",
            "ide.work.submit",
            "work_submitted",
            "work_failed",
            true,
        ),
        (
            "work_get",
            "ide.work.get",
            "work_opened",
            "work_failed",
            false,
        ),
        (
            "work_list",
            "ide.work.list",
            "work_listed",
            "work_failed",
            false,
        ),
        (
            "work_events",
            "ide.work.events",
            "work_events",
            "work_failed",
            false,
        ),
        (
            "work_cancel",
            "ide.work.cancel",
            "work_cancel_recorded",
            "work_failed",
            true,
        ),
        (
            "work_result",
            "ide.work.result",
            "work_result_page",
            "work_failed",
            false,
        ),
        (
            "work_accept",
            "ide.work.accept",
            "work_accepted",
            "work_failed",
            true,
        ),
        (
            "work_plan_decide",
            "ide.work.plan.decide",
            "work_plan_decided",
            "work_failed",
            true,
        ),
        (
            "work_resume",
            "ide.work.resume",
            "work_resumed",
            "work_failed",
            true,
        ),
        (
            "work_review_decide",
            "ide.work.review.decide",
            "work_review_decided",
            "work_failed",
            true,
        ),
        (
            "work_repair",
            "ide.work.repair",
            "work_repair_submitted",
            "work_failed",
            true,
        ),
        (
            "work_publication_retry",
            "ide.work.publication.retry",
            "work_publication_retry_queued",
            "work_failed",
            true,
        ),
        (
            "work_cicd_stage_log",
            "ide.work.cicd.stage_log",
            "work_cicd_stage_log_page",
            "work_failed",
            false,
        ),
        (
            "usage_overview",
            "ide.usage.overview",
            "usage_overview",
            "usage_failed",
            false,
        ),
        (
            "usage_detail",
            "ide.usage.detail",
            "usage_detail",
            "usage_failed",
            false,
        ),
        (
            "usage_refresh",
            "ide.usage.refresh",
            "usage_refresh_queued",
            "usage_failed",
            false,
        ),
    ] {
        let mut headers = common.clone();
        headers.push(HeaderBinding::literal("Forge-Destination", destination));
        headers.push(HeaderBinding::field("Forge-Request-Id", "request_id"));
        bindings.push(RequestBinding {
            kind: kind.into(),
            request_id: "request_id".into(),
            headers,
            csrf: true,
            timeout_ms: Some(10_000),
            deadline: None,
            accept_events: vec![success_event.into()],
            error_events: vec![error_event.into()],
            policy: RequestPolicy {
                wait_for_slot_ms: Some(5_000),
                expire_session_on_unauthenticated: true,
                local_checkpoint_path: mutating.then(|| "retry_intent".into()),
                ..RequestPolicy::default()
            },
        });
    }
    Transport {
        initial_event: "resume".into(),
        workspace_checkpoint: Some(WorkspaceCheckpoint::new("/forge/v1/dispatch/workspace")),
        preserve_workspace_chat: true,
        entry_actions: [
            ("chat".into(), "open_agents".into()),
            ("mail".into(), "open_agents".into()),
            ("workbench".into(), "open_workbench".into()),
            ("agents".into(), "open_agents".into()),
        ]
        .into(),
        bindings,
        timers: vec![
            TimerBinding {
                effect_kind: "agents_clock".into(),
                event_kind: "tick_agent_time".into(),
                argument_field: "watch".into(),
                delay_ms: 30_000,
            },
            TimerBinding {
                effect_kind: "agents_watch".into(),
                event_kind: "poll_agents".into(),
                argument_field: "watch".into(),
                delay_ms: 2_500,
            },
        ],
    }
}
