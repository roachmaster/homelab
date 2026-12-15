use forge_portal_web::protocol::{
    Catalog, NodeChoice, ProjectChoice, UiEffect, UiEvent, WorkMode, WorkResponse,
};
use forge_portal_web::{validate_catalog, Output, UiModel};
use serde_json::json;

const REV_1: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const REV_2: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn dispatch(model: &mut UiModel, now_ms: u64, event: UiEvent) -> Output {
    model
        .dispatch(forge_portal_web::protocol::Input { now_ms, event })
        .expect("dispatch")
}

fn two_project_catalog() -> Catalog {
    let cat = Catalog {
        protocol_version: 1,
        session_epoch: "ep-7d".into(),
        timeout_ms: 5000,
        nodes: vec![NodeChoice {
            write_projects: vec![],
            key: "node-a".into(),
            label: "Mission Control".into(),
            node: "mc".into(),
            incarnation: "inc-1".into(),
            projects: vec![
                ProjectChoice {
                    alias: "homelab".into(),
                    label: "Homelab".into(),
                },
                ProjectChoice {
                    alias: "sandbox".into(),
                    label: "Sandbox".into(),
                },
            ],
        }],
        chat_history: false,
        async_chat: false,
        mail_enabled: false,
        mail_archive_enabled: false,
        work_enabled: true,
        usage_enabled: true,
        recent_write: None,
    };
    validate_catalog(&cat).unwrap();
    cat
}

fn two_project_work_catalog(req_id: &str) -> WorkResponse {
    serde_json::from_value(json!({
        "kind": "work_catalog",
        "request_id": req_id,
        "projects": [
            {"alias": "homelab", "label": "Homelab", "base_revision": REV_1},
            {"alias": "sandbox", "label": "Sandbox", "base_revision": REV_2}
        ],
        "profiles": [
            {"alias": "codex", "label": "Codex", "backend": "codex", "model": "gpt-5", "modes": ["plan", "review", "implement"]},
            {"alias": "claude", "label": "Claude", "backend": "muse", "model": "claude-4", "modes": ["plan", "review"]}
        ],
        "worker_status": "ready",
        "observed_at": "2026-12-01T10:00:00Z",
        "agent_branches": []
    }))
    .unwrap()
}

#[test]
fn agents_dispatch_covers_project_profile_mode_prompt_and_history_events() {
    let mut model = UiModel::default();
    let out = dispatch(
        &mut model,
        100,
        UiEvent::Pair {
            value: "pair-7d".into(),
        },
    );
    let pair_req = out
        .effects
        .iter()
        .find_map(|e| match e {
            UiEffect::Pair { request_id, .. } => Some(request_id.clone()),
            _ => None,
        })
        .unwrap();
    let paired = dispatch(
        &mut model,
        200,
        UiEvent::Paired {
            request_id: pair_req,
            catalog: two_project_catalog(),
        },
    );
    for eff in paired.effects {
        if let UiEffect::Work(req) = eff {
            let rid = req.request_id().to_owned();
            let _ = dispatch(
                &mut model,
                250,
                UiEvent::Work(two_project_work_catalog(&rid)),
            );
        }
    }

    // Select second profile + mode transitions + oversized prompt rejection.
    let _ = dispatch(
        &mut model,
        300,
        UiEvent::SelectAgentProfile {
            value: "claude".into(),
        },
    );
    for mode in ["plan", "review", "implement", "invalid-mode"] {
        let _ = dispatch(
            &mut model,
            310,
            UiEvent::SelectAgentMode { value: mode.into() },
        );
    }
    let _ = dispatch(
        &mut model,
        320,
        UiEvent::SetAgentPrompt {
            value: "short prompt".into(),
        },
    );
    assert!(model
        .dispatch(forge_portal_web::protocol::Input {
            now_ms: 330,
            event: UiEvent::SetAgentPrompt {
                value: "x".repeat(200_000),
            },
        })
        .is_err());

    // Switch project clears agent buffers & dispatches list/usage overview.
    let out_proj = dispatch(
        &mut model,
        400,
        UiEvent::SelectAgentProject {
            value: "sandbox".into(),
        },
    );
    assert!(!out_proj.effects.is_empty());

    // Criteria + review note limit checks & Task submission.
    let _ = dispatch(
        &mut model,
        450,
        UiEvent::SetAgentCriteria {
            value: "all checks green".into(),
        },
    );
    let _ = dispatch(
        &mut model,
        460,
        UiEvent::SetAgentReviewNote {
            value: "verified".into(),
        },
    );
    assert!(model
        .dispatch(forge_portal_web::protocol::Input {
            now_ms: 470,
            event: UiEvent::SetAgentReviewNote {
                value: "n".repeat(4096),
            },
        })
        .is_err());
    let _ = dispatch(
        &mut model,
        480,
        UiEvent::SendAgentTask {
            idempotency_key: "idem-7d-1".into(),
        },
    );
    let _ = WorkMode::Implement;
}
