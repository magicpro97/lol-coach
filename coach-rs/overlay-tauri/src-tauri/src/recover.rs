//! Tự phục hồi WebView2 khi tiến trình con chết (overlay chạy nhiều giờ, thường bị ẩn: renderer chết = cửa sổ
//! đen/trống mà không ai thấy lỗi). Học từ dbx (github.com/t8y2/dbx, Apache-2.0) `vendor/wry/src/webview2/mod.rs`:
//! đăng ký `ICoreWebView2::add_ProcessFailed`, phân loại theo `COREWEBVIEW2_PROCESS_FAILED_KIND`, tầng ứng dụng
//! quyết định phục hồi. Khác dbx: KHÔNG vendor wry — chỉ dùng API công khai `WebviewWindow::with_webview` của
//! Tauri (trả `ICoreWebView2Controller` của webview2-com, cùng phiên bản tauri-runtime-wry dùng).
//!
//! Chính sách (mỗi dòng log đều có giờ ISO qua `crate::log`):
//! * renderer chết / treo (`RENDER_PROCESS_EXITED`, `RENDER_PROCESS_UNRESPONSIVE`) -> `Reload()` đúng cửa sổ đó.
//!   Trang React tự gọi `snapshot` khi nạp lại nên tip/thẻ/trạng thái hiện lại từ Rust.
//! * browser chết (`BROWSER_PROCESS_EXITED`) -> mọi webview của môi trường đó đã hỏng: đóng và tạo lại cả 3 cửa sổ
//!   (main.rs `recreate_windows`).
//! * GPU / utility / frame / sandbox / plugin -> WebView2 tự khởi động lại tiến trình đó: chỉ ghi log.
//! * Mỗi cửa sổ có ngân sách riêng: cách nhau tối thiểu `cooldown`, tối đa `max` lần trong `window`. Hết ngân sách
//!   thì ngừng tự phục hồi (tránh vòng nạp lại vô hạn ăn CPU khi game đang chạy) và báo một tip hệ thống.
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Loại tiến trình hỏng (ánh xạ COREWEBVIEW2_PROCESS_FAILED_KIND, giá trị theo WebView2.h).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Browser,
    Renderer,
    RendererUnresponsive,
    FrameRenderer,
    Gpu,
    Utility,
    SandboxHelper,
    PpapiPlugin,
    PpapiBroker,
    Unknown,
}

impl Kind {
    pub fn from_raw(k: i32) -> Kind {
        match k {
            0 => Kind::Browser,
            1 => Kind::Renderer,
            2 => Kind::RendererUnresponsive,
            3 => Kind::FrameRenderer,
            4 => Kind::Utility,
            5 => Kind::SandboxHelper,
            6 => Kind::Gpu,
            7 => Kind::PpapiPlugin,
            8 => Kind::PpapiBroker,
            _ => Kind::Unknown,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Browser => "browser",
            Kind::Renderer => "renderer",
            Kind::RendererUnresponsive => "renderer_unresponsive",
            Kind::FrameRenderer => "frame_renderer",
            Kind::Gpu => "gpu",
            Kind::Utility => "utility",
            Kind::SandboxHelper => "sandbox_helper",
            Kind::PpapiPlugin => "ppapi_plugin",
            Kind::PpapiBroker => "ppapi_broker",
            Kind::Unknown => "unknown",
        }
    }

    pub fn action(self) -> Action {
        match self {
            Kind::Renderer | Kind::RendererUnresponsive => Action::Reload,
            Kind::Browser => Action::RecreateAll,
            _ => Action::LogOnly,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Reload,
    RecreateAll,
    LogOnly,
}

/// COREWEBVIEW2_PROCESS_FAILED_REASON (chỉ có trên ICoreWebView2ProcessFailedEventArgs2).
pub fn reason_name(r: i32) -> &'static str {
    match r {
        0 => "unexpected",
        1 => "unresponsive",
        2 => "terminated",
        3 => "crashed",
        4 => "launch_failed",
        5 => "out_of_memory",
        6 => "profile_deleted",
        _ => "?",
    }
}

/// Ngân sách phục hồi: `cooldown` giữa hai lần, tối đa `max` lần trong cửa sổ trượt `window`.
#[derive(Debug)]
pub struct Budget {
    cooldown: Duration,
    max: usize,
    window: Duration,
    hits: VecDeque<Instant>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Go,
    /// còn trong cooldown: bỏ qua sự kiện này (WebView2 bắn UNRESPONSIVE lặp lại khi trang treo)
    Cooldown,
    /// hết ngân sách trong cửa sổ trượt: không tự phục hồi nữa
    Exhausted,
}

impl Budget {
    pub const fn new(cooldown: Duration, max: usize, window: Duration) -> Budget {
        Budget { cooldown, max, window, hits: VecDeque::new() }
    }

    /// renderer: cách nhau >= 5 s, tối đa 5 lần / 30 phút cho mỗi cửa sổ
    pub fn renderer() -> Budget {
        Budget::new(Duration::from_secs(5), 5, Duration::from_secs(30 * 60))
    }

    /// browser (tạo lại cả 3 cửa sổ): cách nhau >= 30 s, tối đa 3 lần / giờ
    pub fn browser() -> Budget {
        Budget::new(Duration::from_secs(30), 3, Duration::from_secs(60 * 60))
    }

    pub fn check(&mut self, now: Instant) -> Verdict {
        while self.hits.front().is_some_and(|&t| now.saturating_duration_since(t) > self.window) {
            self.hits.pop_front();
        }
        if self.hits.back().is_some_and(|&t| now.saturating_duration_since(t) < self.cooldown) {
            return Verdict::Cooldown;
        }
        if self.hits.len() >= self.max {
            return Verdict::Exhausted;
        }
        self.hits.push_back(now);
        Verdict::Go
    }

    pub fn used(&self) -> usize {
        self.hits.len()
    }

    pub fn max(&self) -> usize {
        self.max
    }
}

/// Thông tin một sự kiện ProcessFailed (đã đọc khỏi COM args).
#[derive(Debug, Clone)]
pub struct Failure {
    pub kind: Kind,
    pub reason: Option<i32>,
    pub exit_code: Option<i32>,
}

impl Failure {
    pub fn describe(&self) -> String {
        format!(
            "kind={} reason={} exit_code={}",
            self.kind.name(),
            self.reason.map(reason_name).unwrap_or("-"),
            self.exit_code.map(|c| format!("{c:#x}")).unwrap_or_else(|| "-".into()),
        )
    }
}

#[cfg(windows)]
pub mod com {
    //! Phần COM: đăng ký handler trên ICoreWebView2 của một WebviewWindow.
    use super::{Failure, Kind};
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2, ICoreWebView2ProcessFailedEventArgs, ICoreWebView2ProcessFailedEventArgs2, COREWEBVIEW2_PROCESS_FAILED_KIND,
        COREWEBVIEW2_PROCESS_FAILED_REASON,
    };
    use webview2_com::ProcessFailedEventHandler;
    use windows_core::Interface;

    pub fn read(args: &ICoreWebView2ProcessFailedEventArgs) -> Failure {
        let mut k = COREWEBVIEW2_PROCESS_FAILED_KIND(-1);
        let _ = unsafe { args.ProcessFailedKind(&mut k) };
        let mut f = Failure { kind: Kind::from_raw(k.0), reason: None, exit_code: None };
        if let Ok(a2) = args.cast::<ICoreWebView2ProcessFailedEventArgs2>() {
            let mut r = COREWEBVIEW2_PROCESS_FAILED_REASON(-1);
            if unsafe { a2.Reason(&mut r) }.is_ok() {
                f.reason = Some(r.0);
            }
            let mut c = 0i32;
            if unsafe { a2.ExitCode(&mut c) }.is_ok() {
                f.exit_code = Some(c);
            }
        }
        f
    }

    /// Đăng ký handler; `on_fail(webview, failure)` chạy trên luồng UI (luồng chính) mỗi lần có sự kiện.
    pub fn attach(core: &ICoreWebView2, mut on_fail: impl FnMut(Option<ICoreWebView2>, Failure) + 'static) -> windows_core::Result<i64> {
        let handler = ProcessFailedEventHandler::create(Box::new(move |sender: Option<ICoreWebView2>, args: Option<ICoreWebView2ProcessFailedEventArgs>| {
            if let Some(a) = args {
                on_fail(sender, read(&a));
            }
            Ok(())
        }));
        let mut token = 0i64;
        unsafe { core.add_ProcessFailed(&handler, &mut token)? };
        Ok(token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_map_to_actions() {
        assert_eq!(Kind::from_raw(0).action(), Action::RecreateAll);
        assert_eq!(Kind::from_raw(1).action(), Action::Reload);
        assert_eq!(Kind::from_raw(2).action(), Action::Reload);
        assert_eq!(Kind::from_raw(6), Kind::Gpu);
        assert_eq!(Kind::from_raw(6).action(), Action::LogOnly);
        assert_eq!(Kind::from_raw(99), Kind::Unknown);
        assert_eq!(Kind::from_raw(99).action(), Action::LogOnly);
    }

    #[test]
    fn budget_cooldown_then_exhaust_then_window_slides() {
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let mut b = Budget::new(s(5), 3, s(100));
        assert_eq!(b.check(t0), Verdict::Go);
        assert_eq!(b.check(t0 + s(1)), Verdict::Cooldown); // lặp lại trong cooldown
        assert_eq!(b.check(t0 + s(6)), Verdict::Go);
        assert_eq!(b.check(t0 + s(12)), Verdict::Go);
        assert_eq!(b.used(), 3);
        assert_eq!(b.check(t0 + s(20)), Verdict::Exhausted);
        assert_eq!(b.check(t0 + s(60)), Verdict::Exhausted);
        // lần đầu (t0) trượt ra khỏi cửa sổ 100 s -> được thêm một lần
        assert_eq!(b.check(t0 + s(101)), Verdict::Go);
        assert_eq!(b.check(t0 + s(103)), Verdict::Cooldown); // ngay sau lần vừa đi qua
        assert_eq!(b.check(t0 + s(107)), Verdict::Go); // lần t0+6 cũng trượt ra khỏi cửa sổ
    }

    #[test]
    fn describe_is_readable() {
        let f = Failure { kind: Kind::Renderer, reason: Some(3), exit_code: Some(-1073741819) };
        assert_eq!(f.describe(), "kind=renderer reason=crashed exit_code=0xc0000005");
    }
}
