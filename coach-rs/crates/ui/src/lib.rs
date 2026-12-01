//! `lc-ui`: the overlay window. Merge of overlay-rs `main.rs` (App, 480 lines) and `win.rs`
//! (227 lines); port AFTER the overlay-rs worker finishes (do not edit overlay-rs from here).
//!
//! Differences vs overlay-rs: no child process. The UI receives [`lc_core::EngineEvent`] from an
//! in-process channel and sends [`lc_core::Command`] back (was JSON over the Python engine's
//! stdin/stdout, overlay-rs `engine.rs`, which disappears).
//!
//! HARD CONSTRAINTS (keep every one from overlay-rs):
//! - hidden from screen capture: `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` (win.rs `apply_affinity`);
//! - only the header strip is interactive; the rest is click-through (`WS_EX_TRANSPARENT |
//!   WS_EX_LAYERED | WS_EX_NOACTIVATE`, header hit-test via the low-level mouse hook, win.rs
//!   `set_header_rect`/`hook_thread`); right mouse button always passes through to the game;
//! - never steals focus (`with_active(false)`, no taskbar entry, always on top);
//! - FPS: repaint only on new events/hover (`ctx.request_repaint()` from the channel waker,
//!   no continuous repaint), light GL surface (no MSAA/depth/stencil), process priority
//!   BELOW_NORMAL (set in `app`), fonts installed once (Vietnamese glyphs).
//! - display only: spans highlight item/champion/objective/spell (`Tip::spans`); text unchanged.

pub mod win;

use lc_core::{Command, EngineEvent};
use std::sync::mpsc::{Receiver, Sender};

/// Window/look constants from overlay-rs main.rs (W 560, H 400, fonts 18/21/12/17/15, MAX_TIPS 60).
pub const MAX_TIPS: usize = 60;
pub const WIDTH: f32 = 560.0;
pub const HEIGHT: f32 = 400.0;

/// Channels between engine and UI. `wake` is set by the UI so the engine can request a repaint
/// after sending events (overlay-rs passed `ctx.request_repaint` into Engine::spawn).
pub struct UiLink {
    pub events: Receiver<EngineEvent>,
    pub commands: Sender<Command>,
}

/// Run the overlay on the CURRENT (main) thread until closed. `on_ctx` receives a repaint waker
/// once the egui context exists. Port of overlay-rs `main()` options + `App`.
pub fn run(_link: UiLink, _on_ctx: Box<dyn FnOnce(Box<dyn Fn() + Send + Sync>) + Send>) -> lc_core::Result<()> {
    let _ = eframe::NativeOptions::default;
    todo!("move overlay-rs main.rs App/update + NativeOptions here")
}
