Feature: Documentation tools validate Mermaid SVGs and export QA captures safely

  Scenario: Registrar rejects empty configuration before any I/O
    Given the doc tools registrar can validate startup settings
    When an empty mermaid renderer name is registered
    Then startup staging fails and no port executes

  Scenario: Mermaid rendering refuses an unpinned renderer version
    Given the doc tools runner can inspect the mermaid renderer version
    When rendering runs with a renderer reporting "mmdr 0.2.0"
    Then rendering fails with a version mismatch error

  Scenario: Mermaid rendering rejects unsafe SVG output before writing
    Given the doc tools runner can validate generated SVG markup
    When the renderer emits an SVG containing a script element
    Then rendering fails and tracked SVG images stay untouched

  Scenario: Capture export copies verified PNGs and writes SHA-256 provenance
    Given the doc tools runner can export passed QA fixture captures
    When a passed unchanged-source QA run is exported
    Then all ten PNG assets and the provenance manifest are written

  Scenario: Capture export rejects a failed or symlinked fixture
    Given the doc tools runner can enforce QA pass status before export
    When an export is attempted for a failed QA run
    Then export is rejected and no destination PNG is written
