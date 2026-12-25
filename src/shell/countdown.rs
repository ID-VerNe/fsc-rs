use std::mem;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, FillRect, GetDC,
    GetDeviceCaps, InvalidateRect, ReleaseDC, SelectObject, SetBkMode, SetTextColor, TextOutW,
    LOGPIXELSX, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::UI::Accessibility::NotificationProcessing_ImportantMostRecent;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
    GetSystemMetrics, PeekMessageW, RegisterClassExW, ShowWindow, SystemParametersInfoA,
    TranslateMessage, CS_HREDRAW, CS_VREDRAW, PM_REMOVE, SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA,
    SW_SHOWNOACTIVATE, WM_DESTROY, WM_GETOBJECT, WM_PAINT, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::a11y::{self, ControlRole, LiveSetting, TreeSnapshot};
use crate::config::ProgramSettings;

use super::{persist_settings, DELAY_SECS};

// ---------------------------------------------------------------------------
// Delay-before-capture countdown HUD (spec 04 §3.1)
// ---------------------------------------------------------------------------

static COUNTDOWN_SECS_DISPLAY: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

unsafe extern "system" fn countdown_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
    if msg == WM_GETOBJECT {
        if let Some(lr) = a11y::handle_wm_getobject(hwnd, wp, lp) {
            return lr;
        }
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    if msg == WM_DESTROY {
        a11y::disconnect_window(hwnd);
        return 0;
    }
    if msg == WM_PAINT {
        let mut ps = mem::zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        if !hdc.is_null() {
            let mut rc = RECT::default();
            GetClientRect(hwnd, &mut rc);
            let bg = CreateSolidBrush(0x0024_2424);
            FillRect(hdc, &rc, bg);
            DeleteObject(bg as _);
            let border = CreateSolidBrush(0x00D7_7800);
            let top_bar = RECT {
                left: 0,
                top: 0,
                right: rc.right,
                bottom: 4,
            };
            FillRect(hdc, &top_bar, border);
            DeleteObject(border as _);

            SetBkMode(hdc, TRANSPARENT as i32);
            SetTextColor(hdc, 0x00FF_FFFF);
            let secs = COUNTDOWN_SECS_DISPLAY.load(Ordering::Relaxed);
            let num = crate::i18n::wide_nul(&secs.to_string());
            let font_face = crate::i18n::wide_nul("Segoe UI");
            let big_h = ((rc.bottom - rc.top) * 55 / 100).max(24);
            let big_font = CreateFontW(
                -big_h,
                0,
                0,
                0,
                700,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                font_face.as_ptr(),
            );
            let old_f = if !big_font.is_null() {
                SelectObject(hdc, big_font as _)
            } else {
                std::ptr::null_mut()
            };
            let num_x = (rc.right - rc.left) / 2 - big_h / 4;
            let num_y = 8;
            TextOutW(
                hdc,
                num_x.max(4),
                num_y,
                num.as_ptr(),
                (num.len() - 1) as i32,
            );
            if !big_font.is_null() {
                SelectObject(hdc, old_f);
                DeleteObject(big_font as _);
            }

            SetTextColor(hdc, 0x00B8_B8B8);
            let hint = crate::i18n::wide_nul(crate::i18n::t("countdown.cancel_hint"));
            let small_h = ((rc.bottom - rc.top) * 18 / 100).max(11);
            let small_font = CreateFontW(
                -small_h,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                font_face.as_ptr(),
            );
            let old_sf = if !small_font.is_null() {
                SelectObject(hdc, small_font as _)
            } else {
                std::ptr::null_mut()
            };
            TextOutW(
                hdc,
                8,
                rc.bottom - small_h - 6,
                hint.as_ptr(),
                (hint.len() - 1) as i32,
            );
            if !small_font.is_null() {
                SelectObject(hdc, old_sf);
                DeleteObject(small_font as _);
            }
        }
        EndPaint(hwnd, &ps);
        return 0;
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

/// Wait `delay_secs` before capturing, showing a small non-stealing countdown
/// window at bottom-right when `show_countdown` is true. Returns `false` if
/// cancelled with Esc.
fn run_countdown(delay_secs: i32, show_countdown: bool) -> bool {
    if delay_secs <= 0 {
        return true;
    }
    let hwnd = if show_countdown {
        unsafe {
            let class = crate::i18n::wide_nul("FSCaptureCountdown");
            let title_str = crate::i18n::t("a11y.countdown_title");
            let title = crate::i18n::wide_nul(title_str);
            let hinst = GetModuleHandleA(std::ptr::null());
            let wc = WNDCLASSEXW {
                cbSize: mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(countdown_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: std::ptr::null_mut(),
                hCursor: std::ptr::null_mut(),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class.as_ptr(),
                hIconSm: std::ptr::null_mut(),
            };
            RegisterClassExW(&wc);
            let dpi = {
                let dc = GetDC(std::ptr::null_mut());
                let d = if !dc.is_null() {
                    let v = GetDeviceCaps(dc, LOGPIXELSX as i32);
                    ReleaseDC(std::ptr::null_mut(), dc);
                    v
                } else {
                    96
                };
                d.max(96)
            };
            let w = (100 * dpi + 48) / 96;
            let h = (80 * dpi + 48) / 96;
            let mut wa = RECT::default();
            let got_wa =
                SystemParametersInfoA(SPI_GETWORKAREA, 0, &mut wa as *mut _ as *mut _, 0) != 0;
            let (x, y) = if got_wa {
                (wa.right - w - 16, wa.bottom - h - 16)
            } else {
                (
                    GetSystemMetrics(SM_CXSCREEN) - w - 16,
                    GetSystemMetrics(SM_CYSCREEN) - h - 48,
                )
            };
            COUNTDOWN_SECS_DISPLAY.store(delay_secs, Ordering::Relaxed);
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                x.max(0),
                y.max(0),
                w,
                h,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinst,
                std::ptr::null(),
            );
            if !hwnd.is_null() {
                a11y::register_window(
                    hwnd,
                    TreeSnapshot::live_window(
                        title_str,
                        "countdown_hud",
                        ControlRole::Pane,
                        LiveSetting::Assertive,
                    ),
                    None,
                );
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                InvalidateRect(hwnd, std::ptr::null(), 1);
                let start_msg =
                    crate::i18n::t("a11y.countdown_start").replace("{n}", &delay_secs.to_string());
                a11y::announce_on_window(
                    hwnd,
                    &start_msg,
                    NotificationProcessing_ImportantMostRecent,
                    "fsc.countdown",
                );
            }
            hwnd
        }
    } else {
        std::ptr::null_mut()
    };

    let deadline = Instant::now() + Duration::from_secs(delay_secs as u64);
    let mut last_shown = delay_secs;
    let mut completed = true;
    let mut msg = unsafe { mem::zeroed() };
    // Clear any stale "key pressed since last call" latch (bit 0) before the loop.
    unsafe {
        let _ = GetAsyncKeyState(VK_ESCAPE as i32);
    }
    while Instant::now() < deadline {
        unsafe {
            while PeekMessageW(&mut msg, hwnd, 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            // Check both currently-down (0x8000) and pressed-since-last-poll (0x0001)
            // so a quick Esc tap during the 20 ms sleep is never missed.
            if (GetAsyncKeyState(VK_ESCAPE as i32) as u16) & 0x8001 != 0 {
                completed = false;
                if !hwnd.is_null() {
                    a11y::announce_on_window(
                        hwnd,
                        crate::i18n::t("a11y.countdown_cancelled"),
                        NotificationProcessing_ImportantMostRecent,
                        "fsc.countdown",
                    );
                }
                break;
            }
        }
        let rem = deadline
            .saturating_duration_since(Instant::now())
            .as_secs_f32()
            .ceil() as i32;
        let rem = rem.clamp(1, delay_secs);
        if rem != last_shown {
            last_shown = rem;
            COUNTDOWN_SECS_DISPLAY.store(rem, Ordering::Relaxed);
            if !hwnd.is_null() {
                unsafe {
                    InvalidateRect(hwnd, std::ptr::null(), 1);
                }
                let tick_msg =
                    crate::i18n::t("a11y.countdown_tick").replace("{n}", &rem.to_string());
                a11y::announce_on_window(
                    hwnd,
                    &tick_msg,
                    NotificationProcessing_ImportantMostRecent,
                    "fsc.countdown",
                );
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    if !hwnd.is_null() {
        unsafe {
            DestroyWindow(hwnd);
        }
    }
    completed
}

/// Apply configured delay-before-capture (and auto-reset to 0 when enabled).
/// Returns `false` if the user cancelled during countdown.
pub(super) fn wait_capture_delay(settings: &mut ProgramSettings, db_path: Option<&Path>) -> bool {
    let delay = settings.delay_before_capture.unwrap_or(0).clamp(0, 9) as i32;
    if delay <= 0 {
        return true;
    }
    let show = settings.show_count_down.unwrap_or(true);
    let ok = run_countdown(delay, show);
    if ok && settings.delay_auto_clear.unwrap_or(false) {
        DELAY_SECS.store(0, Ordering::Relaxed);
        settings.delay_before_capture = Some(0);
        persist_settings(db_path, settings, "delay auto clear");
    }
    ok
}
