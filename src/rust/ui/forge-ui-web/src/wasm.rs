//! Reusable bounded worker ABI plumbing for [`forge_ui::WasmModel`] state machines.
//!
//! All buffer handling in [`WasmWorkerCell`] is 100% memory-safe Rust: exported
//! pointer integers refer only to owned `Vec<u8>` input/output buffers, never to
//! caller-supplied pointers. Consumers expose the 6-symbol C ABI in their WASM
//! `cdylib` crate via [`export_wasm_worker!`].

use forge_ui::{BoundedFrameWriter, WasmModel};
use std::cell::RefCell;

struct WasmWorkerState<M> {
    model: M,
    input: Vec<u8>,
    output: Vec<u8>,
}

/// Owned, reentry-safe worker ABI state wrapping any [`WasmModel`].
pub struct WasmWorkerCell<M> {
    state: RefCell<WasmWorkerState<M>>,
}

impl<M: WasmModel> WasmWorkerCell<M> {
    pub fn new() -> Self {
        Self {
            state: RefCell::new(WasmWorkerState {
                model: M::default(),
                input: Vec::new(),
                output: Vec::new(),
            }),
        }
    }

    pub const fn abi_version() -> u32 {
        M::ABI_VERSION
    }

    /// Reserves an owned input buffer of `length` bytes and returns its pointer
    /// as a WASM `u32`, or `0` on invalid size or reentrant borrow.
    /// Reserving invalidates any previous input bytes.
    pub fn reserve_input(&self, length: u32) -> u32 {
        let Ok(mut s) = self.state.try_borrow_mut() else {
            return 0;
        };
        s.input.fill(0);
        s.input.clear();
        if length == 0 || length as usize > M::MAX_MESSAGE_BYTES {
            return 0;
        }
        s.input.resize(length as usize, 0);
        s.input.as_mut_ptr() as usize as u32
    }

    /// Processes the reserved input buffer into a bounded JSON output buffer.
    /// Returns `1` when output is ready, or `0` on reentry or output-limit failure.
    pub fn dispatch_input(&self) -> u32 {
        let Ok(mut s) = self.state.try_borrow_mut() else {
            return 0;
        };
        s.output.fill(0);
        s.output.clear();
        let input = serde_json::from_slice::<M::Input>(&s.input);
        s.input.fill(0);
        s.input.clear();
        let output = match input {
            Ok(input) => match s.model.dispatch_frame(input) {
                Ok(output) => output,
                Err(error) => s.model.error_output(error.to_string()),
            },
            Err(_) => s.model.error_output("invalid or oversized UI input".into()),
        };
        let mut writer = BoundedFrameWriter::new(M::MAX_MESSAGE_BYTES);
        if serde_json::to_writer(&mut writer, &output).is_err() {
            // The typed model remains bounded. No partially serialized effect is
            // exposed; callers must stop this instance after ABI failure.
            return 0;
        }
        s.output = writer.into_bytes();
        1
    }

    pub fn output_ptr(&self) -> u32 {
        self.state
            .try_borrow()
            .map(|s| s.output.as_ptr() as usize as u32)
            .unwrap_or(0)
    }

    pub fn output_len(&self) -> u32 {
        self.state
            .try_borrow()
            .map(|s| s.output.len() as u32)
            .unwrap_or(0)
    }

    pub fn release_output(&self) {
        if let Ok(mut s) = self.state.try_borrow_mut() {
            s.output.fill(0);
            s.output.clear();
        }
    }

    /// Native-friendly helper that drives one input frame through the same
    /// bounded JSON decode/dispatch/encode path as [`Self::dispatch_input`].
    pub fn dispatch_bytes(&self, bytes: &[u8]) -> Option<Vec<u8>> {
        if bytes.is_empty() || bytes.len() > M::MAX_MESSAGE_BYTES {
            return None;
        }
        {
            let Ok(mut s) = self.state.try_borrow_mut() else {
                return None;
            };
            s.input.fill(0);
            s.input.clear();
            s.input.extend_from_slice(bytes);
        }
        if self.dispatch_input() != 1 {
            return None;
        }
        let out = self.state.try_borrow().ok().map(|s| s.output.clone());
        self.release_output();
        out
    }
}

impl<M: WasmModel> Default for WasmWorkerCell<M> {
    fn default() -> Self {
        Self::new()
    }
}

/// Export the standard 6-symbol bounded WASM worker C ABI (`abi_version`,
/// `reserve_input`, `dispatch_input`, `output_ptr`, `output_len`,
/// `release_output`) backed by a [`forge_ui::WasmModel`] implementation.
///
/// Host order: `reserve_input(len)`, copy exactly `len` bytes through
/// `memory.buffer`, `dispatch_input()`, copy `output_ptr/output_len` bytes,
/// `release_output()`. Refresh JavaScript memory views after every call;
/// reentry returns `0` and never panics.
///
/// All buffer operations run inside safe Rust ([`WasmWorkerCell`]). The
/// `#[allow(unsafe_code)]` attributes apply only to exported linker names
/// (`#[no_mangle]`), so the invoking `cdylib` crate must use
/// `unsafe_code = "deny"` (rather than `"forbid"`).
#[macro_export]
macro_rules! export_wasm_worker {
    ($model:ty $(,)?) => {
        ::std::thread_local! {
            static FORGE_UI_WASM_STATE: $crate::wasm::WasmWorkerCell<$model> =
                $crate::wasm::WasmWorkerCell::new();
        }

        #[allow(unsafe_code)]
        #[no_mangle]
        pub extern "C" fn abi_version() -> u32 {
            $crate::wasm::WasmWorkerCell::<$model>::abi_version()
        }

        /// Returns zero on invalid size/reentry. Reserving invalidates previous input.
        #[allow(unsafe_code)]
        #[no_mangle]
        pub extern "C" fn reserve_input(length: u32) -> u32 {
            FORGE_UI_WASM_STATE.with(|cell| cell.reserve_input(length))
        }

        /// Processes one owned bounded message. Returns one if a JSON output is ready.
        #[allow(unsafe_code)]
        #[no_mangle]
        pub extern "C" fn dispatch_input() -> u32 {
            FORGE_UI_WASM_STATE.with(|cell| cell.dispatch_input())
        }

        #[allow(unsafe_code)]
        #[no_mangle]
        pub extern "C" fn output_ptr() -> u32 {
            FORGE_UI_WASM_STATE.with(|cell| cell.output_ptr())
        }

        #[allow(unsafe_code)]
        #[no_mangle]
        pub extern "C" fn output_len() -> u32 {
            FORGE_UI_WASM_STATE.with(|cell| cell.output_len())
        }

        #[allow(unsafe_code)]
        #[no_mangle]
        pub extern "C" fn release_output() {
            FORGE_UI_WASM_STATE.with(|cell| cell.release_output());
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_ui::{
        frame::{FrameError, InputFrame, OutputFrame},
        view::Tone,
        RenderView, ViewModel,
    };
    use serde::{Deserialize, Serialize};

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    enum CounterEvent {
        Increment {},
    }

    #[derive(Default)]
    struct CounterModel {
        count: u32,
    }

    impl RenderView for CounterModel {
        type View = ViewModel;

        fn render_view(&self) -> Self::View {
            let mut view = ViewModel::default();
            view.set_text("count", self.count.to_string(), Tone::Neutral);
            view
        }
    }

    impl WasmModel for CounterModel {
        const ABI_VERSION: u32 = 1;
        type Input = InputFrame<CounterEvent>;
        type Output = OutputFrame<ViewModel>;
        type Error = FrameError;

        fn dispatch_frame(&mut self, input: Self::Input) -> Result<Self::Output, Self::Error> {
            input.validate_clock()?;
            match input.event {
                CounterEvent::Increment {} => self.count += 1,
            }
            Ok(OutputFrame::view_only(self.render_view()))
        }

        fn error_output(&self, message: String) -> Self::Output {
            OutputFrame::with_error(self.render_view(), message)
        }
    }

    #[test]
    fn worker_cell_roundtrips_frames_and_rejects_bad_bounds() {
        let cell = WasmWorkerCell::<CounterModel>::new();
        assert_eq!(WasmWorkerCell::<CounterModel>::abi_version(), 1);
        assert_eq!(cell.reserve_input(0), 0);
        assert_eq!(
            cell.reserve_input((CounterModel::MAX_MESSAGE_BYTES + 1) as u32),
            0
        );

        let reply = cell
            .dispatch_bytes(br#"{"now_ms":10,"event":{"kind":"increment"}}"#)
            .expect("valid frame");
        let parsed: serde_json::Value = serde_json::from_slice(&reply).unwrap();
        assert_eq!(parsed["protocol_version"], 1);
        assert_eq!(parsed["error"], serde_json::Value::Null);
        assert_eq!(parsed["view"]["texts"][0]["text"], "1");
        assert_eq!(cell.output_len(), 0);

        let invalid = cell.dispatch_bytes(b"{not-json").expect("error envelope");
        let parsed: serde_json::Value = serde_json::from_slice(&invalid).unwrap();
        assert_eq!(parsed["error"], "invalid or oversized UI input");
    }
}
