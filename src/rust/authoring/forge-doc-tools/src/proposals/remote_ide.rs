//! Remote Forge IDE Proposal PDF builder (6 pages).

use super::kind::REMOTE_DIAGRAMS;
use super::layout::{
    base_page, draw_diagram_box, draw_evidence, draw_note, AMBER, AMBER_PALE, BG, BLUE, BLUE_PALE,
    GH, INK, M, TEAL, TEAL_PALE, W,
};
use crate::pdf::{PdfDocument, PdfFont, PdfMetadata, Rgb};

/// Build the 6-page Remote Forge IDE Proposal PDF document.
pub fn build_remote_ide_doc() -> PdfDocument {
    let base = "a11d327a3fd1aadec232a47f1c7cc8d086a7ef0f";
    let proposal = format!("{GH}/blob/main/docs/proposals/remote-ide.md");
    let skill = format!("{GH}/blob/{base}/.agents/skills/design-forge-front-door/SKILL.md");
    let nav = [
        ("Context", "context"),
        ("Components", "components"),
        ("Contracts", "contracts"),
        ("Request", "request"),
        ("Bootstrap", "bootstrap"),
        ("Plan", "plan"),
    ];
    let kicker = "HOMELAB  /  FORGE ARCHITECTURE";
    let stamp = "PROPOSAL  /  02 NOV 2026";
    let footer = "Verified baseline a11d327  |  Proposed contracts are not shipped APIs";

    let mut doc = PdfDocument::new(PdfMetadata {
        title: "Remote Forge IDE proposal".into(),
        author: "Homelab architecture".into(),
        subject: "Read only node agent and remote project inspection architecture".into(),
        keywords: "Forge, homelab, UML, architecture, proposed remote IDE".into(),
        creator: "Homelab visual proposal builder".into(),
        creation_date: "D:20261102000000Z".into(),
        mod_date: "D:20261102000000Z".into(),
    });

    let pages_spec = [
        (1, "context", "Remote Forge IDE proposal",
         "Next milestone: run a configured node agent and reuse local project inspection remotely. Keep one front door and typed contracts.",
         REMOTE_DIAGRAMS[0],
         ("What exists today", "A local IDE inspector and an authenticated loopback node.info proof. The current terminal, jobs and project inspection remain local."),
         ("What this milestone adds", "Named nodes, an agent lifecycle and an allowlisted project alias. The agent returns a typed report; the caller renders YAML.")),
        (2, "components", "Keep capabilities behind one front door",
         "Thin adapters project input into a canonical envelope. The proposed agent app owns client and server composition.",
         REMOTE_DIAGRAMS[1],
         ("Endpoint is not task routing", "A configured node name selects the network endpoint and expected identity. Canonical Header destination and version select a registered operation."),
         ("Retain the existing capability", "Reuse forge-ide model, task, filesystem and syntax modules for trusted projects. Transport and YAML stay at the edges.")),
        (3, "contracts", "Keep contracts independent of transport",
         "UML style names summarize responsibilities rather than reproduce Rust signatures. Generic execution and I/O contracts already exist.",
         REMOTE_DIAGRAMS[2],
         ("Actual contracts", "Task owns Input, Output and Error; IoClient owns Request, Response and Error. Factories construct; providers control acquisition and leases."),
         ("Proposed composition boundary", "A proposed remote inspection client carries a typed request and report. The current Destination is node-only.")),
        (4, "request", "Admit identity before inspecting a project",
         "Keep POST /forge/v1/dispatch and header selected routing. Verified TLS identity is not an HTTP claim.",
         REMOTE_DIAGRAMS[3],
         ("Reject before capability work", "Check target, version, typed payload, expiry and policy. Resolve a permitted project alias to a configured root."),
         ("Validate the return path", "Bound the report and check responder and correlation metadata. Do not silently retry or claim cancellation.")),
        (5, "bootstrap", "Compose once before serving requests",
         "Preserve the typed registrar and factory phases. The proposed agent owns explicit startup, readiness, request serving and shutdown.",
         REMOTE_DIAGRAMS[4],
         ("Configuration before effects", "Stage one proposed batch group for runtime project aliases. Reject conflicts, freeze, then invoke factories."),
         ("Production setup is deliberate", "Host certificates, peer mappings, project roots and access policy need explicit setup.")),
    ];

    for (num, key, title, intro, diag, (n1t, n1b), (n2t, n2b)) in pages_spec {
        let mut p = base_page(
            num, 6, key, title, intro, kicker, stamp, &nav, &proposal, &skill, footer,
        );
        draw_diagram_box(&mut p, diag);
        draw_note(&mut p, n1t, n1b, M, 150.0);
        draw_note(&mut p, n2t, n2b, 410.0, 150.0);
        doc.add_page(p);
    }

    // Page 6: Plan
    let mut p6 = base_page(
        6, 6, "plan", "Ship a read only milestone first",
        "Finish a small remote observation path before adding jobs or mutations. Every stage needs evidence of its failure behavior.",
        kicker, stamp, &nav, &proposal, &skill, footer,
    );
    let gap = 12.0;
    let cw = (W - 2.0 * M - gap * 3.0) / 4.0;
    for (i, (n, title, detail, col, fill)) in [
        (
            "01",
            "Agent lifecycle",
            "Config, readiness and shutdown",
            TEAL,
            TEAL_PALE,
        ),
        (
            "02",
            "Remote inspection",
            "Named node and permitted project",
            TEAL,
            TEAL_PALE,
        ),
        (
            "03",
            "Bounded remote jobs",
            "Status, ownership and cancellation",
            BLUE,
            BLUE_PALE,
        ),
        (
            "04",
            "Mutations later",
            "Explicit contracts and authorization",
            AMBER,
            AMBER_PALE,
        ),
    ]
    .iter()
    .enumerate()
    {
        let x = M + i as f64 * (cw + gap);
        p6.fill_round_rect(x, 376.0, cw, 97.0, 7.0, *fill);
        p6.draw_text(x + 12.0, 451.0, n, PdfFont::HelveticaBold, 13.0, *col);
        p6.draw_paragraph(title, x + 12.0, 439.0, cw - 24.0, 10.7, 13.2, *col, true);
        p6.draw_paragraph(detail, x + 12.0, 407.0, cw - 24.0, 8.5, 11.2, *col, false);
    }
    p6.draw_text(
        M,
        325.0,
        "Acceptance evidence required before calling it done",
        PdfFont::HelveticaBold,
        12.5,
        INK,
    );
    let rows = [
        ("Identity and access", "Wrong peer, wrong target and denied project fail before inspection."),
        ("Network and protocol", "Unreachable node, malformed input, unknown route and incompatible version fail clearly."),
        ("Bounded work and output", "Entry, file, parser and response limits remain explicit; oversized output is rejected."),
        ("Timeout and lifecycle", "Prove start and shutdown behavior; report execution uncertainty after a lost reply."),
        ("Typed result and features", "Preserve report completeness; render YAML only at the edge; omit unselected transport dependencies."),
    ];
    let mut y = 303.0;
    for (i, (left, right)) in rows.iter().enumerate() {
        p6.fill_rect(
            M,
            y - 36.0,
            W - 2.0 * M,
            36.0,
            if i % 2 == 0 { BG } else { Rgb::WHITE },
        );
        p6.draw_paragraph(left, M + 10.0, y - 9.0, 161.0, 9.1, 11.8, INK, true);
        p6.draw_paragraph(right, M + 184.0, y - 8.0, 524.0, 9.2, 12.3, INK, false);
        y -= 36.0;
    }
    draw_evidence(
        &mut p6,
        &[
            ("Read the full proposal", proposal),
            ("Open the design skill", skill),
        ],
        64.0,
        18.0,
    );
    doc.add_page(p6);

    doc
}
