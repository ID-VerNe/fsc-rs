//! Fixed-size region capture (spec 01 / WP-CAP-3).
//!
//! Flow: freeze the virtual desktop into a 24-bit DIB -> show a fullscreen
//! borderless topmost overlay with a movable fixed-size frame following the
//! cursor -> user positions the rectangle and clicks or presses Enter/Space to
//! capture. Arrow keys nudge by 1 px (10 px with Shift); `+`/`-` or mouse wheel
//! resize; right-click opens a preset size menu; Esc cancels.

use std::cell::UnsafeCell;
use std::mem;
use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreatePen, CreateSolidBrush, DeleteObject, EndPaint, FillRect,
    GetStockObject, InvalidateRect, Rectangle, SelectObject, SetBkMode, SetTextColor, TextOutW,
    NULL_BRUSH, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_ADD, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_OEM_MINUS, VK_OEM_PLUS,
    VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_SUBTRACT, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, LoadCursorW, PostMessageW, RegisterClassExW,
    SetCursor, SetForegroundWindow, ShowWindow, TrackPopupMenu, TranslateMessage, IDC_CROSS,
    MF_SEPARATOR, MF_STRING, SW_SHOW, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_CLOSE, WM_DESTROY,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NULL, WM_PAINT,
    WM_RBUTTONUP, WM_SETCURSOR, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::capture::freeze::{DesktopRect, FrozenDesktop};
use crate::capture::overlay::CaptureResult;
use crate::config::ProgramSettings;
use crate::win32_gdi::DibSection;

const DEFAULT_FIXED_W: i32 = 640;
const DEFAULT_FIXED_H: i32 = 480;
const MIN_FIXED_SIZE: i32 = 16;
const FRAME_COLOR: u32 = 0x000000FF; // Red (BGR)

/// Quick-resize presets offered on right-click.
const PRESETS: &[(u32, i32, i32, &str)] = &[
    (101, 320, 240, "320 x 240"),
    (102, 640, 480, "640 x 480"),
    (103, 800, 600, "800 x 600"),
    (104, 1024, 768, "1024 x 768"),
    (105, 1280, 720, "1280 x 720"),
    (106, 1920, 1080, "1920 x 1080"),
];
const CMD_CANCEL: u32 = 199;

struct FixedState {
    hwnd: HWND,
    desktop: DesktopRect,
    master: DibSection,
    work: DibSection,
    dpi: i32,
    /// Current capture box in desktop-relative coordinates `(x, y, w, h)`.
    rect_x: i32,
    rect_y: i32,
    rect_w: i32,
    rect_h: i32,
    result: Option<CaptureResult>,
    done: bool,
}

thread_local! {
    static FIXED: UnsafeCell<Option<Box<FixedState>>> = const { UnsafeCell::new(None) };
}

fn with_state<R>(f: impl FnOnce(&mut FixedState) -> R) -> Option<R> {
    FIXED.with(|cell| {
        let slot = unsafe { &mut *cell.get() };
        slot.as_mut().map(|st| f(st))
    })
}

/// Resolve initial `(width, height)` from `ProgramSettings`, falling back to
/// `640 x 480` when absent or `<= 0`.
pub fn default_fixed_size(settings: &ProgramSettings) -> (i32, i32) {
    let w = settings
        .fixed_size_w
        .map(|v| v as i32)
        .filter(|&v| v > 0)
        .unwrap_or(DEFAULT_FIXED_W);
    let h = settings
        .fixed_size_h
        .map(|v| v as i32)
        .filter(|&v| v > 0)
        .unwrap_or(DEFAULT_FIXED_H);
    (w, h)
}

/// Center a `w x h` box on `(cx, cy)` and clamp it fully within
/// `[0, desk_w) x [0, desk_h)`. Returns `(x, y, clamped_w, clamped_h)`.
pub fn clamp_fixed_rect(
    cx: i32,
    cy: i32,
    w: i32,
    h: i32,
    desk_w: i32,
    desk_h: i32,
) -> (i32, i32, i32, i32) {
    let cw = w.clamp(1, desk_w.max(1));
    let ch = h.clamp(1, desk_h.max(1));
    let max_x = (desk_w - cw).max(0);
    let max_y = (desk_h - ch).max(0);
    let x = (cx - cw / 2).clamp(0, max_x);
    let y = (cy - ch / 2).clamp(0, max_y);
    (x, y, cw, ch)
}

/// Adjust `(w, h)` by `(dw, dh)` and clamp into `[MIN_FIXED_SIZE, desk]`.
pub fn adjust_fixed_size(w: i32, h: i32, dw: i32, dh: i32, desk_w: i32, desk_h: i32) -> (i32, i32) {
    let min_w = MIN_FIXED_SIZE.min(desk_w.max(1));
    let min_h = MIN_FIXED_SIZE.min(desk_h.max(1));
    let nw = (w + dw).clamp(min_w, desk_w.max(1));
    let nh = (h + dh).clamp(min_h, desk_h.max(1));
    (nw, nh)
}

/// Crop a rectangular `(x, y, w, h)` slice out of a 24-bit BGR `master` DIB.
pub fn crop_rect_bgr(master: &[u8], stride: usize, x: i32, y: i32, w: i32, h: i32) -> Vec<u8> {
    let mut pixels = vec![0u8; (w as usize) * (h as usize) * 3];
    let row_bytes = (w as usize) * 3;
    for row in 0..h as usize {
        let src = (y as usize + row) * stride + (x as usize) * 3;
        let dst = row * row_bytes;
        pixels[dst..dst + row_bytes].copy_from_slice(&master[src..src + row_bytes]);
    }
    pixels
}

fn loword_i16(lp: LPARAM) -> i32 {
    (lp as usize & 0xFFFF) as u16 as i16 as i32
}

fn hiword_i16(lp: LPARAM) -> i32 {
    ((lp as usize >> 16) & 0xFFFF) as u16 as i16 as i32
}

/// Entry point for Fixed-Size Region capture.
/// Returns `Some(CaptureResult)` on accept, `None` on cancel or startup failure.
pub fn run(settings: &ProgramSettings) -> Option<CaptureResult> {
    let include_cursor = settings.display_mouse_cursor.unwrap_or(false);
    let frozen = match FrozenDesktop::grab(include_cursor) {
        Some(f) => f,
        None => {
            crate::capture::note_capture_failure("fixed_region: freeze desktop snapshot failed");
            return None;
        }
    };
    let desktop = frozen.rect;
    if desktop.width <= 0 || desktop.height <= 0 {
        crate::capture::note_capture_failure("fixed_region: desktop has zero dimensions");
        return None;
    }

    let (master, work) = unsafe {
        let Some(master) = DibSection::new_24_top_down(desktop.width, desktop.height) else {
            crate::capture::note_capture_failure("fixed_region: create master DIB failed");
            return None;
        };
        master.copy_rows_from(frozen.bits, frozen.stride);
        let Some(work) = DibSection::new_24_top_down(desktop.width, desktop.height) else {
            crate::capture::note_capture_failure("fixed_region: create work DIB failed");
            return None;
        };
        work.copy_rows_from(frozen.bits, frozen.stride);
        (master, work)
    };
    drop(frozen);

    let (init_w, init_h) = default_fixed_size(settings);
    let mut cur = POINT { x: 0, y: 0 };
    unsafe {
        GetCursorPos(&mut cur);
    }
    let (rx, ry, rw, rh) = clamp_fixed_rect(
        cur.x - desktop.left,
        cur.y - desktop.top,
        init_w,
        init_h,
        desktop.width,
        desktop.height,
    );

    let dpi = crate::capture::tips::screen_dpi();
    let class_name = crate::i18n::wide_nul("FSCaptureFixedRegionOverlay");
    let hinstance = unsafe { GetModuleHandleA(ptr::null()) };
    let wc = WNDCLASSEXW {
        cbSize: mem::size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: ptr::null_mut(),
        hCursor: unsafe { LoadCursorW(ptr::null_mut(), IDC_CROSS) },
        hbrBackground: ptr::null_mut(),
        lpszMenuName: ptr::null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: ptr::null_mut(),
    };
    unsafe {
        RegisterClassExW(&wc);
    }

    let title = crate::i18n::wide_nul(crate::i18n::t("cmd.fixed_region"));
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            desktop.left,
            desktop.top,
            desktop.width,
            desktop.height,
            ptr::null_mut(),
            ptr::null_mut(),
            hinstance,
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        crate::capture::note_capture_failure("fixed_region: CreateWindowExW failed");
        return None;
    }

    let state = Box::new(FixedState {
        hwnd,
        desktop,
        master,
        work,
        dpi,
        rect_x: rx,
        rect_y: ry,
        rect_w: rw,
        rect_h: rh,
        result: None,
        done: false,
    });
    FIXED.with(|cell| unsafe { *cell.get() = Some(state) });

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
        DestroyWindow(hwnd);
    }

    FIXED.with(|cell| {
        let slot = unsafe { &mut *cell.get() };
        slot.take().and_then(|st| st.result)
    })
}

fn finish_cancel(st: &mut FixedState) {
    st.result = None;
    st.done = true;
    unsafe {
        PostMessageW(st.hwnd, WM_NULL, 0, 0);
    }
}

fn finish_accept(st: &mut FixedState) {
    let master_slice = unsafe {
        std::slice::from_raw_parts(
            st.master.bits() as *const u8,
            st.master.stride() * st.desktop.height as usize,
        )
    };
    let pixels = crop_rect_bgr(
        master_slice,
        st.master.stride(),
        st.rect_x,
        st.rect_y,
        st.rect_w,
        st.rect_h,
    );
    st.result = Some(CaptureResult {
        left: st.desktop.left + st.rect_x,
        top: st.desktop.top + st.rect_y,
        width: st.rect_w,
        height: st.rect_h,
        pixels,
        output_override: Default::default(),
    });
    st.done = true;
    unsafe {
        PostMessageW(st.hwnd, WM_NULL, 0, 0);
    }
}

fn resize_by(st: &mut FixedState, dw: i32, dh: i32) {
    let cx = st.rect_x + st.rect_w / 2;
    let cy = st.rect_y + st.rect_h / 2;
    let (nw, nh) = adjust_fixed_size(
        st.rect_w,
        st.rect_h,
        dw,
        dh,
        st.desktop.width,
        st.desktop.height,
    );
    let (nx, ny, cw, ch) = clamp_fixed_rect(cx, cy, nw, nh, st.desktop.width, st.desktop.height);
    st.rect_x = nx;
    st.rect_y = ny;
    st.rect_w = cw;
    st.rect_h = ch;
    unsafe {
        InvalidateRect(st.hwnd, ptr::null(), 0);
    }
}

fn show_size_menu(hwnd: HWND) {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        for &(id, _, _, label) in PRESETS {
            let wlabel = crate::i18n::wide_nul(label);
            AppendMenuW(menu, MF_STRING, id as usize, wlabel.as_ptr());
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
        let cancel = crate::i18n::wide_nul("Cancel");
        AppendMenuW(menu, MF_STRING, CMD_CANCEL as usize, cancel.as_ptr());

        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            ptr::null(),
        ) as u32;
        DestroyMenu(menu);

        if cmd == CMD_CANCEL {
            with_state(finish_cancel);
        } else if let Some(&(_, pw, ph, _)) = PRESETS.iter().find(|p| p.0 == cmd) {
            with_state(|st| {
                let cx = st.rect_x + st.rect_w / 2;
                let cy = st.rect_y + st.rect_h / 2;
                let (nx, ny, cw, ch) =
                    clamp_fixed_rect(cx, cy, pw, ph, st.desktop.width, st.desktop.height);
                st.rect_x = nx;
                st.rect_y = ny;
                st.rect_w = cw;
                st.rect_h = ch;
                InvalidateRect(st.hwnd, ptr::null(), 0);
            });
        }
    }
}

fn paint_overlay(st: &FixedState) {
    unsafe {
        let mut ps: PAINTSTRUCT = mem::zeroed();
        let hdc = BeginPaint(st.hwnd, &mut ps);
        if hdc.is_null() {
            return;
        }

        BitBlt(
            st.work.dc(),
            0,
            0,
            st.desktop.width,
            st.desktop.height,
            st.master.dc(),
            0,
            0,
            SRCCOPY,
        );

        // Draw crisp red frame around the fixed-size box.
        let pen_w = if st.dpi >= 192 { 3 } else { 2 };
        let pen = CreatePen(PS_SOLID, pen_w, FRAME_COLOR);
        if !pen.is_null() {
            let old_pen = SelectObject(st.work.dc(), pen as _);
            let old_brush = SelectObject(st.work.dc(), GetStockObject(NULL_BRUSH));
            Rectangle(
                st.work.dc(),
                st.rect_x,
                st.rect_y,
                st.rect_x + st.rect_w,
                st.rect_y + st.rect_h,
            );
            SelectObject(st.work.dc(), old_brush);
            SelectObject(st.work.dc(), old_pen);
            DeleteObject(pen as _);
        }

        // Draw HUD readout pill above (or inside top of) the box.
        let hud_h = crate::capture::tips::scale(22, st.dpi);
        let hud_w = crate::capture::tips::scale(260, st.dpi);
        let hud_x = st.rect_x.clamp(0, (st.desktop.width - hud_w).max(0));
        let hud_y = if st.rect_y >= hud_h + 4 {
            st.rect_y - hud_h - 4
        } else {
            st.rect_y + 4
        };
        let bg = CreateSolidBrush(0x00202020);
        if !bg.is_null() {
            let r = RECT {
                left: hud_x,
                top: hud_y,
                right: hud_x + hud_w,
                bottom: hud_y + hud_h,
            };
            FillRect(st.work.dc(), &r, bg);
            DeleteObject(bg as _);
        }
        let font = crate::win32_gdi::create_dpi_font(st.dpi, 12, 600, b"Segoe UI\0");
        let old_font = if !font.is_null() {
            SelectObject(st.work.dc(), font as _)
        } else {
            ptr::null_mut()
        };
        SetBkMode(st.work.dc(), TRANSPARENT as i32);
        SetTextColor(st.work.dc(), 0x00FFFFFF);
        let label = format!(
            "{} x {}  ({}, {})  |  +/- Resize  RClick Presets",
            st.rect_w,
            st.rect_h,
            st.desktop.left + st.rect_x,
            st.desktop.top + st.rect_y
        );
        let wlabel = crate::i18n::wide_nul(&label);
        TextOutW(
            st.work.dc(),
            hud_x + 6,
            hud_y + crate::capture::tips::scale(3, st.dpi),
            wlabel.as_ptr(),
            (wlabel.len() - 1) as i32,
        );
        if !old_font.is_null() {
            SelectObject(st.work.dc(), old_font);
        }
        if !font.is_null() {
            DeleteObject(font as _);
        }

        BitBlt(
            hdc,
            0,
            0,
            st.desktop.width,
            st.desktop.height,
            st.work.dc(),
            0,
            0,
            SRCCOPY,
        );
        EndPaint(st.hwnd, &ps);
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_SETCURSOR => {
            SetCursor(LoadCursorW(ptr::null_mut(), IDC_CROSS));
            1
        }
        WM_PAINT => {
            with_state(|st| paint_overlay(st));
            0
        }
        WM_MOUSEMOVE => {
            let x = loword_i16(lp);
            let y = hiword_i16(lp);
            with_state(|st| {
                let (nx, ny, cw, ch) = clamp_fixed_rect(
                    x,
                    y,
                    st.rect_w,
                    st.rect_h,
                    st.desktop.width,
                    st.desktop.height,
                );
                st.rect_x = nx;
                st.rect_y = ny;
                st.rect_w = cw;
                st.rect_h = ch;
                InvalidateRect(st.hwnd, ptr::null(), 0);
            });
            0
        }
        WM_LBUTTONUP => {
            with_state(finish_accept);
            0
        }
        WM_RBUTTONUP => {
            show_size_menu(hwnd);
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) as u16 as i16) as i32;
            let step = if delta > 0 { 10 } else { -10 };
            let shift = GetAsyncKeyState(VK_SHIFT as i32) < 0;
            let ctrl = GetAsyncKeyState(VK_CONTROL as i32) < 0;
            let (dw, dh) = match (shift, ctrl) {
                (true, false) => (step, 0),
                (false, true) => (0, step),
                _ => (step, step),
            };
            with_state(|st| resize_by(st, dw, dh));
            0
        }
        WM_KEYDOWN => {
            let vk = wp as u16;
            let shift = GetAsyncKeyState(VK_SHIFT as i32) < 0;
            let ctrl = GetAsyncKeyState(VK_CONTROL as i32) < 0;
            let nudge = if shift { 10 } else { 1 };
            match vk {
                VK_ESCAPE => {
                    with_state(finish_cancel);
                }
                VK_RETURN | VK_SPACE => {
                    with_state(finish_accept);
                }
                VK_LEFT => {
                    with_state(|st| {
                        st.rect_x =
                            (st.rect_x - nudge).clamp(0, (st.desktop.width - st.rect_w).max(0));
                        InvalidateRect(st.hwnd, ptr::null(), 0);
                    });
                }
                VK_RIGHT => {
                    with_state(|st| {
                        st.rect_x =
                            (st.rect_x + nudge).clamp(0, (st.desktop.width - st.rect_w).max(0));
                        InvalidateRect(st.hwnd, ptr::null(), 0);
                    });
                }
                VK_UP => {
                    with_state(|st| {
                        st.rect_y =
                            (st.rect_y - nudge).clamp(0, (st.desktop.height - st.rect_h).max(0));
                        InvalidateRect(st.hwnd, ptr::null(), 0);
                    });
                }
                VK_DOWN => {
                    with_state(|st| {
                        st.rect_y =
                            (st.rect_y + nudge).clamp(0, (st.desktop.height - st.rect_h).max(0));
                        InvalidateRect(st.hwnd, ptr::null(), 0);
                    });
                }
                VK_OEM_PLUS | VK_ADD => {
                    let (dw, dh) = match (shift, ctrl) {
                        (true, false) => (10, 0),
                        (false, true) => (0, 10),
                        _ => (10, 10),
                    };
                    with_state(|st| resize_by(st, dw, dh));
                }
                VK_OEM_MINUS | VK_SUBTRACT => {
                    let (dw, dh) = match (shift, ctrl) {
                        (true, false) => (-10, 0),
                        (false, true) => (0, -10),
                        _ => (-10, -10),
                    };
                    with_state(|st| resize_by(st, dw, dh));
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
    fn default_size_falls_back_to_640x480() {
        let mut s = ProgramSettings::default();
        assert_eq!(default_fixed_size(&s), (640, 480));
        s.fixed_size_w = Some(0);
        s.fixed_size_h = Some(-10);
        assert_eq!(default_fixed_size(&s), (640, 480));
        s.fixed_size_w = Some(800);
        s.fixed_size_h = Some(600);
        assert_eq!(default_fixed_size(&s), (800, 600));
    }

    #[test]
    fn clamp_fixed_rect_stays_inside_desktop() {
        assert_eq!(
            clamp_fixed_rect(0, 0, 200, 100, 1920, 1080),
            (0, 0, 200, 100)
        );
        assert_eq!(
            clamp_fixed_rect(1900, 1060, 200, 100, 1920, 1080),
            (1720, 980, 200, 100)
        );
        // Box larger than desktop clamps size to desktop.
        assert_eq!(
            clamp_fixed_rect(50, 50, 500, 400, 300, 200),
            (0, 0, 300, 200)
        );
    }

    #[test]
    fn adjust_fixed_size_clamps_bounds() {
        assert_eq!(adjust_fixed_size(100, 100, 20, -10, 1920, 1080), (120, 90));
        assert_eq!(
            adjust_fixed_size(20, 20, -50, -50, 1920, 1080),
            (MIN_FIXED_SIZE, MIN_FIXED_SIZE)
        );
        assert_eq!(
            adjust_fixed_size(1900, 1070, 100, 100, 1920, 1080),
            (1920, 1080)
        );
    }

    #[test]
    fn crop_rect_bgr_extracts_exact_subimage() {
        let w = 4i32;
        let h = 4i32;
        let stride = ((w as usize * 3) + 3) & !3;
        let mut master = vec![0u8; stride * h as usize];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = y * stride + x * 3;
                master[i] = x as u8;
                master[i + 1] = y as u8;
                master[i + 2] = 99;
            }
        }
        let crop = crop_rect_bgr(&master, stride, 1, 2, 2, 2);
        assert_eq!(crop.len(), 2 * 2 * 3);
        assert_eq!(&crop[0..3], &[1, 2, 99]);
        assert_eq!(&crop[3..6], &[2, 2, 99]);
        assert_eq!(&crop[6..9], &[1, 3, 99]);
        assert_eq!(&crop[9..12], &[2, 3, 99]);
    }
}
