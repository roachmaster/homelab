use super::merge_sha;
use serde_json::json;

#[test]
fn merge_sha_matches_git_object_hashing() {
    // The empty-tree merge of two parents, hashed the way
    // git hash-object -t commit would.
    let payload = json!({
        "tree": "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
        "parents": ["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"],
        "message": "Merge verified Forge workflow x\n",
        "author": {"name": "Forge", "email": "forge@example.test", "date": "2026-11-27T00:00:00Z"},
        "committer": {"name": "Forge", "email": "forge@example.test", "date": "2026-11-27T00:00:00Z"},
    });
    let digest = merge_sha(&payload).unwrap();
    // Verified against `git hash-object -t commit` for
    // the identical object bytes (epoch 1795737600).
    assert_eq!(digest, "90b2b1bba920e7f1a60ab7dbf158d3e409df1196");
    // Identity headers with angle brackets are refused.
    let mut bad = payload.clone();
    bad["author"]["name"] = json!("Forge <x>");
    assert!(merge_sha(&bad).is_err());
}
