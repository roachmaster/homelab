//! Shared proposal PDF page layout helpers and palette.

use crate::pdf::{approx_width, PdfFont, PdfPage, Rgb};

pub(super) const W: f64 = 792.0;
pub(super) const H: f64 = 612.0;
pub(super) const M: f64 = 36.0;

pub(super) const INK: Rgb = Rgb::from_hex(0x122331);
pub(super) const MUTED: Rgb = Rgb::from_hex(0x526573);
const LINE: Rgb = Rgb::from_hex(0xD5E1E6);
pub(super) const BG: Rgb = Rgb::from_hex(0xF4F8FA);
pub(super) const TEAL: Rgb = Rgb::from_hex(0x176C68);
pub(super) const TEAL_PALE: Rgb = Rgb::from_hex(0xE9F6F2);
pub(super) const BLUE: Rgb = Rgb::from_hex(0x2B5C8A);
pub(super) const BLUE_PALE: Rgb = Rgb::from_hex(0xEEF4FB);
pub(super) const AMBER: Rgb = Rgb::from_hex(0x916221);
pub(super) const AMBER_PALE: Rgb = Rgb::from_hex(0xFFF5E4);

pub(super) const GH: &str = "https://github.com/roachmaster/homelab";
const GALLERY: &str =
    "https://github.com/roachmaster/homelab/tree/main/docs/diagrams/mermaid";

#[allow(clippy::too_many_arguments)]
pub(super) fn base_page(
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

pub(super) fn draw_note(p: &mut PdfPage, title: &str, text: &str, x: f64, top: f64) {
    p.draw_text(x, top, title, PdfFont::HelveticaBold, 9.4, TEAL);
    p.draw_paragraph(text, x, top - 10.0, 340.0, 9.1, 12.5, INK, false);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_panel(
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

pub(super) fn draw_diagram_box(p: &mut PdfPage, diagram_name: &str) {
    let url =
        format!("{GH}/blob/main/docs/diagrams/mermaid/images/{diagram_name}.svg");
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

pub(super) fn draw_evidence(p: &mut PdfPage, items: &[(&str, String)], y: f64, gap: f64) {
    let mut x = M;
    for (title, url) in items {
        let tw = p.draw_link_uri(title, url, x, y, 7.7, BLUE);
        x += tw + gap;
    }
}
