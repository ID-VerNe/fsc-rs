//! Minimal i18n layer (issue #13).
//!
//! Two static `key → string` tables (`zh-CN`, `en-US`) and a process-wide
//! current language resolved from the persisted `LanguageNo` setting or the
//! OS UI language. There is deliberately no third language, no runtime
//! resource parsing and no new heavy dependency: lookup is a linear scan
//! over a few hundred entries, which is negligible against every UI path.
//!
//! All user-facing strings must go through [`t`] / [`tr`]. Internal trace
//! and log output stays English by design (see PR exception list).

use std::sync::atomic::{AtomicI8, Ordering};

/// Encode a Rust `&str` (UTF-8) into a NUL-terminated UTF-16 `Vec<u16>` for
/// W-series Win32 entry points (`AppendMenuW`, `TextOutW`, `MessageBoxW`,
/// `CreateWindowExW`, …). The returned `Vec` must be kept alive for the
/// duration of the FFI call; the trailing `0` satisfies the API's NUL
/// requirement without an explicit `format!("…\0")` on the bytes side.
pub fn wide_nul(s: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Supported UI languages. Persisted as the existing `LanguageNo` Int8 key
/// (issue #13 reuses the field; it was parsed and written but never consumed).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    ZhCn,
    EnUs,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::ZhCn, Lang::EnUs];

    /// Decode from the persisted Int8. Encoding follows the original product
    /// (decompiled `TMainPanel.LanguageMenuPopup`, symbol `0x787d88`: code 2
    /// loads `Languages\FSC02.fslang` = 简体, code 3 loads `FSC03.fslang` =
    /// 繁体; the English item is checked for values `<2`). A live `fsc.db`
    /// was inspected and carries `LanguageNo=2` (Simplified).
    ///
    /// | value | original meaning | decoded here |
    /// |---|---|---|
    /// | 0 | follow system | `None` → system detection |
    /// | 1 | English | [`Lang::EnUs`] |
    /// | 2 | Simplified Chinese | [`Lang::ZhCn`] |
    /// | 3 | Traditional Chinese | folded into [`Lang::ZhCn`] this round (no zh-TW table yet; see PR residual list) |
    ///
    /// Unknown values return `None` so the caller falls back to
    /// auto-detection instead of materialising garbage.
    pub fn from_i8(v: i8) -> Option<Self> {
        Some(match v {
            1 => Self::EnUs,
            2 | 3 => Self::ZhCn,
            _ => return None,
        })
    }

    pub const fn as_i8(self) -> i8 {
        match self {
            Self::EnUs => 1,
            Self::ZhCn => 2,
        }
    }

    /// Visible name in the language picker itself (kept in the target
    /// language so each option identifies itself).
    pub fn label(self) -> &'static str {
        match self {
            Self::ZhCn => "中文",
            Self::EnUs => "English",
        }
    }
}

/// Process-wide current language. `0` means "not resolved yet"; reading an
/// unresolved slot defaults to [`Lang::ZhCn`] (Chinese-first product).
static CURRENT: AtomicI8 = AtomicI8::new(0);

/// Store the resolved language for the running process.
pub fn set_current(lang: Lang) {
    CURRENT.store(lang.as_i8(), Ordering::Relaxed);
}

/// Current process language.
pub fn current() -> Lang {
    match Lang::from_i8(CURRENT.load(Ordering::Relaxed)) {
        Some(l) => l,
        None => Lang::ZhCn,
    }
}

fn lookup(table: &'static [(&'static str, &'static str)], key: &str) -> Option<&'static str> {
    table
        .iter()
        .find_map(|(k, v)| if *k == key { Some(*v) } else { None })
}

/// Translate `key` for an explicit language. Falls back to the English
/// table, and finally to an empty string (defence-in-depth only; the tests
/// below pin that every registered key resolves in both tables).
pub fn tr(lang: Lang, key: &str) -> &'static str {
    let en = lookup(EN, key);
    let zh = lookup(ZH, key);
    match lang {
        Lang::ZhCn => zh.or(en),
        Lang::EnUs => en.or(zh),
    }
    .unwrap_or("")
}

/// Translate `key` for the current process language.
pub fn t(key: &str) -> &'static str {
    tr(current(), key)
}

/// Pure branch over an LCID: primary language `0x04` is any Chinese variant
/// (zh-CN/zh-TW/…), everything else falls back to English.
pub fn lang_from_lcid(lcid: u16) -> Lang {
    let primary = lcid & 0x03FF;
    if primary == 0x04 {
        Lang::ZhCn
    } else {
        Lang::EnUs
    }
}

/// Read the OS default UI language (Win32 `GetUserDefaultUILanguage`).
fn detect_system() -> Lang {
    // Declared locally: windows-sys 0.101 does not expose this entry in the
    // enabled feature set. The symbol lives in kernel32 and never fails.
    extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    let lcid = unsafe { GetUserDefaultUILanguage() };
    lang_from_lcid(lcid)
}

/// Resolve the effective language: an explicit persisted choice wins; absent
/// or invalid values follow the system UI language.
pub fn resolve(language_no: Option<i8>) -> Lang {
    match language_no.and_then(Lang::from_i8) {
        Some(lang) => lang,
        None => detect_system(),
    }
}

/// Injectable variant of [`resolve`] for tests that must not touch Win32.
#[cfg(test)]
pub fn resolve_with(preferred: Option<i8>, system: Lang) -> Lang {
    match preferred.and_then(Lang::from_i8) {
        Some(lang) => lang,
        None => system,
    }
}

/// English (`en-US`) resource table.
pub const EN: &[(&str, &str)] = &[
    // --- Main panel 23 commands (shared with the tray) ---
    ("cmd.open_file", "Open File in Editor"),
    ("cmd.active_window", "Capture Active Window"),
    ("cmd.window_object", "Capture Window / Object"),
    ("cmd.rectangle_region", "Capture Rectangular Region"),
    ("cmd.freehand_region", "Capture Freehand Region"),
    ("cmd.full_screen", "Capture Full Screen"),
    ("cmd.scrolling_window", "Capture Scrolling Window"),
    ("cmd.fixed_region", "Capture Fixed-Size Region"),
    ("cmd.interval_capture", "Auto Screen Capture"),
    ("cmd.recorder", "Screen Recorder"),
    ("cmd.screen_focus", "Screen Focus"),
    ("cmd.magnifier", "Screen Magnifier"),
    ("cmd.color_picker", "Screen Color Picker"),
    ("cmd.crosshair", "Screen Crosshair"),
    ("cmd.ruler", "Screen Ruler"),
    ("cmd.repeat_last", "Repeat Last Capture"),
    ("cmd.acquire_scanner", "Acquire Images from Scanner"),
    ("cmd.to_pdf", "Convert Images into a Single PDF File"),
    ("cmd.join_images", "Combine Images into a Single Image File"),
    ("cmd.delay_before", "Delay before Capture"),
    ("cmd.output", "Output"),
    ("cmd.settings", "Settings"),
    ("cmd.exit", "Exit"),
    // --- Tray menu ---
    ("tray.minimize", "Minimize"),
    ("tray.options", "Options"),
    ("tray.dest_caption", "Destination:"),
    ("tray.delay_auto_reset", "Auto-Reset to 0"),
    ("tray.include_pointer", "Include Mouse Pointer"),
    ("tray.copy_clipboard", "Copy to Clipboard"),
    ("tray.auto_caption", "Auto Caption"),
    ("tray.auto_watermark", "Auto Edge/Watermark"),
    ("tray.preview_editor", "Preview in Editor"),
    ("tray.icon_size", "Icon Size"),
    ("tray.icon_small", "Small (16)"),
    ("tray.icon_medium", "Medium (20)"),
    ("tray.icon_large", "Large (24)"),
    ("tray.icon_xl", "XL (32)"),
    ("tray.open_file_new", "New"),
    ("tray.open_file_open", "Open"),
    ("tray.open_file_clipboard", "Import from Clipboard"),
    ("tray.open_last_location", "Open Last File Location"),
    ("tray.reset_position", "Reset Capture Panel Position"),
    ("tray.upper_right", "Upper Right"),
    ("tray.lower_right", "Lower Right"),
    ("tray.language", "Language"),
    ("tray.dest.0", "To Editor"),
    ("tray.dest.1", "To Draw (Skip Editor)"),
    ("tray.dest.2", "To Clipboard"),
    ("tray.dest.3", "To File"),
    ("tray.dest.4", "To File (Auto Save)"),
    ("tray.dest.5", "To Printer"),
    ("tray.dest.6", "To Email"),
    ("tray.dest.7", "To OneNote"),
    ("tray.dest.8", "To Word"),
    ("tray.dest.9", "To Excel"),
    ("tray.dest.10", "To PowerPoint"),
    ("tray.dest.11", "To Web (FTP)"),
    ("tray.delay.0", "No Delay"),
    ("tray.delay.1", "—"),
    ("tray.delay.2", "1 second"),
    ("tray.delay.3", "2 seconds"),
    ("tray.delay.4", "3 seconds"),
    ("tray.delay.5", "4 seconds"),
    ("tray.delay.6", "5 seconds"),
    ("tray.delay.7", "6 seconds"),
    ("tray.delay.8", "7 seconds"),
    ("tray.delay.9", "8 seconds"),
    ("tray.delay.10", "9 seconds"),
    // --- Preview toolbar ---
    ("tb.save", "Save"),
    ("tb.print", "Print"),
    ("tb.draw", "Draw"),
    ("tb.copy", "Copy"),
    ("tb.cut", "Cut"),
    ("tb.paste", "Paste"),
    ("tb.close", "Close"),
    ("tb.crop", "Crop"),
    ("tb.del", "Del"),
    ("tb.sel", "Sel"),
    ("tb.all", "All"),
    ("tb.fit", "Fit"),
    ("tb.actual", "1:1"),
    ("tb.width", "Width"),
    // --- Preview context menu ---
    ("menu.open", "Open..."),
    ("menu.save_as", "Save As..."),
    ("menu.save_all", "Save All"),
    ("menu.print", "Print..."),
    ("menu.delete", "Delete"),
    ("menu.draw_text", "Draw Text, Line ..."),
    ("menu.actual_size", "Actual Size"),
    ("menu.fit_window", "Fit to Window"),
    ("menu.fit_width", "Fit Width"),
    ("menu.close_tab", "Close This Tab"),
    ("menu.close_other", "Close Other Tabs"),
    ("menu.close_all", "Close All Tabs"),
    ("menu.new_tab", "New Tab..."),
    ("menu.next_tab", "Next Tab"),
    ("menu.prev_tab", "Previous Tab"),
    // --- Preview selection modes ---
    ("sel.pan", "Pan"),
    ("sel.rect", "Rectangle"),
    ("sel.oval", "Oval"),
    ("sel.freehand", "Freehand"),
    ("sel.freehand2", "Freehand 2"),
    ("sel.roundrect", "Rounded Rectangle"),
    // --- Preview status / tabs ---
    ("prev.status_draw", "Draw"),
    ("prev.status_save", "Save"),
    ("prev.status_close", "Close"),
    ("prev.tab_image", "Image"),
    ("prev.no_image", "No image loaded."),
    ("prev.tab_capture", "Capture {n}"),
    ("prev.tab_unnamed", "Tab {n}"),
    ("prev.tab_clipboard", "Clipboard {n}"),
    ("prev.sel_menu", "Selection: {name}"),
    // --- Error messages ---
    ("err.open_file", "Could not open"),
    ("err.open_image", "Could not open the image:\n"),
    ("err.clipboard_empty", "There is no image on the clipboard."),
    ("err.clipboard_format", "The clipboard image format is not supported."),
    ("err.copy_failed", "Could not copy the selection to the clipboard."),
    ("err.no_print_app", "No application is registered to print images."),
    ("err.save", "Could not save the image."),
    // --- Draw OK / Cancel and action column ---
    ("draw.ok", "OK"),
    ("draw.cancel", "Cancel"),
    ("draw.ok_tip", "Apply and close  [Ctrl+S]"),
    ("draw.cancel_tip", "Close without applying  [Esc]"),
    ("draw.col_image", "Image"),
    ("draw.col_objects", "Objects"),
    ("draw.col_selection", "Selection"),
    ("draw.col_insert", "Insert"),
    ("draw.emoji_btn", "Emoji…"),
    ("draw.cursor_btn", "Cursor…"),
    ("draw.emoji_tip", "Place an emoji on the canvas"),
    ("draw.cursor_tip", "Place a mouse pointer on the canvas"),
    ("draw.dimensions", "{w} x {h} px"),
    ("draw.object_count", "{n} object(s)"),
    ("draw.pick_emoji", "Pick emoji…"),
    ("draw.pick_cursor", "Pick cursor…"),
    (
        "draw.ready_hint",
        "This tool allows you to add annotation objects such as Text, Lines, Rectangles, Ovals and Highlights to the image.",
    ),
    // --- Option field captions ---
    ("fld.color", "Color"),
    ("fld.opacity", "Opacity"),
    ("fld.shape", "Shape"),
    ("fld.border", "Border"),
    ("fld.width", "Width"),
    ("fld.shadow", "Shadow"),
    ("fld.dash", "Dash"),
    ("fld.end", "End"),
    ("fld.fill", "Fill"),
    ("fld.outline", "Outline"),
    ("fld.size", "Size"),
    ("fld.font", "Font"),
    ("fld.align", "Align"),
    ("fld.round", "Round"),
    ("fld.spacing", "Spacing"),
    ("fld.letter", "Letter"),
    ("fld.value", "Value"),
    ("fld.bg", "BG"),
    ("fld.trans", "Trans"),
    ("fld.tolerance", "Tolerance"),
    ("fld.zoom", "Zoom"),
    ("fld.lens", "Lens"),
    ("fld.spot", "Spot"),
    ("fld.style", "Style"),
    ("fld.strength", "Strength"),
    ("fld.glyph", "Glyph"),
    ("fld.rgb", "RGB"),
    ("fld.hex", "Hex"),
    ("fld.more", "More"),
    ("opt.gray", "Gray"),
    ("opt.smooth", "Smooth"),
    ("opt.pixelated", "Pixelated"),
    ("shape.square", "Square"),
    ("btn.spot_light", "Spot Light"),
    ("btn.clear", "Clear"),
    ("btn.flatten", "Flatten"),
    ("bracket.both", "Both"),
    ("bracket.left", "Left"),
    ("bracket.right", "Right"),
    ("bracket.top", "Top"),
    ("bracket.bottom", "Bottom"),
    ("bracket.corners", "Corners"),
    ("bracket.topbot", "Top+Bot"),
    ("bracket.frame", "Frame"),
    // --- Small option labels ---
    ("opt.on", "on"),
    ("opt.indent", "Indent"),
    ("opt.pixel", "Pixel"),
    ("opt.solid", "solid"),
    ("opt.default_font", "(default)"),
    // --- Shape / cap / dash option labels ---
    ("shape.rect", "Rect"),
    ("shape.round", "Round"),
    ("shape.oval", "Oval"),
    ("shape.flat", "Flat"),
    ("shape.free", "Free"),
    ("shape.poly", "Poly"),
    ("dash.solid", "Solid"),
    ("dash.dot", "Dot"),
    ("dash.dash", "Dash"),
    ("dash.dash_dot", "Dash dot"),
    ("dash.dash_dot_dot", "Dash dot dot"),
    ("cap.flat", "Flat"),
    ("cap.block", "Block"),
    ("cap.dot", "Dot"),
    // --- Cursor picker 19 pointer tags (DFM `CursorPopupMenu`) ---
    ("cursor.0", "Arrow"),
    ("cursor.1", "Hand"),
    ("cursor.2", "Text"),
    ("cursor.3", "Cross"),
    ("cursor.4", "Busy"),
    ("cursor.5", "WE"),
    ("cursor.6", "NS"),
    ("cursor.7", "SW"),
    ("cursor.8", "SE"),
    ("cursor.9", "All"),
    ("cursor.10", "Error"),
    ("cursor.11", "Question"),
    ("cursor.12", "Information"),
    ("cursor.13", "OK"),
    ("cursor.14", "Cancel"),
    ("cursor.15", "Tip"),
    ("cursor.16", "Smile"),
    ("cursor.17", "Left Click"),
    ("cursor.18", "Right Click"),
    // --- Rail non-tool items ---
    ("rail.insert_image", "Insert Image — place an image file on the canvas"),
    ("rail.expand_canvas", "Expand Canvas — add or remove canvas border"),
    ("rail.delete", "Delete Object  [Del]"),
    ("rail.undo", "Undo  [Ctrl+Z]"),
    ("rail.redo", "Redo  [Ctrl+Y]"),
    ("rail.zoom_in", "Zoom In  [+]"),
    ("rail.actual_size", "Actual Size  [1]"),
    ("rail.fit", "Fit image to window"),
    // --- Status messages ---
    ("status.copied", "Selection copied"),
    ("status.cut", "Selection cut"),
    ("status.pasted", "Pasted"),
    ("status.flattened", "Objects flattened"),
    ("status.saved_to", "Saved to {path}"),
    ("status.save_cancelled", "Save cancelled"),
    // --- Dialogs ---
    ("dlg.expand_canvas", "Expand Canvas"),
    ("dlg.height", "Height"),
    ("dlg.new_size", "New Canvas Size: {w} x {h}"),
    ("dlg.anchor", "Anchor"),
    ("dlg.shadow_options", "Shadow Options"),
    ("dlg.enable_shadow", "Enable shadow"),
    ("dlg.offset_x", "Offset X"),
    ("dlg.offset_y", "Y"),
    ("dlg.emoji_picker", "Emoji"),
    ("dlg.cursor_picker", "Cursor"),
    ("dlg.emoji_hint", "Click an emoji to place it at the image centre."),
    ("dlg.cursor_hint", "Click a pointer to place it at the image centre."),
    ("dlg.reset", "Reset"),
    ("dlg.anchor_tip", "Anchor {idx}"),
    // --- 27 Draw option-page titles ---
    ("page.ready", "Ready"),
    ("page.text_box", "Rectangular Text Box"),
    ("page.step", "Step 1 2 3 ..."),
    ("page.step_abc", "Step A B C ..."),
    ("page.text_oval", "Oval Text Box"),
    ("page.text_plain", "Text"),
    ("page.line", "Line"),
    ("page.pencil", "Pencil"),
    ("page.lline", "L - Line"),
    ("page.pline", "P - Arrow"),
    ("page.fancy_line", "Fancy Line"),
    ("page.rect", "Rectangle"),
    ("page.rect_fill", "Filled Rectangle"),
    ("page.oval", "Oval"),
    ("page.oval_fill", "Filled Oval"),
    ("page.polygon", "Filled Polygon"),
    ("page.image", "Image"),
    ("page.select_canvas", "Select Canvas"),
    ("page.fill", "Fill with Color"),
    ("page.eraser", "Eraser"),
    ("page.blur", "Blur"),
    ("page.highlighter", "Highlighter"),
    ("page.line_highlighter", "Line Highlighter"),
    ("page.bracket", "Bracket"),
    ("page.magnifier", "Magnifier"),
    ("page.emoji", "Emoji"),
    ("page.cursor", "Cursor"),
    // --- Rail tool short captions ---
    ("tool.short.select", "Select"),
    ("tool.short.select_image", "Select Canvas"),
    ("tool.short.text", "Text"),
    ("tool.short.text_oval_box", "Oval Text Box"),
    ("tool.short.text_rect_box", "Rectangular Text Box"),
    ("tool.short.number", "Step"),
    ("tool.short.line", "Line"),
    ("tool.short.line2", "Fancy Line"),
    ("tool.short.polyline", "Polygon Outline"),
    ("tool.short.eraser", "Eraser"),
    ("tool.short.lline", "L-Line"),
    ("tool.short.pline", "Arrow"),
    ("tool.short.rectangle1", "Rectangle"),
    ("tool.short.rectangle2", "Filled Rectangle"),
    ("tool.short.ellipse1", "Oval"),
    ("tool.short.ellipse2", "Filled Oval"),
    ("tool.short.lmarker", "Line Highlighter"),
    ("tool.short.marker", "Highlighter"),
    ("tool.short.flood_fill", "Fill with Color"),
    ("tool.short.blur", "Blur"),
    ("tool.short.bracket", "Bracket"),
    ("tool.short.magnifier", "Magnifier"),
    ("tool.short.polygon", "Filled Polygon"),
    // --- Rail tool one-line descriptions ---
    ("tool.tip.select", "Pick and move objects"),
    ("tool.tip.select_image", "Draw a canvas selection, then crop or copy it"),
    ("tool.tip.text", "Click to place free text"),
    ("tool.tip.text_oval_box", "Drag an oval box, type text inside it"),
    ("tool.tip.text_rect_box", "Drag a rectangle box, type text inside it"),
    ("tool.tip.number", "Click to stamp a step number"),
    ("tool.tip.line", "Drag a two-point arrow line"),
    ("tool.tip.line2", "Drag a line with the chosen style variant"),
    ("tool.tip.polyline", "Drag a two-point polygon outline"),
    ("tool.tip.eraser", "Drag to erase pixels"),
    ("tool.tip.lline", "Drag a two-point straight line"),
    ("tool.tip.pline", "Drag a two-point arrow line"),
    ("tool.tip.rectangle1", "Drag an outline rectangle"),
    ("tool.tip.rectangle2", "Drag a filled rectangle"),
    ("tool.tip.ellipse1", "Drag an outline ellipse"),
    ("tool.tip.ellipse2", "Drag a filled ellipse"),
    ("tool.tip.lmarker", "Drag a translucent highlighter line"),
    ("tool.tip.marker", "Drag a translucent highlighter block"),
    ("tool.tip.flood_fill", "Click to fill a connected region"),
    ("tool.tip.blur", "Drag a box to blur the pixels under it"),
    ("tool.tip.bracket", "Drag bracket arms around an area"),
    ("tool.tip.magnifier", "Magnify part of the image"),
    ("tool.tip.polygon", "Click point by point for a closed polygon"),
    ("tool.tip.unimplemented", "requires a selection"),
    // --- Shell: hotkey conflict report, mode/combo labels, capture failures ---
    ("app.title", "FastStone Capture"),
    ("mode.magnifier", "Screen Magnifier"),
    ("mode.window_object", "Window / Object"),
    ("mode.rectangle", "Rectangular Region"),
    ("mode.freehand", "Freehand Region"),
    ("mode.scrolling", "Scrolling Long Screenshot"),
    ("mode.active_window", "Active Window"),
    ("mode.full_screen", "Full Screen"),
    ("mode.picker", "Screen Color Picker"),
    ("mode.ruler", "Screen Ruler"),
    ("mode.fixed_region", "Fixed-Size Region"),
    ("mode.repeat", "Repeat Last Capture"),
    ("mode.paste_clipboard", "Import from Clipboard"),
    ("mode.crosshair", "Screen Crosshair"),
    ("mode.settings", "Settings"),
    ("mode.focus", "Screen Focus"),
    ("mode.unknown", "Unknown Mode"),
    ("combo.no_modifiers", "(no modifier)"),
    ("combo.vk_unassigned", "(unassigned)"),
    ("combo.vk_comma", "Comma"),
    ("hk.conflict_header", "These hotkeys failed to register (occupied by or conflicting with another program):\n"),
    ("hk.conflict_entry", "  · slot {id}: {combo} ({mode}) —— {suggest}\n"),
    ("hk.conflict_error_code", "    (system error code {code})\n"),
    ("hk.conflict_footer", "Change to an unused hotkey in Settings, or close the program occupying this combo."),
    ("hk.suggest.window_object", "Try Alt+Shift+W or Alt+Shift+O"),
    ("hk.suggest.scrolling", "Try Ctrl+Alt+Shift+S or Ctrl+Shift+S"),
    ("hk.suggest.rectangle", "Try Alt+R or Alt+S"),
    ("hk.suggest.magnifier", "Try Alt+M"),
    ("hk.suggest.active_window", "Try Alt+Shift+A"),
    ("hk.suggest.full_screen", "Try Alt+F"),
    ("hk.suggest.fallback", "Please choose an unused hotkey in Settings"),
    ("err.active_window_no_foreground", "Failed to capture the active window: there is no foreground window."),
    ("err.active_window_failed", "Failed to capture the active window:\n{err}"),
    ("err.capture_start_failed", "{mode} failed to start:\n{err}\n\nPlease make sure the foreground window is interactive and retry."),
    ("err.print_failed", "Could not print the image."),
    ("err.open_last_location_empty", "No saved file location is available yet."),
    ("countdown.cancel_hint", "Esc to cancel"),
];

/// Simplified Chinese (`zh-CN`) resource table.
pub const ZH: &[(&str, &str)] = &[
    ("cmd.open_file", "在编辑器中打开文件"),
    ("cmd.active_window", "捕获活动窗口"),
    ("cmd.window_object", "捕获窗口 / 对象"),
    ("cmd.rectangle_region", "捕获矩形区域"),
    ("cmd.freehand_region", "捕获手绘区域"),
    ("cmd.full_screen", "捕获全屏"),
    ("cmd.scrolling_window", "捕获滚动窗口"),
    ("cmd.fixed_region", "捕获固定尺寸区域"),
    ("cmd.interval_capture", "自动屏幕捕获"),
    ("cmd.recorder", "屏幕录制"),
    ("cmd.screen_focus", "屏幕聚焦"),
    ("cmd.magnifier", "屏幕放大镜"),
    ("cmd.color_picker", "屏幕取色器"),
    ("cmd.crosshair", "屏幕十字线"),
    ("cmd.ruler", "屏幕标尺"),
    ("cmd.repeat_last", "重复上次捕获"),
    ("cmd.acquire_scanner", "从扫描仪获取图像"),
    ("cmd.to_pdf", "将图像合并为单个 PDF 文件"),
    ("cmd.join_images", "将图像拼接为单个图像文件"),
    ("cmd.delay_before", "捕获前延迟"),
    ("cmd.output", "输出"),
    ("cmd.settings", "设置"),
    ("cmd.exit", "退出"),
    ("tray.minimize", "最小化"),
    ("tray.options", "选项"),
    ("tray.dest_caption", "目标："),
    ("tray.delay_auto_reset", "自动重置为 0"),
    ("tray.include_pointer", "包含鼠标指针"),
    ("tray.copy_clipboard", "复制到剪贴板"),
    ("tray.auto_caption", "自动标注"),
    ("tray.auto_watermark", "自动边缘 / 水印"),
    ("tray.preview_editor", "在编辑器中预览"),
    ("tray.icon_size", "图标尺寸"),
    ("tray.icon_small", "小 (16)"),
    ("tray.icon_medium", "中 (20)"),
    ("tray.icon_large", "大 (24)"),
    ("tray.icon_xl", "超大 (32)"),
    ("tray.open_file_new", "新建"),
    ("tray.open_file_open", "打开"),
    ("tray.open_file_clipboard", "从剪贴板导入"),
    ("tray.open_last_location", "打开上次文件位置"),
    ("tray.reset_position", "重置捕获面板位置"),
    ("tray.upper_right", "右上角"),
    ("tray.lower_right", "右下角"),
    ("tray.language", "语言"),
    ("tray.dest.0", "到编辑器"),
    ("tray.dest.1", "到绘制（跳过编辑器）"),
    ("tray.dest.2", "到剪贴板"),
    ("tray.dest.3", "到文件"),
    ("tray.dest.4", "到文件（自动保存）"),
    ("tray.dest.5", "到打印机"),
    ("tray.dest.6", "到电子邮件"),
    ("tray.dest.7", "到 OneNote"),
    ("tray.dest.8", "到 Word"),
    ("tray.dest.9", "到 Excel"),
    ("tray.dest.10", "到 PowerPoint"),
    ("tray.dest.11", "到网页（FTP）"),
    ("tray.delay.0", "无延迟"),
    ("tray.delay.1", "—"),
    ("tray.delay.2", "1 秒"),
    ("tray.delay.3", "2 秒"),
    ("tray.delay.4", "3 秒"),
    ("tray.delay.5", "4 秒"),
    ("tray.delay.6", "5 秒"),
    ("tray.delay.7", "6 秒"),
    ("tray.delay.8", "7 秒"),
    ("tray.delay.9", "8 秒"),
    ("tray.delay.10", "9 秒"),
    ("tb.save", "保存"),
    ("tb.print", "打印"),
    ("tb.draw", "绘制"),
    ("tb.copy", "复制"),
    ("tb.cut", "剪切"),
    ("tb.paste", "粘贴"),
    ("tb.close", "关闭"),
    ("tb.crop", "裁剪"),
    ("tb.del", "删除"),
    ("tb.sel", "选择"),
    ("tb.all", "全部"),
    ("tb.fit", "适应"),
    ("tb.actual", "1:1"),
    ("tb.width", "宽度"),
    ("menu.open", "打开…"),
    ("menu.save_as", "另存为…"),
    ("menu.save_all", "全部保存"),
    ("menu.print", "打印…"),
    ("menu.delete", "删除"),
    ("menu.draw_text", "绘制文字、线条…"),
    ("menu.actual_size", "实际大小"),
    ("menu.fit_window", "适应窗口"),
    ("menu.fit_width", "适应宽度"),
    ("menu.close_tab", "关闭当前标签页"),
    ("menu.close_other", "关闭其他标签页"),
    ("menu.close_all", "关闭全部标签页"),
    ("menu.new_tab", "新建标签页…"),
    ("menu.next_tab", "下一个标签页"),
    ("menu.prev_tab", "上一个标签页"),
    ("sel.pan", "平移"),
    ("sel.rect", "矩形"),
    ("sel.oval", "椭圆"),
    ("sel.freehand", "手绘"),
    ("sel.freehand2", "手绘 2"),
    ("sel.roundrect", "圆角矩形"),
    ("prev.status_draw", "绘制"),
    ("prev.status_save", "保存"),
    ("prev.status_close", "关闭"),
    ("prev.tab_image", "图像"),
    ("prev.no_image", "未加载图像。"),
    ("prev.tab_capture", "捕获 {n}"),
    ("prev.tab_unnamed", "标签页 {n}"),
    ("prev.tab_clipboard", "剪贴板 {n}"),
    ("prev.sel_menu", "选区：{name}"),
    ("err.open_file", "无法打开"),
    ("err.open_image", "无法打开图像：\n"),
    ("err.clipboard_empty", "剪贴板中没有图像。"),
    ("err.clipboard_format", "不支持该剪贴板图像格式。"),
    ("err.copy_failed", "无法将选区复制到剪贴板。"),
    ("err.no_print_app", "未注册可打印图像的应用程序。"),
    ("err.save", "无法保存图像。"),
    ("draw.ok", "确定"),
    ("draw.cancel", "取消"),
    ("draw.ok_tip", "应用并关闭  [Ctrl+S]"),
    ("draw.cancel_tip", "不应用并关闭  [Esc]"),
    ("draw.col_image", "图像"),
    ("draw.col_objects", "对象"),
    ("draw.col_selection", "选中"),
    ("draw.col_insert", "插入"),
    ("draw.emoji_btn", "表情…"),
    ("draw.cursor_btn", "指针…"),
    ("draw.emoji_tip", "在画布上放置表情"),
    ("draw.cursor_tip", "在画布上放置鼠标指针"),
    ("draw.dimensions", "{w} × {h} 像素"),
    ("draw.object_count", "{n} 个对象"),
    ("draw.pick_emoji", "选择表情…"),
    ("draw.pick_cursor", "选择指针…"),
    (
        "draw.ready_hint",
        "此工具允许您在图像上添加文本、线条、矩形、椭圆和高亮等批注对象。",
    ),
    ("fld.color", "颜色"),
    ("fld.opacity", "不透明度"),
    ("fld.shape", "形状"),
    ("fld.border", "边框"),
    ("fld.width", "宽度"),
    ("fld.shadow", "阴影"),
    ("fld.dash", "虚线"),
    ("fld.end", "端点"),
    ("fld.fill", "填充"),
    ("fld.outline", "轮廓"),
    ("fld.size", "大小"),
    ("fld.font", "字体"),
    ("fld.align", "对齐"),
    ("fld.round", "圆角"),
    ("fld.spacing", "行距"),
    ("fld.letter", "字距"),
    ("fld.value", "数值"),
    ("fld.bg", "背景"),
    ("fld.trans", "透明"),
    ("fld.tolerance", "容差"),
    ("fld.zoom", "缩放"),
    ("fld.lens", "镜片"),
    ("fld.spot", "聚光"),
    ("fld.style", "样式"),
    ("fld.strength", "强度"),
    ("fld.glyph", "字形"),
    ("fld.rgb", "RGB"),
    ("fld.hex", "十六进制"),
    ("fld.more", "更多"),
    ("opt.gray", "灰度"),
    ("opt.smooth", "平滑"),
    ("opt.pixelated", "像素化"),
    ("shape.square", "方形"),
    ("btn.spot_light", "聚光灯"),
    ("bracket.both", "双侧"),
    ("bracket.left", "左侧"),
    ("bracket.right", "右侧"),
    ("bracket.top", "顶部"),
    ("bracket.bottom", "底部"),
    ("bracket.corners", "四角"),
    ("bracket.topbot", "上下"),
    ("bracket.frame", "边框"),
    ("btn.clear", "清除"),
    ("btn.flatten", "合并"),
    ("opt.on", "开"),
    ("opt.indent", "缩进"),
    ("opt.pixel", "像素化"),
    ("opt.solid", "实心"),
    ("opt.default_font", "（默认）"),
    ("shape.rect", "矩形"),
    ("shape.round", "圆角"),
    ("shape.oval", "椭圆"),
    ("shape.flat", "平直"),
    ("shape.free", "手绘"),
    ("shape.poly", "多边形"),
    ("dash.solid", "实线"),
    ("dash.dot", "点线"),
    ("dash.dash", "虚线"),
    ("dash.dash_dot", "点划线"),
    ("dash.dash_dot_dot", "双点划线"),
    ("cap.flat", "平直"),
    ("cap.block", "方块"),
    ("cap.dot", "圆点"),
    // --- 指针选择器 19 个游标标签（DFM `CursorPopupMenu`） ---
    ("cursor.0", "箭头"),
    ("cursor.1", "手型"),
    ("cursor.2", "文本"),
    ("cursor.3", "十字"),
    ("cursor.4", "忙碌"),
    ("cursor.5", "左右"),
    ("cursor.6", "上下"),
    ("cursor.7", "左下"),
    ("cursor.8", "右下"),
    ("cursor.9", "移动"),
    ("cursor.10", "错误"),
    ("cursor.11", "问号"),
    ("cursor.12", "信息"),
    ("cursor.13", "确定"),
    ("cursor.14", "取消"),
    ("cursor.15", "提示"),
    ("cursor.16", "笑脸"),
    ("cursor.17", "左键"),
    ("cursor.18", "右键"),
    ("rail.insert_image", "插入图像 — 在画布上放置图像文件"),
    ("rail.expand_canvas", "扩展画布 — 增加或移除画布边框"),
    ("rail.delete", "删除对象  [Del]"),
    ("rail.undo", "撤销  [Ctrl+Z]"),
    ("rail.redo", "重做  [Ctrl+Y]"),
    ("rail.zoom_in", "放大  [+]"),
    ("rail.actual_size", "实际大小  [1]"),
    ("rail.fit", "图像适应窗口"),
    ("status.copied", "已复制选中内容"),
    ("status.cut", "已剪切选中内容"),
    ("status.pasted", "已粘贴"),
    ("status.flattened", "已合并对象"),
    ("status.saved_to", "已保存到 {path}"),
    ("status.save_cancelled", "保存已取消"),
    ("dlg.expand_canvas", "扩展画布"),
    ("dlg.height", "高度"),
    ("dlg.new_size", "新画布尺寸：{w} × {h}"),
    ("dlg.anchor", "锚点"),
    ("dlg.shadow_options", "阴影选项"),
    ("dlg.enable_shadow", "启用阴影"),
    ("dlg.offset_x", "水平偏移"),
    ("dlg.offset_y", "垂直偏移"),
    ("dlg.emoji_picker", "表情"),
    ("dlg.cursor_picker", "指针"),
    ("dlg.emoji_hint", "点击一个表情，放置到图像中心。"),
    ("dlg.cursor_hint", "点击一个指针，放置到图像中心。"),
    ("dlg.reset", "重置"),
    ("dlg.anchor_tip", "锚点 {idx}"),
    ("page.ready", "就绪"),
    ("page.text_box", "矩形文本框"),
    ("page.step", "序号 1 2 3 …"),
    ("page.step_abc", "序号 A B C …"),
    ("page.text_oval", "椭圆文本框"),
    ("page.text_plain", "文字"),
    ("page.line", "线条"),
    ("page.pencil", "铅笔"),
    ("page.lline", "L 形线"),
    ("page.pline", "箭头"),
    ("page.fancy_line", "花式线"),
    ("page.rect", "矩形"),
    ("page.rect_fill", "实心矩形"),
    ("page.oval", "椭圆"),
    ("page.oval_fill", "实心椭圆"),
    ("page.polygon", "实心多边形"),
    ("page.image", "图像"),
    ("page.select_canvas", "选择画布"),
    ("page.fill", "颜色填充"),
    ("page.eraser", "橡皮擦"),
    ("page.blur", "模糊"),
    ("page.highlighter", "荧光笔"),
    ("page.line_highlighter", "直线荧光笔"),
    ("page.bracket", "括号"),
    ("page.magnifier", "放大镜"),
    ("page.emoji", "表情"),
    ("page.cursor", "指针"),
    ("tool.short.select", "选择"),
    ("tool.short.select_image", "选择画布"),
    ("tool.short.text", "文字"),
    ("tool.short.text_oval_box", "椭圆文本框"),
    ("tool.short.text_rect_box", "矩形文本框"),
    ("tool.short.number", "序号"),
    ("tool.short.line", "线条"),
    ("tool.short.line2", "花式线"),
    ("tool.short.polyline", "多边形轮廓"),
    ("tool.short.eraser", "橡皮擦"),
    ("tool.short.lline", "L 形线"),
    ("tool.short.pline", "箭头"),
    ("tool.short.rectangle1", "矩形"),
    ("tool.short.rectangle2", "实心矩形"),
    ("tool.short.ellipse1", "椭圆"),
    ("tool.short.ellipse2", "实心椭圆"),
    ("tool.short.lmarker", "直线荧光笔"),
    ("tool.short.marker", "荧光笔"),
    ("tool.short.flood_fill", "颜色填充"),
    ("tool.short.blur", "模糊"),
    ("tool.short.bracket", "括号"),
    ("tool.short.magnifier", "放大镜"),
    ("tool.short.polygon", "实心多边形"),
    ("tool.tip.select", "选取并移动对象"),
    ("tool.tip.select_image", "绘制画布选区，然后裁剪或复制"),
    ("tool.tip.text", "点击放置自由文字"),
    ("tool.tip.text_oval_box", "拖出椭圆框，在其中输入文字"),
    ("tool.tip.text_rect_box", "拖出矩形框，在其中输入文字"),
    ("tool.tip.number", "点击盖印序号"),
    ("tool.tip.line", "拖出两点箭头线"),
    ("tool.tip.line2", "拖出所选样式的线条"),
    ("tool.tip.polyline", "拖出两点多边形轮廓"),
    ("tool.tip.eraser", "拖动擦除像素"),
    ("tool.tip.lline", "拖出两点直线"),
    ("tool.tip.pline", "拖出两点箭头线"),
    ("tool.tip.rectangle1", "拖出轮廓矩形"),
    ("tool.tip.rectangle2", "拖出实心矩形"),
    ("tool.tip.ellipse1", "拖出轮廓椭圆"),
    ("tool.tip.ellipse2", "拖出实心椭圆"),
    ("tool.tip.lmarker", "拖出半透明荧光直线"),
    ("tool.tip.marker", "拖出半透明荧光块"),
    ("tool.tip.flood_fill", "点击填充连通区域"),
    ("tool.tip.blur", "拖框模糊框内像素"),
    ("tool.tip.bracket", "在区域周围拖出括号"),
    ("tool.tip.magnifier", "放大图像局部"),
    ("tool.tip.polygon", "逐点点击绘制闭合多边形"),
    ("tool.tip.unimplemented", "需要先选中对象"),
    // --- Shell: 热键冲突报告 / 模式与组合标签 / 捕获失败提示 ---
    ("app.title", "FastStone Capture"),
    ("mode.magnifier", "放大镜"),
    ("mode.window_object", "窗口/对象"),
    ("mode.rectangle", "矩形区域"),
    ("mode.freehand", "手绘区域"),
    ("mode.scrolling", "滚动长截图"),
    ("mode.active_window", "活动窗口"),
    ("mode.full_screen", "全屏"),
    ("mode.picker", "屏幕取色器"),
    ("mode.ruler", "屏幕标尺"),
    ("mode.fixed_region", "固定尺寸区域"),
    ("mode.repeat", "重复上次捕获"),
    ("mode.paste_clipboard", "从剪贴板导入"),
    ("mode.crosshair", "屏幕十字线"),
    ("mode.settings", "设置"),
    ("mode.focus", "屏幕聚焦"),
    ("mode.unknown", "未定义模式"),
    ("combo.no_modifiers", "（无修饰键）"),
    ("combo.vk_unassigned", "（未分配）"),
    ("combo.vk_comma", "逗号"),
    (
        "hk.conflict_header",
        "以下快捷键注册失败（被其它程序占用或冲突）：\n",
    ),
    (
        "hk.conflict_entry",
        "  · slot {id}：{combo}（{mode}）—— {suggest}\n",
    ),
    ("hk.conflict_error_code", "    （系统错误码 {code}）\n"),
    (
        "hk.conflict_footer",
        "请在设置中更换未被占用的快捷键，或关闭占用该组合的程序。",
    ),
    (
        "hk.suggest.window_object",
        "可尝试 Alt+Shift+W 或 Alt+Shift+O",
    ),
    (
        "hk.suggest.scrolling",
        "可尝试 Ctrl+Alt+Shift+S 或 Ctrl+Shift+S",
    ),
    ("hk.suggest.rectangle", "可尝试 Alt+R 或 Alt+S"),
    ("hk.suggest.magnifier", "可尝试 Alt+M"),
    ("hk.suggest.active_window", "可尝试 Alt+Shift+A"),
    ("hk.suggest.full_screen", "可尝试 Alt+F"),
    ("hk.suggest.fallback", "请在设置中更换未被占用的快捷键"),
    (
        "err.active_window_no_foreground",
        "活动窗口捕获失败：当前没有前台窗口。",
    ),
    ("err.active_window_failed", "活动窗口捕获失败：\n{err}"),
    (
        "err.capture_start_failed",
        "{mode}捕获启动失败：\n{err}\n\n请确认前台窗口可交互后重试。",
    ),
    ("err.print_failed", "无法打印图像。"),
    ("err.open_last_location_empty", "尚无已保存的文件位置。"),
    ("countdown.cancel_hint", "按 Esc 取消"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_tables_have_the_same_key_set() {
        let mut en: Vec<&str> = EN.iter().map(|(k, _)| *k).collect();
        let mut zh: Vec<&str> = ZH.iter().map(|(k, _)| *k).collect();
        en.sort_unstable();
        zh.sort_unstable();
        assert_eq!(en, zh, "en-US and zh-CN key sets differ");
    }

    #[test]
    fn every_value_is_non_empty_and_not_a_key_leak() {
        for table in [EN, ZH] {
            for (key, value) in table {
                assert!(!value.is_empty(), "{key} has an empty translation");
                assert_ne!(
                    *value, *key,
                    "{key} leaks the key itself as its translation"
                );
            }
        }
    }

    #[test]
    fn translate_resolves_every_key_in_both_languages() {
        for (key, _) in EN {
            for lang in Lang::ALL {
                let out = tr(lang, key);
                assert!(!out.is_empty(), "{key} empty in {lang:?}");
                assert_ne!(out, *key, "{key} leaks in {lang:?}");
            }
        }
    }

    /// Extract `{placeholder}` tokens from a translated string, in order.
    fn placeholders(s: &str) -> Vec<&str> {
        let mut out = Vec::new();
        let mut rest = s;
        while let Some(open) = rest.find('{') {
            let Some(close) = rest[open..].find('}') else {
                break;
            };
            out.push(&rest[open + 1..open + close]);
            rest = &rest[open + close + 1..];
        }
        out
    }

    #[test]
    fn placeholder_tokens_match_between_tables() {
        use std::collections::HashMap;
        assert_eq!(EN.len(), ZH.len(), "table sizes differ");
        let en: HashMap<&str, Vec<&str>> = EN.iter().map(|(k, v)| (*k, placeholders(v))).collect();
        let zh: HashMap<&str, Vec<&str>> = ZH.iter().map(|(k, v)| (*k, placeholders(v))).collect();
        assert_eq!(en.keys().len(), zh.keys().len(), "key sets differ");
        for (key, en_tokens) in &en {
            let zh_tokens = zh.get(key).unwrap_or_else(|| panic!("{key} missing in ZH"));
            assert_eq!(
                en_tokens, zh_tokens,
                "{key} placeholder tokens differ between languages"
            );
        }
    }

    #[test]
    fn filled_templates_have_no_residual_placeholder() {
        // Every token the tables use today; fill each so a missed token shows
        // up as a residual `{...}` instead of shipping to the UI.
        const FILL: [(&str, &str); 12] = [
            ("{n}", "1"),
            ("{w}", "1"),
            ("{h}", "1"),
            ("{name}", "x"),
            ("{idx}", "0"),
            ("{id}", "1"),
            ("{combo}", "x"),
            ("{mode}", "x"),
            ("{suggest}", "x"),
            ("{code}", "1"),
            ("{err}", "x"),
            ("{path}", "x"),
        ];
        for table in [EN, ZH] {
            for (key, value) in table {
                let mut filled = value.to_string();
                for (token, subst) in FILL {
                    filled = filled.replace(token, subst);
                }
                assert!(
                    !filled.contains('{'),
                    "{key} leaves a residual placeholder after fill"
                );
            }
        }
    }

    #[test]
    fn cursor_names_resolve_in_both_languages() {
        for i in 0..19 {
            let key = format!("cursor.{i}");
            for lang in Lang::ALL {
                let out = tr(lang, &key);
                assert!(!out.is_empty(), "{key} empty in {lang:?}");
                assert_ne!(out, key, "{key} leaks in {lang:?}");
            }
        }
    }

    #[test]
    fn language_no_round_trips_through_i8() {
        for lang in Lang::ALL {
            assert_eq!(Lang::from_i8(lang.as_i8()), Some(lang));
        }
        assert_eq!(Lang::from_i8(0), None);
        assert_eq!(Lang::from_i8(99), None);
    }

    #[test]
    fn legacy_language_no_two_resolves_to_simplified() {
        // Compatibility regression: the original product stores 2 for
        // Simplified Chinese (live fsc.db carries LanguageNo=2; decompiled
        // TMainPanel.LanguageMenuPopup @ 0x787d88 loads FSC02.fslang = zh-CN).
        // A legacy config with 2 must keep Chinese, not fall back to English.
        assert_eq!(Lang::from_i8(2), Some(Lang::ZhCn));
        assert_eq!(Lang::from_i8(1), Some(Lang::EnUs));
        // 3 = Traditional in the original; folded into ZhCn until a zh-TW
        // table exists (documented residual in the PR).
        assert_eq!(Lang::from_i8(3), Some(Lang::ZhCn));
        assert_eq!(Lang::from_i8(0), None);
    }

    #[test]
    fn lcid_branch_marks_chinese_otherwise_english() {
        // 0x0804 zh-CN, 0x0404 zh-TW, 0x0C04 zh-HK -> Chinese.
        for lcid in [0x0804u16, 0x0404, 0x0C04, 0x1004] {
            assert_eq!(lang_from_lcid(lcid), Lang::ZhCn, "LCID {lcid:#x}");
        }
        // 0x0409 en-US, 0x0412 ko-KR, anything else -> English.
        for lcid in [0x0409u16, 0x0412, 0x0415] {
            assert_eq!(lang_from_lcid(lcid), Lang::EnUs, "LCID {lcid:#x}");
        }
    }

    #[test]
    fn resolve_prefers_explicit_choice_over_system() {
        let system = Lang::EnUs;
        assert_eq!(resolve_with(Some(1), system), Lang::EnUs);
        assert_eq!(resolve_with(Some(2), system), Lang::ZhCn);
        assert_eq!(resolve_with(Some(3), system), Lang::ZhCn);
        assert_eq!(resolve_with(None, system), system);
        assert_eq!(resolve_with(Some(0), system), system);
        assert_eq!(resolve_with(Some(99), system), system);
    }
}
