//! Forge IDE UI Architecture Report PDF builder (8 pages).

use super::kind::UI_DIAGRAMS;
use super::layout::{
    base_page, draw_diagram_box, draw_evidence, draw_note, draw_panel, AMBER, AMBER_PALE, BG, BLUE,
    BLUE_PALE, GH, INK, M, TEAL, TEAL_PALE, W,
};
use crate::pdf::{PdfDocument, PdfFont, PdfMetadata, Rgb};

/// Build the 8-page Forge IDE UI Architecture Report PDF document.
pub fn build_forge_ide_ui_doc() -> PdfDocument {
    let base = "175315b4fe1c993f15bb2ff52d824ee4cdaecc88";
    let proposal = format!("{GH}/blob/main/docs/proposals/forge-ide-ui.md");
    let skill = format!("{GH}/blob/{base}/.agents/skills/design-forge-front-door/SKILL.md");
    let src = |p: &str| format!("{GH}/blob/{base}/{p}");
    let nav = [
        ("Overview", "overview"),
        ("Layout", "layout"),
        ("Build", "build"),
        ("Request", "request"),
        ("State", "state"),
        ("Ownership", "ownership"),
        ("Security", "security"),
        ("Plan", "plan"),
    ];
    let kicker = "HOMELAB  /  UI ARCHITECTURE REPORT";
    let stamp = "DESIGN PROPOSAL  /  02 NOV 2026";
    let footer = "Baseline 175315b  |  Browser UI and host are proposed not implemented";

    let mut doc = PdfDocument::new(PdfMetadata {
        title: "Forge IDE UI Architecture Report".into(),
        author: "Homelab architecture".into(),
        subject: "Proposed Rust owned UI for configured read only Forge IDE inspection".into(),
        keywords: "Forge, UI, Rust, WASM, architecture, proposed browser integration".into(),
        creator: "Homelab UI report builder".into(),
        creation_date: "D:20261102000000Z".into(),
        mod_date: "D:20261102000000Z".into(),
    });

    // Page 1: Overview
    let mut p1 = base_page(
        1, 8, "overview", "Forge IDE UI Architecture Report",
        "Recommendation: add a Rust owned browser UI to the existing read only agent. Use a stable generated shell, a small browser adapter and a same origin native host; do not replace the architecture with React.",
        kicker, stamp, &nav, &proposal, &skill, footer,
    );
    draw_panel(&mut p1, M, 330.0, 347.0, 137.0, "Implemented foundation",
        "<b>forge-agent</b> selects named nodes and permitted project aliases. Its mTLS gateway invokes the shared bridge and returns a typed structural <b>ProjectReport</b>.<br/><br/>Localhost two-process evidence is not a production deployment.", TEAL, TEAL_PALE);
    draw_panel(&mut p1, 409.0, 330.0, 347.0, 137.0, "Proposed UI addition",
        "<b>Rust WASM</b> owns intent, request state and rendering decisions. A native UI host keeps agent credentials off the browser and projects reports into a portable <b>ReportView</b>.<br/><br/>No browser UI or browser identity setup exists yet.", AMBER, AMBER_PALE);
    p1.draw_text(
        M,
        305.0,
        "First experience to build",
        PdfFont::HelveticaBold,
        12.2,
        INK,
    );
    for (i, (st, body)) in [
        ("SELECT", "Allowed node and project"),
        ("INSPECT", "One bounded request"),
        ("EXPLORE", "Tree and Rust declarations"),
        ("UNDERSTAND", "Completeness and failures"),
    ]
    .iter()
    .enumerate()
    {
        let x = M + i as f64 * 183.0;
        p1.fill_round_rect(x, 222.0, 171.0, 63.0, 5.0, BG);
        p1.draw_text(x + 11.0, 264.0, st, PdfFont::HelveticaBold, 8.4, TEAL);
        p1.draw_paragraph(body, x + 11.0, 252.0, 149.0, 9.1, 12.6, INK, false);
    }
    draw_note(&mut p1, "Use the references as a guide", "Mission Control informs the prepare, worker fetch, response acceptance and render loop. Reuse the ownership pattern, not private source code.", M, 192.0);
    draw_note(
        &mut p1,
        "Keep the first UI honest",
        "Show a structural report, not a source editor, semantic compiler or live filesystem.",
        410.0,
        192.0,
    );
    draw_evidence(
        &mut p1,
        &[
            (
                "Implemented agent",
                src("src/rust/authoring/forge-agent/README.md"),
            ),
            (
                "Current report model",
                src("src/rust/forge-ide/src/model.rs"),
            ),
            ("Full UI proposal", proposal.clone()),
        ],
        72.0,
        24.0,
    );
    doc.add_page(p1);

    // Pages 2..7: Diagram pages
    let pages_spec = [
        (2, "layout", "Add UI packages without reversing dependencies",
         "Separate portable UI policy, the browser boundary and the native host. Existing agent, capability and core contracts stay independently usable.",
         UI_DIAGRAMS[0],
         ("Do not import the native capability into WASM", "forge-ide inspects trusted projects with native filesystem and parser dependencies. The host validates ProjectReport and maps it to a bounded portable ReportView."),
         ("Preserve one command front door", "Static assets use GET. Commands share POST /forge/v1/dispatch. A bounded native owner runs the synchronous remote task.")),
        (3, "build", "Keep build outputs separate from live state",
         "Generate the stable HTML CSS and JavaScript shell once per build. Compile Rust UI logic to WASM. At runtime, load those assets and update selected DOM regions.",
         UI_DIAGRAMS[1],
         ("Reference tools are not interchangeable", "Standalone UI references have separate static website and raw-ABI WASM paths."),
         ("Choose a small generation contract", "Validate schema and template compatibility; keep generated files separate from handwritten state and effect logic.")),
        (4, "request", "Route asynchronous effects through typed boundaries",
         "One worker owns the Rust WASM model and fetch. It executes typed effects and lets Rust accept replies before publishing views.",
         UI_DIAGRAMS[2],
         ("Host admission is not agent admission", "Host checks session, Host/Origin, CSRF and allowed selection. Its shared bridge invokes RemoteInspectTask with configured endpoint and budget."),
         ("The agent checks authority again", "Agent checks mTLS subject, operation and project; its shared bridge guards inspection.")),
        (5, "state", "Make stale responses unable to replace current state",
         "Treat selected node and project, the active request and accepted report as explicit Rust state. A response must match the session epoch, request ID and selection generation.",
         UI_DIAGRAMS[3],
         ("A successful request can yield a partial report", "Distinguish loading, ready, incomplete, denied, unavailable and invalid response. Preserve complete=false and diagnostics."),
         ("Cancellation is a UI decision first", "A new selection invalidates old work and its visible context. Abort fetch where possible, and ignore late replies regardless.")),
        (6, "ownership", "Make state and resource ownership explicit",
         "The worker owns the WASM instance, Rust view model and fetch. The small main-thread adapter applies DOM updates.",
         UI_DIAGRAMS[4],
         ("Mount and dispose deliberately", "Mount once, attach delegated listeners and start bounded worker activity. On unmount, invalidate generation and release handles."),
         ("A raw ABI needs a tested ownership contract", "Version messages; copy bounded buffers before async use; refresh views after WASM memory growth.")),
        (7, "security", "Keep browser trust separate from agent trust",
         "Recommend a same origin host bound to explicit loopback addresses for a trusted single-user first slice. mTLS keys never enter the browser.",
         UI_DIAGRAMS[5],
         ("The host must not be an unrestricted proxy", "Allowlist session, operation, node and project before forwarding. Use a narrowly scoped service identity."),
         ("Browser protections remain mandatory", "Require session authentication, expected Host/Origin and CSRF checks, secure cookie policy and strict CSP.")),
    ];

    for (num, key, title, intro, diag, (n1t, n1b), (n2t, n2b)) in pages_spec {
        let mut p = base_page(
            num, 8, key, title, intro, kicker, stamp, &nav, &proposal, &skill, footer,
        );
        draw_diagram_box(&mut p, diag);
        draw_note(&mut p, n1t, n1b, M, 150.0);
        draw_note(&mut p, n2t, n2b, 410.0, 150.0);
        doc.add_page(p);
    }

    // Page 8: Plan
    let mut p8 = base_page(
        8, 8, "plan", "Ship a narrow browser inspection slice",
        "Build the smallest useful path from an allowed project selection to a validated structural report. Each stage needs tests for rejection, stale data and cleanup.",
        kicker, stamp, &nav, &proposal, &skill, footer,
    );
    for (i, (n, title, detail, col, fill)) in [
        (
            "01",
            "Pure state and view",
            "Portable model and fixture tests",
            TEAL,
            TEAL_PALE,
        ),
        (
            "02",
            "Generated shell",
            "Stable mounts and ABI smoke test",
            TEAL,
            TEAL_PALE,
        ),
        (
            "03",
            "Scoped native host",
            "Session policy and agent adapter",
            BLUE,
            BLUE_PALE,
        ),
        (
            "04",
            "Browser integration",
            "Real interaction and failure tests",
            BLUE,
            BLUE_PALE,
        ),
    ]
    .iter()
    .enumerate()
    {
        let x = M + i as f64 * 183.0;
        p8.fill_round_rect(x, 376.0, 171.0, 97.0, 7.0, *fill);
        p8.draw_text(x + 12.0, 451.0, n, PdfFont::HelveticaBold, 13.0, *col);
        p8.draw_paragraph(title, x + 12.0, 439.0, 147.0, 10.7, 13.2, *col, true);
        p8.draw_paragraph(detail, x + 12.0, 406.0, 147.0, 8.5, 11.2, *col, false);
    }
    p8.draw_text(
        M,
        349.0,
        "Acceptance evidence required",
        PdfFont::HelveticaBold,
        12.5,
        INK,
    );
    let rows = [
        ("Portable boundary", "WASM builds without native filesystem TLS or parser crates; default core profiles stay unchanged."),
        ("Generator and ABI", "Deterministic outputs, version mismatch refusal, balanced buffer release and mount cleanup."),
        ("State and rendering", "Out-of-order and duplicate replies, selection changes, partial reports, escaping and bounded DOM work."),
        ("Authority and transport", "Unauthenticated or cross-origin request, denied node/project, forged identity, wrong peer and oversized reply."),
        ("User experience", "Keyboard tree navigation, visible focus, accessible status, empty/error states and slow network behavior."),
        ("End to end", "Real localhost browser / host / agent flow with ephemeral identities; late replies never repaint."),
    ];
    let mut y = 326.0;
    for (i, (left, right)) in rows.iter().enumerate() {
        p8.fill_rect(
            M,
            y - 33.0,
            W - 2.0 * M,
            33.0,
            if i % 2 == 0 { BG } else { Rgb::WHITE },
        );
        p8.draw_paragraph(left, M + 10.0, y - 8.0, 161.0, 9.1, 11.8, INK, true);
        p8.draw_paragraph(right, M + 184.0, y - 8.0, 524.0, 9.0, 11.8, INK, false);
        y -= 33.0;
    }
    draw_evidence(
        &mut p8,
        &[("Full proposal and decision gates", proposal)],
        70.0,
        24.0,
    );
    doc.add_page(p8);

    doc
}
