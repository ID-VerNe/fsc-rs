//! Standalone Screen Focus / Spotlight overlay tool (WP-CAP-4).
//!
//! Dims the desktop outside a movable, resizable spotlight region following
//! the cursor. Uses a layered click-through window (`LWA_COLORKEY | LWA_ALPHA`)
//! so the spotlight cutout is 100% transparent while the surrounding area is
//! dimmed.
//! - Mouse wheel resizes the spotlight.
//! - Space toggles horizontal-band mode vs rectangular spotlight mode.
//! - Esc or right-click closes cleanly.

use std::cell::UnsafeCell;
use std::mem;
use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, FrameRect, InvalidateRect,
    PAINTSTRUCT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
    GetMessageW, GetSystemMetrics, KillTimer, PostMessageW, RegisterClassExW,
    SetLayeredWindowAttributes, SetTimer, SetWindowsHookExW, ShowWindow, TranslateMessage,
    UnhookWindowsHookEx, HC_ACTION, KBDLLHOOKSTRUCT, LWA_ALPHA, LWA_COLORKEY, MSLLHOOKSTRUCT,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOWNA,
    WH_KEYBOARD_LL, WH_MOUSE_LL, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_NULL, WM_PAINT, WM_TIMER,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::config::ProgramSettings;

/// Chroma key colour painted inside the spotlight so it becomes 100% transparent.
const SPOTLIGHT_KEY: u32 = 0x00010001;
const DIM_COLOR: u32 = 0x00000000;
const BORDER_COLOR: u32 = 0x00808080;
const TIMER_ID: usize = 1;
const MIN_SPOTLIGHT: i32 = 60;
const MAX_SPOTLIGHT: i32 = 1200;

/// Map `settings.focus_dim` (0..=100 percentage, default 65%) into a Win32 alpha byte.
pub fn dim_alpha_from_setting(focus_dim: Option<i8>) -> u8 {
    let pct = focus_dim
        .map(|v| v as i32)
        .filter(|&v| v > 0)
        .unwrap_or(65)
        .clamp(20, 92);
    ((pct * 255) / 100).clamp(50, 235) as u8
}

/// Adjust spotlight size in response to a mouse-wheel delta.
pub fn resize_spotlight(current: i32, wheel_delta: i16) -> i32 {
    let step = if wheel_delta > 0 {
        24
    } else if wheel_delta < 0 {
        -24
    } else {
        0
    };
    (current + step).clamp(MIN_SPOTLIGHT, MAX_SPOTLIGHT)
}

/// Compute the spotlight cutout rectangle `(left, top, right, bottom)` in
/// screen coordinates for cursor `(cx, cy)` on monitor `(mon_l, mon_t, mon_r, mon_b)`.
pub fn compute_spotlight_rect(
    cx: i32,
    cy: i32,
    size: i32,
    band_mode: bool,
    mon_l: i32,
    mon_t: i32,
    mon_r: i32,
    mon_b: i32,
) -> (i32, i32, i32, i32) {
    let mon_w = (mon_r - mon_l).max(1);
    let mon_h = (mon_b - mon_t).max(1);
    let h = size.clamp(MIN_SPOTLIGHT.min(mon_h), mon_h);
    let top = (cy - h / 2).clamp(mon_t, mon_b - h);
    let bottom = top + h;
    if band_mode {
        (mon_l, top, mon_r, bottom)
    } else {
        let w = ((size as f64 * 1.6).round() as i32).clamp(MIN_SPOTLIGHT.min(mon_w), mon_w);
        let left = (cx - w / 2).clamp(mon_l, mon_r - w);
        let right = left + w;
        (left, top, right, bottom)
    }
}

struct FocusState {
    hwnd: HWND,
    desktop: RECT,
    size: i32,
    band_mode: bool,
    cursor: POINT,
    done: bool,
}

thread_local! {
    static FOCUS: UnsafeCell<Option<Box<FocusState>>> = const { UnsafeCell::new(None) };
}

fn with_state<R>(f: impl FnOnce(&mut FocusState) -> R) -> Option<R> {
    FOCUS.with(|cell| {
        let slot = unsafe { &mut *cell.get() };
        slot.as_mut().map(|st| f(st))
    })
}

fn close_focus() {
    with_state(|st| {
        st.done = true;
        unsafe {
            PostMessageW(st.hwnd, WM_NULL, 0, 0);
        }
    });
}

/// Run the standalone Screen Focus spotlight overlay until Esc or right-click.
pub fn run(settings: &ProgramSettings) {
    let desktop = unsafe {
        let l = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let t = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        RECT {
            left: l,
            top: t,
            right: l + w,
            bottom: t + h,
        }
    };
    let size = settings
        .focus_size
        .map(|v| v as i32)
        .filter(|&v| v >= MIN_SPOTLIGHT)
        .unwrap_or(240)
        .clamp(MIN_SPOTLIGHT, MAX_SPOTLIGHT);
    let alpha = dim_alpha_from_setting(settings.focus_dim);

    let mut cur = POINT { x: 0, y: 0 };
    unsafe {
        GetCursorPos(&mut cur);
    }

    let class_name = crate::i18n::wide_nul("FSCaptureFocusOverlay");
    let hinstance = unsafe { GetModuleHandleA(ptr::null()) };
    let wc = WNDCLASSEXW {
        cbSize: mem::size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: ptr::null_mut(),
        hCursor: ptr::null_mut(),
        hbrBackground: ptr::null_mut(),
        lpszMenuName: ptr::null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: ptr::null_mut(),
    };
    unsafe {
        RegisterClassExW(&wc);
    }

    let title = crate::i18n::wide_nul(crate::i18n::t("cmd.screen_focus"));
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            desktop.left,
            desktop.top,
            desktop.right - desktop.left,
            desktop.bottom - desktop.top,
            ptr::null_mut(),
            ptr::null_mut(),
            hinstance,
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        eprintln!("[focus] CreateWindowExW failed");
        return;
    }

    unsafe {
        SetLayeredWindowAttributes(hwnd, SPOTLIGHT_KEY, alpha, LWA_COLORKEY | LWA_ALPHA);
    }

    let mouse_hook =
        unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_ll_proc), ptr::null_mut(), 0) };
    let kbd_hook =
        unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(kbd_ll_proc), ptr::null_mut(), 0) };
    if mouse_hook.is_null() || kbd_hook.is_null() {
        unsafe {
            if !mouse_hook.is_null() {
                UnhookWindowsHookEx(mouse_hook);
            }
            if !kbd_hook.is_null() {
                UnhookWindowsHookEx(kbd_hook);
            }
            DestroyWindow(hwnd);
        }
        return;
    }

    let state = Box::new(FocusState {
        hwnd,
        desktop,
        size,
        band_mode: false,
        cursor: cur,
        done: false,
    });
    FOCUS.with(|cell| unsafe { *cell.get() = Some(state) });

    unsafe {
        ShowWindow(hwnd, SW_SHOWNA);
        SetTimer(hwnd, TIMER_ID, 16, None);
        InvalidateRect(hwnd, ptr::null(), 0);
    }

    let mut msg = unsafe { mem::zeroed() };
    loop {
        if with_state(|st| st.done).unwrap_or(true) {
            break;
        }
        let r = unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) };
        if r <= 0 {
            break;
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if with_state(|st| st.done).unwrap_or(true) {
            break;
        }
    }

    unsafe {
        KillTimer(hwnd, TIMER_ID);
        UnhookWindowsHookEx(mouse_hook);
        UnhookWindowsHookEx(kbd_hook);
        DestroyWindow(hwnd);
    }
    FOCUS.with(|cell| unsafe { *cell.get() = None });
}

fn paint_focus(st: &FocusState) {
    unsafe {
        let mut ps: PAINTSTRUCT = mem::zeroed();
        let hdc = BeginPaint(st.hwnd, &mut ps);
        if hdc.is_null() {
            return;
        }

        let w = st.desktop.right - st.desktop.left;
        let h = st.desktop.bottom - st.desktop.top;
        let full = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        let dim = CreateSolidBrush(DIM_COLOR);
        if !dim.is_null() {
            FillRect(hdc, &full, dim);
            DeleteObject(dim as _);
        }

        let mon = crate::capture::tips::monitor_at(st.cursor.x, st.cursor.y);
        let (sl, st_top, sr, sb) = compute_spotlight_rect(
            st.cursor.x,
            st.cursor.y,
            st.size,
            st.band_mode,
            mon.left,
            mon.top,
            mon.right,
            mon.bottom,
        );
        let spot = RECT {
            left: sl - st.desktop.left,
            top: st_top - st.desktop.top,
            right: sr - st.desktop.left,
            bottom: sb - st.desktop.top,
        };
        let key_brush = CreateSolidBrush(SPOTLIGHT_KEY);
        if !key_brush.is_null() {
            FillRect(hdc, &spot, key_brush);
            DeleteObject(key_brush as _);
        }
        let border = CreateSolidBrush(BORDER_COLOR);
        if !border.is_null() {
            FrameRect(hdc, &spot, border);
            DeleteObject(border as _);
        }

        EndPaint(st.hwnd, &ps);
    }
}

unsafe extern "system" fn mouse_ll_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let info = lp as *const MSLLHOOKSTRUCT;
        if !info.is_null() {
            match wp as u32 {
                0x020A => {
                    // WM_MOUSEWHEEL resizes spotlight.
                    let delta = (((*info).mouseData >> 16) & 0xFFFF) as u16 as i16;
                    with_state(|st| {
                        st.size = resize_spotlight(st.size, delta);
                        InvalidateRect(st.hwnd, ptr::null(), 0);
                    });
                    return 1;
                }
                0x0204 => {
                    // WM_RBUTTONDOWN closes focus overlay.
                    close_focus();
                    return 1;
                }
                _ => {}
            }
        }
    }
    CallNextHookEx(ptr::null_mut(), code, wp, lp)
}

unsafe extern "system" fn kbd_ll_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let info = lp as *const KBDLLHOOKSTRUCT;
        if !info.is_null() && wp as u32 == 0x0100 {
            if crate::capture::a11y::has_screen_reader_or_os_modifier() {
                return CallNextHookEx(ptr::null_mut(), code, wp, lp);
            }
            let vk = (*info).vkCode as u16;
            match vk {
                0x1B => {
                    // VK_ESCAPE
                    close_focus();
                    return 1;
                }
                0x20 => {
                    // VK_SPACE toggles band vs rectangle mode.
                    with_state(|st| {
                        st.band_mode = !st.band_mode;
                        InvalidateRect(st.hwnd, ptr::null(), 0);
                    });
                    return 1;
                }
                0xBB | 0x6B => {
                    // VK_OEM_PLUS | VK_ADD: enlarge spotlight.
                    with_state(|st| {
                        st.size = resize_spotlight(st.size, 120);
                        InvalidateRect(st.hwnd, ptr::null(), 0);
                    });
                    return 1;
                }
                0xBD | 0x6D => {
                    // VK_OEM_MINUS | VK_SUBTRACT: shrink spotlight.
                    with_state(|st| {
                        st.size = resize_spotlight(st.size, -120);
                        InvalidateRect(st.hwnd, ptr::null(), 0);
                    });
                    return 1;
                }
                0x23..=0x28 => {
                    // VK_END, VK_HOME, VK_LEFT..VK_DOWN
                    let (shift, ctrl) = crate::capture::a11y::current_modifiers();
                    let desktop = crate::capture::freeze::DesktopRect::virtual_screen();
                    if let Some((nx, ny)) =
                        crate::capture::a11y::move_cursor_by_key(vk, shift, ctrl, desktop)
                    {
                        with_state(|st| {
                            st.cursor = POINT { x: nx, y: ny };
                            InvalidateRect(st.hwnd, ptr::null(), 0);
                        });
                        return 1;
                    }
                }
                _ => {}
            }
        }
    }
    CallNextHookEx(ptr::null_mut(), code, wp, lp)
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_TIMER => {
            with_state(|st| {
                let mut cur = POINT { x: 0, y: 0 };
                GetCursorPos(&mut cur);
                if cur.x != st.cursor.x || cur.y != st.cursor.y {
                    st.cursor = cur;
                    InvalidateRect(st.hwnd, ptr::null(), 0);
                }
            });
            0
        }
        WM_PAINT => {
            with_state(|st| paint_focus(st));
            0
        }
        WM_CLOSE | WM_DESTROY => {
            with_state(|st| st.done = true);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dim_alpha_handles_defaults_and_clamps() {
        assert_eq!(dim_alpha_from_setting(None), 165);
        assert_eq!(dim_alpha_from_setting(Some(0)), 165);
        assert!(dim_alpha_from_setting(Some(10)) >= 50);
        assert!(dim_alpha_from_setting(Some(100)) <= 235);
    }

    #[test]
    fn resize_spotlight_respects_bounds() {
        assert_eq!(resize_spotlight(240, 120), 264);
        assert_eq!(resize_spotlight(240, -120), 216);
        assert_eq!(resize_spotlight(MIN_SPOTLIGHT, -120), MIN_SPOTLIGHT);
        assert_eq!(resize_spotlight(MAX_SPOTLIGHT, 120), MAX_SPOTLIGHT);
    }

    #[test]
    fn compute_spotlight_rect_band_and_box_clamping() {
        let band = compute_spotlight_rect(500, 10, 200, true, 0, 0, 1920, 1080);
        assert_eq!(band, (0, 0, 1920, 200));

        let box_r = compute_spotlight_rect(1900, 1070, 200, false, 0, 0, 1920, 1080);
        assert_eq!(box_r.2, 1920);
        assert_eq!(box_r.3, 1080);
        assert_eq!(box_r.3 - box_r.1, 200);
        assert_eq!(box_r.2 - box_r.0, 320);
    }
}
