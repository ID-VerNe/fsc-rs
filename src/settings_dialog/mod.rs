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

use std::cell::UnsafeCell;
use std::mem;
use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, PAINTSTRUCT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    PostMessageW, RegisterClassExW, SetForegroundWindow, ShowWindow, TranslateMessage, SW_SHOW,
    WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_KEYDOWN, WM_NULL, WM_PAINT, WNDCLASSEXW, WS_CAPTION,
    WS_EX_DLGMODALFRAME, WS_POPUP, WS_SYSMENU,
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
    apply_hotkey_slot_edit, build_action_buttons, build_capture_tab, build_general_tab,
    build_hotkeys_tab, build_output_tab, build_tab_bar, read_controls_into_state, switch_tab,
    sync_hotkey_editor_from_selection, CaptureControls, GeneralControls, HotkeyControls,
    OutputControls,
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

thread_local! {
    static DLG: UnsafeCell<Option<Box<DialogRuntime>>> = const { UnsafeCell::new(None) };
}

fn with_dlg<R>(f: impl FnOnce(&mut DialogRuntime) -> R) -> Option<R> {
    DLG.with(|cell| {
        let slot = unsafe { &mut *cell.get() };
        slot.as_mut().map(|d| f(d))
    })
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
    sync_hotkey_editor_from_selection(&rt);
    switch_tab(&mut rt, 0);

    DLG.with(|cell| unsafe { *cell.get() = Some(rt) });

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

    let result = DLG.with(|cell| {
        let slot = unsafe { &mut *cell.get() };
        slot.take()
    });

    unsafe {
        DestroyWindow(hwnd);
        if !font.is_null() {
            DeleteObject(font as _);
        }
    }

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
                let bg = CreateSolidBrush(0x00F0F0F0);
                if !bg.is_null() {
                    FillRect(hdc, &ps.rcPaint, bg);
                    DeleteObject(bg as _);
                }
                EndPaint(hwnd, &ps);
            }
            0
        }
        WM_COMMAND => {
            let id = wp & 0xFFFF;
            let notify = ((wp >> 16) & 0xFFFF) as u16;
            match id {
                ID_TAB_CAPTURE => {
                    with_dlg(|d| switch_tab(d, 0));
                }
                ID_TAB_OUTPUT => {
                    with_dlg(|d| switch_tab(d, 1));
                }
                ID_TAB_GENERAL => {
                    with_dlg(|d| switch_tab(d, 2));
                }
                ID_TAB_HOTKEYS => {
                    with_dlg(|d| switch_tab(d, 3));
                }
                ID_HK_LIST if notify == LBN_SELCHANGE => {
                    with_dlg(|d| sync_hotkey_editor_from_selection(d));
                }
                ID_HK_APPLY => {
                    with_dlg(|d| apply_hotkey_slot_edit(d, false));
                }
                ID_HK_CLEAR => {
                    with_dlg(|d| apply_hotkey_slot_edit(d, true));
                }
                ID_OK => {
                    with_dlg(|d| {
                        read_controls_into_state(d);
                        d.accepted = true;
                        d.done = true;
                        PostMessageW(d.hwnd, WM_NULL, 0, 0);
                    });
                }
                ID_CANCEL => {
                    with_dlg(|d| {
                        d.accepted = false;
                        d.done = true;
                        PostMessageW(d.hwnd, WM_NULL, 0, 0);
                    });
                }
                _ => {}
            }
            0
        }
        WM_KEYDOWN => {
            if wp as u16 == VK_ESCAPE {
                with_dlg(|d| {
                    d.accepted = false;
                    d.done = true;
                    PostMessageW(d.hwnd, WM_NULL, 0, 0);
                });
            }
            0
        }
        WM_CLOSE => {
            with_dlg(|d| {
                d.accepted = false;
                d.done = true;
                PostMessageW(d.hwnd, WM_NULL, 0, 0);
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
