//! Forge Scene bindings for the Studio build and signed preview saga.
use super::{preview_response, worker};
use forge_scene::bdd::{ensure, verify, Steps};
mod memory;
mod workflow;
use workflow::{World, PROJECT};

const FEATURE: &str = include_str!(
    "../../../../../../authoring/forge-scene/features/saga_studio_signed_preview.feature"
);

#[test]
fn studio_signed_preview() {
    let steps = Steps::new()
        .given(
            "Studio can build a project from its typed declaration without handwritten JavaScript",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the memory store double may hold the declared build while it runs",
            |_, _| Ok(()),
        )
        .when("an author submits the declared build to Studio", |w, _| {
            w.submit();
            Ok(())
        })
        .then(
            "the build reaches its completed state in the memory store",
            |w, _| {
                ensure(
                    w.build["events"][2]["state"] == "succeeded",
                    "store did not finish the build",
                )
            },
        )
        .then(
            "the produced preview bundle holds generated assets with no handwritten script file",
            |w, _| {
                ensure(
                    w.generated(),
                    "unexpected archive members or generated HTML",
                )
            },
        )
        .then(
            "the build record shows the declared project name and completed outcome",
            |w, _| {
                ensure(
                    w.build["project"]["project"] == PROJECT && w.build["state"] == "succeeded",
                    "wrong project or outcome",
                )
            },
        )
        .given(
            "the artifact double can hold the completed preview bytes in memory",
            |w, _| {
                w.submit();
                Ok(())
            },
        )
        .given(
            "the preview signer can sign the preview digest with an expiry",
            |_, _| Ok(()),
        )
        .when(
            "a viewer requests a preview for the completed build",
            |w, _| {
                w.visit();
                Ok(())
            },
        )
        .then(
            "Studio issues a signed preview link bound to the preview digest",
            |w, _| ensure(w.verified_link(), "signature or digest mismatch"),
        )
        .then(
            "the preview opens with bytes matching the completed build digest",
            |w, _| {
                ensure(
                    w.matches_build(),
                    "opened content or archive digest mismatch",
                )
            },
        )
        .then(
            "the issued link shows its expiry beside the preview",
            |w, _| {
                ensure(
                    w.expiry_visible(),
                    "presented expiry does not agree with the token",
                )
            },
        )
        .given(
            "the preview verifier can reject a link whose digest or expiry disagrees",
            |w, _| {
                w.submit();
                Ok(())
            },
        )
        .given(
            "the artifact double can withhold preview bytes until a link verifies",
            |_, _| Ok(()),
        )
        .when(
            "a viewer presents a signed link with an altered digest or a past expiry",
            |w, _| {
                w.exercise_refusals();
                Ok(())
            },
        )
        .then(
            "the viewer sees a refusal for the presented link",
            |w, _| {
                ensure(
                    w.refused.len() == 2
                        && w.refused
                            .iter()
                            .all(|(status, _, b)| *status == 404 && b == b"Preview unavailable"),
                    "one or both links escaped refusal",
                )
            },
        )
        .then(
            "the artifact double releases no preview bytes for the refused link",
            |w, _| ensure(w.refused_reads == [0, 0], "invalid link opened an artifact"),
        )
        .then(
            "the completed build stays available under a fresh signed link",
            |w, _| {
                ensure(
                    w.verified_link() && w.matches_build(),
                    "fresh link no longer opens the build",
                )
            },
        )
        .given(
            "Studio needs only boot memory store and artifact doubles for a full workflow",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the doubles may count every disk and network call attempted during the workflow",
            |_, _| Ok(()),
        )
        .when(
            "an author builds the declared project and a viewer opens its signed preview",
            |w, _| {
                w.submit();
                w.visit();
                Ok(())
            },
        )
        .then(
            "the workflow completes with the preview visible to the viewer",
            |w, _| ensure(w.matches_build(), "did not serve the declared HTML"),
        )
        .then(
            "the disk and network call count stays at zero for the whole workflow",
            |w, _| {
                ensure(
                    w.memory_only(),
                    "unexpected origin, store, archive or artifact call",
                )
            },
        );
    assert_eq!(
        verify(FEATURE, &steps)
            .unwrap_or_else(|e| panic!("{e}"))
            .scenarios,
        4
    );
}
