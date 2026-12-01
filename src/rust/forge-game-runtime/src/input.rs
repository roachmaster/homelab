use std::collections::VecDeque;

use crate::physics::{Horizontal, MotionInput};
use crate::Action;

const MAX_EDGES: usize = 32;
const REPEAT_DELAY: u8 = 10;
const REPEAT_INTERVAL: u8 = 6;

#[derive(Clone, Copy)]
struct Edge {
    action: Action,
    pressed: bool,
}

pub(super) struct InputBuffer {
    edges: VecDeque<Edge>,
    observed: [bool; 5],
    held: Vec<Action>,
    repeat_ticks: u8,
}

impl InputBuffer {
    pub(super) fn new() -> Self {
        Self {
            edges: VecDeque::with_capacity(MAX_EDGES),
            observed: [false; 5],
            held: Vec::with_capacity(5),
            repeat_ticks: 0,
        }
    }

    pub(super) fn clear(&mut self) {
        self.edges.clear();
        self.observed.fill(false);
        self.held.clear();
        self.repeat_ticks = 0;
    }

    pub(super) fn len(&self) -> u32 {
        self.edges.len() as u32
    }

    pub(super) fn enqueue(&mut self, action: Action, pressed: bool) -> u32 {
        if self.observed[action as usize] == pressed {
            return 0;
        }
        let dropped = if self.edges.len() == MAX_EDGES {
            // Reset held state along with lost edges so an omitted release
            // cannot leave a direction active.
            self.clear();
            MAX_EDGES as u32
        } else {
            0
        };
        self.observed[action as usize] = pressed;
        self.edges.push_back(Edge { action, pressed });
        dropped
    }

    pub(super) fn next_step(&mut self) -> Option<Action> {
        let mut pressed = None;
        while let Some(&edge) = self.edges.front() {
            if edge.pressed && pressed.is_some() {
                break;
            }
            self.edges.pop_front();
            if edge.pressed {
                self.held.push(edge.action);
                pressed = Some(edge.action);
            } else {
                self.held.retain(|&action| action != edge.action);
            }
        }
        if pressed.is_some() {
            self.repeat_ticks = REPEAT_DELAY;
            return pressed;
        }
        let &direction = self.held.last()?;
        self.repeat_ticks = self.repeat_ticks.saturating_sub(1);
        if self.repeat_ticks == 0 {
            self.repeat_ticks = REPEAT_INTERVAL;
            return Some(direction);
        }
        None
    }

    pub(super) fn next_motion(&mut self) -> MotionInput {
        let mut tap = Horizontal::Neutral;
        let mut jump = false;
        while let Some(edge) = self.edges.pop_front() {
            if edge.pressed {
                self.held.push(edge.action);
                match edge.action {
                    Action::Left => tap = Horizontal::Left,
                    Action::Right => tap = Horizontal::Right,
                    Action::Jump => jump = true,
                    _ => {}
                }
            } else {
                self.held.retain(|&action| action != edge.action);
            }
        }
        let direction = self.held.iter().rev().find_map(|action| match action {
            Action::Left => Some(Horizontal::Left),
            Action::Right => Some(Horizontal::Right),
            _ => None,
        });
        MotionInput {
            horizontal: direction.unwrap_or(tap),
            jump,
        }
    }
}

#[cfg(test)]
#[path = "input_test.rs"]
mod tests;
