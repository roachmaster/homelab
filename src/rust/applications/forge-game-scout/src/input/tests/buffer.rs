use crate::input::buffer::{MAX_EDGES, REPEAT_DELAY, REPEAT_INTERVAL};
use crate::input::InputBuffer;
use crate::Action;

#[test]
fn duplicate_press_does_not_repeat_before_the_initial_delay() {
    let mut input = InputBuffer::new();
    input.enqueue(Action::Right, true);
    input.enqueue(Action::Right, true);
    assert_eq!(input.next_step(), Some(Action::Right));
    for _ in 1..REPEAT_DELAY {
        assert_eq!(input.next_step(), None);
    }
    assert_eq!(input.next_step(), Some(Action::Right));
    input.enqueue(Action::Right, false);
    for _ in 0..REPEAT_INTERVAL {
        assert_eq!(input.next_step(), None);
    }
}

#[test]
fn overflow_drops_pending_and_held_movement() {
    let mut input = InputBuffer::new();
    input.enqueue(Action::Right, true);
    assert_eq!(input.next_step(), Some(Action::Right));
    for _ in 0..MAX_EDGES / 2 {
        input.enqueue(Action::Left, true);
        input.enqueue(Action::Left, false);
    }
    input.enqueue(Action::Down, true);
    assert_eq!(input.next_step(), Some(Action::Down));
    input.enqueue(Action::Down, false);
    for _ in 0..=REPEAT_DELAY {
        assert_eq!(input.next_step(), None);
    }
}
