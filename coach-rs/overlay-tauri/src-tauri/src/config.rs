//! overlay_config.json (mọi khoá đều tuỳ chọn), tìm theo thứ tự: `LOL_COACH_CONFIG` (đường dẫn file),
//! `LOL_COACH_DIR\overlay_config.json`, file đã có ở thư mục exe hoặc một thư mục cha (bản cài cũ giữ nguyên
//! cấu hình), cuối cùng `%USERPROFILE%\lol_coach_logs\overlay_config.json`. Không cần Python.
//! {"bg_alpha": 0.78, "font_tip": 18, "font_entity": 21, "header_requires_ctrl": false,
//!  "hide_after_s": 30, "max_tips": 6, "log_width": 540, "webview_disable_gpu": false, "pos": [20, 20],
//!  "aug_top": 0.17, "aug_card_w": 0.14, "aug_gap": 0.03, "show_history": false}
//! Khoá lạ (của công cụ khác) được giữ nguyên khi ghi.
use serde_json::{json, Value};

use crate::log;

#[derive(Clone, Debug)]
pub struct Config {
    /// độ mờ nền panel (0.10..1.0), chỉnh bằng nút ◐−/◐+
    pub bg_alpha: f32,
    /// cỡ chữ tip (px logic, cùng thang với overlay egui cũ)
    pub font_tip: f32,
    /// cỡ chữ thực thể tô màu (đồ/tướng/mục tiêu/phép)
    pub font_entity: f32,
    /// true: header cũng xuyên chuột, chỉ nhận chuột khi giữ Ctrl và con trỏ nằm trên header
    pub header_requires_ctrl: bool,
    /// ẩn cửa sổ log sau N giây không có tip mới (0 = không ẩn)
    pub hide_after_s: f32,
    /// số tip hiển thị tối đa trong log
    pub max_tips: usize,
    /// bề rộng cửa sổ log (px logic)
    pub log_width: f32,
    /// thêm --disable-gpu --disable-gpu-compositing cho WebView2 (CHƯA kiểm với nền trong suốt; mặc định tắt)
    pub webview_disable_gpu: bool,
    /// vị trí header (px vật lý, góc trên trái)
    pub pos: (i32, i32),
    /// thẻ lõi: đỉnh dải thẻ overlay = aug_top × chiều cao màn hình (cần chỉnh theo màn hình thật)
    pub aug_top: f32,
    /// bề rộng một thẻ / khoảng cách giữa thẻ, theo tỉ lệ bề rộng vùng 16:9 (= chiều cao × 16/9)
    pub aug_card_w: f32,
    pub aug_gap: f32,
    /// nút "Lịch sử" (menu của hình tròn): true = log hiện các tip gần đây (tối đa max_tips);
    /// false (mặc định) = chỉ tip đang được đọc, đọc xong ẩn dần sau hide_after_s
    pub show_history: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            bg_alpha: 0.78,
            font_tip: 18.0,
            font_entity: 21.0,
            header_requires_ctrl: false,
            hide_after_s: 30.0,
            max_tips: 6,
            log_width: 540.0,
            webview_disable_gpu: false,
            pos: (20, 20),
            aug_top: 0.17,
            // gọn: 3 thẻ ~ 269 px mỗi thẻ ở 1080p (0.14 × 177.78u), cách nhau 0.03
            aug_card_w: 0.14,
            aug_gap: 0.03,
            show_history: false,
        }
    }
}

impl Config {
    fn path() -> Option<std::path::PathBuf> {
        use std::path::PathBuf;
        const NAME: &str = "overlay_config.json";
        if let Some(p) = std::env::var_os("LOL_COACH_CONFIG") {
            return Some(PathBuf::from(p));
        }
        if let Some(d) = std::env::var_os("LOL_COACH_DIR") {
            return Some(PathBuf::from(d).join(NAME));
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(p) = exe.ancestors().skip(1).map(|d| d.join(NAME)).find(|p| p.is_file()) {
                return Some(p);
            }
        }
        let dir = lc_core::paths::log_dir();
        let _ = std::fs::create_dir_all(&dir);
        Some(dir.join(NAME))
    }

    pub fn load() -> Config {
        let mut c = Config::default();
        let Some(v) = Config::path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| serde_json::from_str::<Value>(&s).ok()) else {
            return c;
        };
        let f = |k: &str, d: f32| v[k].as_f64().map(|x| x as f32).unwrap_or(d);
        c.bg_alpha = f("bg_alpha", c.bg_alpha).clamp(0.10, 1.0);
        c.font_tip = f("font_tip", c.font_tip).clamp(8.0, 48.0);
        c.font_entity = f("font_entity", c.font_entity).clamp(8.0, 56.0);
        c.header_requires_ctrl = v["header_requires_ctrl"].as_bool().unwrap_or(c.header_requires_ctrl);
        c.hide_after_s = f("hide_after_s", c.hide_after_s).clamp(0.0, 3600.0);
        c.max_tips = v["max_tips"].as_u64().map(|n| n as usize).unwrap_or(c.max_tips).clamp(1, 30);
        c.log_width = f("log_width", c.log_width).clamp(240.0, 1600.0);
        c.webview_disable_gpu = v["webview_disable_gpu"].as_bool().unwrap_or(c.webview_disable_gpu);
        c.aug_top = f("aug_top", c.aug_top).clamp(0.0, 0.9);
        c.aug_card_w = f("aug_card_w", c.aug_card_w).clamp(0.05, 0.4);
        c.aug_gap = f("aug_gap", c.aug_gap).clamp(0.0, 0.2);
        c.show_history = v["show_history"].as_bool().unwrap_or(c.show_history);
        if let Some(p) = v["pos"].as_array() {
            if let (Some(x), Some(y)) = (p.first().and_then(Value::as_i64), p.get(1).and_then(Value::as_i64)) {
                c.pos = (x as i32, y as i32);
            }
        }
        c
    }

    pub fn save(&self) {
        let Some(p) = Config::path() else { return };
        let mut v = std::fs::read_to_string(&p).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or(json!({}));
        if !v.is_object() {
            v = json!({});
        }
        v["bg_alpha"] = json!((self.bg_alpha * 100.0).round() / 100.0);
        v["font_tip"] = json!(self.font_tip);
        v["font_entity"] = json!(self.font_entity);
        v["header_requires_ctrl"] = json!(self.header_requires_ctrl);
        v["hide_after_s"] = json!(self.hide_after_s);
        v["max_tips"] = json!(self.max_tips);
        v["log_width"] = json!(self.log_width);
        v["webview_disable_gpu"] = json!(self.webview_disable_gpu);
        v["pos"] = json!([self.pos.0, self.pos.1]);
        v["aug_top"] = json!(self.aug_top);
        v["aug_card_w"] = json!(self.aug_card_w);
        v["aug_gap"] = json!(self.aug_gap);
        v["show_history"] = json!(self.show_history);
        if let Err(e) = std::fs::write(&p, serde_json::to_string_pretty(&v).unwrap_or_default()) {
            log(&format!("[CONFIG] không ghi được {}: {e}", p.display()));
        }
    }
}
