//! Portable, IDE-agnostic UI view-model contracts, worker framing envelopes,
//! bounded pagination plumbing, and sanitized Markdown rendering.
//! No filesystem, DOM, HTTP, TLS, asynchronous runtime, or JSON value state.

pub mod frame;
pub mod markdown;
pub mod paging;
pub mod view;

pub use frame::{
    failure_label, is_valid_token, BoundedFrameWriter, FailureKind, FrameError, InputFrame,
    OutputFrame, RenderView, WasmModel, MAX_FILTER_BYTES, MAX_JS_INTEGER, MAX_MESSAGE_BYTES,
    MAX_TEXT_BYTES, PROTOCOL_VERSION,
};
pub use markdown::{render_markdown, render_markdown_file};
pub use paging::{
    included_ancestors, json_text_bytes, page_rows, row_cost, BoundedQuery, RowPage, RowWindow,
    LIST_BYTE_BUDGET, PAGE_ROWS,
};
pub use view::{ViewModel, ViewModelBindings};
