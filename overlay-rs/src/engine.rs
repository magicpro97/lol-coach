//! Spawns `python overlay_engine.py` and speaks its JSON-lines protocol.
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::log;

/// Credentials for one edge-tts WSS connection (signed by the edge_tts lib in Python).
#[derive(Clone, Debug)]
pub struct EdgeCreds {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub voice: String,
    pub rate: String,
}

#[derive(Default)]
struct CredSlot {
    seq: u64,
    value: Option<Result<EdgeCreds, String>>,
}

pub struct Engine {
    child: Child,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    creds: Arc<(Mutex<CredSlot>, Condvar)>,
}

/// Directory holding overlay_engine.py: $LOL_COACH_DIR, else walk up from the exe, else cwd.
pub fn find_engine_dir() -> Option<PathBuf> {
    if let Ok(d) = std::env::var("LOL_COACH_DIR") {
        let p = PathBuf::from(d);
        if p.join("overlay_engine.py").exists() {
            return Some(p);
        }
    }
    let mut starts = vec![];
    if let Ok(exe) = std::env::current_exe() {
        starts.push(exe);
    }
    if let Ok(cwd) = std::env::current_dir() {
        starts.push(cwd);
    }
    for s in starts {
        let mut cur: Option<&Path> = Some(s.as_path());
        while let Some(d) = cur {
            if d.join("overlay_engine.py").exists() {
                return Some(d.to_path_buf());
            }
            cur = d.parent();
        }
    }
    None
}

pub fn log_dir() -> PathBuf {
    let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap_or_else(|_| ".".into());
    let d = PathBuf::from(home).join("lol_coach_logs");
    let _ = std::fs::create_dir_all(&d);
    d
}

impl Engine {
    /// `on_msg` receives every JSON line except edge_token replies (those feed `edge_creds`).
    pub fn spawn(dir: &Path, rust_tts: bool, on_msg: Sender<Value>, wake: Arc<dyn Fn() + Send + Sync>) -> Result<Engine, String> {
        let python = std::env::var("LOL_COACH_PYTHON").unwrap_or_else(|_| "python".into());
        let errlog = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_dir().join("overlay_engine.log"))
            .map_err(|e| format!("log file: {e}"))?;
        let mut cmd = Command::new(&python);
        cmd.arg("-u").arg("overlay_engine.py");
        if rust_tts {
            cmd.arg("--tts=rust");
        }
        cmd.current_dir(dir)
            .env("PYTHONIOENCODING", "utf-8")
            .env("PYTHONUNBUFFERED", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(errlog));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS: the game keeps the CPU first
            cmd.creation_flags(0x0800_0000 | 0x0000_4000);
        }
        let mut child = cmd.spawn().map_err(|e| format!("không chạy được '{python}': {e}"))?;
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let stdin = Arc::new(Mutex::new(child.stdin.take()));
        let creds: Arc<(Mutex<CredSlot>, Condvar)> = Arc::default();
        let creds2 = creds.clone();
        std::thread::Builder::new()
            .name("engine-reader".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    let Ok(v) = serde_json::from_str::<Value>(&line) else {
                        log(&format!("[ENGINE] dòng không phải JSON: {line}"));
                        continue;
                    };
                    if v["type"] == "edge_token" {
                        let (m, cv) = &*creds2;
                        let mut slot = m.lock().unwrap();
                        slot.seq += 1;
                        slot.value = Some(parse_creds(&v));
                        cv.notify_all();
                        continue;
                    }
                    if on_msg.send(v).is_err() {
                        break;
                    }
                    wake();
                }
                let _ = on_msg.send(serde_json::json!({"type": "exit"}));
                wake();
            })
            .map_err(|e| e.to_string())?;
        log(&format!("[ENGINE] đã chạy {python} overlay_engine.py (pid {}) tts={}", child.id(), if rust_tts { "rust" } else { "python" }));
        Ok(Engine { child, stdin, creds })
    }

    pub fn send(&self, cmd: Value) {
        if let Some(w) = self.stdin.lock().unwrap().as_mut() {
            let _ = writeln!(w, "{cmd}").and_then(|_| w.flush());
        }
    }

    /// Handle that the TTS thread uses to fetch fresh WSS credentials.
    pub fn creds_source(&self) -> CredsSource {
        CredsSource { stdin: self.stdin.clone(), creds: self.creds.clone() }
    }

    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.send(serde_json::json!({"cmd": "quit"}));
        if let Some(w) = self.stdin.lock().unwrap().take() {
            drop(w);
        }
        let deadline = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
    }
}

#[derive(Clone)]
pub struct CredsSource {
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    creds: Arc<(Mutex<CredSlot>, Condvar)>,
}

impl CredsSource {
    pub fn fetch(&self, timeout: Duration) -> Result<EdgeCreds, String> {
        let (m, cv) = &*self.creds;
        let start_seq = m.lock().unwrap().seq;
        {
            let mut g = self.stdin.lock().unwrap();
            let w = g.as_mut().ok_or("engine đã dừng")?;
            writeln!(w, "{}", serde_json::json!({"cmd": "edge_token"})).and_then(|_| w.flush()).map_err(|e| e.to_string())?;
        }
        let deadline = Instant::now() + timeout;
        let mut slot = m.lock().unwrap();
        while slot.seq == start_seq {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("engine không trả token edge-tts".into());
            }
            slot = cv.wait_timeout(slot, left).unwrap().0;
        }
        slot.value.clone().unwrap_or_else(|| Err("trống".into()))
    }
}

fn parse_creds(v: &Value) -> Result<EdgeCreds, String> {
    if let Some(e) = v["error"].as_str() {
        return Err(e.to_string());
    }
    let url = v["url"].as_str().ok_or("thiếu url")?.to_string();
    let headers = v["headers"]
        .as_object()
        .map(|o| o.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
        .unwrap_or_default();
    Ok(EdgeCreds {
        url,
        headers,
        voice: v["voice"].as_str().unwrap_or("vi-VN-HoaiMyNeural").to_string(),
        rate: v["rate"].as_str().unwrap_or("+25%").to_string(),
    })
}
