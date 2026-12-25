//! Win32 Modal Settings Dialog (WP-CAP-5).
//!
//! Allows viewing and editing:
//! - Capture options: delay seconds, include mouse cursor, auto-copy to
//!   clipboard, preview in editor, minimize at startup, start to tray.
//! - Output options: destination (`Editor`, `Clipboard`, `File`, `Auto Save`,
//!   `Printer`, `Draw`), auto-save directory, filename template, output format.
//! - General UI options: language (`System`, `English`, `中文`) and icon size
//!   tier (`Small`, `Medium`, `Large`, `XL`).
//! - Hotkeys: all 15 hotkey slots (Alt/Ctrl/Shift/Win modifiers + virtual key).
//!
//! Entry point: `pub fn show(settings: &mut ProgramSettings) -> bool`.
//! Returns `true` if the user clicked OK (having mutated `settings`), or
//! `false` on Cancel / close.

use std::cell::RefCell;
use std::mem;
use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, GetSysColorBrush,
    InvalidateRect, SetBkColor, SetTextColor, COLOR_BTNFACE, HDC, HFONT, PAINTSTRUCT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    PostMessageW, RegisterClassExW, SetForegroundWindow, ShowWindow, TranslateMessage, SW_SHOW,
    WM_CLOSE, WM_COMMAND, WM_CTLCOLORBTN, WM_CTLCOLORSTATIC, WM_DESTROY, WM_KEYDOWN, WM_NULL,
    WM_PAINT, WM_SYSCOLORCHANGE, WNDCLASSEXW, WS_CAPTION, WS_EX_DLGMODALFRAME, WS_POPUP,
    WS_SYSMENU,
};

use crate::config::ProgramSettings;

mod controls;
mod model;
mod tabs;
#[cfg(test)]
mod tests;

pub use model::*;

use controls::{
    ID_CANCEL, ID_HK_APPLY, ID_HK_CLEAR, ID_HK_LIST, ID_OK, ID_TAB_CAPTURE, ID_TAB_GENERAL,
    ID_TAB_HOTKEYS, ID_TAB_OUTPUT, LBN_SELCHANGE,
};
use tabs::{
    apply_controls_snapshot, apply_show_ops, build_action_buttons, build_capture_tab,
    build_general_tab, build_hotkeys_tab, build_output_tab, build_tab_bar, collect_tab_show_ops,
    read_controls_snapshot, read_hotkey_slot_edit, sync_hotkey_editor_controls,
    update_hotkey_listbox_row, CaptureControls, GeneralControls, HotkeyControls, OutputControls,
};

// --- Win32 modal dialog runtime ---

struct DialogRuntime {
    hwnd: HWND,
    state: SettingsDialogState,
    active_tab: usize,
    tab_pages: [Vec<HWND>; 4],
    capture: CaptureControls,
    output: OutputControls,
    general: GeneralControls,
    hotkeys: HotkeyControls,
    accepted: bool,
    done: bool,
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
        controls: HotkeyControls,
        clear: bool,
    },
    AcceptAndClose {
        hwnd: HWND,
        capture: CaptureControls,
        output: OutputControls,
        general: GeneralControls,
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
                DeferredAction::ApplyHotkeySlotEdit { controls, clear } => {
                    if let Some((idx, new_val)) = read_hotkey_slot_edit(controls, clear) {
                        let updated = with_dlg(|d| {
                            d.state.hotkeys[idx] = new_val;
                            d.state.hotkeys
                        });
                        if let Some(hotkeys) = updated {
                            if clear {
                                sync_hotkey_editor_controls(controls, &hotkeys);
                            }
                            update_hotkey_listbox_row(controls, idx, hotkeys[idx]);
                        }
                    }
                }
                DeferredAction::AcceptAndClose {
                    hwnd,
                    capture,
                    output,
                    general,
                } => {
                    let snap = read_controls_snapshot(capture, output, general);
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
    font: HFONT,
}

impl DialogSessionGuard {
    #[cfg(test)]
    fn enter(rt: Box<DialogRuntime>) -> Self {
        Self::enter_with_resources(rt, ptr::null_mut(), ptr::null_mut())
    }

    fn enter_with_resources(rt: Box<DialogRuntime>, hwnd: HWND, font: HFONT) -> Self {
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
        Self { hwnd, font }
    }

    fn take(self) -> Option<Box<DialogRuntime>> {
        DLG.with(|cell| cell.try_borrow_mut().ok().and_then(|mut slot| slot.take()))
    }
}

impl Drop for DialogSessionGuard {
    fn drop(&mut self) {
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
            if !self.hwnd.is_null() {
                DestroyWindow(self.hwnd);
                self.hwnd = ptr::null_mut();
            }
            if !self.font.is_null() {
                DeleteObject(self.font as _);
                self.font = ptr::null_mut();
            }
        }
    }
}

/// Open the modal Settings dialog. Returns `true` if the user clicked OK
/// (mutating `settings`), or `false` on Cancel / close.
pub fn show(settings: &mut ProgramSettings) -> bool {
    let dpi = crate::capture::tips::screen_dpi();
    let s = |v: i32| crate::capture::tips::scale(v, dpi);
    let win_w = s(540);
    let win_h = s(420);

    let mut cur = POINT { x: 200, y: 200 };
    unsafe {
        GetCursorPos(&mut cur);
    }
    let mon = unsafe { crate::capture::tips::monitor_at(cur.x, cur.y) };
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
            WS_EX_DLGMODALFRAME,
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
    let init = SettingsDialogState::from_settings(settings);

    // Build all child controls.
    let (capture, output, general, hotkeys, tab_pages) = unsafe {
        build_tab_bar(hwnd, font, dpi);
        let (capture, tab0) = build_capture_tab(hwnd, font, dpi, &init);
        let (output, tab1) = build_output_tab(hwnd, font, dpi, &init);
        let (general, tab2) = build_general_tab(hwnd, font, dpi, &init);
        let (hotkeys, tab3) = build_hotkeys_tab(hwnd, font, dpi, &init);
        build_action_buttons(hwnd, font, dpi);
        (capture, output, general, hotkeys, [tab0, tab1, tab2, tab3])
    };

    let mut rt = Box::new(DialogRuntime {
        hwnd,
        state: init,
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

    let guard = DialogSessionGuard::enter_with_resources(rt, hwnd, font);

    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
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
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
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
        WM_COMMAND => {
            let id = wp & 0xFFFF;
            let notify = ((wp >> 16) & 0xFFFF) as u16;
            match id {
                ID_TAB_CAPTURE => {
                    with_dlg_dispatch(|d| {
                        let ops = collect_tab_show_ops(d, 0);
                        defer_action(DeferredAction::ShowControls(ops));
                    });
                }
                ID_TAB_OUTPUT => {
                    with_dlg_dispatch(|d| {
                        let ops = collect_tab_show_ops(d, 1);
                        defer_action(DeferredAction::ShowControls(ops));
                    });
                }
                ID_TAB_GENERAL => {
                    with_dlg_dispatch(|d| {
                        let ops = collect_tab_show_ops(d, 2);
                        defer_action(DeferredAction::ShowControls(ops));
                    });
                }
                ID_TAB_HOTKEYS => {
                    with_dlg_dispatch(|d| {
                        let ops = collect_tab_show_ops(d, 3);
                        defer_action(DeferredAction::ShowControls(ops));
                    });
                }
                ID_HK_LIST if notify == LBN_SELCHANGE => {
                    with_dlg_dispatch(|d| {
                        defer_action(DeferredAction::SyncHotkeyEditor {
                            controls: d.hotkeys,
                            hotkeys: d.state.hotkeys,
                        });
                    });
                }
                ID_HK_APPLY => {
                    with_dlg_dispatch(|d| {
                        defer_action(DeferredAction::ApplyHotkeySlotEdit {
                            controls: d.hotkeys,
                            clear: false,
                        });
                    });
                }
                ID_HK_CLEAR => {
                    with_dlg_dispatch(|d| {
                        defer_action(DeferredAction::ApplyHotkeySlotEdit {
                            controls: d.hotkeys,
                            clear: true,
                        });
                    });
                }
                ID_OK => {
                    with_dlg_dispatch(|d| {
                        defer_action(DeferredAction::AcceptAndClose {
                            hwnd: d.hwnd,
                            capture: d.capture,
                            output: d.output,
                            general: d.general,
                        });
                    });
                }
                ID_CANCEL => {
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
