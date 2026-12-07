//! Cook a generation of Scout assets or export a pixel-art recipe.
use std::process::ExitCode;

fn main() -> ExitCode {
    forge_game_scout::cook::cli::main_entry()
}
