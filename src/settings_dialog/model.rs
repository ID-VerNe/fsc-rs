use crate::config::{IconSize, ProgramSettings, SingleKeyShortcutMode};

/// Destination codes matching `fsc.db` `CaptureDestination` (spec 04 §4.1).
pub const DESTINATIONS: &[(i8, &str)] = &[
    (0, "To Editor"),
    (1, "To Clipboard"),
    (2, "To File (Save As)"),
    (3, "To File (Auto Save)"),
    (4, "To Printer"),
    (9, "To Draw"),
];

/// Output image formats matching `AutoOutputFormat` in `fsc.db`
/// (`0=BMP, 1=GIF, 2=JPEG, 4=PNG, 5=TIFF`, see `shell::auto_save_extension`).
pub const FORMATS: &[(i8, &str)] = &[(4, "PNG"), (2, "JPEG"), (0, "BMP"), (1, "GIF"), (5, "TIFF")];

/// Languages matching `LanguageNo` (`0=System`, `1=English`, `2=中文`).
pub const LANGUAGES: &[(i8, &str)] = &[
    (0, "System Default"),
    (1, "English"),
    (2, "中文 (Simplified)"),
];

/// Names of the 15 hotkey slots (spec 04 §1.4).
pub const HOTKEY_SLOT_NAMES: [&str; 15] = [
    "1. Active Window",
    "2. Window / Object",
    "3. Rectangular Region",
    "4. Freehand Region",
    "5. Full Screen",
    "6. Scrolling Window",
    "7. Screen Magnifier",
    "8. Screen Color Picker",
    "9. Screen Ruler",
    "10. Fixed-Size Region",
    "11. Repeat Last Capture",
    "12. Paste from Clipboard",
    "13. Screen Crosshair",
    "14. Settings",
    "15. Screen Focus",
];

/// Selectable virtual keys in the hotkey editor dropdown.
pub const VK_CHOICES: &[(u8, &str)] = &[
    (0x00, "(None)"),
    (0x2C, "PrintScreen"),
    (0x41, "A"),
    (0x42, "B"),
    (0x43, "C"),
    (0x44, "D"),
    (0x45, "E"),
    (0x46, "F"),
    (0x47, "G"),
    (0x48, "H"),
    (0x49, "I"),
    (0x4A, "J"),
    (0x4B, "K"),
    (0x4C, "L"),
    (0x4D, "M"),
    (0x4E, "N"),
    (0x4F, "O"),
    (0x50, "P"),
    (0x51, "Q"),
    (0x52, "R"),
    (0x53, "S"),
    (0x54, "T"),
    (0x55, "U"),
    (0x56, "V"),
    (0x57, "W"),
    (0x58, "X"),
    (0x59, "Y"),
    (0x5A, "Z"),
    (0x30, "0"),
    (0x31, "1"),
    (0x32, "2"),
    (0x33, "3"),
    (0x34, "4"),
    (0x35, "5"),
    (0x36, "6"),
    (0x37, "7"),
    (0x38, "8"),
    (0x39, "9"),
    (0x70, "F1"),
    (0x71, "F2"),
    (0x72, "F3"),
    (0x73, "F4"),
    (0x74, "F5"),
    (0x75, "F6"),
    (0x76, "F7"),
    (0x77, "F8"),
    (0x78, "F9"),
    (0x79, "F10"),
    (0x7A, "F11"),
    (0x7B, "F12"),
    (0x2D, "Insert"),
    (0x2E, "Delete"),
    (0x24, "Home"),
    (0x23, "End"),
    (0x21, "PageUp"),
    (0x22, "PageDown"),
];

/// Pure, Win32-independent state model for the Settings Dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsDialogState {
    pub delay_seconds: i8,
    pub include_cursor: bool,
    pub auto_copy_to_clipboard: bool,
    pub preview_in_editor: bool,
    pub minimize_at_start_up: bool,
    pub start_to_tray: bool,
    pub destination: i8,
    pub auto_save_dir: String,
    pub filename_template: String,
    pub output_format: i8,
    pub language_no: i8,
    pub icon_size: IconSize,
    pub single_key_shortcuts: SingleKeyShortcutMode,
    /// `(ctrl_mask, vk_code)` for hotkey slots 1..=15.
    /// `ctrl_mask` bits: 1=Alt, 2=Ctrl, 4=Shift, 8=Win.
    pub hotkeys: [(u8, u8); 15],
}

impl SettingsDialogState {
    pub fn from_settings(s: &ProgramSettings) -> Self {
        let mut hotkeys = [(0u8, 0u8); 15];
        for (i, slot) in hotkeys.iter_mut().enumerate() {
            *slot = read_hotkey_slot(s, i + 1);
        }
        let lang = match s.language_no {
            Some(1) => 1,
            Some(2 | 3) => 2,
            _ => 0,
        };
        let fmt = s
            .auto_output_format
            .filter(|v| FORMATS.iter().any(|&(code, _)| code == *v))
            .or_else(|| {
                s.new_image_save_format.as_deref().map(|name| {
                    match name
                        .trim()
                        .trim_start_matches('.')
                        .to_ascii_uppercase()
                        .as_str()
                    {
                        "BMP" => 0,
                        "GIF" => 1,
                        "JPG" | "JPEG" => 2,
                        "TIF" | "TIFF" => 5,
                        _ => 4,
                    }
                })
            })
            .unwrap_or(4);

        Self {
            delay_seconds: s.delay_before_capture.unwrap_or(0).clamp(0, 30),
            include_cursor: s.display_mouse_cursor.unwrap_or(false),
            auto_copy_to_clipboard: s.auto_copy_to_clipboard.unwrap_or(false),
            preview_in_editor: s.preview_in_editor.unwrap_or(true),
            minimize_at_start_up: s.minimize_at_start_up.unwrap_or(false),
            start_to_tray: s.start_to_tray.unwrap_or(false),
            destination: s.capture_destination.unwrap_or(0),
            auto_save_dir: s.last_save_as_path_w.clone().unwrap_or_default(),
            filename_template: s
                .filename_template_w
                .clone()
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "$Y-$M-$D_$H$N$S".to_string()),
            output_format: fmt,
            language_no: lang,
            icon_size: s.icon_size(),
            single_key_shortcuts: s.single_key_shortcut_mode(),
            hotkeys,
        }
    }

    pub fn apply_to(&self, s: &mut ProgramSettings) {
        s.delay_before_capture = Some(self.delay_seconds.clamp(0, 30));
        s.display_mouse_cursor = Some(self.include_cursor);
        s.auto_copy_to_clipboard = Some(self.auto_copy_to_clipboard);
        s.preview_in_editor = Some(self.preview_in_editor);
        s.minimize_at_start_up = Some(self.minimize_at_start_up);
        s.start_to_tray = Some(self.start_to_tray);
        s.capture_destination = Some(self.destination);
        s.last_save_as_path_w = Some(self.auto_save_dir.clone());
        s.filename_template_w = Some(self.filename_template.clone());
        let fmt_code = if FORMATS.iter().any(|&(code, _)| code == self.output_format) {
            self.output_format
        } else {
            4
        };
        s.auto_output_format = Some(fmt_code);
        s.new_image_save_format = Some(format_name(fmt_code).to_string());
        s.language_no = Some(self.language_no);
        s.icon_size = Some(self.icon_size.as_i8());
        s.single_key_shortcut_mode = Some(self.single_key_shortcuts.as_i8());
        for (i, &(mods, vk)) in self.hotkeys.iter().enumerate() {
            write_hotkey_slot(s, i + 1, mods, vk);
        }
    }
}

pub fn destination_index(dest: i8) -> usize {
    DESTINATIONS
        .iter()
        .position(|&(code, _)| code == dest)
        .unwrap_or(0)
}

pub fn destination_from_index(idx: usize) -> i8 {
    DESTINATIONS.get(idx).map(|&(code, _)| code).unwrap_or(0)
}

pub fn format_index(fmt: i8) -> usize {
    FORMATS
        .iter()
        .position(|&(code, _)| code == fmt)
        .unwrap_or(0)
}

pub fn format_from_index(idx: usize) -> i8 {
    FORMATS.get(idx).map(|&(code, _)| code).unwrap_or(4)
}

pub fn format_name(fmt: i8) -> &'static str {
    FORMATS
        .iter()
        .find(|&&(code, _)| code == fmt)
        .map(|&(_, name)| name)
        .unwrap_or("PNG")
}

pub fn language_index(lang_no: i8) -> usize {
    LANGUAGES
        .iter()
        .position(|&(code, _)| code == lang_no)
        .unwrap_or(0)
}

pub fn language_from_index(idx: usize) -> i8 {
    LANGUAGES.get(idx).map(|&(code, _)| code).unwrap_or(0)
}

pub fn vk_label(vk: u8) -> String {
    if let Some(&(_, name)) = VK_CHOICES.iter().find(|&&(code, _)| code == vk) {
        return name.to_string();
    }
    if vk == 0 {
        "(None)".to_string()
    } else {
        format!("VK_0x{:02X}", vk)
    }
}

pub fn format_hotkey(ctrl_mask: u8, vk: u8) -> String {
    if vk == 0 {
        return "(None)".to_string();
    }
    let mut parts = Vec::new();
    if ctrl_mask & 2 != 0 {
        parts.push("Ctrl".to_string());
    }
    if ctrl_mask & 1 != 0 {
        parts.push("Alt".to_string());
    }
    if ctrl_mask & 4 != 0 {
        parts.push("Shift".to_string());
    }
    if ctrl_mask & 8 != 0 {
        parts.push("Win".to_string());
    }
    parts.push(vk_label(vk));
    parts.join("+")
}

fn read_hotkey_slot(s: &ProgramSettings, slot: usize) -> (u8, u8) {
    let (c, k) = match slot {
        1 => (s.hotkey_ctrl1, s.hotkey_code1),
        2 => (s.hotkey_ctrl2, s.hotkey_code2),
        3 => (s.hotkey_ctrl3, s.hotkey_code3),
        4 => (s.hotkey_ctrl4, s.hotkey_code4),
        5 => (s.hotkey_ctrl5, s.hotkey_code5),
        6 => (s.hotkey_ctrl6, s.hotkey_code6),
        7 => (s.hotkey_ctrl7, s.hotkey_code7),
        8 => (s.hotkey_ctrl8, s.hotkey_code8),
        9 => (s.hotkey_ctrl9, s.hotkey_code9),
        10 => (s.hotkey_ctrl10, s.hotkey_code10),
        11 => (s.hotkey_ctrl11, s.hotkey_code11),
        12 => (s.hotkey_ctrl12, s.hotkey_code12),
        13 => (s.hotkey_ctrl13, s.hotkey_code13),
        14 => (s.hotkey_ctrl14, s.hotkey_code14),
        15 => (s.hotkey_ctrl15, s.hotkey_code15),
        _ => (None, None),
    };
    (c.unwrap_or(0) as u8, k.unwrap_or(0) as u8)
}

fn write_hotkey_slot(s: &mut ProgramSettings, slot: usize, ctrl: u8, vk: u8) {
    let c = Some(ctrl as i8);
    let k = Some(vk as i8);
    match slot {
        1 => {
            s.hotkey_ctrl1 = c;
            s.hotkey_code1 = k;
        }
        2 => {
            s.hotkey_ctrl2 = c;
            s.hotkey_code2 = k;
        }
        3 => {
            s.hotkey_ctrl3 = c;
            s.hotkey_code3 = k;
        }
        4 => {
            s.hotkey_ctrl4 = c;
            s.hotkey_code4 = k;
        }
        5 => {
            s.hotkey_ctrl5 = c;
            s.hotkey_code5 = k;
        }
        6 => {
            s.hotkey_ctrl6 = c;
            s.hotkey_code6 = k;
        }
        7 => {
            s.hotkey_ctrl7 = c;
            s.hotkey_code7 = k;
        }
        8 => {
            s.hotkey_ctrl8 = c;
            s.hotkey_code8 = k;
        }
        9 => {
            s.hotkey_ctrl9 = c;
            s.hotkey_code9 = k;
        }
        10 => {
            s.hotkey_ctrl10 = c;
            s.hotkey_code10 = k;
        }
        11 => {
            s.hotkey_ctrl11 = c;
            s.hotkey_code11 = k;
        }
        12 => {
            s.hotkey_ctrl12 = c;
            s.hotkey_code12 = k;
        }
        13 => {
            s.hotkey_ctrl13 = c;
            s.hotkey_code13 = k;
        }
        14 => {
            s.hotkey_ctrl14 = c;
            s.hotkey_code14 = k;
        }
        15 => {
            s.hotkey_ctrl15 = c;
            s.hotkey_code15 = k;
        }
        _ => {}
    }
}
