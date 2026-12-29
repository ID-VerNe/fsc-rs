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

use crate::config::{IconSize, ProgramSettings, SingleKeyShortcutMode};
use crate::image::RgbaImage;
use crate::ui_focus::{draw_focus_ring, ZoneFocus};
#[cfg(test)]
use windows_sys::Win32::Foundation::COLORREF;
use windows_sys::Win32::Foundation::HINSTANCE;
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_CLASS_ALREADY_EXISTS, FALSE, HWND, LPARAM, LRESULT, POINT, RECT, TRUE,
    WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    ClientToScreen, CreateCompatibleDC, CreatePen, CreateSolidBrush, DeleteDC, DeleteObject,
    Ellipse, FillRect, GetObjectA, GetStockObject, LineTo, MoveToEx, Polyline, Rectangle,
    RoundRect, SelectObject, SetBkMode, SetStretchBltMode, SetTextColor, StretchBlt, TextOutW,
    BITMAP, DEFAULT_GUI_FONT, HALFTONE, HBITMAP, HDC, NULL_BRUSH, PS_DOT, PS_SOLID, SRCCOPY,
    TRANSPARENT,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows_sys::Win32::UI::Accessibility::NotifyWinEvent;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};
use windows_sys::Win32::UI::Shell::{DragFinish, DragQueryFileW, HDROP};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, AppendMenuW, CreatePopupMenu, CreateWindowExA, DestroyMenu, DestroyWindow,
    DispatchMessageA, GetClientRect, GetCursorPos, GetMessageA, GetSystemMetrics, IsWindowVisible,
    KillTimer, LoadCursorA, MessageBoxW, PostMessageW, RegisterClassExA, SetForegroundWindow,
    SetTimer, ShowWindow, TrackPopupMenu, TranslateMessage, UnregisterClassA, CHILDID_SELF,
    CS_HREDRAW, CS_VREDRAW, EVENT_OBJECT_LIVEREGIONCHANGED, IDC_ARROW, IDYES, MB_DEFBUTTON2,
    MB_ICONERROR, MB_ICONWARNING, MB_OK, MB_YESNO, MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING,
    MSG, OBJID_CLIENT, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, SW_HIDE, SW_SHOW, TPM_RETURNCMD, TPM_RIGHTBUTTON, WS_EX_ACCEPTFILES,
    WS_OVERLAPPEDWINDOW,
};

use crate::editor::host::{EditorHandle, Result as DrawResult};
use crate::winvis::{force_foreground, Action, Role, VisState, WinEvent};

/// Poll interval for the Draw page's replies, in ms. The page reports OK /
/// Cancel over a channel and this thread is blocked in `GetMessageA`, so
/// something has to drain it; a timer is the cheapest thing that does.
const POLL_MS: u32 = 30;
const POLL_TIMER: usize = 1;
/// Auto-clear interval for transient status bar feedback (e.g. copy status).
const STATUS_CLEAR_MS: u32 = 3000;
const STATUS_CLEAR_TIMER: usize = 2;

/// Mat colour behind the image (`EditorBackgroundColor`, `0xC8C8C8` in
/// `fsc.db`; spec 04 §5.2).
#[cfg(test)]
const MAT_COLOR: COLORREF = crate::theme::ThemePalette::LIGHT_DEFAULT
    .mat_bg
    .to_colorref();
/// Top action band ("ImgFrame.MainDock" in `TIMGFRAME.json`, simplified
/// to the operations this shell implements) and bottom status strip.
const TOOLBAR_H: i32 = 98;
const TAB_H: i32 = crate::dpi::MIN_TARGET_PX;
const STATUS_H: i32 = 20;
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
    (x, y, w, h): (i32, i32, i32, i32),
    (vx, vy, vw, vh): (i32, i32, i32, i32),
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
#[cfg(test)]
use toolbar::toolbar_layout;
pub use toolbar::toolbar_metrics;
use toolbar::{active_tier, preview_tooltip_specs, tab_strip_layout, toolbar_layout_for_dpi};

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
/// Posted by the background save worker when a Preview save or Save All fails,
/// so the preview UI thread displays `show_error_box(hwnd, t("err.save"))`.
const WM_APP_SAVE_ERR: u32 = 0x8000 + 0x52;
const WM_APP_A11Y_ACTION: u32 = 0x8000 + 0x53;
/// Posted by the background save worker when a Preview save or Save All
/// succeeds, carrying the saved paths and tab edit revisions in `lParam`.
const WM_APP_SAVE_OK: u32 = 0x8000 + 0x54;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SavedTabEntry {
    pub(super) tab_id: Option<u64>,
    pub(super) edit_rev: u64,
    pub(super) path: std::path::PathBuf,
}

pub(super) struct ActiveTabSaveSnapshot {
    pub(super) image: Arc<RgbaImage>,
    pub(super) tab_meta: Option<(u64, u64)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SaveCompletedPayload {
    pub(super) entries: Vec<SavedTabEntry>,
}

fn post_save_completed(hwnd_raw: usize, payload: SaveCompletedPayload) {
    let fallback_path = payload.entries.first().map(|e| e.path.clone());
    if hwnd_raw == 0 {
        if let Some(p) = fallback_path {
            crate::shell::record_last_saved_path_from_ui(&p);
        }
        return;
    }
    let lp = Box::into_raw(Box::new(payload)) as LPARAM;
    let posted = unsafe { PostMessageW(hwnd_raw as HWND, WM_APP_SAVE_OK, 0, lp) } != 0;
    if !posted {
        let reclaimed = unsafe { Box::from_raw(lp as *mut SaveCompletedPayload) };
        if let Some(entry) = reclaimed.entries.first() {
            crate::shell::record_last_saved_path_from_ui(&entry.path);
        }
    }
}

fn take_save_completed_payload(lp: LPARAM) -> Option<SaveCompletedPayload> {
    if lp == 0 {
        return None;
    }
    Some(*unsafe { Box::from_raw(lp as *mut SaveCompletedPayload) })
}

const A11Y_ACTION_INVOKE: usize = 1;
const A11Y_ACTION_SELECT: usize = 2;
const A11Y_ACTION_SET_FOCUS: usize = 3;

const A11Y_TOOLBAR_BASE: i32 = 100;
const A11Y_TAB_STRIP_ID: crate::a11y::NodeId = crate::a11y::NodeId(200);
const A11Y_NEW_TAB_ID: crate::a11y::NodeId = crate::a11y::NodeId(201);
const A11Y_TAB_ITEM_BASE: i32 = 300;
const A11Y_TAB_CLOSE_BASE: i32 = 400;
const A11Y_STATUS_BAR_ID: crate::a11y::NodeId = crate::a11y::NodeId(500);
const A11Y_CANVAS_ID: crate::a11y::NodeId = crate::a11y::NodeId(501);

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
    ConfirmCloseTab {
        hwnd: HWND,
        tab_id: u64,
        tab_name: String,
    },
    ConfirmCloseOtherTabs {
        hwnd: HWND,
        keep_tab_id: u64,
        dirty_count: usize,
    },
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

fn confirm_discard_message_box(hwnd: HWND, text: &str) -> bool {
    unsafe {
        let msg = wide(text);
        let caption = wide("FastStone Editor");
        MessageBoxW(
            hwnd,
            msg.as_ptr(),
            caption.as_ptr(),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        ) == IDYES
    }
}

fn confirm_discard_box(hwnd: HWND) -> bool {
    confirm_discard_message_box(hwnd, crate::i18n::t("prev.confirm_discard_msg"))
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
                DeferredAction::ConfirmCloseTab {
                    hwnd,
                    tab_id,
                    tab_name,
                } => {
                    let msg =
                        crate::i18n::t("prev.confirm_discard_tab_msg").replace("{name}", &tab_name);
                    if confirm_discard_message_box(hwnd, &msg) {
                        let _ = with_live(|p| p.force_close_tab_by_id(tab_id));
                    }
                }
                DeferredAction::ConfirmCloseOtherTabs {
                    hwnd,
                    keep_tab_id,
                    dirty_count,
                } => {
                    let msg = crate::i18n::t("prev.confirm_discard_other_tabs_msg")
                        .replace("{n}", &dirty_count.to_string());
                    if confirm_discard_message_box(hwnd, &msg) {
                        let _ = with_live(|p| p.force_close_other_tabs(keep_tab_id));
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
                    let (defaults, jpeg_quality) = with_live(|p| {
                        let defaults =
                            crate::shell::output::resolve_save_dialog_defaults(&p.settings);
                        let quality = p.settings.jpeg_quality.unwrap_or(90).clamp(1, 100) as u8;
                        (defaults, Some(quality))
                    })
                    .unwrap_or_else(|| {
                        let s = ProgramSettings::default();
                        (
                            crate::shell::output::resolve_save_dialog_defaults(&s),
                            Some(90),
                        )
                    });
                    if let Some(path) = crate::editor::filedialog::save_image(
                        &defaults.filename,
                        Some(&defaults.initial_dir),
                        hwnd,
                    ) {
                        let hwnd_raw = hwnd as usize;
                        if all_tabs {
                            let items = with_live(|p| p.snapshot_all_tab_saves_with_meta(&path));
                            match items {
                                Some(items) if !items.is_empty() => {
                                    let mut worker_items = Vec::with_capacity(items.len());
                                    let mut meta = Vec::with_capacity(items.len());
                                    for (img, p, tab_id, edit_rev) in items {
                                        worker_items.push((img, p));
                                        meta.push((tab_id, edit_rev));
                                    }
                                    crate::save_worker::submit_batch(
                                        worker_items,
                                        jpeg_quality,
                                        move |res| match res {
                                            Ok(paths) => {
                                                let entries = paths
                                                    .into_iter()
                                                    .zip(meta)
                                                    .map(|(path, (tab_id, edit_rev))| {
                                                        SavedTabEntry {
                                                            tab_id: Some(tab_id),
                                                            edit_rev,
                                                            path,
                                                        }
                                                    })
                                                    .collect();
                                                post_save_completed(
                                                    hwnd_raw,
                                                    SaveCompletedPayload { entries },
                                                );
                                            }
                                            Err(_) => {
                                                if hwnd_raw != 0 {
                                                    unsafe {
                                                        PostMessageW(
                                                            hwnd_raw as HWND,
                                                            WM_APP_SAVE_ERR,
                                                            0,
                                                            0,
                                                        );
                                                    }
                                                }
                                            }
                                        },
                                    );
                                }
                                Some(_) => show_error_box(hwnd, crate::i18n::t("err.save")),
                                None => {}
                            }
                        } else {
                            let snap = with_live(|p| p.snapshot_active_tab_save()).flatten();
                            if let Some(ActiveTabSaveSnapshot { image, tab_meta }) = snap {
                                crate::save_worker::submit_single(
                                    image,
                                    path,
                                    jpeg_quality,
                                    move |res| match res {
                                        Ok(saved_path) => {
                                            let (tab_id, edit_rev) = match tab_meta {
                                                Some((id, rev)) => (Some(id), rev),
                                                None => (None, 0),
                                            };
                                            post_save_completed(
                                                hwnd_raw,
                                                SaveCompletedPayload {
                                                    entries: vec![SavedTabEntry {
                                                        tab_id,
                                                        edit_rev,
                                                        path: saved_path,
                                                    }],
                                                },
                                            );
                                        }
                                        Err(_) => {
                                            if hwnd_raw != 0 {
                                                unsafe {
                                                    PostMessageW(
                                                        hwnd_raw as HWND,
                                                        WM_APP_SAVE_ERR,
                                                        0,
                                                        0,
                                                    );
                                                }
                                            }
                                        }
                                    },
                                );
                            } else {
                                show_error_box(hwnd, crate::i18n::t("err.save"));
                            }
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

/// Focusable regions of the preview window in reading order (`F6` / `Tab`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PreviewZone {
    Toolbar,
    Tabs,
    Canvas,
}

/// Focusable controls inside the preview tab strip in visual reading order:
/// each visible tab body, its close button, and the trailing `+` button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TabFocusItem {
    Tab(usize),
    CloseTab(usize),
    NewTab,
}

pub(super) fn default_preview_focus() -> ZoneFocus<PreviewZone, 3> {
    ZoneFocus::new(
        [PreviewZone::Toolbar, PreviewZone::Tabs, PreviewZone::Canvas],
        2,
    )
}

/// Compute the visual tab-strip focus targets and their client-area rects.
/// Matches the exact DPI-scaled layout used by `paint_chrome` and `tab_click`.
pub(super) fn tab_focus_items(
    tab_count: usize,
    client_w: i32,
    dpi: u32,
) -> Vec<(TabFocusItem, RECT)> {
    let layout = tab_strip_layout(tab_count, client_w, dpi);
    let mut out = Vec::with_capacity(layout.tabs.len() * 2 + 1);
    for slot in &layout.tabs {
        out.push((
            TabFocusItem::Tab(slot.idx),
            RECT {
                left: slot.rect.left,
                top: slot.rect.top,
                right: slot.close_rect.left,
                bottom: slot.rect.bottom,
            },
        ));
        out.push((TabFocusItem::CloseTab(slot.idx), slot.close_rect));
    }
    out.push((TabFocusItem::NewTab, layout.plus_rect));
    out
}

/// Whether a single-character preview shortcut (WCAG 2.2 SC 2.1.4) should fire
/// given the configured mode, active focus zone, and modifier keys.
pub(super) fn should_fire_single_char_shortcut(
    mode: SingleKeyShortcutMode,
    zone: PreviewZone,
    ctrl: bool,
    alt: bool,
) -> bool {
    zone == PreviewZone::Canvas && mode.matches_single_key(ctrl, alt)
}

pub(super) fn is_zoom_in_vk(vk: u32) -> bool {
    matches!(vk, 0xBB /* VK_OEM_PLUS */ | 0x6B /* VK_ADD */)
}

pub(super) fn is_zoom_out_vk(vk: u32) -> bool {
    matches!(vk, 0xBD /* VK_OEM_MINUS */ | 0x6D /* VK_SUBTRACT */)
}

pub struct Preview {
    hwnd: HWND,
    image: Option<Arc<RgbaImage>>,
    /// Multiple captures in one editor window (spec 04 §11 Tabs). `image`
    /// is the active tab's pixels; inactive tabs share immutable frames via
    /// `Arc<RgbaImage>`.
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
    settings: ProgramSettings,
    /// Keyboard focus zone and roving item indices across toolbar, tabs, and canvas.
    focus: ZoneFocus<PreviewZone, 3>,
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
    /// Native Win32 tooltip host for toolbar buttons, tab close boxes, and `+`.
    tooltip: crate::win32_tooltip::TooltipHost,
    /// Last `(tier, lang, client_w, tab_count, dpi)` synced into `tooltip`.
    tooltip_state: Option<(IconSize, crate::i18n::Lang, i32, usize, u32)>,
    /// Transient status message displayed in the bottom status bar and
    /// announced to assistive technologies on copy success.
    status_message: Option<String>,
    /// Last status-bar string announced via UI Automation.
    last_status: String,
}

impl Preview {
    pub(super) fn dpi(&self) -> u32 {
        crate::dpi::window_dpi(self.hwnd)
    }

    pub(super) fn toolbar_h(&self) -> i32 {
        crate::dpi::scale_i32(TOOLBAR_H, self.dpi())
    }

    pub(super) fn tab_h(&self) -> i32 {
        crate::dpi::scale_i32(TAB_H, self.dpi())
    }

    pub(super) fn status_h(&self) -> i32 {
        crate::dpi::scale_i32(STATUS_H, self.dpi())
    }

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
                (
                    settings.last_x.unwrap_or(327) as i32,
                    settings.last_y.unwrap_or(191) as i32,
                    settings.last_width.unwrap_or(698) as i32,
                    settings.last_height.unwrap_or(478) as i32,
                ),
                (va, vt, vw.max(800), vh.max(600)),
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
            let tooltip = crate::win32_tooltip::TooltipHost::create(hwnd);

            let p = Preview {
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
                focus: default_preview_focus(),
                draw_requested: false,
                closed: false,
                editor,
                last_saved: None,
                vis: VisState::new(),
                opened_at: None,
                tooltip,
                tooltip_state: None,
                status_message: None,
                last_status: String::new(),
            };
            p.sync_menu_checks();
            let initial_snapshot = p.build_a11y_snapshot(w, h);
            let target_raw = hwnd as usize;
            crate::a11y::register_window(
                hwnd,
                initial_snapshot,
                Some(std::sync::Arc::new(move |req| {
                    let (kind, node_id) = match req {
                        crate::a11y::A11yAction::Invoke(id) => (A11Y_ACTION_INVOKE, id),
                        crate::a11y::A11yAction::Select(id) => (A11Y_ACTION_SELECT, id),
                        crate::a11y::A11yAction::SetFocus(id) => (A11Y_ACTION_SET_FOCUS, id),
                    };
                    PostMessageW(
                        target_raw as HWND,
                        WM_APP_A11Y_ACTION,
                        kind,
                        node_id.0 as LPARAM,
                    );
                })),
            );
            Some(p)
        }
    }

    /// Load `image` into the active (or new) tab and invalidate without
    /// invoking synchronous window-activation calls.
    fn load_open_image(&mut self, image: RgbaImage) -> HWND {
        unsafe {
            let image = Arc::new(image);
            // A second capture into a live editor adds a tab rather than
            // replacing the first (spec 04 §11 Tabs).
            if self.image.is_some() && !self.tabs.is_empty() {
                self.sync_active_tab();
                let n = self.tabs.len() + 1;
                self.tabs.push(Tab::new(
                    crate::i18n::t("prev.tab_capture").replace("{n}", &n.to_string()),
                    Arc::clone(&image),
                ));
                self.active_tab = self.tabs.len() - 1;
            } else {
                self.tabs = vec![Tab::new(
                    crate::i18n::t("prev.tab_capture").replace("{n}", "1"),
                    Arc::clone(&image),
                )];
                self.active_tab = 0;
            }
            self.undo.clear();
            self.redo.clear();
            self.drag_mode = DragMode::None;
            self.sel = None;
            self.reload_dib(&image);
            self.image = Some(image);
            // Spec 04 §7: a freshly loaded image is shown fitted.
            self.fit = true;
            self.zoom = 100.0;
            self.scroll = (0, 0);
            self.opened_at = Some(std::time::Instant::now());
            self.sync_tooltips();
            self.invalidate();
            self.notify_tabs_added();
            self.hwnd
        }
    }

    pub(super) fn sync_tooltips(&mut self) {
        if self.hwnd.is_null() {
            return;
        }
        let client_w = unsafe {
            let mut rc = RECT::default();
            if GetClientRect(self.hwnd, &mut rc) == 0 {
                return;
            }
            rc.right
        };
        let tier = active_tier();
        let lang = crate::i18n::current();
        let dpi = self.dpi();
        let specs = preview_tooltip_specs(tier, client_w, self.tabs.len(), dpi);
        let entries: Vec<(u32, RECT, &str)> = specs
            .into_iter()
            .map(|(id, rect, key)| (id, rect, crate::i18n::tr(lang, key)))
            .collect();
        self.tooltip.sync(&entries);
        self.tooltip_state = Some((tier, lang, client_w, self.tabs.len(), dpi));
    }

    pub(super) fn sync_tooltips_if_needed(&mut self) {
        if self.hwnd.is_null() {
            return;
        }
        let client_w = unsafe {
            let mut rc = RECT::default();
            if GetClientRect(self.hwnd, &mut rc) == 0 {
                return;
            }
            rc.right
        };
        let state = (
            active_tier(),
            crate::i18n::current(),
            client_w,
            self.tabs.len(),
            self.dpi(),
        );
        if self.tooltip_state != Some(state) {
            self.sync_tooltips();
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

    pub(super) fn client_width(&self) -> i32 {
        if self.hwnd.is_null() {
            return 994;
        }
        let mut rc = RECT::default();
        unsafe {
            if GetClientRect(self.hwnd, &mut rc) == 0 {
                994
            } else {
                rc.right.max(1)
            }
        }
    }

    pub(super) fn focus_zone_counts(&self) -> [usize; 3] {
        let cw = self.client_width();
        let tb_count =
            toolbar_layout_for_dpi(active_tier(), cw, &Self::toolbar_buttons(), self.dpi()).len();
        let tab_count = tab_focus_items(self.tabs.len(), cw, self.dpi()).len();
        [tb_count, tab_count, 1]
    }

    fn client_point_to_screen(&self, pt: POINT) -> POINT {
        let mut out = pt;
        if !self.hwnd.is_null() {
            unsafe {
                ClientToScreen(self.hwnd, &mut out);
            }
        }
        out
    }

    /// Anchor point for keyboard-invoked `WM_CONTEXTMENU` (`lp == -1`):
    /// active selection center if a non-empty selection exists, otherwise
    /// canvas center, converted to screen coordinates.
    pub(super) fn keyboard_context_menu_anchor(&self) -> POINT {
        if let (Some(sel), Some((dst, z))) = (self.sel.filter(|s| !s.is_empty()), self.view_rect())
        {
            let cx = dst.left + (((sel.l + sel.r) as f32 * 0.5) * z).round() as i32;
            let cy = dst.top + (((sel.t + sel.b) as f32 * 0.5) * z).round() as i32;
            return self.client_point_to_screen(POINT { x: cx, y: cy });
        }
        let mut rc = RECT::default();
        if !self.hwnd.is_null() {
            unsafe {
                GetClientRect(self.hwnd, &mut rc);
            }
        }
        let cx = (rc.left + rc.right) / 2;
        let top = TOOLBAR_H + TAB_H;
        let bottom = (rc.bottom - STATUS_H).max(top);
        let cy = (top + bottom) / 2;
        self.client_point_to_screen(POINT { x: cx, y: cy })
    }

    pub(super) fn activate_focused_chrome(&mut self) -> bool {
        let cw = self.client_width();
        match self.focus.zone() {
            PreviewZone::Toolbar => {
                let layout =
                    toolbar_layout_for_dpi(active_tier(), cw, &Self::toolbar_buttons(), self.dpi());
                let idx = self.focus.index_for(PreviewZone::Toolbar);
                if let Some(tr) = layout.get(idx) {
                    let anchor = self.client_point_to_screen(POINT {
                        x: tr.left,
                        y: tr.top + tr.h,
                    });
                    self.activate_toolbar_button(tr.idx, Some(anchor));
                    return true;
                }
                false
            }
            PreviewZone::Tabs => {
                let items = tab_focus_items(self.tabs.len(), cw, self.dpi());
                let idx = self.focus.index_for(PreviewZone::Tabs);
                if let Some(&(item, _)) = items.get(idx) {
                    match item {
                        TabFocusItem::Tab(i) => self.switch_tab(i),
                        TabFocusItem::CloseTab(i) => {
                            self.close_tab(i);
                            let new_len = tab_focus_items(self.tabs.len(), cw, self.dpi()).len();
                            if let Some(list) = self.focus.list_mut(PreviewZone::Tabs) {
                                list.clamp(new_len);
                            }
                        }
                        TabFocusItem::NewTab => self.open_file_tab(),
                    }
                    self.invalidate();
                    return true;
                }
                false
            }
            PreviewZone::Canvas => false,
        }
    }

    pub(super) fn handle_key_event(&mut self, vk: u32, ctrl: bool, shift: bool, alt: bool) -> bool {
        const VK_TAB_U32: u32 = 0x09;
        const VK_RETURN_U32: u32 = 0x0D;
        const VK_ESCAPE_U32: u32 = 0x1B;
        const VK_SPACE_U32: u32 = 0x20;
        const VK_END_U32: u32 = 0x23;
        const VK_HOME_U32: u32 = 0x24;
        const VK_LEFT_U32: u32 = 0x25;
        const VK_UP_U32: u32 = 0x26;
        const VK_RIGHT_U32: u32 = 0x27;
        const VK_DOWN_U32: u32 = 0x28;
        const VK_DELETE_U32: u32 = 0x2E;
        const VK_F6_U32: u32 = 0x75;

        let counts = self.focus_zone_counts();

        // F6 / Shift+F6 cycles focus zones (Toolbar <-> Tabs <-> Canvas).
        if vk == VK_F6_U32 && !ctrl && !alt {
            self.focus.has_focus = true;
            self.focus.cycle_zone(!shift, &counts);
            self.invalidate();
            self.sync_a11y_focus();
            return true;
        }

        // Ctrl+Tab cycles open image tabs; unmodified Tab / Shift+Tab traverses
        // focusable controls in visual reading order.
        if vk == VK_TAB_U32 && ctrl && !alt {
            self.cycle_tab();
            return true;
        }
        if vk == VK_TAB_U32 && !ctrl && !alt {
            self.focus.has_focus = true;
            self.focus.tab_step(!shift, &counts);
            self.invalidate();
            self.sync_a11y_focus();
            return true;
        }

        // Chrome-zone arrow / Home / End / Enter / Space navigation.
        if !ctrl && !alt && self.focus.zone() != PreviewZone::Canvas {
            let zone_len = match self.focus.zone() {
                PreviewZone::Toolbar => counts[0],
                PreviewZone::Tabs => counts[1],
                PreviewZone::Canvas => counts[2],
            };
            match vk {
                VK_LEFT_U32 | VK_UP_U32 => {
                    self.focus.has_focus = true;
                    self.focus.active_list_mut().prev(zone_len);
                    self.invalidate();
                    self.sync_a11y_focus();
                    return true;
                }
                VK_RIGHT_U32 | VK_DOWN_U32 => {
                    self.focus.has_focus = true;
                    self.focus.active_list_mut().next(zone_len);
                    self.invalidate();
                    self.sync_a11y_focus();
                    return true;
                }
                VK_HOME_U32 => {
                    self.focus.has_focus = true;
                    self.focus.active_list_mut().set(0, zone_len);
                    self.invalidate();
                    self.sync_a11y_focus();
                    return true;
                }
                VK_END_U32 => {
                    self.focus.has_focus = true;
                    if zone_len > 0 {
                        self.focus.active_list_mut().set(zone_len - 1, zone_len);
                    }
                    self.invalidate();
                    self.sync_a11y_focus();
                    return true;
                }
                VK_RETURN_U32 | VK_SPACE_U32 => {
                    self.focus.has_focus = true;
                    return self.activate_focused_chrome();
                }
                _ => {}
            }
        }

        // Standard Ctrl+<key> accelerators (always active regardless of focus zone).
        if ctrl && !alt {
            match vk as u8 {
                b'Z' | b'z' if shift => {
                    self.redo();
                    return true;
                }
                b'Z' | b'z' => {
                    self.undo();
                    return true;
                }
                b'Y' | b'y' => {
                    self.redo();
                    return true;
                }
                b'A' | b'a' => {
                    self.select_all();
                    return true;
                }
                b'R' | b'r' => {
                    self.resize_menu();
                    return true;
                }
                b'C' | b'c' if shift => {
                    self.copy_with_feedback(true);
                    return true;
                }
                b'C' | b'c' => {
                    self.copy_with_feedback(false);
                    return true;
                }
                b'X' | b'x' => {
                    self.copy_selection(true);
                    return true;
                }
                b'V' | b'v' => {
                    self.paste_clipboard();
                    return true;
                }
                b'P' | b'p' => {
                    self.print_image();
                    return true;
                }
                b'S' | b's' => {
                    self.save_png();
                    return true;
                }
                _ => {}
            }
        }

        // Zoom shortcuts advertised in `&View` menu: `+` and `-` (both main
        // keyboard OEM keys and numpad Add/Subtract).
        if !alt && is_zoom_in_vk(vk) {
            let z = self.effective_zoom_percent();
            self.zoom_to(z * 1.25);
            return true;
        }
        if !alt && is_zoom_out_vk(vk) {
            let z = self.effective_zoom_percent();
            self.zoom_to(z / 1.25);
            return true;
        }

        if !alt {
            match vk {
                VK_DELETE_U32 if !ctrl => {
                    self.delete_selection();
                    return true;
                }
                VK_LEFT_U32 | VK_RIGHT_U32 | VK_UP_U32 | VK_DOWN_U32 => {
                    let (dx, dy) = match vk {
                        VK_LEFT_U32 => (-1, 0),
                        VK_RIGHT_U32 => (1, 0),
                        VK_UP_U32 => (0, -1),
                        _ => (0, 1),
                    };
                    if self.sel.is_some() && self.sel_mode != SelMode::Pan {
                        let step = if ctrl { 10 } else { 1 };
                        if shift {
                            self.resize_selection_by(dx * step, dy * step);
                        } else {
                            self.nudge_selection(dx * step, dy * step);
                        }
                    } else {
                        let pan_step = if ctrl {
                            100
                        } else if shift {
                            50
                        } else {
                            20
                        };
                        self.scroll_by(dx * pan_step, dy * pan_step);
                    }
                    return true;
                }
                VK_ESCAPE_U32 if !ctrl => {
                    if !self.cancel_active_interaction() {
                        self.request_close_window();
                    }
                    return true;
                }
                _ => {}
            }
        }

        // Single-character shortcuts (WCAG 2.2 SC 2.1.4): suppressed whenever
        // toolbar or tab chrome has focus, or according to the user's
        // `SingleKeyShortcutMode` preference.
        let mode = self.settings.single_key_shortcut_mode();
        if !should_fire_single_char_shortcut(mode, self.focus.zone(), ctrl, alt) {
            return false;
        }
        match vk as u8 {
            b'X' | b'x' => {
                self.crop_selection();
                true
            }
            b'D' | b'd' => {
                self.open_draw();
                true
            }
            b'F' | b'f' => {
                self.fit_to_window();
                true
            }
            b'W' | b'w' => {
                self.fit_to_width();
                true
            }
            b'A' | b'a' => {
                self.actual_size();
                true
            }
            b'Z' | b'z' => {
                self.zoom_selection();
                true
            }
            b'R' | b'r' => {
                self.rotate_cw();
                true
            }
            b'L' | b'l' => {
                self.rotate_ccw();
                true
            }
            b'J' | b'j' => {
                self.flip_h();
                true
            }
            b'V' | b'v' => {
                self.flip_v();
                true
            }
            b'1'..=b'9' => {
                let idx = (vk - b'0' as u32) as usize;
                if let Some(&z) = ZOOM_STEPS.get(idx.wrapping_sub(1)) {
                    self.zoom_to(z);
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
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
        let Some(image) = self.image.as_deref().cloned() else {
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

    /// Apply a completed background Save As / Save All result on the Preview UI
    /// thread: clear `tab.dirty` only when the tab's current `edit_rev` still
    /// matches the saved revision, update last-saved tracking, show a transient
    /// status-bar confirmation, and invalidate the tab strip.
    pub(super) fn apply_save_completed(&mut self, payload: SaveCompletedPayload) {
        if payload.entries.is_empty() {
            return;
        }
        for entry in &payload.entries {
            if let Some(tab_id) = entry.tab_id {
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                    if tab.edit_rev == entry.edit_rev {
                        tab.dirty = false;
                    }
                }
            }
        }
        let primary_path = payload.entries[0].path.clone();
        self.last_saved = Some(primary_path.clone());
        self.settings.lastest_file_name_w = Some(primary_path.to_string_lossy().into_owned());
        if let Some(parent) = primary_path.parent() {
            if !parent.as_os_str().is_empty() {
                self.settings.last_save_as_path_w = Some(parent.to_string_lossy().into_owned());
            }
        }
        crate::shell::record_last_saved_path_from_ui(&primary_path);
        let msg = if payload.entries.len() == 1 {
            let name = primary_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| primary_path.display().to_string());
            crate::i18n::t("prev.status_saved").replace("{name}", &name)
        } else {
            crate::i18n::t("prev.status_saved_all")
                .replace("{n}", &payload.entries.len().to_string())
        };
        self.set_status_message(msg);
        self.notify_status_changed();
        self.invalidate();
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
                self.settings.lastest_file_name_w = Some(path.to_string_lossy().into_owned());
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        self.settings.last_save_as_path_w =
                            Some(parent.to_string_lossy().into_owned());
                    }
                }
                crate::shell::record_last_saved_path_from_ui(&path);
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
            let image = Arc::new(image);
            self.reload_dib(&image);
            self.image = Some(image);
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
        let dpi = crate::dpi::window_dpi(self.hwnd);
        let laid = toolbar_layout_for_dpi(active_tier(), client_w.max(1), &slots, dpi);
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
        root_children.push(A11Y_CANVAS_ID);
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
            id: A11Y_CANVAS_ID,
            parent: Some(crate::a11y::NodeId::ROOT),
            children: Vec::new(),
            role: crate::a11y::ControlRole::Pane,
            name: crate::i18n::t("draw.canvas").to_string(),
            automation_id: "preview.canvas".to_string(),
            rect_client: render::canvas_focus_rect(client_w.max(1), client_h.max(1), dpi),
            enabled: true,
            offscreen: false,
            live_setting: None,
            can_invoke: false,
            selection_container: false,
            selection_item: None,
        });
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
        snap.focused = self.focused_a11y_node_id(client_w);
        snap
    }

    /// Map the active `Preview::focus` (`ZoneFocus`) state to the corresponding
    /// UIA `NodeId` for `TreeSnapshot.focused`.
    pub(super) fn focused_a11y_node_id(&self, client_w: i32) -> Option<crate::a11y::NodeId> {
        if !self.focus.has_focus {
            return None;
        }
        let cw = client_w.max(1);
        match self.focus.zone() {
            PreviewZone::Toolbar => {
                let layout =
                    toolbar_layout_for_dpi(active_tier(), cw, &Self::toolbar_buttons(), self.dpi());
                let idx = self.focus.index_for(PreviewZone::Toolbar);
                layout
                    .get(idx)
                    .map(|r| crate::a11y::NodeId(A11Y_TOOLBAR_BASE + r.idx as i32))
            }
            PreviewZone::Tabs => {
                let items = tab_focus_items(self.tabs.len(), cw, self.dpi());
                let idx = self.focus.index_for(PreviewZone::Tabs);
                items.get(idx).map(|(item, _)| match *item {
                    TabFocusItem::Tab(i) => crate::a11y::NodeId(A11Y_TAB_ITEM_BASE + i as i32),
                    TabFocusItem::CloseTab(i) => {
                        crate::a11y::NodeId(A11Y_TAB_CLOSE_BASE + i as i32)
                    }
                    TabFocusItem::NewTab => A11Y_NEW_TAB_ID,
                })
            }
            PreviewZone::Canvas => Some(A11Y_CANVAS_ID),
        }
    }

    pub(super) fn sync_a11y_focus(&self) {
        if self.hwnd.is_null() {
            return;
        }
        crate::a11y::set_focused_node(self.hwnd, self.focused_a11y_node_id(self.client_width()));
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
        let new_len = tab_focus_items(self.tabs.len(), self.client_width(), self.dpi()).len();
        if let Some(list) = self.focus.list_mut(PreviewZone::Tabs) {
            list.clamp(new_len);
        }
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

    pub(super) fn pin_active_image(&self) {
        if let Some(img) = self.image.as_ref() {
            crate::pin::spawn_pinned(Arc::clone(img), None);
        }
    }

    pub(super) fn apply_a11y_set_focus(&mut self, node_id: crate::a11y::NodeId) -> bool {
        let id = node_id.0;
        let cw = self.client_width();
        if node_id == crate::a11y::NodeId::ROOT || node_id == A11Y_CANVAS_ID {
            self.focus.has_focus = true;
            self.focus.set_zone(PreviewZone::Canvas);
            return true;
        }
        let slots = Self::toolbar_buttons();
        let toolbar_count = slots.len() as i32;
        if (A11Y_TOOLBAR_BASE..A11Y_TOOLBAR_BASE + toolbar_count).contains(&id) {
            let btn_idx = (id - A11Y_TOOLBAR_BASE) as usize;
            let has_image = self.image.is_some();
            let has_sel = self.sel.filter(|s| !s.is_empty()).is_some();
            let enabled = match btn_idx {
                5 | 6 => true,
                4 | 7 | 8 => has_sel,
                _ => has_image,
            };
            if !enabled {
                return false;
            }
            let layout = toolbar_layout_for_dpi(active_tier(), cw, &slots, self.dpi());
            let Some(pos) = layout.iter().position(|r| r.idx == btn_idx) else {
                return false;
            };
            self.focus.has_focus = true;
            self.focus.set_zone(PreviewZone::Toolbar);
            if let Some(list) = self.focus.list_mut(PreviewZone::Toolbar) {
                list.set(pos, layout.len());
            }
            return true;
        }
        let target_tab_item = if node_id == A11Y_NEW_TAB_ID {
            Some(TabFocusItem::NewTab)
        } else if (A11Y_TAB_ITEM_BASE..A11Y_TAB_CLOSE_BASE).contains(&id) {
            Some(TabFocusItem::Tab((id - A11Y_TAB_ITEM_BASE) as usize))
        } else if (A11Y_TAB_CLOSE_BASE..A11Y_STATUS_BAR_ID.0).contains(&id) {
            Some(TabFocusItem::CloseTab((id - A11Y_TAB_CLOSE_BASE) as usize))
        } else {
            None
        };
        if let Some(target) = target_tab_item {
            let items = tab_focus_items(self.tabs.len(), cw, self.dpi());
            let Some(pos) = items.iter().position(|(item, _)| *item == target) else {
                return false;
            };
            self.focus.has_focus = true;
            self.focus.set_zone(PreviewZone::Tabs);
            if let Some(list) = self.focus.list_mut(PreviewZone::Tabs) {
                list.set(pos, items.len());
            }
            return true;
        }
        false
    }

    fn handle_a11y_action(&mut self, kind: usize, node_id: crate::a11y::NodeId) {
        let id = node_id.0;
        match kind {
            A11Y_ACTION_INVOKE => {
                let toolbar_count = Self::toolbar_buttons().len() as i32;
                if (A11Y_TOOLBAR_BASE..A11Y_TOOLBAR_BASE + toolbar_count).contains(&id) {
                    self.invoke_toolbar_button((id - A11Y_TOOLBAR_BASE) as usize);
                } else if node_id == A11Y_NEW_TAB_ID {
                    self.open_file_tab();
                } else if (A11Y_TAB_CLOSE_BASE..A11Y_STATUS_BAR_ID.0).contains(&id) {
                    let idx = (id - A11Y_TAB_CLOSE_BASE) as usize;
                    self.close_tab(idx);
                }
            }
            A11Y_ACTION_SELECT if (A11Y_TAB_ITEM_BASE..A11Y_TAB_CLOSE_BASE).contains(&id) => {
                let idx = (id - A11Y_TAB_ITEM_BASE) as usize;
                self.switch_tab(idx);
            }
            A11Y_ACTION_SET_FOCUS if self.apply_a11y_set_focus(node_id) => {
                if !self.hwnd.is_null() {
                    unsafe {
                        windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(self.hwnd);
                    }
                }
                self.invalidate();
                self.sync_a11y_focus();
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
                    p.sync_tooltips_if_needed();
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
        // A background save or Save All failed on the save worker: report it
        // on the preview UI thread.
        WM_APP_SAVE_ERR => {
            show_error_box(hwnd, crate::i18n::t("err.save"));
            0
        }
        // A background save or Save All succeeded on the save worker: clear
        // matching tab dirty flags, update last-saved tracking, and show a
        // transient status-bar confirmation.
        WM_APP_SAVE_OK => {
            if let Some(payload) = take_save_completed_payload(lp) {
                let _ = with_live_dispatch(|p| p.apply_save_completed(payload));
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
                let tb_h = p.toolbar_h();
                let tab_h = p.tab_h();
                if y < tb_h {
                    p.focus.set_zone(PreviewZone::Toolbar);
                    if let Some(hit_idx) = Preview::toolbar_hit(x, y) {
                        let cw = p.client_width();
                        let layout = toolbar_layout_for_dpi(
                            active_tier(),
                            cw,
                            &Preview::toolbar_buttons(),
                            p.dpi(),
                        );
                        if let Some(pos) = layout.iter().position(|r| r.idx == hit_idx) {
                            if let Some(list) = p.focus.list_mut(PreviewZone::Toolbar) {
                                list.set(pos, layout.len());
                            }
                        }
                    }
                    p.toolbar_click(x, y);
                    p.sync_a11y_focus();
                } else if y < tb_h + tab_h {
                    p.focus.set_zone(PreviewZone::Tabs);
                    p.tab_click(x, y);
                    p.sync_a11y_focus();
                } else {
                    p.focus.set_zone(PreviewZone::Canvas);
                    p.invalidate();
                    p.sync_a11y_focus();
                    p.start_selection(x, y);
                }
            });
            0
        }
        WM_DPICHANGED => {
            let suggested = lp as *const RECT;
            if !suggested.is_null() {
                let r = *suggested;
                SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            let _ = with_live_dispatch(|p| {
                p.sync_tooltips();
                p.invalidate();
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
        WM_SETFOCUS => {
            let _ = with_live(|p| {
                p.focus.has_focus = true;
                p.invalidate();
                p.sync_a11y_focus();
            });
            0
        }
        WM_KILLFOCUS => {
            let _ = with_live(|p| {
                p.focus.has_focus = false;
                p.invalidate();
                p.sync_a11y_focus();
            });
            0
        }
        WM_INITMENUPOPUP => {
            let _ = with_live(|p| {
                p.sync_menu_checks();
            });
            0
        }
        // TIMGFRAME.PopupMenu: full PopupMenu1 surface, reachable via both
        // mouse right-click and keyboard Shift+F10 / VK_APPS (`lp == -1`).
        WM_CONTEXTMENU => {
            let _ = with_live_dispatch(|p| {
                let anchor = if lp == -1 {
                    Some(p.keyboard_context_menu_anchor())
                } else {
                    Some(POINT {
                        x: (lp & 0xFFFF) as i16 as i32,
                        y: ((lp >> 16) & 0xFFFF) as i16 as i32,
                    })
                };
                p.context_menu_at(anchor);
            });
            0
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let vk = wp as u32;
            if tracing() {
                trace(
                    true,
                    format_args!("key msg={msg:#x} vk={vk:#04x} wp={wp:#x} lp={lp:#x}"),
                );
            }
            let ctrl = GetKeyState(VK_CONTROL as i32) as u32 & 0x8000 != 0;
            let shift = GetKeyState(VK_SHIFT as i32) as u32 & 0x8000 != 0;
            let alt = msg == WM_SYSKEYDOWN || (GetKeyState(VK_MENU as i32) as u32 & 0x8000 != 0);
            let handled = with_live_dispatch(|p| p.handle_key_event(vk, ctrl, shift, alt));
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
            } else if wp == STATUS_CLEAR_TIMER {
                let _ = with_live_dispatch(|p| p.clear_status_message());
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
                p.sync_tooltips();
                p.invalidate();
                p.sync_a11y();
            });
            crate::a11y::notify_children_invalidated(hwnd, crate::a11y::NodeId::ROOT);
            DefWindowProcA(hwnd, msg, wp, lp)
        }
        WM_SYSCOLORCHANGE => {
            crate::theme::refresh();
            let _ = with_live_dispatch(|p| {
                if let Some(ed) = &p.editor {
                    ed.refresh_theme();
                }
                p.refresh_theme();
                p.invalidate();
            });
            0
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
            if !hwnd.is_null() {
                KillTimer(hwnd, STATUS_CLEAR_TIMER);
            }
            let _ = with_live(|p| unsafe {
                p.closed = true;
                p.tooltip.destroy();
                p.tooltip_state = None;
                p.status_message = None;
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

/// Requests an open Preview window to close through `WM_CLOSE`, triggering the
/// unsaved-edits confirmation prompt if any tab is dirty. Returns `true` when
/// no Preview window remains open (either none was open or the user confirmed
/// closing), or `false` if the user canceled closing.
pub fn try_close_for_exit() -> bool {
    let Some(prev_hwnd) = hwnd() else {
        return true;
    };
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::SendMessageW(
            prev_hwnd,
            windows_sys::Win32::UI::WindowsAndMessaging::WM_CLOSE,
            0,
            0,
        );
    }
    !is_open()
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
            focus: default_preview_focus(),
            draw_requested: false,
            closed: false,
            editor: None,
            last_saved: None,
            vis: VisState::new(),
            opened_at: None,
            tooltip: crate::win32_tooltip::TooltipHost::empty(),
            tooltip_state: None,
            status_message: None,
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
