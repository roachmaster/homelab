//! Architecture proposal PDF builders (port of `build_forge_ide_ui_pdf.py` and
//! `build_remote_ide_pdf.py` sharing unified PDF 1.4 layout helpers and SVG verification).

use crate::mermaid::sha256_hex;
use crate::pdf::{
    approx_width, inkscape_compatible_svg, PdfDocument, PdfFont, PdfMetadata, PdfPage, Rgb,
};
use crate::ports::{DocError, DocFsRequest, DocFsResponse, DocProcRequest, DocProcResponse};
use forge_core::io_client::IoClient;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const W: f64 = 792.0;
const H: f64 = 612.0;
const M: f64 = 36.0;

const INK: Rgb = Rgb::from_hex(0x122331);
const MUTED: Rgb = Rgb::from_hex(0x526573);
const LINE: Rgb = Rgb::from_hex(0xD5E1E6);
const BG: Rgb = Rgb::from_hex(0xF4F8FA);
const TEAL: Rgb = Rgb::from_hex(0x176C68);
const TEAL_PALE: Rgb = Rgb::from_hex(0xE9F6F2);
const BLUE: Rgb = Rgb::from_hex(0x2B5C8A);
const BLUE_PALE: Rgb = Rgb::from_hex(0xEEF4FB);
const AMBER: Rgb = Rgb::from_hex(0x916221);
const AMBER_PALE: Rgb = Rgb::from_hex(0xFFF5E4);

const GH: &str = "https://github.com/roachmaster/homelab";
const GALLERY: &str =
    "https://github.com/roachmaster/homelab/tree/main/docs/architecture/diagrams/mermaid";

const UI_DIAGRAMS: &[&str] = &[
    "m19-ui-layout",
    "m20-ui-build-runtime",
    "m21-ui-request",
    "m22-ui-state",
    "m24-ui-contracts",
    "m23-ui-trust",
];

const REMOTE_DIAGRAMS: &[&str] = &[
    "m13-remote-ide-context",
    "m14-remote-ide-components",
    "m15-remote-ide-contracts",
    "m16-remote-ide-request",
    "m17-remote-ide-bootstrap",
];

/// Selects which architecture proposal PDF to build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProposalKind {
    ForgeIdeUi,
    RemoteIde,
}

impl ProposalKind {
    pub fn from_name(name: &str) -> Result<Self, DocError> {
        match name {
            "forge-ide-ui" => Ok(Self::ForgeIdeUi),
            "remote-ide" => Ok(Self::RemoteIde),
            other => Err(DocError::Config(format!(
                "unknown proposal kind {other:?} (expected forge-ide-ui or remote-ide)"
            ))),
        }
    }

    pub fn diagrams(self) -> &'static [&'static str] {
        match self {
            Self::ForgeIdeUi => UI_DIAGRAMS,
            Self::RemoteIde => REMOTE_DIAGRAMS,
        }
    }

    pub fn default_filename(self) -> &'static str {
        match self {
            Self::ForgeIdeUi => "forge-ide-ui.pdf",
            Self::RemoteIde => "remote-ide-proposal.pdf",
        }
    }
}

/// Summary returned after building a proposal PDF.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProposalPdfReport {
    pub proposal: String,
    pub output_path: String,
    pub pages: usize,
    pub diagrams_checked: usize,
    pub pdf_sha256: String,
}

#[allow(clippy::too_many_arguments)]
fn base_page(
    number: usize,
    total: usize,
    key: &str,
    title: &str,
    intro: &str,
    kicker: &str,
    stamp: &str,
    nav: &[(&str, &str)],
    proposal_url: &str,
    skill_url: &str,
    footer_note: &str,
) -> PdfPage {
    let mut p = PdfPage::new(key, title, W, H);
    p.fill_rect(0.0, 0.0, W, H, Rgb::WHITE);
    p.draw_text(M, 580.0, kicker, PdfFont::HelveticaBold, 8.3, MUTED);
    p.draw_right_text(W - M, 580.0, stamp, PdfFont::Helvetica, 8.3, MUTED);
    p.draw_text(M, 545.0, title, PdfFont::HelveticaBold, 23.0, INK);
    p.draw_paragraph(intro, M, 525.0, W - 2.0 * M, 10.3, 14.1, INK, false);
    p.fill_rect(M, 57.0, W - 2.0 * M, 0.6, LINE);
    let mut x = M;
    for &(name, dest) in nav {
        let active = dest == key;
        let font = if active {
            PdfFont::HelveticaBold
        } else {
            PdfFont::Helvetica
        };
        p.draw_text(x, 36.0, name, font, 8.1, if active { INK } else { MUTED });
        let tw = approx_width(name, font, 8.1);
        p.add_internal_link(dest, [x, 33.0, x + tw, 47.0]);
        x += tw + 18.0;
    }
    p.draw_right_text(
        W - M,
        36.0,
        &format!("{number} / {total}"),
        PdfFont::Helvetica,
        8.0,
        MUTED,
    );
    p.draw_link_uri("GitHub", GH, M, 15.0, 7.2, BLUE);
    p.draw_link_uri("Proposal", proposal_url, M + 45.0, 15.0, 7.2, BLUE);
    p.draw_link_uri("Diagram gallery", GALLERY, M + 96.0, 15.0, 7.2, BLUE);
    p.draw_link_uri("Front door skill", skill_url, M + 178.0, 15.0, 7.2, BLUE);
    p.draw_right_text(W - M, 15.0, footer_note, PdfFont::Helvetica, 7.1, MUTED);
    p
}

fn draw_note(p: &mut PdfPage, title: &str, text: &str, x: f64, top: f64) {
    p.draw_text(x, top, title, PdfFont::HelveticaBold, 9.4, TEAL);
    p.draw_paragraph(text, x, top - 10.0, 340.0, 9.1, 12.5, INK, false);
}

#[allow(clippy::too_many_arguments)]
fn draw_panel(
    p: &mut PdfPage,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    title: &str,
    body: &str,
    color: Rgb,
    fill: Rgb,
) {
    p.fill_round_rect(x, y, w, h, 7.0, fill);
    p.draw_paragraph(
        title,
        x + 14.0,
        y + h - 15.0,
        w - 28.0,
        11.2,
        14.0,
        color,
        true,
    );
    p.draw_paragraph(
        body,
        x + 14.0,
        y + h - 43.0,
        w - 28.0,
        9.3,
        13.1,
        INK,
        false,
    );
}

fn draw_diagram_box(p: &mut PdfPage, diagram_name: &str) {
    let url =
        format!("{GH}/blob/main/docs/architecture/diagrams/mermaid/images/{diagram_name}.svg");
    p.draw_link_uri("Open full size SVG", &url, W - M - 78.0, 480.0, 7.1, BLUE);
    p.fill_round_rect(M, 171.0, W - 2.0 * M, 304.0, 8.0, BG);
    p.draw_text(
        M + 16.0,
        320.0,
        &format!("Canonical vector diagram: {diagram_name}.svg"),
        PdfFont::Courier,
        9.5,
        MUTED,
    );
}

fn draw_evidence(p: &mut PdfPage, items: &[(&str, String)], y: f64, gap: f64) {
    let mut x = M;
    for (title, url) in items {
        let tw = p.draw_link_uri(title, url, x, y, 7.7, BLUE);
        x += tw + gap;
    }
}

/// Build the 8-page Forge IDE UI Architecture Report PDF document.
pub fn build_forge_ide_ui_doc() -> PdfDocument {
    let base = "175315b4fe1c993f15bb2ff52d824ee4cdaecc88";
    let proposal = format!("{GH}/blob/main/docs/architecture/proposals/forge-ide-ui.md");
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
            ("Implemented agent", src("src/rust/forge-agent/README.md")),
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

/// Build the 6-page Remote Forge IDE Proposal PDF document.
pub fn build_remote_ide_doc() -> PdfDocument {
    let base = "a11d327a3fd1aadec232a47f1c7cc8d086a7ef0f";
    let proposal = format!("{GH}/blob/main/docs/architecture/proposals/remote-ide.md");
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

/// Validate canonical Mermaid SVGs (normalizing `rgba(...)` via `inkscape_compatible_svg`),
/// optionally export diagram vector PDFs via Inkscape, and write the deterministic proposal PDF.
pub fn build_proposal_pdf<F, P>(
    fs: &F,
    proc: &P,
    repo_root: &Path,
    kind: ProposalKind,
    output_path: Option<&Path>,
    export_diagram_pdfs: bool,
) -> Result<ProposalPdfReport, DocError>
where
    F: IoClient<Request = DocFsRequest, Response = DocFsResponse, Error = DocError>,
    P: IoClient<Request = DocProcRequest, Response = DocProcResponse, Error = DocError>,
{
    let diagrams_dir = repo_root.join("docs/architecture/diagrams/mermaid/images");
    let temp = if export_diagram_pdfs {
        match fs.execute(DocFsRequest::CreateTempDir {
            prefix: "forge-proposal-pdf-".into(),
        })? {
            DocFsResponse::Path(p) => Some(p),
            _ => return Err(DocError::Io("unexpected CreateTempDir response".into())),
        }
    } else {
        None
    };

    let work_res = (|| -> Result<ProposalPdfReport, DocError> {
        for &name in kind.diagrams() {
            let src_svg = diagrams_dir.join(format!("{name}.svg"));
            if !matches!(
                fs.execute(DocFsRequest::IsFile(src_svg.clone()))?,
                DocFsResponse::Bool(true)
            ) {
                return Err(DocError::Validation(format!(
                    "Missing canonical SVG: {}",
                    src_svg.display()
                )));
            }
            let raw = match fs.execute(DocFsRequest::ReadBytes(src_svg))? {
                DocFsResponse::Bytes(b) => b,
                _ => return Err(DocError::Io("unexpected ReadBytes response".into())),
            };
            let text = std::str::from_utf8(&raw)
                .map_err(|_| DocError::Validation(format!("Invalid UTF-8 SVG: {name}.svg")))?;
            let normalized = inkscape_compatible_svg(text)?;

            if let Some(tmp_dir) = &temp {
                let compat_svg = tmp_dir.join(format!("{name}.svg"));
                let diag_pdf = tmp_dir.join(format!("{name}.pdf"));
                fs.execute(DocFsRequest::WriteBytes {
                    path: compat_svg.clone(),
                    bytes: normalized.into_bytes(),
                })?;
                let mut env = BTreeMap::new();
                env.insert("HOME".into(), tmp_dir.to_string_lossy().into_owned());
                let resp = proc.execute(DocProcRequest {
                    program: "inkscape".into(),
                    args: vec![
                        compat_svg.to_string_lossy().into_owned(),
                        "--export-type=pdf".into(),
                        format!("--export-filename={}", diag_pdf.display()),
                    ],
                    env_overrides: env,
                })?;
                if resp.exit_code != 0 {
                    return Err(DocError::Process(format!(
                        "inkscape PDF export failed for {name} (exit {}): {}",
                        resp.exit_code,
                        resp.stderr.trim()
                    )));
                }
            }
        }

        let doc = match kind {
            ProposalKind::ForgeIdeUi => build_forge_ide_ui_doc(),
            ProposalKind::RemoteIde => build_remote_ide_doc(),
        };
        let pdf_bytes = doc.to_bytes();
        let out: PathBuf = output_path.map(Path::to_path_buf).unwrap_or_else(|| {
            repo_root
                .join("docs/architecture/proposals")
                .join(kind.default_filename())
        });
        fs.execute(DocFsRequest::WriteBytes {
            path: out.clone(),
            bytes: pdf_bytes.clone(),
        })?;

        Ok(ProposalPdfReport {
            proposal: match kind {
                ProposalKind::ForgeIdeUi => "forge-ide-ui".into(),
                ProposalKind::RemoteIde => "remote-ide".into(),
            },
            output_path: out.to_string_lossy().into_owned(),
            pages: doc.pages.len(),
            diagrams_checked: kind.diagrams().len(),
            pdf_sha256: sha256_hex(&pdf_bytes),
        })
    })();

    if let Some(tmp_dir) = temp {
        let _ = fs.execute(DocFsRequest::RemoveDirAll(tmp_dir));
    }
    work_res
}
