//! Standalone inference request validation and replay assertions.

use super::*;

#[test]
fn earlier_run_fingerprints_survive_unicode_and_float_round_trips() {
    let messages = json!([{"content": "Grüße 🦀\u{7f}\n", "role":"user"}]);
    for (temperature, expected) in [
        (
            0.0,
            "283f0bf8c873cc993b10b081161f9f7355559055ba25c142efdaaf3dd1c5fcaf",
        ),
        (
            1e-8,
            "3b1bd8af3d731d6292af05db5adea4f5f398d25ab3630e678c864453dde4bf04",
        ),
        (
            0.0001,
            "3809a5803375ae87e76db219c1526635b2ad38b477ba6d7d1a21a244ab0a9a89",
        ),
        (
            2.0,
            "db3e541df7cb300213d80cb6a1504ada5bf9b59db15e81a8e8fa406c3dbf4f95",
        ),
        (
            5e-324,
            "3b5602f6ed16ad3aa21bfc64c08e45d3cd43d94402d168a1125e7681870e35bc",
        ),
        (
            -0.0,
            "df3a6e594e76442eb7fc8f9a36d4a4d22b5b9254dea4f5a0dee7c72b2ffea041",
        ),
    ] {
        let payload = json!({"model": DEFAULT_MODEL, "messages": messages, "stream":false,
            "temperature": temperature,"max_tokens":31});
        assert_eq!(fingerprint(&payload), expected, "{temperature}");
    }
}
