use super::pages::{step_index_to_letter, step_letter_to_index, CURSOR_KEYS, EMOJI};
use super::rail::{shortcut_label, shortcut_tool, SHORTCUT_BINDINGS};
use super::*;
use crate::editor::model::{DrawObject, Style};

fn obj(kind: Kind) -> DrawObject {
    DrawObject::new(
        0,
        kind,
        Geom::Box {
            l: 0.0,
            t: 0.0,
            r: 10.0,
            b: 10.0,
            round: 0.0,
            oval: false,
        },
    )
}

#[test]
fn panel_layout_matches_the_dfm_rectangles() {
    let vp = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1182.0, 572.0));
    let (rail, action, page, canvas) = panel_layout(vp, IconSize::Small);
    assert_eq!(rail.width(), 60.0);
    assert_eq!(canvas.left(), 61.0);
    assert_eq!(canvas.right(), 977.0, "ImageEnV right edge");
    assert_eq!(canvas.top(), 0.0);
    assert_eq!(canvas.bottom(), 479.0, "ImageEnV bottom edge");
    assert_eq!(page.left(), 61.0);
    assert_eq!(page.right(), 1180.0, "PagesPanel right edge");
    assert_eq!(page.top(), 482.0, "3 px gap below the canvas");
    assert_eq!(page.bottom(), 562.0, "10 px bottom margin");
    assert_eq!(
        action.bottom(),
        canvas.bottom(),
        "action column ends at 479"
    );
}

#[test]
fn panel_layout_scaled_fits_compact_viewport_at_200_percent_text_scale() {
    let vp = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(640.0, 400.0));
    for tier in IconSize::ALL {
        let (rail, action, page, canvas) = panel_layout_scaled(vp, tier, 2.0);
        assert!(rail.width() >= 44.0 && rail.max.x <= vp.max.x);
        assert!(action.width() >= 150.0 && action.max.x <= vp.max.x);
        assert!(page.height() >= 60.0 && page.max.y <= vp.max.y);
        assert!(
            canvas.width() > 200.0 && canvas.height() > 150.0,
            "tier {tier:?}: canvas too small at 640x400@200%: {:?}",
            canvas.size()
        );
        assert!(rail.max.x <= canvas.min.x);
        assert!(canvas.max.x <= action.min.x);
        assert!(canvas.max.y < page.min.y);
    }
}

#[test]
fn apply_ui_text_scale_doubles_text_styles_and_spacing_at_200_percent() {
    let mut base = egui::Style::default();
    apply_ui_text_scale(&mut base, 1.0);
    let mut scaled = egui::Style::default();
    apply_ui_text_scale(&mut scaled, 2.0);

    assert_eq!(
        scaled.text_styles[&egui::TextStyle::Body].size,
        base.text_styles[&egui::TextStyle::Body].size * 2.0
    );
    assert_eq!(
        scaled.text_styles[&egui::TextStyle::Small].size,
        base.text_styles[&egui::TextStyle::Small].size * 2.0
    );
    assert_eq!(
        scaled.text_styles[&egui::TextStyle::Button].size,
        base.text_styles[&egui::TextStyle::Button].size * 2.0
    );
    assert_eq!(
        scaled.spacing.interact_size.y,
        base.spacing.interact_size.y * 2.0
    );
    assert_eq!(scaled.spacing.item_spacing, base.spacing.item_spacing * 2.0);
}

#[test]
fn action_column_buttons_match_the_dfm_rectangles() {
    // Issue #9 NIT-1: DFM `BntOK` 73×30 @ (997,38), `BntCancel`
    // 73×25 @ (997,73). The action column left edge is x=977, so the
    // inner left inset is 20 px; OK top 38, OK→Cancel gap 5.
    let vp = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1182.0, 572.0));
    let (_rail, action, _page, _canvas) = panel_layout(vp, IconSize::Small);
    assert_eq!(ACTION_BTN_W, 73.0);
    assert_eq!(OK_H, 30.0);
    assert_eq!(CANCEL_H, 25.0);
    assert_eq!(
        action.left() + ACTION_INSET_X,
        997.0,
        "button left edge aligns to DFM x=997"
    );
    // DFM absolute stacks: OK 38..68, Cancel 73..98.
    assert_eq!(OK_TOP + OK_H, 68.0);
    assert_eq!(OK_TOP + OK_H + OK_CANCEL_GAP, 73.0);
    assert_eq!(OK_TOP + OK_H + OK_CANCEL_GAP + CANCEL_H, 98.0);
}

#[test]
fn rail_width_small_matches_dfm() {
    // Small reproduces the DFM 60 px rail; the derived width is the
    // single source for the rail background and canvas split.
    assert_eq!(rail_width(IconSize::Small), 60.0);
    assert_eq!(rail_button(IconSize::Small), 26.0);
}

#[test]
fn panel_layout_and_canvas_view_share_the_rail_width_source() {
    // Issue #22: rail background, canvas split and canvas viewport width
    // must all derive from the one `rail_width(tier)` value, not a fixed
    // 60 px constant.
    let vp = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1182.0, 572.0));
    for tier in IconSize::ALL {
        let (rail, _action, _page, _canvas) = panel_layout(vp, tier);
        assert_eq!(
            rail.width(),
            rail_width(tier),
            "rail background must follow rail_width({tier:?})"
        );
        let view = canvas_view_size(vp, tier);
        assert_eq!(
            view.x,
            vp.width() - rail_width(tier) - ACTION_W,
            "canvas view width must subtract rail_width({tier:?})"
        );
    }
}

#[test]
fn xl_rail_button_right_edge_stays_inside_the_rail() {
    // Issue #22 geometry defect: XL right column right edge was
    // min.x + 61 against a 60 px rail background. The derived rail
    // width must cover the right-column button with its 3 px margin.
    for tier in IconSize::ALL {
        let btn = rail_button(tier);
        let right_edge = rail_width(tier) - 3.0;
        assert!(
            right_edge >= btn,
            "tier {tier:?} button right edge {right_edge} overflows rail {:.1}",
            rail_width(tier)
        );
    }
}

#[test]
fn rail_button_strictly_increases_across_tiers() {
    let btns: Vec<f32> = IconSize::ALL.iter().map(|t| rail_button(*t)).collect();
    for w in btns.windows(2) {
        assert!(w[1] > w[0], "rail_button must grow per tier: {btns:?}");
    }
}

#[test]
fn rail_keeps_seventeen_rows_for_small_and_xl() {
    // Every tool/action row must paint fully inside the rail across all
    // tiers; the minimum Draw viewport is 560 px high.
    for tier in IconSize::ALL {
        let btn = rail_button(tier);
        let cols = rail_columns(tier);
        let gap = 2.0;
        let mut y = 5.0;
        for group in RAIL {
            let rows = group.len().div_ceil(cols);
            y += rows as f32 * (btn + gap);
            y += 5.0;
        }
        let used = y - 5.0;
        assert!(used <= 560.0 - 4.0, "tier {tier:?} rail overflows: {used}");
        let right_col = 3.0 + (cols as f32) * btn + (cols as f32 - 1.0) * gap;
        assert!(
            right_col <= rail_width(tier) - 3.0,
            "tier {tier:?} rail clips a column"
        );
    }
    assert_eq!(RAIL.iter().map(|g| g.len().div_ceil(2)).sum::<usize>(), 17);
}

#[test]
fn emoji_palette_matches_the_dfm_count() {
    assert_eq!(EMOJI.len(), 61);
    assert_eq!(CURSOR_KEYS.len(), 19);
}

#[test]
fn every_tool_selects_a_titled_page() {
    assert_eq!(PageId::ALL.len(), 27, "TTEXTBOARD has 27 Pages tabs");
    for p in PageId::ALL {
        assert!(!p.title().is_empty(), "{p:?} has no page title");
    }
    for t in Tool::ALL {
        let p = PageId::from_tool(t);
        assert!(!p.title().is_empty(), "{t:?} has no page title");
    }
    // Issue #6 (R1): the PLine tool's page title must name the Arrow it
    // creates, in both languages, and must not carry the legacy "Polyline"
    // / "折线" wording.
    for lang in crate::i18n::Lang::ALL {
        let pl = PageId::from_tool(Tool::PLine);
        let title = crate::i18n::tr(lang, pl.title_key());
        assert!(
            title.to_lowercase().contains("arrow") || title.contains("箭头"),
            "PLine page title {title:?} ({lang:?}) must name Arrow"
        );
        assert!(
            !title.to_lowercase().contains("polyline") && !title.contains("折线"),
            "PLine page title {title:?} must not name Polyline"
        );
    }
    assert_eq!(PageId::from_tool(Tool::Rectangle1), PageId::Rect);
    assert_eq!(PageId::from_tool(Tool::Rectangle2), PageId::RectFill);
    assert_eq!(PageId::from_tool(Tool::Ellipse1), PageId::Oval);
    assert_eq!(PageId::from_tool(Tool::Ellipse2), PageId::OvalFill);
    assert_eq!(PageId::from_tool(Tool::Number), PageId::Step);
    assert_eq!(PageId::from_tool(Tool::TextRectBox), PageId::TextBox);
    assert_eq!(PageId::from_tool(Tool::TextOvalBox), PageId::TextOval);
}

#[test]
fn selected_object_switches_to_its_own_page() {
    // spec 06 §1.5: the object's own face wins over the armed tool.
    let mut hollow = obj(Kind::Rect);
    assert_eq!(PageId::from_object(&hollow), PageId::Rect);
    hollow.style.fill = Some(Color32::RED);
    assert_eq!(PageId::from_object(&hollow), PageId::RectFill);

    let mut oval = obj(Kind::Ellipse);
    assert_eq!(PageId::from_object(&oval), PageId::Oval);
    oval.geom = Geom::Box {
        l: 0.0,
        t: 0.0,
        r: 10.0,
        b: 10.0,
        round: 0.0,
        oval: true,
    };
    assert_eq!(PageId::from_object(&oval), PageId::Oval);

    assert_eq!(PageId::from_object(&obj(Kind::Text)), PageId::TextPlain);
    assert_eq!(PageId::from_object(&obj(Kind::Number)), PageId::Step);
    let mut letter = obj(Kind::Number);
    letter.badge.is_letter = true;
    assert_eq!(PageId::from_object(&letter), PageId::StepABC);
    assert_eq!(PageId::from_object(&obj(Kind::Picture)), PageId::Image);
    let mut boxed = obj(Kind::TextBox);
    boxed.geom = Geom::Box {
        l: 0.0,
        t: 0.0,
        r: 10.0,
        b: 10.0,
        round: 0.0,
        oval: true,
    };
    assert_eq!(PageId::from_object(&boxed), PageId::TextOval);
    let mut rect_box = obj(Kind::TextBox);
    rect_box.style = Style::default();
    assert_eq!(PageId::from_object(&rect_box), PageId::TextBox);
}

#[test]
fn tooltip_sits_above_the_icon_when_there_is_room() {
    let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1182.0, 572.0));
    let icon = Rect::from_min_size(egui::pos2(10.0, 100.0), egui::vec2(26.0, 26.0));
    let (anchor, align) = tooltip_placement(icon, screen, 220.0, 40.0);

    assert_eq!(align, egui::RectAlign::TOP);
    let tip = tooltip_rect(anchor, align, egui::vec2(220.0, 40.0));
    // Tooltip bottom edge sits TIP_GAP above the icon top.
    assert!((tip.bottom() - (icon.top() - TIP_GAP)).abs() < 1e-3);
    assert!(tip.top() >= screen.top() - 1e-3);
}

#[test]
fn tooltip_placement_uses_real_headless_galley_metrics() {
    // Headless egui pass: no GUI window is opened, but fonts are loaded and
    // the text goes through the same `LayoutJob` -> `layout_job` -> galley
    // path the production tooltip uses. The real galley size (not a
    // synthetic stub) drives the placement assertion.
    let ctx = egui::Context::default();
    let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1182.0, 572.0));
    let long_text = "This is a deliberately long tooltip sentence so the wrapped galley spans more than one line inside the popup content width.";

    let mut galley_size = egui::vec2(0.0, 0.0);
    let output = ctx.run_pass(egui::RawInput::default(), |ctx| {
        let ui = egui::Ui::new(
            ctx.clone(),
            egui::Id::unique("tooltip-galley-test"),
            egui::UiBuilder::new(),
        );
        let font_id = ui
            .style()
            .text_styles
            .get(&egui::TextStyle::Body)
            .cloned()
            .unwrap_or_else(|| FontId::proportional(11.0));
        let mut job =
            egui::epaint::text::LayoutJob::simple_singleline(long_text.to_owned(), font_id, INK);
        job.wrap = egui::epaint::text::TextWrapping::wrap_at_width(TIP_CONTENT_WIDTH);
        galley_size = ui.fonts_mut(|fonts| fonts.layout_job(job)).size();
    });
    // Headless test: no backend to apply texture deltas to.
    output.drop_without_applying_deltas();

    // The long text really wraps to multiple lines; otherwise this test
    // would not exercise the multi-line reserved-room path.
    assert!(
        galley_size.y > 20.0,
        "expected a multi-line galley, got {galley_size:?}"
    );

    let icon = Rect::from_min_size(egui::pos2(10.0, 100.0), egui::vec2(26.0, 26.0));
    let (anchor, align) = tooltip_placement(icon, screen, galley_size.x, galley_size.y);

    assert_eq!(align, egui::RectAlign::TOP);
    let tip = tooltip_rect(anchor, align, galley_size);
    assert!(tip.top() >= screen.top() - 1e-3);
    assert!(tip.bottom() <= icon.top() - TIP_GAP + 1e-3);

    // The tooltip must not cover the pointer hotspot on the icon.
    let hotspot = Rect::from_center_size(icon.center(), egui::vec2(4.0, 4.0));
    assert!(!tip.intersects(hotspot));
}

#[test]
fn tooltip_flips_below_when_the_top_edge_has_no_room() {
    let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1182.0, 572.0));
    // Icon flush with the top edge; a 40px tooltip cannot fit above it.
    let icon = Rect::from_min_size(egui::pos2(10.0, 0.0), egui::vec2(26.0, 26.0));
    let (anchor, align) = tooltip_placement(icon, screen, 220.0, 40.0);

    assert_eq!(align, egui::RectAlign::BOTTOM);
    let tip = tooltip_rect(anchor, align, egui::vec2(220.0, 40.0));
    assert!(tip.top() >= icon.bottom() + TIP_GAP - 1e-3);
    assert!(tip.bottom() <= screen.bottom() + 1e-3);
}

#[test]
fn tooltip_clamps_near_the_left_and_right_screen_edges() {
    let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1182.0, 572.0));

    // Icon near the left edge: a 220px tooltip would overflow left.
    let left = Rect::from_min_size(egui::pos2(0.0, 100.0), egui::vec2(26.0, 26.0));
    let (anchor, align) = tooltip_placement(left, screen, 220.0, 40.0);
    let tip = tooltip_rect(anchor, align, egui::vec2(220.0, 40.0));
    assert!(tip.left() >= screen.left() - 1e-3);

    // Icon near the right edge: tooltip clamped to the right edge.
    let right = Rect::from_min_size(egui::pos2(1156.0, 100.0), egui::vec2(26.0, 26.0));
    let (anchor, align) = tooltip_placement(right, screen, 220.0, 40.0);
    let tip = tooltip_rect(anchor, align, egui::vec2(220.0, 40.0));
    assert!(tip.right() <= screen.right() + 1e-3);
}

#[test]
fn tooltip_height_fits_a_wrapped_two_line_text() {
    let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1182.0, 572.0));
    let icon = Rect::from_min_size(egui::pos2(10.0, 100.0), egui::vec2(26.0, 26.0));
    // Two wrapped lines: the placement must reserve this much vertical
    // room instead of assuming a single-line tooltip.
    let (anchor, align) = tooltip_placement(icon, screen, 200.0, 32.0);

    assert_eq!(align, egui::RectAlign::TOP);
    let tip = tooltip_rect(anchor, align, egui::vec2(200.0, 32.0));
    assert!((tip.height() - 32.0).abs() < 1e-3);
    assert!(tip.bottom() <= icon.top() - TIP_GAP + 1e-3);
}

#[test]
fn tooltip_never_covers_the_pointer_hotspot() {
    let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1182.0, 572.0));
    let icons = [
        Rect::from_min_size(egui::pos2(10.0, 100.0), egui::vec2(26.0, 26.0)),
        Rect::from_min_size(egui::pos2(10.0, 0.0), egui::vec2(26.0, 26.0)),
        Rect::from_min_size(egui::pos2(10.0, 546.0), egui::vec2(26.0, 26.0)),
        Rect::from_min_size(egui::pos2(950.0, 200.0), egui::vec2(26.0, 26.0)),
    ];
    for icon in icons {
        let (anchor, align) = tooltip_placement(icon, screen, 220.0, 40.0);
        let tip = tooltip_rect(anchor, align, egui::vec2(220.0, 40.0));
        // Pointer hotspot centered on the icon (issue acceptance: the
        // tooltip must not cover the pointer hotspot).
        let hotspot = Rect::from_center_size(icon.center(), egui::vec2(4.0, 4.0));
        assert!(
            !tip.intersects(hotspot),
            "tooltip {tip:?} covers hotspot {hotspot:?} for icon {icon:?}"
        );
        assert!(tip.left() >= screen.left() - 1e-3);
        assert!(tip.right() <= screen.right() + 1e-3);
        assert!(tip.top() >= screen.top() - 1e-3);
        assert!(tip.bottom() <= screen.bottom() + 1e-3);
    }
}

#[test]
fn swatch_tooltip_uses_the_same_placement_strategy_as_other_widgets() {
    // The colour swatch (32×24, `host.rs::color_swatch`) routes its RGB
    // hover tip through `widget_tooltip` -> `tooltip_placement`. Pin the
    // swatch-sized rect to the same above / edge-flip / horizontal-clamp
    // contract as the rail icons, so a bespoke swatch placement cannot
    // slip back in (issue #49, follow-up to #26).
    let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1182.0, 572.0));

    // Room above: tooltip sits above the swatch, clear of the hotspot.
    let swatch = Rect::from_min_size(egui::pos2(200.0, 200.0), egui::vec2(32.0, 24.0));
    let (anchor, align) = tooltip_placement(swatch, screen, 120.0, 24.0);
    assert_eq!(align, egui::RectAlign::TOP);
    let tip = tooltip_rect(anchor, align, egui::vec2(120.0, 24.0));
    assert!(tip.bottom() <= swatch.top() - TIP_GAP + 1e-3);
    let hotspot = Rect::from_center_size(swatch.center(), egui::vec2(4.0, 4.0));
    assert!(!tip.intersects(hotspot));

    // Flush to the top edge: flips below and stays on screen.
    let top = Rect::from_min_size(egui::pos2(200.0, 0.0), egui::vec2(32.0, 24.0));
    let (anchor, align) = tooltip_placement(top, screen, 120.0, 24.0);
    assert_eq!(align, egui::RectAlign::BOTTOM);
    let tip = tooltip_rect(anchor, align, egui::vec2(120.0, 24.0));
    assert!(tip.top() >= top.bottom() + TIP_GAP - 1e-3);
    assert!(tip.bottom() <= screen.bottom() + 1e-3);

    // Near the left edge: horizontal clamp keeps the tip on screen.
    let left = Rect::from_min_size(egui::pos2(0.0, 200.0), egui::vec2(32.0, 24.0));
    let (anchor, align) = tooltip_placement(left, screen, 120.0, 24.0);
    let tip = tooltip_rect(anchor, align, egui::vec2(120.0, 24.0));
    assert!(tip.left() >= screen.left() - 1e-3);
    assert!(tip.right() <= screen.right() + 1e-3);
}

/// Every left-hand letter/digit slot that `shortcut_tool` binds.
fn shortcut_bindings() -> &'static [(egui::Key, bool, Tool)] {
    &SHORTCUT_BINDINGS
}

#[test]
fn shortcut_combinations_are_unique() {
    // Issue #54: no physical key may carry two tool bindings, so a
    // repeated (key, ctrl) pair would silently shadow the first arm.
    let bindings = shortcut_bindings();
    let mut pairs: Vec<(egui::Key, bool)> = bindings
        .iter()
        .map(|(key, ctrl, _)| (*key, *ctrl))
        .collect();
    let before = pairs.len();
    pairs.sort_by(|a, b| format!("{a:?}").cmp(&format!("{b:?}")));
    pairs.dedup();
    assert_eq!(
        pairs.len(),
        before,
        "duplicate (key, ctrl) shortcut combination detected"
    );
}

#[test]
fn every_tool_is_reachable_from_a_shortcut() {
    // Issue #54: all 22 persisted tools plus Select (id 0) must map to a
    // bound slot; adding a tool without a shortcut arm fails here.
    let bindings = shortcut_bindings();
    for tool in Tool::ALL {
        assert!(
            bindings.iter().any(|(_, _, bound)| *bound == tool),
            "{tool:?} has no shortcut binding"
        );
        assert!(
            shortcut_label(tool, SingleKeyShortcutMode::Enabled).is_some(),
            "{tool:?} has no shortcut label for its tooltip"
        );
    }
    assert_eq!(
        shortcut_tool(egui::Key::V, false, false, SingleKeyShortcutMode::Enabled),
        Some(Tool::Select),
        "Select (id 0) must stay on plain V"
    );
}

/// 单手左键位：每个工具快捷键都必须落在左手可达的字母区 / 数字区，
/// 不与页面级编辑键（Ctrl+Z/X/C/V/S、1 = 实际大小）冲突，且不再占用 F1–F12。
#[test]
fn tool_shortcuts_fit_one_left_hand_on_letters_and_digits() {
    const LEFT_HAND: [egui::Key; 20] = [
        egui::Key::Num1,
        egui::Key::Num2,
        egui::Key::Num3,
        egui::Key::Num4,
        egui::Key::Num5,
        egui::Key::Q,
        egui::Key::W,
        egui::Key::E,
        egui::Key::R,
        egui::Key::T,
        egui::Key::A,
        egui::Key::S,
        egui::Key::D,
        egui::Key::F,
        egui::Key::G,
        egui::Key::Z,
        egui::Key::X,
        egui::Key::C,
        egui::Key::V,
        egui::Key::B,
    ];
    for (key, ctrl, tool) in shortcut_bindings() {
        assert!(
            LEFT_HAND.contains(key),
            "{tool:?} shortcut {key:?} is outside the left-hand letter/number zone"
        );
        assert!(
            !(*ctrl
                && matches!(
                    key,
                    egui::Key::Z | egui::Key::X | egui::Key::C | egui::Key::V | egui::Key::S
                )),
            "{tool:?} collides with a page editing shortcut"
        );
        // `0` = Fit to window and `1` = Actual Size (100 %); no tool may
        // shadow either view key.
        assert!(
            !(*key == egui::Key::Num1 && !*ctrl) && !(*key == egui::Key::Num0 && !*ctrl),
            "{tool:?} must not shadow the view keys 0 (Fit) / 1 (Actual Size)"
        );
    }
    // No F-key may come back as a default tool shortcut.
    for key in [
        egui::Key::F1,
        egui::Key::F2,
        egui::Key::F3,
        egui::Key::F4,
        egui::Key::F5,
        egui::Key::F6,
        egui::Key::F7,
        egui::Key::F8,
        egui::Key::F9,
        egui::Key::F10,
        egui::Key::F11,
        egui::Key::F12,
    ] {
        assert_eq!(
            shortcut_tool(key, false, false, SingleKeyShortcutMode::Enabled),
            None,
            "{key:?} must be unbound"
        );
        assert_eq!(
            shortcut_tool(key, true, false, SingleKeyShortcutMode::Enabled),
            None,
            "Ctrl+{key:?} must be unbound"
        );
    }
    // Tooltip labels come from the same table: plain key / Ctrl+key.
    assert_eq!(
        shortcut_label(Tool::Select, SingleKeyShortcutMode::Enabled).as_deref(),
        Some("V")
    );
    assert_eq!(
        shortcut_label(Tool::Rectangle2, SingleKeyShortcutMode::Enabled).as_deref(),
        Some("Ctrl+R")
    );
    assert_eq!(
        shortcut_label(Tool::PLine, SingleKeyShortcutMode::Enabled).as_deref(),
        Some("2")
    );
}

/// Minimal visible Draw page for headless key-event tests (no window opened).
fn headless_page() -> Page {
    use std::sync::{mpsc, Arc, Mutex};
    let (tx, rx) = mpsc::channel();
    let (out_tx, out_rx) = mpsc::channel();
    let (save_tx, save_rx) = mpsc::channel();
    let handle = EditorHandle {
        tx,
        out: Arc::new(Mutex::new(out_rx)),
        ctx: Arc::new(std::sync::OnceLock::new()),
    };
    Page {
        rx,
        tx: out_tx,
        handle,
        board: Board::new(),
        base: None,
        base_tex: None,
        annot_tex: None,
        chess_tex: None,
        font: None,
        opened_at: None,
        reported_first_paint: false,
        visible: true,
        base_dirty: false,
        annot_dirty: false,
        uploaded_pixel_version: 0,
        annot_buf: Vec::new(),
        log_once: false,
        trace_ui: false,
        trace_io: false,
        countered_show: true,
        last_image_dir: None,
        last_save_dir: None,
        expand: ExpandState::default(),
        show_expand: false,
        status: String::new(),
        theme: Theme::default(),
        icon_size: IconSize::Small,
        single_key_shortcut_mode: SingleKeyShortcutMode::Enabled,
        open_canvas_context_menu: false,
        themed: true,
        ui_palette: crate::theme::ThemePalette::light_default(),
        last_theme_gen: 0,
        canvas_size: Vec2::new(200.0, 200.0),
        emoji_picker: false,
        cursor_picker: false,
        show_shadow: false,
        last_lang: crate::i18n::Lang::EnUs,
        object_clipboard: Vec::new(),
        ui_text_scale: 1.0,
        applied_text_scale: 1.0,
        widget_had_focus: false,
        save_tx,
        save_rx,
        panning: false,
        session_dirty: SessionDirty::default(),
        confirm_discard: false,
    }
}

fn ctrl_mods() -> egui::Modifiers {
    egui::Modifiers {
        ctrl: true,
        command: true,
        ..Default::default()
    }
}

/// Feed one `Event::Key` press through the production `handle_keys`.
fn press_key(page: &mut Page, key: egui::Key, modifiers: egui::Modifiers) -> (bool, bool) {
    let ctx = egui::Context::default();
    let mut accepted = false;
    let mut cancel = false;
    let input = egui::RawInput {
        events: vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }],
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        page.handle_keys(ui, &ctx, &mut accepted, &mut cancel, false, false);
    });
    // Headless: no renderer consumes the atlas delta; clear before drop.
    output.textures_delta.clear();
    (accepted, cancel)
}

/// 走一遍完整 `handle_keys`：`SHORTCUT_BINDINGS` 的每个槽位（含 Ctrl 变体）
/// 按下后确实切到对应工具，且不会误触发确认 / 取消。
#[test]
fn shortcut_keys_drive_the_tool_handler_end_to_end() {
    for (key, is_ctrl, tool) in shortcut_bindings() {
        let mut page = headless_page();
        // Start on a different tool so the assertion sees a real switch.
        let start = if *tool == Tool::Select {
            Tool::Eraser
        } else {
            Tool::Select
        };
        page.board.set_tool(start);
        let mods = if *is_ctrl {
            ctrl_mods()
        } else {
            egui::Modifiers::default()
        };
        let (accepted, cancel) = press_key(&mut page, *key, mods);
        assert!(!accepted, "{tool:?} shortcut must not accept the page");
        assert!(!cancel, "{tool:?} shortcut must not cancel the page");
        assert_eq!(
            page.board.tool, *tool,
            "{key:?} ctrl={is_ctrl} must select {tool:?}"
        );
    }
}

/// 编辑页 `Ctrl+S` = 「应用并关闭」：与 Enter 同语义，直接 accepted 回到
/// preview，不弹另存为对话框、不排队 `Cmd::Save`；写文件只走「另存为…」按钮。
#[test]
fn ctrl_s_accepts_and_returns_to_preview_without_saving_to_file() {
    let mut page = headless_page();
    let (accepted, cancel) = press_key(&mut page, egui::Key::S, ctrl_mods());
    assert!(accepted, "Ctrl+S must accept the page like Enter");
    assert!(!cancel);
    assert!(
        page.status.is_empty(),
        "Ctrl+S must not run the save-as path (status={:?})",
        page.status
    );
    assert!(
        page.rx.try_recv().is_err(),
        "Ctrl+S must not queue Cmd::Save / open a save-as dialog"
    );

    // Enter stays on the same accept path.
    let mut page = headless_page();
    let (accepted, _) = press_key(&mut page, egui::Key::Enter, egui::Modifiers::default());
    assert!(accepted, "Enter must still accept the page");
}

/// 重做改为左手可达的 `Ctrl+Shift+Z`；旧的 `Ctrl+Y` 不再绑定，
/// 而单独的 `Z` 仍是放大镜工具（不和撤销 / 重做串线）。
#[test]
fn ctrl_shift_z_redoes_and_ctrl_y_is_unbound() {
    let mut page = headless_page();
    page.board
        .init_pixel_layer(&vec![128u8; 20 * 10 * 4], 20, 10);
    // One pixel-layer edit that records an undo checkpoint.
    assert!(page.board.flood_fill(0, 0));
    assert!(page.board.can_undo());
    page.board.undo_step();
    assert!(page.board.can_redo());

    // Ctrl+Y is no longer a redo shortcut.
    let _ = press_key(&mut page, egui::Key::Y, ctrl_mods());
    assert!(page.board.can_redo(), "Ctrl+Y must no longer redo");

    let ctrl_shift = egui::Modifiers {
        ctrl: true,
        command: true,
        shift: true,
        ..Default::default()
    };
    let _ = press_key(&mut page, egui::Key::Z, ctrl_shift);
    assert!(!page.board.can_redo(), "Ctrl+Shift+Z must redo");

    // Plain Z still picks the Magnifier and leaves the redo stack alone.
    page.board.undo_step();
    assert!(page.board.can_redo());
    let _ = press_key(&mut page, egui::Key::Z, egui::Modifiers::default());
    assert_eq!(page.board.tool, Tool::Magnifier);
    assert!(page.board.can_redo(), "plain Z must not redo");
}

/// 打开 Draw 页默认适应窗口：大图缩到完全可见，小图不放大到 1:1 以上；
/// `0` 回到适应、`1` 回到 100%，`+` / `-` 按标准档位走。
#[test]
fn draw_page_opens_fitting_and_zoom_keys_follow_the_ladder() {
    let mut page = headless_page();
    page.base = Some(RgbaImage::new(2000, 1000));
    page.canvas_size = Vec2::new(400.0, 200.0);
    // Open marks Fit mode; the first canvas frame applies it with the live
    // rect (same helper the rail Fit button uses).
    page.board.fit = true;
    page.fit_to_canvas();
    assert!(page.board.fit, "open must start in Fit mode");
    assert!(
        (page.board.zoom - 20.0).abs() < 0.01,
        "zoom {}",
        page.board.zoom
    );
    assert_eq!(page.board.scroll, Vec2::ZERO);

    // `Ctrl++` / `Ctrl+=` steps up to the next standard stop and leaves Fit mode.
    let (accepted, cancel) = press_key(&mut page, egui::Key::Equals, ctrl_mods());
    assert!(!accepted && !cancel);
    assert!(
        (page.board.zoom - 25.0).abs() < 0.01,
        "zoom {}",
        page.board.zoom
    );
    assert!(!page.board.fit);

    // `Ctrl+1` = 100 %.
    let _ = press_key(&mut page, egui::Key::Num1, ctrl_mods());
    assert!(
        (page.board.zoom - 100.0).abs() < 0.01,
        "zoom {}",
        page.board.zoom
    );

    // `Ctrl+-` steps down the ladder; `Ctrl+0` returns to Fit.
    let _ = press_key(&mut page, egui::Key::Minus, ctrl_mods());
    assert!(
        (page.board.zoom - 75.0).abs() < 0.01,
        "zoom {}",
        page.board.zoom
    );
    let _ = press_key(&mut page, egui::Key::Num0, ctrl_mods());
    assert!(page.board.fit);
    assert!(
        (page.board.zoom - 20.0).abs() < 0.01,
        "zoom {}",
        page.board.zoom
    );

    // Small image: Fit keeps 100 %, never upscales.
    let mut page = headless_page();
    page.base = Some(RgbaImage::new(100, 80));
    page.canvas_size = Vec2::new(400.0, 200.0);
    page.fit_to_canvas();
    assert!(
        (page.board.zoom - 100.0).abs() < 0.01,
        "zoom {}",
        page.board.zoom
    );
    assert!(page.board.fit);
}

#[test]
fn cjk_probe_chars_have_nonempty_outlines_in_system_fonts() {
    use ab_glyph::{point, Font, FontRef, PxScale};

    // Draw-page labels exercised by the zh-CN UI: 中 (U+4E2D),
    // 绘 (U+7ED8), 对 (U+5BF9).
    const CJK_PROBE: [char; 3] = ['中', '绘', '对'];
    let scale = PxScale::from(16.0);
    let mut loaded = 0;
    for face in CJK_FACES {
        let Some(bytes) = load_system_font(face.path) else {
            continue;
        };
        let font = FontRef::try_from_slice(&bytes).expect("parse gate already passed");
        for ch in CJK_PROBE {
            let id = font.glyph_id(ch);
            assert_ne!(id.0, 0, "{} missing (notdef) in {}", ch, face.name);
            let glyph = id.with_scale_and_position(scale, point(0.0, 0.0));
            let Some(outline) = font.outline_glyph(glyph) else {
                panic!("{} has an empty outline in {}", ch, face.name);
            };
            let bounds = outline.px_bounds();
            assert!(
                bounds.width() > 0.0 && bounds.height() > 0.0,
                "{} outline bounds are empty in {}",
                ch,
                face.name
            );
        }
        loaded += 1;
    }
    // This dev machine ships the standard Windows CJK fonts; guard against
    // a silent skip on the Windows CI runner.
    assert!(loaded > 0, "no system CJK font was readable");
}

#[test]
fn missing_cjk_faces_leave_builtin_chain_intact() {
    // Simulate every CJK file absent: the loader yields no names, so no
    // CJK face is appended and no missing `font_data` entry is referenced.
    let mut fonts = egui::FontDefinitions::default();
    attach_cjk_fallback(&mut fonts, &[]);
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        let chain = fonts.families.get(&family).expect("family bound");
        assert!(!chain.is_empty(), "builtin chain must survive");
        assert!(
            chain
                .iter()
                .all(|n| n != "msyh" && n != "simhei" && n != "simsun"),
            "missing faces must not be referenced: {chain:?}"
        );
    }
}

#[test]
fn loaded_cjk_faces_appended_in_order_to_both_families() {
    let mut fonts = egui::FontDefinitions::default();
    let names: Vec<String> = CJK_FACES.iter().map(|f| f.name.to_owned()).collect();
    for n in &names {
        fonts
            .font_data
            .insert(n.clone(), egui::FontData::from_owned(Vec::new()).into());
    }
    attach_cjk_fallback(&mut fonts, &names);
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        let chain = fonts.families.get(&family).expect("family bound");
        let tail: Vec<&String> = chain.iter().rev().take(names.len()).rev().collect();
        assert_eq!(
            tail,
            names.iter().collect::<Vec<_>>(),
            "CJK faces must keep their priority order"
        );
    }
}

#[test]
fn cjk_faces_are_in_the_built_fallback_chain() {
    let fonts = build_font_definitions();
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        let chain = fonts.families.get(&family).expect("family bound");
        // On this machine at least one CJK face loaded and sits after the
        // Latin primary in fallback order.
        let cjk_in_chain: Vec<&String> = chain
            .iter()
            .filter(|n| CJK_FACES.iter().any(|f| f.name == n.as_str()))
            .collect();
        assert!(
            !cjk_in_chain.is_empty(),
            "no CJK face in {family:?} chain: {chain:?}"
        );
        // Proportional keeps Tahoma as its Latin primary.
        if family == egui::FontFamily::Proportional {
            assert_eq!(chain.first(), Some(&"tahoma".to_owned()));
        }
        // Every chain entry resolves to a loaded `font_data` face.
        for name in chain {
            assert!(
                fonts.font_data.contains_key(name),
                "chain references missing face {name}"
            );
        }
    }
}

#[test]
fn step_letter_mapping_roundtrips_a_through_z() {
    for (idx, ch) in ('A'..='Z').enumerate() {
        let i = idx as u32;
        assert_eq!(step_letter_to_index(ch), i, "letter {ch}");
        assert_eq!(
            step_letter_to_index(ch.to_ascii_lowercase()),
            i,
            "lowercase {ch}"
        );
        assert_eq!(step_index_to_letter(i), ch, "index {i}");
    }
    // Out-of-range clamps cleanly without panicking.
    assert_eq!(step_letter_to_index('?'), 0);
    assert_eq!(step_index_to_letter(99), 'Z');
}

#[test]
fn handle_cursor_and_hover_cursor_cover_resize_and_move() {
    assert_eq!(handle_cursor(0), egui::CursorIcon::ResizeNwSe);
    assert_eq!(handle_cursor(4), egui::CursorIcon::ResizeNwSe);
    assert_eq!(handle_cursor(2), egui::CursorIcon::ResizeNeSw);
    assert_eq!(handle_cursor(6), egui::CursorIcon::ResizeNeSw);
    assert_eq!(handle_cursor(1), egui::CursorIcon::ResizeVertical);
    assert_eq!(handle_cursor(5), egui::CursorIcon::ResizeVertical);
    assert_eq!(handle_cursor(3), egui::CursorIcon::ResizeHorizontal);
    assert_eq!(handle_cursor(7), egui::CursorIcon::ResizeHorizontal);

    let mut board = Board::new();
    let mut rect_obj = obj(Kind::Rect);
    rect_obj.id = 1;
    rect_obj.geom = Geom::Box {
        l: 10.0,
        t: 20.0,
        r: 110.0,
        b: 120.0,
        round: 0.0,
        oval: false,
    };
    board.objects.push(rect_obj);
    board.selected = vec![0];

    // Hovering top-left handle (10, 20) -> NwSe resize cursor.
    assert_eq!(
        canvas_hover_cursor(&board, egui::pos2(10.0, 20.0)),
        Some(egui::CursorIcon::ResizeNwSe)
    );
    // Hovering interior of object in Select mode -> Move cursor.
    assert_eq!(
        canvas_hover_cursor(&board, egui::pos2(60.0, 70.0)),
        Some(egui::CursorIcon::Move)
    );
    // Hovering empty canvas in Select mode -> None (default arrow).
    assert_eq!(canvas_hover_cursor(&board, egui::pos2(300.0, 300.0)), None);
    // Text tool -> Text cursor.
    board.set_tool(Tool::Text);
    assert_eq!(
        canvas_hover_cursor(&board, egui::pos2(300.0, 300.0)),
        Some(egui::CursorIcon::Text)
    );
    // Shape tool -> Crosshair cursor.
    board.set_tool(Tool::Rectangle1);
    assert_eq!(
        canvas_hover_cursor(&board, egui::pos2(300.0, 300.0)),
        Some(egui::CursorIcon::Crosshair)
    );
}

#[test]
fn object_paste_and_z_order_operations_preserve_ids_and_undo() {
    let mut board = Board::new();
    for id in 1..=3 {
        let mut o = obj(Kind::Rect);
        o.id = id;
        board.objects.push(o);
    }
    board.selected = vec![0]; // object id=1 at bottom

    // Bring id=1 to front: order becomes [2, 3, 1], selected = [2].
    assert!(bring_to_front_objects(&mut board));
    let ids: Vec<u64> = board.objects.iter().map(|o| o.id).collect();
    assert_eq!(ids, vec![2, 3, 1]);
    assert_eq!(board.selected, vec![2]);

    // Send id=1 back to bottom: order becomes [1, 2, 3], selected = [0].
    assert!(send_to_back_objects(&mut board));
    let ids: Vec<u64> = board.objects.iter().map(|o| o.id).collect();
    assert_eq!(ids, vec![1, 2, 3]);
    assert_eq!(board.selected, vec![0]);

    // Paste copy of id=1 with offset (12, 12): new id=4, translated, selected = [3].
    let clip = vec![board.objects[0].clone()];
    assert!(paste_objects_into_board(
        &mut board,
        &clip,
        Vec2::new(12.0, 12.0)
    ));
    assert_eq!(board.objects.len(), 4);
    assert_eq!(board.objects[3].id, 4);
    assert_eq!(board.selected, vec![3]);
    let pasted_box = board.objects[3].geom.bounding();
    assert_eq!(pasted_box.min, egui::pos2(12.0, 12.0));
    assert_eq!(pasted_box.max, egui::pos2(22.0, 22.0));

    // Undo restores the 3-object list.
    board.undo_step();
    assert_eq!(board.objects.len(), 3);
}

#[test]
fn sync_base_dimensions_tracks_crop_and_undo_redo() {
    use std::sync::{mpsc, Arc, Mutex};

    let (tx, rx) = mpsc::channel();
    let (out_tx, out_rx) = mpsc::channel();
    let (save_tx, save_rx) = mpsc::channel();
    let handle = EditorHandle {
        tx,
        out: Arc::new(Mutex::new(out_rx)),
        ctx: Arc::new(std::sync::OnceLock::new()),
    };
    let mut page = Page {
        rx,
        tx: out_tx,
        handle,
        board: Board::new(),
        base: Some(RgbaImage::new(20, 10)),
        base_tex: None,
        annot_tex: None,
        chess_tex: None,
        font: None,
        opened_at: None,
        reported_first_paint: false,
        visible: true,
        base_dirty: false,
        annot_dirty: false,
        uploaded_pixel_version: 0,
        annot_buf: Vec::new(),
        log_once: false,
        trace_ui: false,
        trace_io: false,
        countered_show: true,
        last_image_dir: None,
        last_save_dir: None,
        expand: ExpandState::default(),
        show_expand: false,
        status: String::new(),
        theme: Theme::default(),
        icon_size: IconSize::Small,
        single_key_shortcut_mode: SingleKeyShortcutMode::Enabled,
        open_canvas_context_menu: false,
        themed: true,
        ui_palette: crate::theme::ThemePalette::light_default(),
        last_theme_gen: 0,
        canvas_size: Vec2::new(200.0, 200.0),
        emoji_picker: false,
        cursor_picker: false,
        show_shadow: false,
        last_lang: crate::i18n::Lang::EnUs,
        object_clipboard: Vec::new(),
        ui_text_scale: 1.0,
        applied_text_scale: 1.0,
        widget_had_focus: false,
        save_tx,
        save_rx,
        panning: false,
        session_dirty: SessionDirty::default(),
        confirm_discard: false,
    };

    assert_eq!(page.active_size(), Some((20, 10)));

    // Simulate a Crop via pixel layer + canvas_selection.
    let base = page.base.as_ref().unwrap().clone();
    page.board
        .init_pixel_layer(&base.data, base.width, base.height);
    page.board.canvas_selection = Some(vec![board::SelRegion::new_rect(Rect::from_min_max(
        egui::pos2(2.0, 2.0),
        egui::pos2(10.0, 8.0),
    ))]);
    assert!(page.board.crop_selection());
    page.sync_base_dimensions();
    let cropped_w = page.board.pixel_w;
    let cropped_h = page.board.pixel_h;
    assert!(cropped_w < 20 && cropped_h < 10);
    assert_eq!(page.active_size(), Some((cropped_w, cropped_h)));
    assert_eq!(
        page.base.as_ref().map(|b| (b.width, b.height)),
        Some((cropped_w, cropped_h))
    );

    // Undo crop restores original 20x10 dimensions on both board and base.
    page.board.undo_step();
    page.sync_base_dimensions();
    assert_eq!(page.active_size(), Some((20, 10)));
    assert_eq!(
        page.base.as_ref().map(|b| (b.width, b.height)),
        Some((20, 10))
    );

    // Redo crop re-applies the cropped dimensions.
    page.board.redo_step();
    page.sync_base_dimensions();
    assert_eq!(page.active_size(), Some((cropped_w, cropped_h)));
    assert_eq!(
        page.base.as_ref().map(|b| (b.width, b.height)),
        Some((cropped_w, cropped_h))
    );
}

fn test_page(visible: bool) -> Page {
    use std::sync::{mpsc, Arc, Mutex};

    let (tx, rx) = mpsc::channel();
    let (out_tx, out_rx) = mpsc::channel();
    let (save_tx, save_rx) = mpsc::channel();
    let handle = EditorHandle {
        tx,
        out: Arc::new(Mutex::new(out_rx)),
        ctx: Arc::new(std::sync::OnceLock::new()),
    };
    Page {
        ui_palette: crate::theme::current(),
        last_theme_gen: crate::theme::generation(),
        rx,
        tx: out_tx,
        handle,
        board: Board::new(),
        base: Some(RgbaImage::new(32, 24)),
        base_tex: None,
        annot_tex: None,
        chess_tex: None,
        font: None,
        opened_at: None,
        reported_first_paint: false,
        visible,
        base_dirty: false,
        annot_dirty: false,
        uploaded_pixel_version: 0,
        annot_buf: Vec::new(),
        log_once: false,
        trace_ui: false,
        trace_io: false,
        countered_show: true,
        last_image_dir: None,
        last_save_dir: None,
        expand: ExpandState::default(),
        show_expand: false,
        status: String::new(),
        theme: Theme::default(),
        icon_size: IconSize::Small,
        single_key_shortcut_mode: SingleKeyShortcutMode::Enabled,
        open_canvas_context_menu: false,
        themed: true,
        canvas_size: Vec2::new(200.0, 200.0),
        emoji_picker: false,
        cursor_picker: false,
        show_shadow: false,
        last_lang: crate::i18n::Lang::EnUs,
        object_clipboard: Vec::new(),
        ui_text_scale: 1.0,
        applied_text_scale: 1.0,
        widget_had_focus: false,
        save_tx,
        save_rx,
        panning: false,
        session_dirty: SessionDirty::default(),
        confirm_discard: false,
    }
}

#[test]
fn widget_tooltip_skips_layout_when_unhovered() {
    let _ = take_tooltip_calls();
    let ctx = egui::Context::default();
    let mut btn_rect = Rect::NOTHING;

    // Pass 1: unhovered widget must return early before layout/recording.
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::click());
        btn_rect = rect;
        widget_tooltip(ui, &resp, "Hover tip", rect);
    });
    out.textures_delta.clear();
    assert!(
        take_tooltip_calls().is_empty(),
        "unhovered widget_tooltip must skip layout and placement"
    );

    // Pass 2: hovered widget runs layout and placement.
    let hover_input = egui::RawInput {
        events: vec![egui::Event::PointerMoved(btn_rect.center())],
        ..Default::default()
    };
    let mut out = ctx.run_ui(hover_input, |ui| {
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::click());
        widget_tooltip(ui, &resp, "Hover tip", rect);
    });
    out.textures_delta.clear();
    let calls = take_tooltip_calls();
    assert_eq!(
        calls.len(),
        1,
        "hovered widget_tooltip must record exactly one placement call"
    );
    assert_eq!(calls[0].0, "Hover tip");
}

#[test]
fn page_ui_hidden_schedules_no_repaint() {
    let ctx = egui::Context::default();
    let mut page = test_page(false);
    let input = |time: f64| egui::RawInput {
        time: Some(time),
        ..Default::default()
    };
    // Warm up 3 passes so initial egui context setup settles.
    for t in [1.0, 2.0, 3.0] {
        let mut out = ctx.run_ui(input(t), |ui| page.page_ui(ui));
        out.textures_delta.clear();
    }

    // Steady-state hidden frame must short-circuit and schedule no repaint.
    let mut out = ctx.run_ui(input(4.0), |ui| page.page_ui(ui));
    out.textures_delta.clear();
    let delay = out
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map(|v| v.repaint_delay)
        .unwrap_or(std::time::Duration::MAX);
    assert_eq!(
        delay,
        std::time::Duration::MAX,
        "hidden page_ui must not schedule a repaint, got {delay:?}"
    );
    assert!(
        out.shapes.is_empty(),
        "hidden page_ui must short-circuit before painting panels"
    );
}

#[test]
fn page_ui_visible_idle_schedules_repaint_only_for_text_edit() {
    let ctx = egui::Context::default();
    let mut page = test_page(true);
    let vp_input = |time: f64| egui::RawInput {
        screen_rect: Some(Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1182.0, 572.0),
        )),
        time: Some(time),
        ..Default::default()
    };

    // Warm up 3 passes so first-frame layout settles.
    for t in [1.0, 2.0, 3.0] {
        let mut out = ctx.run_ui(vp_input(t), |ui| page.page_ui(ui));
        out.textures_delta.clear();
    }

    // Idle visible frame without text_edit: no timed repaint scheduled.
    let mut out = ctx.run_ui(vp_input(4.0), |ui| page.page_ui(ui));
    out.textures_delta.clear();
    let idle_delay = out
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map(|v| v.repaint_delay)
        .unwrap_or(std::time::Duration::MAX);
    assert_eq!(
        idle_delay,
        std::time::Duration::MAX,
        "visible idle page_ui without text_edit must not schedule a repaint, got {idle_delay:?}"
    );

    // Active text_edit: schedules the 500 ms caret blink repaint.
    let mut text_obj = obj(Kind::Text);
    text_obj.id = 42;
    page.board.objects.push(text_obj.clone());
    page.board.text_edit = Some(board::TextEdit {
        object_id: 42,
        before: Box::new(text_obj),
        draft: "hello".into(),
        cursor: 5,
    });
    let mut out = ctx.run_ui(vp_input(5.0), |ui| page.page_ui(ui));
    out.textures_delta.clear();
    let edit_delay = out
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map(|v| v.repaint_delay)
        .unwrap_or(std::time::Duration::MAX);
    assert!(
        edit_delay <= std::time::Duration::from_millis(500),
        "visible page_ui with text_edit must schedule a 500 ms repaint, got {edit_delay:?}"
    );
}

fn feed_events(page: &mut Page, events: Vec<egui::Event>) -> (bool, bool) {
    let ctx = egui::Context::default();
    let mut accepted = false;
    let mut cancel = false;
    let input = egui::RawInput {
        events,
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        page.handle_keys(ui, &ctx, &mut accepted, &mut cancel, false, false);
    });
    output.textures_delta.clear();
    (accepted, cancel)
}

#[test]
fn ctrl_z_undoes_and_ctrl_shift_z_redoes_roundtrip() {
    let mut page = headless_page();
    page.board
        .init_pixel_layer(&vec![128u8; 20 * 10 * 4], 20, 10);
    assert!(page.board.flood_fill(0, 0));
    assert!(page.board.can_undo());
    assert!(!page.board.can_redo());

    let _ = press_key(&mut page, egui::Key::Z, ctrl_mods());
    assert!(!page.board.can_undo(), "Ctrl+Z must undo");
    assert!(page.board.can_redo(), "Ctrl+Z must push onto redo stack");

    let ctrl_shift = egui::Modifiers {
        ctrl: true,
        command: true,
        shift: true,
        ..Default::default()
    };
    let _ = press_key(&mut page, egui::Key::Z, ctrl_shift);
    assert!(page.board.can_undo(), "Ctrl+Shift+Z must redo");
    assert!(!page.board.can_redo(), "Ctrl+Shift+Z must pop redo stack");
}

#[test]
fn inline_text_editing_handles_cursor_keys_delete_paste_and_utf8() {
    let mut page = headless_page();
    let mut text_obj = obj(Kind::Text);
    text_obj.id = 1;
    text_obj.text.text = "你好!".to_owned();
    page.board.objects.push(text_obj);
    page.board.begin_text_edit(0);

    let key_ev = |key: egui::Key, modifiers: egui::Modifiers| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    let none = egui::Modifiers::default();

    // Move left over '!' and insert a middle character + emoji.
    let (accepted, cancel) = feed_events(
        &mut page,
        vec![
            key_ev(egui::Key::ArrowLeft, none),
            egui::Event::Text("世界😀".to_owned()),
        ],
    );
    assert!(!accepted && !cancel);
    assert_eq!(page.board.text_edit.as_ref().unwrap().draft, "你好世界😀!");

    // Home jumps to start of line; Delete removes '你'.
    let _ = feed_events(
        &mut page,
        vec![
            key_ev(egui::Key::Home, none),
            key_ev(egui::Key::Delete, none),
        ],
    );
    assert_eq!(page.board.text_edit.as_ref().unwrap().draft, "好世界😀!");

    // End jumps to end of line; Backspace removes '!'; ArrowLeft + Paste inserts before '😀'.
    let _ = feed_events(
        &mut page,
        vec![
            key_ev(egui::Key::End, none),
            key_ev(egui::Key::Backspace, none),
            key_ev(egui::Key::ArrowLeft, none),
            egui::Event::Paste("a\r\nb".to_owned()),
        ],
    );
    assert_eq!(page.board.text_edit.as_ref().unwrap().draft, "好世界a\nb😀");

    // ArrowRight moves past '😀', Enter inserts newline, Ctrl+Enter commits.
    let _ = feed_events(
        &mut page,
        vec![
            key_ev(egui::Key::ArrowRight, none),
            key_ev(egui::Key::Enter, none),
            egui::Event::Text("end".to_owned()),
            key_ev(egui::Key::Enter, ctrl_mods()),
        ],
    );
    assert!(page.board.text_edit.is_none());
    assert_eq!(page.board.objects[0].text.text, "好世界a\nb😀\nend");
}

#[test]
fn escape_cancels_active_operation_then_guards_dirty_close_with_modal() {
    let mut page = headless_page();
    page.mark_session_clean();

    // Clean canvas: Esc requests cancel, and request_cancel() allows immediate close.
    let (accepted, cancel) = press_key(&mut page, egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!accepted);
    assert!(cancel);
    assert!(page.request_cancel());
    assert!(!page.confirm_discard);

    // Dirty canvas with a committed object: Esc triggers cancel -> request_cancel()
    // opens confirmation modal instead of closing immediately.
    page.board.add_object(model::DrawObject::new(
        1,
        model::Kind::Rect,
        Geom::Box {
            l: 10.0,
            t: 10.0,
            r: 50.0,
            b: 40.0,
            round: 0.0,
            oval: false,
        },
    ));
    let (accepted, cancel) = press_key(&mut page, egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!accepted);
    assert!(cancel);
    assert!(!page.request_cancel());
    assert!(page.confirm_discard);

    // While the modal is open, pressing Esc dismisses the modal ("Keep Editing")
    // without closing Draw or discarding the annotation.
    let (accepted, cancel) = press_key(&mut page, egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!accepted);
    assert!(!cancel);
    assert!(!page.confirm_discard);
    assert_eq!(page.board.objects.len(), 1);
}

#[test]
fn draw_controls_and_hover_cursor_enforce_24px_minimum_targets() {
    // 1. Expand Canvas 3x3 anchor buttons are at least 24x24 logical px.
    const {
        assert!(pages::EXPAND_ANCHOR_BTN_SIZE[0] >= crate::dpi::MIN_TARGET_F32);
        assert!(pages::EXPAND_ANCHOR_BTN_SIZE[1] >= crate::dpi::MIN_TARGET_F32);
    }

    // 2. Canvas hover cursor stays synchronized with Board::handle_tol (>= 12.0).
    let mut board = Board::new();
    let mut rect_obj = obj(Kind::Rect);
    rect_obj.id = 1;
    rect_obj.geom = Geom::Box {
        l: 100.0,
        t: 100.0,
        r: 200.0,
        b: 200.0,
        round: 0.0,
        oval: false,
    };
    board.objects.push(rect_obj);
    board.selected = vec![0];
    let tol = board.handle_tol();
    assert!(tol >= crate::dpi::MIN_HANDLE_TOL_F32);
    assert_eq!(
        canvas_hover_cursor(&board, egui::pos2(100.0 - tol, 100.0 - tol)),
        Some(egui::CursorIcon::ResizeNwSe)
    );
    assert_eq!(
        canvas_hover_cursor(&board, egui::pos2(100.0 - tol - 1.0, 100.0)),
        None
    );

    // 3. Theme interact_size.y, compact action button ("…"), and alignment
    //    toggles ("L"/"C"/"R") all render >= 24x24 logical px in egui.
    let (in_tx, rx) = std::sync::mpsc::channel();
    let (out_tx, out_rx) = std::sync::mpsc::channel();
    let (save_tx, save_rx) = std::sync::mpsc::channel();
    let handle = EditorHandle {
        tx: in_tx,
        out: std::sync::Arc::new(std::sync::Mutex::new(out_rx)),
        ctx: std::sync::Arc::new(std::sync::OnceLock::new()),
    };
    let mut page = Page {
        ui_palette: crate::theme::current(),
        last_theme_gen: crate::theme::generation(),
        rx,
        tx: out_tx,
        handle,
        board: Board::new(),
        base: None,
        base_tex: None,
        annot_tex: None,
        chess_tex: None,
        font: None,
        opened_at: None,
        reported_first_paint: false,
        visible: true,
        base_dirty: false,
        annot_dirty: false,
        uploaded_pixel_version: 0,
        annot_buf: Vec::new(),
        log_once: false,
        trace_ui: false,
        trace_io: false,
        countered_show: true,
        last_image_dir: None,
        last_save_dir: None,
        expand: ExpandState::default(),
        show_expand: false,
        status: String::new(),
        theme: Theme::default(),
        icon_size: IconSize::Small,
        single_key_shortcut_mode: SingleKeyShortcutMode::Enabled,
        open_canvas_context_menu: false,
        themed: false,
        canvas_size: Vec2::new(200.0, 200.0),
        emoji_picker: false,
        cursor_picker: false,
        show_shadow: false,
        last_lang: crate::i18n::Lang::EnUs,
        object_clipboard: Vec::new(),
        ui_text_scale: 1.0,
        applied_text_scale: 1.0,
        panning: false,
        widget_had_focus: false,
        session_dirty: Default::default(),
        confirm_discard: false,
        save_tx,
        save_rx,
    };
    let ctx = egui::Context::default();
    page.install_theme(&ctx);
    let interact_y = ctx.style_of(egui::Theme::Light).spacing.interact_size.y;
    assert!(
        interact_y >= crate::dpi::MIN_TARGET_F32,
        "interact_size.y {interact_y} < 24.0"
    );

    let mut rects = Vec::new();
    let output = ctx.run_ui(egui::RawInput::default(), |ui| {
        rects.push(pages::min_target_button(ui, "…").rect);
        for label in ["L", "C", "R"] {
            rects.push(pages::min_target_toggle(ui, false, label).rect);
        }
    });
    // Headless test: no backend to apply texture deltas to.
    output.drop_without_applying_deltas();
    assert_eq!(rects.len(), 4);
    for (i, r) in rects.iter().enumerate() {
        assert!(
            r.width() >= crate::dpi::MIN_TARGET_F32 && r.height() >= crate::dpi::MIN_TARGET_F32,
            "compact control {i} rect {:?} smaller than 24x24 logical px",
            r.size()
        );
    }
}

#[test]
fn idle_visible_draw_editor_schedules_no_polling_repaints() {
    // Visible + idle: 0 Hz on-demand (no periodic timer).
    assert_eq!(
        decide_repaint_schedule(true, false, false, false, false),
        RepaintSchedule::OnDemand
    );

    // Visible + any active work (dirty layer, pointer drag, first paint): immediate.
    assert_eq!(
        decide_repaint_schedule(true, true, false, false, false),
        RepaintSchedule::Immediate
    );
    assert_eq!(
        decide_repaint_schedule(true, false, true, false, false),
        RepaintSchedule::Immediate
    );
    assert_eq!(
        decide_repaint_schedule(true, false, false, true, false),
        RepaintSchedule::Immediate
    );

    // Visible + idle + active inline text edit: 500 ms caret blink timer.
    assert_eq!(
        decide_repaint_schedule(true, false, false, false, true),
        RepaintSchedule::After(std::time::Duration::from_millis(TEXT_CARET_BLINK_MS))
    );

    // Hidden: 0 Hz on-demand (EditorHandle::send wakes the bound context).
    assert_eq!(
        decide_repaint_schedule(false, false, false, false, false),
        RepaintSchedule::OnDemand
    );
    assert_eq!(
        decide_repaint_schedule(false, true, true, true, true),
        RepaintSchedule::OnDemand
    );
}

fn make_test_page() -> Page {
    use std::sync::{mpsc, Arc, Mutex};

    let (tx, rx) = mpsc::channel();
    let (out_tx, out_rx) = mpsc::channel();
    let (save_tx, save_rx) = mpsc::channel();
    let handle = EditorHandle {
        tx,
        out: Arc::new(Mutex::new(out_rx)),
        ctx: Arc::new(std::sync::OnceLock::new()),
    };
    Page {
        ui_palette: crate::theme::current(),
        last_theme_gen: crate::theme::generation(),
        rx,
        tx: out_tx,
        handle,
        board: Board::new(),
        base: Some(RgbaImage::new(200, 120)),
        base_tex: None,
        annot_tex: None,
        chess_tex: None,
        font: None,
        opened_at: None,
        reported_first_paint: false,
        visible: true,
        base_dirty: false,
        annot_dirty: false,
        uploaded_pixel_version: 0,
        annot_buf: Vec::new(),
        log_once: false,
        trace_ui: false,
        trace_io: false,
        countered_show: true,
        last_image_dir: None,
        last_save_dir: None,
        expand: ExpandState::default(),
        show_expand: false,
        status: String::new(),
        theme: Theme::default(),
        icon_size: IconSize::Small,
        single_key_shortcut_mode: SingleKeyShortcutMode::Enabled,
        open_canvas_context_menu: false,
        themed: true,
        canvas_size: Vec2::new(916.0, 479.0),
        emoji_picker: false,
        cursor_picker: false,
        show_shadow: false,
        last_lang: crate::i18n::Lang::EnUs,
        object_clipboard: Vec::new(),
        ui_text_scale: 1.0,
        applied_text_scale: 1.0,
        save_tx,
        save_rx,
        widget_had_focus: false,
        panning: false,
        session_dirty: SessionDirty::default(),
        confirm_discard: false,
    }
}

fn key_event(key: egui::Key, ctrl: bool) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers {
            ctrl,
            ..Default::default()
        },
    }
}

fn raw_input_with_events(events: Vec<egui::Event>) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1182.0, 572.0),
        )),
        events,
        ..Default::default()
    }
}

#[test]
fn handle_keys_is_gated_while_widget_has_keyboard_focus() {
    let ctx = egui::Context::default();
    let mut page = make_test_page();
    page.board.zoom = 150.0;
    let mut rect_obj = obj(Kind::Rect);
    rect_obj.id = 1;
    page.board.objects.push(rect_obj);
    page.board.selected = vec![0];

    let mut accepted = false;
    let mut cancel = false;
    let events = vec![
        key_event(egui::Key::Num1, true),
        key_event(egui::Key::Plus, true),
        key_event(egui::Key::Minus, true),
        key_event(egui::Key::Backspace, false),
        key_event(egui::Key::Delete, false),
        key_event(egui::Key::ArrowLeft, false),
        key_event(egui::Key::Enter, false),
        key_event(egui::Key::Escape, false),
    ];

    let output = ctx.run_pass(raw_input_with_events(events), |ctx| {
        let ui = egui::Ui::new(
            ctx.clone(),
            egui::Id::unique("kb-gate-test"),
            egui::UiBuilder::new(),
        );
        // Simulate an active DragValue / Hex TextEdit that held focus.
        page.handle_keys(&ui, ctx, &mut accepted, &mut cancel, false, true);
    });
    output.drop_without_applying_deltas();

    assert!(!accepted, "Enter in focused field must not accept/close");
    assert!(!cancel, "Esc in focused field must not cancel session");
    assert_eq!(page.board.zoom, 150.0, "zoom must not change while typing");
    assert_eq!(
        page.board.objects.len(),
        1,
        "Backspace/Delete must not delete selected objects while typing"
    );
    assert_eq!(
        page.board.objects[0].geom.bounding().min,
        egui::pos2(0.0, 0.0),
        "Arrow keys must not nudge selected objects while typing"
    );
}

#[test]
fn escape_routes_through_popups_and_modeless_windows_before_canceling() {
    let ctx = egui::Context::default();
    let mut page = make_test_page();
    page.show_expand = true;
    page.show_shadow = true;
    page.emoji_picker = true;
    page.cursor_picker = true;

    let run_esc = |page: &mut Page, popup_open_before: bool| -> (bool, bool) {
        let mut accepted = false;
        let mut cancel = false;
        let output = ctx.run_pass(
            raw_input_with_events(vec![key_event(egui::Key::Escape, false)]),
            |ctx| {
                let ui = egui::Ui::new(
                    ctx.clone(),
                    egui::Id::unique("esc-route-test"),
                    egui::UiBuilder::new(),
                );
                page.handle_keys(
                    &ui,
                    ctx,
                    &mut accepted,
                    &mut cancel,
                    popup_open_before,
                    false,
                );
            },
        );
        output.drop_without_applying_deltas();
        (accepted, cancel)
    };

    // 1. Open popup consumes Esc without closing modeless sub-windows or session.
    let (_, cancel) = run_esc(&mut page, true);
    assert!(!cancel);
    assert!(page.show_expand);

    // 2. Next Esc closes expand_window only.
    let (_, cancel) = run_esc(&mut page, false);
    assert!(!cancel);
    assert!(!page.show_expand);
    assert!(page.show_shadow);

    // 3. Next Esc closes shadow_window only.
    let (_, cancel) = run_esc(&mut page, false);
    assert!(!cancel);
    assert!(!page.show_shadow);
    assert!(page.emoji_picker);

    // 4. Next Esc closes emoji_window only.
    let (_, cancel) = run_esc(&mut page, false);
    assert!(!cancel);
    assert!(!page.emoji_picker);
    assert!(page.cursor_picker);

    // 5. Next Esc closes cursor_window only.
    let (_, cancel) = run_esc(&mut page, false);
    assert!(!cancel);
    assert!(!page.cursor_picker);

    // 6. With no popups, sub-windows, or active board state, Esc cancels session.
    let (_, cancel) = run_esc(&mut page, false);
    assert!(cancel);
}

#[test]
fn zoom_shortcuts_require_ctrl_modifier() {
    let ctx = egui::Context::default();
    let mut page = make_test_page();
    page.board.zoom = 150.0;

    let send = |page: &mut Page, key: egui::Key, ctrl: bool| {
        let mut accepted = false;
        let mut cancel = false;
        let output = ctx.run_pass(raw_input_with_events(vec![key_event(key, ctrl)]), |ctx| {
            let ui = egui::Ui::new(
                ctx.clone(),
                egui::Id::unique("zoom-ctrl-test"),
                egui::UiBuilder::new(),
            );
            page.handle_keys(&ui, ctx, &mut accepted, &mut cancel, false, false);
        });
        output.drop_without_applying_deltas();
    };

    // Unmodified single-character keys must not change zoom (WCAG 2.2 SC 2.1.4).
    for key in [
        egui::Key::Num0,
        egui::Key::Num1,
        egui::Key::Plus,
        egui::Key::Equals,
        egui::Key::Minus,
    ] {
        send(&mut page, key, false);
        assert_eq!(
            page.board.zoom, 150.0,
            "unmodified {key:?} must not trigger zoom"
        );
    }

    // Ctrl-modified zoom shortcuts must still follow the standard ladder.
    send(&mut page, egui::Key::Plus, true);
    assert_eq!(page.board.zoom, 200.0);
    send(&mut page, egui::Key::Equals, true);
    assert_eq!(page.board.zoom, 300.0);
    send(&mut page, egui::Key::Minus, true);
    assert_eq!(page.board.zoom, 200.0);
    send(&mut page, egui::Key::Num1, true);
    assert_eq!(page.board.zoom, 100.0);
    send(&mut page, egui::Key::Num0, true);
    assert!(page.board.fit);
}

#[test]
fn live_canvas_text_edit_keeps_working_on_text_enter_and_escape() {
    let ctx = egui::Context::default();
    let mut page = make_test_page();
    let mut txt = obj(Kind::Text);
    txt.id = 1;
    page.board.objects.push(txt);
    page.board.begin_text_edit(0);
    assert!(page.board.text_edit.is_some());

    let mut accepted = false;
    let mut cancel = false;
    let output = ctx.run_pass(
        raw_input_with_events(vec![
            egui::Event::Text("hi".into()),
            key_event(egui::Key::Enter, false),
            egui::Event::Paste("there".into()),
        ]),
        |ctx| {
            let ui = egui::Ui::new(
                ctx.clone(),
                egui::Id::unique("text-edit-test"),
                egui::UiBuilder::new(),
            );
            page.handle_keys(&ui, ctx, &mut accepted, &mut cancel, false, false);
        },
    );
    output.drop_without_applying_deltas();

    assert!(!accepted);
    assert!(!cancel);
    assert_eq!(
        page.board.text_edit.as_ref().map(|e| e.draft.as_str()),
        Some("hi\nthere")
    );

    // Ctrl+Enter commits the text edit without closing the editor.
    let output = ctx.run_pass(
        raw_input_with_events(vec![key_event(egui::Key::Enter, true)]),
        |ctx| {
            let ui = egui::Ui::new(
                ctx.clone(),
                egui::Id::unique("text-edit-commit"),
                egui::UiBuilder::new(),
            );
            page.handle_keys(&ui, ctx, &mut accepted, &mut cancel, false, false);
        },
    );
    output.drop_without_applying_deltas();
    assert!(page.board.text_edit.is_none());
    assert!(!accepted);
    assert_eq!(page.board.objects[0].text.text, "hi\nthere");
}

#[test]
fn draw_focus_ring_paints_dual_tone_high_contrast_strokes() {
    let ctx = egui::Context::default();
    let target = Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(26.0, 26.0));
    let output = ctx.run_ui(raw_input_with_events(vec![]), |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            draw_focus_ring(ui.painter(), target, 2.0);
        });
    });

    let mut saw_white_inner = false;
    let mut saw_dark_outer = false;
    for clipped in &output.shapes {
        if let egui::Shape::Rect(r) = &clipped.shape {
            if r.stroke.color == Color32::WHITE && r.stroke_kind == StrokeKind::Inside {
                saw_white_inner = true;
            }
            if r.stroke.color == FOCUS_RING_OUTER && r.stroke_kind == StrokeKind::Outside {
                saw_dark_outer = true;
            }
        }
    }
    output.drop_without_applying_deltas();

    assert!(saw_white_inner, "focus ring must paint inner white halo");
    assert!(
        saw_dark_outer,
        "focus ring must paint outer high-contrast stroke"
    );
}

#[test]
fn palette_swatches_activate_via_enter_and_space_and_draw_focus_ring() {
    for activate_key in [egui::Key::Enter, egui::Key::Space] {
        let ctx = egui::Context::default();
        let mut color = Color32::BLACK;
        let mut trigger_id = egui::Id::NULL;

        // Frame 1: render the trigger swatch and focus it.
        let out = ctx.run_ui(raw_input_with_events(vec![]), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let resp = color_swatch(ui, &mut color, "test swatch", crate::i18n::t("fld.color"));
                trigger_id = resp.id;
                resp.request_focus();
            });
        });
        out.drop_without_applying_deltas();

        // Frame 2: press Enter on the focused trigger to open the palette popup.
        let out = ctx.run_ui(
            raw_input_with_events(vec![key_event(egui::Key::Enter, false)]),
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    color_swatch(ui, &mut color, "test swatch", crate::i18n::t("fld.color"));
                });
            },
        );
        out.drop_without_applying_deltas();
        assert!(
            egui::Popup::is_any_open(&ctx),
            "Enter on focused swatch trigger must open palette popup"
        );

        // Frame 3: Tab twice from trigger to reach the second palette swatch (WHITE).
        for _ in 0..2 {
            let out = ctx.run_ui(
                raw_input_with_events(vec![key_event(egui::Key::Tab, false)]),
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        color_swatch(ui, &mut color, "test swatch", crate::i18n::t("fld.color"));
                    });
                },
            );
            out.drop_without_applying_deltas();
        }
        assert_ne!(
            ctx.memory(|m| m.focused()),
            Some(trigger_id),
            "Tab must move focus into the palette swatches"
        );

        // Frame 4: verify focus ring is painted and activate with Enter/Space.
        let out = ctx.run_ui(
            raw_input_with_events(vec![key_event(activate_key, false)]),
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    color_swatch(ui, &mut color, "test swatch", crate::i18n::t("fld.color"));
                });
            },
        );
        // The popup's fade-in animates layer opacity (< 1.0 on headless
        // frames without wall-clock time), and premultiplied storage rounds
        // channels slightly; match the ring's RGB with a small tolerance.
        let saw_focus_ring = out.shapes.iter().any(|c| {
            let egui::Shape::Rect(r) = &c.shape else {
                return false;
            };
            let [cr, cg, cb, ca] = r.stroke.color.to_srgba_unmultiplied();
            let close = |a: u8, b: u8| (a as i32 - b as i32).abs() <= 2;
            ca > 0
                && close(cr, FOCUS_RING_OUTER.r())
                && close(cg, FOCUS_RING_OUTER.g())
                && close(cb, FOCUS_RING_OUTER.b())
        });
        out.drop_without_applying_deltas();

        assert!(
            saw_focus_ring,
            "focused palette swatch must paint a visible focus ring"
        );
        assert_eq!(
            color,
            Color32::WHITE,
            "activating focused palette swatch with {activate_key:?} must update color"
        );
    }
}

#[test]
fn tab_order_starts_with_tool_rail_in_visual_panel_sequence() {
    let ctx = egui::Context::default();
    let mut page = make_test_page();
    let vp = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1182.0, 572.0));
    let (rail_rect, _action_rect, _page_rect, _canvas_rect) = panel_layout(vp, page.icon_size);

    // Frame 1: initial layout pass.
    let out = ctx.run_ui(raw_input_with_events(vec![]), |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            page.page_ui(ui);
        });
    });
    out.drop_without_applying_deltas();

    // Frame 2: pressing Tab from unfocused state must land on the first tool
    // rail button (left rail), not the bottom option panel.
    let out = ctx.run_ui(
        raw_input_with_events(vec![key_event(egui::Key::Tab, false)]),
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                page.page_ui(ui);
            });
        },
    );
    let focused_ring_rect = out.shapes.iter().find_map(|c| match &c.shape {
        egui::Shape::Rect(r) if r.stroke.color == FOCUS_RING_OUTER => Some(r.rect),
        _ => None,
    });
    out.drop_without_applying_deltas();

    let ring = focused_ring_rect.expect("first Tab must focus a rail button with a focus ring");
    assert!(
        rail_rect.contains(ring.center()),
        "first Tab focus {ring:?} must be inside left tool_rail {rail_rect:?}"
    );
}

fn make_a11y_test_page() -> Page {
    use std::sync::{mpsc, Arc, Mutex};

    let (tx, rx) = mpsc::channel();
    let (out_tx, out_rx) = mpsc::channel();
    let (save_tx, save_rx) = mpsc::channel();
    let handle = EditorHandle {
        tx,
        out: Arc::new(Mutex::new(out_rx)),
        ctx: Arc::new(std::sync::OnceLock::new()),
    };
    Page {
        ui_palette: crate::theme::current(),
        last_theme_gen: crate::theme::generation(),
        rx,
        tx: out_tx,
        handle,
        board: Board::new(),
        base: Some(RgbaImage::new(200, 120)),
        base_tex: None,
        annot_tex: None,
        chess_tex: None,
        font: None,
        opened_at: None,
        reported_first_paint: false,
        visible: true,
        base_dirty: false,
        annot_dirty: false,
        uploaded_pixel_version: 0,
        annot_buf: Vec::new(),
        log_once: false,
        trace_ui: false,
        trace_io: false,
        countered_show: true,
        last_image_dir: None,
        last_save_dir: None,
        expand: ExpandState::default(),
        show_expand: false,
        status: String::new(),
        theme: Theme::default(),
        icon_size: IconSize::Small,
        single_key_shortcut_mode: SingleKeyShortcutMode::Enabled,
        open_canvas_context_menu: false,
        themed: true,
        canvas_size: Vec2::new(600.0, 400.0),
        emoji_picker: false,
        cursor_picker: false,
        show_shadow: false,
        last_lang: crate::i18n::Lang::EnUs,
        object_clipboard: Vec::new(),
        ui_text_scale: 1.0,
        applied_text_scale: 1.0,
        save_tx,
        save_rx,
        widget_had_focus: false,
        panning: false,
        session_dirty: SessionDirty::default(),
        confirm_discard: false,
    }
}

#[test]
fn rail_buttons_expose_accesskit_names_roles_and_states() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut page = make_a11y_test_page();
    page.board.set_tool(Tool::Marker);

    let rail_rect = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(60.0, 600.0));
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1182.0, 600.0),
        )),
        ..Default::default()
    };
    let mut out = ctx.run_ui(raw, |ui| {
        page.tool_rail(ui, rail_rect);
    });
    out.textures_delta.clear();

    let update = out
        .platform_output
        .accesskit_update
        .expect("accesskit_update must be produced when accesskit is enabled");
    let buttons: Vec<_> = update
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == egui::accesskit::Role::Button)
        .collect();
    let expected_buttons: usize = RAIL.iter().map(|g| g.len()).sum();
    assert_eq!(
        buttons.len(),
        expected_buttons,
        "all {expected_buttons} rail buttons must be exposed"
    );
    assert!(
        buttons
            .iter()
            .all(|(_, n)| n.label().is_some_and(|l| !l.is_empty())),
        "no rail button may be unlabeled"
    );

    let active_highlighter = buttons.iter().find(|(_, n)| {
        n.label()
            .is_some_and(|l| l.contains(Tool::Marker.short_name()))
            && n.toggled() == Some(egui::accesskit::Toggled::True)
    });
    assert!(
        active_highlighter.is_some(),
        "active Highlighter tool must expose Toggled::True"
    );

    let disabled_delete = buttons
        .iter()
        .find(|(_, n)| n.label() == Some(crate::i18n::t("rail.delete")) && n.is_disabled());
    assert!(
        disabled_delete.is_some(),
        "Delete rail button must be disabled when no object is selected"
    );
}

#[test]
fn option_panel_header_and_labeled_fields_expose_accesskit_relations() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut page = make_a11y_test_page();
    page.board.set_tool(Tool::Marker);

    let page_rect = Rect::from_min_size(egui::pos2(61.0, 482.0), egui::vec2(1119.0, 80.0));
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1182.0, 572.0),
        )),
        ..Default::default()
    };
    let mut out = ctx.run_ui(raw, |ui| {
        page.option_panel(ui, page_rect, Vec2::new(916.0, 479.0));
    });
    out.textures_delta.clear();

    let update = out
        .platform_output
        .accesskit_update
        .expect("accesskit_update must be produced");

    let heading = update.nodes.iter().find(|(_, n)| {
        n.role() == egui::accesskit::Role::Heading && n.label() == Some(PageId::Highlighter.title())
    });
    assert!(
        heading.is_some(),
        "option panel header must expose Role::Heading with localized page title"
    );

    let slider = update
        .nodes
        .iter()
        .find(|(_, n)| n.role() == egui::accesskit::Role::Slider);
    let (_, slider_node) = slider.expect("Highlighter page must expose Opacity slider");
    assert!(
        !slider_node.labelled_by().is_empty(),
        "Opacity slider must be linked to its visible label via labelled_by"
    );
}

#[test]
fn symbol_only_controls_and_canvas_expose_accesskit_metadata() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut page = make_a11y_test_page();
    page.board.set_tool(Tool::Rectangle1);

    let vp = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1182.0, 572.0));
    let raw = egui::RawInput {
        screen_rect: Some(vp),
        ..Default::default()
    };
    let render = |ctx: &egui::Context, page: &mut Page, raw: egui::RawInput| {
        ctx.run_ui(raw, |ui| {
            page.option_panel(
                ui,
                Rect::from_min_size(egui::pos2(61.0, 482.0), egui::vec2(1119.0, 80.0)),
                Vec2::new(916.0, 479.0),
            );
            page.expand_window(ui, vp);
            page.emoji_window(ctx);
            page.canvas_panel(
                ui,
                ctx,
                Rect::from_min_size(egui::pos2(61.0, 0.0), egui::vec2(916.0, 479.0)),
            );
        })
    };
    // New egui windows/areas finalize their layout on the first pass and
    // only publish their widget metadata on the following pass.
    let mut out = render(&ctx, &mut page, raw.clone());
    out.textures_delta.clear();
    out = render(&ctx, &mut page, raw);
    out.textures_delta.clear();

    let update = out
        .platform_output
        .accesskit_update
        .expect("accesskit_update must be produced");

    assert!(
        update.nodes.iter().any(|(_, n)| {
            n.role() == egui::accesskit::Role::Button
                && n.label() == Some(crate::i18n::t("dlg.shadow_options"))
        }),
        "shadow ellipsis button must expose localized Shadow Options label"
    );
    assert!(
        update.nodes.iter().any(|(_, n)| {
            n.role() == egui::accesskit::Role::Button
                && n.label() == Some(crate::i18n::t("anchor.4"))
                && n.toggled() == Some(egui::accesskit::Toggled::True)
        }),
        "default center expand anchor must expose localized position and Toggled::True"
    );
    for key in pages::EMOJI_KEYS {
        let expected = crate::i18n::t(key);
        assert!(
            update.nodes.iter().any(|(_, n)| {
                n.role() == egui::accesskit::Role::Button && n.label() == Some(expected)
            }),
            "emoji button for {key} ({expected}) missing from AccessKit tree"
        );
    }

    let canvas = update
        .nodes
        .iter()
        .find(|(_, n)| n.role() == egui::accesskit::Role::Canvas);
    let (_, canvas_node) = canvas.expect("drawing canvas must expose Role::Canvas");
    assert_eq!(canvas_node.label(), Some(crate::i18n::t("draw.canvas")));
    let value = canvas_node
        .value()
        .expect("canvas must report active tool, zoom, and selection count");
    assert!(value.contains(Tool::Rectangle1.short_name()));
    assert!(value.contains("100%"));
}

#[test]
fn color_swatch_and_palette_support_accesskit_and_invoke() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut color = Color32::RED;
    let label = crate::i18n::t("fld.color");

    // Frame 1: render trigger swatch and verify its AccessKit label and RGB value.
    let mut trigger_id = None;
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        let resp = super::color_swatch(ui, &mut color, "test", label);
        trigger_id = Some(resp.id);
    });
    out.textures_delta.clear();
    let update = out
        .platform_output
        .accesskit_update
        .expect("accesskit_update must be produced");
    let trigger_node = update
        .nodes
        .iter()
        .find(|(id, _)| *id == trigger_id.unwrap().accesskit_id())
        .map(|(_, n)| n)
        .expect("color swatch trigger must be in AccessKit tree");
    assert_eq!(trigger_node.role(), egui::accesskit::Role::Button);
    assert_eq!(trigger_node.label(), Some(label));
    assert!(
        trigger_node
            .value()
            .is_some_and(|v| v.contains("255, 0, 0")),
        "trigger swatch must expose RGB value"
    );

    // Frame 2: invoke the trigger via AccessKit Action::Click to open the palette popup.
    let click_trigger = egui::RawInput {
        events: vec![egui::Event::AccessKitActionRequest(
            egui::accesskit::ActionRequest {
                action: egui::accesskit::Action::Click,
                target_tree: egui::accesskit::TreeId::ROOT,
                target_node: trigger_id.unwrap().accesskit_id(),
                data: None,
            },
        )],
        ..Default::default()
    };
    let mut out2 = ctx.run_ui(click_trigger, |ui| {
        super::color_swatch(ui, &mut color, "test", label);
    });
    out2.textures_delta.clear();

    // Frame 3: popup is open; verify all 19 palette swatches are exposed and invoke Blue.
    let mut out3 = ctx.run_ui(egui::RawInput::default(), |ui| {
        super::color_swatch(ui, &mut color, "test", label);
    });
    out3.textures_delta.clear();
    let update3 = out3
        .platform_output
        .accesskit_update
        .expect("accesskit_update must be produced for open palette");
    for key in super::PALETTE_KEYS {
        let expected = crate::i18n::t(key);
        assert!(
            update3.nodes.iter().any(|(_, n)| {
                n.role() == egui::accesskit::Role::Button && n.label() == Some(expected)
            }),
            "palette swatch {key} ({expected}) missing from AccessKit tree"
        );
    }
    let (blue_id, _) = update3
        .nodes
        .iter()
        .find(|(_, n)| {
            n.role() == egui::accesskit::Role::Button
                && n.label() == Some(crate::i18n::t("pal.blue"))
        })
        .expect("Blue palette swatch must exist");

    // Frame 4: invoke Blue via AccessKit Action::Click and confirm color updates.
    let click_blue = egui::RawInput {
        events: vec![egui::Event::AccessKitActionRequest(
            egui::accesskit::ActionRequest {
                action: egui::accesskit::Action::Click,
                target_tree: egui::accesskit::TreeId::ROOT,
                target_node: *blue_id,
                data: None,
            },
        )],
        ..Default::default()
    };
    let mut out4 = ctx.run_ui(click_blue, |ui| {
        super::color_swatch(ui, &mut color, "test", label);
    });
    out4.textures_delta.clear();
    assert_eq!(
        color,
        Color32::BLUE,
        "palette swatch must activate via AccessKit / UIA Invoke"
    );
}

#[test]
fn shortcut_tool_and_label_honor_all_three_single_key_modes() {
    // Enabled: unmodified single keys and Ctrl+ keys both active.
    assert_eq!(
        shortcut_tool(egui::Key::V, false, false, SingleKeyShortcutMode::Enabled),
        Some(Tool::Select)
    );
    assert_eq!(
        shortcut_tool(egui::Key::V, false, true, SingleKeyShortcutMode::Enabled),
        None
    );
    assert_eq!(
        shortcut_tool(egui::Key::R, true, false, SingleKeyShortcutMode::Enabled),
        Some(Tool::Rectangle2)
    );
    assert_eq!(
        shortcut_label(Tool::Select, SingleKeyShortcutMode::Enabled).as_deref(),
        Some("V")
    );
    assert_eq!(
        shortcut_label(Tool::Rectangle2, SingleKeyShortcutMode::Enabled).as_deref(),
        Some("Ctrl+R")
    );

    // RequireAlt: unmodified single keys blocked, Alt+<key> fires, Ctrl+ stays active.
    assert_eq!(
        shortcut_tool(
            egui::Key::V,
            false,
            false,
            SingleKeyShortcutMode::RequireAlt
        ),
        None
    );
    assert_eq!(
        shortcut_tool(egui::Key::V, false, true, SingleKeyShortcutMode::RequireAlt),
        Some(Tool::Select)
    );
    assert_eq!(
        shortcut_tool(egui::Key::R, true, false, SingleKeyShortcutMode::RequireAlt),
        Some(Tool::Rectangle2)
    );
    assert_eq!(
        shortcut_label(Tool::Select, SingleKeyShortcutMode::RequireAlt).as_deref(),
        Some("Alt+V")
    );
    assert_eq!(
        shortcut_label(Tool::Rectangle2, SingleKeyShortcutMode::RequireAlt).as_deref(),
        Some("Ctrl+R")
    );

    // Disabled: single keys never fire and omit label; Ctrl+ stays active.
    assert_eq!(
        shortcut_tool(egui::Key::V, false, false, SingleKeyShortcutMode::Disabled),
        None
    );
    assert_eq!(
        shortcut_tool(egui::Key::V, false, true, SingleKeyShortcutMode::Disabled),
        None
    );
    assert_eq!(
        shortcut_tool(egui::Key::R, true, false, SingleKeyShortcutMode::Disabled),
        Some(Tool::Rectangle2)
    );
    assert_eq!(
        shortcut_label(Tool::Select, SingleKeyShortcutMode::Disabled),
        None
    );
    assert_eq!(
        shortcut_label(Tool::Rectangle2, SingleKeyShortcutMode::Disabled).as_deref(),
        Some("Ctrl+R")
    );
}

#[test]
fn cmd_set_single_key_shortcut_mode_updates_page_live() {
    let ctx = egui::Context::default();
    let mut page = headless_page();
    assert_eq!(
        page.single_key_shortcut_mode,
        SingleKeyShortcutMode::Enabled
    );

    page.handle
        .set_single_key_shortcut_mode(SingleKeyShortcutMode::RequireAlt);
    page.drain(&ctx);
    assert_eq!(
        page.single_key_shortcut_mode,
        SingleKeyShortcutMode::RequireAlt
    );

    page.handle
        .set_single_key_shortcut_mode(SingleKeyShortcutMode::Disabled);
    page.drain(&ctx);
    assert_eq!(
        page.single_key_shortcut_mode,
        SingleKeyShortcutMode::Disabled
    );
}

#[test]
fn board_select_next_and_prev_object_cycles_and_wraps() {
    let mut board = Board::new();
    assert_eq!(board.select_next_object(), None);
    assert_eq!(board.select_prev_object(), None);

    for i in 0..3 {
        board.add_object(model::DrawObject::new(
            i,
            model::Kind::Rect,
            Geom::Box {
                l: i as f32 * 10.0,
                t: 0.0,
                r: i as f32 * 10.0 + 8.0,
                b: 8.0,
                round: 0.0,
                oval: false,
            },
        ));
    }
    board.selected.clear();

    assert_eq!(board.select_next_object(), Some(0));
    assert_eq!(board.selected, vec![0]);
    assert_eq!(board.select_next_object(), Some(1));
    assert_eq!(board.select_next_object(), Some(2));
    assert_eq!(board.select_next_object(), Some(0));

    assert_eq!(board.select_prev_object(), Some(2));
    assert_eq!(board.select_prev_object(), Some(1));
    assert_eq!(board.select_prev_object(), Some(0));

    board.selected.clear();
    assert_eq!(board.select_prev_object(), Some(2));
}
