//! Modeless Win32 update status dialog.
//!
//! Runs on the shell thread without a nested modal loop so global hotkeys and
//! tray capture commands stay responsive while checking or downloading updates.
//! Supports `Checking`, `Downloading`, `Ready`, `Available`, `UpToDate`, and
//! `Failed` views, respecting per-monitor DPI (`src/dpi.rs`) and system theme /
//! High Contrast (`src/theme.rs`) without requiring a ComCtl32 v6 manifest.

use std::cell::RefCell;
use std::mem;
use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, FrameRect, GetSysColorBrush,
    InvalidateRect, SetBkColor, SetTextColor, COLOR_BTNFACE, COLOR_WINDOW, HBRUSH, HDC, HFONT,
    PAINTSTRUCT,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos,
    IsDialogMessageA, KillTimer, MoveWindow, PostMessageW, RegisterClassExW, SendMessageW,
    SetForegroundWindow, SetTimer, SetWindowPos, SetWindowTextW, ShowWindow, IDCANCEL, MSG,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWNORMAL,
    WM_CLOSE, WM_COMMAND, WM_CTLCOLORBTN, WM_CTLCOLOREDIT, WM_CTLCOLORSTATIC, WM_DESTROY,
    WM_DPICHANGED, WM_PAINT, WM_SETFONT, WM_SYSCOLORCHANGE, WM_TIMER, WNDCLASSEXW, WS_BORDER,
    WS_CAPTION, WS_CHILD, WS_EX_CONTROLPARENT, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VSCROLL,
};

use crate::updater::UpdateState;

pub mod model;

use model::{
    error_summary_key, format_progress_line, normalize_release_notes, progress_fraction,
    resolve_release_url, UpdateDialogView, DIALOG_WIDTH_96,
};

// Standard Win32 control style constants (matching src/settings_dialog/controls.rs).
const BS_PUSHBUTTON: u32 = 0x0000_0000;
const BS_DEFPUSHBUTTON: u32 = 0x0000_0001;
const BN_CLICKED: u16 = 0;
const ES_MULTILINE: u32 = 0x0004;
const ES_AUTOVSCROLL: u32 = 0x0040;
const ES_READONLY: u32 = 0x0800;
const SS_NOPREFIX: u32 = 0x0080;
const CF_UNICODETEXT: u32 = 13;

// Child control IDs.
const ID_BTN_INSTALL: usize = 3001;
const ID_BTN_LATER: usize = 3002;
const ID_BTN_RETRY: usize = 3003;
const ID_BTN_OPEN_RELEASES: usize = 3004;
const ID_BTN_DETAILS: usize = 3005;
const ID_BTN_COPY_DETAILS: usize = 3006;
const ID_BTN_CLOSE: usize = 3007;

const MARQUEE_TIMER_ID: usize = 0x5201;
const MARQUEE_INTERVAL_MS: u32 = 60;

#[derive(Clone, Copy)]
struct ControlLayout {
    hwnd: HWND,
    x96: i32,
    y96: i32,
    w96: i32,
    h96: i32,
}

struct UpdateDialogRuntime {
    hwnd: HWND,
    dpi: u32,
    font: HFONT,
    heading_font: HFONT,
    bg_brush: HBRUSH,
    surface_brush: HBRUSH,
    view: UpdateDialogView,
    details_expanded: bool,
    copied_feedback: bool,
    marquee_tick: u32,
    marquee_running: bool,
    // Controls
    heading: HWND,
    description: HWND,
    progress_label: HWND,
    notes_label: HWND,
    notes_edit: HWND,
    btn_details: HWND,
    btn_copy_details: HWND,
    btn_install: HWND,
    btn_later: HWND,
    btn_retry: HWND,
    btn_open_releases: HWND,
    btn_close: HWND,
}

impl Drop for UpdateDialogRuntime {
    fn drop(&mut self) {
        unsafe {
            if !self.font.is_null() {
                DeleteObject(self.font as _);
                self.font = ptr::null_mut();
            }
            if !self.heading_font.is_null() {
                DeleteObject(self.heading_font as _);
                self.heading_font = ptr::null_mut();
            }
            if !self.bg_brush.is_null() {
                DeleteObject(self.bg_brush as _);
                self.bg_brush = ptr::null_mut();
            }
            if !self.surface_brush.is_null() {
                DeleteObject(self.surface_brush as _);
                self.surface_brush = ptr::null_mut();
            }
        }
    }
}

enum DeferredAction {
    TriggerInstall,
    TriggerRetry,
    OpenReleasesUrl(String),
    CopyToClipboard(String),
    CloseDialog(HWND),
    ApplyViewLayout,
}

thread_local! {
    static DLG: RefCell<Option<Box<UpdateDialogRuntime>>> = const { RefCell::new(None) };
    static PENDING_ACTIONS: RefCell<Vec<DeferredAction>> = const { RefCell::new(Vec::new()) };
}

fn defer_action(action: DeferredAction) {
    PENDING_ACTIONS.with(|q| {
        if let Ok(mut v) = q.try_borrow_mut() {
            v.push(action);
        }
    });
}

fn with_dlg<R>(f: impl FnOnce(&mut UpdateDialogRuntime) -> R) -> Option<R> {
    DLG.with(|cell| {
        let mut slot = cell.try_borrow_mut().ok()?;
        slot.as_mut().map(|d| f(d))
    })
}

fn with_dlg_dispatch<R>(f: impl FnOnce(&mut UpdateDialogRuntime) -> R) -> Option<R> {
    let res = with_dlg(f);
    drain_deferred_actions();
    res
}

fn drain_deferred_actions() {
    loop {
        let batch: Vec<DeferredAction> = PENDING_ACTIONS.with(|q| {
            let Ok(mut v) = q.try_borrow_mut() else {
                return Vec::new();
            };
            mem::take(&mut *v)
        });
        if batch.is_empty() {
            break;
        }
        for action in batch {
            match action {
                DeferredAction::TriggerInstall => {
                    crate::shell::install_ready_update_from_dialog();
                }
                DeferredAction::TriggerRetry => {
                    crate::shell::retry_manual_update_from_dialog();
                }
                DeferredAction::OpenReleasesUrl(url) => {
                    let owner = hwnd().unwrap_or(ptr::null_mut());
                    open_releases_url(owner, &url);
                }
                DeferredAction::CopyToClipboard(text) => {
                    let owner = hwnd().unwrap_or(ptr::null_mut());
                    if copy_text_to_clipboard(owner, &text) {
                        with_dlg(|d| {
                            d.copied_feedback = true;
                            set_ctrl_text(
                                d.btn_copy_details,
                                crate::i18n::t("update.dialog.btn_copied"),
                            );
                        });
                    }
                }
                DeferredAction::CloseDialog(target) => {
                    if !target.is_null() {
                        unsafe {
                            DestroyWindow(target);
                        }
                    }
                }
                DeferredAction::ApplyViewLayout => {
                    apply_current_view();
                }
            }
        }
    }
}

/// Returns the active modeless update dialog `HWND`, if currently open.
pub fn hwnd() -> Option<HWND> {
    DLG.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|slot| slot.as_ref().map(|d| d.hwnd))
            .filter(|h| !h.is_null())
    })
}

/// Routes keyboard navigation (`Tab`, `Enter`, `Esc`) to the modeless update
/// dialog when it is open. Returns `true` if the message was consumed.
pub fn is_dialog_message(msg: &MSG) -> bool {
    let Some(dlg_hwnd) = hwnd() else {
        return false;
    };
    unsafe { IsDialogMessageA(dlg_hwnd, msg) != 0 }
}

/// Opens the modeless update dialog (or focuses it if already open) and renders
/// `state`.
pub fn open_or_focus(state: &UpdateState) {
    let next_view = UpdateDialogView::from_state(state);
    if let Some(existing) = hwnd() {
        with_dlg(|d| {
            let changed_variant = mem::discriminant(&d.view) != mem::discriminant(&next_view);
            d.view = next_view;
            if changed_variant {
                d.details_expanded = false;
                d.copied_feedback = false;
            }
        });
        apply_current_view();
        unsafe {
            ShowWindow(existing, SW_RESTORE);
            SetForegroundWindow(existing);
        }
        return;
    }

    create_dialog(next_view);
}

/// Updates the modeless update dialog in place if it is currently open. Does
/// nothing when the dialog is closed so background checks never pop up
/// unexpectedly.
pub fn sync_state(state: &UpdateState) {
    if hwnd().is_none() {
        return;
    }
    let next_view = UpdateDialogView::from_state(state);
    with_dlg(|d| {
        let changed_variant = mem::discriminant(&d.view) != mem::discriminant(&next_view);
        d.view = next_view;
        if changed_variant {
            d.details_expanded = false;
            d.copied_feedback = false;
        }
    });
    apply_current_view();
}

/// Refreshes theme brushes and repaints the dialog when system colors change.
pub fn refresh_theme() {
    with_dlg(|d| unsafe {
        let pal = crate::theme::current();
        if !d.bg_brush.is_null() {
            DeleteObject(d.bg_brush as _);
        }
        if !d.surface_brush.is_null() {
            DeleteObject(d.surface_brush as _);
        }
        d.bg_brush = CreateSolidBrush(pal.panel_bg.to_colorref());
        d.surface_brush = CreateSolidBrush(pal.surface_bg.to_colorref());
        InvalidateRect(d.hwnd, ptr::null(), 1);
    });
}

/// Closes the modeless update dialog if open.
pub fn close() {
    if let Some(dlg_hwnd) = hwnd() {
        unsafe {
            DestroyWindow(dlg_hwnd);
        }
    }
}

fn outer_window_size(client_w_96: i32, client_h_96: i32, dpi: u32) -> (i32, i32) {
    let cw = crate::dpi::scale_i32(client_w_96, dpi);
    let ch = crate::dpi::scale_i32(client_h_96, dpi);
    let mut rc = RECT {
        left: 0,
        top: 0,
        right: cw,
        bottom: ch,
    };
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
    unsafe {
        AdjustWindowRectEx(&mut rc, style, 0, WS_EX_CONTROLPARENT);
    }
    (rc.right - rc.left, rc.bottom - rc.top)
}

fn create_dialog(initial_view: UpdateDialogView) {
    let mut cur = POINT { x: 200, y: 200 };
    unsafe {
        GetCursorPos(&mut cur);
    }
    let mon = unsafe { crate::capture::tips::monitor_at(cur.x, cur.y) };
    let dpi = unsafe { crate::capture::tips::monitor_dpi_at(cur.x, cur.y) }.max(96) as u32;
    let client_h_96 = initial_view.height_96(false);
    let (win_w, win_h) = outer_window_size(DIALOG_WIDTH_96, client_h_96, dpi);
    let wx = mon.left + ((mon.right - mon.left - win_w) / 2).max(0);
    let wy = mon.top + ((mon.bottom - mon.top - win_h) / 2).max(0);

    let class_name = crate::i18n::wide_nul("FSCaptureUpdateDialog");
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

    let title = crate::i18n::wide_nul(crate::i18n::t("update.caption"));
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_CONTROLPARENT,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
            wx,
            wy,
            win_w,
            win_h,
            ptr::null_mut(),
            ptr::null_mut(),
            hinstance,
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        eprintln!("[update_dialog] CreateWindowExW failed");
        return;
    }

    let font = unsafe { crate::win32_gdi::create_dpi_font(dpi as i32, 13, 400, b"Segoe UI\0") };
    let heading_font =
        unsafe { crate::win32_gdi::create_dpi_font(dpi as i32, 15, 600, b"Segoe UI\0") };
    let pal = crate::theme::current();
    let bg_brush = unsafe { CreateSolidBrush(pal.panel_bg.to_colorref()) };
    let surface_brush = unsafe { CreateSolidBrush(pal.surface_bg.to_colorref()) };

    let (
        heading,
        description,
        progress_label,
        notes_label,
        notes_edit,
        btn_details,
        btn_copy_details,
        btn_install,
        btn_later,
        btn_retry,
        btn_open_releases,
        btn_close,
    ) = unsafe {
        (
            create_ctrl(hwnd, "STATIC", "", SS_NOPREFIX, 0, heading_font),
            create_ctrl(hwnd, "STATIC", "", SS_NOPREFIX, 0, font),
            create_ctrl(hwnd, "STATIC", "", SS_NOPREFIX, 0, font),
            create_ctrl(hwnd, "STATIC", "", SS_NOPREFIX, 0, font),
            create_ctrl(
                hwnd,
                "EDIT",
                "",
                ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL | WS_VSCROLL | WS_BORDER | WS_TABSTOP,
                0,
                font,
            ),
            create_ctrl(
                hwnd,
                "BUTTON",
                "",
                BS_PUSHBUTTON | WS_TABSTOP,
                ID_BTN_DETAILS,
                font,
            ),
            create_ctrl(
                hwnd,
                "BUTTON",
                "",
                BS_PUSHBUTTON | WS_TABSTOP,
                ID_BTN_COPY_DETAILS,
                font,
            ),
            create_ctrl(
                hwnd,
                "BUTTON",
                "",
                BS_DEFPUSHBUTTON | WS_TABSTOP,
                ID_BTN_INSTALL,
                font,
            ),
            create_ctrl(
                hwnd,
                "BUTTON",
                "",
                BS_PUSHBUTTON | WS_TABSTOP,
                ID_BTN_LATER,
                font,
            ),
            create_ctrl(
                hwnd,
                "BUTTON",
                "",
                BS_DEFPUSHBUTTON | WS_TABSTOP,
                ID_BTN_RETRY,
                font,
            ),
            create_ctrl(
                hwnd,
                "BUTTON",
                "",
                BS_PUSHBUTTON | WS_TABSTOP,
                ID_BTN_OPEN_RELEASES,
                font,
            ),
            create_ctrl(
                hwnd,
                "BUTTON",
                "",
                BS_PUSHBUTTON | WS_TABSTOP,
                ID_BTN_CLOSE,
                font,
            ),
        )
    };

    let rt = Box::new(UpdateDialogRuntime {
        hwnd,
        dpi,
        font,
        heading_font,
        bg_brush,
        surface_brush,
        view: initial_view,
        details_expanded: false,
        copied_feedback: false,
        marquee_tick: 0,
        marquee_running: false,
        heading,
        description,
        progress_label,
        notes_label,
        notes_edit,
        btn_details,
        btn_copy_details,
        btn_install,
        btn_later,
        btn_retry,
        btn_open_releases,
        btn_close,
    });

    DLG.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() {
            *slot = Some(rt);
        }
    });

    apply_current_view();
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
    }
}

unsafe fn create_ctrl(
    parent: HWND,
    class: &str,
    text: &str,
    style: u32,
    id: usize,
    font: HFONT,
) -> HWND {
    let wclass = crate::i18n::wide_nul(class);
    let wtext = crate::i18n::wide_nul(text);
    let hinstance = GetModuleHandleA(ptr::null());
    let hwnd = CreateWindowExW(
        0,
        wclass.as_ptr(),
        wtext.as_ptr(),
        WS_CHILD | style,
        0,
        0,
        0,
        0,
        parent,
        id as _,
        hinstance,
        ptr::null(),
    );
    if !hwnd.is_null() && !font.is_null() {
        SendMessageW(hwnd, WM_SETFONT, font as WPARAM, 1);
    }
    hwnd
}

fn set_ctrl_text(ctrl: HWND, text: &str) {
    if ctrl.is_null() {
        return;
    }
    let wide = crate::i18n::wide_nul(text);
    unsafe {
        SetWindowTextW(ctrl, wide.as_ptr());
    }
}

fn move_ctrl(layout: ControlLayout, dpi: u32) {
    if layout.hwnd.is_null() {
        return;
    }
    let x = crate::dpi::scale_i32(layout.x96, dpi);
    let y = crate::dpi::scale_i32(layout.y96, dpi);
    let w = crate::dpi::scale_i32(layout.w96, dpi);
    let h = crate::dpi::scale_i32(layout.h96, dpi);
    unsafe {
        MoveWindow(layout.hwnd, x, y, w, h, 1);
    }
}

fn show_ctrl(ctrl: HWND, visible: bool) {
    if ctrl.is_null() {
        return;
    }
    unsafe {
        ShowWindow(ctrl, if visible { SW_SHOW } else { SW_HIDE });
    }
}

/// Applies all text labels, control visibilities, DPI-scaled positions, window
/// height, and marquee timer state for the active [`UpdateDialogView`].
fn apply_current_view() {
    struct Snapshot {
        hwnd: HWND,
        dpi: u32,
        view: UpdateDialogView,
        details_expanded: bool,
        copied_feedback: bool,
        heading: HWND,
        description: HWND,
        progress_label: HWND,
        notes_label: HWND,
        notes_edit: HWND,
        btn_details: HWND,
        btn_copy_details: HWND,
        btn_install: HWND,
        btn_later: HWND,
        btn_retry: HWND,
        btn_open_releases: HWND,
        btn_close: HWND,
    }

    let Some(snap) = with_dlg(|d| {
        let should_marquee = d.view.is_indeterminate_progress();
        if should_marquee && !d.marquee_running {
            d.marquee_running = true;
            unsafe {
                SetTimer(d.hwnd, MARQUEE_TIMER_ID, MARQUEE_INTERVAL_MS, None);
            }
        } else if !should_marquee && d.marquee_running {
            d.marquee_running = false;
            unsafe {
                KillTimer(d.hwnd, MARQUEE_TIMER_ID);
            }
        }
        Snapshot {
            hwnd: d.hwnd,
            dpi: d.dpi,
            view: d.view.clone(),
            details_expanded: d.details_expanded,
            copied_feedback: d.copied_feedback,
            heading: d.heading,
            description: d.description,
            progress_label: d.progress_label,
            notes_label: d.notes_label,
            notes_edit: d.notes_edit,
            btn_details: d.btn_details,
            btn_copy_details: d.btn_copy_details,
            btn_install: d.btn_install,
            btn_later: d.btn_later,
            btn_retry: d.btn_retry,
            btn_open_releases: d.btn_open_releases,
            btn_close: d.btn_close,
        }
    }) else {
        return;
    };

    set_ctrl_text(snap.hwnd, crate::i18n::t("update.caption"));
    set_ctrl_text(
        snap.btn_install,
        crate::i18n::t("update.dialog.btn_install"),
    );
    set_ctrl_text(snap.btn_later, crate::i18n::t("update.dialog.btn_later"));
    set_ctrl_text(snap.btn_retry, crate::i18n::t("update.dialog.btn_retry"));
    set_ctrl_text(
        snap.btn_open_releases,
        crate::i18n::t("update.dialog.btn_open_releases"),
    );
    set_ctrl_text(snap.btn_close, crate::i18n::t("update.dialog.btn_close"));
    set_ctrl_text(
        snap.notes_label,
        crate::i18n::t("update.dialog.release_notes"),
    );
    set_ctrl_text(
        snap.btn_details,
        if snap.details_expanded {
            crate::i18n::t("update.dialog.btn_hide_details")
        } else {
            crate::i18n::t("update.dialog.btn_details")
        },
    );
    set_ctrl_text(
        snap.btn_copy_details,
        if snap.copied_feedback {
            crate::i18n::t("update.dialog.btn_copied")
        } else {
            crate::i18n::t("update.dialog.btn_copy_details")
        },
    );

    let client_h_96 = snap.view.height_96(snap.details_expanded);
    let (win_w, win_h) = outer_window_size(DIALOG_WIDTH_96, client_h_96, snap.dpi);
    unsafe {
        SetWindowPos(
            snap.hwnd,
            ptr::null_mut(),
            0,
            0,
            win_w,
            win_h,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }

    let y_btn = client_h_96 - 44;

    move_ctrl(
        ControlLayout {
            hwnd: snap.heading,
            x96: 16,
            y96: 16,
            w96: 428,
            h96: 22,
        },
        snap.dpi,
    );
    move_ctrl(
        ControlLayout {
            hwnd: snap.description,
            x96: 16,
            y96: 44,
            w96: 428,
            h96: 38,
        },
        snap.dpi,
    );
    move_ctrl(
        ControlLayout {
            hwnd: snap.progress_label,
            x96: 16,
            y96: 112,
            w96: 428,
            h96: 20,
        },
        snap.dpi,
    );
    move_ctrl(
        ControlLayout {
            hwnd: snap.notes_label,
            x96: 16,
            y96: 88,
            w96: 428,
            h96: 18,
        },
        snap.dpi,
    );
    move_ctrl(
        ControlLayout {
            hwnd: snap.btn_details,
            x96: 16,
            y96: 94,
            w96: 120,
            h96: 28,
        },
        snap.dpi,
    );
    move_ctrl(
        ControlLayout {
            hwnd: snap.btn_copy_details,
            x96: 144,
            y96: 94,
            w96: 116,
            h96: 28,
        },
        snap.dpi,
    );

    let (notes_y, notes_h) = match snap.view {
        UpdateDialogView::Failed { .. } => (132, 156),
        _ => (110, 178),
    };
    move_ctrl(
        ControlLayout {
            hwnd: snap.notes_edit,
            x96: 16,
            y96: notes_y,
            w96: 428,
            h96: notes_h,
        },
        snap.dpi,
    );

    move_ctrl(
        ControlLayout {
            hwnd: snap.btn_install,
            x96: 204,
            y96: y_btn,
            w96: 144,
            h96: 28,
        },
        snap.dpi,
    );
    move_ctrl(
        ControlLayout {
            hwnd: snap.btn_later,
            x96: 356,
            y96: y_btn,
            w96: 88,
            h96: 28,
        },
        snap.dpi,
    );
    move_ctrl(
        ControlLayout {
            hwnd: snap.btn_retry,
            x96: 100,
            y96: y_btn,
            w96: 88,
            h96: 28,
        },
        snap.dpi,
    );
    move_ctrl(
        ControlLayout {
            hwnd: snap.btn_open_releases,
            x96: 196,
            y96: y_btn,
            w96: 152,
            h96: 28,
        },
        snap.dpi,
    );
    move_ctrl(
        ControlLayout {
            hwnd: snap.btn_close,
            x96: 356,
            y96: y_btn,
            w96: 88,
            h96: 28,
        },
        snap.dpi,
    );

    // Hide all optional controls first, then reveal the active view's controls.
    show_ctrl(snap.heading, true);
    show_ctrl(snap.description, true);
    show_ctrl(snap.progress_label, false);
    show_ctrl(snap.notes_label, false);
    show_ctrl(snap.notes_edit, false);
    show_ctrl(snap.btn_details, false);
    show_ctrl(snap.btn_copy_details, false);
    show_ctrl(snap.btn_install, false);
    show_ctrl(snap.btn_later, false);
    show_ctrl(snap.btn_retry, false);
    show_ctrl(snap.btn_open_releases, false);
    show_ctrl(snap.btn_close, false);

    match &snap.view {
        UpdateDialogView::Checking => {
            set_ctrl_text(snap.heading, crate::i18n::t("update.dialog.checking_title"));
            set_ctrl_text(
                snap.description,
                crate::i18n::t("update.dialog.checking_desc"),
            );
            show_ctrl(snap.btn_close, true);
        }
        UpdateDialogView::Downloading {
            version,
            downloaded,
            total,
            speed_bps,
        } => {
            set_ctrl_text(
                snap.heading,
                &crate::i18n::t("update.dialog.downloading_title").replace("{version}", version),
            );
            set_ctrl_text(
                snap.description,
                crate::i18n::t("update.dialog.downloading_desc"),
            );
            let progress_text = format_progress_line(*downloaded, *total, *speed_bps);
            set_ctrl_text(snap.progress_label, &progress_text);
            show_ctrl(snap.progress_label, true);
            show_ctrl(snap.btn_close, true);
        }
        UpdateDialogView::Ready { version, notes, .. } => {
            set_ctrl_text(
                snap.heading,
                &crate::i18n::t("update.dialog.ready_title").replace("{version}", version),
            );
            set_ctrl_text(snap.description, crate::i18n::t("update.dialog.ready_desc"));
            let normalized = normalize_release_notes(notes);
            let display_notes = if normalized.is_empty() {
                crate::i18n::t("update.dialog.no_release_notes").to_string()
            } else {
                normalized
            };
            set_ctrl_text(snap.notes_edit, &display_notes);
            show_ctrl(snap.notes_label, true);
            show_ctrl(snap.notes_edit, true);
            show_ctrl(snap.btn_install, true);
            show_ctrl(snap.btn_later, true);
        }
        UpdateDialogView::Available { version, notes, .. } => {
            set_ctrl_text(
                snap.heading,
                &crate::i18n::t("update.dialog.available_title").replace("{version}", version),
            );
            set_ctrl_text(
                snap.description,
                crate::i18n::t("update.dialog.available_desc"),
            );
            let normalized = normalize_release_notes(notes);
            let display_notes = if normalized.is_empty() {
                crate::i18n::t("update.dialog.no_release_notes").to_string()
            } else {
                normalized
            };
            set_ctrl_text(snap.notes_edit, &display_notes);
            show_ctrl(snap.notes_label, true);
            show_ctrl(snap.notes_edit, true);
            show_ctrl(snap.btn_open_releases, true);
            show_ctrl(snap.btn_close, true);
        }
        UpdateDialogView::UpToDate { current_version } => {
            set_ctrl_text(
                snap.heading,
                crate::i18n::t("update.dialog.up_to_date_title"),
            );
            set_ctrl_text(
                snap.description,
                &crate::i18n::t("update.up_to_date").replace("{version}", current_version),
            );
            show_ctrl(snap.btn_close, true);
        }
        UpdateDialogView::Failed { kind, details } => {
            set_ctrl_text(snap.heading, crate::i18n::t("update.dialog.failed_title"));
            set_ctrl_text(snap.description, crate::i18n::t(error_summary_key(*kind)));
            let normalized = normalize_release_notes(details);
            set_ctrl_text(snap.notes_edit, &normalized);
            show_ctrl(snap.btn_details, true);
            show_ctrl(snap.btn_copy_details, true);
            show_ctrl(snap.notes_edit, snap.details_expanded);
            show_ctrl(snap.btn_retry, true);
            show_ctrl(snap.btn_open_releases, true);
            show_ctrl(snap.btn_close, true);
        }
    }

    unsafe {
        InvalidateRect(snap.hwnd, ptr::null(), 1);
    }
}

fn progress_bar_rect(dpi: u32) -> RECT {
    RECT {
        left: crate::dpi::scale_i32(16, dpi),
        top: crate::dpi::scale_i32(88, dpi),
        right: crate::dpi::scale_i32(16 + 428, dpi),
        bottom: crate::dpi::scale_i32(88 + 16, dpi),
    }
}

unsafe fn paint_progress_bar(hdc: HDC, dpi: u32, view: &UpdateDialogView, marquee_tick: u32) {
    if !view.uses_progress_bar() {
        return;
    }
    let pal = crate::theme::current();
    let bar = progress_bar_rect(dpi);
    let track_brush = CreateSolidBrush(pal.surface_bg.to_colorref());
    if !track_brush.is_null() {
        FillRect(hdc, &bar, track_brush);
        DeleteObject(track_brush as _);
    }

    let inner = RECT {
        left: bar.left + 1,
        top: bar.top + 1,
        right: (bar.right - 1).max(bar.left + 1),
        bottom: (bar.bottom - 1).max(bar.top + 1),
    };
    let inner_w = (inner.right - inner.left).max(1);
    let fill_rect = match view {
        UpdateDialogView::Downloading {
            downloaded, total, ..
        } => {
            if let Some(frac) = progress_fraction(*downloaded, *total) {
                let fill_w = ((inner_w as f32) * frac).round() as i32;
                RECT {
                    left: inner.left,
                    top: inner.top,
                    right: (inner.left + fill_w).min(inner.right),
                    bottom: inner.bottom,
                }
            } else {
                marquee_fill_rect(inner, inner_w, marquee_tick)
            }
        }
        UpdateDialogView::Checking => marquee_fill_rect(inner, inner_w, marquee_tick),
        _ => RECT::default(),
    };

    if fill_rect.right > fill_rect.left {
        let accent_brush = CreateSolidBrush(pal.accent.to_colorref());
        if !accent_brush.is_null() {
            FillRect(hdc, &fill_rect, accent_brush);
            DeleteObject(accent_brush as _);
        }
    }

    let border_brush = CreateSolidBrush(pal.border.to_colorref());
    if !border_brush.is_null() {
        FrameRect(hdc, &bar, border_brush);
        DeleteObject(border_brush as _);
    }
}

fn marquee_fill_rect(inner: RECT, inner_w: i32, tick: u32) -> RECT {
    let seg_w = (inner_w / 3).max(24);
    let travel = inner_w + seg_w;
    let offset = ((tick as i32 * 8) % travel) - seg_w;
    let left = (inner.left + offset).max(inner.left);
    let right = (inner.left + offset + seg_w).min(inner.right);
    RECT {
        left,
        top: inner.top,
        right,
        bottom: inner.bottom,
    }
}

fn open_releases_url(owner: HWND, candidate: &str) {
    let fallback = crate::updater::releases_page();
    let Some(url) = resolve_release_url(candidate, &fallback) else {
        eprintln!("[update_dialog] rejected invalid release URL");
        return;
    };
    let verb = crate::i18n::wide_nul("open");
    let target = crate::i18n::wide_nul(&url);
    let result = unsafe {
        ShellExecuteW(
            owner,
            verb.as_ptr(),
            target.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize <= 32 {
        eprintln!("[update_dialog] ShellExecuteW failed for {url}: {result:?}");
    }
}

fn copy_text_to_clipboard(owner: HWND, text: &str) -> bool {
    let wide = crate::i18n::wide_nul(text);
    let byte_len = wide.len() * mem::size_of::<u16>();
    unsafe {
        if OpenClipboard(owner) == 0 {
            return false;
        }
        let _ = EmptyClipboard();
        let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
        if hmem.is_null() {
            CloseClipboard();
            return false;
        }
        let dst = GlobalLock(hmem) as *mut u16;
        if dst.is_null() {
            CloseClipboard();
            return false;
        }
        ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
        GlobalUnlock(hmem);
        let ok = !SetClipboardData(CF_UNICODETEXT, hmem).is_null();
        CloseClipboard();
        ok
    }
}

unsafe fn rebuild_fonts_for_dpi(d: &mut UpdateDialogRuntime, new_dpi: u32) {
    d.dpi = new_dpi.max(96);
    let new_font = crate::win32_gdi::create_dpi_font(d.dpi as i32, 13, 400, b"Segoe UI\0");
    let new_heading = crate::win32_gdi::create_dpi_font(d.dpi as i32, 15, 600, b"Segoe UI\0");
    if !new_font.is_null() {
        for ctrl in [
            d.description,
            d.progress_label,
            d.notes_label,
            d.notes_edit,
            d.btn_details,
            d.btn_copy_details,
            d.btn_install,
            d.btn_later,
            d.btn_retry,
            d.btn_open_releases,
            d.btn_close,
        ] {
            if !ctrl.is_null() {
                SendMessageW(ctrl, WM_SETFONT, new_font as WPARAM, 1);
            }
        }
        if !d.font.is_null() {
            DeleteObject(d.font as _);
        }
        d.font = new_font;
    }
    if !new_heading.is_null() {
        if !d.heading.is_null() {
            SendMessageW(d.heading, WM_SETFONT, new_heading as WPARAM, 1);
        }
        if !d.heading_font.is_null() {
            DeleteObject(d.heading_font as _);
        }
        d.heading_font = new_heading;
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.is_null() {
                let pal = crate::theme::current();
                let bg = CreateSolidBrush(pal.panel_bg.to_colorref());
                if !bg.is_null() {
                    FillRect(hdc, &ps.rcPaint, bg);
                    DeleteObject(bg as _);
                }
                if let Some((dpi, view, tick)) =
                    with_dlg(|d| (d.dpi, d.view.clone(), d.marquee_tick))
                {
                    paint_progress_bar(hdc, dpi, &view, tick);
                }
                EndPaint(hwnd, &ps);
            }
            0
        }
        WM_TIMER if wp == MARQUEE_TIMER_ID => {
            let bar_rc = with_dlg(|d| {
                d.marquee_tick = d.marquee_tick.wrapping_add(1);
                progress_bar_rect(d.dpi)
            });
            if let Some(rc) = bar_rc {
                InvalidateRect(hwnd, &rc, 0);
            }
            0
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
            let hdc = wp as HDC;
            let ctrl = lp as HWND;
            let pal = crate::theme::current();
            if let Some((is_muted, brush)) = with_dlg(|d| {
                (
                    ctrl == d.progress_label || ctrl == d.notes_label,
                    d.bg_brush,
                )
            }) {
                let fg = if pal.high_contrast {
                    pal.ink.to_colorref()
                } else if is_muted {
                    pal.muted_text.to_colorref()
                } else {
                    pal.ink.to_colorref()
                };
                SetTextColor(hdc, fg);
                SetBkColor(hdc, pal.panel_bg.to_colorref());
                if pal.high_contrast {
                    return GetSysColorBrush(COLOR_BTNFACE) as LRESULT;
                }
                if !brush.is_null() {
                    return brush as LRESULT;
                }
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_CTLCOLOREDIT => {
            let hdc = wp as HDC;
            let pal = crate::theme::current();
            SetTextColor(hdc, pal.ink.to_colorref());
            SetBkColor(hdc, pal.surface_bg.to_colorref());
            if pal.high_contrast {
                return GetSysColorBrush(COLOR_WINDOW) as LRESULT;
            }
            if let Some(brush) = with_dlg(|d| d.surface_brush) {
                if !brush.is_null() {
                    return brush as LRESULT;
                }
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_DPICHANGED => {
            let new_dpi = (wp & 0xFFFF) as u32;
            with_dlg_dispatch(|d| {
                rebuild_fonts_for_dpi(d, new_dpi);
                defer_action(DeferredAction::ApplyViewLayout);
            });
            0
        }
        WM_SYSCOLORCHANGE => {
            crate::theme::refresh();
            refresh_theme();
            0
        }
        WM_COMMAND => {
            let id = wp & 0xFFFF;
            let notify = ((wp >> 16) & 0xFFFF) as u16;
            if notify == BN_CLICKED || id == IDCANCEL as usize {
                match id {
                    ID_BTN_INSTALL => {
                        with_dlg_dispatch(|_| {
                            defer_action(DeferredAction::TriggerInstall);
                        });
                    }
                    ID_BTN_RETRY => {
                        with_dlg_dispatch(|_| {
                            defer_action(DeferredAction::TriggerRetry);
                        });
                    }
                    ID_BTN_OPEN_RELEASES => {
                        with_dlg_dispatch(|d| {
                            let url = match &d.view {
                                UpdateDialogView::Ready { html_url, .. }
                                | UpdateDialogView::Available { html_url, .. } => html_url.clone(),
                                _ => crate::updater::releases_page(),
                            };
                            defer_action(DeferredAction::OpenReleasesUrl(url));
                        });
                    }
                    ID_BTN_DETAILS => {
                        with_dlg_dispatch(|d| {
                            d.details_expanded = !d.details_expanded;
                            defer_action(DeferredAction::ApplyViewLayout);
                        });
                    }
                    ID_BTN_COPY_DETAILS => {
                        with_dlg_dispatch(|d| {
                            if let UpdateDialogView::Failed { details, .. } = &d.view {
                                defer_action(DeferredAction::CopyToClipboard(details.clone()));
                            }
                        });
                    }
                    id if id == ID_BTN_LATER || id == ID_BTN_CLOSE || id == IDCANCEL as usize => {
                        PostMessageW(hwnd, WM_CLOSE, 0, 0);
                    }
                    _ => {}
                }
            }
            0
        }
        WM_CLOSE => {
            with_dlg_dispatch(|d| {
                defer_action(DeferredAction::CloseDialog(d.hwnd));
            });
            0
        }
        WM_DESTROY => {
            KillTimer(hwnd, MARQUEE_TIMER_ID);
            DLG.with(|cell| {
                if let Ok(mut slot) = cell.try_borrow_mut() {
                    *slot = None;
                }
            });
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
