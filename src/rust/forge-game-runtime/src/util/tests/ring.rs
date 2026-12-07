use crate::util::Ring;

#[test]
fn pushes_iterate_in_order_with_exact_sequences() {
    let mut ring = Ring::<u32, 4>::new();
    assert_eq!(ring.iter().collect::<Vec<_>>(), Vec::<u32>::new());
    assert_eq!((ring.latest(), ring.dropped()), (0, 0));
    for _ in 0..3 {
        ring.push(|sequence| sequence * 10);
    }
    assert_eq!(ring.iter().collect::<Vec<_>>(), vec![10, 20, 30]);
    assert_eq!((ring.latest(), ring.dropped()), (3, 0));
}

#[test]
fn overflow_drops_the_oldest_and_counts_exactly() {
    let mut ring = Ring::<u32, 4>::new();
    for _ in 0..6 {
        ring.push(|sequence| sequence);
    }
    assert_eq!(ring.iter().collect::<Vec<_>>(), vec![3, 4, 5, 6]);
    assert_eq!((ring.latest(), ring.dropped()), (6, 2));
    ring.push(|sequence| sequence);
    assert_eq!(ring.iter().collect::<Vec<_>>(), vec![4, 5, 6, 7]);
    assert_eq!((ring.latest(), ring.dropped()), (7, 3));
}

#[test]
fn identical_pushes_produce_identical_rings() {
    fn build() -> Vec<u32> {
        let mut ring = Ring::<u32, 3>::new();
        for _ in 0..5 {
            ring.push(|sequence| sequence * 2);
        }
        ring.iter().collect()
    }
    assert_eq!(build(), vec![6, 8, 10]);
    assert_eq!(build(), build());
}
