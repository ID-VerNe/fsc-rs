use super::icons::paint_icon;
use super::*;

impl Page {
    pub(super) fn tool_rail(&mut self, ui: &mut Ui, rect: Rect) {
        let p = ui.painter();
        p.rect_filled(rect, 0.0, RAIL_BG);
        p.line_segment(
            [
                egui::pos2(rect.max.x - 1.0, rect.min.y),
                egui::pos2(rect.max.x - 1.0, rect.max.y),
            ],
            Stroke::new(1.0, BORDER),
        );

        let btn = rail_button(self.icon_size);
        let cols = rail_columns(self.icon_size);
        let gap = 2.0;
        let mut total_h = 5.0;
        for group in RAIL {
            let rows = group.len().div_ceil(cols);
            total_h += rows as f32 * (btn + gap) + 5.0;
        }
        let scroll_bounds = Rect::from_min_max(rect.min, egui::pos2(rect.max.x - 1.0, rect.max.y));
        let mut rail_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(scroll_bounds)
                .layout(egui::Layout::top_down(egui::Align::LEFT)),
        );
        egui::ScrollArea::vertical()
            .id_salt("draw_tool_rail")
            .auto_shrink([false, false])
            .show(&mut rail_ui, |ui| {
                let (content_rect, _) = ui.allocate_exact_size(
                    egui::vec2(scroll_bounds.width().max(1.0), total_h),
                    Sense::hover(),
                );
                let mut y = content_rect.min.y + 5.0;
                let mut idx = 0usize;
                for group in RAIL {
                    let rows = group.len().div_ceil(cols);
                    for (i, item) in group.iter().enumerate() {
                        let col = i % cols;
                        let row = i / cols;
                        let r = Rect::from_min_size(
                            egui::pos2(
                                content_rect.min.x + 3.0 + col as f32 * (btn + gap),
                                y + row as f32 * (btn + gap),
                            ),
                            egui::vec2(btn, btn),
                        );
                        self.rail_button(ui, r, *item, idx);
                        idx += 1;
                    }
                    y += rows as f32 * (btn + gap);
                    let sep_y = y + 1.0;
                    ui.painter().line_segment(
                        [
                            egui::pos2(content_rect.min.x + 4.0, sep_y),
                            egui::pos2(content_rect.max.x - 4.0, sep_y),
                        ],
                        Stroke::new(1.0, Color32::from_rgb(0xD0, 0xD0, 0xD0)),
                    );
                    y += 5.0;
                }
            });
    }

    fn rail_button(&mut self, ui: &mut Ui, rect: Rect, item: RailItem, idx: usize) {
        let tool = match item {
            Tool(t) => Some(t),
            _ => None,
        };
        let enabled = match item {
            Tool(t) => t.implemented(),
            Delete => !self.board.selected.is_empty(),
            Undo => self.board.can_undo(),
            Redo => self.board.can_redo(),
            _ => true,
        };
        let active = tool.map(|t| self.board.tool == t).unwrap_or(false);

        let resp = ui.interact(rect, ui.scope_id().with(("rail", idx)), Sense::click());
        if resp.has_focus() {
            ui.scroll_to_rect(rect, None);
        }
        let hovered = resp.hovered() && enabled;
        let pressed = resp.is_pointer_button_down_on() && enabled;

        let p = ui.painter();
        if active {
            p.rect_filled(rect, 2.0, ui.visuals().selection.bg_fill);
        } else if pressed {
            p.rect_filled(rect, 2.0, PRESSED);
        } else if hovered {
            p.rect_filled(rect, 2.0, HOVER);
        }

        let color = if !enabled {
            DISABLED
        } else if active {
            Color32::WHITE
        } else {
            Color32::from_rgb(0x30, 0x30, 0x30)
        };
        paint_icon(ui.painter(), rect, item, color);

        // Hover tooltip: DFM Hint vocabulary + shortcut + the honest
        // gesture description.
        let tip = match item {
            Tool(t) => {
                let sc = t.shortcut();
                let sc = if sc.is_empty() {
                    String::new()
                } else {
                    format!("  [{sc}]")
                };
                if t.implemented() {
                    format!("{} — {}{}", t.short_name(), t.tooltip(), sc)
                } else {
                    format!(
                        "{} — {}",
                        t.short_name(),
                        crate::i18n::t("tool.tip.unimplemented")
                    )
                }
            }
            InsertImage => crate::i18n::t("rail.insert_image").into(),
            ExpandCanvas => crate::i18n::t("rail.expand_canvas").into(),
            Delete => crate::i18n::t("rail.delete").into(),
            Undo => crate::i18n::t("rail.undo").into(),
            Redo => crate::i18n::t("rail.redo").into(),
            ZoomIn => crate::i18n::t("rail.zoom_in").into(),
            ActualSize => crate::i18n::t("rail.actual_size").into(),
            Fit => crate::i18n::t("rail.fit").into(),
        };
        widget_tooltip(ui, &resp, &tip, rect);
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        // Trace contract: tools keep their old `label()` ids so the e2e
        // harness can keep addressing them by name. Only visible scrolled
        // rectangles are emitted so off-screen coordinates are not reported.
        if self.trace_io && ui.is_rect_visible(rect) {
            let vis = rect.intersect(ui.clip_rect());
            if let Some(t) = tool {
                eprintln!(
                    "[draw] btn {} {:.2} {:.2} {:.2} {:.2}",
                    t.label(),
                    vis.min.x,
                    vis.min.y,
                    vis.max.x,
                    vis.max.y
                );
            } else {
                let name = match item {
                    InsertImage => "Insert Image",
                    ExpandCanvas => "Expand Canvas",
                    Delete => "Delete",
                    Undo => "Undo",
                    Redo => "Redo",
                    ZoomIn => "Zoom In",
                    ActualSize => "Actual Size",
                    Fit => "Fit",
                    Tool(_) => unreachable!(),
                };
                eprintln!(
                    "[draw] btn {name} {:.2} {:.2} {:.2} {:.2}",
                    vis.min.x, vis.min.y, vis.max.x, vis.max.y
                );
            }
        }

        if resp.clicked() && enabled {
            match item {
                Tool(t) => {
                    if self.trace_io {
                        eprintln!("[draw] tool -> {}", t.label());
                    }
                    self.board.set_tool(t);
                }
                InsertImage => self.insert_image(),
                ExpandCanvas => self.show_expand = !self.show_expand,
                Delete => {
                    self.board.delete_selected();
                    self.mark_annot_dirty();
                }
                Undo => {
                    self.board.undo_step();
                    self.sync_base_dimensions();
                    self.mark_annot_dirty();
                }
                Redo => {
                    self.board.redo_step();
                    self.sync_base_dimensions();
                    self.mark_annot_dirty();
                }
                ZoomIn => {
                    self.board.zoom_to((self.board.zoom * 1.25).min(1600.0));
                }
                ActualSize => self.board.zoom_to(100.0),
                Fit => {
                    if let Some((aw, ah)) = self.active_size() {
                        self.board.fit(aw as u32, ah as u32, self.canvas_size);
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // right action column
    // ------------------------------------------------------------------

    pub(super) fn action_column(&mut self, ui: &mut Ui, rect: Rect) -> Option<bool> {
        let p = ui.painter();
        p.rect_filled(rect, 0.0, PANEL_BG);
        p.line_segment(
            [
                egui::pos2(rect.min.x, rect.min.y),
                egui::pos2(rect.min.x, rect.max.y),
            ],
            Stroke::new(1.0, BORDER),
        );

        let mut request = None;
        let s = self.ui_text_scale.clamp(1.0, 2.0);
        let inner = Rect::from_min_max(
            egui::pos2(rect.min.x + ACTION_INSET_X, rect.min.y + ACTION_INSET_Y),
            egui::pos2(rect.max.x - 8.0, rect.max.y - ACTION_INSET_Y),
        );
        let mut col = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(egui::Layout::top_down(egui::Align::LEFT)),
        );
        egui::ScrollArea::vertical()
            .id_salt("draw_action_column")
            .auto_shrink([false, false])
            .show(&mut col, |col| {
                let avail_w = col.available_width().max(ACTION_BTN_W);
                let ok_w = (ACTION_BTN_W * s).min(avail_w);
                let wide_w = (120.0 * s).min(avail_w);

                col.add_space(OK_TOP - ACTION_INSET_Y);
                let ok = egui::Button::new(
                    RichText::new(crate::i18n::t("draw.ok"))
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(ACCENT)
                .corner_radius(2.0);
                let ok_resp = col.add_sized([ok_w, OK_H * s], ok);
                widget_tooltip(col, &ok_resp, crate::i18n::t("draw.ok_tip"), ok_resp.rect);
                if ok_resp.clicked() {
                    request = Some(true);
                }
                col.add_space(OK_CANCEL_GAP);
                let cancel_resp = col.add_sized(
                    [ok_w, CANCEL_H * s],
                    egui::Button::new(crate::i18n::t("draw.cancel")),
                );
                widget_tooltip(
                    col,
                    &cancel_resp,
                    crate::i18n::t("draw.cancel_tip"),
                    cancel_resp.rect,
                );
                if cancel_resp.clicked() {
                    request = Some(false);
                }

                col.add_space(10.0);
                let save_as_resp = col.add_sized(
                    [wide_w, 22.0 * s],
                    egui::Button::new(crate::i18n::t("menu.save_as")),
                );
                widget_tooltip(
                    col,
                    &save_as_resp,
                    crate::i18n::t("menu.save_as"),
                    save_as_resp.rect,
                );
                if save_as_resp.clicked() {
                    self.request_save();
                }
                col.add_space(4.0);
                let copy_clip_resp = col.add_sized(
                    [wide_w, 22.0 * s],
                    egui::Button::new(crate::i18n::t("tray.copy_clipboard")),
                );
                widget_tooltip(
                    col,
                    &copy_clip_resp,
                    crate::i18n::t("tray.copy_clipboard"),
                    copy_clip_resp.rect,
                );
                if copy_clip_resp.clicked() {
                    self.copy_to_clipboard();
                }

                col.add_space(10.0);
                col.separator();
                col.add_space(6.0);
                col.label(
                    RichText::new(crate::i18n::t("draw.text_scale"))
                        .small()
                        .color(MUTED),
                );
                let mut pct = (self.ui_text_scale * 100.0).round() as u32;
                let scale_resp = col.add(
                    egui::Slider::new(&mut pct, 100..=200)
                        .step_by(5.0)
                        .suffix("%"),
                );
                widget_tooltip(
                    col,
                    &scale_resp,
                    crate::i18n::t("draw.text_scale_tip"),
                    scale_resp.rect,
                );
                if scale_resp.changed() {
                    self.ui_text_scale = (pct as f32 / 100.0).clamp(1.0, 2.0);
                }

                col.add_space(8.0);
                col.separator();
                col.add_space(6.0);
                col.label(
                    RichText::new(crate::i18n::t("draw.col_image"))
                        .small()
                        .color(MUTED),
                );
                let (iw, ih) = self.active_size().unwrap_or((0, 0));
                col.label(
                    crate::i18n::t("draw.dimensions")
                        .replace("{w}", &iw.to_string())
                        .replace("{h}", &ih.to_string()),
                );
                col.add_space(6.0);
                col.label(
                    RichText::new(crate::i18n::t("draw.col_objects"))
                        .small()
                        .color(MUTED),
                );
                col.label(format!("{}", self.board.objects.len()));
                col.label(
                    RichText::new(crate::i18n::t("draw.col_selection"))
                        .small()
                        .color(MUTED),
                );
                col.label(if self.board.selected.is_empty() {
                    "—".to_string()
                } else {
                    crate::i18n::t("draw.object_count")
                        .replace("{n}", &self.board.selected.len().to_string())
                });
                col.add_space(8.0);
                col.separator();
                col.add_space(4.0);
                col.label(
                    RichText::new(crate::i18n::t("draw.col_insert"))
                        .small()
                        .color(MUTED),
                );
                let emoji_resp = col.add_sized(
                    [wide_w, 22.0 * s],
                    egui::Button::new(crate::i18n::t("draw.emoji_btn")),
                );
                widget_tooltip(
                    col,
                    &emoji_resp,
                    crate::i18n::t("draw.emoji_tip"),
                    emoji_resp.rect,
                );
                if emoji_resp.clicked() {
                    self.emoji_picker = !self.emoji_picker;
                }
                let cursor_resp = col.add_sized(
                    [wide_w, 22.0 * s],
                    egui::Button::new(crate::i18n::t("draw.cursor_btn")),
                );
                widget_tooltip(
                    col,
                    &cursor_resp,
                    crate::i18n::t("draw.cursor_tip"),
                    cursor_resp.rect,
                );
                if cursor_resp.clicked() {
                    self.cursor_picker = !self.cursor_picker;
                }

                // One-shot status strip (issue #48): the save result — the written
                // path, or a cancelled save — is echoed here instead of staying a
                // write-only string. Existing copy/cut/paste/flatten messages share
                // the same strip.
                if !self.status.is_empty() {
                    col.add_space(8.0);
                    col.separator();
                    col.label(RichText::new(&self.status).small().color(MUTED));
                }
            });

        // DFM keeps zoom controls in the left rail (`BntZoomIn` at 3,457,
        // `BntFit` at 3,487); the action column only carries OK/Cancel and
        // the read-only summary, so it ends above the full-width PagesPanel.

        request
    }

    // ------------------------------------------------------------------
    // canvas
    // ------------------------------------------------------------------
}

/// F-key + Ctrl bindings (DFM Hint suffixes). A physical slot maps to at
/// most one tool; the uniqueness/coverage tests below guard this table.
pub(super) const SHORTCUT_BINDINGS: [(egui::Key, bool, Tool); 23] = [
    (egui::Key::F1, false, Tool::Select),
    (egui::Key::F2, false, Tool::SelectImage),
    (egui::Key::F3, false, Tool::TextRectBox),
    (egui::Key::F3, true, Tool::TextOvalBox),
    (egui::Key::F4, false, Tool::Text),
    (egui::Key::F5, false, Tool::Number),
    (egui::Key::F6, false, Tool::Line),
    (egui::Key::F6, true, Tool::Line2),
    (egui::Key::F7, false, Tool::Polyline),
    (egui::Key::F7, true, Tool::Eraser),
    (egui::Key::F8, false, Tool::PLine),
    (egui::Key::F8, true, Tool::Polygon),
    (egui::Key::F9, false, Tool::Rectangle1),
    (egui::Key::F9, true, Tool::Rectangle2),
    (egui::Key::F10, false, Tool::Ellipse1),
    (egui::Key::F10, true, Tool::Ellipse2),
    (egui::Key::F11, false, Tool::LMarker),
    (egui::Key::F12, false, Tool::Marker),
    // Issue #54: the five previously unbound tools. Slots below are the Ctrl
    // halves of F-keys whose plain half and paired Ctrl half were both free;
    // Ctrl+F5 is intentionally left spare.
    (egui::Key::F1, true, Tool::LLine),
    (egui::Key::F2, true, Tool::FloodFill),
    (egui::Key::F4, true, Tool::Blur),
    (egui::Key::F11, true, Tool::Bracket),
    (egui::Key::F12, true, Tool::Magnifier),
];

/// Map an F-key + Ctrl to a tool (DFM Hint suffixes).
pub(super) fn shortcut_tool(key: egui::Key, ctrl: bool) -> Option<Tool> {
    SHORTCUT_BINDINGS
        .iter()
        .find(|(k, c, _)| *k == key && *c == ctrl)
        .map(|(_, _, t)| *t)
}

// ----------------------------------------------------------------------
// icons: vector approximations of the DFM PNG bitmaps (no image assets
