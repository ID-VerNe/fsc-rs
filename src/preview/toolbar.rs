use super::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CheckMenuRadioItem, CreateMenu, GetMenu, SetMenu, MF_BYCOMMAND, MF_POPUP,
};

// Shared command IDs for the Win32 menu bar (`WM_COMMAND`) and context menu.
pub(super) const CMD_OPEN: usize = 1001;
pub(super) const CMD_SAVE_AS: usize = 1002;
pub(super) const CMD_SAVE_ALL: usize = 1003;
pub(super) const CMD_PRINT: usize = 1004;
pub(super) const CMD_CLOSE_WIN: usize = 1005;

pub(super) const CMD_UNDO: usize = 1010;
pub(super) const CMD_REDO: usize = 1011;
pub(super) const CMD_COPY: usize = 1012;
pub(super) const CMD_CUT: usize = 1013;
pub(super) const CMD_PASTE: usize = 1014;
pub(super) const CMD_DELETE: usize = 1015;
pub(super) const CMD_CROP: usize = 1016;
pub(super) const CMD_SELECT_ALL: usize = 1017;
pub(super) const CMD_DRAW: usize = 1018;

pub(super) const CMD_ROTATE_CW: usize = 1020;
pub(super) const CMD_ROTATE_CCW: usize = 1021;
pub(super) const CMD_ROTATE_180: usize = 1022;
pub(super) const CMD_FLIP_H: usize = 1023;
pub(super) const CMD_FLIP_V: usize = 1024;
pub(super) const CMD_RESIZE_50: usize = 1025;
pub(super) const CMD_RESIZE_75: usize = 1026;
pub(super) const CMD_RESIZE_125: usize = 1027;
pub(super) const CMD_RESIZE_150: usize = 1028;
pub(super) const CMD_RESIZE_200: usize = 1029;

pub(super) const CMD_GRAYSCALE: usize = 1040;
pub(super) const CMD_INVERT: usize = 1041;
pub(super) const CMD_SEPIA: usize = 1042;
pub(super) const CMD_BRIGHT_UP: usize = 1043;
pub(super) const CMD_BRIGHT_DOWN: usize = 1044;
pub(super) const CMD_CONTRAST_UP: usize = 1045;
pub(super) const CMD_CONTRAST_DOWN: usize = 1046;

pub(super) const CMD_BLUR: usize = 1050;
pub(super) const CMD_SPOTLIGHT: usize = 1051;
pub(super) const CMD_BORDER: usize = 1052;
pub(super) const CMD_DROP_SHADOW: usize = 1053;
pub(super) const CMD_CAPTION: usize = 1054;

pub(super) const CMD_ACTUAL_SIZE: usize = 1060;
pub(super) const CMD_FIT_WINDOW: usize = 1061;
pub(super) const CMD_FIT_WIDTH: usize = 1062;
pub(super) const CMD_ZOOM_IN: usize = 1063;
pub(super) const CMD_ZOOM_OUT: usize = 1064;
pub(super) const CMD_ZOOM_SEL: usize = 1065;
pub(super) const CMD_ZOOM_900: usize = 1066;

pub(super) const CMD_NEW_TAB: usize = 1070;
pub(super) const CMD_CLOSE_TAB: usize = 1071;
pub(super) const CMD_CLOSE_OTHER: usize = 1072;
pub(super) const CMD_CLOSE_ALL: usize = 1073;
pub(super) const CMD_NEXT_TAB: usize = 1074;
pub(super) const CMD_PREV_TAB: usize = 1075;

pub(super) const CMD_SEL_BASE: usize = 1080;
pub(super) const CMD_SHORTCUTS_ENABLED: usize = 1090;
pub(super) const CMD_SHORTCUTS_ALT: usize = 1091;
pub(super) const CMD_SHORTCUTS_DISABLED: usize = 1092;

/// Derive preview-toolbar button geometry from the active icon tier
/// (issue #47). Shares the `IconSize` / `pixels()` definition with the Draw
/// rail (`editor::host_ui::rail_button`), instead of a parallel constant
/// table. Returns `(button_edge, gap, text_inset)` in px.
///
/// `Small` reproduces the baseline 28 px button; the edge grows with the
/// tier's logical icon size but is clamped to [`TOOLBAR_ROW_H`] so a tall
/// tier can never overflow the two-row band.
pub const fn toolbar_metrics(tier: IconSize) -> (i32, i32, i32) {
    let raw = tier.pixels() + 12;
    let edge = if raw > TOOLBAR_ROW_H {
        TOOLBAR_ROW_H
    } else {
        raw
    };
    let gap = if matches!(tier, IconSize::XL) { 8 } else { 6 };
    let inset = if edge > 30 { 8 } else { 7 };
    (edge, gap, inset)
}

/// One laid-out toolbar button: slot index into [`Preview::toolbar_buttons`]
/// and its client-area rect.
pub(super) struct ToolRect {
    pub(super) idx: usize,
    pub(super) left: i32,
    pub(super) top: i32,
    pub(super) w: i32,
    pub(super) h: i32,
}

/// Lay the two toolbar rows out for `tier` inside a `client_w`-px wide client
/// area (issue #47). Narrow-window rule: a button whose right edge would pass
/// `client_w - 2` is dropped together with every later button in that row
/// (truncation; no third row). The other row is laid out independently, so a
/// short first row cannot hide a still-fitting second row.
pub(super) fn toolbar_layout(
    tier: IconSize,
    client_w: i32,
    slots: &[(&'static str, i32, i32)],
) -> Vec<ToolRect> {
    let (edge, gap, _) = toolbar_metrics(tier);
    let mut out = Vec::with_capacity(slots.len());
    let mut left = TOOLBAR_SIDE;
    let mut cur_top = -1;
    for (i, &(_, base_w, top)) in slots.iter().enumerate() {
        if top != cur_top {
            cur_top = top;
            left = TOOLBAR_SIDE;
        }
        let w = base_w + (edge - 28).max(0);
        if left + w > client_w - 2 {
            continue; // truncate overflowing buttons in this row
        }
        out.push(ToolRect {
            idx: i,
            left,
            top,
            w,
            h: edge,
        });
        left += w + gap;
    }
    out
}

/// Tier the visible preview follows. Reads the same process-wide shared slot
/// the panel and Draw page update on a tier change (`main_panel::active_tier`),
/// so an open preview picks up the new tier on its next repaint without a
/// restart (issue #47).
pub(super) fn active_tier() -> IconSize {
    crate::main_panel::active_tier()
}

/// Install the native Win32 menu bar on `hwnd`.
pub(super) unsafe fn install_menu_bar(hwnd: HWND) {
    let bar = CreateMenu();
    if bar.is_null() {
        return;
    }
    let add_item =
        |menu: windows_sys::Win32::UI::WindowsAndMessaging::HMENU, id: usize, text: &str| {
            let label = wide(text);
            AppendMenuW(menu, MF_STRING, id, label.as_ptr());
        };
    let add_sub = |parent: windows_sys::Win32::UI::WindowsAndMessaging::HMENU,
                   sub: windows_sys::Win32::UI::WindowsAndMessaging::HMENU,
                   text: &str| {
        let label = wide(text);
        AppendMenuW(parent, MF_POPUP, sub as usize, label.as_ptr());
    };

    let file = CreatePopupMenu();
    add_item(file, CMD_OPEN, crate::i18n::t("menu.open"));
    add_item(file, CMD_SAVE_AS, crate::i18n::t("menu.save_as"));
    add_item(file, CMD_SAVE_ALL, crate::i18n::t("menu.save_all"));
    add_item(file, CMD_PRINT, crate::i18n::t("menu.print"));
    AppendMenuW(file, MF_SEPARATOR, 0, std::ptr::null());
    add_item(file, CMD_CLOSE_WIN, crate::i18n::t("tb.close"));
    add_sub(bar, file, "&File");

    let edit = CreatePopupMenu();
    add_item(edit, CMD_UNDO, "Undo\tCtrl+Z");
    add_item(edit, CMD_REDO, "Redo\tCtrl+Y");
    AppendMenuW(edit, MF_SEPARATOR, 0, std::ptr::null());
    add_item(edit, CMD_COPY, crate::i18n::t("tb.copy"));
    add_item(edit, CMD_CUT, crate::i18n::t("tb.cut"));
    add_item(edit, CMD_PASTE, crate::i18n::t("tb.paste"));
    add_item(edit, CMD_SELECT_ALL, "Select All\tCtrl+A");
    AppendMenuW(edit, MF_SEPARATOR, 0, std::ptr::null());
    add_item(edit, CMD_CROP, crate::i18n::t("tb.crop"));
    add_item(edit, CMD_DELETE, crate::i18n::t("menu.delete"));
    add_item(edit, CMD_DRAW, crate::i18n::t("menu.draw_text"));
    AppendMenuW(edit, MF_SEPARATOR, 0, std::ptr::null());
    let sel_sub = CreatePopupMenu();
    for (i, mode) in [
        SelMode::Pan,
        SelMode::Rect,
        SelMode::Oval,
        SelMode::Freehand,
        SelMode::Freehand2,
        SelMode::RoundRect,
    ]
    .iter()
    .enumerate()
    {
        add_item(sel_sub, CMD_SEL_BASE + i, mode.label());
    }
    add_sub(edit, sel_sub, crate::i18n::t("menu.sel_mode"));
    add_sub(bar, edit, "&Edit");

    let xform = CreatePopupMenu();
    add_item(xform, CMD_ROTATE_CW, "Rotate 90° CW\tR");
    add_item(xform, CMD_ROTATE_CCW, "Rotate 90° CCW\tL");
    add_item(xform, CMD_ROTATE_180, "Rotate 180°");
    AppendMenuW(xform, MF_SEPARATOR, 0, std::ptr::null());
    add_item(xform, CMD_FLIP_H, "Flip Horizontal\tJ");
    add_item(xform, CMD_FLIP_V, "Flip Vertical\tV");
    AppendMenuW(xform, MF_SEPARATOR, 0, std::ptr::null());
    add_item(xform, CMD_RESIZE_50, "Resize 50%");
    add_item(xform, CMD_RESIZE_75, "Resize 75%");
    add_item(xform, CMD_RESIZE_125, "Resize 125%");
    add_item(xform, CMD_RESIZE_150, "Resize 150%");
    add_item(xform, CMD_RESIZE_200, "Resize 200%");
    add_sub(bar, xform, "&Transform");

    let colors = CreatePopupMenu();
    add_item(colors, CMD_GRAYSCALE, "Grayscale");
    add_item(colors, CMD_INVERT, "Invert / Negative");
    add_item(colors, CMD_SEPIA, "Sepia");
    AppendMenuW(colors, MF_SEPARATOR, 0, std::ptr::null());
    add_item(colors, CMD_BRIGHT_UP, "Brightness +15%");
    add_item(colors, CMD_BRIGHT_DOWN, "Brightness -15%");
    add_item(colors, CMD_CONTRAST_UP, "Contrast +20%");
    add_item(colors, CMD_CONTRAST_DOWN, "Contrast -20%");
    add_sub(bar, colors, "&Colors");

    let effects = CreatePopupMenu();
    add_item(effects, CMD_BLUR, "Blur (Selection / Image)");
    add_item(effects, CMD_SPOTLIGHT, "Spotlight Selection");
    AppendMenuW(effects, MF_SEPARATOR, 0, std::ptr::null());
    add_item(effects, CMD_BORDER, "Add Border (4px)");
    add_item(effects, CMD_DROP_SHADOW, "Drop Shadow");
    add_item(effects, CMD_CAPTION, "Add Caption Banner");
    add_sub(bar, effects, "E&ffects");

    let view = CreatePopupMenu();
    add_item(view, CMD_ZOOM_IN, "Zoom In\t+");
    add_item(view, CMD_ZOOM_OUT, "Zoom Out\t-");
    add_item(view, CMD_ACTUAL_SIZE, "Actual Size (100%)\tA");
    add_item(view, CMD_FIT_WINDOW, "Fit to Window\tF");
    add_item(view, CMD_FIT_WIDTH, "Fit to Width\tW");
    add_item(view, CMD_ZOOM_SEL, "Zoom Selection\tZ");
    AppendMenuW(view, MF_SEPARATOR, 0, std::ptr::null());
    let sc_sub = CreatePopupMenu();
    add_item(
        sc_sub,
        CMD_SHORTCUTS_ENABLED,
        crate::i18n::t("menu.shortcuts_enabled"),
    );
    add_item(
        sc_sub,
        CMD_SHORTCUTS_ALT,
        crate::i18n::t("menu.shortcuts_require_alt"),
    );
    add_item(
        sc_sub,
        CMD_SHORTCUTS_DISABLED,
        crate::i18n::t("menu.shortcuts_disabled"),
    );
    add_sub(view, sc_sub, crate::i18n::t("menu.single_key_shortcuts"));
    add_sub(bar, view, "&View");

    let tabs = CreatePopupMenu();
    add_item(tabs, CMD_NEW_TAB, crate::i18n::t("menu.new_tab"));
    add_item(tabs, CMD_NEXT_TAB, crate::i18n::t("menu.next_tab"));
    add_item(tabs, CMD_PREV_TAB, crate::i18n::t("menu.prev_tab"));
    AppendMenuW(tabs, MF_SEPARATOR, 0, std::ptr::null());
    add_item(tabs, CMD_CLOSE_TAB, crate::i18n::t("menu.close_tab"));
    add_item(tabs, CMD_CLOSE_OTHER, crate::i18n::t("menu.close_other"));
    add_item(tabs, CMD_CLOSE_ALL, crate::i18n::t("menu.close_all"));
    add_sub(bar, tabs, "&Tabs");

    SetMenu(hwnd, bar);
}

impl Preview {
    pub(super) fn toolbar_buttons() -> [(&'static str, i32, i32); 16] {
        [
            ("tb.save", 48, TOOLBAR_ROW0_TOP),
            ("tb.print", 48, TOOLBAR_ROW0_TOP),
            ("tb.draw", 48, TOOLBAR_ROW0_TOP),
            ("tb.copy", 48, TOOLBAR_ROW0_TOP),
            ("tb.cut", 44, TOOLBAR_ROW0_TOP),
            ("tb.paste", 52, TOOLBAR_ROW0_TOP),
            ("tb.close", 48, TOOLBAR_ROW0_TOP),
            ("tb.crop", 48, TOOLBAR_ROW0_TOP),
            ("tb.del", 42, TOOLBAR_ROW1_TOP),
            ("tb.sel", 42, TOOLBAR_ROW1_TOP),
            ("tb.all", 42, TOOLBAR_ROW1_TOP),
            ("-", 26, TOOLBAR_ROW1_TOP),
            ("+", 26, TOOLBAR_ROW1_TOP),
            ("tb.fit", 38, TOOLBAR_ROW1_TOP),
            ("tb.actual", 38, TOOLBAR_ROW1_TOP),
            ("tb.width", 50, TOOLBAR_ROW1_TOP),
        ]
    }

    /// Hit-test a click against a layout computed for `tier` inside a
    /// `client_w`-px window. Pure over the layout table so headless tests can
    /// pin the geometry without a window or the shared tier slot.
    pub(super) fn toolbar_hit_in(
        x: i32,
        y: i32,
        tier: IconSize,
        client_w: i32,
        slots: &[(&'static str, i32, i32)],
    ) -> Option<usize> {
        toolbar_layout(tier, client_w, slots)
            .into_iter()
            .find(|r| y >= r.top && y < r.top + r.h && (r.left..r.left + r.w).contains(&x))
            .map(|r| r.idx)
    }

    /// Hit-test a click in the command bands; returns the button index. Uses
    /// the same [`toolbar_layout`] geometry as painting, so a button truncated
    /// in a narrow window cannot be clicked through (issue #47).
    pub(super) fn toolbar_hit(x: i32, y: i32) -> Option<usize> {
        let client_w = match hwnd() {
            Some(h) => unsafe {
                let mut rc = RECT::default();
                if GetClientRect(h, &mut rc) == 0 {
                    i32::MAX
                } else {
                    rc.right
                }
            },
            None => i32::MAX,
        };
        Self::toolbar_hit_in(x, y, active_tier(), client_w, &Self::toolbar_buttons())
    }

    /// Hit-test a click on the top tab strip (`TOOLBAR_H .. TOOLBAR_H + TAB_H`).
    pub(super) fn tab_click(&mut self, x: i32, y: i32) -> bool {
        if y < TOOLBAR_H || y >= TOOLBAR_H + TAB_H {
            return false;
        }
        unsafe {
            let mut rc = RECT::default();
            GetClientRect(self.hwnd, &mut rc);
            let mut left = 6;
            for i in 0..self.tabs.len() {
                let w = 128;
                if left + w > rc.right - 30 {
                    break;
                }
                if (left..left + w).contains(&x) {
                    if x >= left + w - 18 {
                        self.close_tab(i);
                    } else {
                        self.switch_tab(i);
                    }
                    return true;
                }
                left += w + 2;
            }
            if (left.max(6)..left.max(6) + 22).contains(&x) {
                self.open_file_tab();
                return true;
            }
            true // the tab strip itself never starts a selection
        }
    }

    /// Load an image file from `path` into a new tab. Used by both Open File
    /// and `WM_DROPFILES`.
    pub(super) fn open_path_as_tab(&mut self, path: &std::path::Path) -> Result<(), String> {
        let img = RgbaImage::load_image(path).map_err(|e| e.to_string())?;
        self.sync_active_tab();
        let raw_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_else(|| crate::i18n::t("prev.tab_image"));
        let name = ops::truncate_tab_name(raw_name, 16);
        self.tabs.push(Tab::new(name, img));
        self.load_tab_state(self.tabs.len() - 1);
        Ok(())
    }

    pub(super) fn open_file_tab(&mut self) {
        let Some(path) = crate::editor::filedialog::open_image(None, self.hwnd) else {
            return;
        };
        if let Err(e) = self.open_path_as_tab(&path) {
            unsafe {
                let text = wide(&format!("{}{}", crate::i18n::t("err.open_image"), e));
                let caption = wide("FastStone Editor");
                MessageBoxW(
                    self.hwnd,
                    text.as_ptr(),
                    caption.as_ptr(),
                    MB_OK | MB_ICONERROR,
                );
            }
        }
    }

    pub(super) fn cycle_tab(&mut self) {
        if self.tabs.len() > 1 {
            self.switch_tab((self.active_tab + 1) % self.tabs.len());
        }
    }

    /// Execute any menu bar / context menu command ID.
    pub(super) fn execute_command(&mut self, cmd: usize) {
        match cmd {
            CMD_OPEN | CMD_NEW_TAB => self.open_file_tab(),
            CMD_SAVE_AS => self.save_png(),
            CMD_SAVE_ALL => self.save_all_tabs(),
            CMD_PRINT => self.print_image(),
            CMD_CLOSE_WIN => {
                self.closed = true;
                if !self.hwnd.is_null() {
                    unsafe { DestroyWindow(self.hwnd) };
                }
            }
            CMD_UNDO => {
                self.undo();
            }
            CMD_REDO => {
                self.redo();
            }
            CMD_COPY => {
                self.copy_image_or_selection(false);
            }
            CMD_CUT => {
                self.copy_selection(true);
            }
            CMD_PASTE => self.paste_clipboard(),
            CMD_DELETE => self.delete_selection(),
            CMD_CROP => self.crop_selection(),
            CMD_SELECT_ALL => self.select_all(),
            CMD_DRAW => self.open_draw(),
            CMD_ROTATE_CW => self.rotate_cw(),
            CMD_ROTATE_CCW => self.rotate_ccw(),
            CMD_ROTATE_180 => self.rotate_180(),
            CMD_FLIP_H => self.flip_h(),
            CMD_FLIP_V => self.flip_v(),
            CMD_RESIZE_50 => self.resize_percent(50),
            CMD_RESIZE_75 => self.resize_percent(75),
            CMD_RESIZE_125 => self.resize_percent(125),
            CMD_RESIZE_150 => self.resize_percent(150),
            CMD_RESIZE_200 => self.resize_percent(200),
            CMD_GRAYSCALE => self.effect_grayscale(),
            CMD_INVERT => self.effect_invert(),
            CMD_SEPIA => self.effect_sepia(),
            CMD_BRIGHT_UP => self.effect_brightness_contrast(15, 0),
            CMD_BRIGHT_DOWN => self.effect_brightness_contrast(-15, 0),
            CMD_CONTRAST_UP => self.effect_brightness_contrast(0, 20),
            CMD_CONTRAST_DOWN => self.effect_brightness_contrast(0, -20),
            CMD_BLUR => self.effect_blur(3),
            CMD_SPOTLIGHT => self.effect_spotlight(),
            CMD_BORDER => self.effect_border(4, [48, 48, 48, 255]),
            CMD_DROP_SHADOW => self.effect_drop_shadow(),
            CMD_CAPTION => {
                let caption = self
                    .tabs
                    .get(self.active_tab)
                    .map(|t| t.name.clone())
                    .unwrap_or_else(|| "FASTSTONE CAPTURE".to_string());
                self.effect_caption(&caption);
            }
            CMD_ACTUAL_SIZE => self.actual_size(),
            CMD_FIT_WINDOW => self.fit_to_window(),
            CMD_FIT_WIDTH => self.fit_to_width(),
            CMD_ZOOM_IN => {
                let z = self.effective_zoom_percent();
                self.zoom_to(z * 1.25);
            }
            CMD_ZOOM_OUT => {
                let z = self.effective_zoom_percent();
                self.zoom_to(z / 1.25);
            }
            CMD_ZOOM_SEL => self.zoom_selection(),
            CMD_ZOOM_900 => self.zoom_to(900.0),
            CMD_CLOSE_TAB => self.close_tab(self.active_tab),
            CMD_CLOSE_OTHER => self.close_other_tabs(),
            CMD_CLOSE_ALL => self.close_all_tabs(),
            CMD_NEXT_TAB => self.cycle_tab(),
            CMD_PREV_TAB => {
                if self.tabs.len() > 1 {
                    self.switch_tab((self.active_tab + self.tabs.len() - 1) % self.tabs.len());
                }
            }
            n if (CMD_SEL_BASE..CMD_SEL_BASE + 6).contains(&n) => {
                self.sel_mode = [
                    SelMode::Pan,
                    SelMode::Rect,
                    SelMode::Oval,
                    SelMode::Freehand,
                    SelMode::Freehand2,
                    SelMode::RoundRect,
                ][n - CMD_SEL_BASE];
                self.sync_menu_checks();
                self.invalidate();
            }
            CMD_SHORTCUTS_ENABLED | CMD_SHORTCUTS_ALT | CMD_SHORTCUTS_DISABLED => {
                let mode = match cmd {
                    CMD_SHORTCUTS_ALT => SingleKeyShortcutMode::RequireAlt,
                    CMD_SHORTCUTS_DISABLED => SingleKeyShortcutMode::Disabled,
                    _ => SingleKeyShortcutMode::Enabled,
                };
                self.settings.single_key_shortcut_mode = Some(mode.as_i8());
                crate::shell::persist_single_key_shortcut_mode(mode);
                self.sync_menu_checks();
            }
            _ => {}
        }
    }

    /// Synchronise radio checkmarks in the preview menu bar for `SelMode` and
    /// `SingleKeyShortcutMode`.
    pub(super) fn sync_menu_checks(&self) {
        if self.hwnd.is_null() {
            return;
        }
        unsafe {
            let menu = GetMenu(self.hwnd);
            if menu.is_null() {
                return;
            }
            let sel_offset = match self.sel_mode {
                SelMode::Pan => 0,
                SelMode::Rect => 1,
                SelMode::Oval => 2,
                SelMode::Freehand => 3,
                SelMode::Freehand2 => 4,
                SelMode::RoundRect => 5,
            };
            CheckMenuRadioItem(
                menu,
                CMD_SEL_BASE as u32,
                (CMD_SEL_BASE + 5) as u32,
                (CMD_SEL_BASE + sel_offset) as u32,
                MF_BYCOMMAND,
            );
            let sc_cmd = match self.settings.single_key_shortcut_mode() {
                SingleKeyShortcutMode::Enabled => CMD_SHORTCUTS_ENABLED,
                SingleKeyShortcutMode::RequireAlt => CMD_SHORTCUTS_ALT,
                SingleKeyShortcutMode::Disabled => CMD_SHORTCUTS_DISABLED,
            };
            CheckMenuRadioItem(
                menu,
                CMD_SHORTCUTS_ENABLED as u32,
                CMD_SHORTCUTS_DISABLED as u32,
                sc_cmd as u32,
                MF_BYCOMMAND,
            );
        }
    }

    /// Quick scale popup menu triggered by `Ctrl+R`.
    pub(super) fn resize_menu(&mut self) {
        if self.image.is_none() {
            return;
        }
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            for (id, label) in [
                (CMD_RESIZE_50, "Resize 50%"),
                (CMD_RESIZE_75, "Resize 75%"),
                (CMD_RESIZE_125, "Resize 125%"),
                (CMD_RESIZE_150, "Resize 150%"),
                (CMD_RESIZE_200, "Resize 200%"),
            ] {
                let w = wide(label);
                AppendMenuW(menu, MF_STRING, id, w.as_ptr());
            }
            let mut pt = std::mem::zeroed();
            GetCursorPos(&mut pt);
            SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                std::ptr::null(),
            );
            DestroyMenu(menu);
            if cmd != 0 {
                self.execute_command(cmd as usize);
            }
        }
    }

    /// `PopupMenu1Popup` equivalent: every entry is present and enabled
    /// exactly when its precondition holds (spec 04 §7).
    pub(super) fn context_menu_at(&mut self, anchor: Option<POINT>) {
        let has_image = self.image.is_some();
        let has_sel = self.sel.filter(|s| !s.is_empty()).is_some();
        let has_tabs = self.tabs.len() > 1;
        let clip =
            unsafe { IsClipboardFormatAvailable(8) != 0 || IsClipboardFormatAvailable(17) != 0 };
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            let item = |target: windows_sys::Win32::UI::WindowsAndMessaging::HMENU,
                        id: usize,
                        text: &str,
                        on: bool| {
                let flags = MF_STRING | if on { 0 } else { MF_GRAYED };
                let label = wide(text);
                AppendMenuW(target, flags, id, label.as_ptr());
            };
            item(menu, CMD_OPEN, crate::i18n::t("menu.open"), true);
            item(menu, CMD_SAVE_AS, crate::i18n::t("menu.save_as"), has_image);
            item(
                menu,
                CMD_SAVE_ALL,
                crate::i18n::t("menu.save_all"),
                has_tabs,
            );
            item(menu, CMD_PRINT, crate::i18n::t("menu.print"), has_image);
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            item(menu, CMD_UNDO, "Undo\tCtrl+Z", self.can_undo());
            item(menu, CMD_REDO, "Redo\tCtrl+Y", self.can_redo());
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            item(menu, CMD_COPY, crate::i18n::t("tb.copy"), has_image);
            item(menu, CMD_CUT, crate::i18n::t("tb.cut"), has_sel);
            item(menu, CMD_PASTE, crate::i18n::t("tb.paste"), clip);
            item(menu, CMD_DELETE, crate::i18n::t("menu.delete"), has_sel);
            item(menu, CMD_CROP, crate::i18n::t("tb.crop"), has_sel);
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());

            // Transform submenu
            let xform = CreatePopupMenu();
            item(xform, CMD_ROTATE_CW, "Rotate 90° CW (R)", has_image);
            item(xform, CMD_ROTATE_CCW, "Rotate 90° CCW (L)", has_image);
            item(xform, CMD_ROTATE_180, "Rotate 180°", has_image);
            AppendMenuW(xform, MF_SEPARATOR, 0, std::ptr::null());
            item(xform, CMD_FLIP_H, "Flip Horizontal (J)", has_image);
            item(xform, CMD_FLIP_V, "Flip Vertical (V)", has_image);
            AppendMenuW(xform, MF_SEPARATOR, 0, std::ptr::null());
            item(xform, CMD_RESIZE_50, "Resize 50%", has_image);
            item(xform, CMD_RESIZE_75, "Resize 75%", has_image);
            item(xform, CMD_RESIZE_125, "Resize 125%", has_image);
            item(xform, CMD_RESIZE_150, "Resize 150%", has_image);
            item(xform, CMD_RESIZE_200, "Resize 200%", has_image);
            let xl = wide("Transform");
            AppendMenuW(menu, MF_POPUP, xform as usize, xl.as_ptr());

            // Colors & Effects submenu
            let fx = CreatePopupMenu();
            item(fx, CMD_GRAYSCALE, "Grayscale", has_image);
            item(fx, CMD_INVERT, "Invert / Negative", has_image);
            item(fx, CMD_SEPIA, "Sepia", has_image);
            item(fx, CMD_BRIGHT_UP, "Brightness +15%", has_image);
            item(fx, CMD_BRIGHT_DOWN, "Brightness -15%", has_image);
            item(fx, CMD_CONTRAST_UP, "Contrast +20%", has_image);
            item(fx, CMD_CONTRAST_DOWN, "Contrast -20%", has_image);
            AppendMenuW(fx, MF_SEPARATOR, 0, std::ptr::null());
            item(fx, CMD_BLUR, "Blur", has_image);
            item(fx, CMD_SPOTLIGHT, "Spotlight Selection", has_sel);
            item(fx, CMD_BORDER, "Add Border (4px)", has_image);
            item(fx, CMD_DROP_SHADOW, "Drop Shadow", has_image);
            item(fx, CMD_CAPTION, "Add Caption Banner", has_image);
            let fl = wide("Colors && Effects");
            AppendMenuW(menu, MF_POPUP, fx as usize, fl.as_ptr());

            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            item(menu, CMD_DRAW, crate::i18n::t("menu.draw_text"), has_image);
            item(
                menu,
                CMD_ACTUAL_SIZE,
                crate::i18n::t("menu.actual_size"),
                has_image,
            );
            item(
                menu,
                CMD_FIT_WINDOW,
                crate::i18n::t("menu.fit_window"),
                has_image,
            );
            item(
                menu,
                CMD_FIT_WIDTH,
                crate::i18n::t("menu.fit_width"),
                has_image,
            );
            item(menu, CMD_ZOOM_SEL, "Zoom Selection (Z)", has_image);
            item(menu, CMD_ZOOM_900, "900%", has_image);
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            item(
                menu,
                CMD_CLOSE_TAB,
                crate::i18n::t("menu.close_tab"),
                has_image,
            );
            item(
                menu,
                CMD_CLOSE_OTHER,
                crate::i18n::t("menu.close_other"),
                has_tabs,
            );
            item(
                menu,
                CMD_CLOSE_ALL,
                crate::i18n::t("menu.close_all"),
                has_image,
            );
            item(menu, CMD_NEW_TAB, crate::i18n::t("menu.new_tab"), true);
            item(
                menu,
                CMD_NEXT_TAB,
                crate::i18n::t("menu.next_tab"),
                has_tabs,
            );
            item(
                menu,
                CMD_PREV_TAB,
                crate::i18n::t("menu.prev_tab"),
                has_tabs,
            );
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            for (i, mode) in [
                SelMode::Pan,
                SelMode::Rect,
                SelMode::Oval,
                SelMode::Freehand,
                SelMode::Freehand2,
                SelMode::RoundRect,
            ]
            .iter()
            .enumerate()
            {
                let flags = MF_STRING
                    | if self.sel_mode == *mode {
                        MF_CHECKED
                    } else {
                        0
                    };
                let label = wide(&crate::i18n::t("prev.sel_menu").replace("{name}", mode.label()));
                AppendMenuW(menu, flags, CMD_SEL_BASE + i, label.as_ptr());
            }
            let pt = anchor.unwrap_or_else(|| {
                let mut pt = std::mem::zeroed();
                GetCursorPos(&mut pt);
                pt
            });
            SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                std::ptr::null(),
            );
            DestroyMenu(menu);
            if cmd != 0 {
                self.execute_command(cmd as usize);
            }
        }
    }

    pub(super) fn toolbar_click(&mut self, x: i32, y: i32) {
        if self.tab_click(x, y) {
            return;
        }
        if let Some(idx) = Self::toolbar_hit(x, y) {
            self.activate_toolbar_button(idx, None);
        }
    }

    pub(super) fn activate_toolbar_button(&mut self, idx: usize, anchor: Option<POINT>) {
        match idx {
            0 => self.save_png(),
            1 => self.print_image(),
            2 => self.open_draw(),
            3 => {
                self.copy_image_or_selection(false);
            }
            4 => {
                self.copy_selection(true);
            }
            5 => self.paste_clipboard(),
            6 => {
                self.closed = true;
                unsafe { DestroyWindow(self.hwnd) };
            }
            7 => self.crop_selection(),
            8 => self.delete_selection(),
            9 => self.selection_menu_at(anchor),
            10 => self.select_all(),
            11 => {
                let z = self.effective_zoom_percent();
                self.zoom_to(z / 1.25);
            }
            12 => {
                let z = self.effective_zoom_percent();
                self.zoom_to(z * 1.25);
            }
            13 => self.fit_to_window(),
            14 => self.actual_size(),
            15 => self.fit_to_width(),
            _ => {}
        }
    }

    pub(super) fn selection_menu_at(&mut self, anchor: Option<POINT>) {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            for (i, mode) in [
                SelMode::Pan,
                SelMode::Rect,
                SelMode::Oval,
                SelMode::Freehand,
                SelMode::Freehand2,
                SelMode::RoundRect,
            ]
            .iter()
            .enumerate()
            {
                let flags = MF_STRING
                    | if self.sel_mode == *mode {
                        MF_CHECKED
                    } else {
                        0
                    };
                let label = wide(mode.label());
                AppendMenuW(menu, flags, 300 + i, label.as_ptr());
            }
            let pt = match anchor {
                Some(p) => p,
                None => {
                    let mut cur = std::mem::zeroed();
                    GetCursorPos(&mut cur);
                    cur
                }
            };
            SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                std::ptr::null(),
            );
            DestroyMenu(menu);
            if (300..306).contains(&cmd) {
                self.sel_mode = [
                    SelMode::Pan,
                    SelMode::Rect,
                    SelMode::Oval,
                    SelMode::Freehand,
                    SelMode::Freehand2,
                    SelMode::RoundRect,
                ][(cmd - 300) as usize];
                self.sync_menu_checks();
                self.invalidate();
            }
        }
    }
}
