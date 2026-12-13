use super::*;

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

    pub(super) fn tab_click(&mut self, x: i32, y: i32) -> bool {
        unsafe {
            let mut rc = RECT::default();
            GetClientRect(self.hwnd, &mut rc);
            let top = rc.bottom - STATUS_H - TAB_H;
            if y < top {
                return false;
            }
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

    pub(super) fn open_file_tab(&mut self) {
        let Some(path) = crate::editor::filedialog::open_image(None, self.hwnd) else {
            return;
        };
        match RgbaImage::load_image(&path) {
            Ok(img) => {
                self.sync_active_tab();
                let n = self.tabs.len() + 1;
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or_else(|| crate::i18n::t("prev.tab_image"))
                    .to_string();
                self.tabs.push(Tab {
                    name: if name.len() > 18 {
                        crate::i18n::t("prev.tab_unnamed").replace("{n}", &n.to_string())
                    } else {
                        name
                    },
                    image: img.clone(),
                });
                self.active_tab = self.tabs.len() - 1;
                self.image = Some(img.clone());
                unsafe { self.reload_dib(&img) };
                self.sel = None;
                self.invalidate();
            }
            Err(e) => unsafe {
                let text = wide(&format!("{}{}", crate::i18n::t("err.open_image"), e));
                let caption = wide("FastStone Editor");
                MessageBoxW(
                    self.hwnd,
                    text.as_ptr(),
                    caption.as_ptr(),
                    MB_OK | MB_ICONERROR,
                );
            },
        }
    }

    pub(super) fn cycle_tab(&mut self) {
        if self.tabs.len() > 1 {
            self.switch_tab((self.active_tab + 1) % self.tabs.len());
        }
    }

    /// `PopupMenu1Popup` equivalent: every entry is present and enabled
    /// exactly when its precondition holds (spec 04 §7).
    pub(super) fn context_menu(&mut self) {
        let has_image = self.image.is_some();
        let has_sel = self.sel.is_some();
        let has_tabs = self.tabs.len() > 1;
        let clip = unsafe { IsClipboardFormatAvailable(8) } != 0;
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            let item = |id: usize, text: &str, on: bool| {
                let flags = MF_STRING | if on { 0 } else { MF_GRAYED };
                let label = wide(text);
                AppendMenuW(menu, flags, id, label.as_ptr());
            };
            item(1, crate::i18n::t("menu.open"), true);
            item(2, crate::i18n::t("menu.save_as"), has_image);
            item(3, crate::i18n::t("menu.save_all"), has_tabs);
            item(4, crate::i18n::t("menu.print"), has_image);
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            item(6, crate::i18n::t("tb.copy"), has_image);
            item(7, crate::i18n::t("tb.cut"), has_sel);
            item(8, crate::i18n::t("tb.paste"), clip);
            item(9, crate::i18n::t("menu.delete"), has_sel);
            item(10, crate::i18n::t("tb.crop"), has_sel);
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            item(12, crate::i18n::t("menu.draw_text"), has_image);
            item(13, crate::i18n::t("menu.actual_size"), has_image);
            item(14, crate::i18n::t("menu.fit_window"), has_image);
            item(15, crate::i18n::t("menu.fit_width"), has_image);
            item(16, "100%", has_image);
            item(17, "900%", has_image);
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            item(20, crate::i18n::t("menu.close_tab"), has_image);
            item(21, crate::i18n::t("menu.close_other"), has_tabs);
            item(22, crate::i18n::t("menu.close_all"), has_image);
            item(19, crate::i18n::t("menu.new_tab"), true);
            item(23, crate::i18n::t("menu.next_tab"), has_tabs);
            item(24, crate::i18n::t("menu.prev_tab"), has_tabs);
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
                AppendMenuW(menu, flags, 30 + i, label.as_ptr());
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
            match cmd as usize {
                1 => self.open_file_tab(),
                2 | 3 => self.save_png(),
                4 => self.print_image(),
                6 => {
                    self.copy_selection(false);
                }
                7 => {
                    self.copy_selection(true);
                }
                8 => self.paste_clipboard(),
                9 => self.delete_selection(),
                10 => self.crop_selection(),
                12 => self.open_draw(),
                13 => self.actual_size(),
                14 => self.fit_to_window(),
                15 => self.fit_to_width(),
                16 => self.zoom_to(100.0),
                17 => self.zoom_to(900.0),
                19 => self.open_file_tab(),
                20 => self.close_tab(self.active_tab),
                21 => self.close_other_tabs(),
                22 => self.close_all_tabs(),
                23 => self.cycle_tab(),
                24 => {
                    if self.tabs.len() > 1 {
                        self.switch_tab((self.active_tab + self.tabs.len() - 1) % self.tabs.len());
                    }
                }
                n if (30..36).contains(&n) => {
                    self.sel_mode = [
                        SelMode::Pan,
                        SelMode::Rect,
                        SelMode::Oval,
                        SelMode::Freehand,
                        SelMode::Freehand2,
                        SelMode::RoundRect,
                    ][n - 30];
                    self.invalidate();
                }
                _ => {}
            }
        }
    }

    pub(super) fn toolbar_click(&mut self, x: i32, y: i32) {
        if self.tab_click(x, y) {
            return;
        }
        match Self::toolbar_hit(x, y) {
            Some(0) => self.save_png(),
            Some(1) => self.print_image(),
            Some(2) => self.open_draw(),
            Some(3) => {
                self.copy_selection(false);
            }
            Some(4) => {
                self.copy_selection(true);
            }
            Some(5) => self.paste_clipboard(),
            Some(6) => {
                self.closed = true;
                unsafe { DestroyWindow(self.hwnd) };
            }
            Some(7) => self.crop_selection(),
            Some(8) => self.delete_selection(),
            Some(9) => self.selection_menu(),
            Some(10) => self.select_all(),
            Some(11) => self.zoom_to(self.zoom / 1.25),
            Some(12) => self.zoom_to(self.zoom * 1.25),
            Some(13) => self.fit_to_window(),
            Some(14) => self.actual_size(),
            Some(15) => self.fit_to_width(),
            _ => {}
        }
    }

    pub(super) fn selection_menu(&mut self) {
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
            if (300..306).contains(&cmd) {
                self.sel_mode = [
                    SelMode::Pan,
                    SelMode::Rect,
                    SelMode::Oval,
                    SelMode::Freehand,
                    SelMode::Freehand2,
                    SelMode::RoundRect,
                ][(cmd - 300) as usize];
                self.invalidate();
            }
        }
    }
}
