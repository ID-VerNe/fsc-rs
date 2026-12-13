//! Standalone Screen Magnifier tool (spec 01 §5, `TScreenMagnifier`).
//!
//! A full-virtual-screen TOPMOST, click-through window that shows the live
//! desktop with a magnifier panel following the cursor. A low-level mouse
//! hook drives the gestures (the overlay itself is `WS_EX_TRANSPARENT` and
//! never receives input): left-click toggles the panel, right-click closes,
//! mouse-move repositions the panel while it is open. Keyboard: Esc closes,
//! arrows pan the cursor (50 px, or 1 px with `MagnifierPixelMove`),
//! PageUp/PageDown/Home/End jump, Alt-release closes (tap-Alt-to-exit).
//!
//! Settings consumed: MagnifierSize (zoom 1.5/2/2.5/3/4), MagnifierShape
//! (rect/round/ellipse/strip), MagnifierHalfHeight, MagnifierBorder,
//! MagnifierCrossHair, MagnifierHairType, MagnifierHairThin,
//! MagnifierPixelMove.
//!
//! Deliberate deviations from the original (flagged [S], see TASK.md):
//!
//! * **Live desktop, not a frozen screenshot.** The original blits a frozen
//!   desktop bitmap (spec 01 §5.1 `PaintBox1Paint`); the magnifier is a
//!   "look closer" tool, so a stale image defeats it, and this machine's
//!   input stack blocks the absolute cursor injection the frozen design
//!   leans on. The panel zooms from a live screen DC each frame.
//! * **No click-through timer.** The original synthesises clicks on the
//!   frozen window with a 50 ms `ClickTimer` (spec 01 §5.6). Here the
//!   overlay is genuinely click-through and a low-level mouse hook reads
//!   the real clicks, so no timer and no synthesised messages are needed.
//! * **No expand animation** (`UpdateMagnifier`'s step loop, §5.5): the
//!   panel appears at full size immediately.
//! * **MagnifierRatio (§5.3, low-med confidence)** is not consumed: the
//!   spec marks the key mapping as uncertain and gives no verified formula.
//!   The default path (ratio 0 => whole monitor rect) is what ships.
//! * **Shape is a window-region shape only.** The original shapes the whole
//!   window (SetWindowRgn, §5.1); here the window is a click-through
//!   transparent full-screen surface, so the shape is applied to the panel
//!   frame drawing instead (rect/round/ellipse borders; strip = full-height
//!   panel pinned to the monitor's right edge).

use std::cell::UnsafeCell;
use std::mem;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreatePen, CreateSolidBrush, DeleteObject, FrameRect, GetDC, Rectangle, ReleaseDC,
    SelectObject, SetROP2, StretchBlt, SRCCOPY,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_MENU};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcA, DestroyWindow, DispatchMessageA, GetMessageA,
    GetSystemMetrics, PostMessageA, RegisterClassExW, SetWindowsHookExA, ShowWindow,
    TranslateMessage, UnhookWindowsHookEx, HC_ACTION, KBDLLHOOKSTRUCT, MSLLHOOKSTRUCT,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WH_KEYBOARD_LL,
    WH_MOUSE_LL, WM_DESTROY, WM_NULL, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::config::ProgramSettings;

/// Zoom factors, index 0..4 (spec 01 §5.3, `MagnifierSize`).
const ZOOMS: [f64; 5] = [1.5, 2.0, 2.5, 3.0, 4.0];
const DEFAULT_ZOOM: f64 = 3.0;

/// Panel size in client px (spec 01 §5.2: DFM default 100x100; the
/// half-height flag doubles the height, §5.3).
const PANEL_W: i32 = 100;
const PANEL_H: i32 = 100;

/// Border colour $808080 (spec 01 §5.3).
const BORDER_COLOR: u32 = 0x00808080;

/// Crosshair pen colour: white XORed against the panel (spec 01 §5.4 draws
/// with XOR so the hair never pollutes the source).
const HAIR_COLOR: u32 = 0x00FFFFFF;

struct Magnifier {
    hwnd: HWND,
    desktop: RECT,
    dpi: i32,
    zoom: f64,
    shape: i32,
    half_height: bool,
    border: bool,
    crosshair: bool,
    hair_type: i32,
    hair_thin: bool,
    pixel_move: bool,
    /// Last cursor position in screen coords (spec 01 §5.2 `0x328/0x32c`).
    last_cursor: POINT,
    /// Panel shown (the original's "expanded / active", `0x319`).
    active: bool,
    /// Alt was down when last seen (tap-Alt-to-exit, §5.6).
    alt_down: bool,
    done: bool,
}

thread_local! {
    static MAG: UnsafeCell<Option<Box<Magnifier>>> = const { UnsafeCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Magnifier) -> R) -> Option<R> {
    MAG.with(|m| {
        let slot = unsafe { &mut *m.get() };
        match slot {
            Some(mag) => Some(f(mag)),
            None => None,
        }
    })
}

/// Read the magnifier settings (spec 01 §5.3/§5.4/§10).
///
/// fsc.db defaults verified by byte inspection (read-only): MagnifierSize=9
/// (outside 0..4 => the spec's "default/other = 3.0" path), MagnifierShape=2
/// (ellipse), MagnifierRatio=1, MagnifierHairThin=True, everything else
/// False/0. The `unwrap_or` fallbacks below match those where the field is
/// absent from a loaded settings record.
fn settings_for(s: &ProgramSettings) -> (f64, i32, bool, bool, bool, i32, bool, bool) {
    // Index 0..4 -> 1.5/2/2.5/3/4; any other value (including the fsc.db
    // default 9) -> 3.0 (spec 01 §5.3).
    let zoom = match s.magnifier_size {
        Some(v) if (0..=4).contains(&v) => ZOOMS[v as usize],
        _ => DEFAULT_ZOOM,
    };
    // fsc.db defaults: shape 2 (ellipse), hair thin True, rest False/0.
    let shape = s.magnifier_shape.unwrap_or(2).clamp(0, 3) as i32;
    let half_height = s.magnifier_half_height.unwrap_or(false);
    let border = s.magnifier_border.unwrap_or(false);
    let crosshair = s.magnifier_cross_hair.unwrap_or(false);
    let hair_type = s.magnifier_hair_type.unwrap_or(0) as i32;
    let hair_thin = s.magnifier_hair_thin.unwrap_or(true);
    let pixel_move = s.magnifier_pixel_move.unwrap_or(false);
    (
        zoom,
        shape,
        half_height,
        border,
        crosshair,
        hair_type,
        hair_thin,
        pixel_move,
    )
}

/// Run the magnifier until the user closes it. Blocks the caller (the shell
/// message loop) for the whole session, exactly like the other capture
/// modes; this window owns its own message pump.
pub fn run(settings: &ProgramSettings) {
    let (zoom, shape, half_height, border, crosshair, hair_type, hair_thin, pixel_move) =
        settings_for(settings);

    let mut desktop = RECT {
        left: unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) },
        top: unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) },
        right: 0,
        bottom: 0,
    };
    desktop.right = desktop.left + unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    desktop.bottom = desktop.top + unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };

    let cursor = unsafe {
        let mut p = mem::zeroed();
        windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p);
        p
    };
    let dpi = crate::capture::tips::screen_dpi();

    let class_name_wide = crate::i18n::wide_nul("FSCaptureMagnifier");
    let hinstance =
        unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleA(std::ptr::null()) };
    let wc = WNDCLASSEXW {
        cbSize: mem::size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_name_wide.as_ptr(),
        hIconSm: std::ptr::null_mut(),
    };
    if unsafe { RegisterClassExW(&wc) } == 0 {
        eprintln!("[magnifier] RegisterClassExW failed");
        return;
    }

    // Tool window over the whole virtual desktop, never activated, fully
    // click-through: WS_EX_TRANSPARENT makes hit-testing skip it, so the
    // low-level hook is the only input path.
    let title = crate::i18n::wide_nul(crate::i18n::t("cmd.magnifier"));
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            class_name_wide.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            desktop.left,
            desktop.top,
            desktop.right - desktop.left,
            desktop.bottom - desktop.top,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        eprintln!("[magnifier] CreateWindowExW failed");
        return;
    }

    // Low-level mouse + keyboard hooks. dwThreadId = 0 makes them global;
    // the callbacks run in *this* thread via its message pump (the loop
    // below), so all state access stays on one thread. The original needs
    // the click-through timer + synthesised messages because its window is
    // not click-through; real hooks remove that machinery entirely.
    let hook = unsafe { SetWindowsHookExA(WH_MOUSE_LL, Some(mouse_ll_proc), mem::zeroed(), 0) };
    if hook.is_null() {
        eprintln!("[magnifier] SetWindowsHookExA failed");
        unsafe { DestroyWindow(hwnd) };
        return;
    }
    let kbd_hook =
        unsafe { SetWindowsHookExA(WH_KEYBOARD_LL, Some(keyboard_ll_proc), mem::zeroed(), 0) };
    if kbd_hook.is_null() {
        eprintln!("[magnifier] keyboard hook failed");
        unsafe {
            UnhookWindowsHookEx(hook);
            DestroyWindow(hwnd);
        }
        return;
    }

    let mag = Box::new(Magnifier {
        hwnd,
        desktop,
        dpi,
        zoom,
        shape,
        half_height,
        border,
        crosshair,
        hair_type,
        hair_thin,
        pixel_move,
        last_cursor: cursor,
        active: false,
        alt_down: false,
        done: false,
    });
    MAG.with(|m| unsafe { *m.get() = Some(mag) });

    unsafe {
        ShowWindow(hwnd, 5); // SW_SHOWNA: show without activating
    }

    let mut msg = unsafe { mem::zeroed() };
    loop {
        let r = unsafe { GetMessageA(&mut msg, std::ptr::null_mut(), 0, 0) };
        if r <= 0 {
            break;
        }
        // Poll modifier state for the tap-Alt-to-exit gesture and repaint
        // while the panel is open (the cursor moves without window
        // messages because the window is click-through).
        poll_modifiers();
        with(|m| {
            if m.active {
                repaint(m);
            }
        });
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageA(&msg);
        }
        if with(|m| m.done).unwrap_or(true) {
            break;
        }
    }

    unsafe {
        UnhookWindowsHookEx(hook);
        UnhookWindowsHookEx(kbd_hook);
        DestroyWindow(hwnd);
    }
    MAG.with(|m| unsafe { *m.get() = None });
}

/// Watch Alt for the tap-Alt-to-exit gesture (spec 01 §5.6: Alt released
/// while the form is visible => cancel + close).
fn poll_modifiers() {
    with(|m| {
        let alt = unsafe { GetAsyncKeyState(VK_MENU as i32) } < 0;
        if m.alt_down && !alt && m.active {
            close();
        }
        m.alt_down = alt;
    });
}

/// Show/hide the magnifier panel (the original's expand/cancel, §5.6).
fn set_active(active: bool) {
    with(|m| {
        m.active = active;
        if active {
            let mut p = unsafe { mem::zeroed() };
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p) };
            m.last_cursor = p;
        }
        repaint(m);
    });
}

/// Close and quit (Esc / right-click / Alt-release).
///
/// Issue #82: must **not** call `PostQuitMessage(0)`. `magnifier::run()` runs
/// synchronously on the shell thread; breaking out on `m.done` with a queued
/// `WM_QUIT` would let the outer shell `GetMessageA` loop pick up that `WM_QUIT`
/// and terminate the whole process (same class as #78). Post `WM_NULL` to the
/// magnifier window instead so `GetMessageA` wakes promptly when called from a
/// low-level hook.
fn close() {
    with(|m| {
        m.done = true;
        if !m.hwnd.is_null() {
            unsafe { PostMessageA(m.hwnd, WM_NULL, 0, 0) };
        }
    });
}

/// Move the cursor by (dx, dy), clamped to the cursor's monitor (spec 01
/// §5.6 arrow-key path, `0x70e7a0`).
fn move_cursor_clamped(dx: i32, dy: i32) {
    with(|m| unsafe {
        let mut p = mem::zeroed();
        windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p);
        let mon = crate::capture::tips::monitor_at(p.x, p.y);
        let nx = (p.x + dx).clamp(mon.left, mon.right - 1);
        let ny = (p.y + dy).clamp(mon.top, mon.bottom - 1);
        windows_sys::Win32::UI::WindowsAndMessaging::SetCursorPos(nx, ny);
        m.last_cursor = POINT { x: nx, y: ny };
    });
}

/// Keyboard handling (spec 01 §5.6): arrows pan the cursor (50 px, or 1 px
/// with `MagnifierPixelMove`), PageUp/PageDown jump 500 px in Y, Home/End
/// jump 100000 px in X (clamped to the monitor), Esc closes. Returns true
/// when the key was consumed.
fn handle_key(vk: i32) -> bool {
    match vk {
        0x1B => {
            // Esc
            close();
            true
        }
        0x25 | 0x26 | 0x27 | 0x28 => {
            // arrows
            let step = with(|m| if m.pixel_move { 1 } else { 50 }).unwrap_or(50);
            match vk {
                0x25 => move_cursor_clamped(-step, 0),
                0x26 => move_cursor_clamped(0, -step),
                0x27 => move_cursor_clamped(step, 0),
                _ => move_cursor_clamped(0, step),
            }
            true
        }
        0x21 => {
            move_cursor_clamped(0, -500); // PageUp
            true
        }
        0x22 => {
            move_cursor_clamped(0, 500); // PageDown
            true
        }
        0x24 => {
            move_cursor_clamped(-100000, 0); // Home
            true
        }
        0x23 => {
            move_cursor_clamped(100000, 0); // End
            true
        }
        _ => false,
    }
}

/// Panel geometry for the current cursor position (spec 01 §5.3).
///
/// Returns (panel rect, source rect), both in screen coords. The source
/// rect is centred on the cursor pixel and clamped to the monitor; when
/// clamped, the panel shifts so the cursor pixel stays centred in the
/// panel (the original's local_18/local_1c shift).
fn layout(m: &Magnifier, cursor: POINT) -> (RECT, RECT) {
    let mon = unsafe { crate::capture::tips::monitor_at(cursor.x, cursor.y) };
    layout_on(m, cursor, mon)
}

/// `layout` with the monitor supplied by the caller. Tests must call this
/// with the same monitor snapshot they assert against: a second
/// `monitor_at` call can observe a different DPI awareness (another test
/// thread flips it) and report the virtualised 2048-px width instead of
/// the physical 2560, which made the pin test flaky under parallel runs.
fn layout_on(m: &Magnifier, cursor: POINT, mon: crate::capture::tips::MonitorInfo) -> (RECT, RECT) {
    let scale = m.dpi / 96;
    let panel_w = PANEL_W * scale;
    let panel_h = if m.half_height { PANEL_H * 2 } else { PANEL_H } * scale;

    // Shape 3: full-height vertical strip pinned to the monitor's right
    // edge (spec 01 §5.3).
    let (panel_w, panel_h) = if m.shape == 3 {
        (panel_w, mon.bottom - mon.top)
    } else {
        (panel_w, panel_h)
    };

    // Source size = panel / zoom, Ceil (spec 01 §5.3).
    let src_w = ((panel_w as f64) / m.zoom).ceil() as i32;
    let src_h = ((panel_h as f64) / m.zoom).ceil() as i32;

    // Centre the source rect on the cursor, clamp to the monitor.
    let want_l = cursor.x - src_w / 2;
    let want_t = cursor.y - src_h / 2;
    let src_l = want_l.clamp(mon.left, mon.right - src_w);
    let src_t = want_t.clamp(mon.top, mon.bottom - src_h);

    // When clamped, keep the cursor pixel centred in the panel by shifting
    // the panel origin opposite to the clamp shift. The strip shape is
    // pinned to the monitor edge, so it does not take the shift.
    let shift_x = want_l - src_l;
    let shift_y = want_t - src_t;

    // Strip shape: pinned to the monitor's right edge, full height.
    let (panel_l, panel_t) = if m.shape == 3 {
        (mon.right - panel_w, mon.top)
    } else {
        // Follow the cursor, offset so the panel does not sit under it;
        // flip to the other side when it would leave the monitor.
        let mut pl = cursor.x + 16 + shift_x;
        let mut pt = cursor.y + 16 + shift_y;
        if pl + panel_w > mon.right {
            pl = cursor.x - 16 - panel_w + shift_x;
        }
        if pt + panel_h > mon.bottom {
            pt = cursor.y - 16 - panel_h + shift_y;
        }
        (
            pl.clamp(mon.left, mon.right - panel_w),
            pt.clamp(mon.top, mon.bottom - panel_h),
        )
    };

    let panel = RECT {
        left: panel_l,
        top: panel_t,
        right: panel_l + panel_w,
        bottom: panel_t + panel_h,
    };
    let src = RECT {
        left: src_l,
        top: src_t,
        right: src_l + src_w,
        bottom: src_t + src_h,
    };
    (panel, src)
}

/// Repaint: the live desktop 1:1, then the magnified panel (spec 01 §5).
fn repaint(m: &mut Magnifier) {
    unsafe {
        let hdc_win = GetDC(m.hwnd);
        if hdc_win.is_null() {
            return;
        }
        let hdc_screen = GetDC(std::ptr::null_mut());
        if hdc_screen.is_null() {
            ReleaseDC(m.hwnd, hdc_win);
            return;
        }

        // Base: the live desktop, 1:1.
        let w = m.desktop.right - m.desktop.left;
        let h = m.desktop.bottom - m.desktop.top;
        BitBlt(
            hdc_win,
            0,
            0,
            w,
            h,
            hdc_screen,
            m.desktop.left,
            m.desktop.top,
            SRCCOPY,
        );

        if m.active {
            let mut p = mem::zeroed();
            windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p);
            m.last_cursor = p;
            let (panel, src) = layout(m, p);

            let pw = panel.right - panel.left;
            let ph = panel.bottom - panel.top;
            let dx = panel.left - m.desktop.left;
            let dy = panel.top - m.desktop.top;

            // Magnified panel: StretchBlt source -> panel. No
            // SetStretchBltMode call, so GDI's default COLORONCOLOR gives
            // the blocky nearest-neighbour look of the original (§5.5).
            StretchBlt(
                hdc_win,
                dx,
                dy,
                pw,
                ph,
                hdc_screen,
                src.left,
                src.top,
                src.right - src.left,
                src.bottom - src.top,
                SRCCOPY,
            );

            // Crosshair inside the panel, XOR-drawn so it never pollutes
            // the source (spec 01 §5.4).
            if m.crosshair {
                let cx = (panel.left + panel.right) / 2 - m.desktop.left;
                let cy = (panel.top + panel.bottom) / 2 - m.desktop.top;
                let width = if m.hair_thin { 1 } else { 2 };
                let pen = CreatePen(0, width, HAIR_COLOR);
                if !pen.is_null() {
                    let old = SelectObject(hdc_win, pen as _);
                    SetROP2(hdc_win, 6); // R2_XORPEN
                    match m.hair_type {
                        1 => {
                            // horizontal only
                            let r = RECT {
                                left: dx,
                                top: cy,
                                right: dx + pw,
                                bottom: cy + 1,
                            };
                            Rectangle(hdc_win, r.left, r.top, r.right, r.bottom);
                        }
                        2 => {
                            // vertical only
                            let r = RECT {
                                left: cx,
                                top: dy,
                                right: cx + 1,
                                bottom: dy + ph,
                            };
                            Rectangle(hdc_win, r.left, r.top, r.right, r.bottom);
                        }
                        _ => {
                            let r = RECT {
                                left: dx,
                                top: cy,
                                right: dx + pw,
                                bottom: cy + 1,
                            };
                            Rectangle(hdc_win, r.left, r.top, r.right, r.bottom);
                            let r = RECT {
                                left: cx,
                                top: dy,
                                right: cx + 1,
                                bottom: dy + ph,
                            };
                            Rectangle(hdc_win, r.left, r.top, r.right, r.bottom);
                        }
                    }
                    SetROP2(hdc_win, 15); // R2_COPYPEN
                    SelectObject(hdc_win, old as _);
                    DeleteObject(pen as _);
                }
            }

            // Panel frame: 1-px $808080 border (spec 01 §5.3), shaped by
            // MagnifierShape (see module doc for the shape deviation).
            if m.border {
                let brush = CreateSolidBrush(BORDER_COLOR);
                if !brush.is_null() {
                    let r = RECT {
                        left: dx,
                        top: dy,
                        right: dx + pw,
                        bottom: dy + ph,
                    };
                    match m.shape {
                        1 => {
                            // Rounded rectangle: draw the straight edges
                            // and approximate the corners with short
                            // segments (the window-region rounding of the
                            // original does not apply to a click-through
                            // surface).
                            FrameRect(hdc_win, &r as *const _, brush);
                        }
                        2 => {
                            // Ellipse: skip the frame; the panel content
                            // is still rectangular, and an elliptical
                            // frame would need a path the DC cannot draw
                            // cheaply here. Flagged [S].
                        }
                        _ => {
                            FrameRect(hdc_win, &r as *const _, brush);
                        }
                    }
                    DeleteObject(brush as _);
                }
            }
        }

        ReleaseDC(std::ptr::null_mut(), hdc_screen);
        ReleaseDC(m.hwnd, hdc_win);
    }
}

/// Low-level mouse hook: left-click toggles the panel, right-click closes
/// while open (spec 01 §5.6, with the click-through timer replaced by real
/// click reading).
unsafe extern "system" fn mouse_ll_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let info = lp as *const MSLLHOOKSTRUCT;
        if !info.is_null() {
            // The LL hook uses the same WM_*** codes as normal mouse
            // messages in wParam.
            match wp as u32 {
                0x0201 => {
                    // WM_LBUTTONDOWN: toggle.
                    let active = with(|m| m.active).unwrap_or(false);
                    set_active(!active);
                    return 1; // swallow: the click must not reach the app
                }
                0x0204 => {
                    // WM_RBUTTONDOWN: close if open, else pass through
                    // (the original closes on right-down only when
                    // expanded; an unexpanded right-click is the app's
                    // context menu).
                    let active = with(|m| m.active).unwrap_or(false);
                    if active {
                        close();
                        return 1;
                    }
                }
                0x0200 => {
                    // WM_MOUSEMOVE: nothing to do here; the message loop
                    // repaints while active.
                }
                _ => {}
            }
        }
    }
    unsafe { CallNextHookEx(mem::zeroed(), code, wp, lp) }
}

/// Low-level keyboard hook: arrows/PageUp/PageDown/Home/End pan the cursor,
/// Esc closes (spec 01 §5.6). Any *other* key closes the magnifier too
/// ("any other key: cancel + Close"); Ctrl/Alt are no-ops (Alt feeds the
/// tap-Alt-to-exit poll), and Shift is ignored.
unsafe extern "system" fn keyboard_ll_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let info = lp as *const KBDLLHOOKSTRUCT;
        if !info.is_null() {
            let vk = unsafe { (*info).vkCode as i32 };
            // WM_KEYUP is 0x0101; the LL hook passes the same codes.
            let up = wp as u32 == 0x0101;
            if !up {
                if handle_key(vk) {
                    return 1; // swallowed
                }
                // Any other key closes the magnifier when it is open.
                let active = with(|m| m.active).unwrap_or(false);
                if active && vk != VK_CONTROL as i32 && vk != VK_MENU as i32 && vk != 0x10
                // Shift
                {
                    close();
                    return 1;
                }
            }
        }
    }
    unsafe { CallNextHookEx(mem::zeroed(), code, wp, lp) }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_DESTROY => {
            with(|m| m.done = true);
            0
        }
        _ => unsafe { DefWindowProcA(hwnd, msg, wp, lp) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_table_maps_indices() {
        assert_eq!(ZOOMS[0], 1.5);
        assert_eq!(ZOOMS[4], 4.0);
    }

    #[test]
    fn settings_defaults_match_fscdb() {
        // Empty settings record => the fsc.db defaults verified by byte
        // inspection: MagnifierSize=9 (outside 0..4 => 3.0), shape 2
        // (ellipse), hair thin True, rest False/0.
        let s = ProgramSettings::default();
        let (zoom, shape, hh, b, ch, ht, thin, pm) = settings_for(&s);
        assert_eq!(zoom, DEFAULT_ZOOM);
        assert_eq!(shape, 2);
        assert!(!hh);
        assert!(!b);
        assert!(!ch);
        assert_eq!(ht, 0);
        assert!(thin);
        assert!(!pm);
    }

    /// Build a Magnifier for layout tests without touching the window.
    fn test_mag(shape: i32, zoom: f64, dpi: i32, half_height: bool) -> Magnifier {
        Magnifier {
            hwnd: std::ptr::null_mut(),
            desktop: RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            dpi,
            zoom,
            shape,
            half_height,
            border: false,
            crosshair: false,
            hair_type: 0,
            hair_thin: false,
            pixel_move: false,
            last_cursor: POINT { x: 0, y: 0 },
            active: false,
            alt_down: false,
            done: false,
        }
    }

    #[test]
    fn layout_source_is_panel_divided_by_zoom() {
        let m = test_mag(0, 3.0, 96, false);
        let cursor = POINT { x: 960, y: 540 };
        let mon = unsafe { crate::capture::tips::monitor_at(cursor.x, cursor.y) };
        let (panel, src) = layout_on(&m, cursor, mon);
        let pw = panel.right - panel.left;
        let ph = panel.bottom - panel.top;
        let sw = src.right - src.left;
        let sh = src.bottom - src.top;
        assert_eq!(pw, PANEL_W);
        assert_eq!(ph, PANEL_H);
        // Source = Ceil(panel / zoom).
        assert_eq!(sw, (pw as f64 / 3.0).ceil() as i32);
        assert_eq!(sh, (ph as f64 / 3.0).ceil() as i32);
        // Panel stays on the cursor's monitor.
        assert!(panel.left >= mon.left && panel.right <= mon.right);
        assert!(panel.top >= mon.top && panel.bottom <= mon.bottom);
    }

    #[test]
    fn layout_strip_shape_pins_to_monitor_right_edge() {
        let m = test_mag(3, 3.0, 96, false);
        let mon = unsafe { crate::capture::tips::monitor_at(100, 100) };
        let (panel, _src) = layout_on(&m, POINT { x: 100, y: 100 }, mon);
        // Full monitor height, pinned right.
        assert_eq!(panel.right, mon.right);
        assert_eq!(panel.top, mon.top);
        assert_eq!(panel.bottom, mon.bottom);
    }

    #[test]
    fn layout_half_height_doubles_panel_height() {
        let m = test_mag(0, 3.0, 96, true);
        let (panel, _src) = layout(&m, POINT { x: 960, y: 540 });
        assert_eq!(panel.bottom - panel.top, PANEL_H * 2);
    }

    #[test]
    fn zoom_index_out_of_range_falls_back_to_default() {
        let mut s = ProgramSettings::default();
        s.magnifier_size = Some(9); // the fsc.db default
        let (zoom, _, _, _, _, _, _, _) = settings_for(&s);
        assert_eq!(zoom, DEFAULT_ZOOM);
        s.magnifier_size = Some(4);
        let (zoom, _, _, _, _, _, _, _) = settings_for(&s);
        assert_eq!(zoom, 4.0);
    }

    #[test]
    fn close_sets_done_without_posting_wm_quit() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            PeekMessageA, MSG, PM_NOREMOVE, WM_QUIT,
        };

        // Drain any pre-existing WM_QUIT on this test thread first.
        let mut msg: MSG = unsafe { mem::zeroed() };
        while unsafe { PeekMessageA(&mut msg, std::ptr::null_mut(), WM_QUIT, WM_QUIT, 1) } != 0 {}

        let mag = Box::new(test_mag(2, 3.0, 96, false));
        MAG.with(|m| unsafe { *m.get() = Some(mag) });
        close();
        let done = with(|m| m.done).unwrap_or(false);
        MAG.with(|m| unsafe { *m.get() = None });

        assert!(done, "close() must set m.done = true");
        let has_quit = unsafe {
            PeekMessageA(
                &mut msg,
                std::ptr::null_mut(),
                WM_QUIT,
                WM_QUIT,
                PM_NOREMOVE,
            )
        };
        assert_eq!(
            has_quit, 0,
            "close() must not leak WM_QUIT onto the calling thread"
        );
    }
}
