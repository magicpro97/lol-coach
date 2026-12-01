//! League Client (LCU) access, GET only. Python sources:
//! - `draft_coach.py` lines 709-812: `LOCKFILE_CANDIDATES`, `LcuClient` (GET-only by design,
//!   test `test_never_write_get_only`), `_parse_cmdline`, `_process_cmdlines`,
//!   `_install_dirs_from_riot_metadata`, `discover_credentials`;
//! - `lol_coach.py` lines 444-460 (`LCU_LOCKFILES`, `_lcu_get`) and 703-723 (`champ_select_tip`:
//!   reads `/lol-champ-select/v1/session` + `/lol-game-data/assets/v1/champion-summary.json`).
//!
//! The two Python discovery paths are merged here; `lc-draft` and `lc-coach` both use this client.
//! Python never used the LCU websocket, so there is none here either (polling GET only).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

/// Lockfile paths tried in order (union of `draft_coach.LOCKFILE_CANDIDATES` and
/// `lol_coach.LCU_LOCKFILES`). Lockfile format: `name:pid:port:password:protocol`.
pub const LOCKFILE_CANDIDATES: &[&str] = &[
    r"F:\Game\Riot Games\League of Legends\lockfile",
    r"F:\Games\Riot Games\League of Legends\lockfile",
    r"C:\Riot Games\League of Legends\lockfile",
    r"D:\Riot Games\League of Legends\lockfile",
    r"E:\Riot Games\League of Legends\lockfile",
    r"C:\Program Files\Riot Games\League of Legends\lockfile",
    r"D:\Garena\Games\32787\LeagueClient\lockfile",
];

/// Python `LcuClient.get(path, timeout=2.0)`.
const LCU_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LcuCredentials {
    pub port: String,
    pub token: String,
    /// Where they came from (for logs): "LeagueClientUx command line" | "lockfile <path>".
    pub source: String,
}

/// Python `_parse_cmdline` (draft_coach line 750): `--app-port="?(\d+)` and
/// `--remoting-auth-token="?([\w\-]+)` from a LeagueClientUx command line. Test: `test_cmdline_parse`.
pub fn parse_cmdline(cmd: &str) -> Option<(String, String)> {
    static RE: OnceLock<(regex::Regex, regex::Regex)> = OnceLock::new();
    let (port_re, tok_re) = RE.get_or_init(|| {
        (
            regex::Regex::new(r#"--app-port="?(\d+)"#).expect("port regex"),
            regex::Regex::new(r#"--remoting-auth-token="?([\w\-]+)"#).expect("token regex"),
        )
    });
    let port = port_re.captures(cmd)?.get(1)?.as_str().to_string();
    let tok = tok_re.captures(cmd)?.get(1)?.as_str().to_string();
    Some((port, tok))
}

/// Python `_process_cmdlines` (line 756): command lines of running `LeagueClientUx.exe`.
/// Python shells out to PowerShell/wmic (slow, 8 s timeout). Rust port: use the Toolhelp/WMI API
/// or `NtQueryInformationProcess`; must not spawn a console window. Called rarely (champ select).
/// Only lines containing `--app-port` are returned (same filter as Python).
pub fn process_cmdlines() -> Vec<String> {
    #[cfg(windows)]
    {
        win::league_ux_cmdlines().into_iter().filter(|l| l.contains("--app-port")).collect()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

#[cfg(windows)]
mod win {
    use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, ProcessCommandLineInformation};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, UNICODE_STRING};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    const TARGET: &str = "leagueclientux.exe";

    struct Handle(HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: the handle came from a successful Win32 call and is closed exactly once.
            unsafe { CloseHandle(self.0) };
        }
    }

    fn pids() -> Vec<u32> {
        let mut out = Vec::new();
        // SAFETY: plain Toolhelp enumeration; the entry struct is sized via dwSize.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE || snap.is_null() {
                return out;
            }
            let snap = Handle(snap);
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut ok = Process32FirstW(snap.0, &mut e);
            while ok != 0 {
                let n = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                if String::from_utf16_lossy(&e.szExeFile[..n]).eq_ignore_ascii_case(TARGET) {
                    out.push(e.th32ProcessID);
                }
                ok = Process32NextW(snap.0, &mut e);
            }
        }
        out
    }

    /// `ProcessCommandLineInformation` (Windows 8.1+): a UNICODE_STRING followed by its buffer.
    fn cmdline(pid: u32) -> Option<String> {
        // SAFETY: buffer is u64-aligned and sized from the length NtQueryInformationProcess asks
        // for; the returned UNICODE_STRING points inside that buffer and is read before it drops.
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None; // elevated client or gone: WMI from a normal user fails the same way
            }
            let h = Handle(h);
            let mut need: u32 = 0;
            NtQueryInformationProcess(h.0, ProcessCommandLineInformation, std::ptr::null_mut(), 0, &mut need);
            if need == 0 || need > 1 << 20 {
                return None;
            }
            let mut buf = vec![0u64; (need as usize).div_ceil(8)];
            let st = NtQueryInformationProcess(
                h.0,
                ProcessCommandLineInformation,
                buf.as_mut_ptr().cast(),
                (buf.len() * 8) as u32,
                &mut need,
            );
            if st < 0 {
                return None;
            }
            let us = &*(buf.as_ptr() as *const UNICODE_STRING);
            if us.Buffer.is_null() || us.Length == 0 {
                return None;
            }
            let s = std::slice::from_raw_parts(us.Buffer, us.Length as usize / 2);
            Some(String::from_utf16_lossy(s))
        }
    }

    pub fn league_ux_cmdlines() -> Vec<String> {
        pids().into_iter().filter_map(cmdline).collect()
    }
}

/// `Path.resolve()` without the `\\?\` prefix `std::fs::canonicalize` adds on Windows (Python's
/// resolve returns `C:\...`; the prefix would also defeat the case-insensitive de-duplication).
fn resolve(p: &Path) -> PathBuf {
    match std::fs::canonicalize(p) {
        Ok(c) => {
            let s = c.to_string_lossy();
            match s.strip_prefix(r"\\?\") {
                Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
                _ => c,
            }
        }
        Err(_) => p.to_path_buf(),
    }
}

/// Python `_install_dirs_from_riot_metadata` (line 776): `%PROGRAMDATA%\Riot Games\RiotClientInstalls.json`
/// `associated_client` keys (skip Teamfight Tactics) + `\lockfile`.
pub fn install_dirs_from_riot_metadata() -> Vec<PathBuf> {
    let base = std::env::var_os("PROGRAMDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    install_dirs_from(&base.join("Riot Games").join("RiotClientInstalls.json"))
}

fn install_dirs_from(meta: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(text) = std::fs::read_to_string(meta) else { return out };
    let Ok(data) = serde_json::from_str::<serde_json::Value>(&text) else { return out };
    let Some(clients) = data.get("associated_client").and_then(|v| v.as_object()) else { return out };
    for key in clients.keys() {
        let d = PathBuf::from(key.replace('/', std::path::MAIN_SEPARATOR_STR));
        if d.to_string_lossy().to_lowercase().contains("teamfight") {
            continue;
        }
        out.push(if d.exists() { resolve(&d).join("lockfile") } else { d.join("lockfile") });
    }
    out
}

/// Read one lockfile (`name:pid:port:password:protocol`) -> credentials, or `None` if it is
/// missing/unreadable/short. Shared by [`discover_credentials`] and `lol_coach.champ_select_tip`.
pub fn read_lockfile(path: &Path) -> Option<LcuCredentials> {
    let text = std::fs::read_to_string(path).ok()?;
    let parts: Vec<&str> = text.trim().split(':').collect();
    if parts.len() < 5 {
        return None;
    }
    Some(LcuCredentials {
        port: parts[2].to_string(),
        token: parts[3].to_string(),
        source: format!("lockfile {}", path.display()),
    })
}

/// Python `discover_credentials` (line 790): process command lines first, then lockfiles
/// (`extra` + metadata dirs + [`LOCKFILE_CANDIDATES`]), de-duplicated case-insensitively.
/// Test: `test_lockfile_fallback`.
pub fn discover_credentials(extra_lockfiles: &[PathBuf]) -> Vec<LcuCredentials> {
    let mut found: Vec<LcuCredentials> = process_cmdlines()
        .iter()
        .filter_map(|c| parse_cmdline(c))
        .map(|(port, token)| LcuCredentials { port, token, source: "LeagueClientUx command line".into() })
        .collect();
    found.extend(lockfile_credentials(extra_lockfiles, install_dirs_from_riot_metadata()));
    found
}

fn lockfile_credentials(extra: &[PathBuf], meta_dirs: Vec<PathBuf>) -> Vec<LcuCredentials> {
    let mut found = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let all = extra.iter().cloned().chain(meta_dirs).chain(LOCKFILE_CANDIDATES.iter().map(PathBuf::from));
    for lf in all {
        if !seen.insert(lf.to_string_lossy().to_lowercase()) {
            continue;
        }
        if let Some(c) = read_lockfile(&lf) {
            found.push(c);
        }
    }
    found
}

/// GET-only LCU client (Python `draft_coach.LcuClient`, line 720). There is deliberately no
/// method for any other HTTP verb (Python asserts `req.get_method() == "GET"`).
pub struct LcuClient {
    pub creds: LcuCredentials,
    client: reqwest::blocking::Client,
    /// `https://127.0.0.1:<port>`; only [`LcuClient::with_base_url`] (mock servers) changes it.
    base: String,
}

impl LcuClient {
    /// Basic auth `riot:<token>`, accept invalid certs, 2 s timeout.
    pub fn new(creds: LcuCredentials) -> lc_core::Result<Self> {
        let base = format!("https://127.0.0.1:{}", creds.port);
        Self::with_base_url(creds, &base)
    }

    /// Same client against another origin (e.g. `http://127.0.0.1:<port>` of a mock server in
    /// tests; Python injected an `opener` for the same purpose).
    pub fn with_base_url(creds: LcuCredentials, base: &str) -> lc_core::Result<Self> {
        let client = reqwest::blocking::Client::builder()
            .danger_accept_invalid_certs(true)
            .timeout(LCU_TIMEOUT)
            .build()
            .map_err(|e| lc_core::Error::Http(e.to_string()))?;
        Ok(Self { creds, client, base: base.trim_end_matches('/').to_string() })
    }

    /// Python `LcuClient.get` (line 730): JSON body or `None` on any error (connection, timeout,
    /// HTTP >= 400, bad JSON). A JSON `null` body is `None` too (Python `json.loads("null")`).
    pub fn get(&self, path: &str) -> Option<serde_json::Value> {
        let resp = self
            .client
            .get(format!("{}{}", self.base, path))
            .basic_auth("riot", Some(&self.creds.token))
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let body = resp.bytes().ok()?;
        match serde_json::from_slice::<serde_json::Value>(&body).ok()? {
            serde_json::Value::Null => None,
            v => Some(v),
        }
    }

    /// Python `LcuClient.discover` (line 742): first credentials whose
    /// `/lol-gameflow/v1/gameflow-phase` answers.
    pub fn discover(extra_lockfiles: &[PathBuf]) -> Option<LcuClient> {
        discover_credentials(extra_lockfiles)
            .into_iter()
            .filter_map(|c| LcuClient::new(c).ok())
            .find(|c| c.get("/lol-gameflow/v1/gameflow-phase").is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[test]
    fn test_cmdline_parse() {
        let cmd = r#""C:/x/LeagueClientUx.exe" "--riotclient-auth-token=abc" "--app-port=52180" "--remoting-auth-token=Zx_9-q" "--install-directory=F:/Game""#;
        assert_eq!(parse_cmdline(cmd), Some(("52180".into(), "Zx_9-q".into())));
        assert_eq!(parse_cmdline("nothing"), None);
    }

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lc-api-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn test_lockfile_fallback() {
        let d = tmp_dir("lockfile");
        let lf = d.join("lockfile");
        std::fs::write(&lf, "LeagueClient:1:4242:secret:https").unwrap();
        let want = LcuCredentials { port: "4242".into(), token: "secret".into(), source: format!("lockfile {}", lf.display()) };
        assert!(discover_credentials(&[lf.clone()]).contains(&want));
        // same path twice (different case) is read once
        let upper = PathBuf::from(lf.to_string_lossy().to_uppercase());
        let found = lockfile_credentials(&[lf.clone(), upper], Vec::new());
        assert_eq!(found.iter().filter(|c| c.port == "4242").count(), 1);
        // short lockfile is ignored
        std::fs::write(&lf, "LeagueClient:1:4242").unwrap();
        assert_eq!(read_lockfile(&lf), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn metadata_skips_tft() {
        let d = tmp_dir("meta");
        let meta = d.join("RiotClientInstalls.json");
        std::fs::write(
            &meta,
            r#"{"associated_client":{"Z:/nope/League of Legends/":"x","Z:/nope/Teamfight Tactics/":"y"}}"#,
        )
        .unwrap();
        let dirs = install_dirs_from(&meta);
        assert_eq!(dirs.len(), 1);
        assert!(dirs[0].ends_with("lockfile"));
        assert!(dirs[0].to_string_lossy().contains("League of Legends"));
        assert!(install_dirs_from(&d.join("missing.json")).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Mock LCU: records each request line + Authorization header, answers `body`.
    fn mock(body: &'static str, seen: Arc<Mutex<Vec<String>>>) -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { continue };
                let mut req = Vec::new();
                let mut buf = [0u8; 4096];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => req.extend_from_slice(&buf[..n]),
                    }
                }
                let text = String::from_utf8_lossy(&req).to_string();
                seen.lock().unwrap().push(text);
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        port
    }

    fn creds(port: u16) -> LcuCredentials {
        LcuCredentials { port: port.to_string(), token: "tok".into(), source: "test".into() }
    }

    #[test]
    fn test_never_write_get_only() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let port = mock(r#""ChampSelect""#, seen.clone());
        let c = LcuClient::with_base_url(creds(port), &format!("http://127.0.0.1:{port}")).unwrap();
        assert_eq!(c.get("/lol-gameflow/v1/gameflow-phase"), Some(serde_json::json!("ChampSelect")));
        let reqs = seen.lock().unwrap().clone();
        assert!(!reqs.is_empty());
        for r in &reqs {
            assert!(r.starts_with("GET /lol-gameflow/v1/gameflow-phase "), "{r}");
            // riot:tok
            assert!(r.to_lowercase().contains("authorization: basic cmlvdDp0b2s=".to_lowercase().as_str()), "{r}");
        }
        // the source has no write verbs: no reqwest builder other than `.get(`
        let src = include_str!("lcu.rs");
        for verb in ["post", "put", "patch", "delete", "head", "request", "body"] {
            let pat = format!(".{verb}(");
            assert!(!src.contains(&pat), "{pat}");
        }
    }

    #[test]
    fn get_none_on_null_and_refused() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let port = mock("null", seen);
        let c = LcuClient::with_base_url(creds(port), &format!("http://127.0.0.1:{port}/")).unwrap();
        assert_eq!(c.get("/x"), None);
        let dead = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let c = LcuClient::with_base_url(creds(dead), &format!("http://127.0.0.1:{dead}")).unwrap();
        assert_eq!(c.get("/x"), None);
    }
}
