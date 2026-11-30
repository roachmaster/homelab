---
name: pinpoint-scenarios
description: Use when writing a BDD scenario or pin and the setup starts growing toward building the whole world — a real or embedded database, a full workflow run, live services. Set up only what the scenario needs: the Given declares the state as if the previous steps already happened, the doubles return whatever the scenario requires (including errors), and the test exercises only the point that matters, so an issue pinpoints and replicates immediately.
---

# Pinpoint scenarios

A scenario has three beats: state, stimulus, outcome. Everything before
the beat under test is prologue, and prologue is declared, never executed.

Given a PIN exists in the DB, when the system receives a different PIN,
then something happens. The first PIN was never typed in during the test —
it is simply there, in the Given. The test spends nothing on how it got
there and asserts only what the second PIN causes.

## The method

1. **The Given carries the state.** Seed the in-memory doubles with the
   world exactly as it stands after the previous steps: the task already
   stopped, the release already failed at generation 3, the eleven
   siblings already queued, the artifact already published. If a step
   happened before the point that matters, its result is a row in the
   double, not a run of the code that produced it.
2. **The doubles return what the scenario needs.** Script each boundary
   to answer the way the scenario requires — a value, an empty result, or
   an error (the Rust equivalent of throwing). A double never simulates
   the world behind the boundary; it answers the one question the
   scenario asks.
3. **The When is one stimulus.** The coordinator tick, the resume call,
   the different PIN. One input at the point that matters.
4. **The Then asserts the transition.** The state change, the appended
   events, the escalation — the something that happens. Nothing after the
   point that matters is asserted, because nothing after it was the
   subject.

## Why

- **Issues pinpoint and replicate immediately.** When the failing beat is
  the whole test, the failure is the diagnosis surface. There is no
  constructed world to dig through to find where reality diverged.
- **Setup stays proportional to the question.** Constructing the entire
  world to reach one decision point costs more than the decision is
  worth, and every constructed step is another place for the test to lie.
- **The scenario runs anywhere.** In-memory doubles need no database —
  real, embedded, or throwaway — no external process, no environment
  lottery. A scenario pin that needs one is an integration test wearing
  the wrong name; name it honestly, and never let it skip silently —
  a green run that executed nothing is not green.

## Discipline

- If setup grows toward the whole world, the scenario is scoped wrong:
  split it. Each resulting scenario declares its own Given at the point
  it tests.
- The Given must be reachable in production. Declared state that the real
  system could never produce pins a fiction; when in doubt, the incident
  record or the event stream shows the reachable shape.
- Scripted errors follow the same rule: a double may fail only the way
  its real boundary can fail.
- This skill governs the shape of a single scenario. Incidents become
  scenarios under [Replicate Incidents as Sagas](../replicate-incidents-as-sagas/SKILL.md);
  the layer each scenario belongs to is set by
  [Forge Way](../forge-way/SKILL.md).

## Verify

Report the declared Given state, the scripted double behavior, the single
stimulus, and the asserted transition — and confirm the scenario executed
(it did not skip) in the environment where it was run.
