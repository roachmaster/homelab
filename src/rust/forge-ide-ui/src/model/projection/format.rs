use crate::{model::Phase, protocol::*, view::*};

pub(super) fn shape_counts(c: &crate::shape::ShapeCounts) -> String {
    format!("{} traits · {} structs · {} enums · {} free functions · {} methods · {} trait impls · {} inherent impls · {} tentative candidate structs", c.traits, c.structs, c.enums, c.free_functions, c.methods, c.trait_impls, c.inherent_impls, c.candidate_structs)
}
#[allow(clippy::too_many_arguments)]
pub(super) fn shape_row(
    id: String,
    parent: Option<String>,
    depth: u16,
    label: String,
    secondary: String,
    kind_label: &'static str,
    entry: u32,
    key: &RequestToken,
    selected: Option<u32>,
) -> RowView {
    RowView {
        summary: None,
        id,
        parent,
        depth,
        label,
        secondary,
        kind_label,
        icon: RowIcon::Symbol,
        glyph: match kind_label {
            "trait" => "Tr",
            "candidate struct" => "S?",
            "group" => "▣",
            _ => "▤",
        }
        .into(),
        selected: selected == Some(entry),
        expanded: None,
        action: RowAction::SelectEntry {
            report: key.clone(),
            value: entry,
        },
        toggle: None,
    }
}
pub(super) fn text(id: &'static str, text: impl Into<String>) -> TextBinding {
    TextBinding {
        id,
        text: text.into(),
        tone: Tone::Neutral,
    }
}
pub(super) fn tone_text(id: &'static str, text: impl Into<String>, tone: Tone) -> TextBinding {
    TextBinding {
        id,
        text: text.into(),
        tone,
    }
}
pub(super) fn visible(id: &'static str, visible: bool) -> VisibilityBinding {
    VisibilityBinding { id, visible }
}
pub(super) fn button(id: &'static str, disabled: bool, action: Option<RowAction>) -> ButtonBinding {
    ButtonBinding {
        pressed: None,
        id,
        disabled,
        action,
    }
}
pub(super) fn prop(label: impl Into<String>, value: impl Into<String>) -> Property {
    Property {
        label: label.into(),
        value: value.into(),
    }
}
pub(super) fn phase_label(phase: Phase) -> &'static str {
    match phase {
        Phase::Unpaired => "Not connected",
        Phase::Pairing => "Connecting",
        Phase::Idle => "Ready to inspect",
        Phase::Loading => "Inspecting",
        Phase::Ready => "Complete report",
        Phase::Partial => "Partial report",
        Phase::Failed => "Inspection failed",
        Phase::Cancelled => "Stopped waiting locally",
    }
}
pub(super) fn content_label(e: &EntryView) -> &'static str {
    match e.content_status.as_str() {
        "text" => "Text inspected",
        "rust_unavailable" => "Rust syntax analysis unavailable",
        "binary" => "Binary; no text or declarations inspected",
        "unreadable" => "File contents unreadable",
        "too_large" => "File exceeds inspection size limit",
        _ => "Not a text file",
    }
}
pub(super) fn entry_overview(e: &EntryView) -> String {
    match e.kind {
        EntryKind::Directory => {
            "Directory · Find a file or function in Explorer to read its source.".into()
        }
        EntryKind::File if !e.declarations.is_empty() => format!(
            "{} · {} declarations · Navigate with Outline or Find.",
            content_label(e),
            e.declarations.len()
        ),
        EntryKind::File => format!("{}. {}", content_label(e), outline_empty(e, false)),
        EntryKind::Symlink => "Symbolic link; target was not traversed.".into(),
        EntryKind::Excluded => "Excluded entry; content was not inspected.".into(),
        EntryKind::Unreadable => {
            "Unreadable entry; its contents and declaration count are unknown.".into()
        }
        EntryKind::Other => "Special entry; no source contents were inspected.".into(),
    }
}
pub(super) fn outline_empty(e: &EntryView, filtering: bool) -> &'static str {
    if filtering && !e.declarations.is_empty() {
        return "No declaration names match this filter in the selected entry.";
    }
    match (e.kind,e.content_status.as_str()) {
        (EntryKind::File,"rust_unavailable") => "Rust declarations are unavailable.",
        (EntryKind::File,"binary") => "Binary file has no text outline.",
        (EntryKind::File,"unreadable") => "File could not be read; symbols unknown.",
        (EntryKind::File,"too_large") => "File exceeds the inspection limit; symbols unknown.",
        (EntryKind::File,"text") if e.declarations.is_empty() => "No symbols in this file.",
        (EntryKind::File,"text") => "Select a declaration in Outline for supplied structural details; no signature or source body is inferred.",
        _ => "No file selected",
    }
}
pub(super) fn entry_secondary(e: &EntryView) -> String {
    match (e.lines, e.size_bytes) {
        (Some(lines), Some(bytes)) => format!("{lines} lines · {bytes} bytes"),
        (_, Some(bytes)) => format!("{bytes} bytes · {}", content_label(e)),
        _ if e.kind == EntryKind::Directory => String::new(),
        _ => entry_label(e.kind).into(),
    }
}
pub(super) fn entry_glyph(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::Directory => "▱",
        EntryKind::File => "≡",
        EntryKind::Symlink => "↗",
        EntryKind::Other => "◇",
        EntryKind::Excluded => "⊘",
        EntryKind::Unreadable => "!",
    }
}
pub(super) fn declaration_glyph(kind: DeclarationKind) -> &'static str {
    match kind {
        DeclarationKind::Module => "mod",
        DeclarationKind::Function => "fn",
        DeclarationKind::Trait => "Tr",
        DeclarationKind::Impl => "Im",
        DeclarationKind::TraitMethod | DeclarationKind::ImplMethod => "m",
        DeclarationKind::Struct => "S",
        DeclarationKind::Enum => "E",
        DeclarationKind::Union => "U",
        DeclarationKind::TypeAlias | DeclarationKind::AssociatedType => "T",
        DeclarationKind::Constant => "C",
        DeclarationKind::Static => "st",
        DeclarationKind::Macro => "!",
        DeclarationKind::Variant => "V",
        DeclarationKind::Field => "f",
    }
}
pub(super) fn entry_label(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::Directory => "directory",
        EntryKind::File => "file",
        EntryKind::Symlink => "symlink (not traversed)",
        EntryKind::Other => "special entry",
        EntryKind::Excluded => "excluded",
        EntryKind::Unreadable => "unreadable",
    }
}
pub(super) fn declaration_label(kind: DeclarationKind) -> &'static str {
    match kind {
        DeclarationKind::Module => "module",
        DeclarationKind::Function => "free function",
        DeclarationKind::Trait => "trait",
        DeclarationKind::Impl => "impl",
        DeclarationKind::TraitMethod => "trait method",
        DeclarationKind::ImplMethod => "impl method",
        DeclarationKind::Struct => "struct",
        DeclarationKind::Enum => "enum",
        DeclarationKind::Union => "union",
        DeclarationKind::TypeAlias => "type alias",
        DeclarationKind::AssociatedType => "associated type",
        DeclarationKind::Constant => "constant",
        DeclarationKind::Static => "static",
        DeclarationKind::Macro => "macro",
        DeclarationKind::Variant => "variant",
        DeclarationKind::Field => "field",
    }
}
pub fn name_label(name: &NativeName) -> String {
    // Avoid one temporary allocation per byte in long native filenames.
    fn encoded(label: &str, units: impl IntoIterator<Item = u16>, width: usize) -> String {
        use std::fmt::Write;
        let mut text = format!("⟦{label}:");
        for value in units {
            let _ = write!(text, " {value:0width$x}");
        }
        text.push('⟧');
        text
    }
    match name {
        NativeName::Utf8(s) => s.chars().flat_map(char::escape_debug).collect(),
        NativeName::UnixBytes(b) => encoded("unix bytes", b.iter().copied().map(u16::from), 2),
        NativeName::EncodedBytes(b) => encoded("native bytes", b.iter().copied().map(u16::from), 2),
        NativeName::WindowsWide(b) => encoded("UTF-16 units", b.iter().copied(), 4),
    }
}
pub(super) fn entry_path(report: &ReportView, entry: &EntryView) -> String {
    let mut parts = vec![name_label(&entry.name)];
    let mut parent = entry.parent;
    while let Some(id) = parent {
        let e = &report.entries[id as usize];
        parts.push(name_label(&e.name));
        parent = e.parent;
    }
    parts.reverse();
    parts.join(" / ")
}
pub(super) fn problem_context(report: &ReportView, entry: &EntryView) -> String {
    // The report-local ID disambiguates even repeated parent/basenames. Selecting
    // exposes the complete safe path; rows retain at most two full names.
    let name = name_label(&entry.name);
    match entry.parent {
        Some(parent) => {
            let parent = &report.entries[parent as usize];
            format!(
                "Entry {} · {}{} / {}",
                entry.id,
                if parent.parent.is_some() {
                    "… / "
                } else {
                    ""
                },
                name_label(&parent.name),
                name
            )
        }
        None => format!("Entry {} · {name}", entry.id),
    }
}
pub(super) fn summary(r: &ReportView) -> String {
    let mut traits = 0;
    let mut inherent = 0;
    let mut trait_impls = 0;
    let mut functions = 0;
    let mut methods = 0;
    let mut structs = 0;
    let mut enums = 0;
    for d in r.entries.iter().flat_map(|e| &e.declarations) {
        match d.kind {
            DeclarationKind::Trait => traits += 1,
            DeclarationKind::Impl => {
                if d.implementation
                    .as_ref()
                    .is_some_and(|i| i.trait_path.is_some())
                {
                    trait_impls += 1
                } else {
                    inherent += 1
                }
            }
            DeclarationKind::Function => functions += 1,
            DeclarationKind::TraitMethod | DeclarationKind::ImplMethod => methods += 1,
            DeclarationKind::Struct => structs += 1,
            DeclarationKind::Enum => enums += 1,
            _ => {}
        }
    }
    format!("{} entries · {} files · {} bytes read · {traits} traits · {trait_impls} trait impls · {inherent} inherent impls · {structs} structs · {enums} enums · {functions} free functions · {methods} methods",r.entries.len(),r.files,r.bytes_read)
}
