use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows_sys::Win32::Graphics::Gdi::HFONT;
use windows_sys::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleA;
use windows_sys::Win32::UI::Controls::{
    TCIF_TEXT, TCITEMW, TCM_INSERTITEMW, TCM_SETCURSEL, WC_TABCONTROLW,
};
use windows_sys::Win32::UI::Shell::{
    SHBrowseForFolderW, SHGetPathFromIDListW, BFFM_INITIALIZED, BFFM_SETSELECTIONW,
    BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, SendMessageW, ShowWindow, SW_HIDE, SW_SHOW, WM_SETFONT, WS_BORDER, WS_CHILD,
    WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

use crate::config::{IconSize, SingleKeyShortcutMode};
use crate::i18n::t;
use crate::shell::HotkeyRegStatus;

use super::controls::{
    add_combo_items, create_ctrl_tracked, get_window_string, is_checked, set_checked,
    ControlLayout, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_GROUPBOX, BS_PUSHBUTTON, CBS_DROPDOWNLIST,
    CB_GETCURSEL, CB_SETCURSEL, ES_AUTOHSCROLL, ES_NUMBER, ID_CANCEL, ID_ERROR_LABEL, ID_HK_ALT,
    ID_HK_APPLY, ID_HK_CLEAR, ID_HK_CTRL, ID_HK_KEY, ID_HK_LIST, ID_HK_SHIFT, ID_HK_WARN_CONFLICT,
    ID_HK_WIN, ID_OK, ID_OUT_BROWSE, ID_TAB_CTRL, LBS_NOTIFY, LB_ADDSTRING, LB_DELETESTRING,
    LB_GETCURSEL, LB_INSERTSTRING, LB_SETCURSEL,
};
use super::model::{
    destination_from_index, destination_index, format_from_index, format_hotkey_listbox_row,
    format_index, language_from_index, language_index, validate_hotkeys, validate_inputs,
    SettingsDialogState, ValidationError, DESTINATIONS, FORMATS, LANGUAGES, VK_CHOICES,
};
use super::DialogRuntime;

#[derive(Clone, Copy)]
pub(super) struct CaptureControls {
    pub(super) edit_delay: HWND,
    chk_cursor: HWND,
    chk_autocopy: HWND,
    chk_preview: HWND,
    chk_minimize: HWND,
    chk_tray: HWND,
}

#[derive(Clone, Copy)]
pub(super) struct OutputControls {
    cmb_dest: HWND,
    pub(super) edit_dir: HWND,
    pub(super) edit_template: HWND,
    cmb_format: HWND,
}

#[derive(Clone, Copy)]
pub(super) struct GeneralControls {
    cmb_lang: HWND,
    cmb_icon: HWND,
    cmb_shortcuts: HWND,
}

#[derive(Clone, Copy)]
pub(super) struct HotkeyControls {
    pub(super) lb_hotkeys: HWND,
    chk_hk_ctrl: HWND,
    chk_hk_alt: HWND,
    chk_hk_shift: HWND,
    chk_hk_win: HWND,
    cmb_hk_key: HWND,
    chk_warn_conflict: HWND,
}

pub(super) unsafe fn build_tab_bar(
    hwnd: HWND,
    layouts: &mut Vec<ControlLayout>,
    font: HFONT,
    dpi: i32,
) -> HWND {
    let s = |v: i32| crate::capture::tips::scale(v, dpi);
    let hinstance = GetModuleHandleA(ptr::null());
    let tab_ctrl = CreateWindowExW(
        0,
        WC_TABCONTROLW,
        ptr::null(),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP,
        s(12),
        s(10),
        s(500),
        s(30),
        hwnd,
        ID_TAB_CTRL as _,
        hinstance,
        ptr::null(),
    );
    if !tab_ctrl.is_null() {
        layouts.push(ControlLayout {
            hwnd: tab_ctrl,
            x96: 12,
            y96: 10,
            w96: 500,
            h96: 30,
        });
        if !font.is_null() {
            SendMessageW(tab_ctrl, WM_SETFONT, font as WPARAM, 1);
        }
        let tab_keys = [
            "settings.tab.capture",
            "settings.tab.output",
            "settings.tab.general",
            "settings.tab.hotkeys",
        ];
        for (idx, key) in tab_keys.iter().enumerate() {
            let mut wide = crate::i18n::wide_nul(t(key));
            let item = TCITEMW {
                mask: TCIF_TEXT,
                dwState: 0,
                dwStateMask: 0,
                pszText: wide.as_mut_ptr(),
                cchTextMax: 0,
                iImage: -1,
                lParam: 0,
            };
            SendMessageW(
                tab_ctrl,
                TCM_INSERTITEMW,
                idx,
                &item as *const TCITEMW as LPARAM,
            );
        }
        SendMessageW(tab_ctrl, TCM_SETCURSEL, 0, 0);
    }
    tab_ctrl
}

pub(super) unsafe fn build_capture_tab(
    hwnd: HWND,
    layouts: &mut Vec<ControlLayout>,
    font: HFONT,
    dpi: i32,
    init: &SettingsDialogState,
) -> (CaptureControls, Vec<HWND>) {
    // --- Tab 0: Capture ---
    let lbl_delay = create_ctrl_tracked(
        hwnd,
        layouts,
        "STATIC",
        t("settings.capture.delay"),
        0,
        20,
        62,
        220,
        22,
        dpi,
        0,
        font,
    );
    let edit_delay = create_ctrl_tracked(
        hwnd,
        layouts,
        "EDIT",
        &init.delay_seconds.to_string(),
        WS_BORDER | WS_TABSTOP | ES_NUMBER,
        245,
        58,
        70,
        24,
        dpi,
        0,
        font,
    );
    let chk_cursor = create_ctrl_tracked(
        hwnd,
        layouts,
        "BUTTON",
        t("settings.capture.include_cursor"),
        WS_TABSTOP | BS_AUTOCHECKBOX,
        20,
        96,
        360,
        24,
        dpi,
        0,
        font,
    );
    set_checked(chk_cursor, init.include_cursor);
    let chk_autocopy = create_ctrl_tracked(
        hwnd,
        layouts,
        "BUTTON",
        t("settings.capture.auto_copy"),
        WS_TABSTOP | BS_AUTOCHECKBOX,
        20,
        128,
        360,
        24,
        dpi,
        0,
        font,
    );
    set_checked(chk_autocopy, init.auto_copy_to_clipboard);
    let chk_preview = create_ctrl_tracked(
        hwnd,
        layouts,
        "BUTTON",
        t("settings.capture.preview_editor"),
        WS_TABSTOP | BS_AUTOCHECKBOX,
        20,
        160,
        360,
        24,
        dpi,
        0,
        font,
    );
    set_checked(chk_preview, init.preview_in_editor);
    let chk_minimize = create_ctrl_tracked(
        hwnd,
        layouts,
        "BUTTON",
        t("settings.capture.minimize_startup"),
        WS_TABSTOP | BS_AUTOCHECKBOX,
        20,
        192,
        360,
        24,
        dpi,
        0,
        font,
    );
    set_checked(chk_minimize, init.minimize_at_start_up);
    let chk_tray = create_ctrl_tracked(
        hwnd,
        layouts,
        "BUTTON",
        t("settings.capture.start_tray"),
        WS_TABSTOP | BS_AUTOCHECKBOX,
        20,
        224,
        360,
        24,
        dpi,
        0,
        font,
    );
    set_checked(chk_tray, init.start_to_tray);
    let page = vec![
        lbl_delay,
        edit_delay,
        chk_cursor,
        chk_autocopy,
        chk_preview,
        chk_minimize,
        chk_tray,
    ];
    let controls = CaptureControls {
        edit_delay,
        chk_cursor,
        chk_autocopy,
        chk_preview,
        chk_minimize,
        chk_tray,
    };
    (controls, page)
}

pub(super) unsafe fn build_output_tab(
    hwnd: HWND,
    layouts: &mut Vec<ControlLayout>,
    font: HFONT,
    dpi: i32,
    init: &SettingsDialogState,
) -> (OutputControls, Vec<HWND>) {
    // --- Tab 1: Output ---
    let lbl_dest = create_ctrl_tracked(
        hwnd,
        layouts,
        "STATIC",
        t("settings.output.destination"),
        0,
        20,
        62,
        140,
        22,
        dpi,
        0,
        font,
    );
    let cmb_dest = create_ctrl_tracked(
        hwnd,
        layouts,
        "COMBOBOX",
        "",
        WS_TABSTOP | CBS_DROPDOWNLIST | WS_VSCROLL,
        170,
        58,
        240,
        180,
        dpi,
        0,
        font,
    );
    let dest_labels: Vec<&str> = DESTINATIONS.iter().map(|&(_, key)| t(key)).collect();
    add_combo_items(cmb_dest, &dest_labels, destination_index(init.destination));

    let lbl_dir = create_ctrl_tracked(
        hwnd,
        layouts,
        "STATIC",
        t("settings.output.auto_save_dir"),
        0,
        20,
        104,
        140,
        22,
        dpi,
        0,
        font,
    );
    let edit_dir = create_ctrl_tracked(
        hwnd,
        layouts,
        "EDIT",
        &init.auto_save_dir,
        WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL,
        170,
        100,
        244,
        24,
        dpi,
        0,
        font,
    );
    let btn_browse = create_ctrl_tracked(
        hwnd,
        layouts,
        "BUTTON",
        t("settings.output.browse"),
        WS_TABSTOP | BS_PUSHBUTTON,
        420,
        100,
        80,
        24,
        dpi,
        ID_OUT_BROWSE,
        font,
    );

    let lbl_tpl = create_ctrl_tracked(
        hwnd,
        layouts,
        "STATIC",
        t("settings.output.filename_template"),
        0,
        20,
        146,
        140,
        22,
        dpi,
        0,
        font,
    );
    let edit_template = create_ctrl_tracked(
        hwnd,
        layouts,
        "EDIT",
        &init.filename_template,
        WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL,
        170,
        142,
        330,
        24,
        dpi,
        0,
        font,
    );
    let lbl_tpl_hint = create_ctrl_tracked(
        hwnd,
        layouts,
        "STATIC",
        t("settings.output.template_hint"),
        0,
        170,
        170,
        330,
        32,
        dpi,
        0,
        font,
    );

    let lbl_fmt = create_ctrl_tracked(
        hwnd,
        layouts,
        "STATIC",
        t("settings.output.format"),
        0,
        20,
        214,
        140,
        22,
        dpi,
        0,
        font,
    );
    let cmb_format = create_ctrl_tracked(
        hwnd,
        layouts,
        "COMBOBOX",
        "",
        WS_TABSTOP | CBS_DROPDOWNLIST | WS_VSCROLL,
        170,
        210,
        160,
        160,
        dpi,
        0,
        font,
    );
    let fmt_labels: Vec<&str> = FORMATS.iter().map(|&(_, l)| l).collect();
    add_combo_items(cmb_format, &fmt_labels, format_index(init.output_format));

    let page = vec![
        lbl_dest,
        cmb_dest,
        lbl_dir,
        edit_dir,
        btn_browse,
        lbl_tpl,
        edit_template,
        lbl_tpl_hint,
        lbl_fmt,
        cmb_format,
    ];
    let controls = OutputControls {
        cmb_dest,
        edit_dir,
        edit_template,
        cmb_format,
    };
    (controls, page)
}

pub(super) unsafe fn build_general_tab(
    hwnd: HWND,
    layouts: &mut Vec<ControlLayout>,
    font: HFONT,
    dpi: i32,
    init: &SettingsDialogState,
) -> (GeneralControls, Vec<HWND>) {
    // --- Tab 2: General ---
    let lbl_lang = create_ctrl_tracked(
        hwnd,
        layouts,
        "STATIC",
        t("settings.general.language"),
        0,
        20,
        62,
        140,
        22,
        dpi,
        0,
        font,
    );
    let cmb_lang = create_ctrl_tracked(
        hwnd,
        layouts,
        "COMBOBOX",
        "",
        WS_TABSTOP | CBS_DROPDOWNLIST | WS_VSCROLL,
        170,
        58,
        200,
        140,
        dpi,
        0,
        font,
    );
    let lang_labels: Vec<&str> = LANGUAGES.iter().map(|&(_, key)| t(key)).collect();
    add_combo_items(cmb_lang, &lang_labels, language_index(init.language_no));

    let lbl_icon = create_ctrl_tracked(
        hwnd,
        layouts,
        "STATIC",
        t("settings.general.icon_size"),
        0,
        20,
        104,
        140,
        22,
        dpi,
        0,
        font,
    );
    let cmb_icon = create_ctrl_tracked(
        hwnd,
        layouts,
        "COMBOBOX",
        "",
        WS_TABSTOP | CBS_DROPDOWNLIST | WS_VSCROLL,
        170,
        100,
        200,
        140,
        dpi,
        0,
        font,
    );
    add_combo_items(
        cmb_icon,
        &[
            t("settings.icon.small"),
            t("settings.icon.medium"),
            t("settings.icon.large"),
            t("settings.icon.xl"),
        ],
        init.icon_size.as_i8() as usize,
    );

    let lbl_shortcuts = create_ctrl_tracked(
        hwnd,
        layouts,
        "STATIC",
        t("settings.general.single_key_shortcuts"),
        0,
        20,
        146,
        140,
        22,
        dpi,
        0,
        font,
    );
    let cmb_shortcuts = create_ctrl_tracked(
        hwnd,
        layouts,
        "COMBOBOX",
        "",
        WS_TABSTOP | CBS_DROPDOWNLIST | WS_VSCROLL,
        170,
        142,
        220,
        140,
        dpi,
        0,
        font,
    );
    add_combo_items(
        cmb_shortcuts,
        &[
            t("settings.shortcuts.enabled"),
            t("settings.shortcuts.require_alt"),
            t("settings.shortcuts.disabled"),
        ],
        init.single_key_shortcuts.as_i8() as usize,
    );
    let page = vec![
        lbl_lang,
        cmb_lang,
        lbl_icon,
        cmb_icon,
        lbl_shortcuts,
        cmb_shortcuts,
    ];
    let controls = GeneralControls {
        cmb_lang,
        cmb_icon,
        cmb_shortcuts,
    };
    (controls, page)
}

pub(super) unsafe fn build_hotkeys_tab(
    hwnd: HWND,
    layouts: &mut Vec<ControlLayout>,
    font: HFONT,
    dpi: i32,
    init: &SettingsDialogState,
    hotkey_statuses: &[HotkeyRegStatus; 15],
) -> (HotkeyControls, Vec<HWND>) {
    // --- Tab 3: Hotkeys ---
    let lbl_hotkeys = create_ctrl_tracked(
        hwnd,
        layouts,
        "STATIC",
        t("settings.hotkeys.list_label"),
        0,
        20,
        50,
        480,
        20,
        dpi,
        0,
        font,
    );
    let lb_hotkeys = create_ctrl_tracked(
        hwnd,
        layouts,
        "LISTBOX",
        "",
        WS_BORDER | WS_VSCROLL | WS_TABSTOP | LBS_NOTIFY,
        20,
        72,
        480,
        150,
        dpi,
        ID_HK_LIST,
        font,
    );
    for i in 0..15 {
        let line = format_hotkey_listbox_row(i, init.hotkeys[i], hotkey_statuses[i]);
        let w = crate::i18n::wide_nul(&line);
        SendMessageW(lb_hotkeys, LB_ADDSTRING, 0, w.as_ptr() as LPARAM);
    }
    SendMessageW(lb_hotkeys, LB_SETCURSEL, 0, 0);

    let grp_modifiers = create_ctrl_tracked(
        hwnd,
        layouts,
        "BUTTON",
        t("settings.hotkeys.modifiers_group"),
        BS_GROUPBOX,
        20,
        230,
        250,
        56,
        dpi,
        0,
        font,
    );
    let chk_hk_ctrl = create_ctrl_tracked(
        hwnd,
        layouts,
        "BUTTON",
        "Ctrl",
        WS_TABSTOP | BS_AUTOCHECKBOX,
        30,
        252,
        54,
        24,
        dpi,
        ID_HK_CTRL,
        font,
    );
    let chk_hk_alt = create_ctrl_tracked(
        hwnd,
        layouts,
        "BUTTON",
        "Alt",
        WS_TABSTOP | BS_AUTOCHECKBOX,
        88,
        252,
        50,
        24,
        dpi,
        ID_HK_ALT,
        font,
    );
    let chk_hk_shift = create_ctrl_tracked(
        hwnd,
        layouts,
        "BUTTON",
        "Shift",
        WS_TABSTOP | BS_AUTOCHECKBOX,
        142,
        252,
        62,
        24,
        dpi,
        ID_HK_SHIFT,
        font,
    );
    let chk_hk_win = create_ctrl_tracked(
        hwnd,
        layouts,
        "BUTTON",
        "Win",
        WS_TABSTOP | BS_AUTOCHECKBOX,
        208,
        252,
        54,
        24,
        dpi,
        ID_HK_WIN,
        font,
    );
    let lbl_hk_key = create_ctrl_tracked(
        hwnd,
        layouts,
        "STATIC",
        t("settings.hotkeys.key_label"),
        0,
        280,
        232,
        115,
        18,
        dpi,
        0,
        font,
    );
    let cmb_hk_key = create_ctrl_tracked(
        hwnd,
        layouts,
        "COMBOBOX",
        "",
        WS_TABSTOP | CBS_DROPDOWNLIST | WS_VSCROLL,
        280,
        252,
        115,
        220,
        dpi,
        ID_HK_KEY,
        font,
    );
    let vk_labels: Vec<&str> = VK_CHOICES
        .iter()
        .map(|&(code, label)| {
            if code == 0 {
                t("settings.hotkeys.none")
            } else {
                label
            }
        })
        .collect();
    add_combo_items(cmb_hk_key, &vk_labels, 0);
    let btn_hk_apply = create_ctrl_tracked(
        hwnd,
        layouts,
        "BUTTON",
        t("settings.hotkeys.set"),
        WS_TABSTOP | BS_PUSHBUTTON,
        402,
        252,
        46,
        24,
        dpi,
        ID_HK_APPLY,
        font,
    );
    let btn_hk_clear = create_ctrl_tracked(
        hwnd,
        layouts,
        "BUTTON",
        t("settings.hotkeys.clear"),
        WS_TABSTOP | BS_PUSHBUTTON,
        452,
        252,
        48,
        24,
        dpi,
        ID_HK_CLEAR,
        font,
    );
    let chk_warn_conflict = create_ctrl_tracked(
        hwnd,
        layouts,
        "BUTTON",
        t("settings.hotkeys.warn_conflict"),
        WS_TABSTOP | BS_AUTOCHECKBOX,
        20,
        294,
        480,
        24,
        dpi,
        ID_HK_WARN_CONFLICT,
        font,
    );
    set_checked(chk_warn_conflict, !init.not_show_hotkey_conflict);
    let page = vec![
        lbl_hotkeys,
        lb_hotkeys,
        grp_modifiers,
        chk_hk_ctrl,
        chk_hk_alt,
        chk_hk_shift,
        chk_hk_win,
        lbl_hk_key,
        cmb_hk_key,
        btn_hk_apply,
        btn_hk_clear,
        chk_warn_conflict,
    ];
    let controls = HotkeyControls {
        lb_hotkeys,
        chk_hk_ctrl,
        chk_hk_alt,
        chk_hk_shift,
        chk_hk_win,
        cmb_hk_key,
        chk_warn_conflict,
    };
    (controls, page)
}

pub(super) unsafe fn build_error_label(
    hwnd: HWND,
    layouts: &mut Vec<ControlLayout>,
    font: HFONT,
    dpi: i32,
) -> HWND {
    create_ctrl_tracked(
        hwnd,
        layouts,
        "STATIC",
        "",
        WS_VISIBLE,
        20,
        326,
        485,
        24,
        dpi,
        ID_ERROR_LABEL,
        font,
    )
}

pub(super) unsafe fn build_action_buttons(
    hwnd: HWND,
    layouts: &mut Vec<ControlLayout>,
    font: HFONT,
    dpi: i32,
) {
    // Bottom OK / Cancel buttons (always visible)
    create_ctrl_tracked(
        hwnd,
        layouts,
        "BUTTON",
        t("settings.btn.ok"),
        WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON,
        320,
        358,
        85,
        28,
        dpi,
        ID_OK,
        font,
    );
    create_ctrl_tracked(
        hwnd,
        layouts,
        "BUTTON",
        t("settings.btn.cancel"),
        WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON,
        415,
        358,
        85,
        28,
        dpi,
        ID_CANCEL,
        font,
    );
}

pub(super) fn collect_tab_show_ops(d: &mut DialogRuntime, tab: usize) -> Vec<(HWND, i32)> {
    d.active_tab = tab.min(3);
    d.tab_pages
        .iter()
        .enumerate()
        .flat_map(|(idx, ctrls)| {
            let cmd = if idx == d.active_tab {
                SW_SHOW
            } else {
                SW_HIDE
            };
            ctrls.iter().copied().map(move |h| (h, cmd))
        })
        .collect()
}

pub(super) fn apply_show_ops(ops: &[(HWND, i32)]) {
    unsafe {
        for &(h, cmd) in ops {
            ShowWindow(h, cmd);
        }
    }
}

pub(super) fn sync_hotkey_editor_controls(controls: HotkeyControls, hotkeys: &[(u8, u8); 15]) {
    unsafe {
        let sel = SendMessageW(controls.lb_hotkeys, LB_GETCURSEL, 0, 0);
        if !(0..15).contains(&sel) {
            return;
        }
        let (ctrl, vk) = hotkeys[sel as usize];
        set_checked(controls.chk_hk_alt, ctrl & 1 != 0);
        set_checked(controls.chk_hk_ctrl, ctrl & 2 != 0);
        set_checked(controls.chk_hk_shift, ctrl & 4 != 0);
        set_checked(controls.chk_hk_win, ctrl & 8 != 0);
        let key_idx = VK_CHOICES
            .iter()
            .position(|&(code, _)| code == vk)
            .unwrap_or(0);
        SendMessageW(controls.cmb_hk_key, CB_SETCURSEL, key_idx, 0);
    }
}

pub(super) fn read_hotkey_slot_edit(
    controls: HotkeyControls,
    clear: bool,
) -> Option<(usize, (u8, u8))> {
    unsafe {
        let sel = SendMessageW(controls.lb_hotkeys, LB_GETCURSEL, 0, 0);
        if !(0..15).contains(&sel) {
            return None;
        }
        let idx = sel as usize;
        if clear {
            return Some((idx, (0, 0)));
        }
        let mut mask = 0u8;
        if is_checked(controls.chk_hk_alt) {
            mask |= 1;
        }
        if is_checked(controls.chk_hk_ctrl) {
            mask |= 2;
        }
        if is_checked(controls.chk_hk_shift) {
            mask |= 4;
        }
        if is_checked(controls.chk_hk_win) {
            mask |= 8;
        }
        let key_sel = SendMessageW(controls.cmb_hk_key, CB_GETCURSEL, 0, 0);
        let vk = VK_CHOICES
            .get(key_sel.max(0) as usize)
            .map(|&(code, _)| code)
            .unwrap_or(0);
        let value = if vk == 0 { (0, 0) } else { (mask, vk) };
        Some((idx, value))
    }
}

pub(super) fn update_hotkey_listbox_row(
    controls: HotkeyControls,
    idx: usize,
    slot: (u8, u8),
    status: HotkeyRegStatus,
) {
    unsafe {
        let line = format_hotkey_listbox_row(idx, slot, status);
        let w = crate::i18n::wide_nul(&line);
        SendMessageW(controls.lb_hotkeys, LB_DELETESTRING, idx, 0);
        SendMessageW(
            controls.lb_hotkeys,
            LB_INSERTSTRING,
            idx,
            w.as_ptr() as LPARAM,
        );
        SendMessageW(controls.lb_hotkeys, LB_SETCURSEL, idx, 0);
    }
}

unsafe extern "system" fn browse_folder_callback(
    hwnd: HWND,
    msg: u32,
    _lparam: LPARAM,
    lp_data: LPARAM,
) -> i32 {
    if msg == BFFM_INITIALIZED && lp_data != 0 {
        SendMessageW(hwnd, BFFM_SETSELECTIONW, 1, lp_data);
    }
    0
}

struct ComGuard(bool);

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

/// Open the native Windows folder picker dialog (`SHBrowseForFolderW`) seeded
/// with `initial_dir` when non-empty. Returns the selected filesystem path.
pub(super) fn browse_for_folder(owner: HWND, initial_dir: &str) -> Option<String> {
    let hr = unsafe { CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32) };
    let _com = ComGuard(hr >= 0);

    let title = crate::i18n::wide_nul(t("settings.output.browse_title"));
    let initial_wide = if initial_dir.is_empty() {
        None
    } else {
        Some(crate::i18n::wide_nul(initial_dir))
    };
    let mut display_name = [0u16; 260];
    let flags = if hr >= 0 {
        BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE
    } else {
        BIF_RETURNONLYFSDIRS
    };
    let bi = BROWSEINFOW {
        hwndOwner: owner,
        pidlRoot: ptr::null_mut(),
        pszDisplayName: display_name.as_mut_ptr(),
        lpszTitle: title.as_ptr(),
        ulFlags: flags,
        lpfn: initial_wide.as_ref().map(|_| browse_folder_callback as _),
        lParam: initial_wide
            .as_ref()
            .map(|w| w.as_ptr() as LPARAM)
            .unwrap_or(0),
        iImage: 0,
    };

    let pidl = unsafe { SHBrowseForFolderW(&bi) };
    if pidl.is_null() {
        return None;
    }

    let mut path_buf = [0u16; 1024];
    let ok = unsafe { SHGetPathFromIDListW(pidl, path_buf.as_mut_ptr()) };
    unsafe {
        CoTaskMemFree(pidl as *const _);
    }
    if ok == 0 {
        return None;
    }
    let len = path_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(path_buf.len());
    let chosen = String::from_utf16_lossy(&path_buf[..len]);
    if chosen.is_empty() {
        None
    } else {
        Some(chosen)
    }
}

pub(super) struct ControlsSnapshot {
    delay_seconds: i8,
    include_cursor: bool,
    auto_copy_to_clipboard: bool,
    preview_in_editor: bool,
    minimize_at_start_up: bool,
    start_to_tray: bool,
    destination: i8,
    auto_save_dir: String,
    filename_template: String,
    output_format: i8,
    language_no: i8,
    icon_size: IconSize,
    single_key_shortcuts: SingleKeyShortcutMode,
    not_show_hotkey_conflict: bool,
}

pub(super) fn read_controls_snapshot(
    capture: CaptureControls,
    output: OutputControls,
    general: GeneralControls,
    hotkeys: HotkeyControls,
    hotkey_values: &[(u8, u8); 15],
) -> Result<ControlsSnapshot, ValidationError> {
    unsafe {
        let delay_str = get_window_string(capture.edit_delay);
        let template_str = get_window_string(output.edit_template);
        let (delay_seconds, filename_template) = validate_inputs(&delay_str, &template_str)?;
        validate_hotkeys(hotkey_values)?;

        let include_cursor = is_checked(capture.chk_cursor);
        let auto_copy_to_clipboard = is_checked(capture.chk_autocopy);
        let preview_in_editor = is_checked(capture.chk_preview);
        let minimize_at_start_up = is_checked(capture.chk_minimize);
        let start_to_tray = is_checked(capture.chk_tray);

        let dest_idx = SendMessageW(output.cmb_dest, CB_GETCURSEL, 0, 0).max(0) as usize;
        let destination = destination_from_index(dest_idx);
        let auto_save_dir = get_window_string(output.edit_dir).trim().to_string();
        let fmt_idx = SendMessageW(output.cmb_format, CB_GETCURSEL, 0, 0).max(0) as usize;
        let output_format = format_from_index(fmt_idx);

        let lang_idx = SendMessageW(general.cmb_lang, CB_GETCURSEL, 0, 0).max(0) as usize;
        let language_no = language_from_index(lang_idx);
        let icon_idx = SendMessageW(general.cmb_icon, CB_GETCURSEL, 0, 0).clamp(0, 3) as i8;
        let icon_size = IconSize::from_i8(icon_idx).unwrap_or_default();
        let shortcuts_idx =
            SendMessageW(general.cmb_shortcuts, CB_GETCURSEL, 0, 0).clamp(0, 2) as i8;
        let single_key_shortcuts =
            SingleKeyShortcutMode::from_i8(shortcuts_idx).unwrap_or_default();
        let not_show_hotkey_conflict = !is_checked(hotkeys.chk_warn_conflict);

        Ok(ControlsSnapshot {
            delay_seconds,
            include_cursor,
            auto_copy_to_clipboard,
            preview_in_editor,
            minimize_at_start_up,
            start_to_tray,
            destination,
            auto_save_dir,
            filename_template,
            output_format,
            language_no,
            icon_size,
            single_key_shortcuts,
            not_show_hotkey_conflict,
        })
    }
}

pub(super) fn apply_controls_snapshot(state: &mut SettingsDialogState, snap: ControlsSnapshot) {
    state.delay_seconds = snap.delay_seconds;
    state.include_cursor = snap.include_cursor;
    state.auto_copy_to_clipboard = snap.auto_copy_to_clipboard;
    state.preview_in_editor = snap.preview_in_editor;
    state.minimize_at_start_up = snap.minimize_at_start_up;
    state.start_to_tray = snap.start_to_tray;
    state.destination = snap.destination;
    state.auto_save_dir = snap.auto_save_dir;
    state.filename_template = snap.filename_template;
    state.output_format = snap.output_format;
    state.language_no = snap.language_no;
    state.icon_size = snap.icon_size;
    state.single_key_shortcuts = snap.single_key_shortcuts;
    state.not_show_hotkey_conflict = snap.not_show_hotkey_conflict;
}
