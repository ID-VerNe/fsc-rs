//! Standalone Screen Color Picker tool (WP-CAP-4).
//!
//! Displays a topmost floating loupe window following the cursor with a live
//! zoomed pixel grid, color swatch, and RGB / HEX / HSV readouts.
//! Left-click copies `#RRGGBB` to the Windows clipboard and closes.
//! Esc or right-click cancels and closes cleanly.

use std::cell::UnsafeCell;
use std::mem;
use std::ptr;

use windows_sys::Win32::Foundation::{GlobalFree, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreatePen, CreateSolidBrush, DeleteObject, EndPaint, FillRect, FrameRect, GetDC,
    GetPixel, GetStockObject, InvalidateRect, Rectangle, ReleaseDC, SelectObject, SetBkMode,
    SetTextColor, StretchBlt, TextOutW, NULL_BRUSH, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, SetClipboardData};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
    GetMessageW, KillTimer, MoveWindow, PostMessageW, RegisterClassExW, SetTimer,
    SetWindowsHookExW, ShowWindow, TranslateMessage, UnhookWindowsHookEx, HC_ACTION,
    KBDLLHOOKSTRUCT, MSLLHOOKSTRUCT, SW_SHOWNA, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_CLOSE, WM_DESTROY,
    WM_ERASEBKGND, WM_GETOBJECT, WM_NULL, WM_PAINT, WM_SYSCOLORCHANGE, WM_TIMER, WNDCLASSEXW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::config::ProgramSettings;

const CF_UNICODETEXT: u32 = 13;
const TIMER_ID: usize = 1;
const LOUPE_SRC_CELLS: i32 = 11; // 11x11 pixels around cursor
const WIN_W_96: i32 = 228;
const WIN_H_96: i32 = 176;

/// Unpack a Win32 `COLORREF` (`0x00BBGGRR`) into `(r, g, b)`.
pub fn colorref_to_rgb(c: u32) -> (u8, u8, u8) {
    (
        (c & 0xFF) as u8,
        ((c >> 8) & 0xFF) as u8,
        ((c >> 16) & 0xFF) as u8,
    )
}

/// Format `(r, g, b)` as `#RRGGBB`.
pub fn format_hex(r: u8, g: u8, b: u8) -> String {
    format!("#{:02X}{:02X}{:02X}", r, g, b)
}

/// Format `(r, g, b)` as `R, G, B`.
pub fn format_rgb(r: u8, g: u8, b: u8) -> String {
    format!("{}, {}, {}", r, g, b)
}

/// Convert 8-bit `(r, g, b)` to `(hue_deg 0..360, sat_pct 0..=100, val_pct 0..=100)`.
pub fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (u16, u8, u8) {
    let rf = r as f64 / 255.0;
    let gf = g as f64 / 255.0;
    let bf = b as f64 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let delta = max - min;

    let h = if delta == 0.0 {
        0.0
    } else if (max - rf).abs() < f64::EPSILON {
        60.0 * (((gf - bf) / delta).rem_euclid(6.0))
    } else if (max - gf).abs() < f64::EPSILON {
        60.0 * (((bf - rf) / delta) + 2.0)
    } else {
        60.0 * (((rf - gf) / delta) + 4.0)
    };
    let s = if max == 0.0 { 0.0 } else { delta / max };
    let v = max;

    let h_deg = (h.round() as i32).rem_euclid(360) as u16;
    let s_pct = (s * 100.0).round().clamp(0.0, 100.0) as u8;
    let v_pct = (v * 100.0).round().clamp(0.0, 100.0) as u8;
    (h_deg, s_pct, v_pct)
}

/// Format `(r, g, b)` as `H°, S%, V%`.
pub fn format_hsv(r: u8, g: u8, b: u8) -> String {
    let (h, s, v) = rgb_to_hsv(r, g, b);
    format!("{}°, {}%, {}%", h, s, v)
}

/// Position the floating loupe window offset from `(cx, cy)`, flipping inside
/// the monitor rectangle when near the right or bottom edge.
pub fn loupe_origin_for_cursor(
    (cx, cy): (i32, i32),
    (win_w, win_h): (i32, i32),
    (mon_l, mon_t, mon_r, mon_b): (i32, i32, i32, i32),
) -> (i32, i32) {
    let offset = 22;
    let mut x = cx + offset;
    let mut y = cy + offset;
    if x + win_w > mon_r {
        x = cx - offset - win_w;
    }
    if y + win_h > mon_b {
        y = cy - offset - win_h;
    }
    (
        x.clamp(mon_l, (mon_r - win_w).max(mon_l)),
        y.clamp(mon_t, (mon_b - win_h).max(mon_t)),
    )
}

/// Copy UTF-8 text to the Windows clipboard as `CF_UNICODETEXT`.
pub fn copy_text_to_clipboard(text: &str) -> bool {
    let wide = crate::i18n::wide_nul(text);
    let byte_len = wide.len() * mem::size_of::<u16>();
    unsafe {
        if !crate::editor::clipboard::open_clipboard_with_retry(ptr::null_mut()) {
            return false;
        }
        EmptyClipboard();
        let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
        if hmem.is_null() {
            CloseClipboard();
            return false;
        }
        let ptr_mem = GlobalLock(hmem) as *mut u16;
        if ptr_mem.is_null() {
            GlobalFree(hmem);
            CloseClipboard();
            return false;
        }
        ptr::copy_nonoverlapping(wide.as_ptr(), ptr_mem, wide.len());
        GlobalUnlock(hmem);
        let ok = !SetClipboardData(CF_UNICODETEXT, hmem).is_null();
        if !ok {
            GlobalFree(hmem);
        }
        CloseClipboard();
        ok
    }
}

struct PickerState {
    hwnd: HWND,
    dpi: i32,
    win_w: i32,
    win_h: i32,
    cursor: POINT,
    rgb: (u8, u8, u8),
    picked: Option<(u8, u8, u8)>,
    done: bool,
    announcer: crate::a11y::ThrottledAnnouncer,
}

thread_local! {
    static PICKER: UnsafeCell<Option<Box<PickerState>>> = const { UnsafeCell::new(None) };
}

fn with_state<R>(f: impl FnOnce(&mut PickerState) -> R) -> Option<R> {
    PICKER.with(|cell| {
        let slot = unsafe { &mut *cell.get() };
        slot.as_mut().map(|st| f(st))
    })
}

fn close_picker(picked: Option<(u8, u8, u8)>) {
    with_state(|st| {
        st.picked = picked;
        st.done = true;
        unsafe {
            PostMessageW(st.hwnd, WM_NULL, 0, 0);
        }
    });
}

/// Run the standalone Screen Color Picker. On left-click, copies `#RRGGBB` to
/// the clipboard and closes; Esc or right-click cancels.
pub fn run(_settings: &ProgramSettings) {
    let dpi = crate::capture::tips::screen_dpi();
    let win_w = crate::capture::tips::scale(WIN_W_96, dpi);
    let win_h = crate::capture::tips::scale(WIN_H_96, dpi);

    let mut cur = POINT { x: 0, y: 0 };
    unsafe {
        GetCursorPos(&mut cur);
    }
    let mon = unsafe { crate::capture::tips::monitor_at(cur.x, cur.y) };
    let (ox, oy) = loupe_origin_for_cursor(
        (cur.x, cur.y),
        (win_w, win_h),
        (mon.left, mon.top, mon.right, mon.bottom),
    );

    let class_name = crate::i18n::wide_nul("FSCaptureColorPicker");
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

    let title_str = crate::i18n::t("cmd.color_picker");
    let title = crate::i18n::wide_nul(title_str);
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            ox,
            oy,
            win_w,
            win_h,
            ptr::null_mut(),
            ptr::null_mut(),
            hinstance,
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        eprintln!("[color_picker] CreateWindowExW failed");
        return;
    }
    crate::a11y::register_live_window(
        hwnd,
        title_str,
        "capture.color_picker",
        crate::a11y::LiveSetting::Polite,
    );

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

    let state = Box::new(PickerState {
        hwnd,
        dpi,
        win_w,
        win_h,
        cursor: cur,
        rgb: sample_screen_pixel(cur.x, cur.y),
        picked: None,
        done: false,
        announcer: crate::a11y::ThrottledAnnouncer::default_overlay(),
    });
    PICKER.with(|cell| unsafe { *cell.get() = Some(state) });

    unsafe {
        ShowWindow(hwnd, SW_SHOWNA);
        SetTimer(hwnd, TIMER_ID, 30, None);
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

    let picked = PICKER.with(|cell| {
        let slot = unsafe { &mut *cell.get() };
        slot.take().and_then(|st| st.picked)
    });
    if let Some((r, g, b)) = picked {
        let hex = format_hex(r, g, b);
        let _ = copy_text_to_clipboard(&hex);
    }
}

fn sample_screen_pixel(x: i32, y: i32) -> (u8, u8, u8) {
    unsafe {
        let hdc = GetDC(ptr::null_mut());
        if hdc.is_null() {
            return (0, 0, 0);
        }
        let c = GetPixel(hdc, x, y);
        ReleaseDC(ptr::null_mut(), hdc);
        if c == 0xFFFFFFFF {
            (0, 0, 0)
        } else {
            colorref_to_rgb(c)
        }
    }
}

fn update_from_cursor(st: &mut PickerState) {
    let mut cur = POINT { x: 0, y: 0 };
    unsafe {
        GetCursorPos(&mut cur);
    }
    st.cursor = cur;
    st.rgb = sample_screen_pixel(cur.x, cur.y);
    let mon = unsafe { crate::capture::tips::monitor_at(cur.x, cur.y) };
    let (ox, oy) = loupe_origin_for_cursor(
        (cur.x, cur.y),
        (st.win_w, st.win_h),
        (mon.left, mon.top, mon.right, mon.bottom),
    );
    unsafe {
        MoveWindow(st.hwnd, ox, oy, st.win_w, st.win_h, 0);
        InvalidateRect(st.hwnd, ptr::null(), 0);
    }
    let (r, g, b) = st.rgb;
    let label = format!("{}, RGB {}", format_hex(r, g, b), format_rgb(r, g, b));
    let text = crate::i18n::t("a11y.color_status").replace("{name}", &label);
    st.announcer
        .announce_if_ready(st.hwnd, &text, "capture.color");
}

fn paint_picker(st: &PickerState) {
    unsafe {
        let mut ps: PAINTSTRUCT = mem::zeroed();
        let hdc = BeginPaint(st.hwnd, &mut ps);
        if hdc.is_null() {
            return;
        }

        let s = |v: i32| crate::capture::tips::scale(v, st.dpi);
        let full = RECT {
            left: 0,
            top: 0,
            right: st.win_w,
            bottom: st.win_h,
        };
        let pal = crate::theme::current();
        let bg = CreateSolidBrush(pal.overlay_bg.to_colorref());
        if !bg.is_null() {
            FillRect(hdc, &full, bg);
            DeleteObject(bg as _);
        }
        let border = CreateSolidBrush(pal.overlay_border.to_colorref());
        if !border.is_null() {
            FrameRect(hdc, &full, border);
            DeleteObject(border as _);
        }

        // Loupe area on the left: 11x11 live pixels zoomed to 99x99 (at 96 DPI).
        let pad = s(8);
        let cell = s(9).max(3);
        let loupe_size = cell * LOUPE_SRC_CELLS;
        let loupe_x = pad;
        let loupe_y = pad;

        let hdc_screen = GetDC(ptr::null_mut());
        if !hdc_screen.is_null() {
            let half = LOUPE_SRC_CELLS / 2;
            StretchBlt(
                hdc,
                loupe_x,
                loupe_y,
                loupe_size,
                loupe_size,
                hdc_screen,
                st.cursor.x - half,
                st.cursor.y - half,
                LOUPE_SRC_CELLS,
                LOUPE_SRC_CELLS,
                SRCCOPY,
            );
            ReleaseDC(ptr::null_mut(), hdc_screen);
        }

        // Center pixel reticle inside loupe.
        let center_x = loupe_x + (LOUPE_SRC_CELLS / 2) * cell;
        let center_y = loupe_y + (LOUPE_SRC_CELLS / 2) * cell;
        let pen = CreatePen(PS_SOLID, 1, 0x000000FF);
        if !pen.is_null() {
            let old_pen = SelectObject(hdc, pen as _);
            let old_brush = SelectObject(hdc, GetStockObject(NULL_BRUSH));
            Rectangle(
                hdc,
                center_x,
                center_y,
                center_x + cell + 1,
                center_y + cell + 1,
            );
            SelectObject(hdc, old_brush);
            SelectObject(hdc, old_pen);
            DeleteObject(pen as _);
        }

        // Swatch + readout on the right.
        let (r, g, b) = st.rgb;
        let right_x = loupe_x + loupe_size + s(10);
        let swatch_r = RECT {
            left: right_x,
            top: pad,
            right: st.win_w - pad,
            bottom: pad + s(32),
        };
        let swatch_color = ((b as u32) << 16) | ((g as u32) << 8) | (r as u32);
        let sw_brush = CreateSolidBrush(swatch_color);
        if !sw_brush.is_null() {
            FillRect(hdc, &swatch_r, sw_brush);
            DeleteObject(sw_brush as _);
        }
        let sw_frame = CreateSolidBrush(pal.overlay_swatch_frame.to_colorref());
        if !sw_frame.is_null() {
            FrameRect(hdc, &swatch_r, sw_frame);
            DeleteObject(sw_frame as _);
        }

        let font = crate::win32_gdi::create_dpi_font(st.dpi, 12, 400, b"Consolas\0");
        let old_font = if !font.is_null() {
            SelectObject(hdc, font as _)
        } else {
            ptr::null_mut()
        };
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, pal.overlay_text.to_colorref());

        let lines = [
            format!("HEX {}", format_hex(r, g, b)),
            format!("RGB {}", format_rgb(r, g, b)),
            format!("HSV {}", format_hsv(r, g, b)),
            format!("POS {},{}", st.cursor.x, st.cursor.y),
        ];
        let mut ty = swatch_r.bottom + s(6);
        let step_y = s(17);
        for line in &lines {
            let w = crate::i18n::wide_nul(line);
            TextOutW(hdc, right_x, ty, w.as_ptr(), (w.len() - 1) as i32);
            ty += step_y;
        }

        // Footer hint across the bottom.
        SetTextColor(hdc, pal.overlay_muted_text.to_colorref());
        let hint = crate::i18n::wide_nul("Click/Enter: Copy  |  Arrows: Move  |  Esc: Cancel");
        TextOutW(
            hdc,
            pad,
            st.win_h - s(22),
            hint.as_ptr(),
            (hint.len() - 1) as i32,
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
        if !info.is_null() {
            match wp as u32 {
                0x0201 => {
                    // WM_LBUTTONDOWN: pick pixel under cursor and close.
                    let pt = (*info).pt;
                    let rgb = sample_screen_pixel(pt.x, pt.y);
                    close_picker(Some(rgb));
                    return 1;
                }
                0x0204 => {
                    // WM_RBUTTONDOWN: cancel.
                    close_picker(None);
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
                    close_picker(None);
                    return 1;
                }
                0x0D | 0x20 => {
                    // VK_RETURN | VK_SPACE: sample pixel under cursor and copy.
                    let mut cur = POINT { x: 0, y: 0 };
                    GetCursorPos(&mut cur);
                    let rgb = sample_screen_pixel(cur.x, cur.y);
                    close_picker(Some(rgb));
                    return 1;
                }
                0x23..=0x28 => {
                    // VK_END, VK_HOME, VK_LEFT..VK_DOWN
                    let (shift, ctrl) = crate::capture::a11y::current_modifiers();
                    let desktop = crate::capture::freeze::DesktopRect::virtual_screen();
                    if crate::capture::a11y::move_cursor_by_key(vk, shift, ctrl, desktop).is_some()
                    {
                        with_state(update_from_cursor);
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
            with_state(update_from_cursor);
            0
        }
        WM_PAINT => {
            with_state(|st| paint_picker(st));
            0
        }
        WM_GETOBJECT => {
            if let Some(lr) = crate::a11y::handle_wm_getobject(hwnd, wp, lp) {
                return lr;
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_SYSCOLORCHANGE => {
            crate::theme::refresh();
            InvalidateRect(hwnd, ptr::null(), 1);
            0
        }
        WM_CLOSE => {
            with_state(|st| st.done = true);
            0
        }
        WM_DESTROY => {
            crate::a11y::disconnect_window(hwnd);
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
    fn colorref_and_hex_rgb_formatting() {
        assert_eq!(colorref_to_rgb(0x00112233), (0x33, 0x22, 0x11));
        assert_eq!(format_hex(255, 0, 128), "#FF0080");
        assert_eq!(format_rgb(10, 20, 30), "10, 20, 30");
    }

    #[test]
    fn rgb_to_hsv_primaries_and_grays() {
        assert_eq!(rgb_to_hsv(255, 0, 0), (0, 100, 100));
        assert_eq!(rgb_to_hsv(0, 255, 0), (120, 100, 100));
        assert_eq!(rgb_to_hsv(0, 0, 255), (240, 100, 100));
        assert_eq!(rgb_to_hsv(0, 0, 0), (0, 0, 0));
        assert_eq!(rgb_to_hsv(255, 255, 255), (0, 0, 100));
        assert_eq!(format_hsv(255, 255, 0), "60°, 100%, 100%");
    }

    #[test]
    fn loupe_origin_flips_near_bottom_right_edge() {
        let (x, y) = loupe_origin_for_cursor((1900, 1060), (200, 150), (0, 0, 1920, 1080));
        assert!(x + 200 <= 1920);
        assert!(y + 150 <= 1080);
        assert!(x < 1900);
        assert!(y < 1060);
    }
}
