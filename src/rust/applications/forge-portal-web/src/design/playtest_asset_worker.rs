//! Build-time emitter for the playtest's bounded browser I/O transport.

use forge_playtest_web::browser::{worker, Endpoint};

const ENDPOINTS: &[(&str, Endpoint)] = &[
    (
        "wasm",
        Endpoint {
            path: forge_playtest_web::WASM_ROUTE,
            limit: 16 * 1024 * 1024,
        },
    ),
    (
        "manifest",
        Endpoint {
            path: "/playtest/assets/manifest.json",
            limit: 16 * 1024,
        },
    ),
    (
        "room-one",
        Endpoint {
            path: "/playtest/assets/levels/room-one.json",
            limit: 16 * 1024,
        },
    ),
    (
        "traversal-yard",
        Endpoint {
            path: "/playtest/assets/levels/traversal-yard.json",
            limit: 16 * 1024,
        },
    ),
    (
        "scout-atlas",
        Endpoint {
            path: "/playtest/assets/atlas/manifest.json",
            limit: 256 * 1024,
        },
    ),
    (
        "scout-atlas-image",
        Endpoint {
            path: "/playtest/assets/atlas/sheet.png",
            limit: 8 * 1024 * 1024,
        },
    ),
];

pub fn render() -> String {
    worker(ENDPOINTS, &["manifest", "room-one", "traversal-yard"])
}
