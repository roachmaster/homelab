//! Packet parsing and hallucination-tripwire checks for `forge-design-forge`.

use crate::design_forge::assemble::{
    approx_tokens, find_invented_modules, find_loop_line, split_needs, strip_fences,
};
use std::collections::BTreeSet;

#[test]
fn strip_fences_handles_rust_and_bare_fences() {
    assert_eq!(strip_fences("```rust\nfn a() {}\n```"), "fn a() {}");
    assert_eq!(strip_fences("```\nfn b() {}\n```"), "fn b() {}");
    assert_eq!(strip_fences("fn c() {}"), "fn c() {}");
}

#[test]
fn split_needs_separates_need_lines_from_code() {
    let (needs, code) = split_needs("```rust\nNEED: foo\nfn x() {}\n```");
    assert_eq!(needs, vec!["NEED: foo"]);
    assert_eq!(code, "fn x() {}");
}

#[test]
fn loop_line_trips_at_six_consecutive_repeats() {
    let six_lines = ["let x = 1;"; 6].join("\n");
    assert_eq!(find_loop_line(&six_lines), None);
    let seven_lines = ["let x = 1;"; 7].join("\n");
    assert_eq!(find_loop_line(&seven_lines).as_deref(), Some("let x = 1;"));
}

#[test]
fn invented_modules_detects_missing_crate_imports() {
    let known: BTreeSet<String> = ["animal", "dog"].into_iter().map(String::from).collect();
    let code =
        "use crate::animal::Animal;\nuse crate::feeding_schedule::Plan;\nuse crate::dog::Dog;\n";
    assert_eq!(
        find_invented_modules(code, &known),
        vec!["feeding_schedule"]
    );
}

#[test]
fn approx_tokens_matches_round_half_to_even() {
    assert_eq!(approx_tokens("abcd"), 1);
    assert_eq!(approx_tokens("abcdef"), 2); // 6 / 4 = 1.5 -> 2
    assert_eq!(approx_tokens("abcdefghij"), 2); // 10 / 4 = 2.5 -> 2
}
