use super::super::source::{SourceState, WINDOW_BYTES};
use crate::protocol::{Position, SourceDocument};
#[test]
fn exact_windows_cover_unicode_long_lines_empty_lines_and_highlights() {
    let text = format!("{}\n{}tail", "界".repeat(WINDOW_BYTES), "\n".repeat(600));
    let mut state = SourceState::new(
        SourceDocument {
            text: text.clone(),
            sha256: "a".repeat(64),
        },
        false,
    );
    let rebuilt = state
        .chunks
        .iter()
        .map(|c| {
            assert!(c.end - c.start <= WINDOW_BYTES);
            &state.document.text[c.start..c.end]
        })
        .collect::<String>();
    assert_eq!(rebuilt, text);
    assert_eq!(state.chunks[1].column, (WINDOW_BYTES / 3) as u32);
    state.reveal(Position {
        line: 600,
        column: 0,
    });
    assert!(state.chunks[state.selected].line <= 600);
    assert!(
        state.selected + 1 == state.chunks.len() || state.chunks[state.selected + 1].line > 600
    );
    for text in ["", "a", "a\n", "\n", "\r\n", "a\r"] {
        let state = SourceState::new(
            SourceDocument {
                text: text.into(),
                sha256: "a".repeat(64),
            },
            false,
        );
        assert_eq!(state.total_lines as usize, text.lines().count());
    }
}
