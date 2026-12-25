use super::*;

impl Page {
    fn current_page(&self) -> PageId {
        if self.board.selected.len() == 1 {
            if let Some(o) = self.board.objects.get(self.board.selected[0]) {
                return PageId::from_object(o);
            }
        }
        let page = PageId::from_tool(self.board.tool);
        if page == PageId::Step && self.board.option_badge().is_letter {
            return PageId::StepABC;
        }
        page
    }

    pub(super) fn option_panel(&mut self, ui: &mut Ui, rect: Rect, canvas_size: Vec2) {
        let page = self.current_page();
        let p = ui.painter();
        p.rect_filled(rect, 0.0, PAGE_BG);
        p.line_segment(
            [
                egui::pos2(rect.min.x, rect.min.y),
                egui::pos2(rect.max.x, rect.min.y),
            ],
            Stroke::new(1.0, BORDER),
        );

        // One visible tab, like `TTntPageControl` with TabVisible=false:
        // the active page's caption, then a scrollable content strip.
        let s = self.ui_text_scale.clamp(1.0, 2.0);
        let tab_h = (22.0 * s).min((rect.height() * 0.45).max(22.0));
        let tab_w = ((page.title().len() as f32 * 6.2 + 26.0) * s)
            .max(90.0 * s)
            .min(rect.width());
        let tab = Rect::from_min_max(rect.min, egui::pos2(rect.min.x + tab_w, rect.min.y + tab_h));
        p.rect_filled(tab, 0.0, Color32::WHITE);
        p.line_segment(
            [
                egui::pos2(tab.min.x, tab.max.y - 1.0),
                egui::pos2(tab.max.x, tab.max.y - 1.0),
            ],
            Stroke::new(1.0, ACCENT),
        );
        p.text(
            egui::pos2(tab.min.x + 10.0, tab.center().y),
            Align2::LEFT_CENTER,
            page.title(),
            FontId::proportional(10.5 * s),
            INK,
        );
        p.line_segment(
            [
                egui::pos2(rect.min.x, rect.min.y + tab_h),
                egui::pos2(rect.max.x, rect.min.y + tab_h),
            ],
            Stroke::new(1.0, BORDER),
        );

        let body = Rect::from_min_max(
            egui::pos2(rect.min.x + 8.0, (rect.min.y + tab_h + 3.0).min(rect.max.y)),
            egui::pos2(rect.max.x - 8.0, rect.max.y - 3.0),
        );
        let mut body_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(body)
                .layout(egui::Layout::top_down(egui::Align::LEFT)),
        );
        egui::ScrollArea::vertical()
            .id_salt("draw_option_body")
            .auto_shrink([false, false])
            .show(&mut body_ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(4.0 * s, 3.0 * s);
                    self.page_body(ui, page, canvas_size);
                });
            });
    }

    fn page_body(&mut self, ui: &mut Ui, page: PageId, canvas_size: Vec2) {
        match page {
            PageId::Ready => {
                let txt = crate::i18n::t("draw.ready_hint");
                ui.label(RichText::new(txt).color(MUTED));
            }
            PageId::TextBox | PageId::TextOval | PageId::TextPlain => self.text_page(ui, page),
            PageId::Step | PageId::StepABC => self.step_page(ui),
            PageId::Line | PageId::Pencil | PageId::LLine | PageId::PLine | PageId::FancyLine => {
                self.line_page(ui)
            }
            PageId::Rect | PageId::RectFill => self.shape_page(ui, true),
            PageId::Oval | PageId::OvalFill => self.shape_page(ui, false),
            PageId::Polygon => self.shape_page(ui, true),
            PageId::Image => self.image_page(ui),
            PageId::SelectCanvas => self.select_canvas_page(ui),
            PageId::Fill => self.fill_page(ui),
            PageId::Eraser => self.eraser_page(ui),
            PageId::Blur => self.blur_page(ui),
            PageId::Highlighter => self.highlighter_page(ui),
            PageId::LineHighlighter => self.line_highlighter_page(ui),
            PageId::Bracket => self.bracket_page(ui),
            PageId::Magnifier => self.magnifier_page(ui),
            PageId::Emoji => self.emoji_page(ui),
            PageId::Cursor => self.cursor_page(ui),
        }
        let _ = canvas_size;
    }

    /// DFM page 8: Color / Opacity / Shadow / Blur / Shape / Border /
    /// Indent / Pixelated.
    fn highlighter_page(&mut self, ui: &mut Ui) {
        let mut st = self.board.option_style();
        let before = st.clone();
        field(ui, crate::i18n::t("fld.color"));
        color_swatch(
            ui,
            st.fill.get_or_insert(Color32::YELLOW),
            "opt highlighter color",
        );
        field(ui, crate::i18n::t("fld.opacity"));
        let mut op = 100u8.saturating_sub(st.transparency);
        if ui
            .add(egui::Slider::new(&mut op, 0..=100).suffix("%"))
            .changed()
        {
            st.transparency = 100u8.saturating_sub(op);
        }
        field(ui, crate::i18n::t("fld.shape"));
        let shape = st.style_index & 0x03;
        for (label, v) in [("shape.rect", 0u32), ("shape.round", 1), ("shape.oval", 2)] {
            let label = crate::i18n::t(label);
            if ui.selectable_label(shape == v, label).clicked() {
                st.style_index = (st.style_index & !0x03) | v;
            }
        }
        field(ui, crate::i18n::t("fld.border"));
        let mut border = st.style_index & 0x10 != 0;
        if ui.checkbox(&mut border, crate::i18n::t("opt.on")).changed() {
            st.style_index ^= 0x10;
        }
        let mut indent = st.style_index & 0x20 != 0;
        if ui
            .checkbox(&mut indent, crate::i18n::t("opt.indent"))
            .changed()
        {
            st.style_index ^= 0x20;
        }
        let mut pixel = st.style_index & 0x40 != 0;
        if ui
            .checkbox(&mut pixel, crate::i18n::t("opt.pixel"))
            .changed()
        {
            st.style_index ^= 0x40;
        }
        ui.checkbox(&mut st.shadow.on, crate::i18n::t("fld.shadow"));
        if st != before {
            self.board.apply_option(&st);
            self.mark_annot_dirty();
        }
    }

    /// DFM page 10: Color / Width / Opacity / Flat-Round / Pixelated.
    fn line_highlighter_page(&mut self, ui: &mut Ui) {
        let mut st = self.board.option_style();
        let before = st.clone();
        field(ui, crate::i18n::t("fld.color"));
        color_swatch(ui, &mut st.pen_color, "opt line highlighter color");
        field(ui, crate::i18n::t("fld.width"));
        ui.add(
            egui::DragValue::new(&mut st.pen_width)
                .range(1.0..=60.0)
                .speed(0.5),
        );
        field(ui, crate::i18n::t("fld.opacity"));
        let mut op = 100u8.saturating_sub(st.transparency);
        if ui
            .add(egui::Slider::new(&mut op, 0..=100).suffix("%"))
            .changed()
        {
            st.transparency = 100u8.saturating_sub(op);
        }
        field(ui, crate::i18n::t("fld.shape"));
        for (label, bit) in [("shape.flat", 0u32), ("shape.round", 1)] {
            let label = crate::i18n::t(label);
            if ui
                .selectable_label(st.style_index & 1 == bit, label)
                .clicked()
            {
                st.style_index = (st.style_index & !1) | bit;
            }
        }
        let mut pixel = st.style_index & 0x40 != 0;
        if ui
            .checkbox(&mut pixel, crate::i18n::t("opt.pixel"))
            .changed()
        {
            st.style_index ^= 0x40;
        }
        ui.checkbox(&mut st.shadow.on, crate::i18n::t("fld.shadow"));
        if st != before {
            self.board.apply_option(&st);
            self.mark_annot_dirty();
        }
    }

    /// `BntBracket`: eight arm layouts, width and colour.
    fn bracket_page(&mut self, ui: &mut Ui) {
        let mut st = self.board.option_style();
        let before = st.clone();
        field(ui, crate::i18n::t("fld.color"));
        color_swatch(ui, &mut st.pen_color, "opt bracket color");
        field(ui, crate::i18n::t("fld.width"));
        ui.add(
            egui::DragValue::new(&mut st.pen_width)
                .range(0.0..=20.0)
                .speed(0.5),
        );
        field(ui, crate::i18n::t("fld.shape"));
        let label_keys = [
            "bracket.both",
            "bracket.left",
            "bracket.right",
            "bracket.top",
            "bracket.bottom",
            "bracket.corners",
            "bracket.topbot",
            "bracket.frame",
        ];
        egui::ComboBox::from_id_salt("bracket shape")
            .width(96.0)
            .selected_text(crate::i18n::t(label_keys[(st.style_index & 7) as usize]))
            .show_ui(ui, |ui| {
                for (i, key) in label_keys.iter().enumerate() {
                    let label = crate::i18n::t(key);
                    if ui
                        .selectable_label(st.style_index & 7 == i as u32, label)
                        .clicked()
                    {
                        st.style_index = (st.style_index & !7) | i as u32;
                    }
                }
            });
        if st != before {
            self.board.apply_option(&st);
            self.mark_annot_dirty();
        }
    }

    /// `BntMagnifier`: zoom step and lens shape.
    fn magnifier_page(&mut self, ui: &mut Ui) {
        let mut st = self.board.option_style();
        let before = st.clone();
        field(ui, crate::i18n::t("fld.zoom"));
        let zoom = 2.0 + (st.style_index & 0x0F) as f32 * 0.5;
        egui::ComboBox::from_id_salt("magnifier zoom")
            .width(70.0)
            .selected_text(format!("{zoom:.1}x"))
            .show_ui(ui, |ui| {
                for (i, z) in [2.0_f32, 2.5, 3.0, 3.5, 4.0].iter().enumerate() {
                    if ui
                        .selectable_label(st.style_index & 0x0F == i as u32, format!("{z:.1}x"))
                        .clicked()
                    {
                        st.style_index = (st.style_index & !0x0F) | i as u32;
                    }
                }
            });
        field(ui, crate::i18n::t("fld.lens"));
        for (label, oval) in [("shape.rect", false), ("shape.oval", true)] {
            let label = crate::i18n::t(label);
            let on = (st.style_index & 0x10 != 0) == oval;
            if ui.selectable_label(on, label).clicked() {
                st.style_index = if oval {
                    st.style_index | 0x10
                } else {
                    st.style_index & !0x10
                };
            }
        }
        field(ui, crate::i18n::t("fld.border"));
        color_swatch(ui, &mut st.pen_color, "opt magnifier border");
        if st != before {
            self.board.apply_option(&st);
            self.mark_annot_dirty();
        }
    }

    fn emoji_page(&mut self, ui: &mut Ui) {
        let mut st = self.board.option_style();
        let before = st.clone();
        field(ui, crate::i18n::t("fld.color"));
        color_swatch(ui, &mut st.pen_color, "opt emoji color");
        field(ui, crate::i18n::t("fld.size"));
        ui.add(
            egui::DragValue::new(&mut st.pen_width)
                .range(8.0..=256.0)
                .speed(1.0),
        );
        field(ui, crate::i18n::t("fld.opacity"));
        let mut op = 100u8.saturating_sub(st.transparency);
        if ui
            .add(egui::Slider::new(&mut op, 0..=100).suffix("%"))
            .changed()
        {
            st.transparency = 100u8.saturating_sub(op);
        }
        ui.checkbox(&mut st.shadow.on, crate::i18n::t("fld.shadow"));
        if ui.button(crate::i18n::t("draw.pick_emoji")).clicked() {
            self.emoji_picker = !self.emoji_picker;
        }
        if st != before {
            self.board.apply_option(&st);
            self.mark_annot_dirty();
        }
    }

    fn cursor_page(&mut self, ui: &mut Ui) {
        let mut st = self.board.option_style();
        let before = st.clone();
        field(ui, crate::i18n::t("fld.color"));
        color_swatch(ui, &mut st.pen_color, "opt cursor color");
        field(ui, crate::i18n::t("fld.size"));
        ui.add(
            egui::DragValue::new(&mut st.pen_width)
                .range(8.0..=256.0)
                .speed(1.0),
        );
        field(ui, crate::i18n::t("fld.opacity"));
        let mut op = 100u8.saturating_sub(st.transparency);
        if ui
            .add(egui::Slider::new(&mut op, 0..=100).suffix("%"))
            .changed()
        {
            st.transparency = 100u8.saturating_sub(op);
        }
        if ui.button(crate::i18n::t("draw.pick_cursor")).clicked() {
            self.cursor_picker = !self.cursor_picker;
        }
        if st != before {
            self.board.apply_option(&st);
            self.mark_annot_dirty();
        }
    }

    /// Shared Style block: Width / Color / Opacity / Dash / End / Fill /
    /// Outline / Shadow. `shape` and `line` decide which family rows are
    /// relevant; every row stays reachable for a selected object.
    fn style_block(
        &mut self,
        ui: &mut Ui,
        st: &mut model::Style,
        shape: bool,
        line: bool,
        with_fill: bool,
    ) {
        let mut changed = false;

        field(ui, crate::i18n::t("fld.width"));
        let width_resp = ui.add(
            egui::DragValue::new(&mut st.pen_width)
                .range(0.0..=60.0)
                .speed(0.5),
        );
        if self.trace_io {
            eprintln!(
                "[draw] opt opt width {:.2} {:.2} {:.2} {:.2}",
                width_resp.rect.min.x,
                width_resp.rect.min.y,
                width_resp.rect.max.x,
                width_resp.rect.max.y
            );
        }
        if width_resp.changed() {
            changed = true;
        }

        field(ui, crate::i18n::t("fld.color"));
        let pc_prev = st.pen_color;
        let mut pc = pc_prev;
        let sw = color_swatch(ui, &mut pc, "opt pen color");
        if self.trace_io {
            eprintln!(
                "[draw] opt opt color {:.2} {:.2} {:.2} {:.2}",
                sw.rect.min.x, sw.rect.min.y, sw.rect.max.x, sw.rect.max.y
            );
        }
        if pc != pc_prev {
            st.pen_color = pc;
            changed = true;
        }

        field(ui, crate::i18n::t("fld.opacity"));
        let mut tr = 100u8.saturating_sub(st.transparency);
        if ui
            .add(egui::Slider::new(&mut tr, 0..=100).suffix("%"))
            .changed()
        {
            st.transparency = 100u8.saturating_sub(tr);
            changed = true;
        }

        if line {
            field(ui, crate::i18n::t("fld.dash"));
            egui::ComboBox::from_id_salt("dash")
                .width(78.0)
                .selected_text(dash_label(st.dash))
                .show_ui(ui, |ui| {
                    for d in DASH_ORDER {
                        if ui.selectable_label(st.dash == d, dash_label(d)).clicked() {
                            st.dash = d;
                            changed = true;
                        }
                    }
                });
            field(ui, crate::i18n::t("fld.end"));
            egui::ComboBox::from_id_salt("end_style")
                .width(104.0)
                .selected_text(end_label(st.end_style))
                .show_ui(ui, |ui| {
                    for i in 0..10 {
                        if ui
                            .selectable_label(st.end_style == i, end_label(i))
                            .clicked()
                        {
                            st.end_style = i;
                            changed = true;
                        }
                    }
                });
        }

        if with_fill {
            field(ui, crate::i18n::t("fld.fill"));
            let mut solid = st.fill.is_some();
            if ui
                .checkbox(&mut solid, crate::i18n::t("opt.solid"))
                .changed()
            {
                st.fill = if solid {
                    Some(st.fill.unwrap_or(Color32::WHITE))
                } else {
                    None
                };
                changed = true;
            }
            if let Some(fill) = st.fill {
                let mut f = fill;
                color_swatch(ui, &mut f, "opt fill color");
                if f != fill {
                    st.fill = Some(f);
                    changed = true;
                }
            }
        }

        if shape {
            field(ui, crate::i18n::t("fld.outline"));
            if ui
                .add(egui::DragValue::new(&mut st.outline_width).range(0..=10))
                .changed()
            {
                changed = true;
            }
            if st.outline_width > 0 {
                let mut oc = st.outline_color;
                color_swatch(ui, &mut oc, "opt outline color");
                if oc != st.outline_color {
                    st.outline_color = oc;
                    changed = true;
                }
            }
            if ui
                .checkbox(&mut st.shadow.on, crate::i18n::t("fld.shadow"))
                .changed()
            {
                changed = true;
            }
            let shadow_btn = ui.small_button("…");
            widget_tooltip(
                ui,
                &shadow_btn,
                crate::i18n::t("dlg.shadow_options"),
                shadow_btn.rect,
            );
            if shadow_btn.clicked() {
                self.show_shadow = true;
            }
        }

        if changed {
            self.board.apply_option(st);
            self.mark_annot_dirty();
        }
    }

    fn line_page(&mut self, ui: &mut Ui) {
        let mut st = self.board.option_style();
        self.style_block(ui, &mut st, false, true, false);
    }

    fn shape_page(&mut self, ui: &mut Ui, _rect_shape: bool) {
        let mut st = self.board.option_style();
        self.style_block(ui, &mut st, true, false, true);
    }

    fn text_page(&mut self, ui: &mut Ui, page: PageId) {
        let oval = page == PageId::TextOval;
        let boxed = page != PageId::TextPlain;
        let mut ts = self.board.option_text();
        let before = ts.clone();
        let mut st = self.board.option_style();
        let style_before = st.clone();

        field(ui, crate::i18n::t("fld.color"));
        color_swatch(ui, &mut ts.color, "opt text color");

        field(ui, crate::i18n::t("fld.opacity"));
        let mut op = 100u8.saturating_sub(st.transparency);
        if ui
            .add(egui::Slider::new(&mut op, 0..=100).suffix("%"))
            .changed()
        {
            st.transparency = 100u8.saturating_sub(op);
        }

        if boxed && !oval {
            field(ui, crate::i18n::t("fld.bg"));
            ui.checkbox(&mut ts.bg, crate::i18n::t("fld.bg"));
            if ts.bg {
                color_swatch(ui, &mut ts.bg_color, "opt text bg color");
            }
        } else {
            // The oval box and plain text have no background option
            // (spec 07 §2.5 / §2.6).
            ts.bg = false;
        }

        field(ui, crate::i18n::t("fld.outline"));
        ui.add(
            egui::DragValue::new(&mut ts.outline_width)
                .range(0.0..=10.0)
                .speed(0.5),
        );
        if ts.outline_width > 0.0 {
            color_swatch(ui, &mut ts.outline_color, "opt text outline color");
        }

        field(ui, crate::i18n::t("fld.font"));
        let families: Vec<String> = ui.ctx().memory_mut(|m| {
            let slot = m
                .data
                .get_temp_mut_or_default::<Vec<String>>(egui::Id::unique("fsc-rs-font-families"));
            if slot.is_empty() {
                *slot = raster::font_families();
            }
            slot.clone()
        });
        let preview = if ts.font.is_empty() {
            crate::i18n::t("opt.default_font").to_string()
        } else {
            ts.font.clone()
        };
        egui::ComboBox::from_id_salt("text font family")
            .selected_text(preview)
            .width(110.0)
            .show_ui(ui, |ui| {
                for f in &families {
                    if ui.selectable_label(ts.font == *f, f).clicked() {
                        ts.font = f.clone();
                    }
                }
            });

        field(ui, crate::i18n::t("fld.size"));
        ui.add(
            egui::DragValue::new(&mut ts.size)
                .range(6.0..=96.0)
                .speed(1.0),
        );
        ui.checkbox(&mut ts.bold, RichText::new("B").strong());
        ui.checkbox(&mut ts.italic, RichText::new("I").italics());
        ui.checkbox(&mut ts.underline, RichText::new("U").underline());

        field(ui, crate::i18n::t("fld.align"));
        for (label, a) in [
            ("L", Align::Left),
            ("C", Align::Center),
            ("R", Align::Right),
        ] {
            if ui.selectable_label(ts.align == a, label).clicked() {
                ts.align = a;
            }
        }

        if boxed && !oval {
            field(ui, crate::i18n::t("fld.round"));
            ui.add(
                egui::DragValue::new(&mut ts.round)
                    .range(0.0..=40.0)
                    .speed(0.5),
            );
        }

        field(ui, crate::i18n::t("fld.spacing"));
        ui.add(
            egui::DragValue::new(&mut ts.line_spacing)
                .range(0.0..=60.0)
                .speed(0.5),
        );
        field(ui, crate::i18n::t("fld.letter"));
        ui.add(
            egui::DragValue::new(&mut ts.letter_spacing)
                .range(-5.0..=20.0)
                .speed(0.5),
        );

        if ts != before {
            self.board.apply_text_option(&ts);
            self.mark_annot_dirty();
        }
        if st != style_before {
            self.board.apply_option(&st);
            self.mark_annot_dirty();
        }
    }

    fn step_page(&mut self, ui: &mut Ui) {
        let mut bs = self.board.option_badge();
        let before = bs.clone();

        if ui.selectable_label(!bs.is_letter, "123").clicked() {
            bs.is_letter = false;
        }
        if ui.selectable_label(bs.is_letter, "ABC").clicked() {
            bs.is_letter = true;
        }
        if bs.is_letter {
            field(ui, crate::i18n::t("fld.letter"));
            let mut v = step_letter_to_index(bs.letter);
            let drag = egui::DragValue::new(&mut v)
                .range(0..=25)
                .custom_formatter(|n, _| {
                    step_index_to_letter(n.round().clamp(0.0, 25.0) as u32).to_string()
                })
                .custom_parser(|s| {
                    let ch = s.trim().chars().next()?;
                    if ch.is_ascii_alphabetic() {
                        Some(step_letter_to_index(ch) as f64)
                    } else {
                        s.trim().parse::<f64>().ok()
                    }
                });
            if ui.add(drag).changed() {
                bs.letter = step_index_to_letter(v);
            }
        } else {
            field(ui, crate::i18n::t("fld.value"));
            ui.add(egui::DragValue::new(&mut bs.value).range(0..=99));
        }

        field(ui, crate::i18n::t("fld.size"));
        for (label, lvl) in [("S", 0u8), ("M", 1), ("L", 2)] {
            if ui.selectable_label(bs.size_level == lvl, label).clicked() {
                bs.size_level = lvl;
            }
        }
        if ui
            .selectable_label(bs.round, crate::i18n::t("shape.round"))
            .clicked()
        {
            bs.round = true;
        }
        if ui
            .selectable_label(!bs.round, crate::i18n::t("shape.square"))
            .clicked()
        {
            bs.round = false;
        }
        field(ui, crate::i18n::t("fld.border"));
        color_swatch(ui, &mut bs.border, "opt badge border");
        field(ui, crate::i18n::t("fld.bg"));
        color_swatch(ui, &mut bs.bg, "opt badge bg");
        field(ui, crate::i18n::t("fld.glyph"));
        color_swatch(ui, &mut bs.font, "opt badge glyph");
        ui.checkbox(&mut bs.shadow.on, crate::i18n::t("fld.shadow"));

        if bs != before {
            self.board.apply_badge_option(&bs);
            self.mark_annot_dirty();
        }
    }

    fn image_page(&mut self, ui: &mut Ui) {
        let mut st = self.board.option_style();
        let before = st.clone();
        field(ui, crate::i18n::t("fld.bg"));
        let mut bg = st.fill.unwrap_or(Color32::WHITE);
        color_swatch(ui, &mut bg, "opt picture bg");
        st.fill = Some(bg);
        field(ui, crate::i18n::t("fld.trans"));
        ui.add(egui::DragValue::new(&mut st.transparency).range(0..=100));
        ui.checkbox(&mut st.shadow.on, crate::i18n::t("fld.shadow"));
        if st != before {
            self.board.apply_option(&st);
            self.mark_annot_dirty();
        }
    }

    fn fill_page(&mut self, ui: &mut Ui) {
        field(ui, crate::i18n::t("fld.color"));
        color_swatch(ui, &mut self.board.fill_color, "opt shadow color");
        field(ui, crate::i18n::t("fld.tolerance"));
        let mut tol = self.board.fill_tolerance;
        if ui
            .add(egui::DragValue::new(&mut tol).range(0..=255))
            .changed()
        {
            self.board.fill_tolerance = tol;
        }
        if ui
            .add_enabled(
                self.board.fill_tolerance != 32,
                egui::Button::new(crate::i18n::t("dlg.reset")),
            )
            .clicked()
        {
            self.board.fill_tolerance = 32;
        }
    }

    fn eraser_page(&mut self, ui: &mut Ui) {
        let mut es = self.board.template(Tool::Eraser);
        let before = es.clone();
        field(ui, crate::i18n::t("fld.size"));
        ui.add(
            egui::DragValue::new(&mut es.eraser_size)
                .range(1.0..=60.0)
                .speed(1.0),
        );
        field(ui, crate::i18n::t("fld.style"));
        if ui
            .selectable_label(es.eraser_blur, crate::i18n::t("page.blur"))
            .clicked()
        {
            es.eraser_blur = true;
        }
        if ui
            .selectable_label(!es.eraser_blur, crate::i18n::t("opt.pixel"))
            .clicked()
        {
            es.eraser_blur = false;
        }
        if es != before {
            self.board.apply_option(&es);
            self.mark_annot_dirty();
        }
    }

    fn blur_page(&mut self, ui: &mut Ui) {
        let mut bs = self.board.option_blur();
        let before = bs.clone();
        if ui
            .selectable_label(bs.blur_style, crate::i18n::t("opt.smooth"))
            .clicked()
        {
            bs.blur_style = true;
        }
        if ui
            .selectable_label(!bs.blur_style, crate::i18n::t("opt.pixelated"))
            .clicked()
        {
            bs.blur_style = false;
        }
        field(ui, crate::i18n::t("fld.strength"));
        let names = ["25%", "50%", "75%", "100%"];
        egui::ComboBox::from_id_salt("blur_strength")
            .width(64.0)
            .selected_text(names[bs.blur_strength.min(3) as usize])
            .show_ui(ui, |ui| {
                for (i, n) in names.iter().enumerate() {
                    if ui
                        .selectable_label(bs.blur_strength as usize == i, *n)
                        .clicked()
                    {
                        bs.blur_strength = i as u8;
                    }
                }
            });
        field(ui, crate::i18n::t("fld.shape"));
        for (i, label) in [(0u8, "shape.rect"), (1, "shape.round"), (2, "shape.oval")] {
            let label = crate::i18n::t(label);
            if ui.selectable_label(bs.blur_shape == i, label).clicked() {
                bs.blur_shape = i;
            }
        }

        if bs != before {
            if bs.blur_style != before.blur_style {
                self.board.apply_blur_style(bs.blur_style);
                let mut t = self.board.template(Tool::Blur);
                t.blur_style = bs.blur_style;
                self.board.set_template(Tool::Blur, &t);
            } else {
                self.board.apply_option(&bs);
                if self.board.selected.len() == 1
                    && self.board.objects[self.board.selected[0]].kind == Kind::Blur
                {
                    if let Some(o) = self.board.objects.get(self.board.selected[0]) {
                        let (style, geom) = (o.style.clone(), o.geom.clone());
                        if let Geom::Box { l, t, r, b, .. } = geom {
                            self.board.blur_rect(
                                (l.floor() as i64).max(0),
                                (t.floor() as i64).max(0),
                                (r.ceil() as i64).min(self.board.pixel_w as i64 - 1),
                                (b.ceil() as i64).min(self.board.pixel_h as i64 - 1),
                                &style,
                            );
                        }
                    }
                }
            }
            self.mark_annot_dirty();
        }
    }

    fn select_canvas_page(&mut self, ui: &mut Ui) {
        // Row 1: shape + spotlight parameters (spec 07 §9-§10).
        field(ui, crate::i18n::t("fld.shape"));
        for (shape, key) in [
            (SelShape::Rectangle, "shape.rect"),
            (SelShape::Oval, "shape.oval"),
            (SelShape::Freehand, "shape.free"),
            (SelShape::Polygon, "shape.poly"),
            (SelShape::RoundRect, "shape.round"),
        ] {
            let label = crate::i18n::t(key);
            if ui
                .selectable_label(self.board.sel_shape == shape, label)
                .clicked()
            {
                self.board.sel_shape = shape;
            }
        }
        ui.separator();
        field(ui, crate::i18n::t("fld.spot"));
        ui.add(
            egui::DragValue::new(&mut self.board.spotlight_dark)
                .range(0..=100)
                .prefix("d "),
        );
        ui.add(
            egui::DragValue::new(&mut self.board.spotlight_blur)
                .range(0..=100)
                .prefix("b "),
        );
        ui.add(
            egui::DragValue::new(&mut self.board.spotlight_edge)
                .range(0..=100)
                .prefix("e "),
        );
        ui.checkbox(&mut self.board.spotlight_gray, crate::i18n::t("opt.gray"));

        // Row 2: selection commands.
        let has_sel = self
            .board
            .canvas_selection
            .as_ref()
            .map(|r| !r.is_empty())
            .unwrap_or(false);
        let polygon_sel = self
            .board
            .canvas_selection
            .as_ref()
            .map(|r| r.iter().any(|x| x.shape == SelShape::Polygon))
            .unwrap_or(false);

        let crop = ui.add_enabled(has_sel, egui::Button::new(crate::i18n::t("tb.crop")));
        if self.trace_io {
            eprintln!(
                "[draw] btn Crop {:.2} {:.2} {:.2} {:.2}",
                crop.rect.min.x, crop.rect.min.y, crop.rect.max.x, crop.rect.max.y
            );
        }
        if crop.clicked() {
            if let Some(b) = self.base.as_ref() {
                self.board.init_pixel_layer(&b.data, b.width, b.height);
            }
            // `crop_selection` clears the selection, so capture the origin
            // first; the trace is what the harness compares against.
            let origin = self.board.canvas_selection.as_ref().map(|rs| {
                let ox = rs
                    .iter()
                    .map(|r| (r.rect.min.x.floor() as i64).max(0))
                    .min()
                    .unwrap_or(0);
                let oy = rs
                    .iter()
                    .map(|r| (r.rect.min.y.floor() as i64).max(0))
                    .min()
                    .unwrap_or(0);
                (ox, oy)
            });
            if self.board.crop_selection() {
                self.sync_base_dimensions();
                self.mark_annot_dirty();
                if self.trace_io {
                    let (ox, oy) = origin.unwrap_or((0, 0));
                    eprintln!(
                        "[draw] crop -> {}x{} @ {},{}",
                        self.board.pixel_w, self.board.pixel_h, ox, oy
                    );
                }
            }
        }
        if ui
            .add_enabled(has_sel, egui::Button::new(crate::i18n::t("tb.copy")))
            .clicked()
            && self.board.copy_selection()
        {
            self.status = crate::i18n::t("status.copied").into();
        }
        if ui
            .add_enabled(has_sel, egui::Button::new(crate::i18n::t("tb.cut")))
            .clicked()
        {
            if let Some(b) = self.base.as_ref() {
                self.board.init_pixel_layer(&b.data, b.width, b.height);
            }
            if self.board.cut_selection() {
                self.mark_annot_dirty();
                self.status = crate::i18n::t("status.cut").into();
            }
        }
        if ui
            .add_enabled(has_sel, egui::Button::new(crate::i18n::t("menu.delete")))
            .clicked()
        {
            if let Some(b) = self.base.as_ref() {
                self.board.init_pixel_layer(&b.data, b.width, b.height);
            }
            if self.board.clear_selection() {
                self.mark_annot_dirty();
            }
        }
        let fill_color = self.board.fill_color;
        if ui
            .add_enabled(has_sel, egui::Button::new(crate::i18n::t("fld.fill")))
            .clicked()
        {
            if let Some(b) = self.base.as_ref() {
                self.board.init_pixel_layer(&b.data, b.width, b.height);
            }
            if self.board.fill_selection(fill_color) {
                self.mark_annot_dirty();
            }
        }
        if ui
            .add_enabled(
                has_sel && !polygon_sel,
                egui::Button::new(crate::i18n::t("btn.spot_light")),
            )
            .clicked()
        {
            if let Some(b) = self.base.as_ref() {
                self.board.init_pixel_layer(&b.data, b.width, b.height);
            }
            if self.board.spotlight() {
                self.mark_annot_dirty();
            }
        }
        if ui
            .add_enabled(has_sel, egui::Button::new(crate::i18n::t("btn.clear")))
            .clicked()
        {
            self.board.canvas_selection = None;
        }
        let has_clip = crate::editor::clipboard::has_image();
        if ui
            .add_enabled(has_clip, egui::Button::new(crate::i18n::t("tb.paste")))
            .clicked()
        {
            if let Some(img) = crate::editor::clipboard::get_image() {
                if let Some(b) = self.base.as_ref() {
                    self.board.init_pixel_layer(&b.data, b.width, b.height);
                }
                let x = (self.board.pixel_w as i64 - img.width as i64) / 2;
                let y = (self.board.pixel_h as i64 - img.height as i64) / 2;
                if self.board.paste_at(&img, x.max(0), y.max(0)) {
                    self.mark_annot_dirty();
                    self.status = crate::i18n::t("status.pasted").into();
                }
            }
        }
        if ui
            .add_enabled(
                !self.board.objects.is_empty(),
                egui::Button::new(crate::i18n::t("btn.flatten")),
            )
            .clicked()
        {
            if let (Some(b), Some(font)) = (self.base.as_ref(), self.font.as_ref()) {
                self.board.init_pixel_layer(&b.data, b.width, b.height);
                if self.board.flatten_objects(font, None) {
                    self.mark_annot_dirty();
                    self.status = crate::i18n::t("status.flattened").into();
                }
            }
        }
        field(ui, crate::i18n::t("fld.fill"));
        color_swatch(ui, &mut self.board.fill_color, "opt sel fill color");
    }

    /// The Expand Canvas panel (spec 07 §12 `TExpandCanvas`, modeless).
    pub(super) fn expand_window(&mut self, ui: &mut Ui, canvas: Rect) {
        let mut open = true;
        let s = self.ui_text_scale.clamp(1.0, 2.0);
        let pos = canvas.center() - egui::vec2(130.0, 120.0);
        egui::Window::new(crate::i18n::t("dlg.expand_canvas"))
            .collapsible(false)
            .resizable(true)
            .constrain(true)
            .open(&mut open)
            .default_pos(pos)
            .show(ui.ctx(), |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("expand_window_scroll")
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(crate::i18n::t("fld.width"));
                            if ui
                                .add(
                                    egui::DragValue::new(&mut self.expand.width)
                                        .range(-4000..=4000),
                                )
                                .changed()
                            {
                                self.apply_expand();
                            }
                            ui.label(crate::i18n::t("dlg.height"));
                            if ui
                                .add(
                                    egui::DragValue::new(&mut self.expand.height)
                                        .range(-4000..=4000),
                                )
                                .changed()
                            {
                                self.apply_expand();
                            }
                        });
                        let (cur_w, cur_h) = self.active_size().unwrap_or((0, 0));
                        let nw = (cur_w as i64 + self.expand.width).max(0);
                        let nh = (cur_h as i64 + self.expand.height).max(0);
                        ui.label(
                            crate::i18n::t("dlg.new_size")
                                .replace("{w}", &nw.to_string())
                                .replace("{h}", &nh.to_string()),
                        );
                        ui.label(crate::i18n::t("dlg.anchor"));
                        egui::Grid::new("expand_anchor")
                            .spacing([2.0 * s, 2.0 * s])
                            .show(ui, |ui| {
                                for row in 0..3 {
                                    for col in 0..3 {
                                        let idx = row * 3 + col;
                                        let sel = self.expand.anchor == idx;
                                        let anchor_btn = ui.add_sized(
                                            [22.0 * s, 18.0 * s],
                                            egui::Button::new(if sel { "*" } else { "." })
                                                .selected(sel),
                                        );
                                        widget_tooltip(
                                            ui,
                                            &anchor_btn,
                                            &crate::i18n::t("dlg.anchor_tip")
                                                .replace("{idx}", &idx.to_string()),
                                            anchor_btn.rect,
                                        );
                                        if anchor_btn.clicked() {
                                            self.expand.anchor = idx;
                                            self.apply_expand();
                                        }
                                    }
                                    ui.end_row();
                                }
                            });
                        ui.horizontal(|ui| {
                            ui.label(crate::i18n::t("fld.bg"));
                            let before = self.expand.color;
                            color_swatch(ui, &mut self.expand.color, "opt expand bg");
                            if self.expand.color != before {
                                self.apply_expand();
                            }
                        });
                    });
            });
        self.show_expand = open;
    }

    /// `TShadowSettings` (DFM `BntShadowSettingsClick`): offset, blur,
    /// opacity and colour for the selected object / active template.
    pub(super) fn shadow_window(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let mut st = self.board.option_style();
        let before = st.clone();
        egui::Window::new(crate::i18n::t("dlg.shadow_options"))
            .collapsible(false)
            .resizable(true)
            .constrain(true)
            .open(&mut open)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("shadow_window_scroll")
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.checkbox(&mut st.shadow.on, crate::i18n::t("dlg.enable_shadow"));
                        ui.horizontal_wrapped(|ui| {
                            ui.label(crate::i18n::t("dlg.offset_x"));
                            ui.add(egui::DragValue::new(&mut st.shadow.dx).range(-100.0..=100.0));
                            ui.label(crate::i18n::t("dlg.offset_y"));
                            ui.add(egui::DragValue::new(&mut st.shadow.dy).range(-100.0..=100.0));
                        });
                        ui.horizontal(|ui| {
                            ui.label(crate::i18n::t("page.blur"));
                            ui.add(egui::DragValue::new(&mut st.shadow.blur).range(0.0..=40.0));
                        });
                        ui.horizontal(|ui| {
                            ui.label(crate::i18n::t("fld.opacity"));
                            ui.add(egui::Slider::new(&mut st.shadow.opacity, 0..=100).suffix("%"));
                        });
                        ui.horizontal(|ui| {
                            ui.label(crate::i18n::t("fld.color"));
                            let mut c = st.shadow.color;
                            color_swatch(ui, &mut c, "opt shadow settings color");
                            if c != st.shadow.color {
                                st.shadow.color = c;
                            }
                        });
                        if ui.button(crate::i18n::t("dlg.reset")).clicked() {
                            st.shadow = model::Shadow::default();
                            st.shadow.on = true;
                        }
                    });
            });
        if st != before {
            self.board.apply_option(&st);
            self.mark_annot_dirty();
        }
        self.show_shadow = open;
    }

    /// Where an inserted object lands: the centre of the loaded image in
    /// image px. Falls back to the current view when nothing is loaded.
    fn insert_center(&self) -> (f32, f32) {
        if let Some((w, h)) = self.active_size() {
            (w as f32 / 2.0, h as f32 / 2.0)
        } else {
            (
                self.board.scroll.x + self.canvas_size.x / 2.0,
                self.board.scroll.y + self.canvas_size.y / 2.0,
            )
        }
    }

    /// `BntEmoji` picker. Unicode glyphs stand in for the 61 DFM bitmaps:
    /// the resource pack is not in this repository, and a system emoji is
    /// the same user-visible object.
    pub(super) fn emoji_window(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let mut picked: Option<char> = None;
        let s = self.ui_text_scale.clamp(1.0, 2.0);
        egui::Window::new(crate::i18n::t("dlg.emoji_picker"))
            .collapsible(false)
            .resizable(true)
            .constrain(true)
            .open(&mut open)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("emoji_window_scroll")
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(crate::i18n::t("dlg.emoji_hint"))
                                .small()
                                .color(MUTED),
                        );
                        egui::Grid::new("emoji_grid")
                            .spacing([4.0 * s, 4.0 * s])
                            .show(ui, |ui| {
                                for (i, ch) in EMOJI.iter().enumerate() {
                                    if ui
                                        .add_sized(
                                            [30.0 * s, 28.0 * s],
                                            egui::Button::new(
                                                RichText::new(ch.to_string()).size(18.0 * s),
                                            ),
                                        )
                                        .clicked()
                                    {
                                        picked = Some(*ch);
                                    }
                                    if i % 8 == 7 {
                                        ui.end_row();
                                    }
                                }
                            });
                    });
            });
        if let Some(ch) = picked {
            let (x, y) = self.insert_center();
            self.board.insert_emoji(ch, x, y);
            self.mark_annot_dirty();
            self.emoji_picker = false;
        } else {
            self.emoji_picker = open;
        }
    }

    /// `CursorPopupMenu` picker: the DFM's 19 cursor tags.
    pub(super) fn cursor_window(&mut self, ctx: &egui::Context) {
        let mut open = true;
        let mut picked: Option<u8> = None;
        let s = self.ui_text_scale.clamp(1.0, 2.0);
        egui::Window::new(crate::i18n::t("dlg.cursor_picker"))
            .collapsible(false)
            .resizable(true)
            .constrain(true)
            .open(&mut open)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("cursor_window_scroll")
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(crate::i18n::t("dlg.cursor_hint"))
                                .small()
                                .color(MUTED),
                        );
                        egui::Grid::new("cursor_grid")
                            .spacing([4.0 * s, 4.0 * s])
                            .show(ui, |ui| {
                                for (i, key) in CURSOR_KEYS.iter().enumerate() {
                                    let name = crate::i18n::t(key);
                                    if ui
                                        .add_sized(
                                            [92.0 * s, 22.0 * s],
                                            egui::Button::new(format!("{}  {name}", i + 1)),
                                        )
                                        .clicked()
                                    {
                                        picked = Some(i as u8 + 1);
                                    }
                                    if i % 3 == 2 {
                                        ui.end_row();
                                    }
                                }
                            });
                    });
            });
        if let Some(id) = picked {
            let (x, y) = self.insert_center();
            self.board.insert_cursor(id, x, y);
            self.mark_annot_dirty();
            self.cursor_picker = false;
        } else {
            self.cursor_picker = open;
        }
    }
}

/// Emoji palette. The DFM Emoji page is generated at runtime and stores no
/// bitmap assets; the original renders Unicode emoji with the system colour
/// face, so this list is the same mechanism with the DFM's 61 entries.
pub(super) const EMOJI: &[char] = &[
    '😀', '😄', '😅', '😂', '🙂', '😉', '😊', '😍', '😘', '😎', '😢', '😭', '😡', '😱', '😴', '😇',
    '🤔', '😐', '😬', '🙄', '😋', '😜', '🤗', '🤩', '🥳', '😏', '😒', '😞', '😤', '😩', '😰', '😳',
    '🥺', '😷', '🤒', '👍', '👎', '👏', '🙏', '💪', '👌', '✌', '❤', '💔', '💯', '⭐', '🔥', '💡',
    '✅', '❌', '⚠', '❓', '❗', '➡', '⬅', '⬆', '⬇', '🎯', '📌', '🔍', '🎉',
];

/// DFM `CursorPopupMenu` order (tags 1..19); labels resolve through the
/// `cursor.*` i18n keys so both languages render the localised pointer names.
pub(super) const CURSOR_KEYS: [&str; 19] = [
    "cursor.0",
    "cursor.1",
    "cursor.2",
    "cursor.3",
    "cursor.4",
    "cursor.5",
    "cursor.6",
    "cursor.7",
    "cursor.8",
    "cursor.9",
    "cursor.10",
    "cursor.11",
    "cursor.12",
    "cursor.13",
    "cursor.14",
    "cursor.15",
    "cursor.16",
    "cursor.17",
    "cursor.18",
];

fn field(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).small().color(MUTED));
}

/// Map a Step ABC badge letter (`'A'..='Z'`, case-insensitive) to `0..=25`.
pub(super) fn step_letter_to_index(letter: char) -> u32 {
    let up = letter.to_ascii_uppercase();
    if up.is_ascii_uppercase() {
        (up as u32).saturating_sub(b'A' as u32)
    } else {
        0
    }
}

/// Map a `0..=25` index back to `'A'..='Z'` (clamped at 25).
pub(super) fn step_index_to_letter(idx: u32) -> char {
    (b'A' + idx.min(25) as u8) as char
}
