//! Phần Win32 của overlay Tauri. KHÔNG có hook chuột (không WH_MOUSE_LL, không SetWindowsHookEx),
//! không chụp màn hình. SendInput CHỈ dùng đúng một lần nhấn/nhả phím 1..3 khi người chơi bấm thẻ lõi
//! (xem main.rs `pick_card`) — không gõ chữ, không modifier, không phím nào khác. Còn lại chỉ thao tác trên
//! chính cửa sổ của mình:
//!
//! * chống capture: SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE), fallback WDA_MONITOR (có log),
//!   áp TRƯỚC lần hiện đầu tiên và kiểm lại mỗi 2 s (main.rs);
//! * WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE (không lên taskbar/Alt-Tab, bấm không cướp focus của game),
//!   tự thêm lại nếu tao ghi đè ex-style;
//! * hiện/ẩn bằng ShowWindow(SW_SHOWNOACTIVATE / SW_HIDE) trực tiếp (window.show() của tao kích hoạt cửa sổ);
//! * subclass WM_MOUSEACTIVATE -> MA_NOACTIVATE cho header (chặn kích hoạt khi bấm).
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, OpenProcess, QueryFullProcessImageNameW, SetPriorityClass, BELOW_NORMAL_PRIORITY_CLASS,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_CONTROL, VK_LBUTTON,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetClassNameW, GetCursorPos, GetForegroundWindow, GetWindowDisplayAffinity, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, IsWindow, IsWindowVisible, SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    GWL_EXSTYLE, HWND_TOPMOST, MA_NOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE,
    WDA_EXCLUDEFROMCAPTURE, WDA_MONITOR, WM_MOUSEACTIVATE, WS_EX_APPWINDOW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};

use crate::log;

#[inline]
fn h(hwnd: isize) -> HWND {
    hwnd as HWND
}

pub fn last_err() -> u32 {
    unsafe { GetLastError() }
}

/// Tiến trình BELOW_NORMAL (trước khi WebView2 khởi chạy: tiến trình con mặc định kế thừa lớp ưu tiên này).
pub fn below_normal_priority() {
    unsafe {
        if SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS) == 0 {
            log(&format!("[WIN] SetPriorityClass(BELOW_NORMAL) lỗi: {}", last_err()));
        } else {
            log("[WIN] tiến trình overlay chạy ưu tiên BELOW_NORMAL");
        }
    }
}

pub fn alive(hwnd: isize) -> bool {
    hwnd != 0 && unsafe { IsWindow(h(hwnd)) != 0 }
}

/// Trả về affinity đang có hiệu lực (0 = không có, overlay sẽ lộ khi capture).
pub fn apply_affinity(hwnd: isize, name: &str) -> u32 {
    if std::env::var("LOL_COACH_ALLOW_CAPTURE").as_deref() == Ok("1") {
        log("[WIN] CẢNH BÁO: LOL_COACH_ALLOW_CAPTURE=1 -> KHÔNG chống capture (chỉ để debug)");
        return u32::MAX;
    }
    unsafe {
        if SetWindowDisplayAffinity(h(hwnd), WDA_EXCLUDEFROMCAPTURE) != 0 {
            log(&format!("[WIN] {name}: SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE) OK trên HWND {hwnd:#x}: vắng mặt khỏi chụp/quay/chia sẻ màn hình"));
            return WDA_EXCLUDEFROMCAPTURE;
        }
        log(&format!("[WIN] {name}: LỖI WDA_EXCLUDEFROMCAPTURE thất bại: {} — thử WDA_MONITOR", last_err()));
        if SetWindowDisplayAffinity(h(hwnd), WDA_MONITOR) != 0 {
            log(&format!("[WIN] {name}: WDA_MONITOR OK: hiện thành khung đen trong ảnh chụp (không lộ nội dung)"));
            return WDA_MONITOR;
        }
        log(&format!("[WIN] {name}: LỖI NGHIÊM TRỌNG WDA_MONITOR cũng thất bại: {} — overlay CÓ THỂ BỊ LỘ khi capture", last_err()));
        0
    }
}

/// true nếu cửa sổ còn affinity chống capture
pub fn affinity_ok(hwnd: isize) -> bool {
    if std::env::var("LOL_COACH_ALLOW_CAPTURE").as_deref() == Ok("1") {
        return true;
    }
    let mut cur = 0u32;
    unsafe { GetWindowDisplayAffinity(h(hwnd), &mut cur) != 0 && cur != 0 }
}

fn ex_style(hwnd: isize) -> u32 {
    unsafe { GetWindowLongPtrW(h(hwnd), GWL_EXSTYLE) as u32 }
}

/// Bảo đảm WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, bỏ WS_EX_APPWINDOW. Trả về true nếu đã phải sửa.
pub fn ensure_styles(hwnd: isize) -> bool {
    let cur = ex_style(hwnd);
    let want = (cur | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) & !WS_EX_APPWINDOW;
    if want == cur {
        return false;
    }
    unsafe { SetWindowLongPtrW(h(hwnd), GWL_EXSTYLE, want as isize) };
    true
}

/// cửa sổ đang xuyên chuột (WS_EX_TRANSPARENT | WS_EX_LAYERED, do set_ignore_cursor_events(true) đặt)
pub fn is_click_through(hwnd: isize) -> bool {
    let s = ex_style(hwnd);
    s & WS_EX_TRANSPARENT != 0 && s & WS_EX_LAYERED != 0
}

pub fn is_visible(hwnd: isize) -> bool {
    unsafe { IsWindowVisible(h(hwnd)) != 0 }
}

/// Hiện KHÔNG kích hoạt (game giữ focus), luôn nổi.
pub fn show_noactivate(hwnd: isize) {
    if !alive(hwnd) {
        return;
    }
    ensure_styles(hwnd);
    unsafe {
        if IsWindowVisible(h(hwnd)) == 0 {
            ShowWindow(h(hwnd), SW_SHOWNOACTIVATE);
        }
        SetWindowPos(h(hwnd), HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

pub fn hide(hwnd: isize) {
    if alive(hwnd) && is_visible(hwnd) {
        unsafe { ShowWindow(h(hwnd), SW_HIDE) };
    }
}

unsafe extern "system" fn noactivate_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return MA_NOACTIVATE as LRESULT;
    }
    DefSubclassProc(hwnd, msg, wp, lp)
}

/// Phải gọi trên luồng sở hữu cửa sổ (luồng chính của Tauri).
pub fn subclass_noactivate(hwnd: isize, name: &str) {
    unsafe {
        if SetWindowSubclass(h(hwnd), Some(noactivate_proc), 0x4C43, 0) == 0 {
            log(&format!("[WIN] {name}: SetWindowSubclass lỗi {} (bấm header có thể kích hoạt cửa sổ)", last_err()));
        }
    }
}

/// Chế độ header_requires_ctrl: con trỏ đang ở trên header (đang hiện) VÀ giữ Ctrl.
pub fn ctrl_over(hwnd: isize) -> bool {
    unsafe {
        if !alive(hwnd) || IsWindowVisible(h(hwnd)) == 0 || GetAsyncKeyState(VK_CONTROL as i32) >= 0 {
            return false;
        }
        let mut pt = POINT { x: 0, y: 0 };
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        if GetCursorPos(&mut pt) == 0 || GetWindowRect(h(hwnd), &mut r) == 0 {
            return false;
        }
        pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// true nếu đây là bản duy nhất (mutex có tên, giữ tới khi tiến trình thoát).
pub fn single_instance(name: &str) -> bool {
    unsafe {
        let n = wide(name);
        let h = CreateMutexW(std::ptr::null(), 0, n.as_ptr());
        if h.is_null() {
            log(&format!("[WIN] CreateMutexW lỗi {} — không kiểm được bản trùng", last_err()));
            return true;
        }
        // cố ý không CloseHandle: mutex sống cùng tiến trình
        GetLastError() != ERROR_ALREADY_EXISTS
    }
}

/// overlay-rs (cửa sổ lớp "lol_coach_overlay") đang chạy?
pub fn overlay_rs_running() -> bool {
    let c = wide("lol_coach_overlay");
    unsafe { !FindWindowW(c.as_ptr(), std::ptr::null()).is_null() }
}

pub fn lbutton_down() -> bool {
    unsafe { GetAsyncKeyState(VK_LBUTTON as i32) < 0 }
}

/// Phím vật lý đang được giữ? Chỉ đọc trạng thái khi được gọi (không hook, không nuốt phím).
pub fn key_down(vk: u16) -> bool {
    unsafe { GetAsyncKeyState(vk as i32) < 0 }
}

/// Gửi đúng MỘT lần nhấn + nhả `vk`: không modifier, không phím nào khác. false = Windows nhận thiếu sự kiện.
pub fn tap_key(vk: u16) -> bool {
    let key = |dw_flags: u32| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: dw_flags, time: 0, dwExtraInfo: 0 } },
    };
    let seq = [key(0), key(KEYEVENTF_KEYUP)];
    unsafe { SendInput(seq.len() as u32, seq.as_ptr(), std::mem::size_of::<INPUT>() as i32) == seq.len() as u32 }
}

fn foreground_process_name() -> Option<String> {
    unsafe {
        let w = GetForegroundWindow();
        if w.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(w, &mut pid);
        if pid == 0 {
            return None;
        }
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(p, 0, buf.as_mut_ptr(), &mut n);
        CloseHandle(p);
        (ok != 0).then(|| String::from_utf16_lossy(&buf[..(n as usize).min(buf.len())]))
    }
}

fn foreground_class() -> Option<String> {
    unsafe {
        let w = GetForegroundWindow();
        if w.is_null() {
            return None;
        }
        let mut buf = [0u16; 256];
        let n = GetClassNameW(w, buf.as_mut_ptr(), buf.len() as i32);
        (n > 0).then(|| String::from_utf16_lossy(&buf[..n as usize]))
    }
}

/// Cửa sổ tiền cảnh thuộc game? Chỉ dùng để quyết định có gửi phím 1/2/3 (không gửi vào cửa sổ khác).
pub fn foreground_is_game() -> bool {
    let proc_game = foreground_process_name()
        .and_then(|p| p.rsplit(|c| c == '\\' || c == '/').next().map(str::to_string))
        .is_some_and(|n| n.eq_ignore_ascii_case("League of Legends.exe"));
    proc_game || foreground_class().is_some_and(|c| c.starts_with("RiotWindowClass"))
}

/// Gắn CHÍNH tiến trình overlay vào một Job object JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: mọi tiến trình con tạo
/// sau đó (engine Python, conhost, msedgewebview2) thuộc job, và job bị đóng khi handle cuối cùng đóng — tức khi
/// overlay thoát vì BẤT KỲ lý do gì, kể cả panic = "abort" (Drop của Engine không chạy) hay bị kill.
/// Handle cố ý không đóng (sống bằng đời tiến trình). Lỗi (vd. đã ở trong job cấm lồng) chỉ ghi log.
pub fn kill_children_on_exit() {
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            log(&format!("[WIN] CreateJobObject lỗi: {}", last_err()));
            return;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const core::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if ok == 0 {
            log(&format!("[WIN] SetInformationJobObject lỗi: {}", last_err()));
            return;
        }
        if AssignProcessToJobObject(job, GetCurrentProcess()) == 0 {
            log(&format!("[WIN] AssignProcessToJobObject lỗi: {} (tiến trình con có thể mồ côi nếu overlay abort)", last_err()));
            return;
        }
        log("[WIN] job object KILL_ON_JOB_CLOSE: engine Python + WebView2 tự đóng theo overlay (kể cả khi panic/abort)");
    }
}
