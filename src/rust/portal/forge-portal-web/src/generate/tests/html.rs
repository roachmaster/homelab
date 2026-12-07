use crate::generate::{application::ide_document, html::emit, Component};

#[test]
fn portal_documents_open_in_the_forge_tab_from_protected_navigation() {
    let document = ide_document();
    document.validate().unwrap();
    let navigation = document
        .children
        .iter()
        .find(|component| matches!(component, Component::Navigation { id, .. } if id == "ide-navigation"))
        .unwrap();
    let mut output = String::new();
    emit(navigation, &mut output);
    assert!(output.starts_with("<nav id=\"ide-navigation\" class=\"fg-toolbar fg-navigation\" aria-label=\"Forge IDE views\" data-protected hidden>"));
    assert!(!output.contains("id=\"open-chat\""));
    let (_, after_agents) = output.split_once("id=\"open-agents\"").unwrap();
    let (_, after_workbench) = after_agents.split_once("id=\"open-workbench\"").unwrap();
    let (_, after_button) = after_workbench.split_once("</button>").unwrap();
    assert_eq!(
        after_button,
        concat!(
            "<a id=\"open-home\" class=\"fg-navigation-link\" href=\"/home\" data-workspace-navigation>Home</a>",
            "<a id=\"open-design\" class=\"fg-navigation-link\" href=\"/design\" data-workspace-navigation>Design</a>",
            "</nav><p data-workspace-navigation-status role=\"status\" hidden></p>",
        )
    );
}

#[test]
fn portal_document_declares_leave_confirmation_and_editor_hooks() {
    let document = ide_document();
    document.validate().unwrap();
    let mut output = String::new();
    for child in &document.children {
        emit(child, &mut output);
    }
    assert!(
        output.contains("id=\"leave-confirmation\" class=\"fg-leave-dialog\" data-leave-dialog")
    );
    assert!(output.contains("data-leave-stay"));
    assert!(output.contains("data-leave-confirm"));
    assert!(output.contains("id=\"open-document\" data-action=\"open_document\" data-enter-editor"));
    assert!(output.contains("id=\"document-text\" rows=\"3\" data-action=\"set_document\" data-dynamic-action data-active-editor"));
}
