use crate::generate::{
    html::emit, Component, Document, HeaderBinding, RequestBinding, RequestPolicy, SiteRoute,
    Transport, WorkspaceCheckpoint,
};

#[test]
fn header_controls_cannot_escape_the_single_document_header() {
    let header = crate::component!(header_actions "controls"; [
        crate::component!(primary_icon "new", "New", "new_item", '+'),
    ]);
    let mut document = Document {
        title: "Fixture".into(),
        subtitle: String::new(),
        children: vec![header.clone()],
    };
    document.validate().unwrap();
    document
        .children
        .push(crate::component!(header_actions "extra"; []));
    assert_eq!(
        document.validate(),
        Err("document allows one header actions group")
    );
    document.children = vec![crate::component!(region "content"; [header])];
    assert_eq!(
        document.validate(),
        Err("header actions must be a document child")
    );
}

#[test]
fn icon_submission_keeps_input_uuid_and_accessible_label_contracts() {
    let mut control =
        crate::component!(uuid_icon "submit", "Send & keep", "submit", "draft", "request_id", '↑');
    let mut document = Document {
        title: "Fixture".into(),
        subtitle: String::new(),
        children: vec![control.clone()],
    };
    document.validate().unwrap();
    let mut output = String::new();
    emit(&control, &mut output);
    assert!(output.contains("data-check-input=\"draft\" data-uuid-field=\"request_id\""));
    assert!(output.contains("aria-label=\"Send &amp; keep\""));
    assert!(output.contains("aria-hidden=\"true\" data-glyph=\"↑\""));
    if let Component::IconButton { uuid_field, .. } = &mut control {
        *uuid_field = Some("invalid field".into());
    }
    document.children = vec![control];
    assert_eq!(
        document.validate(),
        Err("invalid button reference or UUID field")
    );
}

#[test]
fn presentation_copy_is_escaped_for_browser_bindings() {
    let mut output = String::new();
    emit(
        &crate::component!(transcript "messages", "Messages", "You & me", "\"Assistant\"", "<Empty>"),
        &mut output,
    );
    assert!(output.contains("data-transcript-user=\"You &amp; me\""));
    assert!(output.contains("data-transcript-assistant=\"&quot;Assistant&quot;\""));
    assert!(output.contains("data-transcript-empty=\"&lt;Empty&gt;\""));

    output.clear();
    emit(
        &crate::component!(source_formats "source", "\"Empty\"", "<Unavailable>"; [
            crate::component!(source "file", "Source"),
        ]),
        &mut output,
    );
    assert!(output.contains("data-source-preview-empty=\"&quot;Empty&quot;\""));
    assert!(output.contains("hidden>&lt;Unavailable&gt;</p>"));
}

#[test]
fn site_routes_validate_same_origin_paths_and_reject_unsafe_targets() {
    let valid = Document {
        title: "Status".into(),
        subtitle: "Service health".into(),
        children: vec![
            crate::component!(brand_link "app-home", "Status", SiteRoute::new("/status")),
            crate::component!(navigation "app-nav", "Views"; [
                crate::component!(navigation_link "open-docs", "Docs", "/docs/overview"),
            ]),
        ],
    };
    valid.validate().unwrap();

    for bad in [
        "https://external.example/path",
        "//protocol-relative.example",
        "/a/../escape",
        "/bad\" onclick=\"x",
        "",
    ] {
        let invalid = Document {
            title: "Status".into(),
            subtitle: String::new(),
            children: vec![crate::component!(brand_link "app-home", "Status", bad)],
        };
        assert_eq!(invalid.validate(), Err("invalid site route"));
    }
}

#[test]
fn leave_dialog_and_editor_hooks_use_generic_data_attributes() {
    let dialog = crate::component!(
        leave_dialog "confirm-exit",
        "Leave <page>?",
        "Unsaved changes may be lost.",
        "Stay",
        "Leave"
    );
    let trigger = crate::component!(editor_trigger "edit-btn", "Edit", "start_edit");
    let editor = crate::component!(editor_textarea "body-input", "Body", "set_body");
    let document = Document {
        title: "Editor".into(),
        subtitle: String::new(),
        children: vec![dialog.clone(), trigger.clone(), editor.clone()],
    };
    document.validate().unwrap();

    let mut html = String::new();
    emit(&dialog, &mut html);
    assert!(html.contains("data-leave-dialog"));
    assert!(html.contains("data-leave-stay"));
    assert!(html.contains("data-leave-confirm"));
    assert!(html.contains("Leave &lt;page&gt;?"));

    html.clear();
    emit(&trigger, &mut html);
    assert!(html.contains("data-enter-editor"));

    html.clear();
    emit(&editor, &mut html);
    assert!(html.contains("data-active-editor"));
}

#[test]
fn transport_workspace_checkpointing_is_opt_in_and_validated() {
    let binding = RequestBinding {
        kind: "load".into(),
        request_id: "request_id".into(),
        headers: vec![HeaderBinding::literal("Forge-Destination", "status.read")],
        csrf: false,
        deadline: None,
        timeout_ms: None,
        accept_events: vec!["loaded".into()],
        error_events: vec![],
        policy: RequestPolicy::default(),
    };
    let mut transport = Transport::minimal("mount", vec![binding]);
    assert!(transport.workspace_checkpoint.is_none());
    transport.validate().unwrap();

    transport.workspace_checkpoint = Some(WorkspaceCheckpoint::new("/app/v1/checkpoint"));
    transport.validate().unwrap();

    transport.workspace_checkpoint = Some(WorkspaceCheckpoint::new("https://evil.example/ws"));
    assert_eq!(
        transport.validate(),
        Err("invalid workspace checkpoint endpoint")
    );
}
