fn list_detail_document(detail: &str, focus: &str, scroll: &str) -> Document {
    Document {
        title: "Records".into(),
        subtitle: "Owned navigation fixture".into(),
        children: vec![component!(screen "record-viewport", "Records", true; [
            component!(list_detail_tree "record-list", "Saved <records>", detail, focus, scroll),
            component!(region "record-reader"; [
                component!(heading "record-title", "Record"),
                component!(text "record-body", "Evidence"),
            ]),
        ])],
    }
}

#[test]
fn list_detail_navigation_is_a_reusable_typed_presentation_contract() {
    let mut c = config();
    c.document = list_detail_document("record-reader", "record-title", "record-viewport");
    let assets = build(c);
    let html = std::str::from_utf8(&assets.files["index.html"]).unwrap();
    assert!(html.contains("aria-label=\"Saved &lt;records&gt;\""));
    assert!(html.contains("data-list-detail=\"record-reader\""));
    assert!(html.contains("data-detail-focus=\"record-title\""));
    assert!(html.contains("data-list-scroll=\"record-viewport\""));
    assert!(html.contains(
        "id=\"record-title\" class=\"fg-selection-heading\" data-bind-text tabindex=\"-1\""
    ));
    assert!(!html.contains("onclick="));
    let main = std::str::from_utf8(&assets.files["main.js"]).unwrap();
    assert!(!main.contains("record-reader"));
    assert!(!main.contains("record-viewport"));
    assert_eq!(assets.files["main.js"], build(config()).files["main.js"]);
}

#[test]
fn list_detail_navigation_rejects_missing_unsafe_and_non_heading_references() {
    for (detail, focus, scroll) in [
        ("missing-reader", "record-title", "record-viewport"),
        ("record-reader", "missing-title", "record-viewport"),
        ("record-reader", "record-title", "missing-viewport"),
        ("record-reader", "record-body", "record-viewport"),
        ("record-list", "record-title", "record-viewport"),
        ("record-reader", "record-title", "record-reader"),
        ("record-reader", "bad\" onfocus=\"code", "record-viewport"),
    ] {
        let mut c = config();
        c.document = list_detail_document(detail, focus, scroll);
        assert!(register_assets("assets", c).is_err());
    }
}

#[test]
fn agents_triage_discloses_evidence_behind_one_primary_summary() {
    let assets = build(config());
    let html = std::str::from_utf8(&assets.files["index.html"]).unwrap();
    let attention = html.find("id=\"agents-attention\"").unwrap();
    let tasks = html.find("id=\"agents-tasks\"").unwrap();
    assert!(attention < tasks, "attention scope is before the task list");
    assert!(html.contains("id=\"agents-task-scope\""));
    assert!(html.contains("data-list-detail=\"agents-reader\""));
    assert!(html.contains("data-detail-focus=\"agents-task-title\""));
    assert!(html.contains("data-list-scroll=\"agents\""));
    let now = html.find("id=\"agents-triage-now\"").unwrap();
    let why = html.find("id=\"agents-triage-why\"").unwrap();
    let next = html.find("id=\"agents-triage-next\"").unwrap();
    assert!(now < why && why < next);
    assert!(next < html.find("id=\"agents-current-stage\"").unwrap());
    for id in [
        "agents-stage-evidence",
        "agents-workflow",
        "agents-task-technical",
        "agents-history-panel",
        "agents-assignment-details",
    ] {
        assert!(html.contains(&format!(
            "<details id=\"{id}\" class=\"fg-disclosure\"><summary>"
        )));
    }
    assert!(html.contains("id=\"agents-task-prompt\""));
    assert!(html.contains("id=\"agents-task-correlation\""));
    assert!(html.contains("id=\"agents-worker\""));
    assert!(html.contains("id=\"agents-project-delivery\""));
}

#[test]
fn focused_layout_and_disclosure_are_declarative_reusable_primitives() {
    let mut c = config();
    c.document = Document {
        title: "Review".into(),
        subtitle: "Fixture".into(),
        children: vec![component!(focused_layout "review"; [
            component!(pane "review-main", "Main", Main, 240, 480, 960; [
                component!(disclosure "review-extra", "Details <safe>"; [
                    component!(text "review-text", "Private <text>"),
                ]),
            ]),
            component!(pane "review-related", "Related", Trailing, 220, 280, 480; []),
            component!(pane "review-errors", "Errors", Bottom, 120, 200, 400; []),
        ])],
    };
    let document = c.document.clone();
    let a = build(c);
    let mut repeated = config();
    repeated.document = document;
    assert_eq!(a, build(repeated));
    let html = std::str::from_utf8(&a.files["index.html"]).unwrap();
    assert!(html.contains("data-single-secondary=\"true\""));
    assert!(html.contains("<details id=\"review-extra\" class=\"fg-disclosure\"><summary>Details &lt;safe&gt;</summary>"));
    assert!(html.contains("Private &lt;text&gt;"));
    assert!(!html.contains("onclick="));
    assert_eq!(a.files["main.js"], build(config()).files["main.js"]);
    let mut c = config();
    c.document
        .children
        .push(component!(disclosure "workspace", "Collision"; []));
    assert!(register_assets("assets", c).is_err());
}

#[test]
fn workbench_keeps_project_selects_in_a_closed_native_sheet() {
    let assets = build(config());
    let html = std::str::from_utf8(&assets.files["index.html"]).unwrap();
    let (_, header) = html.split_once("<header").unwrap();
    let (header, _) = header.split_once("</header>").unwrap();
    assert!(header.contains("id=\"workbench-context\""));
    assert!(header.contains("data-sheet-open=\"project-options\""));
    assert!(header.contains("data-sheet-open=\"workspace-options\""));
    for id in ["project-options", "workspace-options"] {
        let (_, sheet) = html.split_once(&format!("<dialog id=\"{id}\"")).unwrap();
        let (attributes, contents) = sheet.split_once('>').unwrap();
        assert!(!attributes.split_whitespace().any(|part| part == "open"));
        assert!(attributes.contains("data-sheet"));
        let (contents, _) = contents.split_once("</dialog>").unwrap();
        assert!(contents.contains(&format!("id=\"{id}-close\"")));
        if id == "project-options" {
            assert!(contents.contains("id=\"node\""));
            assert!(contents.contains("id=\"project\""));
            assert!(!contents.contains("id=\"inspect\""));
        } else {
            assert!(contents.contains("id=\"workspace-reset\""));
        }
    }
    assert!(!html.contains("id=\"file-filter\""));
    assert!(html.contains("id=\"explorer-filter-mode\""));
}

#[test]
fn presentation_sheets_escape_labels_and_reject_derived_id_collisions() {
    let mut c = config();
    c.document = Document {
        title: "Sheet fixture".into(),
        subtitle: "Independent presentation consumer".into(),
        children: vec![
            component!(sheet_trigger "context-open", "Choose <context>", "context-sheet"),
            component!(sheet "context-sheet", "Choose <context>", "context-input"; [
                component!(text_field "context-input", "Context", "set_context"),
            ]),
        ],
    };
    let document = c.document.clone();
    let assets = build(c);
    let html = std::str::from_utf8(&assets.files["index.html"]).unwrap();
    assert!(html.contains("aria-haspopup=\"dialog\""));
    assert!(html.contains("aria-label=\"Choose &lt;context&gt;\""));
    assert!(html.contains("data-initial-focus=\"context-input\""));
    assert!(html.contains("data-sheet-close=\"context-sheet\""));
    assert_eq!(assets.files["main.js"], build(config()).files["main.js"]);
    let mut c = config();
    c.document = document;
    c.document
        .children
        .push(component!(button "context-sheet-close", "Collision", "noop"));
    assert!(register_assets("assets", c).is_err());
}

#[test]
fn workbench_refresh_follows_pane_navigation_as_an_action() {
    let assets = build(config());
    let html = std::str::from_utf8(&assets.files["index.html"]).unwrap();
    let (_, controls) = html.split_once("<div class=\"fg-pane-actions\">").unwrap();
    let (navigation, actions) = controls.split_once("</nav>").unwrap();
    let (_, last_switch) = navigation.rsplit_once("<button").unwrap();
    assert!(last_switch.contains("id=\"problems-panel-switch\""));
    assert!(!navigation.contains("id=\"inspect\""));

    let (refresh, _) = actions.split_once("</button>").unwrap();
    assert!(refresh.starts_with("<button"));
    assert!(refresh.contains("id=\"inspect\""));
    assert!(refresh.contains("data-action=\"inspect\""));
    assert!(refresh.contains("aria-label=\"Refresh project\""));
    assert!(refresh.contains("title=\"Refresh project\""));
    let (_, glyph) = refresh.split_once('>').unwrap();
    assert!(glyph.starts_with("<span"));
    assert!(glyph.contains("aria-hidden=\"true\""));
    assert!(glyph.contains("data-glyph=\"↻\""));
    assert!(glyph.ends_with("></span>"));
    assert!(!refresh.contains("data-pane-switch"));
}

#[test]
fn workbench_places_report_phase_in_inspection_details() {
    let assets = build(config());
    let html = std::str::from_utf8(&assets.files["index.html"]).unwrap();
    let (_, details) = html
        .split_once("<details id=\"inspection-details\"")
        .unwrap();
    let (details, _) = details.split_once("</details>").unwrap();
    assert!(details.contains("id=\"phase-label\""));
    assert!(html.contains("id=\"inspection-actions\""));
}

#[test]
fn source_and_pane_navigation_are_reusable_safe_declarations() {
    let mut c = config();
    c.document = Document {
        title: "Document reader".into(),
        subtitle: "Independent read-only window".into(),
        children: vec![component!(layout "reader"; [
            component!(pane "reader-nav", "Items", Leading, 180, 240, 380; [
                component!(region "reader-results"; [component!(tree "reader-list", "Items")]),
            ]),
            component!(pane "reader-main", "Document", Main, 240, 480, 960; [
                component!(pane_link "reader-back", "Back <safe>", "reader-nav"),
                component!(source "reader-text", "Source <safe>"),
            ]),
        ])],
    };
    let assets = build(c);
    let html = std::str::from_utf8(&assets.files["index.html"]).unwrap();
    assert!(html.contains("data-pane-reveal=\"reader-nav\""));
    assert!(html.contains("Back &lt;safe&gt;"));
    assert!(html.contains("aria-label=\"Source &lt;safe&gt;\""));
    assert!(html.contains("data-source-view tabindex=\"0\""));
    assert!(!html.contains("contenteditable"));
    assert_eq!(assets.files["main.js"], build(config()).files["main.js"]);
    let main = std::str::from_utf8(&assets.files["main.js"]).unwrap();
    assert!(!main.contains("select_search_result"));
    assert!(!main.contains("ide.source"));
    assert!(main.contains("text.textContent=lines[i];"));
    let transport = ide_transport();
    let source = transport
        .bindings
        .iter()
        .find(|b| b.kind == "source")
        .unwrap();
    assert!(source.csrf);
    assert_eq!(source.accept_events, ["source_result"]);
    assert_eq!(source.deadline.as_deref(), Some("request.expires_unix_ms"));
}

#[test]
fn agents_keep_intent_in_rust_and_require_local_checkpoint_before_mutations() {
    let c = config();
    assert_eq!(
        c.transport.entry_actions.get("agents").map(String::as_str),
        Some("open_agents")
    );
    for kind in [
        "work_submit",
        "work_cancel",
        "work_accept",
        "work_resume",
        "work_plan_decide",
        "work_review_decide",
        "work_repair",
        "work_publication_retry",
    ] {
        let binding = c
            .transport
            .bindings
            .iter()
            .find(|b| b.kind == kind)
            .unwrap();
        assert!(binding.csrf);
        assert_eq!(
            binding.policy.local_checkpoint_path.as_deref(),
            Some("retry_intent")
        );
        assert!(binding.policy.expire_session_on_unauthenticated);
        assert!(
            !binding.policy.expire_session_on_denial,
            "a 403 grant failure keeps the browser session"
        );
    }
    let bundle = build(c);
    let main = std::str::from_utf8(&bundle.files["main.js"]).unwrap();
    let worker = std::str::from_utf8(&bundle.files["worker.js"]).unwrap();
    assert!(!main.contains("fetch("));
    assert!(main.contains("navigation_checkpoint_saved"));
    assert!(worker.contains("!await localCheckpoint.pending"));
    assert!(worker.contains("restore_agents_navigation"));
    assert!(worker.contains("wasm.abi_version()!==19"));
}

#[test]
fn component_growth_and_checkpoint_paths_stay_bounded() {
    let mut c = config();
    c.document.children = (0..513)
        .map(|i| component!(text format!("limit-{i}"), "Bounded"))
        .collect();
    assert!(register_assets("assets", c).is_err());
    let mut c = config();
    let binding = c
        .transport
        .bindings
        .iter_mut()
        .find(|b| b.kind == "work_submit")
        .unwrap();
    binding.policy.local_checkpoint_path = Some("retry_intent;execute()".into());
    assert!(register_assets("assets", c).is_err());
}

#[test]
fn agents_replace_mail_without_generating_mail_controls_or_requests() {
    let c = config();
    assert_eq!(
        c.transport.entry_actions.get("mail").map(String::as_str),
        Some("open_agents")
    );
    assert!(c
        .transport
        .bindings
        .iter()
        .all(|b| !b.kind.starts_with("mail_")));
    assert!(c
        .transport
        .timers
        .iter()
        .all(|t| t.effect_kind != "mail_watch"));
    let assets = build(c);
    let html = std::str::from_utf8(&assets.files["index.html"]).unwrap();
    assert!(html.contains("id=\"open-agents\""));
    for removed in ["id=\"open-mail\"", "id=\"mail\"", "id=\"mail-send\""] {
        assert!(
            !html.contains(removed),
            "retired Mail control remains: {removed}"
        );
    }
    let css = std::str::from_utf8(&assets.files["style.css"]).unwrap();
    assert!(!css.contains("#mail"));
    let worker = std::str::from_utf8(&assets.files["worker.js"]).unwrap();
    assert!(worker.contains("if(matchesCache)savedMail=cache.mail??null;"));
}

#[test]
fn native_checkbox_uses_generic_escaped_presentation_contract() {
    let mut c = config();
    c.document = Document {
        title: "Checkbox".into(),
        subtitle: String::new(),
        children: vec![
            component!(checkbox "owner-opt-in","Allow <repairs> & verify", "set_enabled"),
        ],
    };
    let assets = build(c);
    let html = std::str::from_utf8(&assets.files["index.html"]).unwrap();
    assert!(html.contains("type=\"checkbox\""));
    assert!(html.contains("Allow &lt;repairs&gt; &amp; verify"));
    assert!(!html.contains("onclick="));
    let js = std::str::from_utf8(&assets.files["main.js"]).unwrap();
    assert!(js.contains("view.checks||[]"));
    assert!(js.contains("sendAction(n,n.checked,sequence)"));
    assert!(js.contains("container.hidden=b.visible===false"));
}

#[test]
fn autonomous_workflow_uses_typed_regions_and_protected_same_tab_document_link() {
    let assets = build(config());
    let html = std::str::from_utf8(&assets.files["index.html"]).unwrap();
    for id in [
        "agents-manual-assignment",
        "agents-assignment-workflow",
        "agents-workflow",
        "agents-workflow-revisions",
    ] {
        assert!(html.contains(&format!("id=\"{id}\"")));
    }
    assert!(html.contains("href=\"/design/autonomous-agents\" data-workspace-navigation"));
    let main = std::str::from_utf8(&assets.files["main.js"]).unwrap();
    assert!(!main.contains("workflow_policy_digest"));
    assert!(!main.contains("code_review"));
}

#[test]
fn portal_chat_retirement_removes_entry_controls_and_transport_but_preserves_workspace_contract() {
    let config = config();
    assert!(config.transport.preserve_workspace_chat);
    assert_eq!(
        config
            .transport
            .entry_actions
            .get("chat")
            .map(String::as_str),
        Some("open_agents")
    );
    assert!(config
        .transport
        .bindings
        .iter()
        .all(|b| b.kind != "chat" && !b.kind.starts_with("chat_") && b.kind != "propose_edit"));
    let assets = build(config);
    let html = std::str::from_utf8(&assets.files["index.html"]).unwrap();
    for retired in [
        "chat",
        "open-chat",
        "chat-header-actions",
        "chat-draft",
        "workbench-chat",
        "send-workbench-chat",
        "propose-workbench-edit",
    ] {
        assert!(
            !html.contains(&format!("id=\"{retired}\"")),
            "retired control {retired}"
        );
    }
    for retained in [
        "open-agents",
        "open-workbench",
        "open-home",
        "open-design",
        "document-text",
        "save-document",
        "workbench-write-footer",
        "check-workbench-write",
        "undo-workbench-edit",
    ] {
        assert!(
            html.contains(&format!("id=\"{retained}\"")),
            "retained control {retained}"
        );
    }
    let (wire, _) = worker_parts(&assets);
    assert_eq!(wire["preserve_workspace_chat"], true);
}

#[test]
fn external_muse_directory_has_no_native_actions_or_fabricated_usage() {
    let config = config();
    let bindings = config
        .transport
        .bindings
        .iter()
        .map(|b| b.kind.clone())
        .collect::<Vec<_>>();
    let assets = build(config);
    let html = std::str::from_utf8(&assets.files["index.html"]).unwrap();
    let card = html
        .split_once("id=\"agents-muse-db\"")
        .unwrap()
        .1
        .split_once("</section>")
        .unwrap()
        .0;
    for text in [
        "Muse",
        "PostgreSQL · external runner",
        "No runner heartbeat",
        "Muse owns its runner.",
    ] {
        assert!(card.contains(text), "contact detail {text}");
    }
    for unsupported in [
        "<button",
        "<meter",
        "data-action",
        "Idle",
        "Ready",
        "Token",
        "Quota",
    ] {
        assert!(
            !card.contains(unsupported),
            "directory must not imply {unsupported}"
        );
    }
    assert!(bindings
        .iter()
        .all(|b| !b.contains("email") && !b.contains("muse")));
    assert!(bindings.iter().any(|b| b == "work_submit"));
    assert!(bindings.iter().any(|b| b == "usage_overview"));
}

fn minimal_transport() -> Transport {
    Transport {
        initial_event: "mount".into(),
        workspace_checkpoint: None,
        preserve_workspace_chat: false,
        entry_actions: Default::default(),
        bindings: vec![RequestBinding {
            kind: "load".into(),
            request_id: "request_id".into(),
            headers: vec![HeaderBinding::literal(
                "Forge-Destination",
                "collection.read",
            )],
            csrf: false,
            deadline: None,
            timeout_ms: None,
            error_events: vec![],
            accept_events: vec!["loaded".into()],
            policy: RequestPolicy::default(),
        }],
        timers: vec![],
    }
}

#[test]
fn header_bindings_carry_exactly_one_value_source() {
    let literal = HeaderBinding::literal("Forge-Destination", "collection.read");
    assert_eq!(literal.name, "Forge-Destination");
    assert_eq!(literal.literal.as_deref(), Some("collection.read"));
    assert_eq!(literal.field, None);
    let field = HeaderBinding::field("Forge-Destination", "request.destination");
    assert_eq!(field.name, "Forge-Destination");
    assert_eq!(field.literal, None);
    assert_eq!(field.field.as_deref(), Some("request.destination"));
}

#[test]
fn transport_validation_names_each_failure_exactly() {
    assert_eq!(minimal_transport().validate(), Ok(()));
    let mut transport = minimal_transport();
    transport.bindings.clear();
    assert_eq!(transport.validate(), Err("invalid transport declarations"));
    let mut transport = minimal_transport();
    transport.bindings[0].kind = "abort".into();
    assert_eq!(transport.validate(), Err("invalid request binding"));
    let mut transport = minimal_transport();
    transport.bindings[0].timeout_ms = Some(50);
    assert_eq!(transport.validate(), Err("invalid request binding"));
    let mut transport = minimal_transport();
    transport.bindings[0].policy.delay_ms = Some(0);
    assert_eq!(transport.validate(), Err("invalid request policy"));
    let mut transport = minimal_transport();
    transport.bindings[0].policy.expire_session_on_denial = true;
    assert_eq!(transport.validate(), Err("invalid request policy"));
    let mut transport = minimal_transport();
    transport.bindings[0].headers[0].name = "Authorization".into();
    assert_eq!(transport.validate(), Err("invalid header binding"));
    let mut transport = minimal_transport();
    transport.bindings[0].headers[0].name = "Forge-CSRF".into();
    assert_eq!(transport.validate(), Err("invalid header binding"));
    let mut transport = minimal_transport();
    transport.bindings[0]
        .headers
        .push(HeaderBinding::literal("Forge-Destination", "other.read"));
    assert_eq!(transport.validate(), Err("invalid header binding"));
    let mut transport = minimal_transport();
    transport.bindings[0].headers[0].literal = Some(String::new());
    assert_eq!(
        transport.validate(),
        Err("invalid header value declaration")
    );
    let mut transport = minimal_transport();
    transport
        .timers
        .push(forge_portal_web::generate::TimerBinding {
            effect_kind: "watch".into(),
            event_kind: "tick".into(),
            argument_field: "kind".into(),
            delay_ms: 1_000,
        });
    assert_eq!(transport.validate(), Err("invalid timer binding"));
    let mut transport = minimal_transport();
    transport
        .timers
        .push(forge_portal_web::generate::TimerBinding {
            effect_kind: "watch".into(),
            event_kind: "tick".into(),
            argument_field: "at".into(),
            delay_ms: 0,
        });
    assert_eq!(transport.validate(), Err("invalid timer binding"));
    // A timer that reuses a binding kind collides with the request namespace.
    let mut transport = minimal_transport();
    transport
        .timers
        .push(forge_portal_web::generate::TimerBinding {
            effect_kind: "load".into(),
            event_kind: "tick".into(),
            argument_field: "at".into(),
            delay_ms: 1_000,
        });
    assert_eq!(transport.validate(), Err("invalid timer binding"));
}

#[test]
fn document_and_theme_validation_name_each_failure_exactly() {
    let mut document = Document {
        title: String::new(),
        subtitle: "Fixture".into(),
        children: vec![],
    };
    assert_eq!(document.validate(), Err("invalid document label"));
    document.title = "Fixture".into();
    document.children.push(component!(text "same", "First"));
    document.children.push(component!(text "same", "Second"));
    assert_eq!(
        document.validate(),
        Err("invalid or duplicate component id")
    );
    assert_eq!(
        Theme::parse(&"x".repeat(8193)).unwrap_err(),
        "theme byte limit"
    );
    assert_eq!(
        Theme::parse(&theme_with("background", "'red'")).unwrap_err(),
        "theme colors require six hex digits"
    );
    assert_eq!(
        Theme::parse(&theme_with("font_px", "900")).unwrap_err(),
        "theme numeric limit"
    );
}

#[test]
fn asset_error_display_names_each_failure_exactly() {
    use forge_portal_web::generate::AssetError;
    use std::error::Error;
    assert_eq!(
        AssetError::Configuration("WASM magic/version/byte limit").to_string(),
        "asset configuration: WASM magic/version/byte limit"
    );
    assert_eq!(
        AssetError::Template(forge_template::TemplateError::Limit("output bytes")).to_string(),
        "template output bytes limit exceeded"
    );
    assert!(AssetError::Configuration("x").source().is_none());
    assert!(
        AssetError::Template(forge_template::TemplateError::Limit("output bytes"))
            .source()
            .is_some()
    );
}

#[test]
fn flow_diagram_component_validates_renders_deterministically_and_clears_on_teardown() {
    let mut bad_id = config();
    bad_id.document = Document {
        title: "Fixture".into(),
        subtitle: "Flow".into(),
        children: vec![component!(flow_diagram "bad id", "Valid label")],
    };
    assert!(register_assets("assets", bad_id).is_err());

    let mut bad_label = config();
    bad_label.document = Document {
        title: "Fixture".into(),
        subtitle: "Flow".into(),
        children: vec![component!(flow_diagram "stage-flow", "   ")],
    };
    assert!(register_assets("assets", bad_label).is_err());

    let first = build(config());
    let second = build(config());
    assert_eq!(
        first, second,
        "flow diagram generation must be deterministic"
    );
    let html = std::str::from_utf8(&first.files["index.html"]).unwrap();
    let css = std::str::from_utf8(&first.files["style.css"]).unwrap();
    let main = std::str::from_utf8(&first.files["main.js"]).unwrap();
    let worker = std::str::from_utf8(&first.files["worker.js"]).unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(&first.manifest).unwrap();
    assert!(html.contains(
        "<section id=\"agents-stage-diagram\" class=\"fg-flow-diagram\" aria-label=\"Task event-stream stage diagram\"></section>"
    ));
    assert!(css.contains(".fg-flow-track"));
    assert!(css.contains(".fg-flow-hop-exact"));
    assert!(css.contains("@media (max-width:639px)"));
    let reduced_motion_rule = "@media (prefers-reduced-motion:reduce){\n.fg-flow-node,.fg-flow-trace>summary,.fg-flow-trace>summary::after{\ntransition:none;}\n}";
    let reduced_pos = css
        .rfind(reduced_motion_rule)
        .expect("flow reduced-motion override rule present");
    for base_rule in [
        "\n.fg-flow-node{\n",
        "\n.fg-flow-trace>summary{\n",
        "\n.fg-flow-trace>summary::after{\n",
    ] {
        let base_pos = css
            .rfind(base_rule)
            .unwrap_or_else(|| panic!("missing base flow rule {base_rule}"));
        assert!(
            reduced_pos > base_pos,
            "reduced-motion override must follow base rule {base_rule} to win the cascade"
        );
    }
    assert!(main.contains("function renderFlowDiagram(binding)"));
    assert!(main.contains("fg-flow-hop-exact"));
    assert!(main.contains(".fg-flow-diagram"));
    assert!(main.contains("flowDiagramViews=new WeakMap()"));
    assert!(worker.contains("wasm.abi_version()!==19"));
    assert_eq!(manifest["abi_version"], 19);
}
