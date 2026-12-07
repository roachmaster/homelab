//! Generic worker ABI framing envelopes, bounds, and state-machine traits.

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    error::Error,
    fmt,
    io::{self, Write},
};

pub const PROTOCOL_VERSION: u16 = 1;
pub const MAX_MESSAGE_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_JS_INTEGER: u64 = 9_007_199_254_740_991;
pub const MAX_TEXT_BYTES: usize = 4096;
pub const MAX_FILTER_BYTES: usize = 256;

/// Validates a bounded ASCII identifier token (`[A-Za-z0-9._-]{1,128}`).
pub fn is_valid_token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// Generic framing or input-bound error returned by IDE-agnostic helpers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    InvalidClock,
    Limit,
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidClock => "invalid clock",
            Self::Limit => "UI limit exceeded",
        })
    }
}

impl Error for FrameError {}

/// Transport failure category reported by generated worker adapters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    Denied,
    Unavailable,
    Timeout,
    InvalidResponse,
    Limit,
    Cancelled,
}

/// Human-readable label for a transport [`FailureKind`].
pub fn failure_label(kind: FailureKind) -> &'static str {
    match kind {
        FailureKind::Denied => "Access denied",
        FailureKind::Unavailable => "Unavailable",
        FailureKind::Timeout => "Deadline expired (remote completion unknown)",
        FailureKind::InvalidResponse => "Invalid response",
        FailureKind::Limit => "Limit exceeded",
        FailureKind::Cancelled => "Stopped locally",
    }
}

/// Bounded worker input envelope: wall-clock timestamp paired with a typed event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputFrame<E> {
    pub now_ms: u64,
    pub event: E,
}

impl<E> InputFrame<E> {
    /// Checks that `now_ms` fits an exact JavaScript safe integer.
    pub fn validate_clock(&self) -> Result<u64, FrameError> {
        if self.now_ms > MAX_JS_INTEGER {
            Err(FrameError::InvalidClock)
        } else {
            Ok(self.now_ms)
        }
    }
}

/// Generic worker output envelope matching the wire shape consumed by generated
/// worker/main adapters (`protocol_version`, `view`, `effects`, `error`,
/// `has_workspace_work`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OutputFrame<V, Ef = ()> {
    pub protocol_version: u16,
    pub view: V,
    pub effects: Vec<Ef>,
    pub error: Option<String>,
    pub has_workspace_work: bool,
}

impl<V, Ef> OutputFrame<V, Ef> {
    pub fn new(view: V, effects: Vec<Ef>) -> Self {
        Self {
            protocol_version: PROTOCOL_VERSION,
            view,
            effects,
            error: None,
            has_workspace_work: false,
        }
    }

    pub fn view_only(view: V) -> Self {
        Self::new(view, Vec::new())
    }

    pub fn with_error(view: V, message: impl Into<String>) -> Self {
        Self {
            protocol_version: PROTOCOL_VERSION,
            view,
            effects: Vec::new(),
            error: Some(message.into()),
            has_workspace_work: false,
        }
    }
}

/// A pure UI model capable of projecting its current accepted state into a
/// serializable presentation view without side effects.
pub trait RenderView {
    type View: Serialize;

    fn render_view(&self) -> Self::View;
}

/// Pure UI state machine driven across the bounded WASM worker ABI.
///
/// Implementations remain runtime-free: no DOM, HTTP, filesystem, or async
/// dependencies. A WASM worker facade deserializes `Self::Input` from an owned
/// bounded buffer, calls [`WasmModel::dispatch_frame`] (or
/// [`WasmModel::error_output`] on decode/dispatch failure), and serializes
/// `Self::Output` into a [`BoundedFrameWriter`].
pub trait WasmModel: Default {
    /// Worker ABI version advertised by `abi_version()`.
    const ABI_VERSION: u32;

    /// Maximum wire payload size in bytes for input and output frames.
    const MAX_MESSAGE_BYTES: usize = MAX_MESSAGE_BYTES;

    /// Typed input frame decoded from JSON (typically [`InputFrame<Event>`]).
    type Input: DeserializeOwned;

    /// Typed output frame serialized to JSON (typically [`OutputFrame<View, Effect>`]
    /// or an application envelope exposing the same core wire fields).
    type Output: Serialize;

    /// Domain or validation error returned when a decoded input is rejected.
    type Error: fmt::Display;

    /// Apply one decoded input frame and return the resulting output frame.
    fn dispatch_frame(&mut self, input: Self::Input) -> Result<Self::Output, Self::Error>;

    /// Build a non-mutating output frame reporting a decode or dispatch failure.
    fn error_output(&self, message: String) -> Self::Output;
}

/// Bounded [`Write`] sink for serializing WASM output frames without exceeding
/// a configured byte limit.
#[derive(Debug)]
pub struct BoundedFrameWriter {
    bytes: Vec<u8>,
    limit: usize,
}

impl BoundedFrameWriter {
    pub fn new(limit: usize) -> Self {
        Self {
            bytes: Vec::new(),
            limit,
        }
    }

    pub fn with_default_limit() -> Self {
        Self::new(MAX_MESSAGE_BYTES)
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.bytes
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
}

impl Default for BoundedFrameWriter {
    fn default() -> Self {
        Self::with_default_limit()
    }
}

impl Write for BoundedFrameWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
            return Err(io::Error::other("output limit"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::{Tone, ViewModel};

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    enum DemoEvent {
        Ping {},
    }

    #[derive(Default)]
    struct DemoModel {
        pings: u32,
    }

    impl RenderView for DemoModel {
        type View = ViewModel;

        fn render_view(&self) -> Self::View {
            let mut view = ViewModel::default();
            view.set_text("counter", format!("pings: {}", self.pings), Tone::Neutral);
            view
        }
    }

    impl WasmModel for DemoModel {
        const ABI_VERSION: u32 = 1;
        type Input = InputFrame<DemoEvent>;
        type Output = OutputFrame<ViewModel>;
        type Error = FrameError;

        fn dispatch_frame(&mut self, input: Self::Input) -> Result<Self::Output, Self::Error> {
            input.validate_clock()?;
            match input.event {
                DemoEvent::Ping {} => self.pings += 1,
            }
            Ok(OutputFrame::view_only(self.render_view()))
        }

        fn error_output(&self, message: String) -> Self::Output {
            OutputFrame::with_error(self.render_view(), message)
        }
    }

    #[test]
    fn wasm_model_dispatches_and_enforces_clock_and_output_bounds() {
        let mut model = DemoModel::default();
        let frame: InputFrame<DemoEvent> =
            serde_json::from_str(r#"{"now_ms":42,"event":{"kind":"ping"}}"#).unwrap();
        let output = model.dispatch_frame(frame).unwrap();
        assert_eq!(output.protocol_version, PROTOCOL_VERSION);
        assert_eq!(output.view.texts[0].text, "pings: 1");

        let bad_clock = InputFrame {
            now_ms: MAX_JS_INTEGER + 1,
            event: DemoEvent::Ping {},
        };
        assert_eq!(
            model.dispatch_frame(bad_clock).unwrap_err(),
            FrameError::InvalidClock
        );

        let mut writer = BoundedFrameWriter::new(4);
        assert!(writer.write_all(b"1234").is_ok());
        assert!(writer.write_all(b"5").is_err());
        assert_eq!(writer.as_slice(), b"1234");
    }

    #[test]
    fn token_validation_accepts_bounded_ascii_only() {
        assert!(is_valid_token("node_1.alpha-2"));
        assert!(!is_valid_token(""));
        assert!(!is_valid_token(&"a".repeat(129)));
        assert!(!is_valid_token("bad/slash"));
    }
}
