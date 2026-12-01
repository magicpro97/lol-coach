//! `lc-api`: the only network code that talks to the game / League client.
//!
//! - [`live`]: Live Client Data API, polled every 0.5 s in game (Python `lol_coach.fetch_game_data`).
//! - [`lcu`]: League Client (champ select), GET only (Python `draft_coach.LcuClient`,
//!   `lol_coach._lcu_get` / `champ_select_tip`).
//!
//! Rules (FPS / robustness):
//! - blocking `reqwest` with rustls, self-signed localhost certs accepted (Riot's cert);
//! - short timeouts: 0.3 s TCP probe while the API is down, 2 s per request while up;
//! - never panic, never retry in a loop: return `None`/`Err` and let the caller poll again;
//! - one shared `reqwest::blocking::Client` per endpoint (keep-alive, no per-poll TLS handshake).
//! - no LCU websocket: the Python code only polled GET endpoints.

pub mod lcu;
pub mod live;

pub use lcu::{discover_credentials, read_lockfile, LcuClient, LcuCredentials};
pub use live::LiveClient;
