use std::{error::Error, fmt};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiError {
    InvalidCatalog,
    InvalidReport,
    InvalidSelection,
    InvalidAction,
    InvalidClock,
    NotConnected,
    Busy,
    Limit,
}
impl fmt::Display for UiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidCatalog => "invalid catalog",
            Self::InvalidReport => "invalid report",
            Self::InvalidSelection => "selection not configured",
            Self::InvalidAction => "invalid action",
            Self::InvalidClock => "invalid clock",
            Self::NotConnected => "not connected",
            Self::Busy => "request already pending",
            Self::Limit => "UI limit exceeded",
        })
    }
}
impl Error for UiError {}

impl From<forge_ui::FrameError> for UiError {
    fn from(error: forge_ui::FrameError) -> Self {
        match error {
            forge_ui::FrameError::InvalidClock => Self::InvalidClock,
            forge_ui::FrameError::Limit => Self::Limit,
        }
    }
}
