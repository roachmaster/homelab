//! WebAssembly interface for the local playtest room.
//!
//! The lint allowances apply only to linker export names. All calls use
//! ordinary Rust references. The browser reads producer-owned byte buffers
//! and fills bounded asset uploads allocated by Rust. It supplies no addresses.

mod abi;
mod asset;
mod collision;
mod level;
mod replay;
mod wire;
