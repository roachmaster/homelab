# Documentation cleanup manifest

This file records every deletion and relocation from the documentation cleanup.
It is the only place that intentionally names removed paths.

## Deleted

| Path | Reason |
| --- | --- |
| `docs/architecture/jenkins-events.md` | Describes the Python Jenkins event modules (`jenkins_events.py`, `jenkins_store.py`, `jenkins_consumer.py`, and the rest) under `deploy/mission-control/agent-runner/`. Those modules are gone. The Jenkins service is masked and replaced by the native CI service (`forge-ci-service`). Remaining `ci.jenkins.*` destinations live in the Rust `forge-ci-common` crate. |
| `docs/architecture/muse-email-transport.md` | Describes `muse_email.py` and `muse_email_tool.py`, which are not in the tree, with no Rust replacement. The IDE README states this transport is not the current integration; Mail was replaced by Agents. The live Muse path is the database provider. |
| `docs/architecture/proposals/forge-ide-ui-pdf.md` | Rebuild guide for `build_forge_ide_ui_pdf.py`, which is not in the repo. PDF generation now lives in `forge-doc-tools`. The historical PDF `forge-ide-ui.pdf` is kept. |
| `docs/architecture/proposals/remote-ide-pdf.md` | Rebuild guide for `build_remote_ide_pdf.py`, which is not in the repo. PDF generation now lives in `forge-doc-tools`. The historical PDF `remote-ide-proposal.pdf` is kept. |

Files that were only doubtful — including the Rust Jenkins client reference, the CI pipeline, archived Muse intake notes, repository reviews, and point-in-time reports — were kept and moved rather than deleted.

## Moved

| From | To | Why |
| --- | --- | --- |
| `docs/architecture/proposals/` | `docs/proposals/` | Proposals are their own section of the documentation home, not a third level under architecture. |
| `docs/architecture/diagrams/` | `docs/diagrams/` | Diagrams (C4/DOT and the Mermaid gallery) are their own section so a reader reaches them from the index in one hop. |
| `docs/reviews/forge/` | `docs/reviews/` | The extra `forge/` directory made reviews one level deeper than the other sections. The review pages now sit directly in `docs/reviews/`. |
| `mission-control-sagas/` | `docs/diagrams/mission-control-sagas/` | These are Mermaid saga diagrams, so they belong with the other diagrams. They are documentation, not runtime data. |
| `resubmission-queue/` | `deploy/mission-control/preserved-task-queue/` | YAML task definitions collected before a database reset. This is data, not the documentation facade. It is not merged into `deploy/mission-control/resubmission-queue/`: those flat copies differ in content. The structured features/defects/backlogs/archive tree and its README stay intact under the new name. |

`docs/architecture/templates/` stays under architecture. It is the module starter scaffold, linked from the architecture catalog.

Root entry files `README.md`, `AGENTS.md`, `GEMINI.md`, `AGENT_WORK.md`, and `AGENT_WORK_HISTORY.md` stay at the repository root. `.agents/` skills were not reorganized. Six skill files only had links retargeted onto the paths above so those links still resolve.

## Follow-up: root `deploy/` and `tools/`

The repository root is for entry files. Operational trees move under `src/resources/`.

### Moved

| From | To | Why |
| --- | --- | --- |
| `deploy/` | `src/resources/deploy/` | Kubernetes charts, environment values, and mission-control material are operational assets, not a root entry and not a language source set. The internal layout (`k8s/`, `mission-control/`, including the preserved task queue) stays intact. |
| `tools/design-forge/design/` | `src/resources/tools/design-forge/design/` | JSON design cards the `forge-design-forge` CLI loads. They are an operational store, not documentation. |
| `tools/design-forge/stores/` | `src/resources/tools/design-forge/stores/` | Additional design stores (`forge-postgres`, `forge-work`) for the same CLI. |
| `tools/design-forge/README.md` | `docs/design/design-forge.md` | The prototype write-up is documentation, so it belongs in the design section of this facade. `tools/` had no other entries. |

`src/rust/forge-ide-web-host/deploy/` is the host's own deployment note and stays there.

`AGENT_WORK.md` stays byte-identical, so it still names the pre-move chart paths. Those citations are the frozen operator log, not live paths.
