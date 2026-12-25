//! Scrolling capture overlay (spec 02, `TCaptureWeb`).
//!
//! One borderless TOPMOST window over the whole virtual desktop showing
//! the frozen desktop 1:1. Two modes (spec 02 §4/§5):
//!   - auto: hover highlights the window under the cursor with a red
//!     FrameRgn; a left click on it starts the scroll loop with that
//!     window's rect as the capture region (the original ships no auto
//!     start path — spec 02 §18 D1 — we decided: click starts it)
//!   - CTRL custom: rubber-band a region (20 px slop distinguishes
//!     click-click from drag), then a second click >= 300 ms later on
//!     the scrollbar's down arrow starts the loop; that click point is
//!     replayed by the engine
//! During the run the overlay hides, the system cursor hides, the
//! pointer is clipped to 3x3 px around the arrow, and global ESC/SPACE
//! hotkeys (no modifiers) stop the loop (spec 02 §5.4/§6). On finish
//! the overlay is destroyed and the result goes straight to the preview
//! (spec 02 §18 D2 decided: auto-close into preview).
//!
//! The scroll loop itself lives in run_loop below; the pure maths
//! (batch sizing, margins, stitch geometry, delta detection) is in
//! scroll_engine.

use std::mem;

use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreatePen, CreateSolidBrush, DeleteDC, DeleteObject, EndPaint, FrameRgn,
    GetDC, OffsetRgn, ReleaseDC, SelectObject, HDC, HRGN, PS_SOLID, SRCCOPY,
};
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    mouse_event, RegisterHotKey, UnregisterHotKey, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_WHEEL, VK_CONTROL, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_RETURN,
    VK_RIGHT, VK_SPACE, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExA, DefWindowProcA, DestroyWindow, DispatchMessageA, GetCursorPos,
    GetForegroundWindow, GetMessageA, GetWindowThreadProcessId, LoadCursorA, PeekMessageA,
    RegisterClassExA, SetCursor, SetCursorPos, SetForegroundWindow, ShowWindow, TranslateMessage,
    WindowFromPoint, HTTRANSPARENT, SW_HIDE, SW_SHOW, WM_CLOSE, WM_DESTROY, WM_HOTKEY, WM_KEYDOWN,
    WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCHITTEST, WM_PAINT, WNDCLASSEXA,
    WS_EX_TOPMOST, WS_POPUP,
};

use crate::capture::a11y::{self, StatusAnnouncer};
use crate::capture::freeze::{DesktopRect, FrozenDesktop};
use crate::capture::hit::{self, WindowItem};
use crate::capture::overlay::CaptureResult;
use crate::capture::scroll_engine::{self as eng, Frame};
use crate::capture::tips::{monitor_at, scale, screen_dpi};
use crate::config::ProgramSettings;

/// Stop hotkey ids: GlobalAddAtomA handles, per spec 02 §5.4.
const ATOM_ESC: &str = "FSCapture1ScrollStopKey\0";
const ATOM_SPACE: &str = "FSCapture2ScrollStopKey\0";

/// Panel geometry (spec 02 §2: same steel-blue panel family as spec 03).
const PANEL_W: i32 = 252;
const PANEL_H: i32 = 103;
const PANEL_COLOR: u32 = 0x9B6733;

/// Window-grid tile size in px (spec 03 §3.4 grid index; the original's
/// tile is DPI-scaled, we use a fixed 32 — fine enough for hover, coarse
/// enough to build fast).
const GRID_TILE: i32 = 32;

const AUTO_LINES: [&str; 2] = ["Auto Scroll Mode", "Left click mouse"];
const CUSTOM_LINES: [&str; 2] = ["Custom Scroll Mode", "Hold down CTRL key"];
const CUSTOM_STEPS: [&str; 2] = [
    "1. Select the scrollable region",
    "2. Click on the down arrow on the scroll bar",
];
const RUN_TIP: &str = "Scrolling...  Press ESC key to stop manually.";

#[derive(PartialEq, Clone, Copy)]
enum Mode {
    /// Hover + red frame; click starts (D1 decision).
    Auto,
    /// CTRL held: rubber-band region selection. Marking state is the
    /// anchor field (unset = waiting for the first press), not a
    /// separate mode: spec 02 §5.2 keeps the anchor across
    /// within-slop clicks and a later press updates only the corner.
    Custom,
    /// Region defined; waiting for the arrow click (>= 300 ms debounce).
    Region,
}

struct Overlay {
    desktop: DesktopRect,
    /// 24-bit DIB copy of the frozen desktop (BGR), top-down; the
    /// overlay's paint source.
    work_hbmp: windows_sys::Win32::Graphics::Gdi::HBITMAP,
    work_dc: windows_sys::Win32::Graphics::Gdi::HDC,
    hwnd: HWND,
    dpi: i32,
    activated: bool,
    mode: Mode,
    /// Hovered window in auto mode.
    hovered: Option<WindowItem>,
    /// Precomputed window grid (spec 02 §4.1 / spec 03 §3.4). Built
    /// while the overlay is still hidden, because once it is shown
    /// `WindowFromPoint` returns the overlay itself at every point.
    /// Cell index = `(y - top) / GRID_TILE * cols + (x - left) / GRID_TILE`.
    /// Stores HWNDs only; the item record is rebuilt on lookup (cheap,
    /// and hover only repaints when the hwnd changes).
    grid: Vec<Option<HWND>>,
    grid_cols: i32,
    /// Rubber-band anchor / current corner in client coords (-1 = none).
    anchor: (i32, i32),
    corner: (i32, i32),
    /// Capture region in screen coords (inclusive), set when the region
    /// is defined. -1 = unset.
    region: (i32, i32, i32, i32),
    /// GetTickCount of region definition (300 ms debounce).
    region_tick: u32,
    /// Arrow click point (screen coords).
    arrow: (i32, i32),
    /// Stop requested by the global ESC/SPACE hotkey.
    stop_requested: bool,
    /// Loop finished (result in `result`).
    done: bool,
    /// Cancelled (idle ESC): no result.
    cancelled: bool,
    result: Option<CaptureResult>,
    /// DelayBeforeScroll resolved once.
    delay_ms: u32,
    cursor: (i32, i32),
    tips_font: windows_sys::Win32::Graphics::Gdi::HFONT,
    /// Registered stop hotkey atoms (0 = not registered).
    atom_esc: u16,
    atom_space: u16,
    /// Tip window shown during the run.
    tip_hwnd: HWND,
    /// True when Custom mode was toggled on via `C` key (so Ctrl-up does not exit it).
    custom_toggled: bool,
    /// Hidden live-status child for screen-reader mode announcements (WCAG 4.1.3).
    announcer: StatusAnnouncer,
}

thread_local! {
    static SOV: std::cell::UnsafeCell<Option<Box<Overlay>>> =
        const { std::cell::UnsafeCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Overlay) -> R) -> Option<R> {
    SOV.with(|cell| {
        let ov = unsafe { &mut *cell.get() };
        ov.as_deref_mut().map(f)
    })
}

/// Run the scrolling capture. Returns the stitched result or None.
pub fn run(settings: &ProgramSettings) -> Option<CaptureResult> {
    let include_cursor = settings.display_mouse_cursor.unwrap_or(false);
    let frozen = match FrozenDesktop::grab(include_cursor) {
        Some(f) => f,
        None => {
            crate::capture::note_capture_failure("freeze desktop snapshot failed");
            return None;
        }
    };
    let desktop = frozen.rect;
    let _w = desktop.width as usize;
    let _h = desktop.height as usize;

    unsafe {
        let Some(work_dib) =
            crate::win32_gdi::DibSection::new_24_top_down(desktop.width, desktop.height)
        else {
            crate::capture::note_capture_failure("create scroll overlay DIB section failed");
            return None;
        };
        let _stride = work_dib.stride();
        work_dib.copy_rows_from(frozen.bits, frozen.stride);
        let (hbmp, work_dc, _work_bits) = work_dib.into_raw();

        let dpi = screen_dpi();
        let tips_font = crate::win32_gdi::create_dpi_font(dpi, 11, 400, b"Tahoma\0");

        let ov = Box::new(Overlay {
            desktop,
            work_hbmp: hbmp,
            work_dc,
            hwnd: std::ptr::null_mut(),
            dpi,
            activated: false,
            mode: Mode::Auto,
            hovered: None,
            grid: Vec::new(),
            grid_cols: 0,
            anchor: (-1, -1),
            corner: (-1, -1),
            region: (-1, -1, -1, -1),
            region_tick: 0,
            arrow: (0, 0),
            stop_requested: false,
            done: false,
            cancelled: false,
            result: None,
            delay_ms: eng::delay_ms(settings.delay_before_scroll),
            cursor: (-1, -1),
            tips_font,
            atom_esc: 0,
            atom_space: 0,
            tip_hwnd: std::ptr::null_mut(),
            custom_toggled: false,
            announcer: StatusAnnouncer::empty(),
        });

        SOV.with(|cell| {
            *cell.get() = Some(ov);
        });

        let ran = create_and_run();

        let box_ = SOV.with(|cell| (*cell.get()).take());
        match box_ {
            Some(mut ov) => {
                let r = ov.result.take();
                destroy_resources(&mut ov);
                if ran && !ov.cancelled {
                    r
                } else {
                    None
                }
            }
            None => None,
        }
    }
}

unsafe fn destroy_resources(ov: &mut Overlay) {
    ov.announcer.detach();
    if !ov.tips_font.is_null() {
        DeleteObject(ov.tips_font as _);
    }
    if !ov.work_dc.is_null() {
        DeleteDC(ov.work_dc);
    }
    if !ov.work_hbmp.is_null() {
        DeleteObject(ov.work_hbmp as _);
    }
    // The hovered item's region is freed by WindowItem's Drop; taking
    // the Option and letting it drop avoids a double-delete.
    ov.hovered = None;
}

fn create_and_run() -> bool {
    unsafe {
        let class_name = b"FSCaptureScrollOverlay\0";
        let hinstance =
            windows_sys::Win32::System::LibraryLoader::GetModuleHandleA(std::ptr::null());

        let wc = WNDCLASSEXA {
            cbSize: mem::size_of::<WNDCLASSEXA>() as u32,
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr() as *const u8,
            hIconSm: std::ptr::null_mut(),
        };
        if RegisterClassExA(&wc) == 0 && windows_sys::Win32::Foundation::GetLastError() != 1410 {
            crate::capture::note_capture_failure("register scroll overlay window class failed");
            return false;
        }

        let d = with(|o| o.desktop).expect("overlay missing");
        let hwnd = CreateWindowExA(
            WS_EX_TOPMOST,
            class_name.as_ptr() as *const u8,
            b"FSCaptureScroll\0".as_ptr() as *const u8,
            WS_POPUP,
            d.left,
            d.top,
            d.width,
            d.height,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            crate::capture::note_capture_failure("create scroll overlay window failed");
            return false;
        }
        with(|o| {
            o.hwnd = hwnd;
            o.announcer.attach(hwnd);
        })
        .expect("overlay missing");

        // Build the window grid while the overlay is still hidden
        // (spec 03 §3.4): once shown, WindowFromPoint returns us at
        // every point and hover would never highlight anything.
        with(|o| build_grid(o)).expect("overlay missing");

        let cross = LoadCursorA(
            std::ptr::null_mut(),
            windows_sys::Win32::UI::WindowsAndMessaging::OCR_CROSS as *const u8,
        );
        if !cross.is_null() {
            SetCursor(cross);
        }

        ShowWindow(hwnd, SW_SHOW);
        // Force foreground by polling WindowFromPoint at the overlay corner,
        // attaching to the foreground thread's input queue (mirrors the
        // window/object overlay). A single SetForegroundWindow from a thread
        // that did not receive the last input event is a no-op.
        force_foreground(hwnd, d);

        with(|o| o.activated = true).expect("overlay missing");

        // Prime the hover at the current cursor position.
        {
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            with(|ov| update_hover(ov, pt.x, pt.y));
        }

        let mut msg = mem::zeroed();
        loop {
            if with(|o| o.done).unwrap_or(false) {
                break;
            }
            let r = GetMessageA(&mut msg, std::ptr::null_mut(), 0, 0);
            if r <= 0 {
                break;
            }
            TranslateMessage(&msg);
            DispatchMessageA(&msg);
            if with(|o| o.done).unwrap_or(false) {
                break;
            }
        }
        DestroyWindow(hwnd);
        true
    }
}

/// Poll `WindowFromPoint` at the overlay's corner until it returns us,
/// attaching to the foreground thread's input queue so `SetForegroundWindow`
/// can actually raise the overlay. Mirrors `window_overlay::force_foreground`.
unsafe fn force_foreground(hwnd: HWND, d: DesktopRect) {
    let fg = GetForegroundWindow();
    let fg_tid = GetWindowThreadProcessId(fg, std::ptr::null_mut());
    let my_tid = GetCurrentThreadId();
    if fg_tid != 0 && fg_tid != my_tid {
        AttachThreadInput(my_tid, fg_tid, 1);
    }

    let start = GetTickCount();
    let mut msg = mem::zeroed();
    loop {
        if with(|o| o.done).unwrap_or(false) {
            break;
        }
        let pt = POINT {
            x: d.left + 5,
            y: d.top + 5,
        };
        if WindowFromPoint(pt) == hwnd {
            break;
        }
        if GetTickCount() - start > 1000 {
            break;
        }
        if PeekMessageA(&mut msg, std::ptr::null_mut(), 0, 0, 1 /* PM_REMOVE */) != 0 {
            TranslateMessage(&msg);
            DispatchMessageA(&msg);
        }
    }
    SetForegroundWindow(hwnd);

    if fg_tid != 0 && fg_tid != my_tid {
        AttachThreadInput(my_tid, fg_tid, 0);
    }
}

// --- hover / rubber band ----------------------------------------------------

/// Returns true if `hwnd` belongs to our own process (our overlay, main
/// panel, hidden shell, etc.).
unsafe fn is_own_process_window(hwnd: HWND) -> bool {
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    pid != 0 && pid == std::process::id()
}

/// Clone `region` (screen coords) and offset it into overlay client coords
/// (`(-desktop.left, -desktop.top)`) for negative-origin multi-monitor setups.
unsafe fn clone_region_to_client(region: HRGN, desktop: DesktopRect) -> HRGN {
    let tmp = windows_sys::Win32::Graphics::Gdi::CreateRectRgn(0, 0, 0, 0);
    windows_sys::Win32::Graphics::Gdi::CombineRgn(
        tmp,
        region,
        std::ptr::null_mut(),
        windows_sys::Win32::Graphics::Gdi::RGN_COPY,
    );
    if desktop.left != 0 || desktop.top != 0 {
        OffsetRgn(tmp, -desktop.left, -desktop.top);
    }
    tmp
}

/// Build the window grid over the whole virtual desktop. Must run while
/// the overlay is still hidden: once shown, `WindowFromPoint` returns
/// the overlay at every point. Cells with no window get None.
unsafe fn build_grid(ov: &mut Overlay) {
    let d = ov.desktop;
    let cols = (d.width + GRID_TILE - 1) / GRID_TILE;
    let rows = (d.height + GRID_TILE - 1) / GRID_TILE;
    ov.grid_cols = cols;
    ov.grid = vec![None; (cols * rows) as usize];
    for ry in 0..rows {
        for rx in 0..cols {
            // Cell centre in screen coords.
            let cx = d.left + rx * GRID_TILE + GRID_TILE / 2;
            let cy = d.top + ry * GRID_TILE + GRID_TILE / 2;
            let pt = POINT { x: cx, y: cy };
            let hwnd = WindowFromPoint(pt);
            if hwnd.is_null() || hwnd == ov.hwnd || is_own_process_window(hwnd) {
                continue;
            }
            // Only keep windows with usable bounds (the pick gate).
            let (rect, _) = hit::visible_bounds(hwnd);
            if rect.right > rect.left && rect.bottom > rect.top {
                ov.grid[(ry * cols + rx) as usize] = Some(hwnd);
            }
        }
    }
}

/// Grid lookup: the window item whose cell contains the point. The
/// original's `FUN_008997fc` maps a point to an item via the grid +
/// neighbour propagation; we take the cell's hwnd directly (the tile is
/// small enough that a point near a cell edge still resolves to the
/// window it is visually over in almost all cases).
unsafe fn pick_object(ov: &Overlay, sx: i32, sy: i32) -> Option<WindowItem> {
    let rx = (sx - ov.desktop.left) / GRID_TILE;
    let ry = (sy - ov.desktop.top) / GRID_TILE;
    if rx < 0 || ry < 0 || rx >= ov.grid_cols {
        return None;
    }
    let idx = (ry * ov.grid_cols + rx) as usize;
    let hwnd = ov.grid.get(idx).copied().flatten()?;
    hit::item_for(hwnd)
}

unsafe fn update_hover(ov: &mut Overlay, sx: i32, sy: i32) {
    if !ov.activated || ov.done {
        return;
    }
    ov.cursor = (sx, sy);
    match ov.mode {
        Mode::Auto => {
            let prev = ov.hovered.as_ref().map(|i| i.hwnd);
            let next = pick_object(ov, sx, sy);
            let next_hwnd = next.as_ref().map(|i| i.hwnd);
            if prev != next_hwnd {
                drop(ov.hovered.take());
                ov.hovered = next;
                repaint(ov);
            }
        }
        Mode::Custom => {
            // Rubber band follows the cursor while marking. Only the
            // old/new band rects are re-blitted from the frozen image
            // + redrawn (a full repaint per mouse move would blit the
            // whole virtual desktop).
            if ov.anchor.0 >= 0 {
                ov.corner = (sx - ov.desktop.left, sy - ov.desktop.top);
                repaint_band(ov);
            }
        }
        Mode::Region => {
            // Nothing to highlight; the region outline is drawn.
        }
    }
}

// --- repaint ----------------------------------------------------------------

unsafe fn repaint(ov: &mut Overlay) {
    if ov.done || ov.hwnd.is_null() {
        return;
    }
    let dc = GetDC(ov.hwnd);
    if dc.is_null() {
        return;
    }
    repaint_on_dc(ov, dc);
    ReleaseDC(ov.hwnd, dc);
}

unsafe fn repaint_on_dc(ov: &mut Overlay, dc: HDC) {
    if ov.done || ov.hwnd.is_null() || dc.is_null() {
        return;
    }
    // Base layer: the frozen desktop 1:1.
    const STRIP_ROWS: i32 = 256;
    let mut y = 0;
    while y < ov.desktop.height {
        let hh = STRIP_ROWS.min(ov.desktop.height - y);
        BitBlt(dc, 0, y, ov.desktop.width, hh, ov.work_dc, 0, y, SRCCOPY);
        y += hh;
    }

    // Red frame on the hovered window (auto mode), offset to client coords.
    if ov.mode == Mode::Auto {
        if let Some(item) = ov.hovered.as_ref() {
            let width = 4;
            let brush = CreateSolidBrush(0x000000FF);
            let client_rgn = clone_region_to_client(item.region, ov.desktop);
            FrameRgn(dc, client_rgn, brush, width, width);
            DeleteObject(client_rgn as _);
            DeleteObject(brush as _);
        }
    }

    // Region outline (custom mode, region defined).
    if ov.mode == Mode::Region && ov.region.0 >= 0 {
        let pen = CreatePen(PS_SOLID, 2, 0x000000FF);
        let old = SelectObject(dc, pen as _);
        let (l, t, r, b) = ov.region;
        let (cl, ct) = (l - ov.desktop.left, t - ov.desktop.top);
        let (cr, cb) = (r - ov.desktop.left, b - ov.desktop.top);
        windows_sys::Win32::Graphics::Gdi::MoveToEx(dc, cl, ct, std::ptr::null_mut());
        windows_sys::Win32::Graphics::Gdi::LineTo(dc, cr, ct);
        windows_sys::Win32::Graphics::Gdi::LineTo(dc, cr, cb);
        windows_sys::Win32::Graphics::Gdi::LineTo(dc, cl, cb);
        windows_sys::Win32::Graphics::Gdi::LineTo(dc, cl, ct);
        SelectObject(dc, old);
        DeleteObject(pen as _);
    }

    // Rubber band while marking.
    if ov.mode == Mode::Custom && ov.anchor.0 >= 0 {
        draw_band(ov, dc);
    }

    // Hint panel near the cursor.
    if let Some(lines) = hint_lines(ov) {
        draw_hint_panel(ov, dc, lines);
    }
}

/// Draw the rubber band rectangle (client coords) with a red pen.
unsafe fn draw_band(ov: &Overlay, dc: windows_sys::Win32::Graphics::Gdi::HDC) {
    let pen = CreatePen(PS_SOLID, 1, 0x000000FF);
    let old = SelectObject(dc, pen as _);
    let (al, at) = ov.anchor;
    let (bl, bt) = ov.corner;
    let (x0, x1) = (al.min(bl), al.max(bl));
    let (y0, y1) = (at.min(bt), at.max(bt));
    windows_sys::Win32::Graphics::Gdi::MoveToEx(dc, x0, y0, std::ptr::null_mut());
    windows_sys::Win32::Graphics::Gdi::LineTo(dc, x1, y0);
    windows_sys::Win32::Graphics::Gdi::LineTo(dc, x1, y1);
    windows_sys::Win32::Graphics::Gdi::LineTo(dc, x0, y1);
    windows_sys::Win32::Graphics::Gdi::LineTo(dc, x0, y0);
    SelectObject(dc, old);
    DeleteObject(pen as _);
}

/// Cheap rubber-band update: re-blit the old band rect from the frozen
/// image and draw the new one. Avoids a full-desktop repaint per mouse
/// move while dragging.
unsafe fn repaint_band(ov: &mut Overlay) {
    if ov.done || ov.hwnd.is_null() {
        return;
    }
    let dc = GetDC(ov.hwnd);
    // Erase the old band by restoring its pixels from the frozen copy.
    let (al, at) = ov.anchor;
    let (bl, bt) = ov.corner;
    let (x0, x1) = (al.min(bl), al.max(bl));
    let (y0, y1) = (at.min(bt), at.max(bt));
    if x1 >= x0 && y1 >= y0 {
        // +1 px margin on each side to cover the pen width.
        let ex0 = x0.saturating_sub(1);
        let ey0 = y0.saturating_sub(1);
        let ex1 = (x1 + 1).min(ov.desktop.width - 1);
        let ey1 = (y1 + 1).min(ov.desktop.height - 1);
        if ex1 >= ex0 && ey1 >= ey0 {
            BitBlt(
                dc,
                ex0,
                ey0,
                ex1 - ex0 + 1,
                ey1 - ey0 + 1,
                ov.work_dc,
                ex0,
                ey0,
                SRCCOPY,
            );
        }
    }
    // The hint panel may sit under the band; redraw it too.
    draw_band(ov, dc);
    if let Some(lines) = hint_lines(ov) {
        draw_hint_panel(ov, dc, lines);
    }
    ReleaseDC(ov.hwnd, dc);
}

fn hint_lines(ov: &Overlay) -> Option<&'static [&'static str]> {
    match ov.mode {
        Mode::Auto => Some(&AUTO_LINES),
        Mode::Custom => Some(&CUSTOM_LINES),
        Mode::Region => Some(&CUSTOM_STEPS),
    }
}

unsafe fn draw_hint_panel(
    ov: &Overlay,
    dc: windows_sys::Win32::Graphics::Gdi::HDC,
    lines: &[&'static str],
) {
    let (sx, sy) = ov.cursor;
    let mon = monitor_at(sx, sy);
    if mon.index < 0 {
        return;
    }
    let off = scale(50, ov.dpi);
    let mid_x = (mon.left + mon.right) / 2;
    let mid_y = (mon.top + mon.bottom) / 2;
    let mut lx = if sx < mid_x {
        mon.right - PANEL_W - off
    } else {
        mon.left + off
    };
    let mut ly = if sy < mid_y {
        mon.bottom - PANEL_H - off
    } else {
        mon.top + off
    };
    lx = lx.clamp(mon.left, mon.right - PANEL_W);
    ly = ly.clamp(mon.top, mon.bottom - PANEL_H);
    let px = lx - ov.desktop.left;
    let py = ly - ov.desktop.top;

    let brush = CreateSolidBrush(PANEL_COLOR);
    let rc = RECT {
        left: px,
        top: py,
        right: px + PANEL_W,
        bottom: py + PANEL_H,
    };
    windows_sys::Win32::Graphics::Gdi::FillRect(dc, &rc, brush);
    DeleteObject(brush as _);

    let old_font = SelectObject(dc, ov.tips_font as _);
    let old_text = windows_sys::Win32::Graphics::Gdi::SetTextColor(dc, 0x00FFFFFF);
    let old_bk = windows_sys::Win32::Graphics::Gdi::SetBkMode(dc, 1);
    let lh = scale(13, ov.dpi);
    for (i, line) in lines.iter().enumerate() {
        let bytes = line.as_bytes();
        windows_sys::Win32::Graphics::Gdi::TextOutA(
            dc,
            px + scale(10, ov.dpi),
            py + scale(6, ov.dpi) + i as i32 * lh,
            bytes.as_ptr() as *const u8,
            bytes.len() as i32,
        );
    }
    windows_sys::Win32::Graphics::Gdi::SetBkMode(dc, old_bk);
    windows_sys::Win32::Graphics::Gdi::SetTextColor(dc, old_text);
    SelectObject(dc, old_font);
}

// --- stop hotkeys & RAII capture guard (spec 02 §5.4 / §10.3) ----------------

/// Defensive upper bound on `ShowCursor(0)` calls when driving the Win32
/// display counter negative.
const MAX_CURSOR_HIDE_ITERS: u32 = 64;

/// Platform hook for `ScrollCaptureGuard`, injectable in unit tests.
trait ScrollCaptureOps {
    fn clip_cursor(&mut self, rect: Option<RECT>);
    /// Call `ShowCursor(show)` and return the resulting display counter.
    fn show_cursor(&mut self, show: bool) -> i32;
    /// Register a global stop hotkey for `vk`, returning the atom id (0 on failure).
    fn register_hotkey(&mut self, hwnd: HWND, atom_name: &'static str, vk: u32) -> u16;
    /// Unregister a previously registered stop hotkey and delete its atom.
    fn unregister_hotkey(&mut self, hwnd: HWND, atom: u16);
}

struct Win32ScrollOps;

impl ScrollCaptureOps for Win32ScrollOps {
    fn clip_cursor(&mut self, rect: Option<RECT>) {
        unsafe {
            match rect {
                Some(rc) => {
                    windows_sys::Win32::UI::WindowsAndMessaging::ClipCursor(&rc);
                }
                None => {
                    windows_sys::Win32::UI::WindowsAndMessaging::ClipCursor(std::ptr::null());
                }
            }
        }
    }

    fn show_cursor(&mut self, show: bool) -> i32 {
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::ShowCursor(i32::from(show)) }
    }

    fn register_hotkey(&mut self, hwnd: HWND, atom_name: &'static str, vk: u32) -> u16 {
        unsafe {
            let atom = windows_sys::Win32::System::DataExchange::GlobalAddAtomA(atom_name.as_ptr());
            if atom == 0 {
                return 0;
            }
            if RegisterHotKey(hwnd, atom as i32, 0, vk) == 0 {
                windows_sys::Win32::System::DataExchange::GlobalDeleteAtom(atom);
                return 0;
            }
            atom
        }
    }

    fn unregister_hotkey(&mut self, hwnd: HWND, atom: u16) {
        if atom == 0 {
            return;
        }
        unsafe {
            UnregisterHotKey(hwnd, atom as i32);
            windows_sys::Win32::System::DataExchange::GlobalDeleteAtom(atom);
        }
    }
}

/// RAII guard for the scrolling capture run's global input/cursor state.
///
/// Acquires cursor clipping (`ClipCursor`), global ESC/SPACE stop hotkeys
/// (`RegisterHotKey`), and hides the system cursor (`ShowCursor(0)`). On drop
/// (normal exit, early return, or panic unwind), it reliably restores
/// `ClipCursor(null)`, balances every `ShowCursor(0)` call with `ShowCursor(1)`,
/// and unregisters all registered stop hotkeys.
struct ScrollCaptureGuard<O: ScrollCaptureOps = Win32ScrollOps> {
    ops: O,
    hwnd: HWND,
    clipped: bool,
    cursor_hide_count: u32,
    atom_esc: u16,
    atom_space: u16,
}

impl ScrollCaptureGuard<Win32ScrollOps> {
    fn acquire(hwnd: HWND, clip: RECT) -> Self {
        Self::acquire_with(Win32ScrollOps, hwnd, clip)
    }
}

impl<O: ScrollCaptureOps> ScrollCaptureGuard<O> {
    fn acquire_with(ops: O, hwnd: HWND, clip: RECT) -> Self {
        // Construct the guard first so any panic partway through acquisition
        // still unwinds and cleans up resources already acquired.
        let mut guard = Self {
            ops,
            hwnd,
            clipped: false,
            cursor_hide_count: 0,
            atom_esc: 0,
            atom_space: 0,
        };

        guard.ops.clip_cursor(Some(clip));
        guard.clipped = true;

        guard.atom_esc = guard.ops.register_hotkey(hwnd, ATOM_ESC, VK_ESCAPE as u32);
        guard.atom_space = guard.ops.register_hotkey(hwnd, ATOM_SPACE, VK_SPACE as u32);

        // Hide the system cursor for the whole run: drive the ShowCursor
        // counter negative (App+0x81c := 0 in the original), counting each
        // call so Drop balances every ShowCursor(0) with ShowCursor(1).
        loop {
            let count = guard.ops.show_cursor(false);
            guard.cursor_hide_count += 1;
            if count < 0 || guard.cursor_hide_count >= MAX_CURSOR_HIDE_ITERS {
                break;
            }
        }

        guard
    }

    fn atom_esc(&self) -> u16 {
        self.atom_esc
    }

    fn atom_space(&self) -> u16 {
        self.atom_space
    }
}

impl<O: ScrollCaptureOps> Drop for ScrollCaptureGuard<O> {
    fn drop(&mut self) {
        if self.clipped {
            self.ops.clip_cursor(None);
            self.clipped = false;
        }
        for _ in 0..self.cursor_hide_count {
            self.ops.show_cursor(true);
        }
        self.cursor_hide_count = 0;
        if self.atom_esc != 0 {
            self.ops.unregister_hotkey(self.hwnd, self.atom_esc);
            self.atom_esc = 0;
        }
        if self.atom_space != 0 {
            self.ops.unregister_hotkey(self.hwnd, self.atom_space);
            self.atom_space = 0;
        }
    }
}

/// Request to start the scroll loop after releasing the `SOV` borrow so
/// `DispatchMessageA` inside the loop never re-enters `with()`.
#[derive(Clone, Copy)]
struct StartLoopRequest {
    region: (i32, i32, i32, i32),
    target: (i32, i32),
    use_wheel: bool,
}

// --- mouse / keyboard -------------------------------------------------------

unsafe fn handle_left_up(ov: &mut Overlay, sx: i32, sy: i32) -> Option<StartLoopRequest> {
    if ov.done || !ov.activated {
        return None;
    }
    match ov.mode {
        Mode::Auto => {
            // D1 decision: a left click on the hovered window starts the
            // scroll loop with that window's rect as the region. Modern
            // apps (browsers, Electron, Win11) often have no classic
            // scrollbar arrow, so Auto mode drives vertical scroll via
            // MOUSEEVENTF_WHEEL at the window's centre.
            update_hover(ov, sx, sy);
            let item = ov.hovered.as_ref()?;
            let (l, t, r, b) = item.inclusive();
            if r - l < 1 || b - t < 1 {
                return None;
            }
            let target = eng::clamp_arrow(
                (l + r) / 2,
                (t + b) / 2,
                (
                    ov.desktop.left,
                    ov.desktop.top,
                    ov.desktop.left + ov.desktop.width - 1,
                    ov.desktop.top + ov.desktop.height - 1,
                ),
            );
            Some(StartLoopRequest {
                region: (l, t, r, b),
                target,
                use_wheel: true,
            })
        }
        Mode::Custom => {
            // Release while marking: decide click-click vs drag by the
            // 20 px slop (spec 02 §5.2: `|dx| < 20 || |dy| < 20` is a
            // click). The anchor was set on the matching button-down.
            let (al, at) = ov.anchor;
            let (bl, bt) = ov.corner;
            let dx = (bl - al).abs();
            let dy = (bt - at).abs();
            if dx < 20 || dy < 20 {
                // Treated as a click: the corner snaps to the release
                // point, the anchor stays, still marking.
                ov.corner = (bl, bt);
                repaint(ov);
                return None;
            }
            let l = ov.desktop.left + al.min(bl);
            let t = ov.desktop.top + at.min(bt);
            let r = ov.desktop.left + al.max(bl);
            let b = ov.desktop.top + at.max(bt);
            define_region(ov, (l, t, r, b));
            None
        }
        Mode::Region => {
            // Second click on the arrow: >= 300 ms after region definition
            // (spec 02 §5.3). The click point is clamped and becomes the
            // replayed arrow point.
            let now = windows_sys::Win32::System::SystemInformation::GetTickCount();
            if now.wrapping_sub(ov.region_tick) <= 299 {
                return None;
            }
            let (ax, ay) = eng::clamp_arrow(
                sx,
                sy,
                (
                    ov.desktop.left,
                    ov.desktop.top,
                    ov.desktop.left + ov.desktop.width - 1,
                    ov.desktop.top + ov.desktop.height - 1,
                ),
            );
            Some(StartLoopRequest {
                region: ov.region,
                target: (ax, ay),
                use_wheel: false,
            })
        }
    }
}

unsafe fn define_region(ov: &mut Overlay, region: (i32, i32, i32, i32)) {
    ov.region = region;
    ov.region_tick = windows_sys::Win32::System::SystemInformation::GetTickCount();
    ov.mode = Mode::Region;
    ov.anchor = (-1, -1);
    ov.corner = (-1, -1);
    ov.announcer
        .announce_immediate(&a11y::format_scroll_mode_status(
            "Region defined",
            Some("Move to scroll target and click or press Enter"),
        ));
    repaint(ov);
}

enum KeyAction {
    None,
    Destroy,
    StartLoop(StartLoopRequest),
}

unsafe fn confirm_region_target(ov: &Overlay, sx: i32, sy: i32) -> StartLoopRequest {
    let (ax, ay) = eng::clamp_arrow(
        sx,
        sy,
        (
            ov.desktop.left,
            ov.desktop.top,
            ov.desktop.left + ov.desktop.width - 1,
            ov.desktop.top + ov.desktop.height - 1,
        ),
    );
    StartLoopRequest {
        region: ov.region,
        target: (ax, ay),
        use_wheel: false,
    }
}

unsafe fn handle_key_down(ov: &mut Overlay, vk: u16) -> KeyAction {
    if ov.done {
        return KeyAction::None;
    }
    let (shift, ctrl) = a11y::current_modifiers();
    match vk {
        VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_HOME | VK_END => {
            if let Some((nx, ny)) = a11y::move_cursor_by_key(vk, shift, ctrl, ov.desktop) {
                update_hover(ov, nx, ny);
            }
        }
        0x43 => {
            // 'C': toggle Custom scroll mode without holding Ctrl.
            match ov.mode {
                Mode::Auto => {
                    ov.mode = Mode::Custom;
                    ov.custom_toggled = true;
                    ov.anchor = (-1, -1);
                    ov.corner = (-1, -1);
                    ov.announcer.announce_immediate(&a11y::format_scroll_mode_status(
                        "Custom",
                        Some("Press Enter or Space to set start corner"),
                    ));
                    repaint(ov);
                }
                Mode::Custom | Mode::Region => {
                    ov.mode = Mode::Auto;
                    ov.custom_toggled = false;
                    ov.anchor = (-1, -1);
                    ov.corner = (-1, -1);
                    ov.announcer
                        .announce_immediate(&a11y::format_scroll_mode_status("Auto", None));
                    repaint(ov);
                }
            }
        }
        VK_CONTROL => {
            // Enter custom mode (spec 02 §5.1).
            if ov.mode == Mode::Auto {
                ov.mode = Mode::Custom;
                ov.announcer.announce_immediate(&a11y::format_scroll_mode_status(
                    "Custom",
                    Some("Select scrollable region"),
                ));
                repaint(ov);
            }
        }
        VK_RETURN | VK_SPACE => {
            if !ov.activated {
                return KeyAction::None;
            }
            let mut sp = POINT { x: 0, y: 0 };
            GetCursorPos(&mut sp);
            match ov.mode {
                Mode::Auto => {
                    if let Some(req) = handle_left_up(ov, sp.x, sp.y) {
                        ov.announcer.announce_immediate(&a11y::format_scroll_mode_status(
                            "Starting auto scroll",
                            None,
                        ));
                        return KeyAction::StartLoop(req);
                    }
                }
                Mode::Custom => {
                    let pt = (sp.x - ov.desktop.left, sp.y - ov.desktop.top);
                    if ov.anchor.0 < 0 {
                        ov.anchor = pt;
                        ov.corner = pt;
                        ov.announcer.announce_immediate(&a11y::format_scroll_mode_status(
                            "Custom",
                            Some("Start corner set. Move to opposite corner and press Enter or Space"),
                        ));
                        repaint(ov);
                    } else {
                        ov.corner = pt;
                        let (al, at) = ov.anchor;
                        let (bl, bt) = ov.corner;
                        if (bl - al).abs() >= 2 && (bt - at).abs() >= 2 {
                            let l = ov.desktop.left + al.min(bl);
                            let t = ov.desktop.top + at.min(bt);
                            let r = ov.desktop.left + al.max(bl);
                            let b = ov.desktop.top + at.max(bt);
                            define_region(ov, (l, t, r, b));
                        } else {
                            repaint(ov);
                        }
                    }
                }
                Mode::Region => {
                    let req = confirm_region_target(ov, sp.x, sp.y);
                    ov.announcer.announce_immediate(&a11y::format_scroll_mode_status(
                        "Starting custom scroll",
                        None,
                    ));
                    return KeyAction::StartLoop(req);
                }
            }
        }
        VK_ESCAPE
            // Idle ESC cancels (spec 02 §11 S6). During the run the
            // global hotkey handles it instead.
            if !ov.stop_requested => {
                ov.cancelled = true;
                ov.done = true;
                return KeyAction::Destroy;
            }
        _ => {}
    }
    KeyAction::None
}

unsafe fn handle_key_up(ov: &mut Overlay, vk: u16) {
    if ov.done {
        return;
    }
    if vk == VK_CONTROL {
        // Leave custom mode only while no anchor exists and not explicitly
        // toggled via `C` (spec 02 §11 S4: the CTRL-up gate is on anchor == -1).
        if ov.mode == Mode::Custom && !ov.custom_toggled && ov.anchor.0 < 0 {
            ov.mode = Mode::Auto;
            ov.announcer
                .announce_immediate(&a11y::format_scroll_mode_status("Auto", None));
            repaint(ov);
        }
    }
}

// --- the scroll loop (spec 02 §6-§10) ----------------------------------------

/// Hide the overlay, register the stop hotkeys, hide the cursor, clip
/// the pointer, and run the loop without holding `SOV` borrowed so
/// `DispatchMessageA` inside the loop never re-enters `with()`. On
/// finish the overlay is destroyed and the result handed back (D2
/// decision: auto-close into preview).
unsafe fn start_loop_detached(req: StartLoopRequest) {
    let Some((hwnd, delay_ms)) = with(|ov| {
        ov.region = req.region;
        ov.arrow = req.target;
        ov.stop_requested = false;
        (ov.hwnd, ov.delay_ms)
    }) else {
        return;
    };

    // Spec 02 §5.3: hide overlay, clip cursor, register stop hotkeys, hide cursor.
    ShowWindow(hwnd, SW_HIDE);
    let (cx, cy, cx2, cy2) = eng::clip_rect(req.target.0, req.target.1);
    let clip = RECT {
        left: cx,
        top: cy,
        right: cx2,
        bottom: cy2,
    };
    let guard = ScrollCaptureGuard::acquire(hwnd, clip);
    let tip_hwnd = with(|ov| {
        ov.atom_esc = guard.atom_esc();
        ov.atom_space = guard.atom_space();
        // The tip window (spec 02 §13): a small topmost window with the
        // "Scrolling..." caption, re-asserted after every batch.
        ov.tip_hwnd = create_tip_window(ov);
        ov.tip_hwnd
    })
    .unwrap_or(std::ptr::null_mut());

    let result = run_loop_detached(req, delay_ms, tip_hwnd);

    // Epilogue (spec 02 §10.3): dropping `guard` releases the cursor clip,
    // restores cursor visibility, and unregisters the stop hotkeys (and does
    // so even if `run_loop_detached` returns early or panics).
    drop(guard);
    with(|ov| {
        ov.atom_esc = 0;
        ov.atom_space = 0;
        ov.tip_hwnd = std::ptr::null_mut();
        ov.result = result;
        ov.done = true;
    });
    if !tip_hwnd.is_null() {
        DestroyWindow(tip_hwnd);
    }
    DestroyWindow(hwnd);
}

unsafe fn create_tip_window(ov: &Overlay) -> HWND {
    let class_name = b"FSCaptureScrollTip\0";
    let hinstance = windows_sys::Win32::System::LibraryLoader::GetModuleHandleA(std::ptr::null());
    let wc = WNDCLASSEXA {
        cbSize: mem::size_of::<WNDCLASSEXA>() as u32,
        style: 0,
        lpfnWndProc: Some(tip_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: std::ptr::null_mut(),
        hCursor: std::ptr::null_mut(),
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_name.as_ptr() as *const u8,
        hIconSm: std::ptr::null_mut(),
    };
    if RegisterClassExA(&wc) == 0 && windows_sys::Win32::Foundation::GetLastError() != 1410 {
        return std::ptr::null_mut();
    }
    // Size from the text metrics + padding (spec 02 §13).
    let hdc = GetDC(std::ptr::null_mut());
    let _ = SelectObject(hdc, ov.tips_font as _);
    let mut sz = windows_sys::Win32::Foundation::SIZE { cx: 0, cy: 0 };
    windows_sys::Win32::Graphics::Gdi::GetTextExtentPoint32A(
        hdc,
        RUN_TIP.as_ptr() as *const u8,
        RUN_TIP.len() as i32,
        &mut sz,
    );
    ReleaseDC(std::ptr::null_mut(), hdc);
    let w = sz.cx + scale(10, ov.dpi);
    let h = sz.cy + scale(4, ov.dpi) + 1;
    // Centred below the arrow point, clamped to the monitor.
    let mon = monitor_at(ov.arrow.0, ov.arrow.1);
    let mut x = ov.arrow.0 - w / 2;
    let mut y = ov.arrow.1 + scale(2, ov.dpi);
    x = x.clamp(mon.left, mon.right - w);
    if y + h > mon.bottom {
        y = ov.arrow.1 - h - scale(2, ov.dpi);
    }
    let hwnd = CreateWindowExA(
        WS_EX_TOPMOST,
        class_name.as_ptr() as *const u8,
        b"FSCaptureScrollTip\0".as_ptr() as *const u8,
        WS_POPUP,
        x,
        y,
        w,
        h,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        hinstance,
        std::ptr::null(),
    );
    if !hwnd.is_null() {
        ShowWindow(hwnd, SW_SHOW);
    }
    hwnd
}

unsafe extern "system" fn tip_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> windows_sys::Win32::Foundation::LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = mem::zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rc);
            let brush = CreateSolidBrush(0x009B6733);
            windows_sys::Win32::Graphics::Gdi::FillRect(dc, &rc, brush);
            DeleteObject(brush as _);
            // The caption, in the shared tips font (stored on the overlay
            // via the thread-local; the tip window is ours alone).
            with(|ov| {
                let old_font = SelectObject(dc, ov.tips_font as _);
                let old_text = windows_sys::Win32::Graphics::Gdi::SetTextColor(dc, 0x00FFFFFF);
                let old_bk = windows_sys::Win32::Graphics::Gdi::SetBkMode(dc, 1);
                let bytes = RUN_TIP.as_bytes();
                windows_sys::Win32::Graphics::Gdi::TextOutA(
                    dc,
                    scale(5, ov.dpi),
                    scale(2, ov.dpi),
                    bytes.as_ptr() as *const u8,
                    bytes.len() as i32,
                );
                windows_sys::Win32::Graphics::Gdi::SetBkMode(dc, old_bk);
                windows_sys::Win32::Graphics::Gdi::SetTextColor(dc, old_text);
                SelectObject(dc, old_font);
            });
            EndPaint(hwnd, &ps);
            0
        }
        WM_NCHITTEST => HTTRANSPARENT as _,
        WM_DESTROY => 0,
        _ => DefWindowProcA(hwnd, msg, wp, lp),
    }
}

/// Scroll one batch: either `MOUSEEVENTF_WHEEL` notches (Auto mode) or
/// physical left-clicks at the scrollbar arrow (Custom mode).
unsafe fn scroll_batch(target: (i32, i32), count: u32, mode: u32, use_wheel: bool) {
    if !use_wheel {
        click_batch(target, count, mode);
        return;
    }
    SetCursorPos(target.0, target.1);
    let (cx, cy, cx2, cy2) = eng::clip_rect(target.0, target.1);
    let clip = RECT {
        left: cx,
        top: cy,
        right: cx2,
        bottom: cy2,
    };
    windows_sys::Win32::UI::WindowsAndMessaging::ClipCursor(&clip);
    let gap: u32 = if mode >= 2 {
        10
    } else if count < 6 {
        40
    } else {
        25
    };
    // One downward wheel notch = -WHEEL_DELTA (-120).
    let wheel_down: i32 = -120;
    let steps = count.max(1);
    for i in 0..steps {
        mouse_event(MOUSEEVENTF_WHEEL, 0, 0, wheel_down, 0);
        if i + 1 < steps {
            std::thread::sleep(std::time::Duration::from_millis(gap as u64));
        }
    }
    windows_sys::Win32::UI::WindowsAndMessaging::ClipCursor(&clip);
    let settle = match mode {
        0 => {
            if count == 1 {
                100
            } else {
                200
            }
        }
        1 => 50,
        _ => 25,
    };
    std::thread::sleep(std::time::Duration::from_millis(settle as u64));
}

/// One physical left-click batch at the arrow point (spec 02 §6).
/// `count` clicks, `mode` 0 = single-click settle, 1 = batch settle.
unsafe fn click_batch(arrow: (i32, i32), count: u32, mode: u32) {
    SetCursorPos(arrow.0, arrow.1);
    let (cx, cy, cx2, cy2) = eng::clip_rect(arrow.0, arrow.1);
    let clip = RECT {
        left: cx,
        top: cy,
        right: cx2,
        bottom: cy2,
    };
    windows_sys::Win32::UI::WindowsAndMessaging::ClipCursor(&clip);
    let gap: u32 = if mode >= 2 {
        10
    } else if count < 6 {
        50
    } else {
        25
    };
    if count < 2 {
        mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0);
        std::thread::sleep(std::time::Duration::from_millis(gap as u64));
        mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0);
    } else {
        for _ in 0..(count - 1) {
            mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0);
            std::thread::sleep(std::time::Duration::from_millis(gap as u64));
            mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0);
            std::thread::sleep(std::time::Duration::from_millis(gap as u64));
        }
        mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0);
        std::thread::sleep(std::time::Duration::from_millis(gap as u64));
        mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0);
    }
    // Re-assert the clip (spec 02 §6: not saved/restored).
    windows_sys::Win32::UI::WindowsAndMessaging::ClipCursor(&clip);
    // Settle by mode (spec 02 §6 tail).
    let settle = match mode {
        0 => {
            if count == 1 {
                100
            } else {
                200
            }
        }
        1 => 50,
        _ => 25,
    };
    std::thread::sleep(std::time::Duration::from_millis(settle as u64));
}

/// The main scroll loop (spec 02 §7). Runs on the overlay thread without
/// holding `SOV` borrowed; the message pump keeps the global hotkeys
/// responsive.
unsafe fn run_loop_detached(
    req: StartLoopRequest,
    delay: u32,
    tip_hwnd: HWND,
) -> Option<CaptureResult> {
    let (l, t, r, b) = req.region;
    let w = r - l + 1;
    let h = b - t + 1;
    if w <= 0 || h <= 0 {
        return None;
    }

    // Settle after Hide (spec 02 §12).
    std::thread::sleep(std::time::Duration::from_millis(300));

    // Ping-pong 24-bit DIB sections reused across frames to avoid per-frame
    // GDI CreateDIBSection / DeleteObject churn and extra row copies.
    let Some(mut dib_prev) = crate::win32_gdi::DibSection::new_24_top_down(w, h) else {
        return None;
    };
    let Some(mut dib_cur) = crate::win32_gdi::DibSection::new_24_top_down(w, h) else {
        return None;
    };
    let frame_stride = dib_cur.stride();
    let frame_bytes = frame_stride * h as usize;

    // Chunked accumulator in document coordinates with height/memory cap.
    let mut acc = eng::ChunkedAccumulator::new(w, frame_stride, h);

    // First frame.
    if !grab_region_into_dib(req.region, &dib_cur, w, h) {
        return None;
    }
    let cur_slice = std::slice::from_raw_parts(dib_cur.bits(), frame_bytes);
    acc.write_initial_frame(cur_slice, frame_stride, h);

    let mut max_d: i32 = -1;
    let mut prev_delta: i32 = 0;
    let mut step_cnt: u32 = 0;
    let mut stall: u32 = 0;
    let mut d8: i32 = 0; // document offset of the current frame
    let mut k_latched: u32 = 0;
    let mut tick_prev = windows_sys::Win32::System::SystemInformation::GetTickCount();
    let mut first = true;

    loop {
        // Ping-pong swap DIB buffers (spec 02 §7.2).
        std::mem::swap(&mut dib_prev, &mut dib_cur);

        // First iteration: scroll, then extra settle (spec 02 §7.2).
        if first {
            let (count, mode, latched) = eng::click_batch(step_cnt, k_latched, h, max_d.max(0));
            if latched && k_latched == 0 {
                k_latched = count;
            }
            scroll_batch(req.target, count, mode, req.use_wheel);
            std::thread::sleep(std::time::Duration::from_millis(delay as u64 + 150));
            first = false;
        }

        // Settle before the grab (spec 02 §12).
        std::thread::sleep(std::time::Duration::from_millis(50));

        // Grab the new frame directly into the reused DIB (spec 02 §7.3).
        if !grab_region_into_dib(req.region, &dib_cur, w, h) {
            break;
        }

        // Scroll batch for the next iteration (spec 02 §6.1).
        let (count, mode, latched) = eng::click_batch(step_cnt, k_latched, h, max_d.max(0));
        if latched && k_latched == 0 {
            k_latched = count;
        }
        scroll_batch(req.target, count, mode, req.use_wheel);
        std::thread::sleep(std::time::Duration::from_millis(delay as u64));

        // Delta detection (spec 02 §8) + blank-frame detection in one pass.
        let search = (max_d.max(0) * 2 + 64).max(64);
        let prev_slice = std::slice::from_raw_parts(dib_prev.bits(), frame_bytes);
        let cur_slice = std::slice::from_raw_parts(dib_cur.bits(), frame_bytes);
        let prev_frame = Frame {
            bits: prev_slice,
            w,
            h,
            stride: frame_stride,
        };
        let cur_frame = Frame {
            bits: cur_slice,
            w,
            h,
            stride: frame_stride,
        };
        let (delta, is_blank) =
            eng::detect_delta_and_blank(&prev_frame, &cur_frame, search, prev_delta);

        // Stall accounting (spec 02 §9.2): blank frames relax stall limit to 20.
        let stall_limit = if is_blank { 20 } else { 5 };
        let mut cap_reached = false;
        if delta < 1 {
            stall += 1;
        } else if eng::micro_stall(step_cnt, delta, max_d, 1, 2) {
            stall += 1;
        } else {
            stall = 0;
            prev_delta = delta;
            max_d = max_d.max(delta);
            step_cnt += 1;
            // Stitch (spec 02 §9.1) into chunked accumulator with height/memory cap.
            d8 += delta;
            cap_reached = acc.grow_by(delta);
            if let Some(blk) = eng::stitch_block(h, d8, max_d) {
                acc.copy_block(cur_slice, frame_stride, h, blk);
            }
        }

        if cap_reached {
            break;
        }

        // Minimum frame spacing (spec 02 §12).
        let now = windows_sys::Win32::System::SystemInformation::GetTickCount();
        if now.wrapping_sub(tick_prev) < 50 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        tick_prev = now;

        // Re-assert the tip window topmost (spec 02 §17.14).
        if !tip_hwnd.is_null() {
            windows_sys::Win32::UI::WindowsAndMessaging::SetWindowPos(
                tip_hwnd,
                windows_sys::Win32::UI::WindowsAndMessaging::HWND_TOPMOST,
                0,
                0,
                0,
                0,
                0x0001 | 0x0002 | 0x0010, // NOMOVE | NOZORDER | NOACTIVATE
            );
        }

        // Keep the message queue drained (PM_REMOVE = 1) so the global
        // hotkeys land without hanging in an infinite loop.
        let mut msg = mem::zeroed();
        while PeekMessageA(&mut msg, std::ptr::null_mut(), 0, 0, 1 /* PM_REMOVE */) != 0 {
            TranslateMessage(&msg);
            DispatchMessageA(&msg);
        }

        // Stop conditions (spec 02 §7.2 tail).
        let stop_requested = with(|ov| ov.stop_requested).unwrap_or(false);
        if stall >= stall_limit || stop_requested {
            break;
        }
    }

    // Patch the tail on stop (both ESC/SPACE, cap stop, and natural stall) so
    // the bottom of the stitched image ends flush (spec 02 §10.2).
    if step_cnt > 0 {
        if let Some(blk) = eng::tail_block(h, d8, h) {
            let cur_slice = std::slice::from_raw_parts(dib_cur.bits(), frame_bytes);
            acc.copy_block(cur_slice, frame_stride, h, blk);
        }
    }

    // Build the result (BGR pixels, inclusive rect).
    let acc_h = acc.height();
    let pixels = acc.into_packed_bgr();
    Some(CaptureResult {
        left: l,
        top: t,
        width: w,
        height: acc_h,
        pixels,
    })
}

/// Grab the capture region (in screen coordinates) from the live desktop
/// directly into a pre-allocated `DibSection`.
unsafe fn grab_region_into_dib(
    region: (i32, i32, i32, i32),
    dib: &crate::win32_gdi::DibSection,
    w: i32,
    h: i32,
) -> bool {
    let desktop_hwnd = windows_sys::Win32::UI::WindowsAndMessaging::GetDesktopWindow();
    let hdc = windows_sys::Win32::Graphics::Gdi::GetDC(desktop_hwnd);
    if hdc.is_null() {
        return false;
    }
    let ok = BitBlt(dib.dc(), 0, 0, w, h, hdc, region.0, region.1, SRCCOPY) != 0;
    windows_sys::Win32::Graphics::Gdi::ReleaseDC(desktop_hwnd, hdc);
    ok
}

// --- window procedure ---------------------------------------------------------

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> windows_sys::Win32::Foundation::LRESULT {
    let Some(()) = with(|_| ()) else {
        return DefWindowProcA(hwnd, msg, wp, lp);
    };
    match msg {
        WM_PAINT => {
            let mut ps = mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            with(|ov| repaint_on_dc(ov, hdc));
            EndPaint(hwnd, &ps);
            0
        }
        WM_MOUSEMOVE => {
            let mut sp = POINT { x: 0, y: 0 };
            GetCursorPos(&mut sp);
            with(|ov| update_hover(ov, sp.x, sp.y));
            0
        }
        WM_LBUTTONDOWN => {
            // Custom mode: the press sets the rubber-band anchor when
            // unset; a later press updates only the corner and keeps the
            // anchor (spec 02 §5.2).
            let mut sp = POINT { x: 0, y: 0 };
            GetCursorPos(&mut sp);
            with(|ov| {
                if ov.done || !ov.activated {
                    return;
                }
                if ov.mode == Mode::Custom {
                    let pt = (sp.x - ov.desktop.left, sp.y - ov.desktop.top);
                    if ov.anchor.0 < 0 {
                        ov.anchor = pt;
                        ov.corner = pt;
                    } else {
                        ov.corner = pt;
                    }
                }
            });
            0
        }
        WM_LBUTTONUP => {
            let mut sp = POINT { x: 0, y: 0 };
            GetCursorPos(&mut sp);
            let start_req = with(|ov| handle_left_up(ov, sp.x, sp.y)).flatten();
            if let Some(req) = start_req {
                start_loop_detached(req);
            }
            0
        }
        WM_KEYDOWN => {
            let vk = wp as u16;
            let action = with(|ov| handle_key_down(ov, vk)).unwrap_or(KeyAction::None);
            match action {
                KeyAction::Destroy => {
                    DestroyWindow(hwnd);
                }
                KeyAction::StartLoop(req) => {
                    start_loop_detached(req);
                }
                KeyAction::None => {}
            }
            0
        }
        WM_KEYUP => {
            let vk = wp as u16;
            with(|ov| handle_key_up(ov, vk));
            0
        }
        WM_HOTKEY => {
            // Global ESC/SPACE stop (spec 02 §5.4). wp is the atom id.
            with(|ov| {
                if wp as u16 == ov.atom_esc || wp as u16 == ov.atom_space {
                    ov.stop_requested = true;
                }
            });
            0
        }
        WM_DESTROY => {
            with(|ov| ov.done = true);
            0
        }
        WM_CLOSE => {
            with(|ov| {
                ov.cancelled = true;
                ov.done = true;
            });
            DestroyWindow(hwnd);
            0
        }
        _ => DefWindowProcA(hwnd, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::panic::AssertUnwindSafe;
    use std::rc::Rc;

    use super::*;

    #[derive(Default)]
    struct MockScrollState {
        clip: Option<RECT>,
        clip_release_calls: u32,
        cursor_counter: i32,
        hide_calls: u32,
        show_calls: u32,
        next_atom: u16,
        fail_space_hotkey: bool,
        panic_on_hide_call: Option<u32>,
        registered_hotkeys: Vec<(u16, u32)>,
        unregistered_hotkeys: Vec<u16>,
    }

    struct MockScrollOps(Rc<RefCell<MockScrollState>>);

    impl ScrollCaptureOps for MockScrollOps {
        fn clip_cursor(&mut self, rect: Option<RECT>) {
            let mut st = self.0.borrow_mut();
            st.clip = rect;
            if rect.is_none() {
                st.clip_release_calls += 1;
            }
        }

        fn show_cursor(&mut self, show: bool) -> i32 {
            let mut st = self.0.borrow_mut();
            if show {
                st.show_calls += 1;
                st.cursor_counter += 1;
            } else {
                if st.panic_on_hide_call == Some(st.hide_calls) {
                    drop(st);
                    panic!("simulated ShowCursor(0) panic");
                }
                st.hide_calls += 1;
                st.cursor_counter -= 1;
            }
            st.cursor_counter
        }

        fn register_hotkey(&mut self, _hwnd: HWND, _atom_name: &'static str, vk: u32) -> u16 {
            let mut st = self.0.borrow_mut();
            if st.fail_space_hotkey && vk == VK_SPACE as u32 {
                return 0;
            }
            st.next_atom = st.next_atom.wrapping_add(1).max(1);
            let atom = st.next_atom;
            st.registered_hotkeys.push((atom, vk));
            atom
        }

        fn unregister_hotkey(&mut self, _hwnd: HWND, atom: u16) {
            let mut st = self.0.borrow_mut();
            st.unregistered_hotkeys.push(atom);
        }
    }

    fn sample_clip() -> RECT {
        RECT {
            left: 99,
            top: 199,
            right: 102,
            bottom: 202,
        }
    }

    #[test]
    fn scroll_capture_guard_restores_clip_cursor_and_hotkeys_on_normal_drop() {
        let state = Rc::new(RefCell::new(MockScrollState {
            cursor_counter: 2,
            ..Default::default()
        }));

        {
            let guard = ScrollCaptureGuard::acquire_with(
                MockScrollOps(Rc::clone(&state)),
                std::ptr::null_mut(),
                sample_clip(),
            );
            let st = state.borrow();
            assert!(st.clip.is_some());
            assert_eq!(st.cursor_counter, -1);
            assert_eq!(st.hide_calls, 3);
            assert_eq!(st.show_calls, 0);
            assert_eq!(st.registered_hotkeys.len(), 2);
            assert!(st.unregistered_hotkeys.is_empty());
            assert_eq!(guard.atom_esc(), 1);
            assert_eq!(guard.atom_space(), 2);
        }

        let st = state.borrow();
        assert!(st.clip.is_none(), "ClipCursor(null) must be called on drop");
        assert_eq!(st.clip_release_calls, 1);
        assert_eq!(
            st.cursor_counter, 2,
            "ShowCursor(1) must restore the original display counter"
        );
        assert_eq!(
            st.show_calls, st.hide_calls,
            "ShowCursor(1) count must balance every ShowCursor(0) call"
        );
        assert_eq!(st.unregistered_hotkeys, vec![1, 2]);
    }

    #[test]
    fn scroll_capture_guard_restores_resources_on_panic_unwind() {
        let state = Rc::new(RefCell::new(MockScrollState {
            cursor_counter: 1,
            ..Default::default()
        }));

        let res = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let _guard = ScrollCaptureGuard::acquire_with(
                MockScrollOps(Rc::clone(&state)),
                std::ptr::null_mut(),
                sample_clip(),
            );
            assert_eq!(state.borrow().cursor_counter, -1);
            panic!("simulated scroll loop panic");
        }));

        assert!(res.is_err());
        let st = state.borrow();
        assert!(
            st.clip.is_none(),
            "ClipCursor(null) must run on panic unwind"
        );
        assert_eq!(st.clip_release_calls, 1);
        assert_eq!(
            st.cursor_counter, 1,
            "cursor visibility counter must be restored on panic unwind"
        );
        assert_eq!(st.show_calls, st.hide_calls);
        assert_eq!(st.unregistered_hotkeys, vec![1, 2]);
    }

    #[test]
    fn scroll_capture_guard_handles_failed_hotkey_and_partial_acquire_panic() {
        let state = Rc::new(RefCell::new(MockScrollState {
            cursor_counter: 1,
            fail_space_hotkey: true,
            panic_on_hide_call: Some(1),
            ..Default::default()
        }));

        let res = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let _guard = ScrollCaptureGuard::acquire_with(
                MockScrollOps(Rc::clone(&state)),
                std::ptr::null_mut(),
                sample_clip(),
            );
        }));

        assert!(res.is_err());
        let st = state.borrow();
        assert!(st.clip.is_none());
        assert_eq!(st.clip_release_calls, 1);
        assert_eq!(st.hide_calls, 1);
        assert_eq!(st.show_calls, 1);
        assert_eq!(st.cursor_counter, 1);
        assert_eq!(
            st.unregistered_hotkeys,
            vec![1],
            "only successfully registered hotkeys must be unregistered"
        );
    }
}
