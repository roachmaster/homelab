use crate::generate::{application::ide_document, html::emit, Component, Document};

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
fn portal_documents_open_in_the_forge_tab_from_protected_navigation() {
    let document = ide_document();
    document.validate().unwrap();
    let navigation = document.children.iter().find(|component| {
        matches!(component, Component::Navigation { id, .. } if id == "ide-navigation")
    }).unwrap();
    let mut output = String::new();
    emit(navigation, &mut output);
    assert!(output.starts_with("<nav id=\"ide-navigation\" class=\"fg-toolbar fg-navigation\" aria-label=\"Forge IDE views\" data-protected hidden>"));
    assert!(!output.contains("id=\"open-chat\""));
    let (_, after_agents) = output.split_once("id=\"open-agents\"").unwrap();
    let (_, after_workbench) = after_agents.split_once("id=\"open-workbench\"").unwrap();
    let (_, after_button) = after_workbench.split_once("</button>").unwrap();
    assert_eq!(after_button, concat!(
        "<a id=\"open-home\" class=\"fg-navigation-link\" href=\"/home\" data-workspace-navigation>Home</a>",
        "<a id=\"open-design\" class=\"fg-navigation-link\" href=\"/design\" data-workspace-navigation>Design</a>",
        "</nav><p data-workspace-navigation-status role=\"status\" hidden></p>",
    ));
}
