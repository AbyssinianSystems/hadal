//! Throwaway test: apps as programs of their own that hadal starts and exchanges messages with.
//! What it found: `docs/app-process-spike.md`.

// `messages.rs` is also part of the apps, which name this crate.
extern crate self as app_process;

pub mod bench;
pub mod formats;
pub mod host;
pub mod link;
pub mod messages;
pub mod session;
pub mod window;
