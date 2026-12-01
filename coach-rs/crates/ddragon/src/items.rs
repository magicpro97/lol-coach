//! Vietnamese item names. Python `item_names.py`:
//! - `FALLBACK_VI` (line 24): names for IDs missing from vi_VN (port as a `const` table);
//! - `_load(folder)` (line 57): latest version from versions.json; use cached
//!   `ddragon_item_<ver>_vi_VN.json` if present else download `cdn/<ver>/data/vi_VN/item.json`;
//!   offline -> newest cached version;
//! - `_parse(raw)` (line 53): `{int(id): data["name"]}`;
//! - `ensure_loaded` (line 94): load once (thread-safe), return the version;
//! - `item_name(id)` (line 103): vi_VN name, else FALLBACK_VI, else `"món #<id>"`; log each
//!   missing ID once ("ID {iid} không có trong vi_VN item.json bản {ver}, dùng tên dự phòng '{fb}'").
//!
//! Hard constraint: names are Vietnamese from Data Dragon vi_VN, never English.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

/// Python `FALLBACK_VI` (line 24). Last-resort names (Data Dragon 16.23.1 vi_VN), used only for
/// an ID absent from vi_VN.
pub const FALLBACK_VI: &[(i64, &str)] = &[
    (2055, "Mắt Kiểm Soát"), (3340, "Mắt Xanh"), (3364, "Máy Quét Oracle"),
    (3865, "Bản Đồ Thế Giới"), (3866, "La Bàn Cổ Ngữ"), (3867, "Kho Báu Cửu Giới"),
    (3011, "Bình Thải Hóa Dược"), (3107, "Dây Chuyền Chuộc Tội"), (3222, "Chuông Bảo Hộ Mikael"),
    (3504, "Lư Hương Sôi Sục"), (6617, "Bùa Nguyệt Thạch"), (3050, "Tụ Bão Zeke"), (3109, "Lời Thề Hiệp Sĩ"),
    (3190, "Dây Chuyền Iron Solari"), (3002, "Hành Trang Thám Hiểm"), (3157, "Đồng Hồ Cát Zhonya"),
    (4005, "Trát Lệnh Đế Vương"), (6653, "Mặt Nạ Đọa Đày Liandry"),
];

/// Python `FALLBACK_VI.get(iid)`.
pub fn fallback_vi(item_id: i64) -> Option<&'static str> {
    FALLBACK_VI.iter().find(|(id, _)| *id == item_id).map(|(_, n)| *n)
}

/// Python module global `_logged` (line 36): IDs already reported as missing.
static LOGGED: OnceLock<Mutex<HashSet<i64>>> = OnceLock::new();
/// Python module globals `_names`, `_version` (+ `_lock`).
static GLOBAL: OnceLock<ItemNames> = OnceLock::new();

fn log(msg: &str) {
    lc_log::log(&format!("[item_names] {msg}"));
}

/// Loaded vi_VN item table.
#[derive(Debug, Default, Clone)]
pub struct ItemNames {
    pub version: Option<String>,
    pub names: HashMap<i64, String>,
}

/// Python `_parse(raw)` (line 53): numeric keys with a non-empty name.
fn parse(raw: &serde_json::Value) -> HashMap<i64, String> {
    let mut out = HashMap::new();
    if let Some(data) = raw.get("data").and_then(|d| d.as_object()) {
        for (k, v) in data {
            if k.is_empty() || !k.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let (Ok(id), Some(name)) = (k.parse::<i64>(), v.get("name").and_then(|n| n.as_str())) else {
                continue;
            };
            if !name.is_empty() {
                out.insert(id, name.to_string());
            }
        }
    }
    out
}

fn read_names(path: &Path) -> Option<HashMap<i64, String>> {
    let text = std::fs::read_to_string(path).ok()?;
    let raw: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some(parse(&raw))
}

impl ItemNames {
    /// Python `_load(folder)` (line 57). Network: versions.json (8 s) and, when the cache for that
    /// version is missing, `cdn/<ver>/data/vi_VN/item.json` (15 s).
    pub fn load(folder: &Path, ddragon_url: &str) -> ItemNames {
        let base = ddragon_url.trim_end_matches('/');
        let ver = match crate::latest_version_result(base) {
            Ok(v) => Some(v),
            Err(e) => {
                log(&format!("không đọc được versions.json ({e}), dùng cache cũ nếu có"));
                None
            }
        };
        if let Some(ver) = ver {
            let path = folder.join(format!("ddragon_item_{ver}_vi_VN.json"));
            // Python: a readable cache file is used even if it parses to {} (line 66).
            if let Some(names) = read_names(&path) {
                return ItemNames { version: Some(ver), names };
            }
            let url = format!("{base}/cdn/{ver}/data/vi_VN/item.json");
            match crate::http_get_text(&url, 15).and_then(|body| {
                let raw: serde_json::Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
                Ok((body, parse(&raw)))
            }) {
                Ok((body, names)) if !names.is_empty() => {
                    if let Err(e) = crate::write_atomic(&path, &body) {
                        log(&format!("không ghi được cache {} ({e})", path.display()));
                    }
                    log(&format!("đã tải tên đồ vi_VN bản {ver} ({} món)", names.len()));
                    return ItemNames { version: Some(ver), names };
                }
                Ok(_) => {}
                Err(e) => log(&format!("tải item.json vi_VN bản {ver} lỗi ({e}), dùng cache cũ nếu có")),
            }
        }
        let mut files: Vec<_> = std::fs::read_dir(folder)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| e.path())
                    .filter(|p| {
                        let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                        n.starts_with("ddragon_item_") && n.ends_with("_vi_VN.json")
                    })
                    .collect()
            })
            .unwrap_or_default();
        files.sort_by_key(|p| std::cmp::Reverse(crate::ver_key(&p.file_name().unwrap_or_default().to_string_lossy())));
        for p in files {
            let Some(names) = read_names(&p) else { continue };
            if !names.is_empty() {
                let k = crate::ver_key(&p.file_name().unwrap_or_default().to_string_lossy());
                let ver = k.iter().map(u32::to_string).collect::<Vec<_>>().join(".");
                return ItemNames { version: Some(ver), names };
            }
        }
        log("không có dữ liệu vi_VN item.json (mạng và cache đều không có), mọi tên đồ dùng bảng dự phòng");
        ItemNames::default()
    }

    /// Python `item_name(item_id)` (line 103), including the fallback chain and log-once.
    pub fn name(&self, item_id: i64) -> String {
        if let Some(n) = self.names.get(&item_id).filter(|n| !n.is_empty()) {
            return n.clone();
        }
        let fb = fallback_vi(item_id).map(str::to_string).unwrap_or_else(|| format!("món #{item_id}"));
        if first_miss(item_id) {
            let ver = self.version.as_deref().unwrap_or("None");
            log(&format!("ID {item_id} không có trong vi_VN item.json bản {ver}, dùng tên dự phòng '{fb}'"));
        }
        fb
    }
}

/// True the first time `item_id` is reported missing (process-wide, like Python `_logged`).
fn first_miss(item_id: i64) -> bool {
    LOGGED
        .get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .map(|mut s| s.insert(item_id))
        .unwrap_or(false)
}

/// Process-wide table (Python module globals `_names`, `_version` + `_lock`).
/// Python `ensure_loaded` (line 94). The first call may use the network (start-up only: call it
/// from the engine before the poll loop so `item_name` inside `step()` never blocks).
pub fn ensure_loaded() -> &'static ItemNames {
    GLOBAL.get_or_init(|| ItemNames::load(&lc_core::paths::items_dir(), crate::DDRAGON))
}

/// Shorthand for `ensure_loaded().name(id)` (Python `item_name`).
pub fn item_name(item_id: i64) -> String {
    ensure_loaded().name(item_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("lc_ddragon_items_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn cached_vi_vn_file_is_used_and_fallback_logged_once() {
        // fixture: <tmp>/ddragon_item_99.1.1_vi_VN.json {"data":{"1001":{"name":"Giày"}}}
        // expect name(1001) == "Giày"; name(3865) from FALLBACK_VI; name(1) == "món #1".
        let d = tmp_dir("cache");
        std::fs::write(d.join("ddragon_item_99.1.1_vi_VN.json"), r#"{"data":{"1001":{"name":"Giày"},"x":{"name":"bỏ"}}}"#).unwrap();
        std::fs::write(d.join("ddragon_item_9.1.1_vi_VN.json"), r#"{"data":{"1001":{"name":"cũ"}}}"#).unwrap();
        // Offline (connection refused): newest cached version wins.
        let t = ItemNames::load(&d, "http://127.0.0.1:9");
        assert_eq!(t.version.as_deref(), Some("99.1.1"));
        assert_eq!(t.names.len(), 1);
        assert_eq!(t.name(1001), "Giày");
        assert_eq!(t.name(3865), "Bản Đồ Thế Giới");
        assert_eq!(t.name(1), "món #1");
        // log once per ID (process-wide)
        assert!(first_miss(987_654));
        assert!(!first_miss(987_654));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn no_data_gives_empty_table_and_fallbacks() {
        let d = tmp_dir("empty");
        let t = ItemNames::load(&d, "http://127.0.0.1:9");
        assert_eq!(t.version, None);
        assert!(t.names.is_empty());
        assert_eq!(t.name(2055), "Mắt Kiểm Soát");
        let _ = std::fs::remove_dir_all(&d);
    }
}
