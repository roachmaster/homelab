//! Logical node and incarnation token bounds.

use super::super::Target;
use crate::error::RemoteError;

#[test]
fn bounded_address_and_projection_tokens() {
    for id in ["", "has space", "a/b", &"a".repeat(129)] {
        assert_eq!(Target::new(id, "one"), Err(RemoteError::InvalidRequest));
    }
    assert!(Target::new("node-a_1.example", "boot-1").is_ok());
}
