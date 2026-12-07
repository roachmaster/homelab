//! Synchronous terminal I/O boundary. Requests contain already prepared text.

mod request;
mod stdio;
mod stream;

pub use request::{ConsoleRequest, ConsoleResponse, InputLine, MAX_LINE_BYTES};
pub use stdio::{register_stdio, StdioConsole, StdioFactory};
pub use stream::StreamConsole;
