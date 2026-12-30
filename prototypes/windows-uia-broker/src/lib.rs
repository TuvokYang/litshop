//! Isolated test/build harness for the unmounted Windows CUA adapter.
//! The production CUA crate does not register this module before native acceptance.
#[path = "../../../crates/litshop-cua/src/windows/mod.rs"]
mod adapter;
pub use adapter::*;
