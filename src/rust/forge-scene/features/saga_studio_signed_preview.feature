# Wave 1C saga 3: declarative Studio build and signed preview over memory doubles.
# Specification only — no step bindings yet. A future binding assembles Studio
# from boot memory doubles; no handwritten JavaScript or disk build runs.

Feature: A declarative Studio build publishes a signed preview without handwritten JavaScript
  An author declares a Studio build in typed declarations, the build completes
  over boot memory store and artifact doubles, and its preview opens only
  under a signed, expiring link with no handwritten JavaScript.

  Scenario: A declared build completes from typed declarations alone
    Given Studio can build a project from its typed declaration without handwritten JavaScript
    And the memory store double may hold the declared build while it runs
    When an author submits the declared build to Studio
    Then the build reaches its completed state in the memory store
    And the produced preview bundle holds generated assets with no handwritten script file
    And the build record shows the declared project name and completed outcome

  Scenario: A completed build opens under a signed preview link
    Given the artifact double can hold the completed preview bytes in memory
    And the preview signer can sign the preview digest with an expiry
    When a viewer requests a preview for the completed build
    Then Studio issues a signed preview link bound to the preview digest
    And the preview opens with bytes matching the completed build digest
    And the issued link shows its expiry beside the preview

  Scenario: An altered or expired preview link is refused without preview bytes
    Given the preview verifier can reject a link whose digest or expiry disagrees
    And the artifact double can withhold preview bytes until a link verifies
    When a viewer presents a signed link with an altered digest or a past expiry
    Then the viewer sees a refusal for the presented link
    And the artifact double releases no preview bytes for the refused link
    And the completed build stays available under a fresh signed link

  Scenario: The full build and preview workflow stays in boot memory
    Given Studio needs only boot memory store and artifact doubles for a full workflow
    And the doubles may count every disk and network call attempted during the workflow
    When an author builds the declared project and a viewer opens its signed preview
    Then the workflow completes with the preview visible to the viewer
    And the disk and network call count stays at zero for the whole workflow
