//! Standalone Screen Crosshair tool (WP-CAP-4).
//!
//! Full-screen layered click-through transparent overlay drawing horizontal and
//! vertical crosshair lines intersecting at the live cursor with a compact
//! `(x, y)` coordinate HUD. Esc or right-click closes cleanly.

use std::cell::UnsafeCell;
use std::mem;
use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreatePen, CreateSolidBrush, DeleteObject, EndPaint, FillRect, FrameRect,
    InvalidateRect, LineTo, MoveToEx, SelectObject, SetBkMode, SetTextColor, TextOutW, PAINTSTRUCT,
    PS_SOLID, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
    GetMessageW, GetSystemMetrics, KillTimer, PostMessageW, RegisterClassExW,
    SetLayeredWindowAttributes, SetTimer, SetWindowsHookExW, ShowWindow, TranslateMessage,
    UnhookWindowsHookEx, HC_ACTION, KBDLLHOOKSTRUCT, LWA_COLORKEY, MSLLHOOKSTRUCT,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOWNA,
    WH_KEYBOARD_LL, WH_MOUSE_LL, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_NULL, WM_PAINT, WM_TIMER,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::config::ProgramSettings;

/// Transparent chroma key (`RGB(1, 0, 1)`).
const CHROMA_KEY: u32 = 0x00010001;
/// Crosshair line colour (bright red in BGR).
const LINE_COLOR: u32 = 0x000000FF;
const TIMER_ID: usize = 1;

/// Format screen coordinates for the crosshair HUD.
pub fn format_coords(x: i32, y: i32) -> String {
    format!("X: {}, Y: {}", x, y)
}

/// Compute HUD top-left `(x, y)` in screen coordinates near the cursor,
/// flipping inside the monitor when near edges.
pub fn hud_origin_for_cursor(
    cx: i32,
    cy: i32,
    hud_w: i32,
    hud_h: i32,
    mon_l: i32,
    mon_t: i32,
    mon_r: i32,
    mon_b: i32,
) -> (i32, i32) {
    let gap = 14;
    let mut x = cx + gap;
    let mut y = cy + gap;
    if x + hud_w > mon_r {
        x = cx - gap - hud_w;
    }
    if y + hud_h > mon_b {
        y = cy - gap - hud_h;
    }
    (
        x.clamp(mon_l, (mon_r - hud_w).max(mon_l)),
        y.clamp(mon_t, (mon_b - hud_h).max(mon_t)),
    )
}

struct CrosshairState {
    hwnd: HWND,
    desktop: RECT,
    dpi: i32,
    thin: bool,
    cursor: POINT,
    done: bool,
}

thread_local! {
    static CROSSHAIR: UnsafeCell<Option<Box<CrosshairState>>> = const { UnsafeCell::new(None) };
}

fn with_state<R>(f: impl FnOnce(&mut CrosshairState) -> R) -> Option<R> {
    CROSSHAIR.with(|cell| {
        let slot = unsafe { &mut *cell.get() };
        slot.as_mut().map(|st| f(st))
    })
}

fn close_crosshair() {
    with_state(|st| {
        st.done = true;
        unsafe {
            PostMessageW(st.hwnd, WM_NULL, 0, 0);
        }
    });
}

/// Run the standalone Screen Crosshair overlay until Esc or right-click.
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
    let dpi = crate::capture::tips::screen_dpi();
    let thin = settings.ch_thin.unwrap_or(true);
    let mut cur = POINT { x: 0, y: 0 };
    unsafe {
        GetCursorPos(&mut cur);
    }

    let class_name = crate::i18n::wide_nul("FSCaptureCrosshair");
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

    let title = crate::i18n::wide_nul(crate::i18n::t("cmd.crosshair"));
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
        eprintln!("[crosshair] CreateWindowExW failed");
        return;
    }

    unsafe {
        SetLayeredWindowAttributes(hwnd, CHROMA_KEY, 0, LWA_COLORKEY);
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

    let state = Box::new(CrosshairState {
        hwnd,
        desktop,
        dpi,
        thin,
        cursor: cur,
        done: false,
    });
    CROSSHAIR.with(|cell| unsafe { *cell.get() = Some(state) });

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
    CROSSHAIR.with(|cell| unsafe { *cell.get() = None });
}

fn paint_crosshair(st: &CrosshairState) {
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
        let key_brush = CreateSolidBrush(CHROMA_KEY);
        if !key_brush.is_null() {
            FillRect(hdc, &full, key_brush);
            DeleteObject(key_brush as _);
        }

        let lx = st.cursor.x - st.desktop.left;
        let ly = st.cursor.y - st.desktop.top;
        let pen_w = if st.thin { 1 } else { 2 };
        let pen = CreatePen(PS_SOLID as i32, pen_w, LINE_COLOR);
        if !pen.is_null() {
            let old_pen = SelectObject(hdc, pen as _);
            MoveToEx(hdc, 0, ly, ptr::null_mut());
            LineTo(hdc, w, ly);
            MoveToEx(hdc, lx, 0, ptr::null_mut());
            LineTo(hdc, lx, h);
            SelectObject(hdc, old_pen);
            DeleteObject(pen as _);
        }

        // Coordinate HUD near cursor.
        let s = |v: i32| crate::capture::tips::scale(v, st.dpi);
        let hud_w = s(116);
        let hud_h = s(24);
        let mon = crate::capture::tips::monitor_at(st.cursor.x, st.cursor.y);
        let (sx, sy) = hud_origin_for_cursor(
            st.cursor.x,
            st.cursor.y,
            hud_w,
            hud_h,
            mon.left,
            mon.top,
            mon.right,
            mon.bottom,
        );
        let hx = sx - st.desktop.left;
        let hy = sy - st.desktop.top;
        let hud_r = RECT {
            left: hx,
            top: hy,
            right: hx + hud_w,
            bottom: hy + hud_h,
        };
        let bg = CreateSolidBrush(0x001E1E1E);
        if !bg.is_null() {
            FillRect(hdc, &hud_r, bg);
            DeleteObject(bg as _);
        }
        let brd = CreateSolidBrush(0x00808080);
        if !brd.is_null() {
            FrameRect(hdc, &hud_r, brd);
            DeleteObject(brd as _);
        }
        let font = crate::win32_gdi::create_dpi_font(st.dpi, 12, 600, b"Consolas\0");
        let old_font = if !font.is_null() {
            SelectObject(hdc, font as _)
        } else {
            ptr::null_mut()
        };
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, 0x00FFFFFF);
        let text = crate::i18n::wide_nul(&format_coords(st.cursor.x, st.cursor.y));
        TextOutW(
            hdc,
            hx + s(6),
            hy + s(4),
            text.as_ptr(),
            (text.len() - 1) as i32,
        );
        if !old_font.is_null() {
            SelectObject(hdc, old_font);
        }
        if !font.is_null() {
            DeleteObject(font as _);
        }

        EndPaint(st.hwnd, &ps);
    }
}

unsafe extern "system" fn mouse_ll_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let info = lp as *const MSLLHOOKSTRUCT;
        if !info.is_null() && wp as u32 == 0x0204 {
            // WM_RBUTTONDOWN closes crosshair.
            close_crosshair();
            return 1;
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
                    close_crosshair();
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
            with_state(|st| paint_crosshair(st));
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
    fn format_coords_displays_xy() {
        assert_eq!(format_coords(120, -45), "X: 120, Y: -45");
    }

    #[test]
    fn hud_origin_flips_at_edges() {
        let (x, y) = hud_origin_for_cursor(1900, 1070, 120, 24, 0, 0, 1920, 1080);
        assert!(x + 120 <= 1920);
        assert!(y + 24 <= 1080);
        assert!(x < 1900 && y < 1070);
    }
}
