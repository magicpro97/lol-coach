//! Live Client Data API poller. Python: `lol_coach.py` lines 37-41 (constants), 205-207 (SSL
//! context without verification), 228-253 (`_api_port_open`, `fetch_game_data`); also
//! `aram_mayhem.fetch_live` (line 1168, same endpoint, 2 s timeout).

use std::net::{SocketAddr, TcpStream, ToSocketAddrs};

use lc_core::{Config, GameSnapshot};

/// Stateful poller: remembers whether the API was up (Python global `_API_UP`, line 236).
pub struct LiveClient {
    client: reqwest::blocking::Client,
    cfg: Config,
    /// Python `_API_UP`: while false, probe the TCP port first (0.3 s) before the HTTP request.
    api_up: bool,
    /// Host:port of `cfg.api_url` (Python hard-codes `("127.0.0.1", 2999)`; same thing by default).
    probe_addr: Option<SocketAddr>,
}

/// `https://127.0.0.1:2999/...` -> `127.0.0.1:2999`. Resolved once at construction (an IP literal,
/// so no DNS on the poll path).
fn probe_addr_of(url: &str) -> Option<SocketAddr> {
    let u = reqwest::Url::parse(url).ok()?;
    let host = u.host_str()?.trim_start_matches('[').trim_end_matches(']').to_string();
    let port = u.port_or_known_default()?;
    (host.as_str(), port).to_socket_addrs().ok()?.next()
}

impl LiveClient {
    /// Build the HTTP client: rustls, `danger_accept_invalid_certs(true)` (Riot self-signed cert,
    /// Python `CERT_NONE` line 207), `timeout = cfg.api_read_timeout`, keep-alive on.
    pub fn new(cfg: Config) -> lc_core::Result<Self> {
        let client = reqwest::blocking::Client::builder()
            .danger_accept_invalid_certs(true)
            .timeout(cfg.api_read_timeout)
            .connect_timeout(cfg.api_connect_timeout)
            .build()
            .map_err(|e| lc_core::Error::Http(e.to_string()))?;
        let probe_addr = probe_addr_of(&cfg.api_url);
        Ok(Self { client, cfg, api_up: false, probe_addr })
    }

    /// Python `_api_port_open` (line 228): `socket.create_connection(("127.0.0.1", 2999), 0.3)`.
    /// Windows retries a refused localhost connect for ~2 s, so this fast probe gates the request.
    pub fn port_open(&self) -> bool {
        match self.probe_addr {
            Some(addr) => TcpStream::connect_timeout(&addr, self.cfg.api_connect_timeout).is_ok(),
            None => false,
        }
    }

    /// Python `fetch_game_data` (line 239). Behaviour to keep:
    /// - if `!api_up` and `!port_open()` -> `None` without an HTTP request;
    /// - GET `cfg.api_url`, parse JSON -> `Some(snapshot)`, set `api_up = true`;
    /// - ANY error (refused, timeout, RemoteDisconnected at game end, bad JSON, HTTP 404 while
    ///   loading) -> `api_up = false`, `None`. Never panics; the poll loop must never die.
    pub fn fetch(&mut self) -> Option<GameSnapshot> {
        // ponytail: only probe while the API was down; in game the single request keeps its 2 s timeout
        if !self.api_up && !self.port_open() {
            return None;
        }
        match self.request() {
            Some(s) => {
                self.api_up = true;
                Some(s)
            }
            None => {
                self.api_up = false;
                None
            }
        }
    }

    fn request(&self) -> Option<GameSnapshot> {
        let resp = self.client.get(&self.cfg.api_url).send().ok()?;
        // urllib raises HTTPError for >= 400 (e.g. 404 while the game is loading)
        if !resp.status().is_success() {
            return None;
        }
        let body = resp.bytes().ok()?;
        let v: serde_json::Value = serde_json::from_slice(&body).ok()?;
        GameSnapshot::from_value(v).ok()
    }

    pub fn api_up(&self) -> bool {
        self.api_up
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    fn cfg_for(url: String) -> lc_core::Config {
        lc_core::Config { api_url: url, ..lc_core::Config::default() }
    }

    /// A port nothing listens on (bound, then released).
    fn closed_port() -> u16 {
        TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
    }

    /// Minimal one-shot-per-connection HTTP server answering `status` + `body`.
    fn serve(status: &'static str, body: &'static str, conns: usize) -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming().take(conns) {
                let Ok(mut s) = s else { continue };
                let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 4096];
                let mut req = Vec::new();
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => req.extend_from_slice(&buf[..n]),
                    }
                }
                if req.is_empty() {
                    continue; // the port probe: connect + close
                }
                let _ = write!(
                    s,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        port
    }

    #[test]
    fn fetch_returns_none_when_port_closed_fast() {
        // Python behaviour: no game -> None within ~0.3 s (API_CONNECT_TIMEOUT), not 2 s.
        let url = format!("https://127.0.0.1:{}/liveclientdata/allgamedata", closed_port());
        let mut c = super::LiveClient::new(cfg_for(url)).unwrap();
        let t0 = Instant::now();
        assert!(c.fetch().is_none());
        assert!(!c.api_up());
        assert!(t0.elapsed().as_millis() < 1000);
    }

    #[test]
    fn default_probe_targets_2999() {
        let c = super::LiveClient::new(lc_core::Config::default()).unwrap();
        assert_eq!(c.probe_addr, Some("127.0.0.1:2999".parse().unwrap()));
    }

    #[test]
    fn fetch_parses_and_sets_api_up() {
        let port = serve("200 OK", r#"{"gameData":{"gameTime":61.5,"gameMode":"CLASSIC"},"allPlayers":[]}"#, 8);
        let mut c = super::LiveClient::new(cfg_for(format!("http://127.0.0.1:{port}/liveclientdata/allgamedata"))).unwrap();
        let s = c.fetch().expect("snapshot");
        assert!((s.game_time() - 61.5).abs() < 1e-9);
        assert!(c.api_up());
    }

    #[test]
    fn http_error_and_bad_json_reset_api_up() {
        let port = serve("404 Not Found", "{}", 8);
        let mut c = super::LiveClient::new(cfg_for(format!("http://127.0.0.1:{port}/x"))).unwrap();
        assert!(c.fetch().is_none());
        assert!(!c.api_up());

        let port = serve("200 OK", "not json", 8);
        let mut c = super::LiveClient::new(cfg_for(format!("http://127.0.0.1:{port}/x"))).unwrap();
        c.api_up = true; // was up: no probe, the request itself fails
        assert!(c.fetch().is_none());
        assert!(!c.api_up());
    }
}
