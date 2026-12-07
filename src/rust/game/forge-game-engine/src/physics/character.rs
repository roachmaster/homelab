//! Fixed-step side-view character movement and contact resolution.

use super::geometry::{
    overlaps_terrain, Collider, Contact, Contacts, Dimensions, Normal, TileGrid, Vector, TILE,
};
use super::sweep::sweep_tiles;

/// Q16 displacement per tick, gravity per tick squared, and vertical speed limits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CharacterTuning {
    pub run_speed: i32,
    pub gravity: i32,
    pub jump_impulse: i32,
    pub fall_speed: i32,
}

impl Default for CharacterTuning {
    fn default() -> Self {
        Self {
            run_speed: 4_369,
            gravity: 583,
            jump_impulse: -8_738,
            fall_speed: 13_107,
        }
    }
}

impl CharacterTuning {
    fn valid(self) -> bool {
        (0..=TILE).contains(&self.run_speed)
            && (0..=TILE).contains(&self.gravity)
            && (-TILE..=0).contains(&self.jump_impulse)
            && (0..=TILE).contains(&self.fall_speed)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Horizontal {
    Left,
    #[default]
    Neutral,
    Right,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MotionInput {
    pub horizontal: Horizontal,
    /// A pressed edge. The input adapter owns de-duplication.
    pub jump: bool,
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum MotionPhase {
    #[default]
    Idle = 0,
    Walk = 1,
    Rise = 2,
    Fall = 3,
    Land = 4,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MotionFrame {
    pub previous: Vector,
    pub position: Vector,
    pub velocity: Vector,
    pub grounded: bool,
    pub phase: MotionPhase,
    pub contacts: Contacts,
    pub landed: Option<Contact>,
    pub head_bump: Option<Contact>,
    pub wall_contact: Option<Contact>,
}

/// The character owns the resolved root. Consumers select and attach local
/// animation poses from the motion frame.
pub struct Character {
    collider: Collider,
    tuning: CharacterTuning,
    frame: MotionFrame,
    tick: u32,
}

impl Character {
    pub fn spawn(grid: &impl TileGrid, foot: Vector, collider: Collider) -> Option<Self> {
        Self::spawn_with_tuning(grid, foot, collider, CharacterTuning::default())
    }

    pub fn spawn_with_tuning(
        grid: &impl TileGrid,
        foot: Vector,
        collider: Collider,
        tuning: CharacterTuning,
    ) -> Option<Self> {
        if !tuning.valid() {
            return None;
        }
        let size = Dimensions::read(grid)?;
        let bounds = collider.bounds.at(foot)?;
        if !size.contains(bounds) || overlaps_terrain(grid, size, bounds) {
            return None;
        }
        let ground = sweep_tiles(grid, foot, collider, Vector { x: 0, y: 1 })
            .filter(|hit| hit.contact.time_of_impact == 0)
            .map(|hit| hit.contact);
        Some(Self {
            collider,
            tuning,
            frame: MotionFrame {
                previous: foot,
                position: foot,
                grounded: ground.is_some(),
                phase: if ground.is_some() {
                    MotionPhase::Idle
                } else {
                    MotionPhase::Fall
                },
                contacts: Contacts {
                    ground,
                    ..Contacts::default()
                },
                ..MotionFrame::default()
            },
            tick: 0,
        })
    }

    pub fn frame(&self) -> MotionFrame {
        self.frame
    }

    pub fn collider(&self) -> Collider {
        self.collider
    }

    pub fn step(&mut self, grid: &impl TileGrid, input: MotionInput) -> MotionFrame {
        let Some(tick) = self.tick.checked_add(1) else {
            return self.frame;
        };
        self.tick = tick;
        let prior = self.frame;
        let mut position = prior.position;
        let x = match input.horizontal {
            Horizontal::Left => -self.tuning.run_speed,
            Horizontal::Neutral => 0,
            Horizontal::Right => self.tuning.run_speed,
        };
        let jumping = input.jump && prior.grounded;
        let mut velocity = Vector {
            x,
            y: if jumping {
                self.tuning.jump_impulse
            } else {
                prior.velocity.y
            },
        };
        velocity.y = (velocity.y + self.tuning.gravity).min(self.tuning.fall_speed);

        let horizontal = Vector { x, y: 0 };
        let mut wall = sweep_tiles(grid, position, self.collider, horizontal);
        if prior.grounded && !jumping {
            if let Some(hit) = wall {
                if let Some(raised) =
                    step_up(grid, position, self.collider, horizontal, hit.contact)
                {
                    position = raised;
                    wall = None;
                }
            }
        }
        if let Some(hit) = wall {
            position = hit.position;
            velocity.x = 0;
        } else {
            position.x += x;
        }

        let vertical = Vector {
            x: 0,
            y: velocity.y,
        };
        let impact = sweep_tiles(grid, position, self.collider, vertical);
        let mut contacts = Contacts {
            wall: wall.map(|hit| hit.contact.observe(prior.contacts.wall, tick)),
            ..Contacts::default()
        };
        if let Some(hit) = impact {
            position = hit.position;
            velocity.y = 0;
            match hit.contact.normal {
                Normal::Up => {
                    contacts.ground = Some(hit.contact.observe(prior.contacts.ground, tick))
                }
                Normal::Down => {
                    contacts.head = Some(hit.contact.observe(prior.contacts.head, tick))
                }
                _ => {}
            }
        } else {
            position.y += vertical.y;
        }
        let grounded = contacts.ground.is_some();
        let landed = contacts.ground.filter(|_| !prior.grounded);
        let head_bump = contacts
            .head
            .filter(|contact| contact.first_seen_tick == tick);
        let wall_contact = contacts
            .wall
            .filter(|contact| contact.first_seen_tick == tick);
        self.frame = MotionFrame {
            previous: prior.position,
            position,
            velocity,
            grounded,
            phase: if landed.is_some() {
                MotionPhase::Land
            } else if grounded {
                if velocity.x == 0 {
                    MotionPhase::Idle
                } else {
                    MotionPhase::Walk
                }
            } else if velocity.y < 0 {
                MotionPhase::Rise
            } else {
                MotionPhase::Fall
            },
            contacts,
            landed,
            head_bump,
            wall_contact,
        };
        self.frame
    }
}

fn step_up(
    grid: &impl TileGrid,
    root: Vector,
    collider: Collider,
    movement: Vector,
    contact: Contact,
) -> Option<Vector> {
    let feet = root.y + collider.bounds.bottom;
    if contact.tile_y * TILE != feet - TILE
        || !matches!(contact.normal, Normal::Left | Normal::Right)
    {
        return None;
    }
    let lift = Vector { x: 0, y: -TILE };
    if sweep_tiles(grid, root, collider, lift)
        .is_some_and(|hit| hit.contact.time_of_impact < TILE as u32)
    {
        return None;
    }
    let raised = Vector {
        x: root.x,
        y: root.y - TILE,
    };
    if sweep_tiles(grid, raised, collider, movement).is_some() {
        return None;
    }
    // Leave X advancement to the caller so both paths publish the same
    // horizontal velocity. The downward sweep checks support at the new X.
    Some(raised)
}
