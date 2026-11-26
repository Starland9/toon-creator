//! The IPC commands, one module per area (contracts/tauri-commands.md).
//!
//! A command validates its input and delegates to the engine: it holds no business rule. Each
//! module also exposes the plain function a command wraps, so that the logic is tested without a
//! window. Register new commands in `specta_builder()` (`lib.rs`).

pub mod episode;
pub mod series;
pub mod settings;
pub mod system;
