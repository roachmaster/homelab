use super::super::{identifier, method_name};

#[test]
fn identifier_requires_ascii_letter_or_underscore_prefix() {
    assert!(identifier("name"));
    assert!(identifier("_private_1"));
    assert!(identifier("A9"));
    assert!(!identifier(""));
    assert!(!identifier("1abc"));
    assert!(!identifier("a-b"));
    assert!(!identifier("a.b"));
    assert!(!identifier("naïve"));
}

#[test]
fn method_name_accepts_nonempty_ascii_alphanumeric_and_underscore() {
    assert!(method_name("snake_case"));
    assert!(method_name("to_SCREAMING_SNAKE_CASE"));
    assert!(method_name("0_custom"));
    assert!(!method_name(""));
    assert!(!method_name("a-b"));
    assert!(!method_name("a.b"));
    assert!(!method_name("méthode"));
}
