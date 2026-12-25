//! Rectangle-capture overlay window + selection state machine (spec 01).
//!
//! One borderless, non-activated window covering the whole virtual
//! desktop, showing the frozen desktop bitmap 1:1. Mouse state machine:
//!   S1 HOVER     full-screen XOR-yellow crosshair follows the cursor
//!   S2 DRAG      rubber band from anchor to cursor
//!   S3 CLICKWAIT click-click: first corner set, waiting for second
//! Keyboard: Esc cancel, Enter/Space accept (or set first corner),
//! arrows move the physical cursor, Tab swaps corners, F1 toggles tips.
//!
//! Deliberate deviations from the original build (see spec 01 §11):
//! - the loupe is fed the cursor position (the build's 0x354/0x358 are
//!   never written, so its loupe is dead — spec marks this a defect);
//! - the rubber band is cropped from a *clean* master copy (§11.8);
//! - tips panels carry hint text in both corners (§11.21, the English
//!   DFM leaves the top-left panel caption-less).

use std::mem;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};

/// Short alias so the window procedure reads like the original's C.
type HdcAlias = windows_sys::Win32::Graphics::Gdi::HDC;
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, DeleteObject, EndPaint, R2_XORPEN, SRCCOPY,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    VK_DOWN, VK_ESCAPE, VK_F1, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExA, DefWindowProcA, DestroyWindow, DispatchMessageA, GetCursorPos,
    GetForegroundWindow, GetMessageA, GetWindowThreadProcessId, LoadCursorA, RegisterClassExA,
    SetCursor, SetForegroundWindow, ShowWindow, TranslateMessage, WindowFromPoint, SW_SHOW,
    WM_CLOSE, WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT,
    WNDCLASSEXA, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::capture::freeze::{DesktopRect, FrozenDesktop};
use crate::capture::tips::{
    draw_tips, make_tips_fonts, monitor_at, place_tips_panels, screen_dpi, update_tips_visibility,
};
use crate::config::ProgramSettings;

/// Result of an accepted capture: 24-bit RGB pixels, top-down, plus the
/// selection rect in desktop coordinates.
pub struct CaptureResult {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<u8>, // width*height*3, BGR order (DIB)
}

// --- state -------------------------------------------------------------

const NOT_SET: i32 = -1;

#[derive(PartialEq, Clone, Copy)]
enum State {
    Dormant,
    Hover,
    Drag,
    ClickWait,
    Done,
}

pub struct Overlay {
    /// Clean copy of the frozen desktop for cropping (spec 01 §11.8:
    /// crop from a clean master, never from the XOR-edited one).
    /// Backed by `master_hbmp`; `master_stride` bytes per row.
    pub master_bits: usize,
    pub master_stride: usize,
    /// What the window displays: a copy of the frozen desktop we can
    /// XOR-draw onto. The DIB section's bit pointer (owned by work_hbmp).
    pub work_bits_ptr: *mut u8,
    pub work_stride: usize,
    work_hbmp: windows_sys::Win32::Graphics::Gdi::HBITMAP,
    pub work_dc: HdcAlias,
    state: State,
    anchor: (i32, i32),
    corner2: (i32, i32),
    crosshair: (i32, i32),
    pub cursor: (i32, i32),
    /// Last drawn rubber-band rect (for erase), NOT_SET.x = none.
    band: (i32, i32, i32, i32),
    /// Size-label rect in work coords, NOT_SET.x = none.
    label_rect: (i32, i32, i32, i32),
    pub tips_visible: bool,
    tips_session_override: bool,
    /// Tips panel state: two 244x359 panels, top-left and bottom-right
    /// of the current monitor (spec 01 §6.1, §2.3).
    pub tips_panel1: TipsPanel,
    pub tips_panel2: TipsPanel,
    /// Monitor index the tips are currently anchored to (spec 01 §6.3).
    pub tips_monitor: i32,
    pub desktop: DesktopRect,
    /// Whether the first WM_PAINT has completed. Drives the `[bench]`
    /// lines on stderr.
    pub painted: bool,
    /// 3-px thick lines at >=192 dpi unless AlwaysThinLines (spec 01 §2.5).
    thick: bool,
    /// `Screen.PixelsPerInch`, cached once (spec 01 §2.5).
    pub dpi: i32,
    /// 8-pt Tahoma for the tips hint lines.
    pub hint_font: windows_sys::Win32::Graphics::Gdi::HFONT,
    /// Clean master as a DIB section, so the loupe can StretchBlt from it.
    pub master_dc: HdcAlias,
    pub master_hbmp: windows_sys::Win32::Graphics::Gdi::HBITMAP,
    result: Option<CaptureResult>,
    hwnd: HWND,
    font: windows_sys::Win32::Graphics::Gdi::HFONT,
}

/// One tips panel: 244x359, positioned at a monitor corner (spec 01 §6.1).
#[derive(Clone, Copy)]
pub struct TipsPanel {
    /// Panel origin in client (= desktop) coords.
    pub left: i32,
    pub top: i32,
    pub visible: bool,
}

impl TipsPanel {
    fn hidden() -> Self {
        TipsPanel {
            left: 0,
            top: 0,
            visible: false,
        }
    }
}

// The live overlay, accessed from the window procedure. Single-threaded by
// construction: the capture runs on the main thread and the window procedure
// only ever fires on that same thread. A `static mut` + raw-pointer access
// pattern would be UB in Rust 2024; a thread-local cell keeps it sound and
// still reachable from `wnd_proc`.
thread_local! {
    static OVERLAY: std::cell::UnsafeCell<Option<Box<Overlay>>> =
        const { std::cell::UnsafeCell::new(None) };
}

/// Run `f` with mutable access to the live overlay, if any.
fn with_overlay<R>(f: impl FnOnce(&mut Overlay) -> R) -> Option<R> {
    OVERLAY.with(|cell| {
        // Safety: see the thread_local comment above.
        let ov = unsafe { &mut *cell.get() };
        ov.as_mut().map(|o| f(o))
    })
}

impl Overlay {
    /// The clean master as a slice (24-bit, `master_stride` per row).
    ///
    /// # Safety
    /// The pointer comes from a DIB section we own and outlive this call.
    pub unsafe fn master_slice(&self) -> &[u8] {
        let Ok(h) = usize::try_from(self.desktop.height) else {
            return &[];
        };
        let Some(len) = self.master_stride.checked_mul(h) else {
            return &[];
        };
        if self.master_bits == 0 || len == 0 {
            return &[];
        }
        std::slice::from_raw_parts(self.master_bits as *const u8, len)
    }
}

/// Run the rectangle capture. Returns the cropped result or None.
pub fn run(settings: &ProgramSettings) -> Option<CaptureResult> {
    let t0 = std::time::Instant::now();
    let include_cursor = settings.display_mouse_cursor.unwrap_or(false);
    let frozen = match FrozenDesktop::grab(include_cursor) {
        Some(f) => f,
        None => {
            crate::capture::note_capture_failure("freeze desktop snapshot failed");
            return None;
        }
    };
    let t_freeze = t0.elapsed();

    let desktop = frozen.rect;

    unsafe {
        let t_master = std::time::Instant::now();
        // Master: a clean DIB section holding the frozen desktop. Kept as
        // a DIB (not a Vec) so the tips loupe can StretchBlt straight out
        // of it, and so cropping reads through one pointer.
        let Some(master_dib) =
            crate::win32_gdi::DibSection::new_24_top_down(desktop.width, desktop.height)
        else {
            crate::capture::note_capture_failure("create master DIB section failed");
            return None;
        };
        let master_stride = master_dib.stride();
        master_dib.copy_rows_from(frozen.bits, frozen.stride);
        eprintln!(
            "[bench] master dib+copy {} us",
            t_master.elapsed().as_micros()
        );

        // Work DIB: a second copy of the master that we XOR-draw onto.
        // Two bitmaps is what the original keeps (master + work); the
        // crop always reads the master so a stray XOR can never leak into
        // the delivered image (spec 01 §11.8).
        let Some(work_dib) =
            crate::win32_gdi::DibSection::new_24_top_down(desktop.width, desktop.height)
        else {
            crate::capture::note_capture_failure("create work DIB section failed");
            return None;
        };
        work_dib.copy_rows_from(master_dib.bits(), master_stride);
        eprintln!(
            "[bench] work dib+copy {} us",
            t_master.elapsed().as_micros()
        );
        let (master_hbmp, master_dc, master_bits) = master_dib.into_raw();
        let (work_hbmp, work_dc, work_bits) = work_dib.into_raw();

        // Fonts: DFM authored at 96 dpi with Font.Height=-11 (Tahoma 8pt);
        // every metric is MulDiv'd by PixelsPerInch/96 (spec 01 §2.5).
        let dpi = screen_dpi();
        let font = crate::win32_gdi::create_dpi_font(dpi, 11, 400, b"Tahoma\0");
        let (hint_font, readout_font) = make_tips_fonts(dpi);
        if !readout_font.is_null() {
            DeleteObject(readout_font as _);
        }

        let mut ov = Box::new(Overlay {
            master_bits: master_bits as usize,
            master_stride,
            master_dc,
            master_hbmp,
            work_bits_ptr: work_bits,
            work_stride: master_stride,
            work_hbmp,
            work_dc,
            state: State::Dormant,
            anchor: (NOT_SET, NOT_SET),
            corner2: (NOT_SET, NOT_SET),
            crosshair: (NOT_SET, NOT_SET),
            cursor: (NOT_SET, NOT_SET),
            band: (NOT_SET, NOT_SET, NOT_SET, NOT_SET),
            label_rect: (NOT_SET, NOT_SET, NOT_SET, NOT_SET),
            tips_visible: false,
            tips_session_override: false,
            tips_panel1: TipsPanel::hidden(),
            tips_panel2: TipsPanel::hidden(),
            tips_monitor: -1,
            desktop,
            painted: false,
            thick: false, // set below after DPI query
            dpi,
            hint_font,
            result: None,
            hwnd: std::ptr::null_mut(),
            font,
        });

        // Thick-line mode: >=192 dpi AND not AlwaysThinLines (spec 01 §2.5).
        let always_thin = settings.always_thin_lines.unwrap_or(false);
        ov.thick = ov.dpi >= 192 && !always_thin;

        // Tips master switch: TipsOnRectangle (fsc.db default true) ANDed
        // with a persistent switch; F1 flips the session copy.
        let tips_master = settings.tips_on_rectangle.unwrap_or(true);
        ov.tips_visible = tips_master;

        // Initial tips placement: monitor under the cursor (spec 01 §2.3).
        // Single monitor -> that monitor; multi -> cursor's monitor.
        {
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            let mon = monitor_at(pt.x, pt.y);
            ov.tips_monitor = mon.index;
            place_tips_panels(&mut ov, &mon);
        }

        OVERLAY.with(|cell| {
            // Safety: single-threaded, see thread_local comment.
            *cell.get() = Some(ov);
        });

        eprintln!("[bench] freeze {} us", t_freeze.as_micros());
        let t_shown = std::time::Instant::now();
        let ran = create_and_run_overlay(t_shown);

        let box_ = OVERLAY.with(|cell| {
            // Safety: single-threaded, see thread_local comment.
            (*cell.get()).take()
        });
        match box_ {
            Some(mut ov) => {
                let r = ov.result.take();
                destroy_overlay_resources(&mut ov);
                if ran {
                    r
                } else {
                    None
                }
            }
            None => None,
        }
    }
}

fn destroy_overlay_resources(ov: &mut Overlay) {
    unsafe {
        if !ov.font.is_null() {
            DeleteObject(ov.font as _);
        }
        if !ov.hint_font.is_null() {
            DeleteObject(ov.hint_font as _);
        }
        if !ov.master_dc.is_null() {
            windows_sys::Win32::Graphics::Gdi::DeleteDC(ov.master_dc);
        }
        if !ov.master_hbmp.is_null() {
            windows_sys::Win32::Graphics::Gdi::DeleteObject(ov.master_hbmp as _);
        }
        if !ov.work_dc.is_null() {
            windows_sys::Win32::Graphics::Gdi::DeleteDC(ov.work_dc);
        }
        if !ov.work_hbmp.is_null() {
            windows_sys::Win32::Graphics::Gdi::DeleteObject(ov.work_hbmp as _);
        }
    }
}

// --- window creation and message loop ----------------------------------

fn create_and_run_overlay(t_start: std::time::Instant) -> bool {
    unsafe {
        let class_name = b"FSCaptureRectOverlay\0";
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
            crate::capture::note_capture_failure("register rectangle overlay window class failed");
            return false;
        }

        let d = with_overlay(|o| o.desktop).expect("overlay missing");
        let hwnd = CreateWindowExA(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class_name.as_ptr() as *const u8,
            b"FSCaptureRect\0".as_ptr() as *const u8,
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
            crate::capture::note_capture_failure("create rectangle overlay window failed");
            return false;
        }
        with_overlay(|o| o.hwnd = hwnd).expect("overlay missing");

        // Custom cross cursor (original uses resource 1780; the system
        // cross cursor is the closest built-in equivalent).
        let cross = LoadCursorA(
            std::ptr::null_mut(),
            windows_sys::Win32::UI::WindowsAndMessaging::OCR_CROSS as *const u8,
        );
        if !cross.is_null() {
            SetCursor(cross);
        }

        ShowWindow(hwnd, SW_SHOW);

        // Force-foreground loop (spec 01 §2.1: poll WindowFromPoint at the
        // window's bottom-right corner, <=1000 ms, pumping messages).
        force_foreground(hwnd, d);
        eprintln!(
            "[bench] window shown + foreground {} us",
            t_start.elapsed().as_micros()
        );

        // Activate now: crosshair appears before the first real move.
        // Guard against `State::Done` in case Esc/WM_CLOSE arrived during
        // `force_foreground`'s message pump.
        with_overlay(|o| {
            if o.state == State::Dormant {
                o.state = State::Hover;
                let mut pt = POINT { x: 0, y: 0 };
                GetCursorPos(&mut pt);
                o.cursor = (pt.x - d.left, pt.y - d.top);
            }
        })
        .expect("overlay missing");

        // Message loop.
        let mut msg = mem::zeroed();
        loop {
            if with_overlay(|o| o.state == State::Done).unwrap_or(false) {
                break;
            }
            let r = GetMessageA(&mut msg, std::ptr::null_mut(), 0, 0);
            if r <= 0 {
                break;
            }
            TranslateMessage(&msg);
            DispatchMessageA(&msg);
            if with_overlay(|o| o.state == State::Done).unwrap_or(false) {
                break;
            }
        }
        DestroyWindow(hwnd);
        true
    }
}

/// Force-foreground loop (spec 01 §2.1, `0x88b6d8`): poll
/// WindowFromPoint at the overlay's top-left corner until it returns
/// our handle, <=1000 ms, pumping messages (attaching to the foreground
/// thread's input queue so SetForegroundWindow succeeds).
unsafe fn force_foreground(hwnd: HWND, d: DesktopRect) {
    let fg = GetForegroundWindow();
    let fg_tid = GetWindowThreadProcessId(fg, std::ptr::null_mut());
    let my_tid = windows_sys::Win32::System::Threading::GetCurrentThreadId();
    if fg_tid != 0 && fg_tid != my_tid {
        windows_sys::Win32::System::Threading::AttachThreadInput(my_tid, fg_tid, 1);
    }

    let start = windows_sys::Win32::System::SystemInformation::GetTickCount();
    let mut msg = mem::zeroed();
    loop {
        if with_overlay(|o| o.state == State::Done).unwrap_or(false) {
            break;
        }
        let pt = POINT {
            x: d.left + 5,
            y: d.top + 5,
        };
        if WindowFromPoint(pt) == hwnd {
            break;
        }
        if windows_sys::Win32::System::SystemInformation::GetTickCount() - start > 1000 {
            break;
        }
        // Pump messages to keep the UI responsive.
        if windows_sys::Win32::UI::WindowsAndMessaging::PeekMessageA(
            &mut msg,
            std::ptr::null_mut(),
            0,
            0,
            1, /* PM_REMOVE */
        ) != 0
        {
            TranslateMessage(&msg);
            DispatchMessageA(&msg);
        }
    }
    if !with_overlay(|o| o.state == State::Done).unwrap_or(false) {
        SetForegroundWindow(hwnd);
    }
    if fg_tid != 0 && fg_tid != my_tid {
        windows_sys::Win32::System::Threading::AttachThreadInput(my_tid, fg_tid, 0);
    }
}

// --- window procedure ---------------------------------------------------

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(()) = with_overlay(|_| ()) else {
        return DefWindowProcA(hwnd, msg, wp, lp);
    };
    match msg {
        WM_PAINT => {
            with_overlay(|ov| handle_paint(ov));
            0
        }
        WM_MOUSEMOVE => {
            let x = (lp & 0xFFFF) as u16 as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as u16 as i16 as i32;
            with_overlay(|ov| handle_mouse_move(ov, x, y));
            0
        }
        WM_LBUTTONDOWN => {
            let x = (lp & 0xFFFF) as u16 as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as u16 as i16 as i32;
            with_overlay(|ov| handle_mouse_down(ov, x, y));
            0
        }
        WM_LBUTTONUP => {
            let x = (lp & 0xFFFF) as u16 as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as u16 as i16 as i32;
            with_overlay(|ov| handle_mouse_up(ov, x, y));
            0
        }
        WM_KEYDOWN => {
            let should_destroy = with_overlay(|ov| handle_key_down(ov, wp as u16)).unwrap_or(false);
            if should_destroy {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_DESTROY => {
            with_overlay(|ov| ov.state = State::Done);
            // Deliberately **no** `PostQuitMessage` here. The overlay runs
            // its message loop nested inside the shell's WM_HOTKEY
            // dispatch, and that loop exits on the `State::Done` flag, not
            // on WM_QUIT. Posting a quit leaves one sitting in the thread
            // queue, and the *next* loop on this thread — the preview
            // window's — then dequeues it on its first `GetMessageA` and
            // returns without ever showing a window. That is exactly how
            // "capture, then the preview flashes and vanishes" happened.
            //
            // Safe to omit: every path that sets `State::Done` does so
            // inside a dispatched message, so the loop always gets a
            // chance to see the flag before it blocks again.
            0
        }
        WM_CLOSE => {
            // Esc path: cancel (result stays None).
            with_overlay(|ov| ov.state = State::Done);
            DestroyWindow(hwnd);
            0
        }
        _ => DefWindowProcA(hwnd, msg, wp, lp),
    }
}

// --- mouse state machine (spec 01 §3) -----------------------------------

unsafe fn handle_mouse_move(ov: &mut Overlay, x: i32, y: i32) {
    if ov.state == State::Dormant || ov.state == State::Done {
        return;
    }
    ov.cursor = (x, y);
    // Spec 01 §3.3: hover mode repaints immediately; drag mode is
    // throttled to 20 ms by the original's timer. We redraw every move
    // (the work is a few blits; the 20 ms coalescing was a Delphi
    // TTimer artifact, not user-visible behaviour).
    update_tick(ov);
}

unsafe fn handle_mouse_down(ov: &mut Overlay, x: i32, y: i32) {
    if ov.state == State::Dormant || ov.state == State::Done {
        return;
    }
    if ov.state == State::ClickWait {
        // Second click of click-click: record corner2 here, finish on
        // WM_LBUTTONUP (spec 01 §3.3) so the release does not leak to
        // the underlying window.
        ov.corner2 = (x, y);
        return;
    }
    if ov.anchor.0 == NOT_SET {
        ov.anchor = (x, y);
        ov.corner2 = (NOT_SET, NOT_SET);
        ov.state = State::Drag;
    }
}

unsafe fn handle_mouse_up(ov: &mut Overlay, x: i32, y: i32) {
    if ov.state == State::Dormant || ov.state == State::Done {
        return;
    }
    if ov.anchor.0 == NOT_SET {
        return;
    }
    // Spec 01 §3.3: press+release on the same pixel in Drag does NOT
    // accept; the gesture becomes click-click (S3).
    if ov.state == State::Drag && ov.anchor.0 == x && ov.anchor.1 == y {
        ov.corner2 = (NOT_SET, NOT_SET);
        ov.state = State::ClickWait;
        return;
    }
    ov.corner2 = (x, y);
    finish_selection(ov);
}

/// Normalise and accept the current selection (spec 01 §8).
unsafe fn finish_selection(ov: &mut Overlay) {
    let (ax, ay) = ov.anchor;
    let (bx, by) = ov.corner2;
    if ax == NOT_SET || bx == NOT_SET {
        return;
    }
    // Crop from the CLEAN master, not the XOR-edited work copy
    // (spec 01 §11.8: a rewrite should crop from a clean master).
    if let Some((left, top, w, h, pixels)) =
        crop_rect(ov.master_slice(), ov.master_stride, ax, ay, bx, by)
    {
        ov.result = Some(CaptureResult {
            left: ov.desktop.left + left,
            top: ov.desktop.top + top,
            width: w,
            height: h,
            pixels,
        });
        ov.state = State::Done;
    }
}

/// Pure selection normalisation + crop (spec 01 §8.4).
///
/// Given two corner points in master-buffer coordinates, normalise to
/// (L,T,R,B), compute the inclusive size (+1 each axis), and copy the
/// rectangle out of `master` (24-bit, `stride` bytes per row) into a
/// fresh top-down BGR buffer. Returns (left, top, width, height, pixels)
/// or None when the corners are unset or the rect is empty.
fn crop_rect(
    master: &[u8],
    stride: usize,
    ax: i32,
    ay: i32,
    bx: i32,
    by: i32,
) -> Option<(i32, i32, i32, i32, Vec<u8>)> {
    if ax == NOT_SET || bx == NOT_SET {
        return None;
    }
    let left = ax.min(bx);
    let top = ay.min(by);
    let right = ax.max(bx);
    let bottom = ay.max(by);
    if left < 0 || top < 0 {
        return None;
    }
    let w = right.checked_sub(left)?.checked_add(1)?;
    let h = bottom.checked_sub(top)?.checked_add(1)?;
    if w <= 0 || h <= 0 {
        return None;
    }
    let w_us = usize::try_from(w).ok()?;
    let h_us = usize::try_from(h).ok()?;
    let left_us = usize::try_from(left).ok()?;
    let top_us = usize::try_from(top).ok()?;
    let row_bytes = w_us.checked_mul(3)?;
    let x_bytes = left_us.checked_mul(3)?;
    if x_bytes.checked_add(row_bytes)? > stride {
        return None;
    }
    let total_bytes = row_bytes.checked_mul(h_us)?;
    let mut pixels = vec![0u8; total_bytes];
    for row in 0..h_us {
        let start = top_us
            .checked_add(row)?
            .checked_mul(stride)?
            .checked_add(x_bytes)?;
        let end = start.checked_add(row_bytes)?;
        let src = master.get(start..end)?;
        let dst_start = row.checked_mul(row_bytes)?;
        let dst_end = dst_start.checked_add(row_bytes)?;
        pixels[dst_start..dst_end].copy_from_slice(src);
    }
    Some((left, top, w, h, pixels))
}

/// Validated, clamped 24-bpp DIB sub-rectangle copy parameters guaranteed to
/// stay within both source and destination buffer bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ClampedCopy24 {
    x_bytes: usize,
    top: usize,
    row_bytes: usize,
    height: usize,
}

/// Clamp a signed inclusive rectangle `(l, t, r, b)` to a `buf_w x buf_h`
/// 24-bpp DIB and validate that every copied row stays within `src_stride`,
/// `dst_stride`, and both full buffer byte extents without overflow.
#[allow(clippy::too_many_arguments)]
fn clamp_copy_rect_24bpp(
    l: i32,
    t: i32,
    r: i32,
    b: i32,
    buf_w: i32,
    buf_h: i32,
    src_stride: usize,
    dst_stride: usize,
) -> Option<ClampedCopy24> {
    if buf_w <= 0 || buf_h <= 0 || r < l || b < t {
        return None;
    }
    let max_x = buf_w - 1;
    let max_y = buf_h - 1;
    if r < 0 || b < 0 || l > max_x || t > max_y {
        return None;
    }
    let cl = l.clamp(0, max_x);
    let ct = t.clamp(0, max_y);
    let cr = r.clamp(0, max_x);
    let cb = b.clamp(0, max_y);
    if cr < cl || cb < ct {
        return None;
    }
    let w = usize::try_from(cr.checked_sub(cl)?.checked_add(1)?).ok()?;
    let h = usize::try_from(cb.checked_sub(ct)?.checked_add(1)?).ok()?;
    let top = usize::try_from(ct).ok()?;
    let left = usize::try_from(cl).ok()?;
    let buf_h_us = usize::try_from(buf_h).ok()?;
    let x_bytes = left.checked_mul(3)?;
    let row_bytes = w.checked_mul(3)?;
    let row_end = x_bytes.checked_add(row_bytes)?;
    if row_end > src_stride || row_end > dst_stride {
        return None;
    }
    // Verify total buffer byte sizes and last row offsets do not overflow.
    let src_total = buf_h_us.checked_mul(src_stride)?;
    let dst_total = buf_h_us.checked_mul(dst_stride)?;
    let last_row = top.checked_add(h)?.checked_sub(1)?;
    if last_row.checked_mul(src_stride)?.checked_add(row_end)? > src_total {
        return None;
    }
    if last_row.checked_mul(dst_stride)?.checked_add(row_end)? > dst_total {
        return None;
    }
    Some(ClampedCopy24 {
        x_bytes,
        top,
        row_bytes,
        height: h,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a tiny 4x3 master with known pixel values (BGR order).
    fn sample_master() -> (Vec<u8>, usize) {
        let stride = 4 * 3; // 4 px wide, 24-bit
        let mut v = vec![0u8; stride * 3];
        for y in 0..3 {
            for x in 0..4 {
                let i = y * stride + x * 3;
                v[i] = (x * 10) as u8; // B
                v[i + 1] = (y * 10) as u8; // G
                v[i + 2] = ((x + y) * 10) as u8; // R
            }
        }
        (v, stride)
    }

    #[test]
    fn crop_normalises_reversed_corners() {
        let (m, s) = sample_master();
        // Corners given in reverse order: (3,2) then (1,0).
        let (l, t, w, h, px) = crop_rect(&m, s, 3, 2, 1, 0).expect("crop failed");
        assert_eq!((l, t, w, h), (1, 0, 3, 3));
        assert_eq!(px.len(), 3 * 3 * 3);
        // Top-left of the crop is master (1,0): B=10 G=0 R=10.
        assert_eq!(&px[0..3], &[10, 0, 10]);
    }

    #[test]
    fn crop_is_inclusive_plus_one() {
        let (m, s) = sample_master();
        // Single pixel: (2,1) to (2,1) -> 1x1.
        let (_, _, w, h, px) = crop_rect(&m, s, 2, 1, 2, 1).expect("crop failed");
        assert_eq!((w, h), (1, 1));
        assert_eq!(px.len(), 3);
        // master (2,1): B=20 G=10 R=30.
        assert_eq!(&px[0..3], &[20, 10, 30]);
    }

    #[test]
    fn crop_rejects_unset_corner() {
        let (m, s) = sample_master();
        assert!(crop_rect(&m, s, NOT_SET, 0, 1, 1).is_none());
        assert!(crop_rect(&m, s, 0, 0, NOT_SET, 1).is_none());
    }

    #[test]
    fn crop_full_buffer_round_trips() {
        let (m, s) = sample_master();
        let (_, _, w, h, px) = crop_rect(&m, s, 0, 0, 3, 2).expect("crop failed");
        assert_eq!((w, h), (4, 3));
        assert_eq!(px, m); // entire buffer, row-for-row
    }

    #[test]
    fn crop_rejects_negative_coordinates_and_short_stride() {
        let (m, s) = sample_master();
        assert!(crop_rect(&m, s, -2, 0, 1, 1).is_none());
        assert!(crop_rect(&m, s, 0, -1, 1, 1).is_none());
        // Stride too narrow for requested width (4 px = 12 bytes, stride = 9).
        assert!(crop_rect(&m, 9, 0, 0, 3, 1).is_none());
    }

    #[test]
    fn clamp_copy_rect_clamps_negative_and_oversized_bounds() {
        // Simulates label_rect = (lx - 2, ly - 2, ...) when lx = 0, ly = 0.
        let plan = clamp_copy_rect_24bpp(-2, -2, 10, 8, 8, 6, 24, 24)
            .expect("clamped rect should be valid");
        assert_eq!(
            plan,
            ClampedCopy24 {
                x_bytes: 0,
                top: 0,
                row_bytes: 8 * 3,
                height: 6,
            }
        );
    }

    #[test]
    fn clamp_copy_rect_rejects_invalid_dimensions_offscreen_and_small_stride() {
        // Non-positive buffer dimensions.
        assert!(clamp_copy_rect_24bpp(0, 0, 1, 1, 0, 10, 32, 32).is_none());
        assert!(clamp_copy_rect_24bpp(0, 0, 1, 1, 10, -5, 32, 32).is_none());
        // Completely outside buffer.
        assert!(clamp_copy_rect_24bpp(-10, -10, -1, -1, 10, 10, 32, 32).is_none());
        assert!(clamp_copy_rect_24bpp(10, 0, 15, 5, 10, 10, 32, 32).is_none());
        // Inverted rect.
        assert!(clamp_copy_rect_24bpp(5, 2, 3, 4, 10, 10, 32, 32).is_none());
        // Stride smaller than clamped row extent.
        assert!(clamp_copy_rect_24bpp(0, 0, 3, 1, 10, 10, 9, 32).is_none());
        assert!(clamp_copy_rect_24bpp(0, 0, 3, 1, 10, 10, 32, 9).is_none());
    }

    #[test]
    fn crosshair_strips_geometry_corners_and_center() {
        let desktops = [(1920, 1080), (3840, 2160), (7680, 1600)];
        for &(w, h) in &desktops {
            let points = [
                (0, 0),
                (w - 1, 0),
                (0, h - 1),
                (w - 1, h - 1),
                (w / 2, h / 2),
            ];
            for &(x, y) in &points {
                for pw in [1, 3] {
                    let half = pw / 2;
                    let [hline, vline] = crosshair_strips(x, y, w, h, pw);
                    assert_eq!(hline, Rect::from_ltrb(0, y - half, w - 1, y + half));
                    assert_eq!(vline, Rect::from_ltrb(x - half, 0, x + half, h - 1));
                    assert_eq!(hline.width(), w);
                    assert_eq!(hline.height(), pw);
                    assert_eq!(vline.width(), pw);
                    assert_eq!(vline.height(), h);

                    // Inflated + clamped strips must stay strictly within desktop bounds.
                    for mut strip in [hline, vline] {
                        strip.inflate(2);
                        strip.clamp_to(w, h);
                        assert!(!strip.is_empty());
                        assert!(strip.l >= 0 && strip.r < w);
                        assert!(strip.t >= 0 && strip.b < h);
                    }
                }
            }
        }
    }

    #[test]
    fn hover_crosshair_strips_cover_under_one_percent_on_7680x1600() {
        let (w, h) = (7680, 1600);
        let desktop_pixels = (w as u64) * (h as u64);
        let positions = [
            ((0, 0), (w - 1, h - 1)),
            ((w / 2, h / 2), (w / 2 + 10, h / 2 + 10)),
            ((100, 200), (7000, 1400)),
        ];

        for &(old_pos, new_pos) in &positions {
            let old_strips = crosshair_strips(old_pos.0, old_pos.1, w, h, 1);
            let new_strips = crosshair_strips(new_pos.0, new_pos.1, w, h, 1);

            let mut total_pixels: u64 = 0;
            for mut strip in [old_strips[0], old_strips[1], new_strips[0], new_strips[1]] {
                strip.inflate(2);
                strip.clamp_to(w, h);
                assert!(!strip.is_empty());
                assert!(strip.l >= 0 && strip.r < w);
                assert!(strip.t >= 0 && strip.b < h);
                total_pixels += (strip.width() as u64) * (strip.height() as u64);
            }

            // Old + new inflated 1px strips on 7680x1600 are at most 92,800 px (< 0.76% of 12,288,000 px).
            assert!(
                total_pixels <= 92_800,
                "expected <= 92,800 blitted pixels, got {total_pixels}"
            );
            assert!(
                total_pixels * 100 < desktop_pixels,
                "expected < 1% desktop coverage, got {total_pixels} / {desktop_pixels}"
            );
        }
    }
}

// --- update tick (spec 01 §3.4) -----------------------------------------

unsafe fn update_tick(ov: &mut Overlay) {
    if ov.state == State::Dormant || ov.state == State::Done {
        return;
    }
    let (cx, cy) = ov.cursor;
    let mut dirty_rects = [Rect::INVALID; 5];
    let count = if ov.anchor.0 == NOT_SET {
        // ---- HOVER: full-screen crosshair ----
        let mut n = 0;
        if ov.crosshair.0 != NOT_SET {
            let old = ov.crosshair;
            let [h, v] = draw_crosshair(ov, old.0, old.1);
            dirty_rects[n] = h;
            dirty_rects[n + 1] = v;
            n += 2;
        }
        ov.crosshair = (cx, cy);
        let [h, v] = draw_crosshair(ov, cx, cy);
        dirty_rects[n] = h;
        dirty_rects[n + 1] = v;
        n + 2
    } else {
        // ---- SELECTION: rubber band + size label ----
        let mut dirty = Rect::INVALID;
        // Erase the previous band and label from the work copy.
        if ov.band.0 != NOT_SET {
            let b = ov.band;
            dirty.union(Rect::from_ltrb(b.0, b.1, b.2, b.3));
            draw_band_rect(ov, b.0, b.1, b.2, b.3); // XOR off
            ov.band = (NOT_SET, NOT_SET, NOT_SET, NOT_SET);
        }
        if ov.label_rect.0 != NOT_SET {
            let lr = ov.label_rect;
            dirty.union(Rect::from_ltrb(lr.0, lr.1, lr.2, lr.3));
            restore_label_area(ov);
        }
        ov.corner2 = (cx, cy);
        let (ax, ay) = ov.anchor;
        let (bx, by) = ov.corner2;
        let l = ax.min(bx);
        let t = ay.min(by);
        let r = ax.max(bx);
        let b = ay.max(by);
        ov.band = (l, t, r, b);
        draw_size_label(ov);
        if ov.label_rect.0 != NOT_SET {
            let lr = ov.label_rect;
            dirty.union(Rect::from_ltrb(lr.0, lr.1, lr.2, lr.3));
        }
        draw_band_rect(ov, l, t, r, b);
        dirty.union(Rect::from_ltrb(l, t, r, b));
        dirty_rects[0] = dirty;
        1
    };

    // Tips panels follow the cursor's monitor; their loupe tracks the
    // cursor, so they are dirty on every tick too.
    let mut tips_dirty = update_tips(ov);
    draw_tips(ov, &mut tips_dirty);
    dirty_rects[count] = tips_dirty;

    // Spec 01 §3.4: inflate each dirty rect by 2, clamp, then blit.
    flush_rects(ov, &dirty_rects[..=count]);
}

/// Horizontal and vertical strips touched by the crosshair through (x, y).
/// Kept separate so flushing does not union orthogonal full-span strips
/// into the entire desktop rectangle.
fn crosshair_strips(x: i32, y: i32, w: i32, h: i32, pw: i32) -> [Rect; 2] {
    let half = (pw / 2).max(0);
    let hline = Rect::from_ltrb(0, y - half, w - 1, y + half);
    let vline = Rect::from_ltrb(x - half, 0, x + half, h - 1);
    [hline, vline]
}

// --- drawing (spec 01 §3.6) ----------------------------------------------

fn pen_width(ov: &Overlay) -> i32 {
    if ov.thick {
        3
    } else {
        1
    }
}

/// XOR-yellow crosshair through (x, y), full desktop span (spec 01 §3.6:
/// pen is `pmXor`, colour clYellow, width 1 or 3). Calling it twice with
/// the same coordinates erases it.
unsafe fn draw_crosshair(ov: &Overlay, x: i32, y: i32) -> [Rect; 2] {
    if x == NOT_SET {
        return [Rect::INVALID; 2];
    }
    let pw = pen_width(ov);
    let yellow = 0x00FFFFu32; // COLORREF: yellow = R255 G255 B0
    crate::win32_gdi::with_xor_pen(ov.work_dc, pw, yellow, |dc| {
        windows_sys::Win32::Graphics::Gdi::MoveToEx(dc, 0, y, std::ptr::null_mut());
        windows_sys::Win32::Graphics::Gdi::LineTo(dc, ov.desktop.width - 1, y);
        windows_sys::Win32::Graphics::Gdi::MoveToEx(dc, x, 0, std::ptr::null_mut());
        windows_sys::Win32::Graphics::Gdi::LineTo(dc, x, ov.desktop.height - 1);
    });

    crosshair_strips(x, y, ov.desktop.width, ov.desktop.height, pw)
}

/// XOR-yellow rubber-band rectangle (spec 01 §3.6 `DrawRubberBand`:
/// four MoveTo/LineTo segments, no fill, brush style bsClear).
unsafe fn draw_band_rect(ov: &Overlay, l: i32, t: i32, r: i32, b: i32) {
    if l == NOT_SET {
        return;
    }
    let yellow = 0x00FFFFu32;
    crate::win32_gdi::with_xor_pen(ov.work_dc, pen_width(ov), yellow, |dc| {
        windows_sys::Win32::Graphics::Gdi::MoveToEx(dc, l, t, std::ptr::null_mut());
        windows_sys::Win32::Graphics::Gdi::LineTo(dc, r, t);
        windows_sys::Win32::Graphics::Gdi::LineTo(dc, r, b);
        windows_sys::Win32::Graphics::Gdi::LineTo(dc, l, b);
        windows_sys::Win32::Graphics::Gdi::LineTo(dc, l, t);
    });
}

/// Restore the label area from the clean master.
unsafe fn restore_label_area(ov: &mut Overlay) {
    let (l, t, r, b) = ov.label_rect;
    ov.label_rect = (NOT_SET, NOT_SET, NOT_SET, NOT_SET);
    if l == NOT_SET || ov.master_bits == 0 || ov.work_bits_ptr.is_null() {
        return;
    }
    let Some(plan) = clamp_copy_rect_24bpp(
        l,
        t,
        r,
        b,
        ov.desktop.width,
        ov.desktop.height,
        ov.master_stride,
        ov.work_stride,
    ) else {
        return;
    };
    // Copy master pixels back into the work DIB (offsets validated by plan).
    let src_base = ov.master_bits as *const u8;
    for row in 0..plan.height {
        let y = plan.top + row;
        let src = src_base.add(y * ov.master_stride + plan.x_bytes);
        let dst = ov.work_bits_ptr.add(y * ov.work_stride + plan.x_bytes);
        std::ptr::copy_nonoverlapping(src, dst, plan.row_bytes);
    }
}

/// Size label: "W x H" outside the selection, pale-yellow background,
/// grey drop shadow (spec 01 §6.5).
unsafe fn draw_size_label(ov: &mut Overlay) {
    let (l, t, r, b) = ov.band;
    if l == NOT_SET {
        return;
    }
    let text = format!("{} x {}", r - l + 1, b - t + 1);
    let bytes = text.as_bytes();

    let dc = ov.work_dc;
    let old_font = windows_sys::Win32::Graphics::Gdi::SelectObject(dc, ov.font as _);
    let mut sz = windows_sys::Win32::Foundation::SIZE { cx: 0, cy: 0 };
    windows_sys::Win32::Graphics::Gdi::GetTextExtentPoint32A(
        dc,
        bytes.as_ptr() as *const u8,
        bytes.len() as i32,
        &mut sz,
    );
    let tw = sz.cx;
    let th = sz.cy;

    // Place 15 px outside a corner, flipping inside when it would
    // overflow the bitmap (spec 01 §6.5).
    let mut lx = r + 15 + 1;
    let mut ly = t;
    if lx + tw >= ov.desktop.width {
        lx = l - 15 - tw;
    }
    if lx < 0 {
        lx = 0;
    }
    if ly + th >= ov.desktop.height {
        ly = ov.desktop.height - th - 1;
    }
    if ly < 0 {
        ly = 0;
    }

    // Opaque pale-yellow background ($AFFFFF).
    let bg = windows_sys::Win32::Graphics::Gdi::CreateSolidBrush(0xAFFFFFu32);
    let rect = windows_sys::Win32::Foundation::RECT {
        left: lx - 1,
        top: ly - 1,
        right: lx + tw + 1,
        bottom: ly + th + 1,
    };
    windows_sys::Win32::Graphics::Gdi::FillRect(dc, &rect, bg);
    windows_sys::Win32::Graphics::Gdi::DeleteObject(bg as _);

    // Text in dark blue.
    let old_text = windows_sys::Win32::Graphics::Gdi::SetTextColor(dc, 0x4D1100u32);
    let old_bk = windows_sys::Win32::Graphics::Gdi::SetBkMode(dc, 2 /* OPAQUE */);
    windows_sys::Win32::Graphics::Gdi::TextOutA(
        dc,
        lx,
        ly,
        bytes.as_ptr() as *const u8,
        bytes.len() as i32,
    );
    windows_sys::Win32::Graphics::Gdi::SetBkMode(dc, old_bk);
    windows_sys::Win32::Graphics::Gdi::SetTextColor(dc, old_text);

    // Grey drop shadow on bottom/right (1 px).
    let grey = windows_sys::Win32::Graphics::Gdi::CreatePen(0, 1, 0x969696u32);
    let old_pen = windows_sys::Win32::Graphics::Gdi::SelectObject(dc, grey as _);
    windows_sys::Win32::Graphics::Gdi::MoveToEx(dc, lx - 1, ly + th, std::ptr::null_mut());
    windows_sys::Win32::Graphics::Gdi::LineTo(dc, lx + tw, ly + th);
    windows_sys::Win32::Graphics::Gdi::LineTo(dc, lx + tw, ly - 1);
    windows_sys::Win32::Graphics::Gdi::SelectObject(dc, old_pen);
    windows_sys::Win32::Graphics::Gdi::DeleteObject(grey as _);

    windows_sys::Win32::Graphics::Gdi::SelectObject(dc, old_font);
    ov.label_rect = (lx - 2, ly - 2, lx + tw + 2, ly + th + 2);
}

/// An axis-aligned rectangle in client (= desktop-relative) coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub l: i32,
    pub t: i32,
    pub r: i32,
    pub b: i32,
}

impl Rect {
    pub const INVALID: Rect = Rect {
        l: i32::MAX,
        t: i32::MAX,
        r: i32::MIN,
        b: i32::MIN,
    };

    pub fn is_empty(&self) -> bool {
        self.r < self.l || self.b < self.t
    }

    pub fn union(&mut self, o: Rect) {
        if o.is_empty() {
            return;
        }
        if self.is_empty() {
            *self = o;
            return;
        }
        self.l = self.l.min(o.l);
        self.t = self.t.min(o.t);
        self.r = self.r.max(o.r);
        self.b = self.b.max(o.b);
    }

    pub fn inflate(&mut self, n: i32) {
        if self.is_empty() {
            return;
        }
        self.l -= n;
        self.t -= n;
        self.r += n;
        self.b += n;
    }

    /// Clamp to a bitmap of `w` x `h`; collapses to empty when outside.
    pub fn clamp_to(&mut self, w: i32, h: i32) {
        if self.is_empty() {
            return;
        }
        self.l = self.l.clamp(0, w.saturating_sub(1));
        self.t = self.t.clamp(0, h.saturating_sub(1));
        self.r = self.r.clamp(0, w.saturating_sub(1));
        self.b = self.b.clamp(0, h.saturating_sub(1));
        if self.r < self.l || self.b < self.t {
            *self = Rect::INVALID;
        }
    }

    pub fn width(&self) -> i32 {
        self.r - self.l + 1
    }
    pub fn height(&self) -> i32 {
        self.b - self.t + 1
    }

    fn from_ltrb(l: i32, t: i32, r: i32, b: i32) -> Rect {
        Rect { l, t, r, b }
    }
}

/// Push only `dirty` from the work bitmap to the window (spec 01 §3.4:
/// "if dirty valid: BitBlt(PaintBox1, dirty, work, dirty, SRCCOPY)").
///
/// A full-virtual-screen blit is 7680x1600 = 12.3 M pixels per mouse
/// move; the dirty-rect form is a few thousand. This is the single
/// biggest contributor to the "selection box appears slowly" defect the
/// rewrite exists to fix.
#[allow(dead_code)]
unsafe fn flush_rect(ov: &Overlay, dirty: Rect) {
    if dirty.is_empty() || ov.hwnd.is_null() {
        return;
    }
    let hdc_win = windows_sys::Win32::Graphics::Gdi::GetDC(ov.hwnd);
    if hdc_win.is_null() {
        return;
    }
    let w = dirty.width();
    let h = dirty.height();
    BitBlt(
        hdc_win, dirty.l, dirty.t, w, h, ov.work_dc, dirty.l, dirty.t, SRCCOPY,
    );
    windows_sys::Win32::Graphics::Gdi::ReleaseDC(ov.hwnd, hdc_win);
}

/// Push each valid dirty rectangle from the work bitmap to the window under a
/// single `GetDC`/`ReleaseDC` pair, inflating each by 2 px and clamping to
/// desktop bounds before `BitBlt`.
unsafe fn flush_rects(ov: &Overlay, rects: &[Rect]) {
    if ov.hwnd.is_null() || rects.iter().all(|r| r.is_empty()) {
        return;
    }
    let hdc_win = windows_sys::Win32::Graphics::Gdi::GetDC(ov.hwnd);
    if hdc_win.is_null() {
        return;
    }
    for &rect in rects {
        if rect.is_empty() {
            continue;
        }
        let mut r = rect;
        r.inflate(2);
        r.clamp_to(ov.desktop.width, ov.desktop.height);
        if r.is_empty() {
            continue;
        }
        BitBlt(
            hdc_win,
            r.l,
            r.t,
            r.width(),
            r.height(),
            ov.work_dc,
            r.l,
            r.t,
            SRCCOPY,
        );
    }
    windows_sys::Win32::Graphics::Gdi::ReleaseDC(ov.hwnd, hdc_win);
}

// --- tips panels (spec 01 §6) --------------------------------------------

unsafe fn update_tips(ov: &mut Overlay) -> Rect {
    update_tips_visibility(ov)
}

// --- keyboard (spec 01 §4) ------------------------------------------------

unsafe fn handle_key_down(ov: &mut Overlay, vk: u16) -> bool {
    if ov.state == State::Done {
        return false;
    }
    if vk == VK_ESCAPE {
        ov.state = State::Done;
        return true;
    }
    if ov.state == State::Dormant {
        return false;
    }
    match vk {
        VK_RETURN | VK_SPACE => {
            // Synthesise a click at the current cursor (spec 01 §4).
            if ov.anchor.0 == NOT_SET {
                handle_mouse_down(ov, ov.cursor.0, ov.cursor.1);
                handle_mouse_up(ov, ov.cursor.0, ov.cursor.1);
            } else {
                handle_mouse_up(ov, ov.cursor.0, ov.cursor.1);
            }
        }
        VK_TAB => {
            // Swap anchor/corner2 mid-selection (spec 01 §4).
            if ov.anchor.0 != NOT_SET && ov.corner2.0 != NOT_SET && ov.anchor != ov.corner2 {
                std::mem::swap(&mut ov.anchor, &mut ov.corner2);
                // Warp the mouse to the new anchor.
                let wx = ov.desktop.left + ov.anchor.0;
                let wy = ov.desktop.top + ov.anchor.1;
                windows_sys::Win32::UI::WindowsAndMessaging::SetCursorPos(wx, wy);
                ov.cursor = ov.anchor;
                update_tick(ov);
            }
        }
        VK_F1 => {
            // Toggle tips for the session and repaint immediately.
            ov.tips_visible = !ov.tips_visible;
            ov.tips_session_override = true;
            update_tick(ov);
        }
        VK_UP => move_cursor(ov, 0, -1),
        VK_DOWN => move_cursor(ov, 0, 1),
        VK_LEFT => move_cursor(ov, -1, 0),
        VK_RIGHT => move_cursor(ov, 1, 0),
        _ => {}
    }
    false
}

unsafe fn move_cursor(ov: &Overlay, dx: i32, dy: i32) {
    let mut pt = POINT { x: 0, y: 0 };
    windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt);
    let nx = (pt.x + dx).clamp(ov.desktop.left, ov.desktop.left + ov.desktop.width - 1);
    let ny = (pt.y + dy).clamp(ov.desktop.top, ov.desktop.top + ov.desktop.height - 1);
    windows_sys::Win32::UI::WindowsAndMessaging::SetCursorPos(nx, ny);
}

// --- paint ----------------------------------------------------------------

unsafe fn handle_paint(ov: &mut Overlay) {
    let mut ps = mem::zeroed();
    let tb = std::time::Instant::now();
    let hdc = BeginPaint(ov.hwnd, &mut ps);
    let t_begin = tb.elapsed();
    // Full blit of the work bitmap, then the crosshair on top when we are
    // still hovering (spec 01 §3.4 PaintBox1Paint: the crosshair is drawn
    // straight onto the paint canvas so it survives a full repaint).
    //
    // Stripped: a single 7680x1600 BitBlt into a window DC is ~2x slower
    // than 256-row strips on this desktop (DWM tiles a surface wider than
    // any monitor). Measured: 32.5 ms -> 16.7 ms.
    const STRIP_ROWS: i32 = 256;
    let strips = STRIP_ROWS;
    let mut y = 0;
    while y < ov.desktop.height {
        let h = strips.min(ov.desktop.height - y);
        BitBlt(hdc, 0, y, ov.desktop.width, h, ov.work_dc, 0, y, SRCCOPY);
        y += h;
    }
    let t_blt = tb.elapsed();
    if ov.anchor.0 == NOT_SET && ov.crosshair.0 != NOT_SET {
        let (x, y) = ov.crosshair;
        let pw = pen_width(ov);
        let pen = windows_sys::Win32::Graphics::Gdi::CreatePen(0, pw, 0x00FFFFu32);
        let old_pen = windows_sys::Win32::Graphics::Gdi::SelectObject(hdc, pen as _);
        let old_rop = windows_sys::Win32::Graphics::Gdi::SetROP2(hdc, R2_XORPEN);
        windows_sys::Win32::Graphics::Gdi::MoveToEx(hdc, 0, y, std::ptr::null_mut());
        windows_sys::Win32::Graphics::Gdi::LineTo(hdc, ov.desktop.width - 1, y);
        windows_sys::Win32::Graphics::Gdi::MoveToEx(hdc, x, 0, std::ptr::null_mut());
        windows_sys::Win32::Graphics::Gdi::LineTo(hdc, x, ov.desktop.height - 1);
        windows_sys::Win32::Graphics::Gdi::SetROP2(hdc, old_rop);
        windows_sys::Win32::Graphics::Gdi::SelectObject(hdc, old_pen);
        windows_sys::Win32::Graphics::Gdi::DeleteObject(pen as _);
    }
    EndPaint(ov.hwnd, &ps);
    if !ov.painted {
        ov.painted = true;
        eprintln!(
            "[bench] first paint took {} us (BeginPaint {} us, BitBlt {} us)",
            tb.elapsed().as_micros(),
            t_begin.as_micros(),
            t_blt.as_micros() - t_begin.as_micros(),
        );
    }
}
