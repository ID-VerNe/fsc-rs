use std::mem;
use std::path::Path;
use std::sync::atomic::Ordering;

use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, GetSystemMetrics, GetWindowRect,
    MoveWindow, SetForegroundWindow, ShowWindow, TrackPopupMenu, HMENU, MF_CHECKED, MF_DISABLED,
    MF_POPUP, MF_SEPARATOR, MF_STRING, SM_CXSCREEN, SM_CYSCREEN, SW_HIDE, SW_SHOW, TPM_RETURNCMD,
    TPM_RIGHTBUTTON,
};

use crate::config::{IconSize, ProgramSettings};

use super::dispatch::open_last_saved_location;
use super::{persist_settings, CAPTURE_DEST, DELAY_SECS, INCLUDE_CURSOR};

/// Output destination (`CaptureDestination` in `fsc.db`, spec 04 §4.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CaptureDest {
    Editor = 0,
    Clipboard = 1,
    File = 2,
    AutoSave = 3,
    Printer = 4,
    Draw = 9,
    PinToScreen = 10,
}

impl CaptureDest {
    pub(crate) fn from_setting(v: Option<i8>) -> Self {
        match v {
            Some(0) => Self::Editor,
            Some(1) => Self::Clipboard,
            Some(2) => Self::File,
            Some(3) => Self::AutoSave,
            Some(4) => Self::Printer,
            Some(9) => Self::Draw,
            Some(10) => Self::PinToScreen,
            _ => Self::Editor,
        }
    }

    pub(crate) const fn as_setting(self) -> i8 {
        self as i8
    }

    /// Map the Output submenu index (0..=6) to the persisted `CaptureDestination` enum.
    pub(crate) fn from_menu_index(idx: usize) -> Option<Self> {
        Some(match idx {
            0 => Self::Editor,
            1 => Self::Draw,
            2 => Self::Clipboard,
            3 => Self::File,
            4 => Self::AutoSave,
            5 => Self::Printer,
            6 => Self::PinToScreen,
            _ => return None,
        })
    }

    /// Inverse of [`Self::from_menu_index`]: which Output submenu row should be checked.
    pub(crate) const fn menu_index(self) -> usize {
        match self {
            Self::Editor => 0,
            Self::Draw => 1,
            Self::Clipboard => 2,
            Self::File => 3,
            Self::AutoSave => 4,
            Self::Printer => 5,
            Self::PinToScreen => 6,
        }
    }
}

/// Map a Delay submenu row index to delay seconds (`0 => 0`, `2..=10 => 1..=9`).
/// Row 1 is the separator between "No Delay" and "1 second".
pub(crate) fn delay_secs_from_menu_index(idx: usize) -> Option<i32> {
    match idx {
        0 => Some(0),
        2..=10 => Some((idx - 1) as i32),
        _ => None,
    }
}

/// Inverse of [`delay_secs_from_menu_index`]: which Delay submenu row gets `MF_CHECKED`.
pub(crate) fn delay_menu_index(secs: i32) -> usize {
    if secs <= 0 {
        0
    } else {
        (secs.clamp(1, 9) + 1) as usize
    }
}

/// Declarative representation of a Win32 popup menu entry so the tray and
/// Output menus can be unit-tested without creating real `HMENU` handles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MenuEntry {
    Item {
        flags: u32,
        id: usize,
        label: String,
    },
    Separator,
    Submenu {
        label: String,
        items: Vec<MenuEntry>,
    },
}

unsafe fn append_menu_entries(m: HMENU, entries: &[MenuEntry]) {
    for entry in entries {
        match entry {
            MenuEntry::Item { flags, id, label } => {
                let wide = crate::i18n::wide_nul(label);
                AppendMenuW(m, *flags, *id, wide.as_ptr());
            }
            MenuEntry::Separator => {
                AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
            }
            MenuEntry::Submenu { label, items } => {
                let child = CreatePopupMenu();
                if !child.is_null() {
                    append_menu_entries(child, items);
                    let wide = crate::i18n::wide_nul(label);
                    AppendMenuW(m, MF_POPUP, child as usize, wide.as_ptr());
                }
            }
        }
    }
}

/// Dynamic tray label for the update check/progress menu entry.
pub(super) fn update_menu_label(state: &crate::updater::UpdateState) -> String {
    match state {
        crate::updater::UpdateState::Checking => crate::i18n::t("tray.checking_update").to_string(),
        crate::updater::UpdateState::Downloading {
            downloaded, total, ..
        } => {
            if let Some(pct) = crate::updater::download_percentage(*downloaded, *total) {
                crate::i18n::t("tray.downloading_update_pct").replace("{pct}", &pct.to_string())
            } else {
                crate::i18n::t("tray.downloading_update_bytes")
                    .replace("{downloaded}", &crate::updater::format_bytes(*downloaded))
            }
        }
        _ => crate::i18n::t("tray.check_update").to_string(),
    }
}

/// Build the tray context menu tree, containing only implemented commands and
/// clean section separators.
pub(super) fn tray_menu_entries(settings: &ProgramSettings) -> Vec<MenuEntry> {
    let update_state = crate::updater::current_state();
    tray_menu_entries_with_update(settings, &update_state)
}

/// Build the tray context menu tree with an explicit updater state snapshot
/// (exposed for unit testing dynamic Checking/Downloading/Ready labels).
pub(super) fn tray_menu_entries_with_update(
    settings: &ProgramSettings,
    update_state: &crate::updater::UpdateState,
) -> Vec<MenuEntry> {
    let item = |flags: u32, id: usize, text: &str| MenuEntry::Item {
        flags,
        id,
        label: text.to_string(),
    };
    let sub = |text: &str, items: Vec<MenuEntry>| MenuEntry::Submenu {
        label: text.to_string(),
        items,
    };

    let options_items = vec![
        sub(
            crate::i18n::t("cmd.delay_before"),
            delay_menu_entries(settings),
        ),
        MenuEntry::Separator,
        item(
            MF_STRING
                | if settings.display_mouse_cursor.unwrap_or(false) {
                    MF_CHECKED
                } else {
                    0
                },
            TRAY_TOGGLE_BASE,
            crate::i18n::t("tray.include_pointer"),
        ),
        item(
            MF_STRING
                | if settings.auto_copy_to_clipboard.unwrap_or(false) {
                    MF_CHECKED
                } else {
                    0
                },
            TRAY_TOGGLE_AUTO_COPY,
            crate::i18n::t("tray.copy_clipboard"),
        ),
        item(
            MF_STRING
                | if settings.preview_in_editor.unwrap_or(false) {
                    MF_CHECKED
                } else {
                    0
                },
            TRAY_TOGGLE_PREVIEW_EDITOR,
            crate::i18n::t("tray.preview_editor"),
        ),
        MenuEntry::Separator,
        sub(
            crate::i18n::t("tray.icon_size"),
            IconSize::ALL
                .iter()
                .map(|&tier| {
                    let mut flags = MF_STRING;
                    if settings.icon_size() == tier {
                        flags |= MF_CHECKED;
                    }
                    item(
                        flags,
                        TRAY_ICON_BASE + tier.as_i8() as usize,
                        crate::i18n::t(tier.i18n_key()),
                    )
                })
                .collect(),
        ),
    ];

    let open_file_items = vec![
        item(
            MF_STRING,
            TRAY_OPEN_FILE_OPEN,
            crate::i18n::t("tray.open_file_open"),
        ),
        item(
            MF_STRING,
            TRAY_OPEN_FILE_CLIPBOARD,
            crate::i18n::t("tray.open_file_clipboard"),
        ),
    ];

    let language_items = crate::i18n::Lang::ALL
        .iter()
        .map(|&lang| {
            let mut flags = MF_STRING;
            if crate::i18n::current() == lang {
                flags |= MF_CHECKED;
            }
            item(flags, TRAY_LANG_BASE + lang.as_i8() as usize, lang.label())
        })
        .collect();

    let mut entries = vec![
        item(
            MF_STRING,
            TRAY_SHOW_PANEL,
            crate::i18n::t("tray.show_panel"),
        ),
        item(MF_STRING, TRAY_MINIMIZE, crate::i18n::t("tray.minimize")),
        MenuEntry::Separator,
        item(
            MF_STRING,
            crate::main_panel::CMD_ACTIVE_WINDOW as usize,
            crate::i18n::t("cmd.active_window"),
        ),
        item(
            MF_STRING,
            crate::main_panel::CMD_WINDOW_OBJECT as usize,
            crate::i18n::t("cmd.window_object"),
        ),
        item(
            MF_STRING,
            crate::main_panel::CMD_RECTANGLE as usize,
            crate::i18n::t("cmd.rectangle_region"),
        ),
        item(
            MF_STRING,
            crate::main_panel::CMD_FREEHAND as usize,
            crate::i18n::t("cmd.freehand_region"),
        ),
        item(
            MF_STRING,
            crate::main_panel::CMD_FULL_SCREEN as usize,
            crate::i18n::t("cmd.full_screen"),
        ),
        item(
            MF_STRING,
            crate::main_panel::CMD_SCROLLING as usize,
            crate::i18n::t("cmd.scrolling_window"),
        ),
        item(
            MF_STRING,
            crate::main_panel::CMD_FIXED_REGION as usize,
            crate::i18n::t("cmd.fixed_region"),
        ),
        item(
            MF_STRING,
            crate::main_panel::CMD_REPEAT as usize,
            crate::i18n::t("cmd.repeat_last"),
        ),
        MenuEntry::Separator,
        sub(
            crate::i18n::t("cmd.output"),
            output_menu_entries(settings, false),
        ),
        sub(crate::i18n::t("tray.options"), options_items),
        MenuEntry::Separator,
        sub(crate::i18n::t("cmd.open_file"), open_file_items),
        item(
            MF_STRING,
            TRAY_OPEN_LAST_LOCATION,
            crate::i18n::t("tray.open_last_location"),
        ),
        MenuEntry::Separator,
        item(
            MF_STRING,
            crate::main_panel::CMD_FOCUS as usize,
            crate::i18n::t("cmd.screen_focus"),
        ),
        item(
            MF_STRING,
            crate::main_panel::CMD_MAGNIFIER as usize,
            crate::i18n::t("cmd.magnifier"),
        ),
        item(
            MF_STRING,
            crate::main_panel::CMD_PICKER as usize,
            crate::i18n::t("cmd.color_picker"),
        ),
        item(
            MF_STRING,
            crate::main_panel::CMD_CROSSHAIR as usize,
            crate::i18n::t("cmd.crosshair"),
        ),
        item(
            MF_STRING,
            crate::main_panel::CMD_RULER as usize,
            crate::i18n::t("cmd.ruler"),
        ),
        MenuEntry::Separator,
        item(
            MF_STRING,
            crate::main_panel::CMD_SETTINGS as usize,
            crate::i18n::t("cmd.settings"),
        ),
        item(
            MF_STRING,
            TRAY_CHECK_UPDATE,
            &update_menu_label(update_state),
        ),
    ];
    if let crate::updater::UpdateState::Ready { info, .. } = update_state {
        entries.push(item(
            MF_STRING,
            TRAY_INSTALL_UPDATE,
            &crate::i18n::t("tray.install_update").replace("{version}", &info.version),
        ));
    }
    entries.extend([
        item(
            MF_STRING,
            TRAY_RESET_POS,
            crate::i18n::t("tray.reset_position"),
        ),
        item(MF_STRING, TRAY_POS_UR, crate::i18n::t("tray.upper_right")),
        item(MF_STRING, TRAY_POS_LR, crate::i18n::t("tray.lower_right")),
        MenuEntry::Separator,
        sub(crate::i18n::t("tray.language"), language_items),
        item(
            MF_STRING,
            crate::main_panel::CMD_EXIT as usize,
            crate::i18n::t("cmd.exit"),
        ),
    ]);
    entries
}

/// Tray menu, mirroring `TMainPanel.TrayMenu` (spec 04 §2.2) with only
/// implemented commands exposed so dead entries never clutter navigation.
pub(super) fn tray_menu(
    owner: HWND,
    panel: HWND,
    settings: &mut ProgramSettings,
    db_path: &Path,
    anchor: Option<POINT>,
) -> Option<i32> {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return None;
        }
        append_menu_entries(menu, &tray_menu_entries(settings));

        let pt = match anchor {
            Some(p) => p,
            None => {
                let mut cur = mem::zeroed();
                GetCursorPos(&mut cur);
                cur
            }
        };
        SetForegroundWindow(owner);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            owner,
            std::ptr::null(),
        );
        DestroyMenu(menu);
        if cmd == 0 {
            return None;
        }
        let cmd = cmd as i32;
        if tray_local_command(cmd, panel, settings, Some(db_path)) {
            return None;
        }
        Some(cmd)
    }
}

/// Build the Output destination menu entries (shared by the tray submenu and
/// the main panel's Output button popup). Only destinations supported by
/// [`CaptureDest::from_menu_index`] are included.
pub(super) fn output_menu_entries(
    settings: &ProgramSettings,
    include_options: bool,
) -> Vec<MenuEntry> {
    let mut entries = Vec::new();
    entries.push(MenuEntry::Item {
        flags: MF_STRING | MF_DISABLED,
        id: 0,
        label: crate::i18n::t("tray.dest_caption").to_string(),
    });
    entries.push(MenuEntry::Separator);
    let active_idx = CaptureDest::from_setting(settings.capture_destination).menu_index();
    for (i, key) in DESTINATIONS.iter().enumerate() {
        if CaptureDest::from_menu_index(i).is_none() {
            continue;
        }
        let id = TRAY_DEST_BASE + i;
        let mut flags = MF_STRING;
        if active_idx == i {
            flags |= MF_CHECKED;
        }
        entries.push(MenuEntry::Item {
            flags,
            id,
            label: crate::i18n::t(key).to_string(),
        });
    }
    if include_options {
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::Item {
            flags: MF_STRING
                | if settings.auto_copy_to_clipboard.unwrap_or(false) {
                    MF_CHECKED
                } else {
                    0
                },
            id: TRAY_TOGGLE_AUTO_COPY,
            label: crate::i18n::t("tray.copy_clipboard").to_string(),
        });
        entries.push(MenuEntry::Item {
            flags: MF_STRING
                | if settings.preview_in_editor.unwrap_or(false) {
                    MF_CHECKED
                } else {
                    0
                },
            id: TRAY_TOGGLE_PREVIEW_EDITOR,
            label: crate::i18n::t("tray.preview_editor").to_string(),
        });
    }
    entries
}

/// Populate the Output destination menu (shared by the tray submenu and the
/// main panel's Output button popup).
unsafe fn populate_output_menu(m: HMENU, settings: &ProgramSettings, include_options: bool) {
    append_menu_entries(m, &output_menu_entries(settings, include_options));
}

/// Build the Delay-before-Capture menu entries (shared by the tray submenu and
/// the main panel's Delay command).
fn delay_menu_entries(settings: &ProgramSettings) -> Vec<MenuEntry> {
    let mut entries = Vec::new();
    let cur = settings.delay_before_capture.unwrap_or(0).clamp(0, 9) as i32;
    let checked_idx = delay_menu_index(cur);
    for (i, key) in DELAY_LABELS.iter().enumerate() {
        if i == 1 {
            entries.push(MenuEntry::Separator);
            continue;
        }
        let mut flags = MF_STRING;
        if checked_idx == i {
            flags |= MF_CHECKED;
        }
        entries.push(MenuEntry::Item {
            flags,
            id: TRAY_DELAY_BASE + i,
            label: crate::i18n::t(key).to_string(),
        });
    }
    entries.push(MenuEntry::Separator);
    entries.push(MenuEntry::Item {
        flags: MF_STRING
            | if settings.delay_auto_clear.unwrap_or(false) {
                MF_CHECKED
            } else {
                0
            },
        id: TRAY_DELAY_AUTO_RESET,
        label: crate::i18n::t("tray.delay_auto_reset").to_string(),
    });
    entries
}

/// Populate the Delay-before-Capture menu (shared by the tray submenu and the
/// main panel's Delay command).
unsafe fn populate_delay_menu(m: HMENU, settings: &ProgramSettings) {
    append_menu_entries(m, &delay_menu_entries(settings));
}

pub(super) fn show_output_popup(
    owner: HWND,
    settings: &mut ProgramSettings,
    db_path: Option<&Path>,
) {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        populate_output_menu(menu, settings, true);
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(owner);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            owner,
            std::ptr::null(),
        );
        DestroyMenu(menu);
        if cmd != 0 {
            tray_local_command(cmd as i32, std::ptr::null_mut(), settings, db_path);
        }
    }
}

pub(super) fn show_delay_popup(
    owner: HWND,
    settings: &mut ProgramSettings,
    db_path: Option<&Path>,
) {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        populate_delay_menu(menu, settings);
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(owner);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            owner,
            std::ptr::null(),
        );
        DestroyMenu(menu);
        if cmd != 0 {
            tray_local_command(cmd as i32, std::ptr::null_mut(), settings, db_path);
        }
    }
}

/// DFM tray-menu command ids that do not go through `run_panel_command`.
const TRAY_SHOW_PANEL: usize = 1001;
const TRAY_MINIMIZE: usize = 1002;
pub(super) const TRAY_OPEN_FILE_OPEN: usize = 1501;
pub(super) const TRAY_OPEN_FILE_CLIPBOARD: usize = 1502;
const TRAY_OPEN_LAST_LOCATION: usize = 1503;
const TRAY_RESET_POS: usize = 1531;
const TRAY_POS_UR: usize = 1532;
const TRAY_POS_LR: usize = 1533;
pub(super) const TRAY_DEST_BASE: usize = 1600;
const TRAY_DELAY_BASE: usize = 1612;
const TRAY_DELAY_AUTO_RESET: usize = 1625;
const TRAY_TOGGLE_BASE: usize = 1630;
const TRAY_TOGGLE_AUTO_COPY: usize = 1631;
const TRAY_TOGGLE_PREVIEW_EDITOR: usize = 1634;
/// Icon-size radio commands (issue #14): `TRAY_ICON_BASE + tier.as_i8()`.
pub(super) const TRAY_ICON_BASE: usize = 1640;
/// Language radio commands: `TRAY_LANG_BASE + Lang::as_i8()`.
pub(super) const TRAY_LANG_BASE: usize = 1650;
/// Auto-updater tray commands.
pub(super) const TRAY_CHECK_UPDATE: usize = 1660;
pub(super) const TRAY_INSTALL_UPDATE: usize = 1661;

/// Resource keys for the Output destination submenu.
pub(super) const DESTINATIONS: [&str; 7] = [
    "tray.dest.0",
    "tray.dest.1",
    "tray.dest.2",
    "tray.dest.3",
    "tray.dest.4",
    "tray.dest.5",
    "tray.dest.pin",
];
const DELAY_LABELS: [&str; 11] = [
    "tray.delay.0",
    "tray.delay.1",
    "tray.delay.2",
    "tray.delay.3",
    "tray.delay.4",
    "tray.delay.5",
    "tray.delay.6",
    "tray.delay.7",
    "tray.delay.8",
    "tray.delay.9",
    "tray.delay.10",
];

fn tray_local_command(
    cmd: i32,
    panel: HWND,
    settings: &mut ProgramSettings,
    db_path: Option<&Path>,
) -> bool {
    match cmd as usize {
        TRAY_SHOW_PANEL => {
            crate::main_panel::reveal_and_focus(panel);
            true
        }
        TRAY_MINIMIZE => {
            if !panel.is_null() {
                unsafe { ShowWindow(panel, SW_HIDE) };
            }
            true
        }
        TRAY_RESET_POS => {
            move_panel(panel, 528, 240);
            true
        }
        TRAY_POS_UR => {
            let x = unsafe { GetSystemMetrics(SM_CXSCREEN) } - panel_width(panel) - 24;
            move_panel(panel, x, 24);
            true
        }
        TRAY_POS_LR => {
            let x = unsafe { GetSystemMetrics(SM_CXSCREEN) } - panel_width(panel) - 24;
            let y = unsafe { GetSystemMetrics(SM_CYSCREEN) } - panel_height(panel) - 64;
            move_panel(panel, x, y);
            true
        }
        n if (TRAY_DEST_BASE..TRAY_DEST_BASE + DESTINATIONS.len()).contains(&n) => {
            if let Some(dest) = CaptureDest::from_menu_index(n - TRAY_DEST_BASE) {
                CAPTURE_DEST.store(dest.as_setting() as i32, Ordering::Relaxed);
                settings.capture_destination = Some(dest.as_setting());
                persist_settings(db_path, settings, "capture destination");
            }
            true
        }
        n if (TRAY_DELAY_BASE..TRAY_DELAY_BASE + DELAY_LABELS.len()).contains(&n) => {
            if let Some(secs) = delay_secs_from_menu_index(n - TRAY_DELAY_BASE) {
                DELAY_SECS.store(secs, Ordering::Relaxed);
                settings.delay_before_capture = Some(secs as i8);
                persist_settings(db_path, settings, "delay before capture");
            }
            true
        }
        TRAY_DELAY_AUTO_RESET => {
            let next = !settings.delay_auto_clear.unwrap_or(false);
            settings.delay_auto_clear = Some(next);
            persist_settings(db_path, settings, "delay auto reset");
            true
        }
        TRAY_TOGGLE_BASE => {
            let next = !settings.display_mouse_cursor.unwrap_or(false);
            INCLUDE_CURSOR.store(next, Ordering::Relaxed);
            settings.display_mouse_cursor = Some(next);
            persist_settings(db_path, settings, "include mouse pointer");
            true
        }
        TRAY_TOGGLE_AUTO_COPY => {
            let next = !settings.auto_copy_to_clipboard.unwrap_or(false);
            settings.auto_copy_to_clipboard = Some(next);
            persist_settings(db_path, settings, "auto copy to clipboard");
            true
        }
        TRAY_TOGGLE_PREVIEW_EDITOR => {
            let next = !settings.preview_in_editor.unwrap_or(false);
            settings.preview_in_editor = Some(next);
            persist_settings(db_path, settings, "preview in editor");
            true
        }
        TRAY_OPEN_LAST_LOCATION => {
            open_last_saved_location(settings);
            true
        }
        _ => false,
    }
}

fn panel_rect(panel: HWND) -> (i32, i32, i32, i32) {
    if panel.is_null() {
        return (0, 0, 309, 192);
    }
    let mut rc = windows_sys::Win32::Foundation::RECT::default();
    unsafe {
        GetWindowRect(panel, &mut rc);
    }
    (rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top)
}

fn panel_width(panel: HWND) -> i32 {
    panel_rect(panel).2
}

fn panel_height(panel: HWND) -> i32 {
    panel_rect(panel).3
}

fn move_panel(panel: HWND, x: i32, y: i32) {
    if panel.is_null() {
        return;
    }
    let (_, _, w, h) = panel_rect(panel);
    unsafe {
        MoveWindow(panel, x, y, w, h, 1);
        ShowWindow(panel, SW_SHOW);
    }
}
