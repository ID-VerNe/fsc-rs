//! The preview window: `TMainWin` + `TImgFrame` in miniature.
//!
//! Spec 04 §5. The original is a 281-method VCL frame wrapped around an
//! ImageEn view; this is the subset the capture→edit→save loop needs:
//! display the grab on the configured mat, the zoom/fit operations of
//! spec 04 §7, and the `D` key that opens the Draw page.
//!
//! Deliberately **not** a port of the original's structure. The original
//! hands the capture to the frame as an *encoded memory stream* that it then
//! decodes (spec 04 §5.3), which is where most of its 143 ms post-capture
//! stall comes from. Here the capture is already an RGBA buffer, so the
//! preview just wraps it in a DIB section and blits.

use std::cell::RefCell;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::Arc;

use crate::config::{IconSize, ProgramSettings};
use crate::image::RgbaImage;
use windows_sys::Win32::Foundation::HINSTANCE;
use windows_sys::Win32::Foundation::{
    GetLastError, COLORREF, ERROR_CLASS_ALREADY_EXISTS, FALSE, HWND, LPARAM, LRESULT, RECT, TRUE,
    WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreatePen, CreateSolidBrush, DeleteDC, DeleteObject, Ellipse, FillRect,
    GetObjectA, GetStockObject, LineTo, MoveToEx, Polyline, Rectangle, RoundRect, SelectObject,
    SetBkMode, SetStretchBltMode, SetTextColor, StretchBlt, TextOutW, BITMAP, DEFAULT_GUI_FONT,
    HALFTONE, HBITMAP, HDC, NULL_BRUSH, PS_DOT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_SHIFT};
use windows_sys::Win32::UI::Shell::{DragFinish, DragQueryFileW, HDROP};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, AppendMenuW, CreatePopupMenu, CreateWindowExA, DestroyMenu, DestroyWindow,
    DispatchMessageA, GetClientRect, GetCursorPos, GetMessageA, GetSystemMetrics, IsWindowVisible,
    LoadCursorA, MessageBoxW, PostMessageW, RegisterClassExA, SetForegroundWindow, SetTimer,
    ShowWindow, TrackPopupMenu, TranslateMessage, UnregisterClassA, CS_HREDRAW, CS_VREDRAW,
    IDC_ARROW, IDYES, MB_DEFBUTTON2, MB_ICONERROR, MB_ICONWARNING, MB_OK, MB_YESNO, MF_CHECKED,
    MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_HIDE, SW_SHOW, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    WS_EX_ACCEPTFILES, WS_OVERLAPPEDWINDOW,
};

use crate::editor::host::{EditorHandle, Result as DrawResult};
use crate::winvis::{force_foreground, Action, Role, VisState, WinEvent};

/// Poll interval for the Draw page's replies, in ms. The page reports OK /
/// Cancel over a channel and this thread is blocked in `GetMessageA`, so
/// something has to drain it; a timer is the cheapest thing that does.
const POLL_MS: u32 = 30;
const POLL_TIMER: usize = 1;

/// Mat colour behind the image (`EditorBackgroundColor`, `0xC8C8C8` in
/// `fsc.db`; spec 04 §5.2).
const MAT_COLOR: COLORREF = 0x00C8C8C8;
/// Top action band ("ImgFrame.MainDock" in `TIMGFRAME.json`, simplified
/// to the operations this shell implements) and bottom status strip.
const TOOLBAR_H: i32 = 98;
const TAB_H: i32 = 22;
const STATUS_H: i32 = 20;
const TOOLBAR_BG: COLORREF = 0x00F0F0F0;
const TOOLBAR_EDGE: COLORREF = 0x00A0A0A0;
/// Toolbar band holds two rows. The button edge is clamped to the row pitch so
/// a tall tier can never paint over the second row (issue #47).
const TOOLBAR_ROW_H: i32 = 34;
const TOOLBAR_ROW0_TOP: i32 = 5;
const TOOLBAR_ROW1_TOP: i32 = 39;
const TOOLBAR_SIDE: i32 = 8;

const CAPTION: &[u8] = b"FastStone Editor\0";
const CLASS_NAME: &[u8] = b"FscRsPreview\0";

/// Zoom presets the number keys bind to (spec 04 §7: `1`..`9` = 100 %..900 %).
const ZOOM_STEPS: [f32; 9] = [
    100.0, 200.0, 300.0, 400.0, 500.0, 600.0, 700.0, 800.0, 900.0,
];

fn trace(on: bool, msg: std::fmt::Arguments<'_>) {
    if on {
        eprintln!("[preview-trace] {msg}");
    }
}

fn wide(s: &str) -> Vec<u16> {
    crate::i18n::wide_nul(s)
}

/// Assemble the preview status-strip third line. The preview holds only a
/// rasterised bitmap, not the Draw page's object list, so the line carries
/// the substituted dimensions only (issue #71): the hardcoded `1` count and
/// the `draw.col_objects` label — which had no object list to count — are
/// dropped.
fn info_line(dims: &str) -> String {
    format!("  {dims}")
}

/// Clamp restored window geometry to the virtual screen (spec 04 §5.2).
/// A window larger than the screen is shrunk first; then the origin is
/// clamped by the *window size*, not by a fixed 100 px, so a saved
/// `lastX` near the right edge cannot push most of the frame off-screen.
fn clamp_geometry(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    vx: i32,
    vy: i32,
    vw: i32,
    vh: i32,
) -> (i32, i32, i32, i32) {
    let w = w.clamp(320, vw - 40);
    let h = h.clamp(240, vh - 80);
    let x = x.clamp(vx, vx + vw - w);
    let y = y.clamp(vy, vy + vh - h);
    (x, y, w, h)
}

/// Set `FSC_RS_TRACE` to log the preview's message loop.
fn tracing() -> bool {
    std::env::var_os("FSC_RS_TRACE").is_some()
}

mod ops;
mod render;
mod selection;
#[cfg(test)]
mod tests;
mod toolbar;

use render::{make_dib, GdiCache};
use selection::{DragMode, SelBox, SelMode, Tab};
pub use toolbar::toolbar_metrics;
use toolbar::{active_tier, toolbar_layout};

// The live preview, reachable from the window procedure.
//
// The procedure is a C callback with no user data, so it needs a global;
// a thread-local RefCell keeps that sound and dynamically prevents re-entrant
// `&mut Preview` aliasing UB if a Win32 call re-enters `wnd_proc`.
thread_local! {
    static LIVE: RefCell<Option<*mut Preview>> = const { RefCell::new(None) };
    static PENDING_ACTIONS: RefCell<Vec<DeferredAction>> = const { RefCell::new(Vec::new()) };
}

/// Cross-thread "a preview is open" target HWND. Captures run on a worker
/// thread, while the preview loop lives on whichever thread created it, so a
/// thread-local alone cannot tell the shell that a new capture belongs in a
/// tab. Storing only the `HWND` (never `*mut Preview`) guarantees no other
/// thread ever dereferences `Preview` memory.
static OPEN_PREVIEW: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());
const WM_APP_ADD_TAB: u32 = 0x8000 + 0x51;
const WM_APP_A11Y_ACTION: u32 = 0x8000 + 0x52;

const A11Y_ACTION_INVOKE: usize = 1;
const A11Y_ACTION_SELECT: usize = 2;

const A11Y_TOOLBAR_BASE: i32 = 100;
const A11Y_TAB_STRIP_ID: crate::a11y::NodeId = crate::a11y::NodeId(200);
const A11Y_NEW_TAB_ID: crate::a11y::NodeId = crate::a11y::NodeId(201);
const A11Y_TAB_ITEM_BASE: i32 = 300;
const A11Y_TAB_CLOSE_BASE: i32 = 400;
const A11Y_STATUS_BAR_ID: crate::a11y::NodeId = crate::a11y::NodeId(500);

/// Result of evaluating a Preview window-close request (`Esc`, `WM_CLOSE`,
/// menu/toolbar `Close`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CloseDecision {
    /// All tabs are clean; close immediately without a prompt.
    CloseImmediately,
    /// At least one tab has unsaved edits; confirm via `MessageBoxW` first.
    NeedsConfirmation,
}

/// Win32 operations that can synchronously re-enter `wnd_proc` (or block in a
/// nested modal loop). Queued while `&mut Preview` is borrowed inside
/// `with_live` and executed immediately after the borrow ends.
pub(super) enum DeferredAction {
    DestroyWindow(HWND),
    ConfirmCloseWindow(HWND),
    MessageBoxError {
        hwnd: HWND,
        text: String,
    },
    ApplyVis {
        actions: Vec<Action>,
        hwnd: HWND,
        editor: Option<EditorHandle>,
    },
    ShowAndForeground(HWND),
    PrintFile {
        hwnd: HWND,
        path: std::path::PathBuf,
    },
    SaveDialog {
        hwnd: HWND,
        all_tabs: bool,
    },
}

pub(super) fn defer_action(action: DeferredAction) {
    PENDING_ACTIONS.with(|q| q.borrow_mut().push(action));
}

fn with_live<R>(f: impl FnOnce(&mut Preview) -> R) -> Option<R> {
    LIVE.with(|c| {
        let guard = c.try_borrow_mut().ok()?;
        let ptr = (*guard)?;
        Some(f(unsafe { &mut *ptr }))
    })
}

fn with_live_dispatch<R>(f: impl FnOnce(&mut Preview) -> R) -> Option<R> {
    let res = with_live(f);
    drain_deferred_actions();
    res
}

fn show_and_foreground(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    unsafe {
        if IsWindowVisible(hwnd) == FALSE {
            ShowWindow(hwnd, SW_SHOW);
        }
        force_foreground(hwnd);
    }
}

fn show_error_box(hwnd: HWND, text: &str) {
    unsafe {
        let msg = wide(text);
        let caption = wide("FastStone Editor");
        MessageBoxW(hwnd, msg.as_ptr(), caption.as_ptr(), MB_OK | MB_ICONERROR);
    }
}

fn confirm_discard_box(hwnd: HWND) -> bool {
    unsafe {
        let msg = wide(crate::i18n::t("prev.confirm_discard_msg"));
        let caption = wide("FastStone Editor");
        MessageBoxW(
            hwnd,
            msg.as_ptr(),
            caption.as_ptr(),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        ) == IDYES
    }
}

fn drain_deferred_actions() {
    loop {
        let batch: Vec<DeferredAction> = PENDING_ACTIONS.with(|q| {
            let mut v = q.borrow_mut();
            std::mem::take(&mut *v)
        });
        if batch.is_empty() {
            break;
        }
        for action in batch {
            match action {
                DeferredAction::DestroyWindow(hwnd) => {
                    OPEN_PREVIEW.store(std::ptr::null_mut(), Ordering::Release);
                    if !hwnd.is_null() {
                        unsafe { DestroyWindow(hwnd) };
                    }
                }
                DeferredAction::ConfirmCloseWindow(hwnd) => {
                    if confirm_discard_box(hwnd) {
                        let _ = with_live(|p| p.closed = true);
                        OPEN_PREVIEW.store(std::ptr::null_mut(), Ordering::Release);
                        if !hwnd.is_null() {
                            unsafe { DestroyWindow(hwnd) };
                        }
                    }
                }
                DeferredAction::MessageBoxError { hwnd, text } => {
                    show_error_box(hwnd, &text);
                }
                DeferredAction::ApplyVis {
                    actions,
                    hwnd,
                    editor,
                } => {
                    apply_actions(&actions, hwnd, &editor);
                }
                DeferredAction::ShowAndForeground(hwnd) => {
                    show_and_foreground(hwnd);
                }
                DeferredAction::PrintFile { hwnd, path } => {
                    render::execute_print_file(hwnd, path);
                }
                DeferredAction::SaveDialog { hwnd, all_tabs } => {
                    if let Some(path) =
                        crate::editor::filedialog::save_image("Screenshot.png", None, hwnd)
                    {
                        let save_res = with_live(|p| {
                            if all_tabs {
                                p.save_all_to_base(&path).map(|_| ())
                            } else {
                                p.save_to(&path)
                            }
                        });
                        if matches!(save_res, Some(Err(_))) {
                            show_error_box(hwnd, crate::i18n::t("err.save"));
                        }
                    }
                }
            }
        }
    }
}

/// RAII guard that clears `LIVE` and `OPEN_PREVIEW` on exit or panic.
struct LiveSessionGuard;

impl LiveSessionGuard {
    fn enter(ptr: *mut Preview, hwnd: HWND) -> Self {
        LIVE.with(|c| {
            if let Ok(mut slot) = c.try_borrow_mut() {
                *slot = Some(ptr);
            }
        });
        if !hwnd.is_null() {
            OPEN_PREVIEW.store(hwnd, Ordering::Release);
        }
        Self
    }
}

impl Drop for LiveSessionGuard {
    fn drop(&mut self) {
        OPEN_PREVIEW.store(std::ptr::null_mut(), Ordering::Release);
        LIVE.with(|c| {
            if let Ok(mut slot) = c.try_borrow_mut() {
                *slot = None;
            }
        });
        PENDING_ACTIONS.with(|q| {
            if let Ok(mut v) = q.try_borrow_mut() {
                v.clear();
            }
        });
    }
}

pub struct Preview {
    hwnd: HWND,
    image: Option<Arc<RgbaImage>>,
    /// Multiple captures in one editor window (spec 04 §11 Tabs). `image`
    /// is the active tab's pixels; the inactive tabs share immutable frames
    /// via `Arc<RgbaImage>`.
    tabs: Vec<Tab>,
    active_tab: usize,
    /// Current selection in image pixels, and the mode that created it.
    sel: Option<SelBox>,
    sel_mode: SelMode,
    drag_mode: DragMode,
    freehand: Vec<(i32, i32)>,
    /// Per-tab undo/redo stacks (synced into `Tab` via cheap `Arc` clones).
    undo: Vec<Arc<RgbaImage>>,
    redo: Vec<Arc<RgbaImage>>,
    /// DIB section + memory DC wrapping `image`, so painting is one blit.
    hbmp: HBITMAP,
    mem_dc: HDC,
    bits: *mut u8,
    /// Cached GDI brushes/pens reused across `WM_PAINT` frames.
    gdi: GdiCache,
    zoom: f32,
    /// True while the view is fit-to-window.
    fit: bool,
    /// Top-left of the visible region in image px, when not fitted.
    scroll: (i32, i32),
    #[allow(dead_code)]
    settings: ProgramSettings,
    /// Set when the user pressed `D`; the shell drains it after `run`.
    pub draw_requested: bool,
    pub closed: bool,
    /// The Draw page, when one was spawned. `None` in the config-only test
    /// paths, where `D` degrades to a logged no-op instead of panicking.
    editor: Option<EditorHandle>,
    /// Path of the last PNG the Draw page saved, recorded when a `Saved`
    /// result is consumed. `None` until the first in-page save completes.
    last_saved: Option<std::path::PathBuf>,
    /// Draw round-trip visibility state (rule 3/4/5). The shell owns the
    /// panel / capture lifecycle; this instance tracks the preview ↔ Draw
    /// handoff on this thread.
    vis: VisState,
    /// First-frame latency probe (issue #73): armed in `open()`, consumed on
    /// the first `WM_PAINT` under `FSC_RS_TRACE`.
    opened_at: Option<std::time::Instant>,
    /// Last status-bar string announced via UI Automation.
    last_status: String,
}

impl Preview {
    pub fn new(settings: ProgramSettings, editor: Option<EditorHandle>) -> Option<Preview> {
        unsafe {
            let hinstance =
                windows_sys::Win32::System::LibraryLoader::GetModuleHandleA(std::ptr::null())
                    as HINSTANCE;
            let wc = windows_sys::Win32::UI::WindowsAndMessaging::WNDCLASSEXA {
                // cbSize is mandatory: leaving it zero makes
                // RegisterClassExA fail with ERROR_INVALID_PARAMETER (87).
                cbSize: std::mem::size_of::<windows_sys::Win32::UI::WindowsAndMessaging::WNDCLASSEXA>(
                ) as u32,
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinstance as _,
                hCursor: LoadCursorA(std::ptr::null_mut(), IDC_ARROW as *const u8)
                    as windows_sys::Win32::UI::WindowsAndMessaging::HCURSOR,
                hbrBackground: 0 as windows_sys::Win32::Graphics::Gdi::HBRUSH,
                lpszClassName: CLASS_NAME.as_ptr(),
                style: CS_HREDRAW | CS_VREDRAW,
                ..std::mem::zeroed()
            };
            let registered = RegisterClassExA(&wc);
            if registered == 0 {
                let err = GetLastError();
                // The class survives the previous preview window's destruction
                // and is never unregistered on a clean close, so a second
                // preview round-trip hits ERROR_CLASS_ALREADY_EXISTS (1410).
                // That is not a failure: reuse the already-registered class
                // (issue #78, continuous round-trip).
                if err != ERROR_CLASS_ALREADY_EXISTS {
                    report_last_error("RegisterClassExA");
                    return None;
                }
            }

            // Restore the last geometry (spec 04 §5.2). The spec marks the
            // exact clamping rule [?], so this uses the conservative
            // "at least 100x60 px must stay on the virtual screen" form and
            // is flagged for the user to confirm against the original.
            let va = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vt = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            let (x, y, w, h) = clamp_geometry(
                settings.last_x.unwrap_or(327) as i32,
                settings.last_y.unwrap_or(191) as i32,
                settings.last_width.unwrap_or(698) as i32,
                settings.last_height.unwrap_or(478) as i32,
                va,
                vt,
                vw.max(800),
                vh.max(600),
            );

            let style = WS_OVERLAPPEDWINDOW;
            let exstyle = WS_EX_ACCEPTFILES;
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            };
            AdjustWindowRectEx(&mut rc, style, 0, exstyle);
            let hwnd = CreateWindowExA(
                exstyle,
                CLASS_NAME.as_ptr(),
                CAPTION.as_ptr(),
                style,
                x,
                y,
                rc.right - rc.left,
                rc.bottom - rc.top,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinstance as _,
                std::ptr::null_mut(),
            );
            if hwnd.is_null() {
                report_last_error("CreateWindowExA");
                UnregisterClassA(CLASS_NAME.as_ptr(), hinstance as _);
                return None;
            }

            let mem_dc = CreateCompatibleDC(std::ptr::null_mut());
            let hbmp = make_dib(mem_dc, 1, 1);
            if mem_dc.is_null() || hbmp.0.is_null() {
                DestroyWindow(hwnd);
                UnregisterClassA(CLASS_NAME.as_ptr(), hinstance as _);
                return None;
            }

            toolbar::install_menu_bar(hwnd);

            let preview = Preview {
                hwnd,
                image: None,
                tabs: Vec::new(),
                active_tab: 0,
                sel: None,
                sel_mode: SelMode::Rect,
                drag_mode: DragMode::None,
                freehand: Vec::new(),
                undo: Vec::new(),
                redo: Vec::new(),
                hbmp: hbmp.0,
                mem_dc,
                bits: hbmp.1,
                gdi: GdiCache::create(),
                zoom: 100.0,
                fit: true,
                scroll: (0, 0),
                settings,
                draw_requested: false,
                closed: false,
                editor,
                last_saved: None,
                vis: VisState::new(),
                opened_at: None,
                last_status: String::new(),
            };
            let initial_snapshot = preview.build_a11y_snapshot(w, h);
            let target_raw = hwnd as usize;
            crate::a11y::register_window(
                hwnd,
                initial_snapshot,
                Some(std::sync::Arc::new(move |req| {
                    let (kind, node_id) = match req {
                        crate::a11y::A11yAction::Invoke(id) => (A11Y_ACTION_INVOKE, id),
                        crate::a11y::A11yAction::Select(id) => (A11Y_ACTION_SELECT, id),
                    };
                    PostMessageW(
                        target_raw as HWND,
                        WM_APP_A11Y_ACTION,
                        kind,
                        node_id.0 as LPARAM,
                    );
                })),
            );
            Some(preview)
        }
    }

    /// Load `image` into the active (or new) tab and invalidate without
    /// invoking synchronous window-activation calls.
    fn load_open_image(&mut self, image: RgbaImage) -> HWND {
        unsafe {
            let shared = Arc::new(image);
            // A second capture into a live editor adds a tab rather than
            // replacing the first (spec 04 §11 Tabs).
            if self.image.is_some() && !self.tabs.is_empty() {
                self.sync_active_tab();
                let n = self.tabs.len() + 1;
                self.tabs.push(Tab::new(
                    crate::i18n::t("prev.tab_capture").replace("{n}", &n.to_string()),
                    Arc::clone(&shared),
                ));
                self.active_tab = self.tabs.len() - 1;
            } else {
                self.tabs = vec![Tab::new(
                    crate::i18n::t("prev.tab_capture").replace("{n}", "1"),
                    Arc::clone(&shared),
                )];
                self.active_tab = 0;
            }
            self.undo.clear();
            self.redo.clear();
            self.drag_mode = DragMode::None;
            self.sel = None;
            self.image = Some(Arc::clone(&shared));
            self.reload_dib(&shared);
            // Spec 04 §7: a freshly loaded image is shown fitted.
            self.fit = true;
            self.zoom = 100.0;
            self.scroll = (0, 0);
            self.opened_at = Some(std::time::Instant::now());
            self.invalidate();
            self.notify_tabs_added();
            self.hwnd
        }
    }

    /// Show the window with `image` loaded.
    pub fn open(&mut self, image: RgbaImage) {
        let hwnd = self.load_open_image(image);
        show_and_foreground(hwnd);
    }

    /// Rewrite the DIB section from `image`, resizing it only when the
    /// image dimensions actually changed.
    unsafe fn reload_dib(&mut self, image: &RgbaImage) {
        if image.width == 0 || image.height == 0 {
            return;
        }
        let mut bmp = BITMAP::default();
        let got = GetObjectA(
            self.hbmp,
            std::mem::size_of::<BITMAP>() as i32,
            &mut bmp as *mut BITMAP as *mut std::ffi::c_void,
        );
        let cur_w = if got > 0 { bmp.bmWidth } else { 0 };
        let cur_h = if got > 0 { bmp.bmHeight.abs() } else { 0 };
        if cur_w != image.width as i32 || cur_h != image.height as i32 {
            SelectObject(self.mem_dc, std::ptr::null_mut());
            DeleteObject(self.hbmp);
            let dib = make_dib(self.mem_dc, image.width as i32, image.height as i32);
            if dib.0.is_null() {
                self.hbmp = std::ptr::null_mut();
                self.bits = std::ptr::null_mut();
                return;
            }
            self.hbmp = dib.0;
            self.bits = dib.1;
        }
        if self.bits.is_null() {
            return;
        }
        // RGBA -> BGRA. The DIB is top-down (negative biHeight), so no flip.
        let (w, h) = (image.width, image.height);
        let stride = w * 4;
        let dst = unsafe { std::slice::from_raw_parts_mut(self.bits, stride * h) };
        for y in 0..h {
            let src = y * stride;
            let d = y * stride;
            for x in 0..w {
                let s = src + x * 4;
                let o = d + x * 4;
                dst[o] = image.data[s + 2];
                dst[o + 1] = image.data[s + 1];
                dst[o + 2] = image.data[s];
                dst[o + 3] = 255;
            }
        }
    }

    pub fn invalidate(&self) {
        unsafe {
            windows_sys::Win32::Graphics::Gdi::InvalidateRect(self.hwnd, std::ptr::null(), TRUE);
        }
    }

    fn image_width(&self) -> i32 {
        self.image.as_ref().map(|i| i.width as i32).unwrap_or(0)
    }
    fn image_height(&self) -> i32 {
        self.image.as_ref().map(|i| i.height as i32).unwrap_or(0)
    }

    // --- operations from spec 04 §7 ---------------------------------------

    pub fn zoom_to(&mut self, percent: f32) {
        self.fit = false;
        self.zoom = percent.clamp(1.0, 1600.0);
        self.invalidate();
        self.notify_status_changed();
    }

    pub fn actual_size(&mut self) {
        self.zoom_to(100.0);
    }

    pub fn fit_to_window(&mut self) {
        self.fit = true;
        self.invalidate();
        self.notify_status_changed();
    }

    pub fn fit_to_width(&mut self) {
        let Some(image) = self.image.as_ref() else {
            return;
        };
        let mut rc = RECT::default();
        unsafe {
            GetClientRect(self.hwnd, &mut rc);
        }
        let cw = (rc.right - rc.left).max(1) as f32;
        let z = (cw / image.width.max(1) as f32) * 100.0;
        self.fit = false;
        self.zoom = z.clamp(1.0, 1600.0);
        self.scroll.1 = 0;
        self.invalidate();
        self.notify_status_changed();
    }

    fn scroll_by(&mut self, dx: i32, dy: i32) {
        self.fit = false;
        self.scroll.0 = (self.scroll.0 + dx).max(0);
        self.scroll.1 = (self.scroll.1 + dy).max(0);
        self.invalidate();
    }

    /// Save the current image to `path`, inferring format from the extension
    /// (PNG / JPEG / BMP / GIF / TIFF, defaulting to PNG), and clear the
    /// active tab's dirty flag on success.
    pub fn save_to(&mut self, path: &std::path::Path) -> std::io::Result<()> {
        let Some(image) = self.image.as_ref() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "nothing to save",
            ));
        };
        image.save_auto(path)?;
        self.clear_active_tab_dirty();
        Ok(())
    }

    /// Close the Preview window immediately when all tabs are clean, or queue
    /// a native confirmation prompt outside the `LIVE` borrow when any tab
    /// has unsaved edits.
    pub(super) fn request_close_window(&mut self) -> CloseDecision {
        if self.has_dirty_tabs() {
            defer_action(DeferredAction::ConfirmCloseWindow(self.hwnd));
            CloseDecision::NeedsConfirmation
        } else {
            self.closed = true;
            if !self.hwnd.is_null() {
                defer_action(DeferredAction::DestroyWindow(self.hwnd));
            }
            CloseDecision::CloseImmediately
        }
    }

    /// Apply accepted pixels returned from Draw onto the active tab and mark
    /// the tab dirty.
    pub(super) fn apply_draw_accepted(&mut self, img: RgbaImage) {
        self.push_undo();
        self.reload_image(img);
        self.mark_active_tab_dirty();
    }

    // --- the Draw page ----------------------------------------------------

    /// Hand the current grab to the Draw page and arm the reply poll.
    ///
    /// The pixels are *cloned*, not moved. Spec 04 §6.4 describes the
    /// original handing the page a live object it mutates in place; this
    /// keeps a copy on this side so that Cancel is a no-op by construction
    /// rather than a restore that could itself fail.
    fn open_draw(&mut self) {
        self.draw_requested = true;
        let Some(editor) = self.editor.clone() else {
            eprintln!("[preview] D pressed but no Draw page was spawned");
            return;
        };
        let Some(image) = self.image.as_ref().map(|img| (**img).clone()) else {
            eprintln!("[preview] D pressed with no image loaded");
            return;
        };
        editor.open(image);
        // Rule 3: the Draw page comes forward and the preview steps aside.
        // The preview keeps its image and HWND; it is restored by `poll_draw`
        // when the page reports Accepted / Cancelled.
        let actions = self.vis.plan(WinEvent::DrawRequested);
        defer_action(DeferredAction::ApplyVis {
            actions,
            hwnd: self.hwnd,
            editor: self.editor.clone(),
        });
        // Arm (or re-arm) the poll timer unconditionally. `SetTimer` with a
        // live id just resets it, and the tick is a mutex lock plus an empty
        // `try_recv` - but gating this on "the page may still owe us a reply"
        // raced: press OK and then D again within one 30 ms tick and the
        // first reply's drain would kill the timer the *second* session
        // needed, stranding its Cancel forever. The timer lives as long as
        // the preview window does.
        unsafe {
            SetTimer(self.hwnd, POLL_TIMER, POLL_MS, None);
        }
    }

    /// Drain the page's replies. Called from `WM_TIMER`.
    fn poll_draw(&mut self) {
        let Some(editor) = self.editor.clone() else {
            return;
        };
        for r in editor.poll() {
            match r {
                DrawResult::Accepted {
                    pixels,
                    width,
                    height,
                } => {
                    // The page flattens base + annotations into one buffer;
                    // reload it exactly like a fresh capture.
                    match crate::image::RgbaImage::from_raw(width as usize, height as usize, pixels)
                    {
                        Some(img) => {
                            println!("[preview] draw accepted {}x{}", img.width, img.height);
                            self.apply_draw_accepted(img);
                        }
                        None => eprintln!("[preview] draw returned a bad buffer"),
                    }
                    // Rule 4: the Draw page hides itself; the preview comes
                    // back showing the updated image, in the foreground.
                    let actions = self.vis.plan(WinEvent::DrawAccepted);
                    defer_action(DeferredAction::ApplyVis {
                        actions,
                        hwnd: self.hwnd,
                        editor: self.editor.clone(),
                    });
                }
                DrawResult::Cancelled => {
                    println!("[preview] draw cancelled; keeping the original");
                    // Rule 5: the page hides itself; the preview returns with
                    // the original pixels untouched, in the foreground.
                    let actions = self.vis.plan(WinEvent::DrawCancelled);
                    defer_action(DeferredAction::ApplyVis {
                        actions,
                        hwnd: self.hwnd,
                        editor: self.editor.clone(),
                    });
                }
                DrawResult::Saved(path) => {
                    self.consume_saved(path);
                }
            }
        }
    }

    /// Consume a `Saved` result from the Draw page: reload the saved pixels
    /// back into the preview copy and record the path. The write itself
    /// already happened in the page's save service; this side only picks up
    /// the result and reports it.
    fn consume_saved(&mut self, path: std::path::PathBuf) {
        match RgbaImage::load_image(&path) {
            Ok(img) => {
                println!("[preview] draw saved {}", path.display());
                self.reload_image(img);
                self.clear_active_tab_dirty();
                self.last_saved = Some(path);
            }
            Err(err) => eprintln!(
                "[preview] saved result at {} could not be read: {err}",
                path.display()
            ),
        }
    }

    /// Replace the shown image and repaint. Shared by `open` and the
    /// draw-accepted path so both reset fit/zoom identically.
    fn reload_image(&mut self, image: RgbaImage) {
        unsafe {
            let shared = Arc::new(image);
            self.image = Some(Arc::clone(&shared));
            self.reload_dib(&shared);
            self.sync_active_tab();
            self.fit = true;
            self.zoom = 100.0;
            self.scroll = (0, 0);
            self.invalidate();
        }
    }

    /// Service messages until the window closes.
    pub fn run(&mut self) {
        let on = tracing();
        // Make the window procedure see this instance, and ensure `LIVE` and
        // `OPEN_PREVIEW` are always cleared on exit or panic.
        let _guard = LiveSessionGuard::enter(self as *mut Preview, self.hwnd);
        unsafe {
            ShowWindow(self.hwnd, SW_SHOW);
            let mut msg: MSG = std::mem::zeroed();
            loop {
                let ret = GetMessageA(&mut msg, HWND::default(), 0, 0);
                if on {
                    trace(
                        on,
                        format_args!("GetMessageA -> {ret} (msg={:#x})", msg.message),
                    );
                }
                if ret <= 0 {
                    break;
                }
                TranslateMessage(&msg);
                DispatchMessageA(&msg);
                if self.closed {
                    if on {
                        trace(on, format_args!("closed flag set, leaving loop"));
                    }
                    break;
                }
            }
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Build the UI Automation tree snapshot for the custom GDI preview
    /// surface: toolbar buttons, tab strip + tab items + close buttons + `+`,
    /// and the polite-live bottom status bar.
    pub(super) fn build_a11y_snapshot(
        &self,
        client_w: i32,
        client_h: i32,
    ) -> crate::a11y::TreeSnapshot {
        let mut root_children = Vec::new();
        let slots = Self::toolbar_buttons();
        let laid = toolbar_layout(active_tier(), client_w.max(1), &slots);
        let has_image = self.image.is_some();
        let has_sel = self.sel.filter(|s| !s.is_empty()).is_some();

        let mut toolbar_nodes = Vec::with_capacity(laid.len());
        for r in laid {
            let id = crate::a11y::NodeId(A11Y_TOOLBAR_BASE + r.idx as i32);
            root_children.push(id);
            let enabled = match r.idx {
                5 | 6 => true,        // Paste, Close
                4 | 7 | 8 => has_sel, // Cut, Crop, Delete
                _ => has_image,
            };
            toolbar_nodes.push(crate::a11y::NodeInfo::button(
                id,
                crate::a11y::NodeId::ROOT,
                toolbar::toolbar_button_a11y_name(slots[r.idx].0),
                format!("preview.tb.{}", r.idx),
                RECT {
                    left: r.left,
                    top: r.top,
                    right: r.left + r.w,
                    bottom: r.top + r.h,
                },
                enabled,
            ));
        }

        let tab_top = TOOLBAR_H;
        let mut tab_strip_children = Vec::new();
        let mut tab_nodes = Vec::new();
        let mut left = 6;
        for (i, tab) in self.tabs.iter().enumerate() {
            let w = 128;
            if left + w > client_w - 30 {
                break;
            }
            let tab_id = crate::a11y::NodeId(A11Y_TAB_ITEM_BASE + i as i32);
            let close_id = crate::a11y::NodeId(A11Y_TAB_CLOSE_BASE + i as i32);
            tab_strip_children.push(tab_id);
            tab_nodes.push(crate::a11y::NodeInfo {
                id: tab_id,
                parent: Some(A11Y_TAB_STRIP_ID),
                children: vec![close_id],
                role: crate::a11y::ControlRole::TabItem,
                name: tab.name.clone(),
                automation_id: format!("preview.tab.{i}"),
                rect_client: RECT {
                    left,
                    top: tab_top + 2,
                    right: left + w,
                    bottom: tab_top + TAB_H - 1,
                },
                enabled: true,
                offscreen: false,
                live_setting: None,
                can_invoke: false,
                selection_container: false,
                selection_item: Some(crate::a11y::SelectionItemState {
                    container: A11Y_TAB_STRIP_ID,
                    selected: i == self.active_tab,
                }),
            });
            tab_nodes.push(crate::a11y::NodeInfo::button(
                close_id,
                tab_id,
                crate::i18n::t("a11y.close_tab_named").replace("{name}", &tab.name),
                format!("preview.tab.{i}.close"),
                RECT {
                    left: left + w - 18,
                    top: tab_top + 2,
                    right: left + w,
                    bottom: tab_top + TAB_H - 1,
                },
                true,
            ));
            left += w + 2;
        }
        tab_strip_children.push(A11Y_NEW_TAB_ID);
        let new_tab_node = crate::a11y::NodeInfo::button(
            A11Y_NEW_TAB_ID,
            A11Y_TAB_STRIP_ID,
            crate::i18n::t("menu.new_tab"),
            "preview.tabs.new",
            RECT {
                left: left.max(6),
                top: tab_top + 2,
                right: left.max(6) + 22,
                bottom: tab_top + TAB_H - 1,
            },
            true,
        );

        root_children.push(A11Y_TAB_STRIP_ID);
        root_children.push(A11Y_STATUS_BAR_ID);

        let root = crate::a11y::NodeInfo {
            id: crate::a11y::NodeId::ROOT,
            parent: None,
            children: root_children,
            role: crate::a11y::ControlRole::Window,
            name: "FastStone Editor".to_string(),
            automation_id: "preview.window".to_string(),
            rect_client: RECT::default(),
            enabled: true,
            offscreen: false,
            live_setting: None,
            can_invoke: false,
            selection_container: false,
            selection_item: None,
        };
        let mut snap = crate::a11y::TreeSnapshot::new(root);
        for node in toolbar_nodes {
            snap.insert(node);
        }
        snap.insert(crate::a11y::NodeInfo {
            id: A11Y_TAB_STRIP_ID,
            parent: Some(crate::a11y::NodeId::ROOT),
            children: tab_strip_children,
            role: crate::a11y::ControlRole::Tab,
            name: crate::i18n::t("a11y.tab_strip").to_string(),
            automation_id: "preview.tabs".to_string(),
            rect_client: RECT {
                left: 0,
                top: tab_top,
                right: client_w.max(0),
                bottom: tab_top + TAB_H,
            },
            enabled: true,
            offscreen: false,
            live_setting: None,
            can_invoke: false,
            selection_container: true,
            selection_item: None,
        });
        for node in tab_nodes {
            snap.insert(node);
        }
        snap.insert(new_tab_node);
        snap.insert(crate::a11y::NodeInfo {
            id: A11Y_STATUS_BAR_ID,
            parent: Some(crate::a11y::NodeId::ROOT),
            children: Vec::new(),
            role: crate::a11y::ControlRole::StatusBar,
            name: self.status_bar_text(),
            automation_id: "preview.status".to_string(),
            rect_client: RECT {
                left: 0,
                top: (client_h - STATUS_H).max(0),
                right: client_w.max(0),
                bottom: client_h.max(0),
            },
            enabled: true,
            offscreen: false,
            live_setting: Some(crate::a11y::LiveSetting::Polite),
            can_invoke: false,
            selection_container: false,
            selection_item: None,
        });
        snap
    }

    pub(super) fn sync_a11y(&self) {
        if self.hwnd.is_null() {
            return;
        }
        let mut rc = RECT::default();
        unsafe {
            GetClientRect(self.hwnd, &mut rc);
        }
        let snap = self.build_a11y_snapshot(rc.right - rc.left, rc.bottom - rc.top);
        crate::a11y::update_snapshot(self.hwnd, snap);
    }

    pub(super) fn notify_status_changed(&mut self) {
        let new_status = self.status_bar_text();
        self.sync_a11y();
        if !self.hwnd.is_null() && new_status != self.last_status {
            crate::a11y::raise_name_changed(
                self.hwnd,
                A11Y_STATUS_BAR_ID,
                &self.last_status,
                &new_status,
            );
            crate::a11y::announce_on_window(
                self.hwnd,
                &new_status,
                windows_sys::Win32::UI::Accessibility::NotificationProcessing_MostRecent,
                "preview.status",
            );
            self.last_status = new_status;
        }
    }

    pub(super) fn notify_tabs_added(&mut self) {
        self.sync_a11y();
        if !self.hwnd.is_null() {
            crate::a11y::notify_children_added(self.hwnd, A11Y_TAB_STRIP_ID);
            if !self.tabs.is_empty() {
                crate::a11y::raise_selection_event(
                    self.hwnd,
                    crate::a11y::NodeId(A11Y_TAB_ITEM_BASE + self.active_tab as i32),
                );
            }
        }
        self.notify_status_changed();
    }

    pub(super) fn notify_tabs_removed(&mut self) {
        self.sync_a11y();
        if !self.hwnd.is_null() {
            crate::a11y::notify_children_removed(self.hwnd, A11Y_TAB_STRIP_ID);
            if !self.tabs.is_empty() {
                crate::a11y::raise_selection_event(
                    self.hwnd,
                    crate::a11y::NodeId(A11Y_TAB_ITEM_BASE + self.active_tab as i32),
                );
            }
        }
        self.notify_status_changed();
    }

    pub(super) fn notify_tab_selected(&mut self) {
        self.sync_a11y();
        if !self.hwnd.is_null() && !self.tabs.is_empty() {
            crate::a11y::raise_selection_event(
                self.hwnd,
                crate::a11y::NodeId(A11Y_TAB_ITEM_BASE + self.active_tab as i32),
            );
        }
        self.notify_status_changed();
    }

    fn handle_a11y_action(&mut self, kind: usize, node_id: crate::a11y::NodeId) {
        let id = node_id.0;
        match kind {
            A11Y_ACTION_INVOKE => {
                if (A11Y_TOOLBAR_BASE..A11Y_TOOLBAR_BASE + 16).contains(&id) {
                    self.invoke_toolbar_button((id - A11Y_TOOLBAR_BASE) as usize);
                } else if node_id == A11Y_NEW_TAB_ID {
                    self.open_file_tab();
                } else if (A11Y_TAB_CLOSE_BASE..A11Y_STATUS_BAR_ID.0).contains(&id) {
                    let idx = (id - A11Y_TAB_CLOSE_BASE) as usize;
                    self.close_tab(idx);
                }
            }
            A11Y_ACTION_SELECT => {
                if (A11Y_TAB_ITEM_BASE..A11Y_TAB_CLOSE_BASE).contains(&id) {
                    let idx = (id - A11Y_TAB_ITEM_BASE) as usize;
                    self.switch_tab(idx);
                }
            }
            _ => {}
        }
    }
}

fn report_last_error(what: &str) {
    unsafe {
        let code = windows_sys::Win32::Foundation::GetLastError();
        eprintln!("[preview] {what} failed, GetLastError={code}");
    }
}

fn wnd_boundary<F>(hwnd: HWND, msg: u32, body: F) -> LRESULT
where
    F: FnOnce() -> LRESULT + std::panic::UnwindSafe,
{
    match std::panic::catch_unwind(body) {
        Ok(lr) => lr,
        Err(_) => {
            eprintln!("[preview] wnd_proc msg={msg:#x} aborted after panic; closing window");
            if !hwnd.is_null() {
                unsafe { DestroyWindow(hwnd) };
            }
            0
        }
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    wnd_boundary(
        hwnd,
        msg,
        std::panic::AssertUnwindSafe(|| unsafe { dispatch(hwnd, msg, wp, lp) }),
    )
}

unsafe fn dispatch(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    if tracing() && matches!(msg, 0x0001 | 0x0002 | 0x0003 | 0x000A | 0x0010 | 0x0007) {
        trace(true, format_args!("wnd_proc msg={msg:#06x} hwnd={hwnd:?}"));
    }
    match msg {
        WM_PAINT => {
            let mut ps: windows_sys::Win32::Graphics::Gdi::PAINTSTRUCT = std::mem::zeroed();
            let hdc = windows_sys::Win32::Graphics::Gdi::BeginPaint(hwnd, &mut ps);
            if !hdc.is_null() {
                let _ = with_live(|p| unsafe {
                    p.paint(hdc, &ps.rcPaint);
                    if let Some(t0) = p.opened_at.take() {
                        if std::env::var_os("FSC_RS_TRACE").is_some() {
                            let (w, h) = p
                                .image
                                .as_ref()
                                .map(|img| (img.width, img.height))
                                .unwrap_or((0, 0));
                            eprintln!(
                                "[preview] first_paint_ms={:.2} size={}x{}",
                                t0.elapsed().as_secs_f64() * 1000.0,
                                w,
                                h
                            );
                        }
                    }
                });
                windows_sys::Win32::Graphics::Gdi::EndPaint(hwnd, &ps);
            }
            0
        }
        // paint() fills the whole client area, so erasing is wasted work.
        WM_ERASEBKGND => 1,
        // A capture finished while this editor was open: add it as a tab.
        WM_APP_ADD_TAB => {
            if let Some(image) = take_tab_payload(lp) {
                let _ = with_live_dispatch(|p| {
                    let hwnd = p.load_open_image(image);
                    defer_action(DeferredAction::ShowAndForeground(hwnd));
                });
            }
            0
        }
        WM_COMMAND => {
            let cmd = wp & 0xFFFF;
            if cmd != 0 {
                let _ = with_live_dispatch(|p| p.execute_command(cmd));
            }
            0
        }
        // WM_DROPFILES: open dropped image file(s) as new tabs.
        0x0233 => {
            let hdrop = wp as HDROP;
            if !hdrop.is_null() {
                let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, std::ptr::null_mut(), 0);
                for i in 0..count {
                    let len = DragQueryFileW(hdrop, i, std::ptr::null_mut(), 0);
                    if len == 0 {
                        continue;
                    }
                    let mut buf = vec![0u16; (len + 1) as usize];
                    let got = DragQueryFileW(hdrop, i, buf.as_mut_ptr(), len + 1);
                    if got > 0 {
                        let path = std::path::PathBuf::from(String::from_utf16_lossy(
                            &buf[..got as usize],
                        ));
                        let _ = with_live_dispatch(|p| {
                            let _ = p.open_path_as_tab(&path);
                        });
                    }
                }
                DragFinish(hdrop);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let x = (lp & 0xFFFF) as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            let _ = with_live_dispatch(|p| {
                if y < TOOLBAR_H {
                    p.toolbar_click(x, y);
                } else if y < TOOLBAR_H + TAB_H {
                    p.tab_click(x, y);
                } else {
                    p.start_selection(x, y);
                }
            });
            0
        }
        WM_MOUSEMOVE => {
            let x = (lp & 0xFFFF) as i16 as i32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
            let _ = with_live_dispatch(|p| {
                if p.is_dragging() {
                    p.update_selection(x, y);
                }
            });
            0
        }
        WM_LBUTTONUP => {
            let _ = with_live_dispatch(|p| {
                if p.is_dragging() {
                    p.finish_selection();
                }
            });
            0
        }
        // TIMGFRAME.PopupMenu: full PopupMenu1 surface, presence-aware
        // enablement for image / selection / clipboard / tabs.
        WM_RBUTTONUP => {
            let _ = with_live_dispatch(|p| p.context_menu());
            0
        }
        WM_KEYDOWN => {
            let vk = wp as u32;
            if tracing() {
                trace(
                    true,
                    format_args!("WM_KEYDOWN vk={vk:#04x} wp={wp:#x} lp={lp:#x}"),
                );
            }
            let ctrl = GetKeyState(VK_CONTROL as i32) as u32 & 0x8000 != 0;
            let shift = GetKeyState(VK_SHIFT as i32) as u32 & 0x8000 != 0;
            // windows-sys exposes the VK codes as `i32` consts, which Rust
            // does not allow in patterns; the literal values are stable and
            // documented in winuser.h.
            const VK_LEFT_U8: u8 = 0x25;
            const VK_RIGHT_U8: u8 = 0x27;
            const VK_UP_U8: u8 = 0x26;
            const VK_DOWN_U8: u8 = 0x28;
            const VK_ESCAPE_U8: u8 = 0x1B;
            const VK_DELETE_U8: u8 = 0x2E;
            const VK_TAB_U8: u8 = 0x09;
            let handled = with_live_dispatch(|p| match vk as u8 {
                b'Z' | b'z' if ctrl && shift => {
                    p.redo();
                    true
                }
                b'Z' | b'z' if ctrl => {
                    p.undo();
                    true
                }
                b'Y' | b'y' if ctrl => {
                    p.redo();
                    true
                }
                b'A' | b'a' if ctrl => {
                    p.select_all();
                    true
                }
                b'R' | b'r' if ctrl => {
                    p.resize_menu();
                    true
                }
                b'C' | b'c' if ctrl => {
                    let copied = p.copy_image_or_selection(false);
                    if !copied {
                        p.notify_copy_failed();
                    }
                    // Close the current tab (or the preview window if it is
                    // the last tab) after copying its image to the clipboard.
                    p.request_close_after_copy(copied);
                    true
                }
                b'X' | b'x' if ctrl => {
                    p.copy_selection(true);
                    true
                }
                b'V' | b'v' if ctrl => {
                    p.paste_clipboard();
                    true
                }
                b'P' | b'p' if ctrl => {
                    p.print_image();
                    true
                }
                b'X' | b'x' => {
                    p.crop_selection();
                    true
                }
                VK_DELETE_U8 => {
                    p.delete_selection();
                    true
                }
                VK_TAB_U8 if ctrl => {
                    p.cycle_tab();
                    true
                }
                // `D` opens the Draw page.
                b'D' | b'd' => {
                    p.open_draw();
                    true
                }
                b'S' | b's' if ctrl => {
                    p.save_png();
                    true
                }
                b'F' | b'f' => {
                    p.fit_to_window();
                    true
                }
                b'W' | b'w' => {
                    p.fit_to_width();
                    true
                }
                b'A' | b'a' => {
                    p.actual_size();
                    true
                }
                b'Z' | b'z' => {
                    p.zoom_selection();
                    true
                }
                b'R' | b'r' => {
                    p.rotate_cw();
                    true
                }
                b'L' | b'l' => {
                    p.rotate_ccw();
                    true
                }
                b'J' | b'j' => {
                    p.flip_h();
                    true
                }
                b'V' | b'v' => {
                    p.flip_v();
                    true
                }
                b'1'..=b'9' => {
                    let idx = (vk - b'0' as u32) as usize;
                    if let Some(&z) = ZOOM_STEPS.get(idx.wrapping_sub(1)) {
                        p.zoom_to(z);
                        true
                    } else {
                        false
                    }
                }
                VK_LEFT_U8 => {
                    p.scroll_by(-20, 0);
                    true
                }
                VK_RIGHT_U8 => {
                    p.scroll_by(20, 0);
                    true
                }
                VK_UP_U8 => {
                    p.scroll_by(0, -20);
                    true
                }
                VK_DOWN_U8 => {
                    p.scroll_by(0, 20);
                    true
                }
                VK_ESCAPE_U8 => {
                    p.request_close_window();
                    true
                }
                _ => false,
            });
            if handled.unwrap_or(false) {
                return 0;
            }
            DefWindowProcA(hwnd, msg, wp, lp)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) & 0xFFFF) as i16 as f32;
            let _ = with_live_dispatch(|p| {
                let factor = if delta > 0.0 { 1.25 } else { 0.8 };
                let z = p.effective_zoom_percent();
                p.zoom_to(z * factor);
            });
            0
        }
        WM_TIMER => {
            if wp == POLL_TIMER {
                let _ = with_live_dispatch(|p| p.poll_draw());
            }
            0
        }
        WM_GETOBJECT => {
            let _ = with_live(|p| p.sync_a11y());
            if let Some(lr) = crate::a11y::handle_wm_getobject(hwnd, wp, lp) {
                return lr;
            }
            DefWindowProcA(hwnd, msg, wp, lp)
        }
        WM_APP_A11Y_ACTION => {
            let _ = with_live_dispatch(|p| {
                p.handle_a11y_action(wp, crate::a11y::NodeId(lp as i32));
            });
            0
        }
        WM_SIZE => {
            let _ = with_live_dispatch(|p| {
                p.invalidate();
                p.sync_a11y();
            });
            crate::a11y::notify_children_invalidated(hwnd, crate::a11y::NodeId::ROOT);
            DefWindowProcA(hwnd, msg, wp, lp)
        }
        WM_CLOSE => {
            let _ = with_live_dispatch(|p| {
                p.request_close_window();
            });
            0
        }
        WM_DESTROY => {
            if tracing() {
                trace(true, format_args!("WM_DESTROY hwnd={hwnd:?}"));
            }
            crate::a11y::disconnect_window(hwnd);
            OPEN_PREVIEW.store(std::ptr::null_mut(), Ordering::Release);
            let _ = with_live(|p| unsafe {
                p.closed = true;
                if !p.mem_dc.is_null() {
                    DeleteDC(p.mem_dc);
                    p.mem_dc = std::ptr::null_mut();
                }
                if !p.hbmp.is_null() {
                    DeleteObject(p.hbmp as *mut _);
                    p.hbmp = std::ptr::null_mut();
                }
                p.bits = std::ptr::null_mut();
                p.gdi.destroy();
            });
            LIVE.with(|c| {
                if let Ok(mut slot) = c.try_borrow_mut() {
                    *slot = None;
                }
            });
            // Issue #78: closing the preview must **not** post WM_QUIT to the
            // shell thread. The nested preview loop exits on the `closed`
            // flag; a leaked WM_QUIT would otherwise break the outer shell
            // message loop and terminate the whole process. Process exit is
            // owned by the shell's explicit exit commands only.
            0
        }
        _ => DefWindowProcA(hwnd, msg, wp, lp),
    }
}

/// Create the window, load `image`, and run until it closes.
///
/// Returns the preview (for the caller to read `draw_requested` and the
/// saved path) — **not** a live window: the caller owns it afterwards and
/// must not call `run` twice.
/// Translate the state machine's action set into Win32 / channel calls on
/// the preview thread. Panel actions are no-ops here: the panel is owned by
/// the shell message loop.
fn apply_actions(actions: &[Action], hwnd: HWND, editor: &Option<EditorHandle>) {
    for action in actions {
        unsafe {
            match *action {
                Action::Show(Role::Preview) => {
                    if IsWindowVisible(hwnd) == FALSE {
                        ShowWindow(hwnd, SW_SHOW);
                    }
                }
                Action::Hide(Role::Preview) => {
                    ShowWindow(hwnd, SW_HIDE);
                }
                Action::Foreground(Role::Preview) => force_foreground(hwnd),
                Action::Show(Role::Draw) | Action::Foreground(Role::Draw) => {
                    if let Some(e) = editor {
                        e.raise();
                    }
                }
                Action::Hide(Role::Draw) => {
                    if let Some(e) = editor {
                        e.close();
                    }
                }
                Action::Show(Role::Panel)
                | Action::Hide(Role::Panel)
                | Action::Foreground(Role::Panel) => {}
                Action::Restore(_) => {
                    // Resolved to Show/Hide by `VisState::resolve` before this
                    // layer runs; an unresolved restore here is a wiring bug.
                    eprintln!(
                        "[preview] unresolved Restore action reached the execution layer; skipping"
                    );
                }
            }
        }
    }
}

/// True while a preview message loop is live on this thread. The shell uses
/// this to reuse the window: a new capture becomes a new tab, not a new
/// top-level window (spec 04 §11 Tabs).
pub fn is_open() -> bool {
    !OPEN_PREVIEW.load(Ordering::Acquire).is_null()
}

/// HWND of the live preview, if one is open. The shell uses this to hide the
/// preview around a capture without owning the preview thread.
pub fn hwnd() -> Option<HWND> {
    let raw = OPEN_PREVIEW.load(Ordering::Acquire);
    if raw.is_null() {
        None
    } else {
        Some(raw as HWND)
    }
}

/// Box `image` into an `LPARAM` for `WM_APP_ADD_TAB`.
pub(super) fn pack_tab_payload(image: RgbaImage) -> LPARAM {
    Box::into_raw(Box::new(image)) as LPARAM
}

/// Reclaim a boxed `RgbaImage` from `WM_APP_ADD_TAB`'s `lParam`.
pub(super) fn take_tab_payload(lp: LPARAM) -> Option<RgbaImage> {
    if lp == 0 {
        return None;
    }
    Some(*unsafe { Box::from_raw(lp as *mut RgbaImage) })
}

/// Add a capture to the live preview as a new tab. Returns false when no
/// preview is open, so the caller can fall back to `run_preview`.
pub fn add_capture(image: RgbaImage) -> bool {
    let raw = OPEN_PREVIEW.load(Ordering::Acquire);
    if raw.is_null() {
        return false;
    }
    let hwnd = raw as HWND;
    // E-P0-2: pass payload in `lParam` to match `WM_APP_ADD_TAB` in `dispatch()`.
    let payload = pack_tab_payload(image);
    let posted = unsafe { PostMessageW(hwnd, WM_APP_ADD_TAB, 0, payload) } != 0;
    if !posted {
        // The target died between the check and the post; reclaim the image.
        let _ = take_tab_payload(payload);
        return false;
    }
    true
}

pub fn run_preview(
    settings: ProgramSettings,
    image: RgbaImage,
    editor: Option<EditorHandle>,
) -> Option<Preview> {
    if add_capture(image.clone()) {
        return None;
    }
    let mut preview = Box::new(Preview::new(settings, editor)?);
    let ptr: *mut Preview = &mut *preview;
    let hwnd = preview.hwnd;
    let guard = LiveSessionGuard::enter(ptr, hwnd);
    preview.open(image);
    preview.run();
    drop(guard);
    Some(*preview)
}

#[cfg(test)]
mod safety_tests {
    use super::*;

    #[test]
    fn live_session_guard_clears_open_preview_and_live_on_panic() {
        let fake_hwnd = 0x1234usize as HWND;
        let res = std::panic::catch_unwind(|| {
            let _guard = LiveSessionGuard::enter(std::ptr::null_mut(), fake_hwnd);
            assert!(is_open());
            assert_eq!(hwnd(), Some(fake_hwnd));
            panic!("simulated preview panic");
        });
        assert!(res.is_err());
        assert!(!is_open(), "OPEN_PREVIEW must be cleared after panic");
        assert_eq!(hwnd(), None);
    }

    #[test]
    fn with_live_rejects_reentrant_borrow_without_aliasing() {
        let mut p = Preview {
            hwnd: std::ptr::null_mut(),
            image: None,
            tabs: Vec::new(),
            active_tab: 0,
            sel: None,
            sel_mode: SelMode::Rect,
            drag_mode: DragMode::None,
            freehand: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            hbmp: std::ptr::null_mut(),
            mem_dc: std::ptr::null_mut(),
            bits: std::ptr::null_mut(),
            gdi: GdiCache::empty(),
            zoom: 100.0,
            fit: true,
            scroll: (0, 0),
            settings: crate::config::ProgramSettings::default(),
            draw_requested: false,
            closed: false,
            editor: None,
            last_saved: None,
            vis: VisState::new(),
            opened_at: None,
            last_status: String::new(),
        };
        let _guard = LiveSessionGuard::enter(&mut p as *mut Preview, std::ptr::null_mut());
        let nested = with_live(|_outer| with_live(|_inner| 123usize));
        assert_eq!(
            nested,
            Some(None),
            "nested with_live must not alias &mut Preview"
        );
    }
}
