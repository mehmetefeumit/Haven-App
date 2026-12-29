//! Flutter-Rust bridge wrapper for haven-core.

// Allow unsafe in generated FFI code
#![allow(clippy::not_unsafe_ptr_arg_deref)]
// Allow frb macro cfg attribute
#![allow(unexpected_cfgs)]

// RED DRILL (never merged): only `cargo check` for the Mac fails. An error for iOS
// would fail the app's own build too, and hide the probe after it.
#[cfg(target_os = "macos")]
compile_error!("RED DRILL");

pub mod api;

// Test-only in-memory keyring backend. Compiled exclusively in debug builds
// — release callers see only the stub in `api.rs` that returns an error.
#[cfg(debug_assertions)]
mod test_keyring;

// Re-export location types from haven-core
pub use haven_core::location;

mod frb_generated;
pub use frb_generated::*;
