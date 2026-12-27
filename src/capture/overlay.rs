//! Rectangle-capture overlay window + selection state machine (spec 01).
//!
//! One borderless, non-activated window covering the whole virtual
//! desktop, showing the frozen desktop bitmap 1:1. Mouse state machine:
//!   S1 HOVER     full-screen XOR-yellow crosshair follows the cursor
//!   S2 DRAG      rubber band from anchor to cursor
//!   S3 CLICKWAIT click-click: first corner set, waiting for second
//!   S4 ADJUST    post-drag 8-handle resize & move before accepting
//! Keyboard: Esc cancel, Enter/Space accept (or set first corner),
//! Ctrl+C copy directly to clipboard, Ctrl+S save directly to PNG,
//! arrows move the physical cursor, Tab swaps corners, F1 toggles tips.
//!
//! Deliberate deviations from the original build (see spec 01 §11):
//! - the loupe is fed the cursor position (the build's 0x354/0x358 are
//!   never written, so its loupe is dead — spec marks this a defect);
//! - the rubber band is cropped from a *clean* master copy (§11.8);
//! - tips panels carry hint text in both corners (§11.21, the English
//!   DFM leaves the top-left panel caption-less).

use std::mem;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};

/// Short alias so the window procedure reads like the original's C.
type HdcAlias = windows_sys::Win32::Graphics::Gdi::HDC;
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateSolidBrush, DeleteObject, EndPaint, FillRect, FrameRect, R2_XORPEN,
    SRCCOPY,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_F1, VK_LEFT,
    VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    LoadCursorA, RegisterClassExW, SetCursor, ShowWindow, TranslateMessage, CS_DBLCLKS,
    IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, OCR_CROSS, SW_SHOW, WM_CLOSE,
    WM_DESTROY, WM_GETOBJECT, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR, WNDCLASSEXW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

use crate::capture::freeze::{DesktopRect, FrozenDesktop};
use crate::capture::overlay_win32::force_foreground;
use crate::capture::tips::{
    draw_tips, make_tips_fonts, monitor_at, place_tips_panels, scale, screen_dpi,
    update_tips_visibility,
};
use crate::config::ProgramSettings;

/// Per-capture output override requested directly from the region capture
/// overlay (`Ctrl+C`, `Ctrl+S`, or `Ctrl+P`), without mutating
/// `settings.capture_destination`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CaptureOutputOverride {
    #[default]
    Default,
    Clipboard,
    SavePng,
    PinToScreen,
}

/// Map a `Ctrl+<key>` virtual key code in the region capture overlay to its
/// per-capture output override.
pub(crate) fn override_for_ctrl_key(vk: u16) -> Option<CaptureOutputOverride> {
    match vk {
        x if x == b'C' as u16 => Some(CaptureOutputOverride::Clipboard),
        x if x == b'S' as u16 => Some(CaptureOutputOverride::SavePng),
        x if x == b'P' as u16 => Some(CaptureOutputOverride::PinToScreen),
        _ => None,
    }
}

/// Result of an accepted capture: 24-bit RGB pixels, top-down, plus the
/// selection rect in desktop coordinates.
pub struct CaptureResult {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<u8>, // width*height*3, BGR order (DIB)
    pub output_override: CaptureOutputOverride,
}

// --- state -------------------------------------------------------------

const NOT_SET: i32 = -1;
const EMPTY_RECT: (i32, i32, i32, i32) = (NOT_SET, NOT_SET, NOT_SET, NOT_SET);

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum State {
    Dormant,
    Hover,
    Drag,
    ClickWait,
    Adjust,
    Done,
}

/// The eight resize handles rendered in `State::Adjust` (four corners and four
/// edge midpoints).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Handle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}

/// Hit-test classification for pointer interactions in `State::Adjust`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HitZone {
    Handle(Handle),
    Inside,
    Outside,
}

/// Active mouse drag interaction while in `State::Adjust`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AdjustDrag {
    None,
    Resize {
        handle: Handle,
        orig: (i32, i32, i32, i32),
    },
    Move {
        start_pt: (i32, i32),
        orig: (i32, i32, i32, i32),
    },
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
    /// Last drawn resize-handle rects in work coords (for clean restore from master_bits).
    handle_rects: [(i32, i32, i32, i32); 8],
    /// Active drag sub-mode while adjusting a selection in `State::Adjust`.
    adjust_drag: AdjustDrag,
    /// Current Win32 cursor resource ID for `WM_SETCURSOR`.
    active_cursor: *const u8,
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
    /// 8-pt bold Tahoma for the loupe readout bar.
    pub readout_font: windows_sys::Win32::Graphics::Gdi::HFONT,
    /// Clean master as a DIB section, so the loupe can StretchBlt from it.
    pub master_dc: HdcAlias,
    pub master_hbmp: windows_sys::Win32::Graphics::Gdi::HBITMAP,
    result: Option<CaptureResult>,
    hwnd: HWND,
    font: windows_sys::Win32::Graphics::Gdi::HFONT,
    announcer: crate::a11y::ThrottledAnnouncer,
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
            band: EMPTY_RECT,
            label_rect: EMPTY_RECT,
            handle_rects: [EMPTY_RECT; 8],
            adjust_drag: AdjustDrag::None,
            active_cursor: OCR_CROSS as *const u8,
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
            readout_font,
            result: None,
            hwnd: std::ptr::null_mut(),
            font,
            announcer: crate::a11y::ThrottledAnnouncer::default_overlay(),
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
        if !ov.readout_font.is_null() {
            DeleteObject(ov.readout_font as _);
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
        let class_name = crate::i18n::wide_nul("FSCaptureRectOverlay");
        let title_str = crate::i18n::t("cmd.rectangle_region");
        let title = crate::i18n::wide_nul(title_str);
        let hinstance =
            windows_sys::Win32::System::LibraryLoader::GetModuleHandleA(std::ptr::null());

        let wc = WNDCLASSEXW {
            cbSize: mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        if RegisterClassExW(&wc) == 0 && windows_sys::Win32::Foundation::GetLastError() != 1410 {
            crate::capture::note_capture_failure("register rectangle overlay window class failed");
            return false;
        }

        let d = with_overlay(|o| o.desktop).expect("overlay missing");
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class_name.as_ptr(),
            title.as_ptr(),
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
        crate::a11y::register_live_window(
            hwnd,
            title_str,
            "capture.rect",
            crate::a11y::LiveSetting::Polite,
        );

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
        force_foreground(hwnd, d, true, || {
            with_overlay(|o| o.state == State::Done).unwrap_or(false)
        });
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
            let r = GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0);
            if r <= 0 {
                break;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
            if with_overlay(|o| o.state == State::Done).unwrap_or(false) {
                break;
            }
        }
        DestroyWindow(hwnd);
        true
    }
}

// --- window procedure ---------------------------------------------------

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_GETOBJECT {
        if let Some(lr) = crate::a11y::handle_wm_getobject(hwnd, wp, lp) {
            return lr;
        }
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let Some(()) = with_overlay(|_| ()) else {
        return DefWindowProcW(hwnd, msg, wp, lp);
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
        WM_LBUTTONDBLCLK => {
            let x = (lp & 0xFFFF) as u16 as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as u16 as i16 as i32;
            with_overlay(|ov| handle_double_click(ov, x, y));
            0
        }
        WM_RBUTTONUP => {
            let should_destroy = with_overlay(|ov| handle_right_up(ov)).unwrap_or(false);
            if should_destroy {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_SETCURSOR => {
            let cursor_id = with_overlay(|ov| ov.active_cursor).unwrap_or(OCR_CROSS as *const u8);
            let hcur = LoadCursorA(std::ptr::null_mut(), cursor_id);
            if !hcur.is_null() {
                SetCursor(hcur);
                1
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_KEYDOWN => {
            let should_destroy = with_overlay(|ov| handle_key_down(ov, wp as u16)).unwrap_or(false);
            if should_destroy {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_DESTROY => {
            crate::a11y::disconnect_window(hwnd);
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
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

// --- mouse state machine (spec 01 §3 + post-drag adjust) ---------------

fn clamp_point(ov: &Overlay, x: i32, y: i32) -> (i32, i32) {
    let max_x = (ov.desktop.width - 1).max(0);
    let max_y = (ov.desktop.height - 1).max(0);
    (x.clamp(0, max_x), y.clamp(0, max_y))
}

fn handle_half_px(dpi: i32) -> i32 {
    scale(4, dpi).max(3)
}

fn handle_hit_half_px(dpi: i32) -> i32 {
    handle_half_px(dpi) + scale(2, dpi).max(2)
}

fn cursor_for_hit_zone(zone: HitZone) -> *const u8 {
    match zone {
        HitZone::Handle(Handle::TopLeft | Handle::BottomRight) => IDC_SIZENWSE as *const u8,
        HitZone::Handle(Handle::TopRight | Handle::BottomLeft) => IDC_SIZENESW as *const u8,
        HitZone::Handle(Handle::Top | Handle::Bottom) => IDC_SIZENS as *const u8,
        HitZone::Handle(Handle::Left | Handle::Right) => IDC_SIZEWE as *const u8,
        HitZone::Inside => IDC_SIZEALL as *const u8,
        HitZone::Outside => OCR_CROSS as *const u8,
    }
}

unsafe fn set_overlay_cursor(ov: &mut Overlay, cursor_id: *const u8) {
    ov.active_cursor = cursor_id;
    let hcur = LoadCursorA(std::ptr::null_mut(), cursor_id);
    if !hcur.is_null() {
        SetCursor(hcur);
    }
}

unsafe fn handle_mouse_move(ov: &mut Overlay, x: i32, y: i32) {
    if ov.state == State::Dormant || ov.state == State::Done {
        return;
    }
    let (cx, cy) = clamp_point(ov, x, y);
    ov.cursor = (cx, cy);

    if ov.state == State::Adjust {
        match ov.adjust_drag {
            AdjustDrag::Resize { handle, orig } => {
                let (nl, nt, nr, nb) =
                    apply_handle_resize(orig, handle, cx, cy, ov.desktop.width, ov.desktop.height);
                ov.anchor = (nl, nt);
                ov.corner2 = (nr, nb);
            }
            AdjustDrag::Move { start_pt, orig } => {
                let dx = cx - start_pt.0;
                let dy = cy - start_pt.1;
                let (nl, nt, nr, nb) =
                    apply_move_rect(orig, dx, dy, ov.desktop.width, ov.desktop.height);
                ov.anchor = (nl, nt);
                ov.corner2 = (nr, nb);
            }
            AdjustDrag::None => {
                let (l, t, r, b) = normalize_rect(ov.anchor, ov.corner2);
                let zone = hit_test_selection(l, t, r, b, cx, cy, handle_hit_half_px(ov.dpi));
                set_overlay_cursor(ov, cursor_for_hit_zone(zone));
            }
        }
    }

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
    let (cx, cy) = clamp_point(ov, x, y);
    ov.cursor = (cx, cy);

    if ov.state == State::Adjust {
        let (l, t, r, b) = normalize_rect(ov.anchor, ov.corner2);
        let zone = hit_test_selection(l, t, r, b, cx, cy, handle_hit_half_px(ov.dpi));
        set_overlay_cursor(ov, cursor_for_hit_zone(zone));
        match zone {
            HitZone::Handle(handle) => {
                ov.adjust_drag = AdjustDrag::Resize {
                    handle,
                    orig: (l, t, r, b),
                };
                if !ov.hwnd.is_null() {
                    SetCapture(ov.hwnd);
                }
            }
            HitZone::Inside => {
                ov.adjust_drag = AdjustDrag::Move {
                    start_pt: (cx, cy),
                    orig: (l, t, r, b),
                };
                if !ov.hwnd.is_null() {
                    SetCapture(ov.hwnd);
                }
            }
            HitZone::Outside => {
                // Dragging outside the active selection starts a new selection.
                ov.adjust_drag = AdjustDrag::None;
                ov.anchor = (cx, cy);
                ov.corner2 = (NOT_SET, NOT_SET);
                ov.state = State::Drag;
                if !ov.hwnd.is_null() {
                    SetCapture(ov.hwnd);
                }
                update_tick(ov);
            }
        }
        return;
    }

    if ov.state == State::ClickWait {
        // Second click of click-click: record corner2 here, enter Adjust on
        // WM_LBUTTONUP (spec 01 §3.3) so the release does not leak to the
        // underlying window.
        ov.corner2 = (cx, cy);
        return;
    }
    if ov.anchor.0 == NOT_SET {
        ov.anchor = (cx, cy);
        ov.corner2 = (NOT_SET, NOT_SET);
        ov.state = State::Drag;
        if !ov.hwnd.is_null() {
            SetCapture(ov.hwnd);
        }
    }
}

unsafe fn handle_mouse_up(ov: &mut Overlay, x: i32, y: i32) {
    if ov.state == State::Dormant || ov.state == State::Done {
        return;
    }
    ReleaseCapture();
    let (cx, cy) = clamp_point(ov, x, y);
    ov.cursor = (cx, cy);

    if ov.state == State::Adjust {
        ov.adjust_drag = AdjustDrag::None;
        let (l, t, r, b) = normalize_rect(ov.anchor, ov.corner2);
        let zone = hit_test_selection(l, t, r, b, cx, cy, handle_hit_half_px(ov.dpi));
        set_overlay_cursor(ov, cursor_for_hit_zone(zone));
        return;
    }

    if ov.anchor.0 == NOT_SET {
        return;
    }
    // Spec 01 §3.3: press+release on the same pixel in Drag does NOT
    // accept; the gesture becomes click-click (S3).
    if ov.state == State::Drag && ov.anchor.0 == cx && ov.anchor.1 == cy {
        ov.corner2 = (NOT_SET, NOT_SET);
        ov.state = State::ClickWait;
        return;
    }

    // Enter post-drag adjustment state with normalised corners and eight handles.
    let end_pt = if ov.state == State::ClickWait && ov.corner2.0 != NOT_SET {
        ov.corner2
    } else {
        (cx, cy)
    };
    let (l, t, r, b) = normalize_rect(ov.anchor, end_pt);
    ov.anchor = (l, t);
    ov.corner2 = (r, b);
    ov.adjust_drag = AdjustDrag::None;
    ov.state = State::Adjust;
    let zone = hit_test_selection(l, t, r, b, cx, cy, handle_hit_half_px(ov.dpi));
    set_overlay_cursor(ov, cursor_for_hit_zone(zone));
    update_tick(ov);
}

unsafe fn handle_double_click(ov: &mut Overlay, x: i32, y: i32) {
    if ov.state == State::Dormant || ov.state == State::Done {
        return;
    }
    let (cx, cy) = clamp_point(ov, x, y);
    ov.cursor = (cx, cy);
    if ov.state == State::Adjust {
        let (l, t, r, b) = normalize_rect(ov.anchor, ov.corner2);
        let zone = hit_test_selection(l, t, r, b, cx, cy, handle_hit_half_px(ov.dpi));
        if zone == HitZone::Inside {
            finish_selection(ov, CaptureOutputOverride::Default);
            return;
        }
    }
    handle_mouse_down(ov, cx, cy);
}

/// Handle `WM_RBUTTONUP`: clear any active selection back to `State::Hover`;
/// right-clicking in `State::Hover` cancels the overlay.
unsafe fn handle_right_up(ov: &mut Overlay) -> bool {
    if ov.state == State::Dormant || ov.state == State::Done {
        return false;
    }
    ReleaseCapture();
    if ov.state == State::Hover {
        ov.result = None;
        ov.state = State::Done;
        return true;
    }

    // Clear active selection (Drag / ClickWait / Adjust) back to Hover.
    let mut dirty = DirtyRects::new();
    erase_selection_visuals(ov, &mut dirty);
    ov.anchor = (NOT_SET, NOT_SET);
    ov.corner2 = (NOT_SET, NOT_SET);
    ov.adjust_drag = AdjustDrag::None;
    ov.crosshair = (NOT_SET, NOT_SET);
    ov.state = State::Hover;
    set_overlay_cursor(ov, OCR_CROSS as *const u8);

    // Draw hover crosshair immediately and flush combined dirty rects.
    let (cx, cy) = ov.cursor;
    if cx != NOT_SET && cy != NOT_SET {
        ov.crosshair = (cx, cy);
        draw_crosshair(ov, cx, cy, &mut dirty);
    }
    let tips_dirty = update_tips(ov);
    dirty.push(tips_dirty);
    let mut tips_draw_dirty = Rect::INVALID;
    draw_tips(ov, &mut tips_draw_dirty);
    dirty.push(tips_draw_dirty);
    dirty.finalize(2, ov.desktop.width, ov.desktop.height);
    flush_rects(ov, &dirty);
    false
}

/// Normalise and accept the current selection (spec 01 §8).
unsafe fn finish_selection(ov: &mut Overlay, output_override: CaptureOutputOverride) {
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
            output_override,
        });
        ov.state = State::Done;
    }
}

// --- pure adjustment geometry helpers -----------------------------------

fn normalize_rect(a: (i32, i32), b: (i32, i32)) -> (i32, i32, i32, i32) {
    (a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1))
}

fn handle_centers(l: i32, t: i32, r: i32, b: i32) -> [(Handle, (i32, i32)); 8] {
    let mx = l + (r - l) / 2;
    let my = t + (b - t) / 2;
    [
        (Handle::TopLeft, (l, t)),
        (Handle::Top, (mx, t)),
        (Handle::TopRight, (r, t)),
        (Handle::Right, (r, my)),
        (Handle::BottomRight, (r, b)),
        (Handle::Bottom, (mx, b)),
        (Handle::BottomLeft, (l, b)),
        (Handle::Left, (l, my)),
    ]
}

fn handle_rect_for_center(cx: i32, cy: i32, half: i32) -> (i32, i32, i32, i32) {
    (cx - half, cy - half, cx + half, cy + half)
}

/// Hit-test a pointer at `(x, y)` against selection `(l, t, r, b)`.
/// Corners are checked before edge midpoints so corners remain grabbable on
/// small selections.
fn hit_test_selection(l: i32, t: i32, r: i32, b: i32, x: i32, y: i32, hit_half: i32) -> HitZone {
    let centers = handle_centers(l, t, r, b);
    // Check corners first (indices 0, 2, 4, 6), then edge midpoints (1, 3, 5, 7).
    for idx in [0usize, 2, 4, 6, 1, 3, 5, 7] {
        let (handle, (hx, hy)) = centers[idx];
        if (x - hx).abs() <= hit_half && (y - hy).abs() <= hit_half {
            return HitZone::Handle(handle);
        }
    }
    if x >= l && x <= r && y >= t && y <= b {
        HitZone::Inside
    } else {
        HitZone::Outside
    }
}

/// Resize selection `orig = (l, t, r, b)` by dragging `handle` to `(x, y)`,
/// clamped to `[0, desktop_w - 1]` x `[0, desktop_h - 1]`. Always returns a
/// normalised rect with inclusive size >= 1x1.
fn apply_handle_resize(
    orig: (i32, i32, i32, i32),
    handle: Handle,
    x: i32,
    y: i32,
    desktop_w: i32,
    desktop_h: i32,
) -> (i32, i32, i32, i32) {
    let max_x = (desktop_w - 1).max(0);
    let max_y = (desktop_h - 1).max(0);
    let (l, t, r, b) = orig;
    let cx = x.clamp(0, max_x);
    let cy = y.clamp(0, max_y);
    match handle {
        Handle::TopLeft => (cx.min(r), cy.min(b), cx.max(r), cy.max(b)),
        Handle::Top => (l, cy.min(b), r, cy.max(b)),
        Handle::TopRight => (l.min(cx), cy.min(b), l.max(cx), cy.max(b)),
        Handle::Right => (l.min(cx), t, l.max(cx), b),
        Handle::BottomRight => (l.min(cx), t.min(cy), l.max(cx), t.max(cy)),
        Handle::Bottom => (l, t.min(cy), r, t.max(cy)),
        Handle::BottomLeft => (cx.min(r), t.min(cy), cx.max(r), t.max(cy)),
        Handle::Left => (cx.min(r), t, cx.max(r), b),
    }
}

/// Move selection `orig = (l, t, r, b)` by `(dx, dy)` while preserving its
/// width and height and keeping it within `[0, desktop_w - 1]` x `[0, desktop_h - 1]`.
fn apply_move_rect(
    orig: (i32, i32, i32, i32),
    dx: i32,
    dy: i32,
    desktop_w: i32,
    desktop_h: i32,
) -> (i32, i32, i32, i32) {
    let (l, t, r, b) = orig;
    let span_x = (r - l).max(0);
    let span_y = (b - t).max(0);
    let max_l = (desktop_w - 1 - span_x).max(0);
    let max_t = (desktop_h - 1 - span_y).max(0);
    let nl = (l + dx).clamp(0, max_l);
    let nt = (t + dy).clamp(0, max_t);
    (nl, nt, nl + span_x, nt + span_y)
}

/// Resize the bottom or right edge of selection `(l, t, r, b)` by `(dr, db)`
/// (used for `Shift+Arrow` in `State::Adjust`), clamping to at least 1x1 and
/// within `[0, desktop_w - 1]` x `[0, desktop_h - 1]`.
fn apply_shift_resize(
    rect: (i32, i32, i32, i32),
    dr: i32,
    db: i32,
    desktop_w: i32,
    desktop_h: i32,
) -> (i32, i32, i32, i32) {
    let (l, t, r, b) = rect;
    let max_x = (desktop_w - 1).max(l);
    let max_y = (desktop_h - 1).max(t);
    let nr = (r + dr).clamp(l, max_x);
    let nb = (b + db).clamp(t, max_y);
    (l, t, nr, nb)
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
#[cfg(test)]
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
#[cfg(test)]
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
    fn hit_test_detects_all_eight_handles_inside_and_outside() {
        let (l, t, r, b) = (100, 100, 300, 200);
        let hit_half = 6;
        for (handle, (hx, hy)) in handle_centers(l, t, r, b) {
            assert_eq!(
                hit_test_selection(l, t, r, b, hx, hy, hit_half),
                HitZone::Handle(handle),
                "expected handle {handle:?} at ({hx},{hy})"
            );
        }
        assert_eq!(
            hit_test_selection(l, t, r, b, 200, 150, hit_half),
            HitZone::Inside
        );
        assert_eq!(
            hit_test_selection(l, t, r, b, 50, 50, hit_half),
            HitZone::Outside
        );
        assert_eq!(
            hit_test_selection(l, t, r, b, 350, 250, hit_half),
            HitZone::Outside
        );
    }

    #[test]
    fn apply_handle_resize_handles_all_edges_flips_and_clamps() {
        let orig = (100, 100, 200, 200);
        assert_eq!(
            apply_handle_resize(orig, Handle::TopLeft, 80, 90, 800, 600),
            (80, 90, 200, 200)
        );
        assert_eq!(
            apply_handle_resize(orig, Handle::Top, 150, 50, 800, 600),
            (100, 50, 200, 200)
        );
        assert_eq!(
            apply_handle_resize(orig, Handle::TopRight, 260, 80, 800, 600),
            (100, 80, 260, 200)
        );
        assert_eq!(
            apply_handle_resize(orig, Handle::Right, 250, 150, 800, 600),
            (100, 100, 250, 200)
        );
        assert_eq!(
            apply_handle_resize(orig, Handle::BottomRight, 900, 700, 800, 600),
            (100, 100, 799, 599)
        );
        assert_eq!(
            apply_handle_resize(orig, Handle::Bottom, 150, 240, 800, 600),
            (100, 100, 200, 240)
        );
        assert_eq!(
            apply_handle_resize(orig, Handle::BottomLeft, -20, 250, 800, 600),
            (0, 100, 200, 250)
        );
        assert_eq!(
            apply_handle_resize(orig, Handle::Left, 120, 150, 800, 600),
            (120, 100, 200, 200)
        );
        // Dragging left edge past right edge flips cleanly.
        assert_eq!(
            apply_handle_resize(orig, Handle::Left, 250, 150, 800, 600),
            (200, 100, 250, 200)
        );
    }

    #[test]
    fn apply_move_rect_preserves_size_and_clamps_to_desktop() {
        let orig = (100, 100, 199, 149); // 100x50 inclusive
        assert_eq!(
            apply_move_rect(orig, 10, -20, 800, 600),
            (110, 80, 209, 129)
        );
        // Clamp to top-left without shrinking.
        assert_eq!(apply_move_rect(orig, -500, -500, 800, 600), (0, 0, 99, 49));
        // Clamp to bottom-right without shrinking.
        assert_eq!(
            apply_move_rect(orig, 2000, 2000, 800, 600),
            (700, 550, 799, 599)
        );
    }

    #[test]
    fn apply_shift_resize_respects_1x1_floor_and_desktop_bounds() {
        let rect = (100, 100, 100, 100); // 1x1
                                         // Cannot shrink below 1x1.
        assert_eq!(
            apply_shift_resize(rect, -1, 0, 800, 600),
            (100, 100, 100, 100)
        );
        assert_eq!(
            apply_shift_resize(rect, 0, -1, 800, 600),
            (100, 100, 100, 100)
        );
        // Growing by 1 px works.
        assert_eq!(
            apply_shift_resize(rect, 1, 0, 800, 600),
            (100, 100, 101, 100)
        );
        assert_eq!(
            apply_shift_resize(rect, 0, 1, 800, 600),
            (100, 100, 100, 101)
        );
        // Clamps to desktop edge.
        let at_edge = (790, 590, 799, 599);
        assert_eq!(
            apply_shift_resize(at_edge, 1, 1, 800, 600),
            (790, 590, 799, 599)
        );
    }

    #[test]
    fn crosshair_strips_do_not_collapse_to_full_desktop() {
        let (w, h) = (1920, 1080);
        let full_area = (w as u64) * (h as u64);

        let mut dirty = DirtyRects::new();
        // Previous crosshair at (500, 400), new crosshair at (504, 403), pw = 1.
        let (oh, ov) = crosshair_strips(500, 400, w, h, 1);
        let (nh, nv) = crosshair_strips(504, 403, w, h, 1);
        dirty.push(oh);
        dirty.push(ov);
        dirty.push(nh);
        dirty.push(nv);
        // Bottom-right tips/loupe panel (244x359).
        let panel = Rect::from_ltrb(w - 244, h - 359, w - 1, h - 1);
        dirty.push(panel);
        dirty.push(panel); // duplicate panel rect should coalesce

        dirty.finalize(2, w, h);

        // Nearby horizontal strips coalesce into 1 strip, nearby vertical strips
        // coalesce into 1 strip, and the panel stays separate -> 3 rects total.
        assert_eq!(dirty.len(), 3, "expected 3 coalesced dirty rects");
        let blitted = dirty.total_pixels();
        assert!(
            blitted * 15 < full_area,
            "expected >15x pixel reduction at 1080p: blitted={blitted}, full={full_area}"
        );
    }

    #[test]
    fn crosshair_partial_redraw_scales_to_ultrawide_multimonitor() {
        let (w, h) = (7680, 1600);
        let full_area = (w as u64) * (h as u64);

        let mut dirty = DirtyRects::new();
        // Fast mouse jump across monitors: old (200, 200) -> new (4200, 900), thick pen (3 px).
        let (oh, ov) = crosshair_strips(200, 200, w, h, 3);
        let (nh, nv) = crosshair_strips(4200, 900, w, h, 3);
        dirty.push(oh);
        dirty.push(ov);
        dirty.push(nh);
        dirty.push(nv);
        dirty.push(Rect::from_ltrb(w - 244, h - 359, w - 1, h - 1));
        dirty.finalize(2, w, h);

        assert!(dirty.len() <= 5);
        let blitted = dirty.total_pixels();
        assert!(
            blitted * 40 < full_area,
            "expected >40x pixel reduction at 7680x1600: blitted={blitted}, full={full_area}"
        );
    }

    #[test]
    fn dirty_rects_falls_back_to_full_desktop_when_coverage_is_high() {
        let (w, h) = (1000, 1000);
        let mut dirty = DirtyRects::new();
        // A huge drag box covering 80% of the desktop triggers the full-desktop fallback.
        dirty.push(Rect::from_ltrb(0, 0, 999, 799));
        dirty.finalize(2, w, h);

        assert_eq!(dirty.len(), 1);
        assert_eq!(dirty.as_slice()[0], Rect::from_ltrb(0, 0, w - 1, h - 1));
    }

    #[test]
    fn dirty_rects_keeps_drag_band_label_and_corner_tips_separate() {
        let (w, h) = (1920, 1080);
        let mut dirty = DirtyRects::new();
        // Small drag box near top-left + dimension label + tips panel at bottom-right.
        dirty.push(Rect::from_ltrb(50, 50, 250, 200));
        dirty.push(Rect::from_ltrb(265, 50, 340, 70));
        dirty.push(Rect::from_ltrb(w - 244, h - 359, w - 1, h - 1));
        dirty.finalize(2, w, h);

        assert!(dirty.len() >= 2 && dirty.len() <= 3);
        assert!(dirty.total_pixels() < 200_000);
    }
}

// --- update tick (spec 01 §3.4) -----------------------------------------

unsafe fn update_tick(ov: &mut Overlay) {
    if ov.state == State::Dormant || ov.state == State::Done {
        return;
    }
    let (cx, cy) = ov.cursor;
    let mut dirty = DirtyRects::new();

    if ov.anchor.0 == NOT_SET {
        // ---- HOVER: full-screen crosshair ----
        if ov.crosshair.0 != NOT_SET {
            let old = ov.crosshair;
            draw_crosshair(ov, old.0, old.1, &mut dirty);
        }
        ov.crosshair = (cx, cy);
        draw_crosshair(ov, cx, cy, &mut dirty);
    } else {
        // ---- SELECTION: rubber band + size label (+ handles in Adjust) ----
        // Erase any leftover hover crosshair before drawing the selection.
        if ov.crosshair.0 != NOT_SET {
            let old = ov.crosshair;
            draw_crosshair(ov, old.0, old.1, &mut dirty);
            ov.crosshair = (NOT_SET, NOT_SET);
        }
        // Erase the previous band, label, and handles from the work copy.
        erase_selection_visuals(ov, &mut dirty);
        if ov.state != State::Adjust {
            ov.corner2 = (cx, cy);
        }
        let (l, t, r, b) = normalize_rect(ov.anchor, ov.corner2);
        ov.band = (l, t, r, b);
        draw_size_label(ov);
        if ov.label_rect.0 != NOT_SET {
            let lr = ov.label_rect;
            dirty.push(Rect::from_ltrb(lr.0, lr.1, lr.2, lr.3));
        }
        draw_band_rect(ov, l, t, r, b);
        dirty.push(Rect::from_ltrb(l, t, r, b));
        if ov.state == State::Adjust {
            draw_handles(ov, l, t, r, b, &mut dirty);
        }
        let w = (r - l + 1).max(0);
        let h = (b - t + 1).max(0);
        let text = crate::i18n::t("draw.dimensions")
            .replace("{w}", &w.to_string())
            .replace("{h}", &h.to_string());
        ov.announcer
            .announce_if_ready(ov.hwnd, &text, "capture.rect.size");
    }

    // Tips panels follow the cursor's monitor; their loupe tracks the
    // cursor, so they are dirty on every tick too. Keep them as separate
    // dirty rects so a corner panel never inflates a local crosshair or
    // drag-box rect into a full-screen blit.
    let tips_dirty = update_tips(ov);
    dirty.push(tips_dirty);
    let mut tips_draw_dirty = Rect::INVALID;
    draw_tips(ov, &mut tips_draw_dirty);
    dirty.push(tips_draw_dirty);

    // Spec 01 §3.4: inflate by 2, clamp, coalesce nearby strips, then blit
    // only the affected regions (falling back to full desktop if coverage is high).
    dirty.finalize(2, ov.desktop.width, ov.desktop.height);
    flush_rects(ov, &dirty);
}

/// Separate horizontal and vertical strip bounding boxes touched by the
/// crosshair through `(x, y)`. Keeping the two strips separate avoids
/// collapsing their union into the full virtual desktop on every mouse move.
fn crosshair_strips(x: i32, y: i32, w: i32, h: i32, pw: i32) -> (Rect, Rect) {
    let half = (pw / 2).max(0);
    let hline = Rect::from_ltrb(0, y - half, w - 1, y + half);
    let vline = Rect::from_ltrb(x - half, 0, x + half, h - 1);
    (hline, vline)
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
unsafe fn draw_crosshair(ov: &Overlay, x: i32, y: i32, dirty: &mut DirtyRects) {
    if x == NOT_SET {
        return;
    }
    let pw = pen_width(ov);
    let yellow = 0x00FFFFu32; // COLORREF: yellow = R255 G255 B0
    crate::win32_gdi::with_xor_pen(ov.work_dc, pw, yellow, |dc| {
        windows_sys::Win32::Graphics::Gdi::MoveToEx(dc, 0, y, std::ptr::null_mut());
        windows_sys::Win32::Graphics::Gdi::LineTo(dc, ov.desktop.width - 1, y);
        windows_sys::Win32::Graphics::Gdi::MoveToEx(dc, x, 0, std::ptr::null_mut());
        windows_sys::Win32::Graphics::Gdi::LineTo(dc, x, ov.desktop.height - 1);
    });

    let (hline, vline) = crosshair_strips(x, y, ov.desktop.width, ov.desktop.height, pw);
    dirty.push(hline);
    dirty.push(vline);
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

/// Copy clean pixels from `master_bits` back into `work_bits_ptr` for an
/// inclusive client rect `(l, t, r, b)`.
unsafe fn restore_rect_from_master(ov: &Overlay, l: i32, t: i32, r: i32, b: i32) {
    if l == NOT_SET || ov.master_bits == 0 || ov.work_bits_ptr.is_null() {
        return;
    }
    let Some(master_len) =
        crate::capture::dib_copy::dib_byte_len(ov.master_stride, ov.desktop.height)
    else {
        return;
    };
    let Some(work_len) = crate::capture::dib_copy::dib_byte_len(ov.work_stride, ov.desktop.height)
    else {
        return;
    };
    let master = std::slice::from_raw_parts(ov.master_bits as *const u8, master_len);
    let work = std::slice::from_raw_parts_mut(ov.work_bits_ptr, work_len);
    let _ = crate::capture::dib_copy::restore_dib_rect_24(
        master,
        ov.master_stride,
        work,
        ov.work_stride,
        ov.desktop.width,
        ov.desktop.height,
        l,
        t,
        r,
        b,
    );
}

/// Erase previously drawn band, size label, and resize handles from `work_dc`,
/// restoring clean pixels from `master_bits` and recording dirty bounds.
unsafe fn erase_selection_visuals(ov: &mut Overlay, dirty: &mut DirtyRects) {
    let mut selection_dirty = Rect::INVALID;
    if ov.band.0 != NOT_SET {
        let b = ov.band;
        selection_dirty.union(Rect::from_ltrb(b.0, b.1, b.2, b.3));
        draw_band_rect(ov, b.0, b.1, b.2, b.3); // XOR off
        ov.band = EMPTY_RECT;
    }
    if ov.label_rect.0 != NOT_SET {
        let lr = ov.label_rect;
        dirty.push(Rect::from_ltrb(lr.0, lr.1, lr.2, lr.3));
        restore_label_area(ov);
    }
    let old_handles = ov.handle_rects;
    ov.handle_rects = [EMPTY_RECT; 8];
    for hr in old_handles {
        if hr.0 != NOT_SET {
            selection_dirty.union(Rect::from_ltrb(hr.0, hr.1, hr.2, hr.3));
            restore_rect_from_master(ov, hr.0, hr.1, hr.2, hr.3);
        }
    }
    dirty.push(selection_dirty);
}

/// Render the eight GDI resize handles (four corners and four edge midpoints)
/// on `work_dc` during `State::Adjust`.
unsafe fn draw_handles(ov: &mut Overlay, l: i32, t: i32, r: i32, b: i32, dirty: &mut DirtyRects) {
    let half = handle_half_px(ov.dpi);
    let fill = CreateSolidBrush(0x00FFFFFF); // white fill
    let border = CreateSolidBrush(0x00000000); // black 1-px border
    let centers = handle_centers(l, t, r, b);
    let mut handles_dirty = Rect::INVALID;
    for (i, &(_, (hx, hy))) in centers.iter().enumerate() {
        let (hl, ht, hr, hb) = handle_rect_for_center(hx, hy, half);
        let rc = RECT {
            left: hl,
            top: ht,
            right: hr + 1,
            bottom: hb + 1,
        };
        FillRect(ov.work_dc, &rc, fill);
        FrameRect(ov.work_dc, &rc, border);
        ov.handle_rects[i] = (hl, ht, hr, hb);
        handles_dirty.union(Rect::from_ltrb(hl, ht, hr, hb));
    }
    dirty.push(handles_dirty);
    DeleteObject(fill as _);
    DeleteObject(border as _);
}

/// Restore the label area from the clean master.
unsafe fn restore_label_area(ov: &mut Overlay) {
    let (l, t, r, b) = ov.label_rect;
    ov.label_rect = EMPTY_RECT;
    restore_rect_from_master(ov, l, t, r, b);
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
        bytes.as_ptr(),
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
    windows_sys::Win32::Graphics::Gdi::TextOutA(dc, lx, ly, bytes.as_ptr(), bytes.len() as i32);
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
    ov.label_rect = match crate::capture::dib_copy::clamp_inclusive_rect(
        lx.saturating_sub(2),
        ly.saturating_sub(2),
        lx.saturating_add(tw).saturating_add(2),
        ly.saturating_add(th).saturating_add(2),
        ov.desktop.width,
        ov.desktop.height,
    ) {
        Some(rect) => rect.as_ltrb(),
        None => (NOT_SET, NOT_SET, NOT_SET, NOT_SET),
    };
}

/// An axis-aligned rectangle in client (= desktop-relative) coordinates.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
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
        if self.is_empty() || w <= 0 || h <= 0 {
            *self = Rect::INVALID;
            return;
        }
        let max_x = w - 1;
        let max_y = h - 1;
        if self.r < 0 || self.b < 0 || self.l > max_x || self.t > max_y {
            *self = Rect::INVALID;
            return;
        }
        self.l = self.l.clamp(0, max_x);
        self.t = self.t.clamp(0, max_y);
        self.r = self.r.clamp(0, max_x);
        self.b = self.b.clamp(0, max_y);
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

    pub fn area(&self) -> u64 {
        if self.is_empty() {
            0
        } else {
            (self.width() as u64).saturating_mul(self.height() as u64)
        }
    }

    fn from_ltrb(l: i32, t: i32, r: i32, b: i32) -> Rect {
        Rect { l, t, r, b }
    }
}

/// Fixed-capacity list of disjoint/coalesced dirty rectangles for partial
/// overlay blitting without heap allocations on `WM_MOUSEMOVE`.
const MAX_DIRTY_RECTS: usize = 12;

struct DirtyRects {
    rects: [Rect; MAX_DIRTY_RECTS],
    len: usize,
    overflowed: bool,
}

impl DirtyRects {
    fn new() -> Self {
        Self {
            rects: [Rect::INVALID; MAX_DIRTY_RECTS],
            len: 0,
            overflowed: false,
        }
    }

    fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.len
    }

    fn as_slice(&self) -> &[Rect] {
        &self.rects[..self.len]
    }

    #[cfg(test)]
    fn total_pixels(&self) -> u64 {
        self.as_slice()
            .iter()
            .fold(0u64, |acc, r| acc.saturating_add(r.area()))
    }

    fn push(&mut self, r: Rect) {
        if r.is_empty() || self.overflowed {
            return;
        }
        if self.len < MAX_DIRTY_RECTS {
            self.rects[self.len] = r;
            self.len += 1;
        } else {
            self.overflowed = true;
        }
    }

    /// Inflate every rect by `inflate`, clamp to `(w, h)`, coalesce pairs
    /// whose union area does not exceed the sum of their individual areas
    /// (merging nearby parallel strips and duplicate/overlapping rects while
    /// never collapsing perpendicular crosshair strips into a full-desktop
    /// rect), and fall back to a single full-desktop rect when dirty coverage
    /// exceeds 75% of the desktop or capacity overflowed.
    fn finalize(&mut self, inflate: i32, w: i32, h: i32) {
        if w <= 0 || h <= 0 {
            self.len = 0;
            self.overflowed = false;
            return;
        }
        let full = Rect::from_ltrb(0, 0, w - 1, h - 1);
        if self.overflowed {
            self.rects[0] = full;
            self.len = 1;
            self.overflowed = false;
            return;
        }
        // Inflate, clamp, and compact out any empty rects.
        let mut write = 0;
        for read in 0..self.len {
            let mut r = self.rects[read];
            r.inflate(inflate);
            r.clamp_to(w, h);
            if !r.is_empty() {
                self.rects[write] = r;
                write += 1;
            }
        }
        self.len = write;

        // Fixed-point pairwise coalescing: merge two rects iff their bounding
        // union adds zero wasted area (`union.area() <= a.area() + b.area()`).
        let mut merged = true;
        while merged {
            merged = false;
            'outer: for i in 0..self.len {
                for j in (i + 1)..self.len {
                    let a = self.rects[i];
                    let b = self.rects[j];
                    let mut u = a;
                    u.union(b);
                    if u.area() <= a.area().saturating_add(b.area()) {
                        self.rects[i] = u;
                        self.len -= 1;
                        self.rects[j] = self.rects[self.len];
                        merged = true;
                        break 'outer;
                    }
                }
            }
        }

        // Fall back to a single full-desktop blit when dirty coverage is high
        // (e.g. very large drag box).
        let desktop_area = full.area();
        let total: u64 = self
            .as_slice()
            .iter()
            .fold(0u64, |acc, r| acc.saturating_add(r.area()));
        if desktop_area > 0 && total.saturating_mul(4) >= desktop_area.saturating_mul(3) {
            self.rects[0] = full;
            self.len = 1;
        }
    }
}

/// Push only the dirty rectangles from the work bitmap to the window
/// (spec 01 §3.4: "if dirty valid: BitBlt(PaintBox1, dirty, work, dirty, SRCCOPY)").
///
/// A full-virtual-screen blit is 7680x1600 = 12.3 M pixels per mouse
/// move; blitting the separate crosshair strips + tips panel is a tiny
/// fraction of that.
unsafe fn flush_rects(ov: &Overlay, dirty: &DirtyRects) {
    if dirty.is_empty() || ov.hwnd.is_null() {
        return;
    }
    let hdc_win = windows_sys::Win32::Graphics::Gdi::GetDC(ov.hwnd);
    if hdc_win.is_null() {
        return;
    }
    for r in dirty.as_slice() {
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

// --- keyboard (spec 01 §4 + Flameshot-style adjust shortcuts) -------------

unsafe fn is_key_down(vk: u16) -> bool {
    (GetKeyState(vk as i32) as u16 & 0x8000) != 0
}

unsafe fn handle_key_down(ov: &mut Overlay, vk: u16) -> bool {
    if ov.state == State::Done {
        return false;
    }
    if vk == VK_ESCAPE {
        ReleaseCapture();
        ov.state = State::Done;
        return true;
    }
    if ov.state == State::Dormant {
        return false;
    }

    let ctrl = is_key_down(VK_CONTROL);
    let shift = is_key_down(VK_SHIFT);

    if ctrl {
        if let Some(override_mode) = override_for_ctrl_key(vk) {
            if ov.anchor.0 != NOT_SET {
                if ov.state != State::Adjust {
                    ov.corner2 = ov.cursor;
                }
                ReleaseCapture();
                finish_selection(ov, override_mode);
            }
            return false;
        }
    }

    match vk {
        VK_RETURN | VK_SPACE => {
            if ov.state == State::Adjust {
                finish_selection(ov, CaptureOutputOverride::Default);
            } else if ov.anchor.0 == NOT_SET {
                // Start click-click at the current cursor (spec 01 §4).
                handle_mouse_down(ov, ov.cursor.0, ov.cursor.1);
                handle_mouse_up(ov, ov.cursor.0, ov.cursor.1);
            } else {
                ov.corner2 = ov.cursor;
                ReleaseCapture();
                finish_selection(ov, CaptureOutputOverride::Default);
            }
        }
        VK_TAB => {
            // Swap anchor/corner2 mid-selection (spec 01 §4).
            if (ov.state == State::Drag || ov.state == State::ClickWait)
                && ov.anchor.0 != NOT_SET
                && ov.corner2.0 != NOT_SET
                && ov.anchor != ov.corner2
            {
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
        VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT => {
            let (dx, dy) = match vk {
                VK_UP => (0, -1),
                VK_DOWN => (0, 1),
                VK_LEFT => (-1, 0),
                VK_RIGHT => (1, 0),
                _ => (0, 0),
            };
            if ov.state == State::Adjust && !ctrl {
                let rect = normalize_rect(ov.anchor, ov.corner2);
                let (nl, nt, nr, nb) = if shift {
                    apply_shift_resize(rect, dx, dy, ov.desktop.width, ov.desktop.height)
                } else {
                    apply_move_rect(rect, dx, dy, ov.desktop.width, ov.desktop.height)
                };
                ov.anchor = (nl, nt);
                ov.corner2 = (nr, nb);
                update_tick(ov);
            } else if !ctrl {
                move_cursor(ov, dx, dy);
            }
        }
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

#[cfg(test)]
mod pin_override_tests {
    use super::*;

    #[test]
    fn ctrl_shortcut_keys_map_to_expected_output_overrides() {
        assert_eq!(
            override_for_ctrl_key(b'C' as u16),
            Some(CaptureOutputOverride::Clipboard)
        );
        assert_eq!(
            override_for_ctrl_key(b'S' as u16),
            Some(CaptureOutputOverride::SavePng)
        );
        assert_eq!(
            override_for_ctrl_key(b'P' as u16),
            Some(CaptureOutputOverride::PinToScreen)
        );
        assert_eq!(override_for_ctrl_key(b'X' as u16), None);
    }
}
