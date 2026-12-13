---
name: feature-to-main
description: Take a Homelab Forge feature from requirements and component design through implementation, black-box BDD, and Stage 1 merge evidence. Use when adding a feature, preparing it for main, or reviewing whether it meets the Two-Evidence Merge Law.
---

# Feature to Main

Read [Forge Way](../forge-way/SKILL.md) and the [Stage 1 policy](../../../AGENTS.md#stage-1-feature-approval). Follow the assigned branch, queue claim when applicable, and file ownership rules in [AGENTS.md](../../../AGENTS.md#1-ownership-and-authority).

## Define the behavior and trace the flow

- Identify the actor, capability, preconditions, inputs, outputs, invariants, limits, and observable success and failure results. Inspect the current entry points and callers. Record gaps in the requirement where the source and brief leave a behavior undecided.
- Locate the owning workspace and trace the request, response, and effects across component boundaries. For a cross-component feature, use a short sequence or component diagram when it makes the flow clearer. Label proposed behavior and show which component owns admission, state, and storage. Use [Document Forge UML](../document-forge-uml/SKILL.md) as needed.
- Name each public typed input, outbound port, live adapter, and in-memory substitute. Use [Wire Forge Providers](../wire-forge-providers/SKILL.md) and [Design Package Boundaries](../design-package-boundaries/SKILL.md) for dependency direction, factory wiring, and admission before effects.

## Specify and implement the tests

- Derive black-box BDD scenarios from the feature's observable behavior. Cover each affected capability's success and relevant failures. Look for rejection before an outbound call, typed dependency errors, limits, and incomplete effects. Add timeout and cancellation cases when the port contract exposes them.
- Use a driver to invoke the production typed input in process. Exercise the production registrar, factory, prepared group, and bridge where they own the behavior. Use a harness to seed deterministic state, inject outbound `IoClient` fixtures, and record observable effects. Assert the public result and outbound requests or events, including zero calls when admission denies the operation.
- Use [Pinpoint Scenarios](../pinpoint-scenarios/SKILL.md) for a focused Given, stimulus, and result. Use [Write Forge BDD Tests](../write-forge-bdd-tests/SKILL.md) to turn the scenarios into executable tests and the [Homelab test strategy](../../../README.md#test-strategies) for local conventions. Cover pure logic and transport parsing or error translation in unit tests. Keep component tests in memory with zero HTTP, mTLS, database, or NATS traffic and virtual storage wherever the component accesses storage through a port.

For example, a gateway driver submits an admitted typed request and its harness records the call to a fake Source Agent client. When admission denies the request, that same harness observes zero calls. A Source Agent driver invokes the agent's typed entry point while its harness supplies a virtual disk to exercise authorized reads and scripted read failures. The live HTTPS and mTLS adapters connect the components in their later-stage checks.

## Produce the two Stage 1 artifacts

1. A passing unit test run for the current PR candidate tree.
2. A passing in-memory component test report for the same tree.

Follow the prescribed suite and execution profiles. Include required static guards within their Stage 1 suites. Verify both artifacts against the current PR head's `candidate_tree_sha`, the trusted verifier, and the active `policy_version`. If a run fails, fix the owning behavior or test and rerun the prescribed checks. When the candidate tree changes, produce matching evidence before approval.

Use [Verification Before Completion](../verification-before-completion/SKILL.md) to report the revision, exact checks, and results. Describe roadmap scenarios, implemented tests, and passing evidence by their actual status. Cross-crate integration, RC smoke, and live browser QA belong to their [later transitions](../../../AGENTS.md#2-four-stage-sdlc). Use the repository's authorized merge flow once both Stage 1 artifacts pass.
