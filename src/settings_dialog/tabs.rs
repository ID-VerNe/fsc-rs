use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::Graphics::Gdi::HFONT;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SendMessageW, SetWindowTextW, ShowWindow, SW_HIDE, SW_SHOW, WS_BORDER, WS_TABSTOP, WS_VISIBLE,
    WS_VSCROLL,
};

use crate::config::IconSize;

use super::controls::{
    add_combo_items, create_ctrl, get_window_string, is_checked, set_checked, BS_AUTOCHECKBOX,
    BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CBS_DROPDOWNLIST, CB_GETCURSEL, CB_SETCURSEL, ES_AUTOHSCROLL,
    ES_NUMBER, ID_CANCEL, ID_HK_APPLY, ID_HK_CLEAR, ID_HK_LIST, ID_OK, ID_TAB_CAPTURE,
    ID_TAB_GENERAL, ID_TAB_HOTKEYS, ID_TAB_OUTPUT, LBS_NOTIFY, LB_ADDSTRING, LB_DELETESTRING,
    LB_GETCURSEL, LB_INSERTSTRING, LB_SETCURSEL,
};
use super::model::{
    destination_from_index, destination_index, format_from_index, format_hotkey, format_index,
    language_from_index, language_index, SettingsDialogState, DESTINATIONS, FORMATS,
    HOTKEY_SLOT_NAMES, LANGUAGES, VK_CHOICES,
};
use super::DialogRuntime;

pub(super) struct CaptureControls {
    edit_delay: HWND,
    chk_cursor: HWND,
    chk_autocopy: HWND,
    chk_preview: HWND,
    chk_minimize: HWND,
    chk_tray: HWND,
}

pub(super) struct OutputControls {
    cmb_dest: HWND,
    edit_dir: HWND,
    edit_template: HWND,
    cmb_format: HWND,
}

pub(super) struct GeneralControls {
    cmb_lang: HWND,
    cmb_icon: HWND,
}

pub(super) struct HotkeyControls {
    lb_hotkeys: HWND,
    chk_hk_ctrl: HWND,
    chk_hk_alt: HWND,
    chk_hk_shift: HWND,
    chk_hk_win: HWND,
    cmb_hk_key: HWND,
}

pub(super) unsafe fn build_tab_bar(hwnd: HWND, font: HFONT, dpi: u32) {
    let s = |v: i32| crate::capture::tips::scale(v, dpi);
    // Top tab bar buttons
    let tab_labels = ["Capture", "Output", "General", "Hotkeys"];
    let tab_ids = [
        ID_TAB_CAPTURE,
        ID_TAB_OUTPUT,
        ID_TAB_GENERAL,
        ID_TAB_HOTKEYS,
    ];
    for i in 0..4 {
        create_ctrl(
            hwnd,
            "BUTTON",
            tab_labels[i],
            WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON,
            s(14 + i as i32 * 124),
            s(12),
            s(118),
            s(28),
            tab_ids[i],
            font,
        );
    }
}

pub(super) unsafe fn build_capture_tab(
    hwnd: HWND,
    font: HFONT,
    dpi: u32,
    init: &SettingsDialogState,
) -> (CaptureControls, Vec<HWND>) {
    let s = |v: i32| crate::capture::tips::scale(v, dpi);
    // --- Tab 0: Capture ---
    let lbl_delay = create_ctrl(
        hwnd,
        "STATIC",
        "Delay before capture (0-30 sec):",
        0,
        s(20),
        s(62),
        s(210),
        s(22),
        0,
        font,
    );
    let edit_delay = create_ctrl(
        hwnd,
        "EDIT",
        &init.delay_seconds.to_string(),
        WS_BORDER | WS_TABSTOP | ES_NUMBER,
        s(235),
        s(58),
        s(70),
        s(24),
        0,
        font,
    );
    let chk_cursor = create_ctrl(
        hwnd,
        "BUTTON",
        "Include mouse cursor in capture",
        WS_TABSTOP | BS_AUTOCHECKBOX,
        s(20),
        s(96),
        s(360),
        s(24),
        0,
        font,
    );
    set_checked(chk_cursor, init.include_cursor);
    let chk_autocopy = create_ctrl(
        hwnd,
        "BUTTON",
        "Auto-copy capture to clipboard",
        WS_TABSTOP | BS_AUTOCHECKBOX,
        s(20),
        s(128),
        s(360),
        s(24),
        0,
        font,
    );
    set_checked(chk_autocopy, init.auto_copy_to_clipboard);
    let chk_preview = create_ctrl(
        hwnd,
        "BUTTON",
        "Preview in editor",
        WS_TABSTOP | BS_AUTOCHECKBOX,
        s(20),
        s(160),
        s(360),
        s(24),
        0,
        font,
    );
    set_checked(chk_preview, init.preview_in_editor);
    let chk_minimize = create_ctrl(
        hwnd,
        "BUTTON",
        "Minimize at startup",
        WS_TABSTOP | BS_AUTOCHECKBOX,
        s(20),
        s(192),
        s(360),
        s(24),
        0,
        font,
    );
    set_checked(chk_minimize, init.minimize_at_start_up);
    let chk_tray = create_ctrl(
        hwnd,
        "BUTTON",
        "Start to system tray",
        WS_TABSTOP | BS_AUTOCHECKBOX,
        s(20),
        s(224),
        s(360),
        s(24),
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
    font: HFONT,
    dpi: u32,
    init: &SettingsDialogState,
) -> (OutputControls, Vec<HWND>) {
    let s = |v: i32| crate::capture::tips::scale(v, dpi);
    // --- Tab 1: Output ---
    let lbl_dest = create_ctrl(
        hwnd,
        "STATIC",
        "Output destination:",
        0,
        s(20),
        s(62),
        s(140),
        s(22),
        0,
        font,
    );
    let cmb_dest = create_ctrl(
        hwnd,
        "COMBOBOX",
        "",
        WS_TABSTOP | CBS_DROPDOWNLIST | WS_VSCROLL,
        s(170),
        s(58),
        s(240),
        s(180),
        0,
        font,
    );
    let dest_labels: Vec<&str> = DESTINATIONS.iter().map(|&(_, l)| l).collect();
    add_combo_items(cmb_dest, &dest_labels, destination_index(init.destination));

    let lbl_dir = create_ctrl(
        hwnd,
        "STATIC",
        "Auto-save directory:",
        0,
        s(20),
        s(104),
        s(140),
        s(22),
        0,
        font,
    );
    let edit_dir = create_ctrl(
        hwnd,
        "EDIT",
        &init.auto_save_dir,
        WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL,
        s(170),
        s(100),
        s(330),
        s(24),
        0,
        font,
    );

    let lbl_tpl = create_ctrl(
        hwnd,
        "STATIC",
        "Filename template:",
        0,
        s(20),
        s(146),
        s(140),
        s(22),
        0,
        font,
    );
    let edit_template = create_ctrl(
        hwnd,
        "EDIT",
        &init.filename_template,
        WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL,
        s(170),
        s(142),
        s(330),
        s(24),
        0,
        font,
    );

    let lbl_fmt = create_ctrl(
        hwnd,
        "STATIC",
        "Output format:",
        0,
        s(20),
        s(188),
        s(140),
        s(22),
        0,
        font,
    );
    let cmb_format = create_ctrl(
        hwnd,
        "COMBOBOX",
        "",
        WS_TABSTOP | CBS_DROPDOWNLIST | WS_VSCROLL,
        s(170),
        s(184),
        s(160),
        s(160),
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
        lbl_tpl,
        edit_template,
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
    font: HFONT,
    dpi: u32,
    init: &SettingsDialogState,
) -> (GeneralControls, Vec<HWND>) {
    let s = |v: i32| crate::capture::tips::scale(v, dpi);
    // --- Tab 2: General ---
    let lbl_lang = create_ctrl(
        hwnd,
        "STATIC",
        "UI Language:",
        0,
        s(20),
        s(62),
        s(140),
        s(22),
        0,
        font,
    );
    let cmb_lang = create_ctrl(
        hwnd,
        "COMBOBOX",
        "",
        WS_TABSTOP | CBS_DROPDOWNLIST | WS_VSCROLL,
        s(170),
        s(58),
        s(200),
        s(140),
        0,
        font,
    );
    let lang_labels: Vec<&str> = LANGUAGES.iter().map(|&(_, l)| l).collect();
    add_combo_items(cmb_lang, &lang_labels, language_index(init.language_no));

    let lbl_icon = create_ctrl(
        hwnd,
        "STATIC",
        "Toolbar icon size:",
        0,
        s(20),
        s(104),
        s(140),
        s(22),
        0,
        font,
    );
    let cmb_icon = create_ctrl(
        hwnd,
        "COMBOBOX",
        "",
        WS_TABSTOP | CBS_DROPDOWNLIST | WS_VSCROLL,
        s(170),
        s(100),
        s(200),
        s(140),
        0,
        font,
    );
    add_combo_items(
        cmb_icon,
        &["Small (16px)", "Medium (20px)", "Large (24px)", "XL (32px)"],
        init.icon_size.as_i8() as usize,
    );
    let page = vec![lbl_lang, cmb_lang, lbl_icon, cmb_icon];
    let controls = GeneralControls { cmb_lang, cmb_icon };
    (controls, page)
}

pub(super) unsafe fn build_hotkeys_tab(
    hwnd: HWND,
    font: HFONT,
    dpi: u32,
    init: &SettingsDialogState,
) -> (HotkeyControls, Vec<HWND>) {
    let s = |v: i32| crate::capture::tips::scale(v, dpi);
    // --- Tab 3: Hotkeys ---
    let lb_hotkeys = create_ctrl(
        hwnd,
        "LISTBOX",
        "",
        WS_BORDER | WS_VSCROLL | WS_TABSTOP | LBS_NOTIFY,
        s(20),
        s(56),
        s(480),
        s(190),
        ID_HK_LIST,
        font,
    );
    for i in 0..15 {
        let line = format!(
            "{}  ->  {}",
            HOTKEY_SLOT_NAMES[i],
            format_hotkey(init.hotkeys[i].0, init.hotkeys[i].1)
        );
        let w = crate::i18n::wide_nul(&line);
        SendMessageW(lb_hotkeys, LB_ADDSTRING, 0, w.as_ptr() as LPARAM);
    }
    SendMessageW(lb_hotkeys, LB_SETCURSEL, 0, 0);

    let chk_hk_ctrl = create_ctrl(
        hwnd,
        "BUTTON",
        "Ctrl",
        WS_TABSTOP | BS_AUTOCHECKBOX,
        s(20),
        s(258),
        s(60),
        s(24),
        0,
        font,
    );
    let chk_hk_alt = create_ctrl(
        hwnd,
        "BUTTON",
        "Alt",
        WS_TABSTOP | BS_AUTOCHECKBOX,
        s(85),
        s(258),
        s(55),
        s(24),
        0,
        font,
    );
    let chk_hk_shift = create_ctrl(
        hwnd,
        "BUTTON",
        "Shift",
        WS_TABSTOP | BS_AUTOCHECKBOX,
        s(145),
        s(258),
        s(65),
        s(24),
        0,
        font,
    );
    let chk_hk_win = create_ctrl(
        hwnd,
        "BUTTON",
        "Win",
        WS_TABSTOP | BS_AUTOCHECKBOX,
        s(215),
        s(258),
        s(55),
        s(24),
        0,
        font,
    );
    let cmb_hk_key = create_ctrl(
        hwnd,
        "COMBOBOX",
        "",
        WS_TABSTOP | CBS_DROPDOWNLIST | WS_VSCROLL,
        s(275),
        s(256),
        s(120),
        s(220),
        0,
        font,
    );
    let vk_labels: Vec<&str> = VK_CHOICES.iter().map(|&(_, l)| l).collect();
    add_combo_items(cmb_hk_key, &vk_labels, 0);
    let btn_hk_apply = create_ctrl(
        hwnd,
        "BUTTON",
        "Set",
        WS_TABSTOP | BS_PUSHBUTTON,
        s(402),
        s(256),
        s(46),
        s(24),
        ID_HK_APPLY,
        font,
    );
    let btn_hk_clear = create_ctrl(
        hwnd,
        "BUTTON",
        "Clear",
        WS_TABSTOP | BS_PUSHBUTTON,
        s(452),
        s(256),
        s(48),
        s(24),
        ID_HK_CLEAR,
        font,
    );
    let page = vec![
        lb_hotkeys,
        chk_hk_ctrl,
        chk_hk_alt,
        chk_hk_shift,
        chk_hk_win,
        cmb_hk_key,
        btn_hk_apply,
        btn_hk_clear,
    ];
    let controls = HotkeyControls {
        lb_hotkeys,
        chk_hk_ctrl,
        chk_hk_alt,
        chk_hk_shift,
        chk_hk_win,
        cmb_hk_key,
    };
    (controls, page)
}

pub(super) unsafe fn build_action_buttons(hwnd: HWND, font: HFONT, dpi: u32) {
    let s = |v: i32| crate::capture::tips::scale(v, dpi);
    // Bottom OK / Cancel buttons (always visible)
    create_ctrl(
        hwnd,
        "BUTTON",
        "OK",
        WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON,
        s(320),
        s(340),
        s(85),
        s(28),
        ID_OK,
        font,
    );
    create_ctrl(
        hwnd,
        "BUTTON",
        "Cancel",
        WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON,
        s(415),
        s(340),
        s(85),
        s(28),
        ID_CANCEL,
        font,
    );
}

pub(super) fn switch_tab(d: &mut DialogRuntime, tab: usize) {
    d.active_tab = tab.min(3);
    unsafe {
        for (idx, ctrls) in d.tab_pages.iter().enumerate() {
            let cmd = if idx == d.active_tab {
                SW_SHOW
            } else {
                SW_HIDE
            };
            for &h in ctrls {
                ShowWindow(h, cmd);
            }
        }
    }
}

pub(super) fn sync_hotkey_editor_from_selection(d: &DialogRuntime) {
    unsafe {
        let sel = SendMessageW(d.hotkeys.lb_hotkeys, LB_GETCURSEL, 0, 0);
        if !(0..15).contains(&sel) {
            return;
        }
        let (ctrl, vk) = d.state.hotkeys[sel as usize];
        set_checked(d.hotkeys.chk_hk_alt, ctrl & 1 != 0);
        set_checked(d.hotkeys.chk_hk_ctrl, ctrl & 2 != 0);
        set_checked(d.hotkeys.chk_hk_shift, ctrl & 4 != 0);
        set_checked(d.hotkeys.chk_hk_win, ctrl & 8 != 0);
        let key_idx = VK_CHOICES
            .iter()
            .position(|&(code, _)| code == vk)
            .unwrap_or(0);
        SendMessageW(d.hotkeys.cmb_hk_key, CB_SETCURSEL, key_idx, 0);
    }
}

pub(super) fn apply_hotkey_slot_edit(d: &mut DialogRuntime, clear: bool) {
    unsafe {
        let sel = SendMessageW(d.hotkeys.lb_hotkeys, LB_GETCURSEL, 0, 0);
        if !(0..15).contains(&sel) {
            return;
        }
        let idx = sel as usize;
        if clear {
            d.state.hotkeys[idx] = (0, 0);
            sync_hotkey_editor_from_selection(d);
        } else {
            let mut mask = 0u8;
            if is_checked(d.hotkeys.chk_hk_alt) {
                mask |= 1;
            }
            if is_checked(d.hotkeys.chk_hk_ctrl) {
                mask |= 2;
            }
            if is_checked(d.hotkeys.chk_hk_shift) {
                mask |= 4;
            }
            if is_checked(d.hotkeys.chk_hk_win) {
                mask |= 8;
            }
            let key_sel = SendMessageW(d.hotkeys.cmb_hk_key, CB_GETCURSEL, 0, 0);
            let vk = VK_CHOICES
                .get(key_sel.max(0) as usize)
                .map(|&(code, _)| code)
                .unwrap_or(0);
            d.state.hotkeys[idx] = if vk == 0 { (0, 0) } else { (mask, vk) };
        }
        let line = format!(
            "{}  ->  {}",
            HOTKEY_SLOT_NAMES[idx],
            format_hotkey(d.state.hotkeys[idx].0, d.state.hotkeys[idx].1)
        );
        let w = crate::i18n::wide_nul(&line);
        SendMessageW(d.hotkeys.lb_hotkeys, LB_DELETESTRING, idx, 0);
        SendMessageW(
            d.hotkeys.lb_hotkeys,
            LB_INSERTSTRING,
            idx,
            w.as_ptr() as LPARAM,
        );
        SendMessageW(d.hotkeys.lb_hotkeys, LB_SETCURSEL, idx, 0);
    }
}

pub(super) fn read_controls_into_state(d: &mut DialogRuntime) {
    unsafe {
        let delay_str = get_window_string(d.capture.edit_delay);
        d.state.delay_seconds = delay_str.trim().parse::<i8>().unwrap_or(0).clamp(0, 30);
        d.state.include_cursor = is_checked(d.capture.chk_cursor);
        d.state.auto_copy_to_clipboard = is_checked(d.capture.chk_autocopy);
        d.state.preview_in_editor = is_checked(d.capture.chk_preview);
        d.state.minimize_at_start_up = is_checked(d.capture.chk_minimize);
        d.state.start_to_tray = is_checked(d.capture.chk_tray);

        let dest_idx = SendMessageW(d.output.cmb_dest, CB_GETCURSEL, 0, 0).max(0) as usize;
        d.state.destination = destination_from_index(dest_idx);
        d.state.auto_save_dir = get_window_string(d.output.edit_dir).trim().to_string();
        let tpl = get_window_string(d.output.edit_template).trim().to_string();
        if !tpl.is_empty() {
            d.state.filename_template = tpl;
        }
        let fmt_idx = SendMessageW(d.output.cmb_format, CB_GETCURSEL, 0, 0).max(0) as usize;
        d.state.output_format = format_from_index(fmt_idx);

        let lang_idx = SendMessageW(d.general.cmb_lang, CB_GETCURSEL, 0, 0).max(0) as usize;
        d.state.language_no = language_from_index(lang_idx);
        let icon_idx = SendMessageW(d.general.cmb_icon, CB_GETCURSEL, 0, 0).clamp(0, 3) as i8;
        d.state.icon_size = IconSize::from_i8(icon_idx).unwrap_or_default();
        let _ = SetWindowTextW(
            d.capture.edit_delay,
            crate::i18n::wide_nul(&d.state.delay_seconds.to_string()).as_ptr(),
        );
    }
}
