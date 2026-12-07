//! Declarative inputs to the Canvas adapter.
use serde::Serialize;

pub type Point = [u8; 2];

#[derive(Serialize)]
#[serde(tag = "kind", content = "args", rename_all = "snake_case")]
pub enum Paint {
    FillRect(Point, Point, &'static str),
    StrokeRect(Point, Point, &'static str, u8),
    FillCircle(Point, u8, &'static str),
    StrokeArc(Point, u8, [f32; 2], &'static str, u8),
    StrokePath(&'static [Point], &'static str, u8),
}

#[derive(Serialize)]
pub struct Wasm {
    pub prefix: &'static str,
}

#[derive(Serialize)]
pub struct Controls {
    pub board: &'static str,
    pub title: &'static str,
    pub status: &'static str,
    pub level_status: &'static str,
    pub level_group: &'static str,
    pub instructions: &'static str,
    pub restart: &'static str,
    pub direction: &'static str,
    pub action_attribute: &'static str,
    pub held_attribute: &'static str,
    pub action_count: usize,

    pub keys: &'static [(&'static str, u8)],
}

#[derive(Serialize)]
pub struct LevelChoice {
    pub selector: &'static str,
    pub label: &'static str,
    pub level: u16,
    pub platform: bool,
    pub actions: &'static [u8],
    pub instructions: &'static str,
}

#[derive(Serialize)]
pub struct Assets {
    pub levels: &'static [LevelChoice],
    pub worker_url: &'static str,
    pub wire_names: &'static [&'static str],
    pub image_id: &'static str,
    pub pose_clips: &'static [&'static str],
    pub startup_timeout_ms: u32,
    pub request_timeout_ms: u32,
}

#[derive(Serialize)]
pub struct Presentation {
    pub tile: u32,
    pub max_dimension: u32,
    pub floor: [&'static str; 2],
    pub grid: &'static str,
    pub cells: &'static [&'static [Paint]],
    pub player_cell: u8,
    pub status_messages: &'static [&'static str],
    pub failure_message: &'static str,
}

#[derive(Serialize)]
pub struct CanvasAdapter {
    pub wasm: Wasm,
    pub controls: Controls,
    pub assets: Assets,
    pub presentation: Presentation,
    pub debugger: Debugger,
}

#[derive(Serialize)]
pub struct Debugger {
    pub drawer: &'static str,
    pub pause: &'static str,
    pub step: &'static str,
    pub download: &'static str,
    pub replay_download: &'static str,
    pub overlay: &'static str,
    pub channels: &'static str,
    pub channel_attribute: &'static str,
    pub inspector: &'static str,
    pub trace: &'static str,
    pub timing: &'static str,
    pub graph: &'static str,
    pub feedback: &'static str,
    pub command: &'static str,
    pub command_input: &'static str,
    pub command_run: &'static str,
    pub channel_names: &'static [&'static str],
    pub phase_names: &'static [&'static str],
    pub event_names: &'static [&'static str],
    pub player_kind: u8,
    pub pause_label: &'static str,
    pub resume_label: &'static str,
    pub pause_key: &'static str,
    pub step_key: &'static str,
    pub pause_first: &'static str,
    pub command_help: &'static str,
    pub trace_filename: &'static str,
    pub replay_filename: &'static str,
    pub timing_filename: &'static str,
    pub trace_saved: &'static str,
    pub replay_saved: &'static str,
    pub timing_saved: &'static str,
    pub unavailable: &'static str,
    pub sample_capacity: usize,
    pub visible_trace_records: usize,
    pub budget_ms: f64,
    pub budget_color: &'static str,
    pub sample_color: &'static str,
    pub coordinate_color: &'static str,
    pub event_color: &'static str,
    pub scopes: TimingScopes,
}

#[derive(Serialize)]
pub struct TimingScopes {
    pub advance: &'static str,
    pub snapshot: &'static str,
    pub paint: &'static str,
    pub frame: &'static str,
}
