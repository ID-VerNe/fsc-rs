//! Win32 Modal Settings Dialog (WP-CAP-5).
//!
//! Allows viewing and editing:
//! - Capture options: delay seconds, include mouse cursor, auto-copy to
//!   clipboard, preview in editor, minimize at startup, start to tray.
//! - Output options: destination (`Editor`, `Clipboard`, `File`, `Auto Save`,
//!   `Printer`, `Draw`, `Pin to Screen`), auto-save directory, filename
//!   template, output format.
//! - General UI options: language (`System`, `English`, `中文`), icon size
//!   tier (`Small`, `Medium`, `Large`, `XL`), and single-key shortcut mode
//!   (`SingleKeyShortcutMode`, governing Preview, Draw, and capture overlays).
//! - Hotkeys: all 15 hotkey slots (Alt/Ctrl/Shift/Win modifiers + virtual key)
//!   with direct commit, duplicate validation, and live OS registration status.
//!
//! Entry point: `pub fn show(settings: &mut ProgramSettings, hotkey_statuses: &[HotkeyRegStatus; 15]) -> bool`.
//! Returns `true` if the user clicked OK (having mutated `settings`), or
//! `false` on Cancel / close.

use std::cell::RefCell;
use std::mem;
use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, GetSysColorBrush,
    InvalidateRect, SetBkColor, SetTextColor, COLOR_BTNFACE, HBRUSH, HDC, HFONT, PAINTSTRUCT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::UI::Controls::{
    InitCommonControlsEx, ICC_TAB_CLASSES, INITCOMMONCONTROLSEX, NMHDR, TCM_GETCURSEL,
    TCM_SETCURSEL, TCN_SELCHANGE,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_ESCAPE};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    GetWindowRect, IsDialogMessageW, MoveWindow, PostMessageW, RegisterClassExW, SendMessageW,
    SetForegroundWindow, SetWindowPos, SetWindowTextW, ShowWindow, TranslateMessage, IDCANCEL,
    IDOK, SWP_NOACTIVATE, SWP_NOZORDER, SW_SHOW, WM_CLOSE, WM_COMMAND, WM_CTLCOLORBTN,
    WM_CTLCOLORSTATIC, WM_DESTROY, WM_DPICHANGED, WM_KEYDOWN, WM_NOTIFY, WM_NULL, WM_PAINT,
    WM_SETFONT, WM_SYSCOLORCHANGE, WNDCLASSEXW, WS_CAPTION, WS_EX_CONTROLPARENT,
    WS_EX_DLGMODALFRAME, WS_POPUP, WS_SYSMENU,
};

use crate::config::ProgramSettings;
use crate::shell::HotkeyRegStatus;

mod controls;
mod model;
mod tabs;
#[cfg(test)]
mod tests;

pub use model::*;

use controls::{
    get_window_string, scaled_control_rect, ControlLayout, BN_CLICKED, CBN_SELCHANGE, ID_CANCEL,
    ID_HK_ALT, ID_HK_APPLY, ID_HK_CLEAR, ID_HK_CTRL, ID_HK_KEY, ID_HK_LIST, ID_HK_SHIFT, ID_HK_WIN,
    ID_OK, ID_OUT_BROWSE, ID_TAB_CTRL, LBN_SELCHANGE,
};
use tabs::{
    apply_controls_snapshot, apply_show_ops, browse_for_folder, build_action_buttons,
    build_capture_tab, build_error_label, build_general_tab, build_hotkeys_tab, build_output_tab,
    build_tab_bar, collect_tab_show_ops, read_controls_snapshot, read_hotkey_slot_edit,
    sync_hotkey_editor_controls, update_hotkey_listbox_row, CaptureControls, GeneralControls,
    HotkeyControls, OutputControls,
};

/// High-contrast dark red (#B00020 in BGR COLORREF) for inline validation errors.
const ERROR_TEXT_COLOR: u32 = 0x0020_00B0;

// --- Win32 modal dialog runtime ---

struct DialogRuntime {
    hwnd: HWND,
    dpi: i32,
    font: HFONT,
    layouts: Vec<ControlLayout>,
    tab_ctrl: HWND,
    error_label: HWND,
    bg_brush: HBRUSH,
    state: SettingsDialogState,
    hotkey_statuses: [HotkeyRegStatus; 15],
    hotkey_editor_dirty: bool,
    active_tab: usize,
    tab_pages: [Vec<HWND>; 4],
    capture: CaptureControls,
    output: OutputControls,
    general: GeneralControls,
    hotkeys: HotkeyControls,
    accepted: bool,
    done: bool,
}

impl Drop for DialogRuntime {
    fn drop(&mut self) {
        if !self.font.is_null() {
            unsafe {
                DeleteObject(self.font as _);
            }
            self.font = ptr::null_mut();
        }
    }
}

/// Win32 operations that can synchronously re-enter `wnd_proc` (e.g.
/// `ShowWindow`, `SendMessageW`, `SetWindowTextW`) or post messages while
/// `DLG` is borrowed. Queued inside `with_dlg_dispatch` and drained
/// immediately after the `RefCell` borrow ends.
enum DeferredAction {
    ShowControls(Vec<(HWND, i32)>),
    SyncHotkeyEditor {
        controls: HotkeyControls,
        hotkeys: [(u8, u8); 15],
    },
    ApplyHotkeySlotEdit {
        tab_ctrl: HWND,
        error_label: HWND,
        controls: HotkeyControls,
        clear: bool,
        reject_duplicate: bool,
    },
    BrowseAutoSaveDir {
        owner: HWND,
        edit_dir: HWND,
    },
    AcceptAndClose {
        hwnd: HWND,
        tab_ctrl: HWND,
        error_label: HWND,
        capture: CaptureControls,
        output: OutputControls,
        general: GeneralControls,
        hotkeys: HotkeyControls,
    },
    DpiChanged {
        hwnd: HWND,
        new_dpi: i32,
        x: i32,
        y: i32,
    },
    WakeLoop(HWND),
}

thread_local! {
    static DLG: RefCell<Option<Box<DialogRuntime>>> = const { RefCell::new(None) };
    static PENDING_ACTIONS: RefCell<Vec<DeferredAction>> = const { RefCell::new(Vec::new()) };
}

fn defer_action(action: DeferredAction) {
    PENDING_ACTIONS.with(|q| {
        if let Ok(mut v) = q.try_borrow_mut() {
            v.push(action);
        }
    });
}

fn with_dlg<R>(f: impl FnOnce(&mut DialogRuntime) -> R) -> Option<R> {
    DLG.with(|cell| {
        let mut slot = cell.try_borrow_mut().ok()?;
        slot.as_mut().map(|d| f(d))
    })
}

fn with_dlg_dispatch<R>(f: impl FnOnce(&mut DialogRuntime) -> R) -> Option<R> {
    let res = with_dlg(f);
    drain_deferred_actions();
    res
}

fn clear_error_label(error_label: HWND) {
    if !error_label.is_null() {
        let empty = crate::i18n::wide_nul("");
        unsafe {
            SetWindowTextW(error_label, empty.as_ptr());
        }
    }
}

fn show_validation_error(
    err: ValidationError,
    tab_ctrl: HWND,
    error_label: HWND,
    focus_hwnd: HWND,
) {
    let target_tab = err.tab_index();
    if let Some(ops) = with_dlg(|d| collect_tab_show_ops(d, target_tab)) {
        apply_show_ops(&ops);
    }
    unsafe {
        if !tab_ctrl.is_null() {
            SendMessageW(tab_ctrl, TCM_SETCURSEL, target_tab, 0);
        }
        if !error_label.is_null() {
            let msg = crate::i18n::wide_nul(&err.format_message());
            SetWindowTextW(error_label, msg.as_ptr());
        }
        if !focus_hwnd.is_null() {
            SetFocus(focus_hwnd);
        }
    }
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
                DeferredAction::ShowControls(ops) => {
                    apply_show_ops(&ops);
                }
                DeferredAction::SyncHotkeyEditor { controls, hotkeys } => {
                    sync_hotkey_editor_controls(controls, &hotkeys);
                }
                DeferredAction::ApplyHotkeySlotEdit {
                    tab_ctrl,
                    error_label,
                    controls,
                    clear,
                    reject_duplicate,
                } => {
                    if let Some((idx, new_val)) = read_hotkey_slot_edit(controls, clear) {
                        let outcome = with_dlg(|d| {
                            let mut candidate = d.state.hotkeys;
                            candidate[idx] = new_val;
                            if reject_duplicate
                                && !clear
                                && new_val.1 != 0
                                && matches!(
                                    find_duplicate_hotkey(&candidate),
                                    Some((a, b)) if a == idx || b == idx
                                )
                            {
                                return Err(ValidationError::DuplicateHotkey {
                                    ctrl_mask: new_val.0,
                                    vk: new_val.1,
                                });
                            }
                            if d.state.hotkeys[idx] != new_val {
                                d.state.hotkeys[idx] = new_val;
                                d.hotkey_statuses[idx] = HotkeyRegStatus::Unassigned;
                            }
                            d.hotkey_editor_dirty = false;
                            let dup_err = find_duplicate_hotkey(&d.state.hotkeys).map(|(a, _)| {
                                let (ctrl_mask, vk) = d.state.hotkeys[a];
                                ValidationError::DuplicateHotkey { ctrl_mask, vk }
                            });
                            Ok((d.state.hotkeys, d.hotkey_statuses[idx], dup_err))
                        });
                        match outcome {
                            Some(Ok((hotkeys, status, dup_err))) => {
                                match dup_err {
                                    Some(err) => {
                                        if !error_label.is_null() {
                                            let msg = crate::i18n::wide_nul(&err.format_message());
                                            unsafe {
                                                SetWindowTextW(error_label, msg.as_ptr());
                                            }
                                        }
                                    }
                                    None => clear_error_label(error_label),
                                }
                                if clear {
                                    sync_hotkey_editor_controls(controls, &hotkeys);
                                }
                                update_hotkey_listbox_row(controls, idx, hotkeys[idx], status);
                            }
                            Some(Err(err)) => {
                                show_validation_error(
                                    err,
                                    tab_ctrl,
                                    error_label,
                                    controls.lb_hotkeys,
                                );
                            }
                            None => {}
                        }
                    }
                }
                DeferredAction::BrowseAutoSaveDir { owner, edit_dir } => {
                    let initial = if edit_dir.is_null() {
                        String::new()
                    } else {
                        unsafe { get_window_string(edit_dir) }
                    };
                    if let Some(chosen) = browse_for_folder(owner, initial.trim()) {
                        if !edit_dir.is_null() {
                            let wide = crate::i18n::wide_nul(&chosen);
                            unsafe {
                                SetWindowTextW(edit_dir, wide.as_ptr());
                            }
                        }
                    }
                }
                DeferredAction::AcceptAndClose {
                    hwnd,
                    tab_ctrl,
                    error_label,
                    capture,
                    output,
                    general,
                    hotkeys,
                } => {
                    if let Some((idx, pending_val)) = read_hotkey_slot_edit(hotkeys, false) {
                        let _ = with_dlg(|d| {
                            if d.hotkey_editor_dirty
                                || VK_CHOICES
                                    .iter()
                                    .any(|&(code, _)| code == d.state.hotkeys[idx].1)
                            {
                                if d.state.hotkeys[idx] != pending_val {
                                    d.state.hotkeys[idx] = pending_val;
                                    d.hotkey_statuses[idx] = HotkeyRegStatus::Unassigned;
                                }
                                d.hotkey_editor_dirty = false;
                            }
                        });
                    }
                    let current_hotkeys = with_dlg(|d| d.state.hotkeys).unwrap_or([(0u8, 0u8); 15]);
                    match read_controls_snapshot(
                        capture,
                        output,
                        general,
                        hotkeys,
                        &current_hotkeys,
                    ) {
                        Ok(snap) => {
                            clear_error_label(error_label);
                            let _ = with_dlg(|d| {
                                apply_controls_snapshot(&mut d.state, snap);
                                d.accepted = true;
                                d.done = true;
                            });
                            if !hwnd.is_null() {
                                unsafe {
                                    PostMessageW(hwnd, WM_NULL, 0, 0);
                                }
                            }
                        }
                        Err(err) => {
                            let focus_hwnd = match err {
                                ValidationError::InvalidDelay => capture.edit_delay,
                                ValidationError::EmptyFilenameTemplate => output.edit_template,
                                ValidationError::DuplicateHotkey { .. } => hotkeys.lb_hotkeys,
                            };
                            show_validation_error(err, tab_ctrl, error_label, focus_hwnd);
                        }
                    }
                }
                DeferredAction::DpiChanged {
                    hwnd,
                    new_dpi,
                    x,
                    y,
                } => {
                    if hwnd.is_null() {
                        continue;
                    }
                    let dpi = if new_dpi > 0 { new_dpi } else { 96 };
                    let new_font =
                        unsafe { crate::win32_gdi::create_dpi_font(dpi, 13, 400, b"Segoe UI\0") };
                    let swapped = with_dlg(|d| {
                        d.dpi = dpi;
                        let old_font = if !new_font.is_null() {
                            mem::replace(&mut d.font, new_font)
                        } else {
                            ptr::null_mut()
                        };
                        (old_font, d.font, d.layouts.clone())
                    });
                    if let Some((old_font, active_font, layouts)) = swapped {
                        let win_w = crate::capture::tips::scale(540, dpi);
                        let win_h = crate::capture::tips::scale(440, dpi);
                        unsafe {
                            SetWindowPos(
                                hwnd,
                                ptr::null_mut(),
                                x,
                                y,
                                win_w,
                                win_h,
                                SWP_NOZORDER | SWP_NOACTIVATE,
                            );
                            for c in layouts {
                                if !active_font.is_null() {
                                    SendMessageW(c.hwnd, WM_SETFONT, active_font as WPARAM, 0);
                                }
                                let (cx, cy, cw, ch) =
                                    scaled_control_rect(c.x96, c.y96, c.w96, c.h96, dpi);
                                MoveWindow(c.hwnd, cx, cy, cw, ch, 1);
                            }
                            if !old_font.is_null() {
                                DeleteObject(old_font as _);
                            }
                            InvalidateRect(hwnd, ptr::null(), 1);
                        }
                    } else if !new_font.is_null() {
                        unsafe {
                            DeleteObject(new_font as _);
                        }
                    }
                }
                DeferredAction::WakeLoop(hwnd) => {
                    if !hwnd.is_null() {
                        unsafe {
                            PostMessageW(hwnd, WM_NULL, 0, 0);
                        }
                    }
                }
            }
        }
    }
}

/// RAII guard that installs `DLG` on entry and guarantees `DLG`,
/// `PENDING_ACTIONS`, and associated Win32 dialog resources are cleaned up on
/// normal exit or panic unwind.
struct DialogSessionGuard {
    hwnd: HWND,
    bg_brush: HBRUSH,
}

impl DialogSessionGuard {
    #[cfg(test)]
    fn enter(rt: Box<DialogRuntime>) -> Self {
        Self::enter_with_resources(rt, ptr::null_mut(), ptr::null_mut())
    }

    fn enter_with_resources(rt: Box<DialogRuntime>, hwnd: HWND, bg_brush: HBRUSH) -> Self {
        PENDING_ACTIONS.with(|q| {
            if let Ok(mut v) = q.try_borrow_mut() {
                v.clear();
            }
        });
        DLG.with(|cell| {
            if let Ok(mut slot) = cell.try_borrow_mut() {
                *slot = Some(rt);
            }
        });
        Self { hwnd, bg_brush }
    }

    fn take(self) -> Option<Box<DialogRuntime>> {
        DLG.with(|cell| cell.try_borrow_mut().ok().and_then(|mut slot| slot.take()))
    }
}

impl Drop for DialogSessionGuard {
    fn drop(&mut self) {
        unsafe {
            if !self.hwnd.is_null() {
                DestroyWindow(self.hwnd);
                self.hwnd = ptr::null_mut();
            }
        }
        DLG.with(|cell| {
            if let Ok(mut slot) = cell.try_borrow_mut() {
                *slot = None;
            }
        });
        PENDING_ACTIONS.with(|q| {
            if let Ok(mut v) = q.try_borrow_mut() {
                v.clear();
            }
        });
        unsafe {
            if !self.bg_brush.is_null() {
                DeleteObject(self.bg_brush as _);
                self.bg_brush = ptr::null_mut();
            }
        }
    }
}

/// Open the modal Settings dialog. Returns `true` if the user clicked OK
/// (mutating `settings`), or `false` on Cancel / close.
pub fn show(settings: &mut ProgramSettings, hotkey_statuses: &[HotkeyRegStatus; 15]) -> bool {
    let icc = INITCOMMONCONTROLSEX {
        dwSize: mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_TAB_CLASSES,
    };
    unsafe {
        InitCommonControlsEx(&icc);
    }

    let mut cur = POINT { x: 200, y: 200 };
    unsafe {
        GetCursorPos(&mut cur);
    }
    let mon = unsafe { crate::capture::tips::monitor_at(cur.x, cur.y) };
    let dpi = unsafe { crate::capture::tips::monitor_dpi_at(cur.x, cur.y) };
    let s = |v: i32| crate::capture::tips::scale(v, dpi);
    let win_w = s(540);
    let win_h = s(440);
    let wx = mon.left + ((mon.right - mon.left - win_w) / 2).max(0);
    let wy = mon.top + ((mon.bottom - mon.top - win_h) / 2).max(0);

    let class_name = crate::i18n::wide_nul("FSCaptureSettingsDialog");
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

    let title = crate::i18n::wide_nul(crate::i18n::t("cmd.settings"));
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_DLGMODALFRAME | WS_EX_CONTROLPARENT,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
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
        eprintln!("[settings_dialog] CreateWindowExW failed");
        return false;
    }

    let font = unsafe { crate::win32_gdi::create_dpi_font(dpi, 13, 400, b"Segoe UI\0") };
    let bg_brush = unsafe { CreateSolidBrush(crate::theme::current().panel_bg.to_colorref()) };
    let init = SettingsDialogState::from_settings(settings);
    let mut layouts = Vec::new();

    // Build all child controls.
    let (tab_ctrl, error_label, capture, output, general, hotkeys, tab_pages) = unsafe {
        let tab_ctrl = build_tab_bar(hwnd, &mut layouts, font, dpi);
        let (capture, tab0) = build_capture_tab(hwnd, &mut layouts, font, dpi, &init);
        let (output, tab1) = build_output_tab(hwnd, &mut layouts, font, dpi, &init);
        let (general, tab2) = build_general_tab(hwnd, &mut layouts, font, dpi, &init);
        let (hotkeys, tab3) =
            build_hotkeys_tab(hwnd, &mut layouts, font, dpi, &init, hotkey_statuses);
        let error_label = build_error_label(hwnd, &mut layouts, font, dpi);
        build_action_buttons(hwnd, &mut layouts, font, dpi);
        (
            tab_ctrl,
            error_label,
            capture,
            output,
            general,
            hotkeys,
            [tab0, tab1, tab2, tab3],
        )
    };

    let mut rt = Box::new(DialogRuntime {
        hwnd,
        dpi,
        font,
        layouts,
        tab_ctrl,
        error_label,
        bg_brush,
        state: init,
        hotkey_statuses: *hotkey_statuses,
        hotkey_editor_dirty: false,
        active_tab: 0,
        tab_pages,
        capture,
        output,
        general,
        hotkeys,
        accepted: false,
        done: false,
    });
    sync_hotkey_editor_controls(rt.hotkeys, &rt.state.hotkeys);
    let initial_ops = collect_tab_show_ops(&mut rt, 0);
    apply_show_ops(&initial_ops);

    let guard = DialogSessionGuard::enter_with_resources(rt, hwnd, bg_brush);

    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        if !tab_ctrl.is_null() {
            SetFocus(tab_ctrl);
        }
    }

    let mut msg = unsafe { mem::zeroed() };
    loop {
        if with_dlg(|d| d.done).unwrap_or(true) {
            break;
        }
        let r = unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) };
        if r <= 0 {
            break;
        }
        unsafe {
            if IsDialogMessageW(hwnd, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if with_dlg(|d| d.done).unwrap_or(true) {
            break;
        }
    }

    let result = guard.take();

    if let Some(rt) = result {
        if rt.accepted {
            rt.state.apply_to(settings);
            return true;
        }
    }
    false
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
                EndPaint(hwnd, &ps);
            }
            0
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
            if msg == WM_CTLCOLORSTATIC {
                let ctrl_hwnd = lp as HWND;
                if let Some((is_error, brush)) =
                    with_dlg(|d| (d.error_label == ctrl_hwnd, d.bg_brush))
                {
                    if is_error && !brush.is_null() {
                        let hdc = wp as HDC;
                        let pal = crate::theme::current();
                        SetTextColor(
                            hdc,
                            if pal.high_contrast {
                                pal.ink.to_colorref()
                            } else {
                                ERROR_TEXT_COLOR
                            },
                        );
                        SetBkColor(hdc, pal.panel_bg.to_colorref());
                        return brush as LRESULT;
                    }
                }
            }
            let pal = crate::theme::current();
            if pal.high_contrast {
                let hdc = wp as HDC;
                SetTextColor(hdc, pal.ink.to_colorref());
                SetBkColor(hdc, pal.panel_bg.to_colorref());
                GetSysColorBrush(COLOR_BTNFACE) as LRESULT
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_SYSCOLORCHANGE => {
            crate::theme::refresh();
            InvalidateRect(hwnd, ptr::null(), 1);
            0
        }
        WM_NOTIFY => {
            if lp != 0 {
                let nmhdr = &*(lp as *const NMHDR);
                if nmhdr.idFrom == ID_TAB_CTRL && nmhdr.code == TCN_SELCHANGE {
                    let sel = SendMessageW(nmhdr.hwndFrom, TCM_GETCURSEL, 0, 0);
                    if (0..4).contains(&sel) {
                        with_dlg_dispatch(|d| {
                            let ops = collect_tab_show_ops(d, sel as usize);
                            defer_action(DeferredAction::ShowControls(ops));
                        });
                    }
                }
            }
            0
        }
        WM_COMMAND => {
            let id = wp & 0xFFFF;
            let notify = ((wp >> 16) & 0xFFFF) as u16;
            match id {
                ID_HK_LIST if notify == LBN_SELCHANGE => {
                    with_dlg_dispatch(|d| {
                        d.hotkey_editor_dirty = false;
                        defer_action(DeferredAction::SyncHotkeyEditor {
                            controls: d.hotkeys,
                            hotkeys: d.state.hotkeys,
                        });
                    });
                }
                ID_HK_CTRL | ID_HK_ALT | ID_HK_SHIFT | ID_HK_WIN if notify == BN_CLICKED => {
                    with_dlg_dispatch(|d| {
                        d.hotkey_editor_dirty = true;
                        defer_action(DeferredAction::ApplyHotkeySlotEdit {
                            tab_ctrl: d.tab_ctrl,
                            error_label: d.error_label,
                            controls: d.hotkeys,
                            clear: false,
                            reject_duplicate: false,
                        });
                    });
                }
                ID_HK_KEY if notify == CBN_SELCHANGE => {
                    with_dlg_dispatch(|d| {
                        d.hotkey_editor_dirty = true;
                        defer_action(DeferredAction::ApplyHotkeySlotEdit {
                            tab_ctrl: d.tab_ctrl,
                            error_label: d.error_label,
                            controls: d.hotkeys,
                            clear: false,
                            reject_duplicate: false,
                        });
                    });
                }
                ID_HK_APPLY => {
                    with_dlg_dispatch(|d| {
                        d.hotkey_editor_dirty = true;
                        defer_action(DeferredAction::ApplyHotkeySlotEdit {
                            tab_ctrl: d.tab_ctrl,
                            error_label: d.error_label,
                            controls: d.hotkeys,
                            clear: false,
                            reject_duplicate: true,
                        });
                    });
                }
                ID_HK_CLEAR => {
                    with_dlg_dispatch(|d| {
                        d.hotkey_editor_dirty = false;
                        defer_action(DeferredAction::ApplyHotkeySlotEdit {
                            tab_ctrl: d.tab_ctrl,
                            error_label: d.error_label,
                            controls: d.hotkeys,
                            clear: true,
                            reject_duplicate: false,
                        });
                    });
                }
                ID_OUT_BROWSE if notify == BN_CLICKED => {
                    with_dlg_dispatch(|d| {
                        defer_action(DeferredAction::BrowseAutoSaveDir {
                            owner: d.hwnd,
                            edit_dir: d.output.edit_dir,
                        });
                    });
                }
                id if id == ID_OK || id == IDOK as usize => {
                    with_dlg_dispatch(|d| {
                        defer_action(DeferredAction::AcceptAndClose {
                            hwnd: d.hwnd,
                            tab_ctrl: d.tab_ctrl,
                            error_label: d.error_label,
                            capture: d.capture,
                            output: d.output,
                            general: d.general,
                            hotkeys: d.hotkeys,
                        });
                    });
                }
                id if id == ID_CANCEL || id == IDCANCEL as usize => {
                    with_dlg_dispatch(|d| {
                        d.accepted = false;
                        d.done = true;
                        defer_action(DeferredAction::WakeLoop(d.hwnd));
                    });
                }
                _ => {}
            }
            0
        }
        WM_DPICHANGED => {
            let new_dpi = (wp & 0xFFFF) as i32;
            let (x, y) = if lp != 0 {
                let suggested = *(lp as *const RECT);
                (suggested.left, suggested.top)
            } else {
                let mut wr = RECT::default();
                GetWindowRect(hwnd, &mut wr);
                (wr.left, wr.top)
            };
            let dpi = if new_dpi > 0 {
                new_dpi
            } else {
                crate::capture::tips::window_dpi(hwnd)
            };
            with_dlg_dispatch(|_| {
                defer_action(DeferredAction::DpiChanged {
                    hwnd,
                    new_dpi: dpi,
                    x,
                    y,
                });
            });
            0
        }
        WM_KEYDOWN => {
            if wp as u16 == VK_ESCAPE {
                with_dlg_dispatch(|d| {
                    d.accepted = false;
                    d.done = true;
                    defer_action(DeferredAction::WakeLoop(d.hwnd));
                });
            }
            0
        }
        WM_CLOSE => {
            with_dlg_dispatch(|d| {
                d.accepted = false;
                d.done = true;
                defer_action(DeferredAction::WakeLoop(d.hwnd));
            });
            0
        }
        WM_DESTROY => {
            with_dlg(|d| d.done = true);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
