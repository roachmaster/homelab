/// Maximum session input bytes, excluding a trailing LF or CRLF.
pub const MAX_LINE_BYTES: usize = 4096;

#[derive(Debug, PartialEq, Eq)]
pub enum ConsoleRequest {
    ReadLine,
    WriteOut(String),
    WriteErr(String),
}
#[derive(Debug, PartialEq, Eq)]
pub enum InputLine {
    Line(String),
    End,
    Rejected(&'static str),
}
#[derive(Debug, PartialEq, Eq)]
pub enum ConsoleResponse {
    Input(InputLine),
    Written,
}
