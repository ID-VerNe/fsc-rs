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
        let mut y = rect.min.y + 5.0;
        let mut idx = 0usize;
        for group in RAIL {
            let rows = group.len().div_ceil(cols);
            for (i, item) in group.iter().enumerate() {
                let col = i % cols;
                let row = i / cols;
                let r = Rect::from_min_size(
                    egui::pos2(
                        rect.min.x + 3.0 + col as f32 * (btn + gap),
                        y + row as f32 * (btn + gap),
                    ),
                    egui::vec2(btn, btn),
                );
                if r.max.y > rect.max.y - 4.0 {
                    break;
                }
                self.rail_button(ui, r, *item, idx);
                idx += 1;
            }
            y += rows as f32 * (btn + gap);
            let sep_y = y + 1.0;
            if sep_y < rect.max.y - 4.0 {
                ui.painter().line_segment(
                    [
                        egui::pos2(rect.min.x + 4.0, sep_y),
                        egui::pos2(rect.max.x - 5.0, sep_y),
                    ],
                    Stroke::new(1.0, Color32::from_rgb(0xD0, 0xD0, 0xD0)),
                );
            }
            y += 5.0;
        }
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
                let sc = shortcut_label(t).unwrap_or_default();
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
            ZoomOut => crate::i18n::t("rail.zoom_out").into(),
            ActualSize => crate::i18n::t("rail.actual_size").into(),
            Fit => crate::i18n::t("rail.fit").into(),
        };
        widget_tooltip(ui, &resp, &tip, rect);
        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        // Trace contract: tools keep their old `label()` ids so the e2e
        // harness can keep addressing them by name.
        if self.trace_io {
            if let Some(t) = tool {
                eprintln!(
                    "[draw] btn {} {:.2} {:.2} {:.2} {:.2}",
                    t.label(),
                    rect.min.x,
                    rect.min.y,
                    rect.max.x,
                    rect.max.y
                );
            } else {
                let name = match item {
                    InsertImage => "Insert Image",
                    ExpandCanvas => "Expand Canvas",
                    Delete => "Delete",
                    Undo => "Undo",
                    Redo => "Redo",
                    ZoomIn => "Zoom In",
                    ZoomOut => "Zoom Out",
                    ActualSize => "Actual Size",
                    Fit => "Fit",
                    Tool(_) => unreachable!(),
                };
                eprintln!(
                    "[draw] btn {name} {:.2} {:.2} {:.2} {:.2}",
                    rect.min.x, rect.min.y, rect.max.x, rect.max.y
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
                ZoomIn => self.zoom_step_center(1),
                ZoomOut => self.zoom_step_center(-1),
                ActualSize => self.zoom_actual_size(),
                Fit => self.fit_to_canvas(),
            }
        }
    }

    // ------------------------------------------------------------------
    // right action column
    // ------------------------------------------------------------------

    pub(super) fn action_column(&mut self, ui: &mut Ui, rect: Rect) -> Option<DrawAction> {
        let p = ui.painter();
        p.rect_filled(rect, 0.0, PANEL_BG);
        p.line_segment(
            [
                egui::pos2(rect.min.x, rect.min.y),
                egui::pos2(rect.min.x, rect.max.y),
            ],
            Stroke::new(1.0, BORDER),
        );

        let mut request: Option<DrawAction> = None;
        let inner = Rect::from_min_max(
            egui::pos2(rect.min.x + ACTION_INSET_X, rect.min.y + ACTION_INSET_Y),
            egui::pos2(rect.max.x - 8.0, rect.max.y - ACTION_INSET_Y),
        );
        let mut col = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(egui::Layout::top_down(egui::Align::LEFT)),
        );
        col.add_space(OK_TOP - ACTION_INSET_Y);
        if self.launch_mode == LaunchMode::DirectDraw {
            let copy_primary = !self.direct_preview_in_editor;
            let copy_btn = if copy_primary {
                egui::Button::new(
                    RichText::new(crate::i18n::t("draw.copy_btn"))
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(ACCENT)
                .corner_radius(2.0)
            } else {
                egui::Button::new(crate::i18n::t("draw.copy_btn"))
            };
            let copy_resp = col.add_sized([120.0, 26.0], copy_btn);
            widget_tooltip(
                &col,
                &copy_resp,
                crate::i18n::t("draw.copy_tip"),
                copy_resp.rect,
            );
            if copy_resp.clicked() {
                request = Some(DrawAction::CopyAndClose);
            }
            col.add_space(4.0);

            let save_resp = col.add_sized(
                [120.0, 24.0],
                egui::Button::new(crate::i18n::t("draw.save_btn")),
            );
            widget_tooltip(
                &col,
                &save_resp,
                crate::i18n::t("draw.save_tip"),
                save_resp.rect,
            );
            if save_resp.clicked() {
                request = Some(DrawAction::SaveAndClose);
            }
            col.add_space(4.0);

            let preview_btn = if !copy_primary {
                egui::Button::new(
                    RichText::new(crate::i18n::t("draw.preview_btn"))
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(ACCENT)
                .corner_radius(2.0)
            } else {
                egui::Button::new(crate::i18n::t("draw.preview_btn"))
            };
            let preview_resp = col.add_sized([120.0, 24.0], preview_btn);
            widget_tooltip(
                &col,
                &preview_resp,
                crate::i18n::t("draw.preview_tip"),
                preview_resp.rect,
            );
            if preview_resp.clicked() {
                request = Some(DrawAction::PreviewAndClose);
            }
            col.add_space(OK_CANCEL_GAP);

            let cancel_resp = col.add_sized(
                [120.0, CANCEL_H],
                egui::Button::new(crate::i18n::t("draw.cancel")),
            );
            widget_tooltip(
                &col,
                &cancel_resp,
                crate::i18n::t("draw.cancel_tip"),
                cancel_resp.rect,
            );
            if cancel_resp.clicked() {
                request = Some(DrawAction::Cancel);
            }
        } else {
            let ok = egui::Button::new(
                RichText::new(crate::i18n::t("draw.ok"))
                    .strong()
                    .color(Color32::WHITE),
            )
            .fill(ACCENT)
            .corner_radius(2.0);
            let ok_resp = col.add_sized([ACTION_BTN_W, OK_H], ok);
            widget_tooltip(&col, &ok_resp, crate::i18n::t("draw.ok_tip"), ok_resp.rect);
            if ok_resp.clicked() {
                request = Some(DrawAction::Accept);
            }
            col.add_space(OK_CANCEL_GAP);
            let cancel_resp = col.add_sized(
                [ACTION_BTN_W, CANCEL_H],
                egui::Button::new(crate::i18n::t("draw.cancel")),
            );
            widget_tooltip(
                &col,
                &cancel_resp,
                crate::i18n::t("draw.cancel_tip"),
                cancel_resp.rect,
            );
            if cancel_resp.clicked() {
                request = Some(DrawAction::Cancel);
            }

            col.add_space(10.0);
            let save_as_resp = col.add_sized(
                [120.0, 22.0],
                egui::Button::new(crate::i18n::t("menu.save_as")),
            );
            widget_tooltip(
                &col,
                &save_as_resp,
                crate::i18n::t("menu.save_as"),
                save_as_resp.rect,
            );
            if save_as_resp.clicked() {
                self.request_save();
                col.ctx().request_repaint();
            }
            col.add_space(4.0);
            let copy_clip_resp = col.add_sized(
                [120.0, 22.0],
                egui::Button::new(crate::i18n::t("tray.copy_clipboard")),
            );
            widget_tooltip(
                &col,
                &copy_clip_resp,
                crate::i18n::t("tray.copy_clipboard"),
                copy_clip_resp.rect,
            );
            if copy_clip_resp.clicked() {
                self.copy_to_clipboard();
            }
        }

        col.add_space(10.0);
        col.separator();
        col.add_space(6.0);
        col.label(
            RichText::new(crate::i18n::t("draw.col_image"))
                .size(10.0)
                .color(MUTED),
        );
        let (iw, ih) = self.active_size().unwrap_or((0, 0));
        col.label(
            RichText::new(
                crate::i18n::t("draw.dimensions")
                    .replace("{w}", &iw.to_string())
                    .replace("{h}", &ih.to_string()),
            )
            .size(11.0),
        );
        col.add_space(6.0);
        col.label(
            RichText::new(crate::i18n::t("draw.col_zoom"))
                .size(10.0)
                .color(MUTED),
        );
        let zoom_text = if self.board.fit {
            format!(
                "{:.0}%  ({})",
                self.board.zoom,
                crate::i18n::t("draw.zoom_fit")
            )
        } else {
            format!("{:.0}%", self.board.zoom)
        };
        col.label(RichText::new(zoom_text).size(11.0));
        col.add_space(6.0);
        col.label(
            RichText::new(crate::i18n::t("draw.col_objects"))
                .size(10.0)
                .color(MUTED),
        );
        col.label(RichText::new(format!("{}", self.board.objects.len())).size(11.0));
        col.label(
            RichText::new(crate::i18n::t("draw.col_selection"))
                .size(10.0)
                .color(MUTED),
        );
        col.label(
            RichText::new(if self.board.selected.is_empty() {
                "—".to_string()
            } else {
                crate::i18n::t("draw.object_count")
                    .replace("{n}", &self.board.selected.len().to_string())
            })
            .size(11.0),
        );
        col.add_space(8.0);
        col.separator();
        col.add_space(4.0);
        col.label(
            RichText::new(crate::i18n::t("draw.col_insert"))
                .size(10.0)
                .color(MUTED),
        );
        let emoji_resp = col.add_sized(
            [120.0, 22.0],
            egui::Button::new(crate::i18n::t("draw.emoji_btn")),
        );
        widget_tooltip(
            &col,
            &emoji_resp,
            crate::i18n::t("draw.emoji_tip"),
            emoji_resp.rect,
        );
        if emoji_resp.clicked() {
            self.emoji_picker = !self.emoji_picker;
        }
        let cursor_resp = col.add_sized(
            [120.0, 22.0],
            egui::Button::new(crate::i18n::t("draw.cursor_btn")),
        );
        widget_tooltip(
            &col,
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
            col.label(RichText::new(&self.status).size(10.0).color(MUTED));
        }

        // DFM keeps zoom controls in the left rail (`BntZoomIn` at 3,457,
        // `BntFit` at 3,487); the action column only carries OK/Cancel and
        // the read-only summary, so it ends above the full-width PagesPanel.

        request
    }

    // ------------------------------------------------------------------
    // canvas
    // ------------------------------------------------------------------
}

/// Left-hand-only tool shortcuts (desktop 单手左键位): every slot is a plain
/// or Ctrl-held key inside the letter rows and the number row, reachable with
/// the left hand alone. `Ctrl+` marks the second variant of a tool family
/// (e.g. `R` outline rect / `Ctrl+R` filled rect). A physical slot maps to at
/// most one tool; the tests below guard this table.
pub(super) const SHORTCUT_BINDINGS: [(egui::Key, bool, Tool); 23] = [
    // selection
    (egui::Key::V, false, Tool::Select),      // V = move / select
    (egui::Key::C, false, Tool::SelectImage), // C = crop / canvas selection
    // text & numbering
    (egui::Key::T, false, Tool::Text),        // T = text
    (egui::Key::W, false, Tool::TextRectBox), // W = 文本框
    (egui::Key::W, true, Tool::TextOvalBox),  // Ctrl+W = oval text box
    (egui::Key::S, false, Tool::Number),      // S = 数字 / stamp
    // lines & arrows
    (egui::Key::A, false, Tool::Line),     // A = arrow line
    (egui::Key::A, true, Tool::Line2),     // Ctrl+A = fancy line
    (egui::Key::X, false, Tool::LLine),    // X = 线 (xian)
    (egui::Key::Num2, false, Tool::PLine), // 2 = two-point arrow
    // shapes
    (egui::Key::R, false, Tool::Rectangle1), // R = rectangle
    (egui::Key::R, true, Tool::Rectangle2),  // Ctrl+R = filled rect
    (egui::Key::Q, false, Tool::Ellipse1),   // Q = 圈 (quan)
    (egui::Key::Q, true, Tool::Ellipse2),    // Ctrl+Q = filled ellipse
    (egui::Key::D, false, Tool::Polygon),    // D = 多边形 (duo)
    (egui::Key::D, true, Tool::Polyline),    // Ctrl+D = polygon outline
    // highlighters & pixel tools
    (egui::Key::G, false, Tool::Marker), // G = 高亮 (gao liang)
    (egui::Key::G, true, Tool::LMarker), // Ctrl+G = line marker
    (egui::Key::F, false, Tool::FloodFill), // F = fill
    (egui::Key::B, false, Tool::Blur),   // B = blur
    (egui::Key::E, false, Tool::Eraser), // E = eraser
    (egui::Key::Num3, false, Tool::Bracket), // 3 = bracket
    (egui::Key::Z, false, Tool::Magnifier), // Z = zoom / magnifier
];

/// Map a key + Ctrl to a tool (left-hand letter/number shortcuts).
pub(super) fn shortcut_tool(key: egui::Key, ctrl: bool) -> Option<Tool> {
    SHORTCUT_BINDINGS
        .iter()
        .find(|(k, c, _)| *k == key && *c == ctrl)
        .map(|(_, _, t)| *t)
}

/// Tooltip label for a tool's shortcut ("A", "Ctrl+R", "2", …), derived from
/// `SHORTCUT_BINDINGS` so the rail hint and the key handler cannot drift.
pub(super) fn shortcut_label(tool: Tool) -> Option<String> {
    SHORTCUT_BINDINGS
        .iter()
        .find(|(_, _, t)| *t == tool)
        .map(|(key, ctrl, _)| {
            let name = key.name();
            if *ctrl {
                format!("Ctrl+{name}")
            } else {
                name.to_string()
            }
        })
}

// ----------------------------------------------------------------------
// icons: vector approximations of the DFM PNG bitmaps (no image assets
