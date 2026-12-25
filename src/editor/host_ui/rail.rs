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
        let active = tool.map(|t| self.board.tool == t);

        // Hover tooltip: DFM Hint vocabulary + shortcut + the honest
        // gesture description. Accessible name stays concise and localized.
        let (a11y_label, tip) = match item {
            Tool(t) => {
                let sc = t.shortcut();
                let sc_tip = if sc.is_empty() {
                    String::new()
                } else {
                    format!("  [{sc}]")
                };
                let label = if sc.is_empty() {
                    t.short_name().to_string()
                } else {
                    format!("{} [{sc}]", t.short_name())
                };
                let tip = if t.implemented() {
                    format!("{} — {}{}", t.short_name(), t.tooltip(), sc_tip)
                } else {
                    format!(
                        "{} — {}",
                        t.short_name(),
                        crate::i18n::t("tool.tip.unimplemented")
                    )
                };
                (label, tip)
            }
            InsertImage => {
                let s = crate::i18n::t("rail.insert_image");
                (s.to_string(), s.to_string())
            }
            ExpandCanvas => {
                let s = crate::i18n::t("rail.expand_canvas");
                (s.to_string(), s.to_string())
            }
            Delete => {
                let s = crate::i18n::t("rail.delete");
                (s.to_string(), s.to_string())
            }
            Undo => {
                let s = crate::i18n::t("rail.undo");
                (s.to_string(), s.to_string())
            }
            Redo => {
                let s = crate::i18n::t("rail.redo");
                (s.to_string(), s.to_string())
            }
            ZoomIn => {
                let s = crate::i18n::t("rail.zoom_in");
                (s.to_string(), s.to_string())
            }
            ActualSize => {
                let s = crate::i18n::t("rail.actual_size");
                (s.to_string(), s.to_string())
            }
            Fit => {
                let s = crate::i18n::t("rail.fit");
                (s.to_string(), s.to_string())
            }
        };

        let resp = accessible_icon_button(
            ui,
            rect,
            ui.scope_id().with(("rail", idx)),
            item,
            &a11y_label,
            &tip,
            enabled,
            active,
        );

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
            request = Some(true);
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
            request = Some(false);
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

/// Shared accessible icon button for the left tool rail. Paints hover,
/// pressed, and active states plus the vector icon, attaches `widget_info`
/// (Button role, localized name, enabled state, and toggled state for tools),
/// and routes the hover tooltip through `widget_tooltip`.
#[allow(clippy::too_many_arguments)]
fn accessible_icon_button(
    ui: &mut Ui,
    rect: Rect,
    id: egui::Id,
    item: RailItem,
    label: &str,
    tip: &str,
    enabled: bool,
    active: Option<bool>,
) -> egui::Response {
    let resp = ui.interact(rect, id, Sense::click());
    let is_active = active.unwrap_or(false);
    let hovered = resp.hovered() && enabled;
    let pressed = resp.is_pointer_button_down_on() && enabled;

    let p = ui.painter();
    if is_active {
        p.rect_filled(rect, 2.0, ui.visuals().selection.bg_fill);
    } else if pressed {
        p.rect_filled(rect, 2.0, PRESSED);
    } else if hovered {
        p.rect_filled(rect, 2.0, HOVER);
    }

    let color = if !enabled {
        DISABLED
    } else if is_active {
        Color32::WHITE
    } else {
        Color32::from_rgb(0x30, 0x30, 0x30)
    };
    paint_icon(ui.painter(), rect, item, color);

    resp.widget_info(|| match active {
        Some(selected) => egui::WidgetInfo::selected(egui::Role::Button, enabled, selected, label),
        None => egui::WidgetInfo::labeled(egui::Role::Button, enabled, label),
    });

    widget_tooltip(ui, &resp, tip, rect);
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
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
