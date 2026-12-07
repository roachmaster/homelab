//! Build-time emitter for the Canvas/WebAssembly adapter.
//!
//! Rust supplies the page bindings and tile visuals. The browser adapter owns
//! device capture, presentation, and its wall clock. WASM owns game state.

use forge_playtest_web::browser::config::{
    Assets, CanvasAdapter, Controls, Debugger, LevelChoice, Paint, Presentation, TimingScopes, Wasm,
};
use Paint::{FillCircle, FillRect, StrokeArc, StrokePath, StrokeRect};

const GOLD: &str = "#ffd272";
const LOCKED_FILL: &str = "#442e30";
const LOCKED_STROKE: &str = "#f5a38f";
const OPEN_STROKE: &str = "#79e1ad";

const PLAYTEST: CanvasAdapter = CanvasAdapter {
    wasm: Wasm {
        prefix: "forge_playtest_",
    },
    controls: Controls {
        board: "#playtest-board",
        title: "#playtest-title",
        status: "#playtest-status",
        level_status: "#playtest-load-status",
        level_group: "#playtest-levels",
        instructions: "#playtest-instructions",
        restart: "#playtest-restart",
        direction: "button[data-playtest-action]",
        action_attribute: "data-playtest-action",
        held_attribute: "data-playtest-held",
        action_count: 5,
        keys: &[
            ("arrowup", 0),
            ("w", 0),
            ("arrowdown", 1),
            ("s", 1),
            ("arrowleft", 2),
            ("a", 2),
            ("arrowright", 3),
            ("d", 3),
            (" ", 4),
        ],
    },
    assets: Assets {
        levels: &[
            LevelChoice {
                selector: "#playtest-room-one",
                label: "Room One",
                level: 1,
                platform: false,
                actions: &[0, 1, 2, 3],
                instructions: "Use arrow keys or WASD, or hold a direction below.",
            },
            LevelChoice {
                selector: "#playtest-traversal",
                label: "Traversal Yard",
                level: 2,
                platform: true,
                actions: &[2, 3, 4],
                instructions: "Move with Left and Right or A and D. Press Space or use Jump.",
            },
        ],
        worker_url: "/playtest/assets-worker.js",
        wire_names: &[
            "manifest",
            "room-one",
            "traversal-yard",
            "scout-atlas",
            "scout-atlas-image",
        ],
        image_id: "scout-atlas-image",
        pose_clips: &["idle", "walk", "jump", "jump", "crouch"],
        startup_timeout_ms: 15_000,
        request_timeout_ms: 3500,
    },
    presentation: Presentation {
        tile: 56,
        max_dimension: 64,
        floor: ["#111d2c", "#152233"],
        grid: "#233349",
        cells: &[
            // Floor, wall, key, locked exit, open exit, player, guard.
            &[],
            &[
                FillRect([3, 3], [50, 50], "#25354b"),
                FillRect([3, 3], [50, 3], "#3b526d"),
                FillRect([3, 50], [50, 3], "#1b293b"),
            ],
            &[
                StrokeArc([20, 23], 7, [0.0, 1.0], GOLD, 5),
                StrokePath(&[[24, 28], [37, 41]], GOLD, 5),
                StrokePath(&[[30, 34], [35, 29]], GOLD, 5),
                StrokePath(&[[35, 39], [40, 34]], GOLD, 5),
            ],
            &[
                FillRect([11, 7], [34, 42], LOCKED_FILL),
                StrokeRect([11, 7], [34, 42], LOCKED_STROKE, 2),
                StrokeArc([28, 26], 5, [0.5, 1.0], LOCKED_STROKE, 2),
                FillRect([21, 25], [14, 11], LOCKED_STROKE),
                FillRect([27, 29], [2, 4], LOCKED_FILL),
            ],
            &[
                FillRect([11, 7], [34, 42], "#193d36"),
                StrokeRect([11, 7], [34, 42], OPEN_STROKE, 2),
                StrokePath(&[[19, 28], [36, 28]], OPEN_STROKE, 2),
                StrokePath(&[[29, 20], [37, 28], [29, 36]], OPEN_STROKE, 2),
            ],
            &[
                FillCircle([28, 28], 16, "#78afff"),
                FillRect([24, 24], [8, 8], "#162945"),
                FillRect([22, 17], [12, 2], "#e4f0ff"),
            ],
            &[
                FillRect([13, 14], [30, 28], "#443355"),
                StrokePath(
                    &[
                        [13, 28],
                        [20, 14],
                        [36, 14],
                        [43, 28],
                        [37, 42],
                        [19, 42],
                        [13, 28],
                    ],
                    "#e3abfa",
                    3,
                ),
                FillRect([19, 24], [18, 5], "#e3abfa"),
                FillRect([25, 25], [6, 4], "#443355"),
            ],
        ],
        player_cell: 5,
        status_messages: &["Find the key.", "Exit open. Reach the exit.", "You won!"],
        failure_message: "The playtest could not start. Reload to try again.",
    },
    debugger: Debugger {
        drawer: "#playtest-debug",
        pause: "#playtest-pause",
        step: "#playtest-step",
        download: "#playtest-export",
        replay_download: "#playtest-export-replay",
        overlay: "#playtest-overlay",
        channels: "[data-playtest-trace-channel]",
        channel_attribute: "data-playtest-trace-channel",
        inspector: "#playtest-inspector",
        trace: "#playtest-trace",
        timing: "#playtest-timing",
        graph: "#playtest-timing-graph",
        feedback: "#playtest-debug-status",
        command: "#playtest-command",
        command_input: "#playtest-command-input",
        command_run: "#playtest-command-run",
        channel_names: &["Input", "Simulation", "Events", "Level", "Hitch", "Error"],
        phase_names: &["Input", "Simulate", "Publish", "Present", "Drain"],
        event_names: &[
            "Event",
            "Key collected",
            "Exit unlocked",
            "Completed",
            "Blocked by guard",
        ],
        player_kind: 1,
        pause_label: "Pause",
        resume_label: "Resume",
        pause_key: "p",
        step_key: ".",
        pause_first: "Pause before stepping.",
        command_help:
            "Commands: pause, resume, step, restart, trace, replay, channels <mask>, timing.",
        trace_filename: "room-one-trace.json",
        replay_filename: "forge-playtest-replay.json",
        timing_filename: "room-one-timing.json",
        trace_saved: "Trace JSON downloaded.",
        replay_saved: "Session replay downloaded.",
        timing_saved: "Timing JSON downloaded.",
        unavailable: "Debugging needs the current playtest bundle.",
        sample_capacity: 120,
        visible_trace_records: 12,
        budget_ms: 1000.0 / 60.0,
        budget_color: "#e5b271",
        sample_color: "#78afff",
        coordinate_color: "#cfddf1",
        event_color: "#ffd272",
        scopes: TimingScopes {
            advance: "Advance",
            snapshot: "Snapshot",
            paint: "Paint",
            frame: "Frame CPU",
        },
    },
};

pub fn javascript() -> String {
    forge_playtest_web::browser::javascript(&PLAYTEST)
}
