//! Process stdio factory and registrar binding for the console client.
use super::stream::StreamConsole;
use forge_core::bootstrap::PreparedGroup;
use forge_core::provider::Factory;
use std::{convert::Infallible, io};

pub type StdioConsole =
    StreamConsole<io::StdinLock<'static>, io::StdoutLock<'static>, io::StderrLock<'static>>;

pub struct StdioFactory;

impl Factory<StdioConsole> for StdioFactory {
    type Error = Infallible;

    fn create(&self) -> Result<StdioConsole, Self::Error> {
        Ok(StreamConsole::new(
            io::stdin().lock(),
            io::stdout().lock(),
            io::stderr().lock(),
        ))
    }
}

pub fn register_stdio(
) -> Result<PreparedGroup<StdioFactory>, forge_core::bootstrap::RegistrationError> {
    PreparedGroup::new("terminal.stdio", &["terminal.console"], &[], StdioFactory)
}
