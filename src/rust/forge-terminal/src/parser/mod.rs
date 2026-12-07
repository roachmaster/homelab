//! Startup options, typed command decoding, session grammar, and text escaping.

mod command;
mod options;
mod session;
mod text;

pub use command::decode;
pub use options::{parse_options, Mode, Options};
pub use session::{decode_session, session_arguments};
pub use text::{quote_os, safe_text};
