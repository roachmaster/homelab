use crate::{
    physics::{Horizontal, MotionInput},
    Action, EffectiveInput,
};
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Input {
    Completed,
    TileIdle,
    TileUp,
    TileDown,
    TileLeft,
    TileRight,
    PlatformLeft,
    PlatformIdle,
    PlatformRight,
    JumpLeft,
    Jump,
    JumpRight,
}

impl From<EffectiveInput> for Input {
    fn from(input: EffectiveInput) -> Self {
        match input {
            EffectiveInput::Completed => Self::Completed,
            EffectiveInput::Tile(None) => Self::TileIdle,
            EffectiveInput::Tile(Some(Action::Up)) => Self::TileUp,
            EffectiveInput::Tile(Some(Action::Down)) => Self::TileDown,
            EffectiveInput::Tile(Some(Action::Left)) => Self::TileLeft,
            EffectiveInput::Tile(Some(Action::Right)) => Self::TileRight,
            EffectiveInput::Tile(Some(Action::Jump)) => unreachable!("tile jump is filtered"),
            EffectiveInput::Platform(input) => match (input.horizontal, input.jump) {
                (Horizontal::Left, false) => Self::PlatformLeft,
                (Horizontal::Neutral, false) => Self::PlatformIdle,
                (Horizontal::Right, false) => Self::PlatformRight,
                (Horizontal::Left, true) => Self::JumpLeft,
                (Horizontal::Neutral, true) => Self::Jump,
                (Horizontal::Right, true) => Self::JumpRight,
            },
        }
    }
}

impl From<Input> for EffectiveInput {
    fn from(input: Input) -> Self {
        let (horizontal, jump) = match input {
            Input::Completed => return Self::Completed,
            Input::TileIdle => return Self::Tile(None),
            Input::TileUp => return Self::Tile(Some(Action::Up)),
            Input::TileDown => return Self::Tile(Some(Action::Down)),
            Input::TileLeft => return Self::Tile(Some(Action::Left)),
            Input::TileRight => return Self::Tile(Some(Action::Right)),
            Input::PlatformLeft => (Horizontal::Left, false),
            Input::PlatformIdle => (Horizontal::Neutral, false),
            Input::PlatformRight => (Horizontal::Right, false),
            Input::JumpLeft => (Horizontal::Left, true),
            Input::Jump => (Horizontal::Neutral, true),
            Input::JumpRight => (Horizontal::Right, true),
        };
        Self::Platform(MotionInput { horizontal, jump })
    }
}
