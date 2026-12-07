# forge-doc-tools — reorganization done

Pure reorganization of `src/rust/forge-doc-tools` following
`docs/architecture/forge-postgres-module-blueprint.md`: `lib.rs`/`mod.rs`
reference-only (module declarations + `pub use` re-exports), files grouped
by layer/responsibility, tests beside the layers they prove. No behavior
changes, no logic edits, no new dependencies. Not build-verified in the
final round (`cargo` not run, per session instruction).

## Steps 1–3 outcome (survey of `src/rust/forge-doc-tools/src`)

Largest files on disk after the splits (lines):

| File | Lines |
|---|---|
| `src/mermaid/render.rs` | 263 |
| `src/bin/forge-doc-tools.rs` | 262 |
| `src/boot/registration.rs` | 258 |
| `src/proposals/forge_ide_ui.rs` | 223 |
| `src/mermaid/svg.rs` | 194 |
| `src/boot/tests.rs` | 193 |

No file in `src/` exceeds ~400 lines, so no further split was due.
Every former large file is now a module directory (or `foo.rs` facade
plus `foo/` directory) with a reference-only root preserving all
existing public paths through `src/lib.rs` re-exports.

## Final layout

```text
src/rust/forge-doc-tools/
  Cargo.toml                     # forge-doc-tools, bin forge-doc-tools, test bdd_boot
  tests/bdd_boot.rs              # 109 lines, crate-root integration test
  src/
    lib.rs                       # 39 lines, facade only: 9 pub mod + pub use flattening
    assembly.rs                  # 183 lines, DocToolsConfig/Service/Factory, register_doc_tools*
    captures.rs                  # 183 lines, CAPTURE_FILES, export_captures, parse_png_dimensions
    captures_test.rs             # 11 lines, #[path] tests for captures
    ports.rs                     # 137 lines, DocError, DocFs*/DocProc* ports, SystemDocFs
    process.rs                   # 100 lines, FacadeDocProcess, SystemDocProcess
    process_test.rs              # 24 lines, #[path] tests for process
    mermaid_test.rs              # 22 lines, #[path] tests for mermaid::svg
    pdf_test.rs                  # 11 lines, #[path] tests for pdf::svg
    bin/forge-doc-tools.rs       # 262 lines, thin CLI (argv + exit codes only)
    boot/
      mod.rs                     # 17 lines, reference-only
      registration.rs            # 258 lines, register/register_with/register_with_facade, factories
      memory.rs                  # 152 lines, boot::memory in-memory doubles (test-gated)
      tests.rs                   # 193 lines, #[cfg(test)] boot tests beside boot layer
    mermaid/
      mod.rs                     # 16 lines, reference-only
      hash.rs                    # 13 lines, sha256_hex
      render.rs                  # 263 lines, render_mermaid
      sources.rs                 # 54 lines, EXPECTED_RENDERER, MERMAID_SOURCES
      svg.rs                     # 194 lines, validate_svg_bytes
      types.rs                   # 62 lines, render options/manifest/report types
    pdf.rs                       # 14 lines, reference-only facade for pdf/
    pdf/
      document.rs                # 177 lines, PdfDocument
      page.rs                    # 190 lines, PdfPage
      svg.rs                     # 63 lines, inkscape_compatible_svg
      text.rs                    # 46 lines, approx_width, pdf_escape_string
      types.rs                   # 60 lines, PdfFont, PdfLink, PdfMetadata, Rgb
    proposals.rs                 # 13 lines, reference-only facade for proposals/
    proposals/
      build.rs                   # 118 lines, build_proposal_pdf
      forge_ide_ui.rs            # 223 lines, build_forge_ide_ui_doc
      kind.rs                    # 64 lines, ProposalKind, ProposalPdfReport
      layout.rs                  # 135 lines, shared page layout helpers/palette
      remote_ide.rs              # 162 lines, build_remote_ide_doc
    wireframes/
      mod.rs                     # 128 lines, palette constants, WireframeRecord, build_wireframes
      desktop_ready_view.rs      # 11 lines, reference-only facade for Sheet A groups
      desktop_ready_view/
        footer.rs                # 95 lines
        header.rs                # 40 lines
        outline.rs               # 94 lines
        overview.rs              # 186 lines
        problems.rs              # 71 lines
        ready.rs                 # 23 lines, desktop_ready assembly
      other_views.rs             # 8 lines, reference-only facade
      other_views/
        desktop_partial.rs       # 29 lines, desktop_partial assembly (Sheet B)
        desktop_partial/
          footer.rs              # 76 lines
          header.rs              # 40 lines
          outline.rs             # 37 lines
          overview.rs            # 108 lines
          problems.rs            # 170 lines
        narrow_unavailable/
          mod.rs                 # 10 lines, reference-only
          footer.rs              # 55 lines
          header.rs              # 55 lines
          panel.rs               # 82 lines
          problems.rs            # 56 lines
          states.rs              # 62 lines
          view.rs                # 24 lines, narrow_unavailable assembly (Sheet C)
      sheet/
        mod.rs                   # 14 lines, reference-only
        canvas.rs                # 8 lines, reference-only facade for canvas/
        canvas/
          core.rs                # 60 lines, Sheet state/lifecycle
          labels.rs              # 88 lines, Sheet text rendering
          shapes.rs              # 92 lines, Sheet primitive shapes
          widgets.rs             # 120 lines, Sheet composite controls
        chrome.rs                # 165 lines, heading/toolbar/pane_header/splitter
        explorer.rs              # 157 lines, explorer pane, DECL table
        text.rs                  # 47 lines, estimate_text_width, fmt_num, xml_escape
```

## Public surface (unchanged, via `src/lib.rs`)

`register_doc_tools`, `register_doc_tools_with`, `DocToolsConfig`,
`DocToolsFactories`, `DocToolsFactory`, `GenericDocToolsFactories`,
`DOC_TOOLS_BINDING`, `DOC_TOOLS_GROUP`; `export_captures`,
`parse_png_dimensions`, `CaptureExportReport`, `CaptureRecord`,
`CAPTURE_FILES`, `MAX_CAPTURE_BYTES`, `MIN_CAPTURE_BYTES`;
`render_mermaid`, `sha256_hex`, `validate_svg_bytes`,
`MermaidDiagramRecord`, `MermaidManifest`, `MermaidRenderOptions`,
`MermaidRenderReport`, `EXPECTED_RENDERER`, `MERMAID_SOURCES`;
`inkscape_compatible_svg`, `PdfDocument`, `PdfFont`, `PdfLink`,
`PdfMetadata`, `PdfPage`, `Rgb`; `DocError`, `DocFsRequest`,
`DocFsResponse`, `DocProcRequest`, `DocProcResponse`, `SystemDocFs`;
`FacadeDocProcess`, `SystemDocProcess`; `build_forge_ide_ui_doc`,
`build_proposal_pdf`, `build_remote_ide_doc`, `ProposalKind`,
`ProposalPdfReport`; `build_wireframes`, `desktop_partial`,
`desktop_ready`, `estimate_text_width`, `narrow_unavailable`, `Sheet`,
`WireframeRecord`.

## Notes

- Tests live beside the layers they prove: `boot/tests.rs`,
  `captures_test.rs`, `process_test.rs`, `mermaid_test.rs`,
  `pdf_test.rs` (wired by `#[cfg(test)] #[path]`), plus crate-root
  `tests/bdd_boot.rs`.
- Known non-reference-only module root, recorded as-is:
  `wireframes/mod.rs` still owns the palette constants,
  `WireframeRecord`, and `build_wireframes` alongside its module
  declarations and re-exports. No step in this sequence split it,
  as it is 128 lines (below the ~400-line split threshold).
