//! Port of `logutil.py` (15 lines) + the file logger of overlay-rs `main.rs::log` (line 51).
//!
//! Hard constraint: every human log line starts with an ISO 8601 local timestamp with UTC offset,
//! seconds precision, e.g. `2026-11-30T14:05:09+07:00` (Python `ts()`, logutil.py line 8:
//! `datetime.now().astimezone().isoformat(timespec="seconds")`).
//!
//! Sinks: stderr (console builds) and `~/lol_coach_logs/<name>.log` (append). Logging must never
//! panic or block the game loop for long: errors writing the file are ignored.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::sync::{Mutex, OnceLock};

static FILE: OnceLock<Mutex<Option<File>>> = OnceLock::new();

/// Python `logutil.ts()`. Ported (trivial) so every crate can already log in the right format.
pub fn ts() -> String {
    chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%:z").to_string()
}

/// Open `~/lol_coach_logs/<name>.log` for appending; call once at start-up from `app`.
/// Before init (or if the file cannot be opened) lines go to stderr only.
pub fn init(name: &str) {
    let dir = lc_core::paths::log_dir();
    let _ = std::fs::create_dir_all(&dir);
    let f = OpenOptions::new().create(true).append(true).open(dir.join(format!("{name}.log"))).ok();
    let _ = FILE.set(Mutex::new(f));
    install_panic_hook();
}

/// Release profile của workspace dùng `panic = "abort"` (Cargo.toml gốc): Drop không chạy và panic ở BẤT KỲ luồng
/// nào kết thúc cả tiến trình. Hook này ghi lý do + vị trí + backtrace (dòng ISO) vào file log TRƯỚC khi abort,
/// không chờ khoá file (panic có thể xảy ra khi đang giữ khoá). Gọi tự động từ `init`; gọi lại cũng vô hại.
pub fn install_panic_hook() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        std::panic::set_hook(Box::new(|info| {
            let th = std::thread::current();
            let msg = info.payload_as_str().unwrap_or("<payload không phải chuỗi>");
            let loc = info.location().map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column())).unwrap_or_else(|| "?".into());
            log_nowait(&format!("[PANIC] luồng '{}' panic tại {loc}: {msg}", th.name().unwrap_or("?")));
            let bt = std::backtrace::Backtrace::force_capture().to_string();
            for l in bt.lines().take(40) {
                log_nowait(&format!("[PANIC]   {l}"));
            }
            if cfg!(panic = "abort") {
                log_nowait("[PANIC] panic = abort -> tiến trình thoát ngay");
            }
        }));
    });
}

fn log_nowait(msg: &str) {
    let line = format!("{} {}", ts(), msg);
    eprintln!("{line}");
    if let Some(m) = FILE.get() {
        if let Ok(mut g) = m.try_lock() {
            if let Some(f) = g.as_mut() {
                let _ = writeln!(f, "{line}");
                let _ = f.flush();
            }
        }
    }
}

/// Python `logutil.log(msg)`: `"{ts()} {msg}"` to the console and the log file.
pub fn log(msg: &str) {
    let line = format!("{} {}", ts(), msg);
    eprintln!("{line}");
    if let Some(m) = FILE.get() {
        if let Ok(mut g) = m.lock() {
            if let Some(f) = g.as_mut() {
                let _ = writeln!(f, "{line}");
            }
        }
    }
}

/// `log!("x {}", y)` == `lc_log::log(&format!(...))`.
#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => { $crate::log(&format!($($arg)*)) };
}

#[cfg(test)]
mod tests {
    #[test]
    fn ts_is_iso8601_with_offset() {
        let t = super::ts();
        // 2026-11-30T14:05:09+07:00
        assert_eq!(t.len(), 25, "{t}");
        assert_eq!(&t[10..11], "T");
        assert!(matches!(&t[19..20], "+" | "-"), "{t}");
        assert_eq!(&t[22..23], ":");
    }
}
