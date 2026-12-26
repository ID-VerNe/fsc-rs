use std::sync::Mutex;

use windows_sys::Win32::Foundation::{GetLastError, HWND};

use crate::config::ProgramSettings;

/// Capture-mode ids (spec 04 §1.4: slot number == mode id for 1..=15).
pub const MODE_ACTIVE_WINDOW: i32 = 1;
pub const MODE_WINDOW_OBJECT: i32 = 2;
pub const MODE_RECTANGLE: i32 = 3;
pub const MODE_FREEHAND: i32 = 4;
pub const MODE_FULL_SCREEN: i32 = 5;
pub const MODE_SCROLLING: i32 = 6;
pub const MODE_MAGNIFIER: i32 = 7;
pub const MODE_PICKER: i32 = 8;
pub const MODE_RULER: i32 = 9;
pub const MODE_FIXED_REGION: i32 = 10;
pub const MODE_REPEAT: i32 = 11;
pub const MODE_PASTE_CLIPBOARD: i32 = 12;
pub const MODE_CROSSHAIR: i32 = 13;
pub const MODE_SETTINGS: i32 = 14;
pub const MODE_FOCUS: i32 = 15;

/// One hotkey slot. RegisterHotKey id = slot index (the original uses
/// GlobalAddAtom ids, an implementation detail unobservable to us).
#[derive(Clone)]
pub(crate) struct Slot {
    pub(crate) id: i32,
    pub(crate) mods: u32,
    pub(crate) vk: u32,
    pub(crate) mode: i32,
    pub(crate) registered: bool,
    /// `GetLastError()` captured right after `RegisterHotKey`; 0 when the
    /// call succeeded. Recorded so a conflict report can name the OS error.
    pub(crate) last_error: u32,
}

/// Read (HotkeyCtrlN, HotkeyCodeN) from settings. Delphi Int8 widened to
/// dword. Returns None when the slot is unassigned (code == 0 -> not
/// registered, spec 04 §1.1 guard).
fn ctrl_code(s: &ProgramSettings, n: usize) -> Option<(u32, u32)> {
    let ctrl_field: Option<i8> = match n {
        1 => s.hotkey_ctrl1,
        2 => s.hotkey_ctrl2,
        3 => s.hotkey_ctrl3,
        4 => s.hotkey_ctrl4,
        5 => s.hotkey_ctrl5,
        6 => s.hotkey_ctrl6,
        7 => s.hotkey_ctrl7,
        8 => s.hotkey_ctrl8,
        9 => s.hotkey_ctrl9,
        10 => s.hotkey_ctrl10,
        11 => s.hotkey_ctrl11,
        12 => s.hotkey_ctrl12,
        13 => s.hotkey_ctrl13,
        14 => s.hotkey_ctrl14,
        15 => s.hotkey_ctrl15,
        _ => None,
    };
    let code_field: Option<i8> = match n {
        1 => s.hotkey_code1,
        2 => s.hotkey_code2,
        3 => s.hotkey_code3,
        4 => s.hotkey_code4,
        5 => s.hotkey_code5,
        6 => s.hotkey_code6,
        7 => s.hotkey_code7,
        8 => s.hotkey_code8,
        9 => s.hotkey_code9,
        10 => s.hotkey_code10,
        11 => s.hotkey_code11,
        12 => s.hotkey_code12,
        13 => s.hotkey_code13,
        14 => s.hotkey_code14,
        15 => s.hotkey_code15,
        _ => None,
    };
    let ctrl = ctrl_field?;
    let code = code_field?;
    if code == 0 {
        return None;
    }
    Some((ctrl as u32, code as u32))
}

/// Decode the configured hotkey slots into the shell/probe slot table.
///
/// The shell loop then calls `RegisterHotKey` per slot and updates
/// `registered` / `last_error`; the probe keeps the table read-only
/// (`registered=true`) and never touches the OS hotkey table (issue #30).
pub(crate) fn decode_slots(settings: &ProgramSettings) -> Vec<Slot> {
    let mut slots: Vec<Slot> = Vec::new();
    for slot in 1..=15usize {
        let Some((ctrl, code)) = ctrl_code(settings, slot) else {
            continue;
        };
        let mods = mods_to_win32(ctrl);
        slots.push(Slot {
            id: slot as i32,
            mods,
            vk: code,
            mode: mode_for_slot(slot),
            registered: true,
            last_error: 0,
        });
    }
    slots
}

/// Resolve a `WM_HOTKEY` wParam to its slot. Shared by the shell loop and the
/// `--hotkey-probe` dispatch check so the routing rule lives in one place.
pub(crate) fn resolve_hotkey(slots: &[Slot], id: i32) -> Option<&Slot> {
    slots.iter().find(|s| s.id == id)
}

/// Spec 04 §1.3: bit0=Alt, bit1=Ctrl, bit2=Shift, bit3=Win.
fn mods_to_win32(ctrl: u32) -> u32 {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN,
    };
    let mut m = 0u32;
    if ctrl & 1 != 0 {
        m |= MOD_ALT;
    }
    if ctrl & 2 != 0 {
        m |= MOD_CONTROL;
    }
    if ctrl & 4 != 0 {
        m |= MOD_SHIFT;
    }
    if ctrl & 8 != 0 {
        m |= MOD_WIN;
    }
    m
}

/// Slot → capture-mode mapping (spec 04 §1.4, verified against fsc.db).
///
/// | slot | mode id | action |
/// |------|---------|--------|
/// | 1    | 1  (`MODE_ACTIVE_WINDOW`)    | capture active window |
/// | 2    | 2  (`MODE_WINDOW_OBJECT`)    | window / object picker overlay |
/// | 3    | 3  (`MODE_RECTANGLE`)        | rectangular region overlay |
/// | 4    | 4  (`MODE_FREEHAND`)         | freehand region overlay |
/// | 5    | 5  (`MODE_FULL_SCREEN`)      | full virtual screen capture |
/// | 6    | 6  (`MODE_SCROLLING`)        | scrolling-window stitch overlay |
/// | 7    | 7  (`MODE_MAGNIFIER`)        | screen magnifier toggle |
/// | 8    | 8  (`MODE_PICKER`)           | screen color picker |
/// | 9    | 9  (`MODE_RULER`)            | screen ruler |
/// | 10   | 10 (`MODE_FIXED_REGION`)     | fixed-size region overlay |
/// | 11   | 11 (`MODE_REPEAT`)           | repeat last capture |
/// | 12   | 12 (`MODE_PASTE_CLIPBOARD`)  | import from clipboard |
/// | 13   | 13 (`MODE_CROSSHAIR`)        | screen crosshair |
/// | 14   | 14 (`MODE_SETTINGS`)         | settings dialog |
/// | 15   | 15 (`MODE_FOCUS`)            | screen focus |
pub(super) fn mode_for_slot(slot: usize) -> i32 {
    match slot {
        1 => MODE_ACTIVE_WINDOW,
        2 => MODE_WINDOW_OBJECT,
        3 => MODE_RECTANGLE,
        4 => MODE_FREEHAND,
        5 => MODE_FULL_SCREEN,
        6 => MODE_SCROLLING,
        7 => MODE_MAGNIFIER,
        8 => MODE_PICKER,
        9 => MODE_RULER,
        10 => MODE_FIXED_REGION,
        11 => MODE_REPEAT,
        12 => MODE_PASTE_CLIPBOARD,
        13 => MODE_CROSSHAIR,
        14 => MODE_SETTINGS,
        15 => MODE_FOCUS,
        _ => 0,
    }
}

/// Human-readable label for a Win32 `MOD_*` modifier bitmask.
fn mods_label(mods: u32) -> String {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN,
    };
    let mut parts: Vec<&str> = Vec::new();
    if mods & MOD_CONTROL != 0 {
        parts.push("Ctrl");
    }
    if mods & MOD_ALT != 0 {
        parts.push("Alt");
    }
    if mods & MOD_SHIFT != 0 {
        parts.push("Shift");
    }
    if mods & MOD_WIN != 0 {
        parts.push("Win");
    }
    if parts.is_empty() {
        crate::i18n::t("combo.no_modifiers").to_string()
    } else {
        parts.join("+")
    }
}

/// Human-readable label for a virtual-key code.
pub(super) fn vk_label(vk: u32) -> String {
    match vk {
        0 => crate::i18n::t("combo.vk_unassigned").to_string(),
        0x08 => "Backspace".to_string(),
        0x09 => "Tab".to_string(),
        0x0D => "Enter".to_string(),
        0x10 => "Shift".to_string(),
        0x11 => "Ctrl".to_string(),
        0x12 => "Alt".to_string(),
        0x1B => "Esc".to_string(),
        0x20 => "Space".to_string(),
        0x2C => "PrintScreen".to_string(),
        0x2D => "Insert".to_string(),
        0x2E => "Delete".to_string(),
        0xBC => crate::i18n::t("combo.vk_comma").to_string(),
        v if (0x30..=0x39).contains(&v) || (0x41..=0x5A).contains(&v) => {
            ((v as u8) as char).to_string()
        }
        v if (0x70..=0x7B).contains(&v) => format!("F{}", v - 0x6F),
        v => format!("VK_{v:#04X}"),
    }
}

/// Full combo label, e.g. `Alt+Shift+A` / `Ctrl+Alt+Shift+A`.
pub(crate) fn combo_label(mods: u32, vk: u32) -> String {
    format!("{}+{}", mods_label(mods), vk_label(vk))
}

/// i18n key for a capture mode's display name.
pub(super) fn mode_key(mode: i32) -> &'static str {
    match mode {
        MODE_ACTIVE_WINDOW => "mode.active_window",
        MODE_WINDOW_OBJECT => "mode.window_object",
        MODE_RECTANGLE => "mode.rectangle",
        MODE_FREEHAND => "mode.freehand",
        MODE_FULL_SCREEN => "mode.full_screen",
        MODE_SCROLLING => "mode.scrolling",
        MODE_MAGNIFIER => "mode.magnifier",
        MODE_PICKER => "mode.picker",
        MODE_RULER => "mode.ruler",
        MODE_FIXED_REGION => "mode.fixed_region",
        MODE_REPEAT => "mode.repeat",
        MODE_PASTE_CLIPBOARD => "mode.paste_clipboard",
        MODE_CROSSHAIR => "mode.crosshair",
        MODE_SETTINGS => "mode.settings",
        MODE_FOCUS => "mode.focus",
        _ => "mode.unknown",
    }
}

/// Short human name for a capture mode, used in prompts and messages.
pub(super) fn mode_label(mode: i32) -> &'static str {
    crate::i18n::t(mode_key(mode))
}

/// Startup readiness marker matched by the e2e harnesses on stderr
/// (issue #9, NIT-4): every `e2e-*.ps1` startup loop greps `skeleton
/// running` out of the stderr log, so the marker stays on the stderr
/// channel. The format lives in one place so the harness regex and the
/// trace line cannot drift apart.
pub(super) fn readiness_marker(slots: usize) -> String {
    format!("skeleton running, {slots} hotkey slot(s):")
}

/// i18n key for the suggested alternative combo of a mode.
fn suggest_key(mode: i32) -> &'static str {
    match mode {
        MODE_WINDOW_OBJECT => "hk.suggest.window_object",
        MODE_SCROLLING => "hk.suggest.scrolling",
        MODE_RECTANGLE => "hk.suggest.rectangle",
        MODE_MAGNIFIER => "hk.suggest.magnifier",
        MODE_ACTIVE_WINDOW => "hk.suggest.active_window",
        MODE_FULL_SCREEN => "hk.suggest.full_screen",
        _ => "hk.suggest.fallback",
    }
}

/// Suggested alternative combos when a mode's hotkey is occupied.
fn suggested_alternatives(mode: i32) -> &'static str {
    crate::i18n::t(suggest_key(mode))
}

/// Build the conflict report for the slots whose `RegisterHotKey` failed.
///
/// Pure function: lists each occupied combo, its mode, the OS error code
/// and a suggested alternative. Kept free of Win32 calls so it can be
/// unit-tested without a desktop.
pub(super) fn build_conflict_report(failed: &[Slot]) -> String {
    let mut out = String::from(crate::i18n::t("hk.conflict_header"));
    for s in failed {
        let entry = crate::i18n::t("hk.conflict_entry")
            .replace("{id}", &s.id.to_string())
            .replace("{combo}", &combo_label(s.mods, s.vk))
            .replace("{mode}", mode_label(s.mode))
            .replace("{suggest}", suggested_alternatives(s.mode));
        out.push_str(&entry);
        if s.last_error != 0 {
            out.push_str(
                &crate::i18n::t("hk.conflict_error_code")
                    .replace("{code}", &s.last_error.to_string()),
            );
        }
    }
    out.push_str(crate::i18n::t("hk.conflict_footer"));
    out
}

/// Live OS `RegisterHotKey` status for one of the 15 hotkey slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HotkeyRegStatus {
    #[default]
    Unassigned,
    Registered,
    Failed(u32),
}

pub(super) static HOTKEY_SLOTS: Mutex<Vec<Slot>> = Mutex::new(Vec::new());

/// Pure projection from registered/attempted `Slot` entries into a 15-slot
/// status array (index `0..15` corresponds to slot `1..=15`).
pub(super) fn slot_statuses_from_slots(slots: &[Slot]) -> [HotkeyRegStatus; 15] {
    let mut statuses = [HotkeyRegStatus::Unassigned; 15];
    for s in slots {
        if (1..=15).contains(&s.id) {
            let idx = (s.id - 1) as usize;
            statuses[idx] = if s.registered {
                HotkeyRegStatus::Registered
            } else {
                HotkeyRegStatus::Failed(s.last_error)
            };
        }
    }
    statuses
}

/// Read-only snapshot of live OS hotkey registration status for all 15 slots.
pub(crate) fn hotkey_status_snapshot() -> [HotkeyRegStatus; 15] {
    match HOTKEY_SLOTS.lock() {
        Ok(guard) => slot_statuses_from_slots(&guard),
        Err(_) => [HotkeyRegStatus::Unassigned; 15],
    }
}

pub(super) fn register_hotkey_slots(hwnd: HWND, settings: &ProgramSettings) -> Vec<Slot> {
    let mut slots = decode_slots(settings);
    if hwnd.is_null() {
        return slots;
    }
    for s in slots.iter_mut() {
        let ok = unsafe {
            windows_sys::Win32::UI::Input::KeyboardAndMouse::RegisterHotKey(
                hwnd, s.id, s.mods, s.vk,
            )
        };
        s.registered = ok != 0;
        s.last_error = if ok == 0 {
            unsafe { GetLastError() }
        } else {
            0
        };
    }
    slots
}

pub(super) fn reload_hotkeys(hwnd: HWND, settings: &ProgramSettings) -> Vec<Slot> {
    if hwnd.is_null() {
        return Vec::new();
    }
    if let Ok(prev) = HOTKEY_SLOTS.lock() {
        for s in prev.iter() {
            if s.registered {
                unsafe {
                    windows_sys::Win32::UI::Input::KeyboardAndMouse::UnregisterHotKey(hwnd, s.id);
                }
            }
        }
    }
    let slots = register_hotkey_slots(hwnd, settings);
    let failed: Vec<Slot> = slots.iter().filter(|s| !s.registered).cloned().collect();
    if !failed.is_empty() {
        eprintln!("{}", build_conflict_report(&failed));
    }
    if let Ok(mut guard) = HOTKEY_SLOTS.lock() {
        *guard = slots;
    }
    failed
}
