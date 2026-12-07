//! Opt-in IDE transport adapter. JSON is private here; the capability sees typed
//! calls/reports only. Serialization is capped while writing; decoded reports are
//! validated before acceptance. Trusted callbacks/source parsing are not preempted.
mod client;
mod codec;
mod report;

pub use client::{register_ide_client, HttpsIdeClient, IdeClientConfig, IdeClientFactory};
pub use codec::{IdeCodec, MAX_JSON_NESTING};
