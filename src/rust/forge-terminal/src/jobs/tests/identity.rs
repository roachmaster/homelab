use super::super::identity::{base_parts, fresh_base};

#[test]
fn bases_are_bounded_and_distinct() {
    assert_ne!(fresh_base().unwrap(), fresh_base().unwrap());
    let max = base_parts(u32::MAX, u128::from(u64::MAX), u64::MAX).unwrap();
    assert_eq!(max.len(), 42);
    assert!(max.is_ascii());
    assert!(base_parts(1, u128::from(u64::MAX) + 1, 1).is_err());
}
