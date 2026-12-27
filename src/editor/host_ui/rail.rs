use super::icons::paint_icon;
use super::*;

impl Page {
    pub(super) fn tool_rail(&mut self, ui: &mut Ui, rect: Rect) {
        let pal = self.ui_palette;
        let p = ui.painter();
        p.rect_filled(rect, 0.0, pal.rail_bg.to_color32());
        p.line_segment(
            [
                egui::pos2(rect.max.x - 1.0, rect.min.y),
                egui::pos2(rect.max.x - 1.0, rect.max.y),
            ],
            Stroke::new(1.0, pal.border.to_color32()),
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
                        Stroke::new(1.0, pal.separator.to_color32()),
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
        let active = tool.map(|t| self.board.tool == t);

        // Hover tooltip: DFM Hint vocabulary + shortcut + the honest
        // gesture description. Accessible name stays concise and localized.
        let (a11y_label, tip) = match item {
            Tool(t) => {
                let sc = shortcut_label(t, self.single_key_shortcut_mode).unwrap_or_default();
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
            ZoomOut => {
                let s = crate::i18n::t("rail.zoom_out");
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
            self.ui_palette,
        );
        if resp.has_focus() {
            ui.scroll_to_rect(rect, None);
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
                    ZoomOut => "Zoom Out",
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

    pub(super) fn action_column(&mut self, ui: &mut Ui, rect: Rect) -> Option<bool> {
        let pal = self.ui_palette;
        let muted = pal.muted_text.to_color32();
        let p = ui.painter();
        p.rect_filled(rect, 0.0, pal.panel_bg.to_color32());
        p.line_segment(
            [
                egui::pos2(rect.min.x, rect.min.y),
                egui::pos2(rect.min.x, rect.max.y),
            ],
            Stroke::new(1.0, pal.border.to_color32()),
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
                        .color(pal.accent_fg.to_color32()),
                )
                .fill(pal.accent.to_color32())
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
                    [wide_w, (22.0 * s).max(crate::dpi::MIN_TARGET_F32)],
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
                    col.ctx().request_repaint();
                }
                col.add_space(4.0);
                let copy_clip_resp = col.add_sized(
                    [wide_w, (22.0 * s).max(crate::dpi::MIN_TARGET_F32)],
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
                        .color(muted),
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
                        .color(muted),
                );
                let (iw, ih) = self.active_size().unwrap_or((0, 0));
                col.label(
                    crate::i18n::t("draw.dimensions")
                        .replace("{w}", &iw.to_string())
                        .replace("{h}", &ih.to_string()),
                );
                col.add_space(6.0);
                col.label(
                    RichText::new(crate::i18n::t("draw.col_zoom"))
                        .small()
                        .color(muted),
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
                col.label(zoom_text);
                col.add_space(6.0);
                col.label(
                    RichText::new(crate::i18n::t("draw.col_objects"))
                        .small()
                        .color(muted),
                );
                col.label(format!("{}", self.board.objects.len()));
                col.label(
                    RichText::new(crate::i18n::t("draw.col_selection"))
                        .small()
                        .color(muted),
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
                        .color(muted),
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
                    col.label(RichText::new(&self.status).small().color(muted));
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
    pal: crate::theme::ThemePalette,
) -> egui::Response {
    let resp = ui.interact(rect, id, Sense::click());
    let is_active = active.unwrap_or(false);
    let hovered = resp.hovered() && enabled;
    let pressed = resp.is_pointer_button_down_on() && enabled;

    let p = ui.painter();
    if is_active {
        p.rect_filled(rect, 2.0, ui.visuals().selection.bg_fill);
    } else if pressed {
        p.rect_filled(rect, 2.0, pal.pressed_bg.to_color32());
        p.rect_stroke(
            rect,
            2.0,
            Stroke::new(1.0, pal.accent.to_color32()),
            StrokeKind::Inside,
        );
    } else if hovered {
        p.rect_filled(rect, 2.0, pal.hover_bg.to_color32());
        p.rect_stroke(
            rect,
            2.0,
            Stroke::new(1.0, pal.accent.to_color32()),
            StrokeKind::Inside,
        );
    }

    let color = if !enabled {
        pal.disabled.to_color32()
    } else if is_active {
        pal.accent_fg.to_color32()
    } else if pressed {
        pal.pressed_fg.to_color32()
    } else {
        pal.icon_fg.to_color32()
    };
    paint_icon(ui.painter(), rect, item, color);
    if resp.has_focus() {
        draw_focus_ring(ui.painter(), rect, 2.0);
    }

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

/// Map a key + modifiers to a tool under `mode` (WCAG 2.2 SC 2.1.4).
/// `Ctrl+` bindings stay active in all modes (without Alt); unmodified
/// single-character bindings follow `mode.matches_single_key(ctrl, alt)`.
pub(super) fn shortcut_tool(
    key: egui::Key,
    ctrl: bool,
    alt: bool,
    mode: crate::config::SingleKeyShortcutMode,
) -> Option<Tool> {
    SHORTCUT_BINDINGS
        .iter()
        .find(|(k, needs_ctrl, _)| {
            *k == key
                && if *needs_ctrl {
                    ctrl && !alt
                } else {
                    mode.matches_single_key(ctrl, alt)
                }
        })
        .map(|(_, _, t)| *t)
}

/// Tooltip label for a tool's shortcut ("A", "Alt+A", "Ctrl+R", "2", …),
/// derived from `SHORTCUT_BINDINGS` and `mode` so the rail hint and key
/// handler cannot drift.
pub(super) fn shortcut_label(
    tool: Tool,
    mode: crate::config::SingleKeyShortcutMode,
) -> Option<String> {
    SHORTCUT_BINDINGS
        .iter()
        .find(|(_, _, t)| *t == tool)
        .and_then(|(key, ctrl, _)| {
            let name = key.name();
            if *ctrl {
                Some(format!("Ctrl+{name}"))
            } else {
                match mode {
                    crate::config::SingleKeyShortcutMode::Enabled => Some(name.to_string()),
                    crate::config::SingleKeyShortcutMode::RequireAlt => Some(format!("Alt+{name}")),
                    crate::config::SingleKeyShortcutMode::Disabled => None,
                }
            }
        })
}

// ----------------------------------------------------------------------
// icons: vector approximations of the DFM PNG bitmaps (no image assets
