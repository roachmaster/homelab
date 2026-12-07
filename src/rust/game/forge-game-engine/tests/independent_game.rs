//! Exercise the same engine primitives with different entities, timings and inputs.

use forge_game_engine::animation::ClipTable;
use forge_game_engine::entity::{EntityTable, Handle};
use forge_game_engine::{FixedClock, GameSimulation};

#[derive(Clone, Copy, Eq, PartialEq)]
enum Piece {
    Counter,
}

struct CounterGame {
    states: EntityTable<Piece, i32>,
    counter: Handle,
    tick: u32,
}

impl CounterGame {
    fn new() -> Self {
        let mut states = EntityTable::new(1);
        let counter = states.insert(Piece::Counter, 0).unwrap();
        Self {
            states,
            counter,
            tick: 0,
        }
    }
}

impl GameSimulation for CounterGame {
    type Input = i32;

    fn tick(&self) -> u32 {
        self.tick
    }

    fn replay_tick(&mut self, delta: i32) -> bool {
        let value = self.states.get_mut(self.counter).unwrap();
        let (Some(next), Some(tick)) = (value.checked_add(delta), self.tick.checked_add(1)) else {
            return false;
        };
        *value = next;
        self.tick = tick;
        true
    }
}

#[test]
fn independent_inputs_and_three_frame_clip_follow_the_same_fixed_clock() {
    let mut live = CounterGame::new();
    let mut replay = CounterGame::new();
    let mut clock = FixedClock::default();
    let clip = ClipTable::new(&[20, 10, 30], 0, 2, true).unwrap();
    let mut cursor = clip.start();
    let mut recording = Vec::new();

    let budget = clock.advance(100_000);
    assert_eq!(
        (budget.ticks, budget.dropped, clock.interpolation()),
        (4, 2, 0)
    );
    for delta in [3, -1, 2, 5].into_iter().take(budget.ticks as usize) {
        assert!(live.replay_tick(delta));
        recording.push(delta);
        clip.advance(&mut cursor);
    }
    for delta in recording {
        assert!(replay.replay_tick(delta));
    }
    assert_eq!(cursor.frame(), 0);
    assert_eq!((live.tick(), replay.tick()), (4, 4));
    assert_eq!(live.states.get(live.counter), Some(&9));
    assert_eq!(replay.states.get(replay.counter), Some(&9));
}
