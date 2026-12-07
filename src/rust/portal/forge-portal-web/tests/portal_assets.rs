//! Integration tests for `forge-portal-web`: default worker cell behavior
//! (without `build-assets`, `forge-game-runtime`, or `sha2`) plus opt-in
//! Portal asset generation and route/editor/checkpoint hooks.

use forge_portal_web::UiModel;
use forge_portal_web::WasmWorkerCell;

#[test]
fn portal_worker_cell_runs_ui_model_without_build_assets_or_playtest() {
    let cell = WasmWorkerCell::<UiModel>::new();
    assert_eq!(WasmWorkerCell::<UiModel>::abi_version(), 19);
    assert_eq!(cell.reserve_input(0), 0);

    let reply = cell
        .dispatch_bytes(br#"{"now_ms":10,"event":{"kind":"resume"}}"#)
        .expect("valid resume frame");
    let text = std::str::from_utf8(&reply).expect("UTF-8 JSON output");
    assert!(text.contains("\"protocol_version\":1"));
    assert!(text.contains("\"kind\":\"resume\""));
    assert_eq!(cell.output_len(), 0);

    let invalid = cell
        .dispatch_bytes(b"{not-json")
        .expect("error frame envelope");
    let invalid_text = std::str::from_utf8(&invalid).expect("UTF-8 error JSON");
    assert!(invalid_text.contains("invalid or oversized UI input"));
}

#[cfg(feature = "build-assets")]
mod build_assets {
    use forge_core::bootstrap::Registry;
    use forge_core::provider::{Factory, InstanceProvider, Singleton};
    use forge_portal_web::{
        component,
        generate::{
            application::{
                ide_document, ide_transport, IDE_THEME, PORTAL_ROUTE_AUTONOMOUS_AGENTS,
                PORTAL_ROUTE_DESIGN, PORTAL_ROUTE_HOME,
            },
            emit_html, register_assets, AssetBundle, AssetConfig, PortalDocument,
        },
    };

    fn build_portal_bundle() -> AssetBundle {
        let group = register_assets(
            "portal.assets",
            AssetConfig {
                document: ide_document(),
                theme_yaml: IDE_THEME.into(),
                transport: ide_transport(),
                wasm: vec![0, 97, 115, 109, 1, 0, 0, 0],
            },
        )
        .expect("portal asset registration");
        let frozen = Registry::new()
            .register(group)
            .expect("register group")
            .freeze()
            .expect("freeze registry");
        let ((), factory) = frozen.into_factories();
        let provider = Singleton::new(factory.create().expect("create bundle"));
        provider.acquire().expect("acquire bundle").clone()
    }

    #[test]
    fn portal_bundle_is_deterministic_and_emits_portal_routes_hooks_and_checkpoint() {
        let first = build_portal_bundle();
        let second = build_portal_bundle();
        assert_eq!(first, second);
        assert_eq!(first.files.len(), 5);
        assert!(first.files.contains_key("app.wasm"));

        let html = std::str::from_utf8(&first.files["index.html"]).expect("UTF-8 index.html");
        assert!(html.contains(&format!("href=\"{PORTAL_ROUTE_HOME}\"")));
        assert!(html.contains(&format!("href=\"{PORTAL_ROUTE_DESIGN}\"")));
        assert!(html.contains(&format!("href=\"{PORTAL_ROUTE_AUTONOMOUS_AGENTS}\"")));
        assert!(
            html.contains("id=\"leave-confirmation\" class=\"fg-leave-dialog\" data-leave-dialog")
        );
        assert!(html.contains("data-leave-stay"));
        assert!(html.contains("data-leave-confirm"));
        assert!(
            html.contains("id=\"open-document\" data-action=\"open_document\" data-enter-editor")
        );
        assert!(html.contains(
            "id=\"document-text\" rows=\"3\" data-action=\"set_document\" data-dynamic-action data-active-editor"
        ));

        let worker = std::str::from_utf8(&first.files["worker.js"]).expect("UTF-8 worker.js");
        assert!(worker.contains("/forge/v1/dispatch/workspace"));
        assert!(worker.contains("\"preserve_workspace_chat\":true"));

        let route = PortalDocument::new(PORTAL_ROUTE_HOME);
        assert_eq!(route.href(), "/home");
        let link = component!(navigation_link "portal-nav-home", "Home", Home);
        let mut rendered = String::new();
        emit_html(&link, &mut rendered);
        assert!(rendered.contains("href=\"/home\""));
    }
}
