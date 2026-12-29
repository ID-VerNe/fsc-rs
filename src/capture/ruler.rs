//! Standalone On-Screen Pixel Ruler tool (WP-CAP-4).
//!
//! Draggable, resizable topmost translucent pixel ruler with fine pixel ticks
//! and live cursor readout.
//! - Drag body to move; drag either end to resize length.
//! - Press `R` (subject to `SingleKeyShortcutMode`) or double-click to toggle
//!   horizontal / vertical orientation.
//! - Arrow keys nudge position (Shift+arrows: 10 px).
//! - Esc or right-click closes cleanly.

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
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, VK_ADD, VK_CONTROL, VK_DOWN, VK_END, VK_ESCAPE,
    VK_HOME, VK_LEFT, VK_OEM_MINUS, VK_OEM_PLUS, VK_RIGHT, VK_SHIFT, VK_SUBTRACT, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    LoadCursorW, MoveWindow, PostMessageW, RegisterClassExW, SetCursor, SetForegroundWindow,
    SetLayeredWindowAttributes, ShowWindow, TranslateMessage, CS_DBLCLKS, IDC_SIZEALL, IDC_SIZENS,
    IDC_SIZEWE, LWA_ALPHA, SW_SHOW, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NULL, WM_PAINT, WM_RBUTTONUP,
    WM_SETCURSOR, WM_SYSKEYDOWN, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

use crate::capture::overlay_win32::{hiword_i16, loword_i16};
use crate::config::ProgramSettings;

const MIN_RULER_LEN: i32 = 120;
const MAX_RULER_LEN: i32 = 2400;
const RULER_THICKNESS_96: i32 = 64;
const EDGE_MARGIN: i32 = 10;
const DEFAULT_RULER_BG: u32 = 0x00A0F0FF; // Warm ruler yellow in BGR (RGB 255, 240, 160)

/// Single tick mark along a ruler's main axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RulerTick {
    pub pos: i32,
    pub height: i32,
    pub label: Option<i32>,
}

/// Interactive drag hit-zone on the ruler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RulerHitZone {
    Move,
    ResizeStart,
    ResizeEnd,
}

/// Generate pixel ticks along `0..=length` every `step_px` pixels (default 2).
/// - Every 100 px: tall tick (16 px) + numeric label.
/// - Every 50 px: medium-tall tick (12 px).
/// - Every 10 px: medium tick (8 px).
/// - Other steps: minor tick (4 px).
pub fn generate_ticks(length: i32, step_px: i32) -> Vec<RulerTick> {
    let step = step_px.max(1);
    let mut ticks = Vec::new();
    let mut pos = 0;
    while pos <= length {
        let (height, label) = if pos % 100 == 0 {
            (16, Some(pos))
        } else if pos % 50 == 0 {
            (12, None)
        } else if pos % 10 == 0 {
            (8, None)
        } else {
            (4, None)
        };
        ticks.push(RulerTick { pos, height, label });
        pos += step;
    }
    ticks
}

/// Classify a client-local `(x, y)` click into move vs resize-start vs resize-end.
pub fn ruler_hit_zone(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    horizontal: bool,
    edge_margin: i32,
) -> RulerHitZone {
    let (coord, len) = if horizontal { (x, w) } else { (y, h) };
    if coord <= edge_margin {
        RulerHitZone::ResizeStart
    } else if coord >= len - edge_margin {
        RulerHitZone::ResizeEnd
    } else {
        RulerHitZone::Move
    }
}

/// Swap width/height when toggling horizontal <-> vertical orientation.
pub fn toggle_orientation(w: i32, h: i32, horizontal: bool) -> (i32, i32, bool) {
    (h, w, !horizontal)
}

struct RulerState {
    hwnd: HWND,
    dpi: i32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    horizontal: bool,
    bg_color: u32,
    hover_pos: i32,
    drag_zone: Option<RulerHitZone>,
    drag_start_screen: POINT,
    drag_orig_rect: (i32, i32, i32, i32),
    shortcut_mode: crate::config::SingleKeyShortcutMode,
    done: bool,
}

thread_local! {
    static RULER: UnsafeCell<Option<Box<RulerState>>> = const { UnsafeCell::new(None) };
}

fn with_state<R>(f: impl FnOnce(&mut RulerState) -> R) -> Option<R> {
    RULER.with(|cell| {
        let slot = unsafe { &mut *cell.get() };
        slot.as_mut().map(|st| f(st))
    })
}

/// Run the standalone on-screen Pixel Ruler until Esc or right-click.
pub fn run(settings: &ProgramSettings) {
    let dpi = crate::capture::tips::screen_dpi();
    let thickness = crate::capture::tips::scale(RULER_THICKNESS_96, dpi);
    let horizontal = settings.ruler_hori.unwrap_or(true);
    let length = settings
        .ruler_w
        .map(|v| v as i32)
        .filter(|&v| v >= MIN_RULER_LEN)
        .unwrap_or(500)
        .clamp(MIN_RULER_LEN, MAX_RULER_LEN);

    let (w, h) = if horizontal {
        (length, thickness)
    } else {
        (thickness, length)
    };

    let mut cur = POINT { x: 200, y: 200 };
    unsafe {
        GetCursorPos(&mut cur);
    }
    let mon = unsafe { crate::capture::tips::monitor_at(cur.x, cur.y) };
    let x = (cur.x - w / 2).clamp(mon.left, (mon.right - w).max(mon.left));
    let y = (cur.y - h / 2).clamp(mon.top, (mon.bottom - h).max(mon.top));

    let opacity_pct = settings.ruler_opacity.unwrap_or(88).clamp(30, 100) as u32;
    let alpha = ((opacity_pct * 255) / 100).clamp(80, 255) as u8;
    let bg_color = settings
        .ruler_color
        .filter(|&c| c > 0)
        .map(|c| c as u32 & 0x00FFFFFF)
        .unwrap_or(DEFAULT_RULER_BG);

    let class_name = crate::i18n::wide_nul("FSCaptureRuler");
    let hinstance = unsafe { GetModuleHandleA(ptr::null()) };
    let wc = WNDCLASSEXW {
        cbSize: mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_DBLCLKS,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: ptr::null_mut(),
        hCursor: unsafe { LoadCursorW(ptr::null_mut(), IDC_SIZEALL) },
        hbrBackground: ptr::null_mut(),
        lpszMenuName: ptr::null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: ptr::null_mut(),
    };
    unsafe {
        RegisterClassExW(&wc);
    }

    let title = crate::i18n::wide_nul(crate::i18n::t("cmd.ruler"));
    let ex_style = WS_EX_TOOLWINDOW
        | WS_EX_LAYERED
        | if settings.ruler_top_most.unwrap_or(true) {
            WS_EX_TOPMOST
        } else {
            0
        };
    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            x,
            y,
            w,
            h,
            ptr::null_mut(),
            ptr::null_mut(),
            hinstance,
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        eprintln!("[ruler] CreateWindowExW failed");
        return;
    }

    unsafe {
        SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA);
    }

    let state = Box::new(RulerState {
        hwnd,
        dpi,
        x,
        y,
        w,
        h,
        horizontal,
        bg_color,
        hover_pos: 0,
        drag_zone: None,
        drag_start_screen: POINT { x: 0, y: 0 },
        drag_orig_rect: (x, y, w, h),
        shortcut_mode: settings.single_key_shortcut_mode(),
        done: false,
    });
    RULER.with(|cell| unsafe { *cell.get() = Some(state) });

    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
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
        ReleaseCapture();
        DestroyWindow(hwnd);
    }
    RULER.with(|cell| unsafe { *cell.get() = None });
}

fn close_ruler(st: &mut RulerState) {
    st.done = true;
    unsafe {
        PostMessageW(st.hwnd, WM_NULL, 0, 0);
    }
}

fn flip_ruler(st: &mut RulerState) {
    let (nw, nh, nhori) = toggle_orientation(st.w, st.h, st.horizontal);
    st.w = nw;
    st.h = nh;
    st.horizontal = nhori;
    unsafe {
        MoveWindow(st.hwnd, st.x, st.y, st.w, st.h, 1);
        InvalidateRect(st.hwnd, ptr::null(), 0);
    }
}

fn paint_ruler(st: &RulerState) {
    unsafe {
        let mut ps: PAINTSTRUCT = mem::zeroed();
        let hdc = BeginPaint(st.hwnd, &mut ps);
        if hdc.is_null() {
            return;
        }

        let full = RECT {
            left: 0,
            top: 0,
            right: st.w,
            bottom: st.h,
        };
        let bg = CreateSolidBrush(st.bg_color);
        if !bg.is_null() {
            FillRect(hdc, &full, bg);
            DeleteObject(bg as _);
        }
        let border = CreateSolidBrush(0x00404040);
        if !border.is_null() {
            FrameRect(hdc, &full, border);
            DeleteObject(border as _);
        }

        let font = crate::win32_gdi::create_dpi_font(st.dpi, 11, 400, b"Segoe UI\0");
        let old_font = if !font.is_null() {
            SelectObject(hdc, font as _)
        } else {
            ptr::null_mut()
        };
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, 0x00202020);

        let len = if st.horizontal { st.w } else { st.h };
        let ticks = generate_ticks(len, 2);
        let pen = CreatePen(PS_SOLID, 1, 0x00202020);
        if !pen.is_null() {
            let old_pen = SelectObject(hdc, pen as _);
            for tick in &ticks {
                if st.horizontal {
                    // Top edge tick
                    MoveToEx(hdc, tick.pos, 0, ptr::null_mut());
                    LineTo(hdc, tick.pos, tick.height);
                    // Bottom edge tick
                    MoveToEx(hdc, tick.pos, st.h - 1, ptr::null_mut());
                    LineTo(hdc, tick.pos, st.h - 1 - tick.height);
                    if let Some(lbl) = tick.label {
                        if lbl > 0 && tick.pos + 24 < st.w {
                            let w = crate::i18n::wide_nul(&lbl.to_string());
                            TextOutW(
                                hdc,
                                tick.pos + 2,
                                tick.height,
                                w.as_ptr(),
                                (w.len() - 1) as i32,
                            );
                        }
                    }
                } else {
                    // Left edge tick
                    MoveToEx(hdc, 0, tick.pos, ptr::null_mut());
                    LineTo(hdc, tick.height, tick.pos);
                    // Right edge tick
                    MoveToEx(hdc, st.w - 1, tick.pos, ptr::null_mut());
                    LineTo(hdc, st.w - 1 - tick.height, tick.pos);
                    if let Some(lbl) = tick.label {
                        if lbl > 0 && tick.pos + 14 < st.h {
                            let w = crate::i18n::wide_nul(&lbl.to_string());
                            TextOutW(
                                hdc,
                                tick.height + 2,
                                tick.pos - 6,
                                w.as_ptr(),
                                (w.len() - 1) as i32,
                            );
                        }
                    }
                }
            }
            SelectObject(hdc, old_pen);
            DeleteObject(pen as _);
        }

        // Red hover cursor indicator line.
        let red_pen = CreatePen(PS_SOLID, 1, 0x000000DD);
        if !red_pen.is_null() {
            let old_pen = SelectObject(hdc, red_pen as _);
            if st.horizontal {
                MoveToEx(hdc, st.hover_pos, 0, ptr::null_mut());
                LineTo(hdc, st.hover_pos, st.h);
            } else {
                MoveToEx(hdc, 0, st.hover_pos, ptr::null_mut());
                LineTo(hdc, st.w, st.hover_pos);
            }
            SelectObject(hdc, old_pen);
            DeleteObject(red_pen as _);
        }

        // Center readout.
        let readout = if st.horizontal {
            format!(
                "{} px  (L: {} px)  [R: Rotate | Esc: Close]",
                st.hover_pos, st.w
            )
        } else {
            format!("{} / {}", st.hover_pos, st.h)
        };
        let wread = crate::i18n::wide_nul(&readout);
        if st.horizontal {
            TextOutW(
                hdc,
                crate::capture::tips::scale(18, st.dpi),
                st.h / 2 - crate::capture::tips::scale(6, st.dpi),
                wread.as_ptr(),
                (wread.len() - 1) as i32,
            );
        } else {
            TextOutW(
                hdc,
                4,
                st.h / 2 - crate::capture::tips::scale(6, st.dpi),
                wread.as_ptr(),
                (wread.len() - 1) as i32,
            );
        }

        if !old_font.is_null() {
            SelectObject(hdc, old_font);
        }
        if !font.is_null() {
            DeleteObject(font as _);
        }
        EndPaint(st.hwnd, &ps);
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_SETCURSOR => {
            let cursor_id = with_state(|st| {
                let mut pt = POINT { x: 0, y: 0 };
                GetCursorPos(&mut pt);
                let lx = pt.x - st.x;
                let ly = pt.y - st.y;
                match ruler_hit_zone(lx, ly, st.w, st.h, st.horizontal, EDGE_MARGIN) {
                    RulerHitZone::Move => IDC_SIZEALL,
                    RulerHitZone::ResizeStart | RulerHitZone::ResizeEnd => {
                        if st.horizontal {
                            IDC_SIZEWE
                        } else {
                            IDC_SIZENS
                        }
                    }
                }
            })
            .unwrap_or(IDC_SIZEALL);
            SetCursor(LoadCursorW(ptr::null_mut(), cursor_id));
            1
        }
        WM_PAINT => {
            with_state(|st| paint_ruler(st));
            0
        }
        WM_LBUTTONDBLCLK => {
            with_state(flip_ruler);
            0
        }
        WM_LBUTTONDOWN => {
            let lx = loword_i16(lp);
            let ly = hiword_i16(lp);
            with_state(|st| {
                let zone = ruler_hit_zone(lx, ly, st.w, st.h, st.horizontal, EDGE_MARGIN);
                st.drag_zone = Some(zone);
                let mut sp = POINT { x: 0, y: 0 };
                GetCursorPos(&mut sp);
                st.drag_start_screen = sp;
                st.drag_orig_rect = (st.x, st.y, st.w, st.h);
                SetCapture(st.hwnd);
            });
            0
        }
        WM_MOUSEMOVE => {
            let lx = loword_i16(lp);
            let ly = hiword_i16(lp);
            with_state(|st| {
                if let Some(zone) = st.drag_zone {
                    let mut sp = POINT { x: 0, y: 0 };
                    GetCursorPos(&mut sp);
                    let dx = sp.x - st.drag_start_screen.x;
                    let dy = sp.y - st.drag_start_screen.y;
                    let (ox, oy, ow, oh) = st.drag_orig_rect;
                    match zone {
                        RulerHitZone::Move => {
                            st.x = ox + dx;
                            st.y = oy + dy;
                        }
                        RulerHitZone::ResizeEnd => {
                            if st.horizontal {
                                st.w = (ow + dx).clamp(MIN_RULER_LEN, MAX_RULER_LEN);
                            } else {
                                st.h = (oh + dy).clamp(MIN_RULER_LEN, MAX_RULER_LEN);
                            }
                        }
                        RulerHitZone::ResizeStart => {
                            if st.horizontal {
                                let nw = (ow - dx).clamp(MIN_RULER_LEN, MAX_RULER_LEN);
                                st.x = ox + (ow - nw);
                                st.w = nw;
                            } else {
                                let nh = (oh - dy).clamp(MIN_RULER_LEN, MAX_RULER_LEN);
                                st.y = oy + (oh - nh);
                                st.h = nh;
                            }
                        }
                    }
                    MoveWindow(st.hwnd, st.x, st.y, st.w, st.h, 1);
                } else {
                    st.hover_pos = if st.horizontal {
                        lx.clamp(0, st.w)
                    } else {
                        ly.clamp(0, st.h)
                    };
                }
                InvalidateRect(st.hwnd, ptr::null(), 0);
            });
            0
        }
        WM_LBUTTONUP => {
            with_state(|st| {
                if st.drag_zone.is_some() {
                    st.drag_zone = None;
                    ReleaseCapture();
                }
            });
            0
        }
        WM_RBUTTONUP => {
            with_state(close_ruler);
            0
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let vk = wp as u16;
            let shift = GetAsyncKeyState(VK_SHIFT as i32) < 0;
            let ctrl = GetAsyncKeyState(VK_CONTROL as i32) < 0;
            let alt = msg == WM_SYSKEYDOWN || crate::capture::a11y::alt_is_down();
            let step = if shift { 10 } else { 1 };
            let resize_step = if shift { 50 } else { 10 };
            if vk == 0x52 {
                // 'R' toggles horizontal/vertical when allowed by SingleKeyShortcutMode.
                let consumed = with_state(|st| {
                    if crate::capture::a11y::single_key_shortcut_allowed(
                        st.shortcut_mode,
                        ctrl,
                        alt,
                    ) {
                        flip_ruler(st);
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(false);
                if consumed || msg == WM_KEYDOWN {
                    return 0;
                }
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            if msg == WM_SYSKEYDOWN {
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            match vk {
                VK_ESCAPE => {
                    with_state(close_ruler);
                }
                VK_OEM_PLUS | VK_ADD => {
                    with_state(|st| {
                        if st.horizontal {
                            st.w = (st.w + resize_step).clamp(MIN_RULER_LEN, MAX_RULER_LEN);
                            st.hover_pos = st.hover_pos.clamp(0, st.w);
                        } else {
                            st.h = (st.h + resize_step).clamp(MIN_RULER_LEN, MAX_RULER_LEN);
                            st.hover_pos = st.hover_pos.clamp(0, st.h);
                        }
                        MoveWindow(st.hwnd, st.x, st.y, st.w, st.h, 1);
                        InvalidateRect(st.hwnd, ptr::null(), 0);
                    });
                }
                VK_OEM_MINUS | VK_SUBTRACT => {
                    with_state(|st| {
                        if st.horizontal {
                            st.w = (st.w - resize_step).clamp(MIN_RULER_LEN, MAX_RULER_LEN);
                            st.hover_pos = st.hover_pos.clamp(0, st.w);
                        } else {
                            st.h = (st.h - resize_step).clamp(MIN_RULER_LEN, MAX_RULER_LEN);
                            st.hover_pos = st.hover_pos.clamp(0, st.h);
                        }
                        MoveWindow(st.hwnd, st.x, st.y, st.w, st.h, 1);
                        InvalidateRect(st.hwnd, ptr::null(), 0);
                    });
                }
                VK_HOME => {
                    with_state(|st| {
                        st.hover_pos = 0;
                        InvalidateRect(st.hwnd, ptr::null(), 0);
                    });
                }
                VK_END => {
                    with_state(|st| {
                        st.hover_pos = if st.horizontal { st.w } else { st.h };
                        InvalidateRect(st.hwnd, ptr::null(), 0);
                    });
                }
                VK_LEFT if ctrl => {
                    with_state(|st| {
                        if st.horizontal {
                            st.hover_pos = (st.hover_pos - step).clamp(0, st.w);
                            InvalidateRect(st.hwnd, ptr::null(), 0);
                        }
                    });
                }
                VK_RIGHT if ctrl => {
                    with_state(|st| {
                        if st.horizontal {
                            st.hover_pos = (st.hover_pos + step).clamp(0, st.w);
                            InvalidateRect(st.hwnd, ptr::null(), 0);
                        }
                    });
                }
                VK_UP if ctrl => {
                    with_state(|st| {
                        if !st.horizontal {
                            st.hover_pos = (st.hover_pos - step).clamp(0, st.h);
                            InvalidateRect(st.hwnd, ptr::null(), 0);
                        }
                    });
                }
                VK_DOWN if ctrl => {
                    with_state(|st| {
                        if !st.horizontal {
                            st.hover_pos = (st.hover_pos + step).clamp(0, st.h);
                            InvalidateRect(st.hwnd, ptr::null(), 0);
                        }
                    });
                }
                VK_LEFT => {
                    with_state(|st| {
                        st.x -= step;
                        MoveWindow(st.hwnd, st.x, st.y, st.w, st.h, 1);
                    });
                }
                VK_RIGHT => {
                    with_state(|st| {
                        st.x += step;
                        MoveWindow(st.hwnd, st.x, st.y, st.w, st.h, 1);
                    });
                }
                VK_UP => {
                    with_state(|st| {
                        st.y -= step;
                        MoveWindow(st.hwnd, st.x, st.y, st.w, st.h, 1);
                    });
                }
                VK_DOWN => {
                    with_state(|st| {
                        st.y += step;
                        MoveWindow(st.hwnd, st.x, st.y, st.w, st.h, 1);
                    });
                }
                _ => {}
            }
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
    fn generate_ticks_assigns_heights_and_labels() {
        let ticks = generate_ticks(100, 10);
        assert_eq!(ticks.len(), 11);
        assert_eq!(
            ticks[0],
            RulerTick {
                pos: 0,
                height: 16,
                label: Some(0)
            }
        );
        assert_eq!(
            ticks[1],
            RulerTick {
                pos: 10,
                height: 8,
                label: None
            }
        );
        assert_eq!(
            ticks[5],
            RulerTick {
                pos: 50,
                height: 12,
                label: None
            }
        );
        assert_eq!(
            ticks[10],
            RulerTick {
                pos: 100,
                height: 16,
                label: Some(100)
            }
        );
    }

    #[test]
    fn ruler_hit_zone_detects_ends_and_body() {
        assert_eq!(
            ruler_hit_zone(5, 30, 500, 64, true, 10),
            RulerHitZone::ResizeStart
        );
        assert_eq!(
            ruler_hit_zone(495, 30, 500, 64, true, 10),
            RulerHitZone::ResizeEnd
        );
        assert_eq!(
            ruler_hit_zone(250, 30, 500, 64, true, 10),
            RulerHitZone::Move
        );
        assert_eq!(
            ruler_hit_zone(30, 5, 64, 500, false, 10),
            RulerHitZone::ResizeStart
        );
    }

    #[test]
    fn toggle_orientation_swaps_dimensions() {
        assert_eq!(toggle_orientation(500, 64, true), (64, 500, false));
        assert_eq!(toggle_orientation(64, 500, false), (500, 64, true));
    }
}
