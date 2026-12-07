Feature: Forge documentation wireframe SVGs and proposal PDF generation

  Scenario: Wireframe builder generates three deterministic SVG sheets and invokes Inkscape PNG previews
    Given a caller can invoke wireframe generation over in-memory filesystem and Inkscape ports
    When the caller builds the three Forge IDE workbench wireframe sheets
    Then all three SVG documents and PNG digests are produced with bounded text counts

  Scenario: Proposal PDF builder emits deterministic Forge IDE UI and Remote IDE PDFs
    Given a caller can supply canonical Mermaid SVGs with CSS rgba paint attributes
    When the caller builds both the Forge IDE UI report and Remote IDE proposal PDFs
    Then valid PDF 1.4 documents are written with the expected page counts and normalized SVG colors

  Scenario: Proposal PDF builder fails closed when a canonical Mermaid SVG is missing
    Given a caller can supply a repository missing a required Mermaid diagram SVG
    When the caller attempts to build the Remote IDE proposal PDF
    Then the builder refuses with a missing canonical SVG error
