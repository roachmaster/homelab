//! Declarative `forge-ui-web` page, transport bindings, and asset bundle
//! registrar for Forge Studio.

use forge_core::bootstrap::{PreparedGroup, Registry};
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_ui_web::{
    component, register_mounted_assets, AssetBundle, AssetConfig, AssetError, AssetFactory,
    Document, HeaderBinding, MountOptions, RequestBinding, RequestPolicy, SiteRoute, TimerBinding,
    Transport,
};
use std::collections::BTreeMap;

/// Author-owned Studio YAML style tokens.
pub const STUDIO_THEME: &str = include_str!("../../ui/theme.yaml");

/// Default mount prefix when Studio is hosted alongside the Forge Portal.
pub const STUDIO_ASSET_PREFIX: &str = "/studio";

/// Browser `sessionStorage` key used for opaque Rust-owned Studio checkpoints.
pub const STUDIO_CHECKPOINT_KEY: &str = "forge.studio.workspace";

/// Typed declarative component tree for the Forge Studio page.
pub fn studio_document() -> Document {
    Document {
        title: "Forge Studio".into(),
        subtitle: "Submit a build and open its preview.".into(),
        children: vec![
            component!(brand_link "studio-home", "Forge IDE", SiteRoute::new("/home")),
            component!(screen "studio-screen", "Forge Studio", false; [
                component!(reading_column [
                    component!(heading "studio-heading", "Forge Studio"),
                    component!(status "studio-status", "Connecting to Studio…"),
                    component!(region "studio-controls"; [
                        component!(select "studio-project", "Project", "select_project"),
                        component!(select "studio-profile", "Build profile", "select_profile"),
                        component!(text_field "studio-revision", "Commit revision", "set_revision"),
                        component!(row [
                            component!(
                                uuid_button "studio-submit",
                                "Build",
                                "submit_build",
                                "studio-revision",
                                "idempotency_key"
                            ),
                            component!(button "studio-cancel", "Cancel build", "cancel_build"),
                            component!(button "studio-preview", "Open preview", "open_preview"),
                            component!(text "studio-preview-expiry", ""),
                        ]),
                    ]),
                    component!(timeline "studio-events", "Build progress"),
                ]),
            ]),
        ],
    }
}

/// Typed dispatch bindings and polling timers for the Studio worker adapter.
pub fn studio_transport() -> Transport {
    let common = vec![
        HeaderBinding::literal("Forge-Envelope-Version", "1"),
        HeaderBinding::literal("Forge-Contract-Version", "1"),
    ];
    let mut resume_headers = common.clone();
    resume_headers.push(HeaderBinding::literal(
        "Forge-Destination",
        "ui.session.resume",
    ));
    resume_headers.push(HeaderBinding::field("Forge-Request-Id", "request_id"));

    let mut bindings = vec![RequestBinding {
        kind: "resume".into(),
        request_id: "request_id".into(),
        headers: resume_headers,
        csrf: false,
        deadline: None,
        timeout_ms: Some(15_000),
        accept_events: vec!["paired".into(), "pair_failed".into()],
        error_events: vec![],
        policy: RequestPolicy::default(),
    }];

    for (kind, destination, accept_event, timeout_ms) in [
        (
            "game_project_list",
            "game.project.list",
            "game_projects_listed",
            10_000,
        ),
        (
            "game_build_submit",
            "game.build.submit",
            "game_build_submitted",
            15_000,
        ),
        (
            "game_build_get",
            "game.build.get",
            "game_build_status",
            10_000,
        ),
        (
            "game_build_cancel",
            "game.build.cancel",
            "game_build_cancelled",
            10_000,
        ),
        (
            "game_artifact_get",
            "game.artifact.get",
            "game_artifact_opened",
            10_000,
        ),
    ] {
        let mut headers = common.clone();
        headers.push(HeaderBinding::literal("Forge-Destination", destination));
        headers.push(HeaderBinding::field("Forge-Request-Id", "request_id"));
        bindings.push(RequestBinding {
            kind: kind.into(),
            request_id: "request_id".into(),
            headers,
            csrf: true,
            deadline: None,
            timeout_ms: Some(timeout_ms),
            accept_events: vec![accept_event.into()],
            error_events: vec!["game_failed".into()],
            policy: RequestPolicy {
                bare_reply: true,
                ..RequestPolicy::default()
            },
        });
    }

    Transport {
        initial_event: "resume".into(),
        workspace_checkpoint: None,
        preserve_workspace_chat: false,
        entry_actions: BTreeMap::new(),
        bindings,
        timers: vec![
            TimerBinding {
                effect_kind: "schedule_poll".into(),
                event_kind: "poll_build".into(),
                argument_field: "build_revision".into(),
                delay_ms: 1_500,
            },
            TimerBinding {
                effect_kind: "schedule_retry_poll".into(),
                event_kind: "poll_build".into(),
                argument_field: "build_revision".into(),
                delay_ms: 3_000,
            },
        ],
    }
}

/// Sub-path mount options matching the Portal host's `/studio/*` routes.
pub fn studio_mount() -> MountOptions {
    MountOptions {
        asset_prefix: STUDIO_ASSET_PREFIX.into(),
        checkpoint_key: Some(STUDIO_CHECKPOINT_KEY.into()),
    }
}

/// Effect-free registrar staging the mounted Forge Studio asset factory.
pub fn register_studio_assets(
    id: impl Into<String>,
    wasm: Vec<u8>,
) -> Result<PreparedGroup<AssetFactory>, AssetError> {
    register_mounted_assets(
        id,
        AssetConfig {
            document: studio_document(),
            theme_yaml: STUDIO_THEME.into(),
            transport: studio_transport(),
            wasm,
        },
        studio_mount(),
    )
}

/// Build a deterministic mounted Studio [`AssetBundle`] for the supplied WASM bytes.
pub fn build_studio_bundle(wasm: Vec<u8>) -> Result<AssetBundle, AssetError> {
    let group = register_studio_assets("studio.assets", wasm)?;
    let frozen = Registry::new()
        .register(group)
        .map_err(|e| AssetError::Assembly(Box::new(e)))?
        .freeze()
        .map_err(|e| AssetError::Assembly(Box::new(e)))?;
    let ((), factory) = frozen.into_factories();
    let provider = Singleton::new(factory.create()?);
    Ok(provider
        .acquire()
        .unwrap_or_else(|never| match never {})
        .clone())
}

/// Generate the four embedded page assets independently of the compiled worker binary.
pub fn render_studio_shell() -> Result<BTreeMap<String, Vec<u8>>, AssetError> {
    forge_ui_web::render_mounted_shell(
        &studio_document(),
        STUDIO_THEME,
        &studio_transport(),
        &studio_mount(),
    )
}
