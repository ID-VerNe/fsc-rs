use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::Graphics::Gdi::HFONT;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SendMessageW, SetWindowTextW, ShowWindow, SW_HIDE, SW_SHOW, WS_BORDER, WS_TABSTOP, WS_VISIBLE,
    WS_VSCROLL,
};

use crate::config::IconSize;

use super::controls::{
    add_combo_items, create_ctrl_tracked, get_window_string, is_checked, set_checked,
    ControlLayout, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CBS_DROPDOWNLIST,
    CB_GETCURSEL, CB_SETCURSEL, ES_AUTOHSCROLL, ES_NUMBER, ID_CANCEL, ID_HK_APPLY, ID_HK_CLEAR,
    ID_HK_LIST, ID_OK, ID_TAB_CAPTURE, ID_TAB_GENERAL, ID_TAB_HOTKEYS, ID_TAB_OUTPUT, LBS_NOTIFY,
    LB_ADDSTRING, LB_DELETESTRING, LB_GETCURSEL, LB_INSERTSTRING, LB_SETCURSEL,
};
use super::model::{
    destination_from_index, destination_index, format_from_index, format_hotkey, format_index,
    language_from_index, language_index, SettingsDialogState, DESTINATIONS, FORMATS,
    HOTKEY_SLOT_NAMES, LANGUAGES, VK_CHOICES,
};
use super::DialogRuntime;

#[derive(Clone, Copy)]
pub(super) struct CaptureControls {
    edit_delay: HWND,
    chk_cursor: HWND,
    chk_autocopy: HWND,
    chk_preview: HWND,
    chk_minimize: HWND,
    chk_tray: HWND,
}

#[derive(Clone, Copy)]
pub(super) struct OutputControls {
    cmb_dest: HWND,
    edit_dir: HWND,
    edit_template: HWND,
    cmb_format: HWND,
}

#[derive(Clone, Copy)]
pub(super) struct GeneralControls {
    cmb_lang: HWND,
    cmb_icon: HWND,
}

#[derive(Clone, Copy)]
pub(super) struct HotkeyControls {
    lb_hotkeys: HWND,
    chk_hk_ctrl: HWND,
    chk_hk_alt: HWND,
    chk_hk_shift: HWND,
    chk_hk_win: HWND,
    cmb_hk_key: HWND,
}

pub(super) unsafe fn build_tab_bar(
    hwnd: HWND,
    layouts: &mut Vec<ControlLayout>,
    font: HFONT,
    dpi: i32,
) {
    // Top tab bar buttons
    let tab_labels = ["Capture", "Output", "General", "Hotkeys"];
    let tab_ids = [
        ID_TAB_CAPTURE,
        ID_TAB_OUTPUT,
        ID_TAB_GENERAL,
        ID_TAB_HOTKEYS,
    ];
    for i in 0..4 {
        create_ctrl_tracked(
            hwnd,
            layouts,
            "BUTTON",
            tab_labels[i],
            WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON,
            14 + i as i32 * 124,
            12,
            118,
            28,
            dpi,
            tab_ids[i],
            font,
        );
    }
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
        "Delay before capture (0-30 sec):",
        0,
        20,
        62,
        210,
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
        235,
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
        "Include mouse cursor in capture",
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
        "Auto-copy capture to clipboard",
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
        "Preview in editor",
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
        "Minimize at startup",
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
        "Start to system tray",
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
        "Output destination:",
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
    let dest_labels: Vec<&str> = DESTINATIONS.iter().map(|&(_, l)| l).collect();
    add_combo_items(cmb_dest, &dest_labels, destination_index(init.destination));

    let lbl_dir = create_ctrl_tracked(
        hwnd,
        layouts,
        "STATIC",
        "Auto-save directory:",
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
        330,
        24,
        dpi,
        0,
        font,
    );

    let lbl_tpl = create_ctrl_tracked(
        hwnd,
        layouts,
        "STATIC",
        "Filename template:",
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

    let lbl_fmt = create_ctrl_tracked(
        hwnd,
        layouts,
        "STATIC",
        "Output format:",
        0,
        20,
        188,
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
        184,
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
        "UI Language:",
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
    let lang_labels: Vec<&str> = LANGUAGES.iter().map(|&(_, l)| l).collect();
    add_combo_items(cmb_lang, &lang_labels, language_index(init.language_no));

    let lbl_icon = create_ctrl_tracked(
        hwnd,
        layouts,
        "STATIC",
        "Toolbar icon size:",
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
        &["Small (16px)", "Medium (20px)", "Large (24px)", "XL (32px)"],
        init.icon_size.as_i8() as usize,
    );
    let page = vec![lbl_lang, cmb_lang, lbl_icon, cmb_icon];
    let controls = GeneralControls { cmb_lang, cmb_icon };
    (controls, page)
}

pub(super) unsafe fn build_hotkeys_tab(
    hwnd: HWND,
    layouts: &mut Vec<ControlLayout>,
    font: HFONT,
    dpi: i32,
    init: &SettingsDialogState,
) -> (HotkeyControls, Vec<HWND>) {
    // --- Tab 3: Hotkeys ---
    let lb_hotkeys = create_ctrl_tracked(
        hwnd,
        layouts,
        "LISTBOX",
        "",
        WS_BORDER | WS_VSCROLL | WS_TABSTOP | LBS_NOTIFY,
        20,
        56,
        480,
        190,
        dpi,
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

    let chk_hk_ctrl = create_ctrl_tracked(
        hwnd,
        layouts,
        "BUTTON",
        "Ctrl",
        WS_TABSTOP | BS_AUTOCHECKBOX,
        20,
        258,
        60,
        24,
        dpi,
        0,
        font,
    );
    let chk_hk_alt = create_ctrl_tracked(
        hwnd,
        layouts,
        "BUTTON",
        "Alt",
        WS_TABSTOP | BS_AUTOCHECKBOX,
        85,
        258,
        55,
        24,
        dpi,
        0,
        font,
    );
    let chk_hk_shift = create_ctrl_tracked(
        hwnd,
        layouts,
        "BUTTON",
        "Shift",
        WS_TABSTOP | BS_AUTOCHECKBOX,
        145,
        258,
        65,
        24,
        dpi,
        0,
        font,
    );
    let chk_hk_win = create_ctrl_tracked(
        hwnd,
        layouts,
        "BUTTON",
        "Win",
        WS_TABSTOP | BS_AUTOCHECKBOX,
        215,
        258,
        55,
        24,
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
        275,
        256,
        120,
        220,
        dpi,
        0,
        font,
    );
    let vk_labels: Vec<&str> = VK_CHOICES.iter().map(|&(_, l)| l).collect();
    add_combo_items(cmb_hk_key, &vk_labels, 0);
    let btn_hk_apply = create_ctrl_tracked(
        hwnd,
        layouts,
        "BUTTON",
        "Set",
        WS_TABSTOP | BS_PUSHBUTTON,
        402,
        256,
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
        "Clear",
        WS_TABSTOP | BS_PUSHBUTTON,
        452,
        256,
        48,
        24,
        dpi,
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
        "OK",
        WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON,
        320,
        340,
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
        "Cancel",
        WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON,
        415,
        340,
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

pub(super) fn update_hotkey_listbox_row(controls: HotkeyControls, idx: usize, slot: (u8, u8)) {
    unsafe {
        let line = format!(
            "{}  ->  {}",
            HOTKEY_SLOT_NAMES[idx],
            format_hotkey(slot.0, slot.1)
        );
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
}

pub(super) fn read_controls_snapshot(
    capture: CaptureControls,
    output: OutputControls,
    general: GeneralControls,
) -> ControlsSnapshot {
    unsafe {
        let delay_str = get_window_string(capture.edit_delay);
        let delay_seconds = delay_str.trim().parse::<i8>().unwrap_or(0).clamp(0, 30);
        let include_cursor = is_checked(capture.chk_cursor);
        let auto_copy_to_clipboard = is_checked(capture.chk_autocopy);
        let preview_in_editor = is_checked(capture.chk_preview);
        let minimize_at_start_up = is_checked(capture.chk_minimize);
        let start_to_tray = is_checked(capture.chk_tray);

        let dest_idx = SendMessageW(output.cmb_dest, CB_GETCURSEL, 0, 0).max(0) as usize;
        let destination = destination_from_index(dest_idx);
        let auto_save_dir = get_window_string(output.edit_dir).trim().to_string();
        let filename_template = get_window_string(output.edit_template).trim().to_string();
        let fmt_idx = SendMessageW(output.cmb_format, CB_GETCURSEL, 0, 0).max(0) as usize;
        let output_format = format_from_index(fmt_idx);

        let lang_idx = SendMessageW(general.cmb_lang, CB_GETCURSEL, 0, 0).max(0) as usize;
        let language_no = language_from_index(lang_idx);
        let icon_idx = SendMessageW(general.cmb_icon, CB_GETCURSEL, 0, 0).clamp(0, 3) as i8;
        let icon_size = IconSize::from_i8(icon_idx).unwrap_or_default();

        let _ = SetWindowTextW(
            capture.edit_delay,
            crate::i18n::wide_nul(&delay_seconds.to_string()).as_ptr(),
        );

        ControlsSnapshot {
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
        }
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
    if !snap.filename_template.is_empty() {
        state.filename_template = snap.filename_template;
    }
    state.output_format = snap.output_format;
    state.language_no = snap.language_no;
    state.icon_size = snap.icon_size;
}
