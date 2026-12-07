//! Offline parser tests for Rust source spans.

use super::super::*;

#[test]
fn parse_rust_source_captures_end_lines_impl_method_spans_and_line_count() {
    let src = "\
pub struct Widget {
    value: i32,
}

impl Widget {
    pub fn new(value: i32) -> Self {
        Self { value }
    }

    fn double(&self) -> i32 {
        self.value * 2
    }
}
";
    let parsed = parse_rust_source(src, "demo/src/lib.rs");
    assert_eq!(parsed.line_count, 13);
    assert_eq!(parsed.items.len(), 1);
    assert_eq!(parsed.items[0].name, "Widget");
    assert_eq!(parsed.items[0].line, 1);
    assert_eq!(parsed.items[0].end_line, 3);

    assert_eq!(parsed.impls.len(), 1);
    let imp = &parsed.impls[0];
    assert_eq!(imp.target, "Widget");
    assert_eq!(imp.trait_name, None);
    assert_eq!(imp.line, 5);
    assert_eq!(imp.end_line, 13);
    assert_eq!(imp.methods.len(), 2);
    assert_eq!(imp.methods[0].name, "new");
    assert_eq!(imp.methods[0].visibility, "pub");
    assert_eq!(imp.methods[0].line, 6);
    assert_eq!(imp.methods[0].end_line, 8);
    assert_eq!(imp.methods[1].name, "double");
    assert_eq!(imp.methods[1].visibility, "");
    assert_eq!(imp.methods[1].line, 10);
    assert_eq!(imp.methods[1].end_line, 12);
}
