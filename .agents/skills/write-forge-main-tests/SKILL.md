---
name: write-forge-main-tests
description: Design and write Homelab Forge main-branch system tests, including in-process service contract tests, versioned YAML schema validation, and cross-component BDD sagas. Use when verifying how separately tested components work together on main or preparing Stage 2 evidence.
---

# Write Forge Main Tests

Read [Forge Way](../forge-way/SKILL.md) and the [four-stage SDLC](../../../AGENTS.md#2-four-stage-sdlc). Start with the component behaviors already covered by [Feature to Main](../feature-to-main/SKILL.md). Choose a scenario whose outcome depends on agreement or coordination between components.

## Draw the test boundary

Each service-to-service scenario on `main` covers one directed edge with two real services. For a workflow with edges A → B, B → C, and C → D, write three independent scenarios. Start each at the upstream service's public input, exercise its real handoff to the immediate downstream service, and assert the downstream result or effect. Seed each scenario with the state or incoming event its upstream service would have received. Use recording or scripted ports for any calls beyond the pair.

- Trace the production path and identify the producer, consumer, typed metadata and payload, and observable result. For a contract test, enclose the producer's request builder and serializer, the outbound adapter, the handoff, and the consumer's input adapter and decoder. Use [Document Forge UML](../document-forge-uml/SKILL.md) when the boundary benefits from a diagram.
- Have the driver call the producer's typed request-building API. Inject an in-memory transport implementation of its outbound port, and inject the real consumer input controller into that transport. The transport records the actual metadata and encoded body, calls the controller directly, and returns its result. The driver observes the result through the producer API. Use fixtures at external effect boundaries, such as a virtual disk. Assert the intended command reached the controller and any rejection stopped before the relevant effect.
- For a saga at that edge, drive the upstream public entry point and keep both services' relevant state transitions under test. Seed only the state needed for the scenario. Assert the result and any consequential effects or recovery within that pair. Use [Pinpoint Scenarios](../pinpoint-scenarios/SKILL.md) to focus the setup and stimulus.

## Write the two contract test sets

1. **Generic validator.** Use small, service-independent YAML fixtures. Test declaration lint against malformed YAML, duplicate keys, invalid field references, and unsupported rules where applicable. With a valid declaration, test structural errors and well-typed values that violate declared quality rules. Assert actionable diagnostics, such as the affected field or rule, and that failed lint produces no usable contract.
2. **Service contract.** Load the shared, versioned YAML declaration through the real configuration path. Verify that both adapters select the same contract. Start the happy path before the request builder and assert that the consumer decodes the producer's real output with the expected identity and payload. For a targeted negative case, vary one field at the applicable validation boundary. Test unsupported metadata, invalid structure, and service-specific constraints. A producer rejection leaves the handoff unused. A consumer rejection leaves the handler and external effects untouched.

For `ide.source@1`, the Gateway driver calls the request manager's typed source-read API. The manager builds the header and payload, and its injected in-memory transport invokes the injected Source Agent input controller and returns the actual result. The exchange uses no HTTP, mTLS, or sockets. Test the agreed route and version, target and request identity, and the selected alias, tagged path and SHA-256 digest. Schema validation checks declared message rules. Admission and current revision checks stay with their component owners. See the proposed [generic validator scenarios](../../../src/rust/authoring/forge-scene/features/forge_contract_validator.feature) and [Gateway–Source Agent scenarios](../../../src/rust/authoring/forge-scene/features/forge_gateway_source_request_contract.feature).

## Build from a smoke scenario to a service flow

Start with one known request sent through the producer request manager to the real consumer through the injected transport. Assert a known result. Once that smoke scenario passes, reuse the transport in a service-to-service scenario that starts at the producer's public typed input. Drive the consumer's real controller and use an in-memory fixture for its outer I/O. Carry real outputs from one step into the next when those steps use the same directed service edge.

In the [Gateway–Source Agent service flow](../../../src/rust/authoring/forge-scene/features/forge_gateway_source_service_flow.feature), the Gateway input driver inspects a project and opens a file using the returned report token and entry identifier. The Source Agent driver supplies its controller and a virtual disk for the project storage. The test asserts the selected bytes and the request and disk effects. Keep each step in the scenario when their agreement is the behavior under test.

## Test database and event-stream behavior

- Start from the in-process service wiring. Where the behavior depends on SQL or messaging, connect the production adapters to test-owned PostgreSQL and NATS. Use the disposable socket-only PostgreSQL 16 cluster, production registrars, and embedded NATS/JetStream fixture prescribed by Stage 2. PostgreSQL runs as its own disposable process alongside the services. Own the test data and stream state. Use temporary durable storage when the scenario exercises persistence across restart.
- Cover the cross-component outcome with one known command first. For a feature that commits a change and publishes an event, assert the committed row, the corresponding event identity, and the receiving service's final state. Then add failure cases that matter to the contract, such as a redelivery that causes no duplicate state change. Drive one real publisher and its immediate consumer when the scenario is about their behavior. Embedded PostgreSQL and JetStream support that pair. If the consumer emits work for another service, record that output and seed it independently in the test for the next edge.
- Keep the proof proportional to what ran. An in-memory handoff proves the service contract. Embedded integration proves actual transactions and stream behavior. RC smoke proves the configured external dependencies and deployed wiring. See [Approving a main revision for RC](../../../docs/architecture/ci-pipeline.md#approving-a-main-revision-for-rc) for the exact revision, gate evidence, and failure paths.

## Bind, run, and report

- Use [Write Forge BDD Tests](../write-forge-bdd-tests/SKILL.md) to bind the feature files to production entry points and fixtures. Run the focused targets and verify the scenarios executed. Report parser and voice checks as specification checks and executed bindings as behavioral evidence.
- Use in-memory handoffs for contract checks. For the formal `main` → `main_verified` transition, follow the prescribed cross-crate suite with embedded NATS and disposable PostgreSQL 16 seeded through production registrars. Set `FORGE_REQUIRE_DISPOSABLE_POSTGRES=1`. Bind the report to the main commit and tree for `main_embedded_passed`. Follow the Stage 2 failure continuation in the SDLC when that gate fails.
- Verify the installed charts, actual network paths, and controlled PostgreSQL and JetStream fixtures in the [RC test environment](../../../docs/architecture/ci-pipeline.md#rc-test-environment). Keep the [Stage 1 merge evidence](../../../AGENTS.md#stage-1-feature-approval) tied to its unit and in-memory component suites.
