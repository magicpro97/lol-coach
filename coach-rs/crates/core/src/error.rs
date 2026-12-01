//! One error type for the workspace. Python swallowed most errors (the poll loop must never die,
//! see `lol_coach.fetch_game_data` lines 239-253); in Rust, return `Result` and let `app` log + continue.

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("http: {0}")]
    Http(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("db: {0}")]
    Db(String),
    #[error("ocr: {0}")]
    Ocr(String),
    #[error("tts: {0}")]
    Tts(String),
    /// TTS voice is not vi-VN (hard constraint: Vietnamese voice only).
    #[error("giọng đọc không phải tiếng Việt: {0}")]
    NotVietnamese(String),
    #[error("not available: {0}")]
    Unavailable(String),
    /// Placeholder returned by phase-1 stubs.
    #[error("not ported yet: {0}")]
    NotPorted(&'static str),
}

pub type Result<T> = std::result::Result<T, Error>;
