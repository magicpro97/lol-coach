//! Win32 glue: capture exclusion, click-through styles, header-only hit test, low-level mouse hook.
//! Move overlay-rs/src/win.rs here unchanged once the overlay-rs worker is done
//! (`WinGlue::new/tick`, `hwnd_of`, `apply_affinity`, `apply_styles`, `poll`, `hook_thread`,
//! `set_header_rect`, `NEED_CTRL`, `PASS_MS` = 250).

/// overlay-rs `win::hwnd_of`.
pub fn hwnd_of(_h: &impl raw_window_handle::HasWindowHandle) -> Option<isize> {
    let _ = windows_sys::Win32::UI::WindowsAndMessaging::WDA_EXCLUDEFROMCAPTURE;
    todo!("move overlay-rs win::hwnd_of")
}

/// overlay-rs `win::set_header_rect`: screen-pixel rect of the interactive header.
pub fn set_header_rect(_l: i32, _t: i32, _r: i32, _b: i32) {
    todo!("move overlay-rs win::set_header_rect")
}
