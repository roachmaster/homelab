use super::super::format::name_label;
use super::super::paging::{page, row_cost, LIST_BYTE_BUDGET};
use crate::{model::state::RowWindow, protocol::*, view::*};

#[test]
fn row_cost_covers_maximal_keys_and_a_maximal_single_row_always_progresses() {
    let key = RequestToken {
        session_epoch: "s".repeat(128),
        revision: u64::MAX,
        request_id: "r".repeat(128),
    };
    let name = name_label(&NativeName::Utf8("\u{1f}".repeat(MAX_TEXT_BYTES)));
    let row = RowView {
        summary: None,
        id: "declaration-4294967295-4294967295".into(),
        parent: Some("declaration-4294967295-4294967295".into()),
        label: "\u{1f}".repeat(MAX_TEXT_BYTES),
        secondary: format!("Entry 4294967295 · … / {name} / {name}"),
        glyph: "!".into(),
        icon: RowIcon::Symbol,
        kind_label: "supplied diagnostic",
        depth: u16::MAX,
        selected: true,
        expanded: Some(true),
        action: RowAction::SelectProblem {
            report: key.clone(),
            entry: u32::MAX,
            value: u16::MAX,
        },
        toggle: Some(RowAction::ToggleEntry {
            report: key,
            value: u32::MAX,
        }),
    };
    assert!(serde_json::to_vec(&row).unwrap().len() <= row_cost(&row));
    assert!(row_cost(&row) < LIST_BYTE_BUDGET);
    let page = page([row], 1, 1, &RowWindow::default());
    assert_eq!(page.rows.len(), 1);
    assert!(!page.more());
}
