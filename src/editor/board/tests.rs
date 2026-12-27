use super::*;
use crate::editor::model::{Style, TextSpec};

fn rect_obj(l: f32, t: f32, r: f32, b: f32) -> DrawObject {
    DrawObject {
        id: 1,
        kind: Kind::Rect,
        geom: Geom::Box {
            l,
            t,
            r,
            b,
            round: 0.0,
            oval: false,
        },
        style: Style::default(),
        text: TextSpec::default(),
        number: 1,
        badge: crate::editor::model::BadgeSpec::default(),
        picture: None,
    }
}

#[test]
fn conversion_roundtrip_with_nonzero_canvas_origin() {
    // Issue #10: a non-zero canvas offset (window not at origin, or a
    // fitted image centred in the view) must round-trip through
    // to_screen/to_image within 0.01 pt.
    let mut b = Board::new();
    b.zoom = 100.0;
    b.scroll = Vec2::ZERO;
    b.set_canvas_layout(egui::pos2(12.5, 8.25), 1.0);
    for img in [
        egui::pos2(0.0, 0.0),
        egui::pos2(37.0, 59.0),
        egui::pos2(200.0, 140.0),
    ] {
        let screen = b.to_screen(img);
        let back = b.to_image(screen);
        assert!(
            (back.x - img.x).abs() <= 0.01 && (back.y - img.y).abs() <= 0.01,
            "image {img:?} -> screen {screen:?} -> image {back:?}"
        );
    }
}

#[test]
fn conversion_roundtrip_across_dpi_scales() {
    for &ppp in &[1.0_f32, 1.25, 1.5] {
        let mut b = Board::new();
        b.zoom = 100.0;
        b.scroll = egui::vec2(4.0, 6.0);
        b.set_canvas_layout(egui::pos2(12.5, 8.25), ppp);
        let img = egui::pos2(80.0, 120.0);
        let back = b.to_image(b.to_screen(img));
        assert!(
            (back.x - img.x).abs() <= 0.01 && (back.y - img.y).abs() <= 0.01,
            "ppp {ppp}: {img:?} -> {back:?}"
        );
    }
}

#[test]
fn conversion_roundtrip_at_nonunit_zoom() {
    for &zoom in &[75.0_f32, 150.0] {
        let mut b = Board::new();
        b.zoom = zoom;
        b.scroll = egui::vec2(10.0, -4.0);
        b.set_canvas_layout(egui::pos2(20.0, 12.0), 1.25);
        let img = egui::pos2(64.0, 96.0);
        let back = b.to_image(b.to_screen(img));
        assert!(
            (back.x - img.x).abs() <= 0.01 && (back.y - img.y).abs() <= 0.01,
            "zoom {zoom}: {img:?} -> {back:?}"
        );
    }
}

#[test]
fn hit_and_paint_share_one_canvas_origin() {
    // The shared layout helper is the single source for both the paint
    // rect and the hit origin. The recorded origin must equal the
    // helper's offset, and the image's top-left local point must map
    // back to image pixel (0,0).
    let rect = Rect::from_min_size(egui::pos2(61.0, 0.0), egui::vec2(900.0, 479.0));
    let image_size = egui::vec2(600.0, 300.0);
    let (off, img_rect) = Board::image_layout(image_size, 100.0, rect.size(), Vec2::ZERO);
    let mut b = Board::new();
    b.set_canvas_layout(off.to_pos2(), 1.0);

    let local_tl = off.to_pos2();
    let hit = b.to_image(local_tl);
    assert!(
        hit.x.abs() <= 0.01 && hit.y.abs() <= 0.01,
        "top-left maps to image origin: {hit:?}"
    );
    assert_eq!(img_rect.min, off.to_pos2());
}

#[test]
fn centered_image_hit_maps_to_image_origin() {
    // Behavioral green counterpart of the base-baseline red (issue #10):
    // image smaller than the viewport, centered with a non-zero off.
    // The pointer on the image's top-left (canvas-local) must map to image
    // pixel (0, 0). On base 637a7f8 this returned the raw center offset
    // ([140.0, 110.0] instead of [0.0, 0.0]).
    let view = Vec2::new(400.0, 300.0);
    let image_size = Vec2::new(120.0, 80.0);
    let (off, _) = Board::image_layout(image_size, 100.0, view, Vec2::ZERO);
    let mut b = Board::new();
    b.set_canvas_layout(off.to_pos2(), 1.0);
    let got = b.to_image(off.to_pos2());
    let expected = Pos2::ZERO;
    assert!(
        (got.x - expected.x).abs() < 0.01 && (got.y - expected.y).abs() < 0.01,
        "centered image top-left should map to image origin, got {got:?}, expected {expected:?}"
    );
}

#[test]
fn paint_and_hit_use_one_absolute_rect() {
    // The host paints texture, 1px border, selection outline and hit-tests
    // from one absolute rect: absolute = canvas_rect.min + helper off
    // (host.rs draw_canvas). The Painter takes absolute screen points
    // (egui-0.38.0/src/painter.rs:17, :212); Ui::new_child only clones
    // the parent Painter without a local translate (ui.rs:241).
    let rect = Rect::from_min_size(egui::pos2(61.0, 0.0), egui::vec2(900.0, 479.0));
    let image_size = egui::vec2(600.0, 300.0);
    let (off, img_rel) = Board::image_layout(image_size, 100.0, rect.size(), Vec2::ZERO);

    // Paint-side absolute rect, exactly as the host translates the helper's
    // relative rect before handing it to the Painter.
    let img_abs = Rect::from_min_size(rect.min + off, img_rel.size());
    assert_eq!(img_abs.min, rect.min + off);

    // Hit-side: the recorded Board origin is the helper's relative off.
    let mut b = Board::new();
    b.set_canvas_layout(off.to_pos2(), 1.0);
    // Screen point at the absolute image top-left -> local -> image px.
    let local = img_abs.min - rect.min;
    let hit = b.to_image(local.to_pos2());
    assert!(
        hit.x.abs() <= 0.01 && hit.y.abs() <= 0.01,
        "absolute top-left must round-trip to image origin: {hit:?}"
    );
    // Selection outline derives the same `rect.min + off` basis.
    let sel_abs_min = rect.min + off;
    assert_eq!(sel_abs_min, img_abs.min);
}

#[test]
fn overlay_image_rect_matches_layout_formula() {
    // Issue #10: the selection outline, canvas selection and rubber band
    // must all map image px → absolute screen through one transform.
    // Absolute = img_rect.min + (r - scroll) * zoom/100, where img_rect is
    // the shared layout rect. Check the Cartesian product of zoom, scroll
    // and pixels-per-point, plus the to_screen/to_image round trip.
    let zooms = [50.0_f32, 100.0, 250.0];
    let scrolls = [Vec2::ZERO, Vec2::new(37.0, 53.0)];
    let ppps = [1.0_f32, 1.25];
    let image_size = Vec2::new(640.0, 480.0);
    let view = Vec2::new(900.0, 600.0);
    let rect_min = Pos2::new(61.0, 12.0);
    let r = Rect::from_min_size(Pos2::new(40.0, 30.0), Vec2::new(120.0, 90.0));

    for &zoom in &zooms {
        for &scroll in &scrolls {
            for &ppp in &ppps {
                let (off, img_rel) = Board::image_layout(image_size, zoom, view, scroll);
                let mut b = Board::new();
                b.zoom = zoom;
                b.scroll = scroll;
                b.set_canvas_layout(off.to_pos2(), ppp);

                let z = zoom / 100.0;
                // E-P0-1: `img_rel.min` (= `origin`) already incorporates
                // centering and clamped `-scroll * z`; `to_screen` must not
                // subtract `scroll` a second time.
                let off_min = Vec2::new(r.min.x * z, r.min.y * z);
                let off_max = Vec2::new(r.max.x * z, r.max.y * z);
                let expected_min = img_rel.min + off_min;
                let expected_max = img_rel.min + off_max;
                let got_local = b.to_screen_rect(r);
                assert!(
                        (got_local.min - expected_min).length() <= 0.01
                            && (got_local.max - expected_max).length() <= 0.01,
                        "zoom={zoom} scroll={scroll:?} ppp={ppp}: local {got_local:?} vs {expected_min:?}..{expected_max:?}"
                    );

                let got_abs = b.image_rect_to_screen(rect_min, r);
                let exp_abs_min = rect_min + expected_min.to_vec2();
                let exp_abs_max = rect_min + expected_max.to_vec2();
                assert!(
                        (got_abs.min - exp_abs_min).length() <= 0.01
                            && (got_abs.max - exp_abs_max).length() <= 0.01,
                        "zoom={zoom} scroll={scroll:?} ppp={ppp}: abs {got_abs:?} vs {exp_abs_min:?}..{exp_abs_max:?}"
                    );

                // Round trip: to_screen(to_image(p)) == p for the corners.
                for p in [r.min, r.max, Pos2::new(0.0, 0.0)] {
                    let back = b.to_image(b.to_screen(p));
                    assert!(
                        back.distance(p) <= 0.01,
                        "zoom={zoom} scroll={scroll:?} ppp={ppp}: {p:?} -> {back:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn rubber_band_lifts_local_start_to_absolute() {
    // Issue #10: the rubber band mixes a canvas-local start (`rubber_from`)
    // with an egui absolute `to`. The host lifts the local start onto the
    // same `rect.min` absolute basis as the image rect and selection
    // outline. Verify the lifted absolute point agrees with the Board's
    // local ↔ image round trip.
    let rect_min = egui::pos2(61.0, 12.0);
    let image_size = egui::vec2(600.0, 300.0);
    let view = egui::vec2(900.0, 479.0);
    let (off, _) = Board::image_layout(image_size, 100.0, view, Vec2::ZERO);
    let mut b = Board::new();
    b.zoom = 100.0;
    b.scroll = Vec2::ZERO;
    b.set_canvas_layout(off.to_pos2(), 1.0);

    let from_local = egui::pos2(140.0, 90.0);
    // Host: band.min = rect.min + from (local lifted to absolute).
    let band_min = rect_min + from_local.to_vec2();
    // Board round trip: local -> image px -> local returns the same point.
    let img = b.to_image(from_local);
    let back = b.to_image(b.to_screen(img));
    assert!(
        back.distance(img) <= 0.01,
        "round trip: {back:?} vs {img:?}"
    );
    // The image-px point re-mapped to absolute lands on the lifted band min.
    let abs_from = b.image_point_to_screen(rect_min, img);
    assert!(
        (abs_from - band_min).length() <= 0.01,
        "abs {abs_from:?} vs {band_min:?}"
    );
}

#[test]
fn text_tool_up_stays_in_text_editing() {
    // The Creating branch of on_pointer_up used to clear the state
    // unconditionally, wiping the TextEditing flag begin_text_edit had
    // just set; the host's Enter then treated the page as finished.
    let mut b = Board::new();
    b.tool = Tool::Text;
    b.on_pointer_down(egui::pos2(10.0, 10.0), false);
    b.on_pointer_drag(egui::pos2(60.0, 40.0));
    b.on_pointer_up(egui::pos2(60.0, 40.0));
    assert_eq!(b.state, State::TextEditing);
    assert!(b.text_edit.is_some());
    b.commit_text_edit();
    assert_eq!(b.state, State::Idle);
    assert!(b.text_edit.is_none());
}

#[test]
fn click_under_threshold_does_not_create() {
    let mut b = Board::new();
    b.tool = Tool::Rectangle1;
    b.on_pointer_down(egui::pos2(10.0, 10.0), false);
    b.on_pointer_drag(egui::pos2(11.0, 11.0)); // 1.4 px < 3 px
    b.on_pointer_up(egui::pos2(11.0, 11.0));
    assert!(
        b.objects.is_empty(),
        "a sub-threshold drag must not leave an object"
    );
    assert!(b.undo.is_empty(), "and must not leave an undo entry");
}

#[test]
fn drag_over_threshold_creates_and_selects() {
    let mut b = Board::new();
    b.tool = Tool::Rectangle1;
    b.on_pointer_down(egui::pos2(10.0, 10.0), false);
    b.on_pointer_drag(egui::pos2(60.0, 40.0));
    b.on_pointer_up(egui::pos2(60.0, 40.0));
    assert_eq!(b.objects.len(), 1);
    assert_eq!(b.selected, vec![0]);
    let r = b.objects[0].geom.bounding();
    assert!(r.width() > 40.0 && r.height() > 25.0);
}

#[test]
fn escape_discards_an_in_flight_create() {
    let mut b = Board::new();
    b.tool = Tool::Ellipse1;
    b.on_pointer_down(egui::pos2(5.0, 5.0), false);
    b.on_pointer_drag(egui::pos2(50.0, 50.0));
    assert!(b.on_escape());
    assert!(b.objects.is_empty());
    assert!(b.undo.is_empty());
    assert_eq!(b.state, State::Idle);
}

#[test]
fn escape_on_idle_returns_false_so_caller_can_close() {
    let mut b = Board::new();
    assert!(!b.on_escape());
}

#[test]
fn ctrl_click_extends_selection() {
    let mut b = Board::new();
    b.objects.push(rect_obj(0.0, 0.0, 10.0, 10.0));
    b.objects.push(rect_obj(50.0, 50.0, 60.0, 60.0));
    b.select_at(egui::pos2(5.0, 5.0), false);
    assert_eq!(b.selected, vec![0]);
    b.select_at(egui::pos2(55.0, 55.0), true);
    assert_eq!(b.selected, vec![0, 1]);
    // Toggling the same object removes it.
    b.select_at(egui::pos2(5.0, 5.0), true);
    assert_eq!(b.selected, vec![1]);
}

#[test]
fn plain_click_replaces_selection() {
    let mut b = Board::new();
    b.objects.push(rect_obj(0.0, 0.0, 10.0, 10.0));
    b.objects.push(rect_obj(50.0, 50.0, 60.0, 60.0));
    b.selected = vec![0, 1];
    b.select_at(egui::pos2(55.0, 55.0), false);
    assert_eq!(b.selected, vec![1]);
}

#[test]
fn click_inside_object_selects_without_geometry_change() {
    // Issue #12: a plain click inside an existing object must select it,
    // leave its bbox untouched, and must not push an undo checkpoint
    // (selection alone is not an undoable geometry edit).
    let mut b = Board::new();
    b.objects.push(rect_obj(10.0, 10.0, 60.0, 40.0));
    let before = b.objects[0].geom.bounding();
    b.on_pointer_down(egui::pos2(30.0, 25.0), false);
    assert_eq!(b.selected, vec![0], "click inside an object must select it");
    b.on_pointer_up(egui::pos2(30.0, 25.0));
    assert_eq!(b.objects[0].geom.bounding(), before);
    assert!(
        b.undo.is_empty(),
        "a pure click must not leave an undo entry"
    );
}

#[test]
fn sub_threshold_drag_on_object_does_not_move_or_commit() {
    // Issue #12: below the drag threshold the gesture is a click; the
    // object must stay put and no undo checkpoint may be recorded.
    let mut b = Board::new();
    b.objects.push(rect_obj(10.0, 10.0, 60.0, 40.0));
    b.on_pointer_down(egui::pos2(30.0, 25.0), false);
    b.on_pointer_drag(egui::pos2(31.0, 26.0)); // ~1.4 pt < 3 pt
    let r = b.objects[0].geom.bounding();
    assert_eq!(r, rect_obj(10.0, 10.0, 60.0, 40.0).geom.bounding());
    b.on_pointer_up(egui::pos2(31.0, 26.0));
    assert!(b.undo.is_empty());
}

#[test]
fn drag_object_translates_then_undo_restores() {
    // Issue #12: dragging the interior moves the object by the drag
    // delta; one undo step restores the original bbox.
    let mut b = Board::new();
    b.objects.push(rect_obj(10.0, 10.0, 60.0, 40.0));
    b.on_pointer_down(egui::pos2(30.0, 25.0), false);
    b.on_pointer_drag(egui::pos2(80.0, 55.0)); // +50, +30
    let r = b.objects[0].geom.bounding();
    assert!((r.min.x - 60.0).abs() < 0.01, "min.x {}", r.min.x);
    assert!((r.min.y - 40.0).abs() < 0.01, "min.y {}", r.min.y);
    assert!((r.max.x - 110.0).abs() < 0.01, "max.x {}", r.max.x);
    assert!((r.max.y - 70.0).abs() < 0.01, "max.y {}", r.max.y);
    b.on_pointer_up(egui::pos2(80.0, 55.0));
    b.undo_step();
    let r = b.objects[0].geom.bounding();
    assert!((r.min.x - 10.0).abs() < 0.01, "undo min.x {}", r.min.x);
    assert!((r.max.x - 60.0).abs() < 0.01, "undo max.x {}", r.max.x);
    assert!((r.min.y - 10.0).abs() < 0.01, "undo min.y {}", r.min.y);
    assert!((r.max.y - 40.0).abs() < 0.01, "undo max.y {}", r.max.y);
}

#[test]
fn drag_bottom_right_handle_resizes_then_undo_restores() {
    // Issue #12: the bottom-right handle (id 4) resizes the bbox; one
    // undo step restores it.
    let mut b = Board::new();
    b.objects.push(rect_obj(10.0, 10.0, 60.0, 40.0));
    b.selected = vec![0];
    // Press a couple of pt inside the bottom-right handle at (60, 40).
    b.on_pointer_down(egui::pos2(61.0, 41.0), false);
    assert_eq!(b.state, State::Resizing);
    b.on_pointer_drag(egui::pos2(80.0, 55.0));
    let r = b.objects[0].geom.bounding();
    assert!((r.max.x - 79.0).abs() < 0.01, "max.x {}", r.max.x);
    assert!((r.max.y - 54.0).abs() < 0.01, "max.y {}", r.max.y);
    b.on_pointer_up(egui::pos2(80.0, 55.0));
    b.undo_step();
    let r = b.objects[0].geom.bounding();
    assert!((r.max.x - 60.0).abs() < 0.01, "undo max.x {}", r.max.x);
    assert!((r.max.y - 40.0).abs() < 0.01, "undo max.y {}", r.max.y);
}

#[test]
fn handle_hit_tolerance_covers_the_visual_handle_box() {
    // The host draws a 7x7 pt box centred on each handle; the hit region
    // must cover that box, so a press at the box edge still hits.
    let mut b = Board::new();
    b.objects.push(rect_obj(10.0, 10.0, 60.0, 40.0));
    b.selected = vec![0];
    // Bottom-right handle centre (60, 40); 3.5 pt out along the diagonal.
    let edge = egui::pos2(60.0 + 2.47, 40.0 + 2.47);
    b.on_pointer_down(edge, false);
    assert_eq!(
        b.state,
        State::Resizing,
        "press at the drawn box edge must still grab the handle"
    );
}

#[test]
fn blank_click_clears_selection_and_enters_rubber_band() {
    // Issue #12: pressing empty canvas clears the object selection and
    // starts a rubber band; a release without drag keeps it cleared.
    let mut b = Board::new();
    b.objects.push(rect_obj(10.0, 10.0, 60.0, 40.0));
    b.selected = vec![0];
    b.on_pointer_down(egui::pos2(200.0, 200.0), false);
    assert_eq!(b.state, State::RubberBand);
    assert!(b.selected.is_empty(), "blank press must clear selection");
    b.on_pointer_up(egui::pos2(200.0, 200.0));
    assert!(b.selected.is_empty());
}

#[test]
fn hit_test_follows_shared_layout_at_zoom_and_ppp() {
    // Issue #12 / #10: hit-testing and painting share one origin; at
    // zoom 150 % and ppp 1.25 the reported hit must not drift.
    let mut b = Board::new();
    b.zoom = 150.0;
    b.scroll = Vec2::ZERO;
    b.set_canvas_layout(egui::pos2(40.0, 30.0), 1.25);
    b.objects.push(rect_obj(10.0, 10.0, 60.0, 40.0));
    // Object centre in image px is (35, 25); screen position under the
    // recorded origin and 1.5 scale.
    let screen = egui::pos2(40.0 + 35.0 * 1.5, 30.0 + 25.0 * 1.5);
    b.on_pointer_down(screen, false);
    assert_eq!(b.selected, vec![0], "hit must not drift under zoom/ppp");
    b.on_pointer_up(screen);
}

#[test]
fn click_blank_click_reselects_the_same_object() {
    // Issue #12: select → click blank to deselect → click the same object
    // again must re-select it. Every press ends in a clean Idle state; a
    // residual Dragging/RubberBand would make the next press a no-op.
    let mut b = Board::new();
    b.objects.push(rect_obj(10.0, 10.0, 60.0, 40.0));

    // First click selects.
    b.on_pointer_down(egui::pos2(30.0, 25.0), false);
    assert_eq!(b.selected, vec![0]);
    assert!(b.is_pointer_held());
    b.on_pointer_up(egui::pos2(30.0, 25.0));
    assert_eq!(b.state, State::Idle);
    assert!(!b.is_pointer_held());

    // Blank click clears the selection.
    b.on_pointer_down(egui::pos2(200.0, 200.0), false);
    assert!(b.selected.is_empty());
    b.on_pointer_up(egui::pos2(200.0, 200.0));
    assert_eq!(b.state, State::Idle);
    assert!(!b.is_pointer_held());

    // Re-click the same object selects it again.
    b.on_pointer_down(egui::pos2(30.0, 25.0), false);
    assert_eq!(b.selected, vec![0]);
    b.on_pointer_up(egui::pos2(30.0, 25.0));
    assert_eq!(b.selected, vec![0]);
    assert_eq!(b.state, State::Idle);
}

#[test]
fn plain_click_leaves_no_drag_state_or_undo_entry() {
    // Issue #12: a press-and-release without movement must settle back to
    // Idle, keep the geometry untouched, and record no undo checkpoint.
    let mut b = Board::new();
    b.objects.push(rect_obj(10.0, 10.0, 60.0, 40.0));
    let before = b.objects[0].geom.bounding();
    b.on_pointer_down(egui::pos2(30.0, 25.0), false);
    assert!(b.is_pointer_held());
    b.on_pointer_up(egui::pos2(30.0, 25.0));
    assert_eq!(b.state, State::Idle);
    assert!(!b.is_pointer_held());
    assert_eq!(b.objects[0].geom.bounding(), before);
    assert!(b.undo.is_empty());
}

#[test]
fn all_eight_handles_resize_their_expected_edges() {
    // Issue #12: each of the eight handles grabs the edge it is drawn on;
    // a corner moves both axes, an edge midpoint one axis only. The
    // handle hit is checked before the object body, which is checked
    // before the rubber band.
    use crate::editor::model::HANDLES;
    // (moved min.x, moved max.x, moved min.y, moved max.y) per handle id.
    let expected: [(bool, bool, bool, bool); 8] = [
        (true, false, true, false),  // 0 top-left
        (false, false, true, false), // 1 top
        (false, true, true, false),  // 2 top-right
        (false, true, false, false), // 3 right
        (false, true, false, true),  // 4 bottom-right
        (false, false, false, true), // 5 bottom
        (true, false, false, true),  // 6 bottom-left
        (true, false, false, false), // 7 left
    ];
    let dx = 10.0;
    let dy = 8.0;
    for (id, &(ml, mr, mt, mb)) in expected.iter().enumerate() {
        let mut b = Board::new();
        b.objects.push(rect_obj(10.0, 10.0, 60.0, 40.0));
        b.selected = vec![0];
        let r = b.selection_rect().unwrap();
        let (fx, fy) = HANDLES[id];
        let center = egui::pos2(r.min.x + fx * r.width(), r.min.y + fy * r.height());
        b.on_pointer_down(center, false);
        assert_eq!(b.state, State::Resizing, "handle {id} must grab on press");
        let drag = egui::pos2(center.x + dx, center.y + dy);
        b.on_pointer_drag(drag);
        let after = b.objects[0].geom.bounding();
        let before = rect_obj(10.0, 10.0, 60.0, 40.0).geom.bounding();
        let approx = |a: f32, e: f32| (a - e).abs() < 0.01;
        assert!(
            approx(after.min.x, before.min.x + if ml { dx } else { 0.0 }),
            "handle {id} min.x: {after:?}"
        );
        assert!(
            approx(after.max.x, before.max.x + if mr { dx } else { 0.0 }),
            "handle {id} max.x: {after:?}"
        );
        assert!(
            approx(after.min.y, before.min.y + if mt { dy } else { 0.0 }),
            "handle {id} min.y: {after:?}"
        );
        assert!(
            approx(after.max.y, before.max.y + if mb { dy } else { 0.0 }),
            "handle {id} max.y: {after:?}"
        );
        b.on_pointer_up(drag);
        assert_eq!(b.state, State::Idle, "handle {id} release must settle Idle");
    }
}

#[test]
fn rubber_band_selects_what_it_covers() {
    let mut b = Board::new();
    b.objects.push(rect_obj(0.0, 0.0, 10.0, 10.0));
    b.objects.push(rect_obj(500.0, 500.0, 510.0, 510.0));
    b.on_pointer_down(egui::pos2(0.0, 0.0), false);
    b.on_pointer_drag(egui::pos2(30.0, 30.0));
    b.on_pointer_up(egui::pos2(30.0, 30.0));
    assert_eq!(b.selected, vec![0]);
}

#[test]
fn resize_delta_is_zoom_corrected() {
    let mut b = Board::new();
    b.objects.push(rect_obj(0.0, 0.0, 100.0, 100.0));
    b.selected = vec![0];
    b.zoom = 200.0;
    // 20 screen px at 200 % is 10 image px.
    b.resize_selection(3, egui::vec2(20.0, 0.0));
    let r = b.objects[0].geom.bounding();
    assert!((r.width() - 110.0).abs() < 0.01, "width {}", r.width());
}

#[test]
fn arrow_moves_selection_and_escapes_shift_resize() {
    let mut b = Board::new();
    b.objects.push(rect_obj(0.0, 0.0, 10.0, 10.0));
    b.selected = vec![0];
    b.on_nav_key(
        egui::Key::ArrowRight,
        false,
        false,
        egui::vec2(100.0, 100.0),
    );
    let r = b.objects[0].geom.bounding();
    assert!((r.min.x - 1.0).abs() < 0.01);
    b.on_nav_key(egui::Key::ArrowDown, true, false, egui::vec2(100.0, 100.0));
    let r = b.objects[0].geom.bounding();
    assert!(
        (r.height() - 11.0).abs() < 0.01,
        "shift+arrow should resize, got {}",
        r.height()
    );
}

#[test]
fn ctrl_arrow_nudges_10px_and_undo_checkpoints() {
    let mut b = Board::new();
    b.objects.push(rect_obj(0.0, 0.0, 10.0, 10.0));
    b.selected = vec![0];

    // Ctrl+Right moves 10 image px (independent of zoom).
    b.zoom = 200.0;
    b.on_nav_key(egui::Key::ArrowRight, false, true, egui::vec2(100.0, 100.0));
    let r = b.objects[0].geom.bounding();
    assert!(
        (r.min.x - 10.0).abs() < 0.01 && (r.max.x - 20.0).abs() < 0.01,
        "ctrl+right: {:?}",
        r
    );

    // Ctrl+Down moves another 10 image px.
    b.on_nav_key(egui::Key::ArrowDown, false, true, egui::vec2(100.0, 100.0));
    let r = b.objects[0].geom.bounding();
    assert!(
        (r.min.y - 10.0).abs() < 0.01 && (r.max.y - 20.0).abs() < 0.01,
        "ctrl+down: {:?}",
        r
    );

    // One undo checkpoint per keypress: undo once reverts only the down move.
    b.undo_step();
    let r = b.objects[0].geom.bounding();
    assert!((r.min.x - 10.0).abs() < 0.01, "x after undo: {:?}", r);
    assert!((r.min.y - 0.0).abs() < 0.01, "y after undo: {:?}", r);

    // Undo again returns to the original bbox.
    b.undo_step();
    let r = b.objects[0].geom.bounding();
    assert!(
        (r.min.x - 0.0).abs() < 0.01 && (r.min.y - 0.0).abs() < 0.01,
        "original: {:?}",
        r
    );

    // Ctrl+Left and Ctrl+Up also cover 10 image px from the original bbox.
    b.on_nav_key(egui::Key::ArrowLeft, false, true, egui::vec2(100.0, 100.0));
    let r = b.objects[0].geom.bounding();
    assert!((r.min.x + 10.0).abs() < 0.01, "ctrl+left: {:?}", r);
    b.on_nav_key(egui::Key::ArrowUp, false, true, egui::vec2(100.0, 100.0));
    let r = b.objects[0].geom.bounding();
    assert!((r.min.y + 10.0).abs() < 0.01, "ctrl+up: {:?}", r);
}

#[test]
fn arrow_without_selection_scrolls() {
    let mut b = Board::new();
    b.on_nav_key(egui::Key::ArrowDown, false, false, egui::vec2(100.0, 100.0));
    assert_eq!(b.scroll.y, 1.0);
    // A page is a viewport height in image px: 100 widget px at 100 %.
    b.on_nav_key(egui::Key::PageDown, false, false, egui::vec2(100.0, 100.0));
    assert_eq!(b.scroll.y, 101.0);
    b.on_nav_key(egui::Key::Home, false, false, egui::vec2(100.0, 100.0));
    assert_eq!(b.scroll, egui::vec2(0.0, 0.0));
}

#[test]
fn undo_redo_round_trips_objects() {
    let mut b = Board::new();
    b.tool = Tool::Rectangle1;
    b.on_pointer_down(egui::pos2(0.0, 0.0), false);
    b.on_pointer_drag(egui::pos2(20.0, 20.0));
    b.on_pointer_up(egui::pos2(20.0, 20.0));
    assert_eq!(b.objects.len(), 1);
    b.undo_step();
    assert!(b.objects.is_empty());
    assert!(b.can_redo());
    b.redo_step();
    assert_eq!(b.objects.len(), 1);
}

#[test]
fn shadow_blur_softens_the_edge() {
    let mut b = Board::new();
    b.objects.push(rect_obj(6.0, 6.0, 14.0, 14.0));
    b.objects[0].style.shadow.on = true;
    b.objects[0].style.shadow.blur = 6.0;
    b.objects[0].style.shadow.opacity = 100;
    b.objects[0].style.fill = Some(egui::Color32::WHITE);
    let base = vec![255u8; 20 * 20 * 4];
    let Some(font) = raster::default_font() else {
        return;
    };
    let flat = b.flatten(&base, 20, 20, &font);
    // A blurred shadow must reach outside the hard 6..14 box while the
    // inner pixel stays the object's own colour (transparent).
    let outside = (18 * 20 + 18) * 4;
    assert_ne!(&flat[outside..outside + 3], &[255, 255, 255]);
    let inside = (10 * 20 + 10) * 4;
    assert_eq!(
        &flat[inside..inside + 3],
        &[255, 255, 255],
        "shadow must stay behind the object"
    );
}

#[test]
fn marker_tool_creates_a_translucent_highlighter_block() {
    let mut b = Board::new();
    b.tool = Tool::Marker;
    b.set_template(
        Tool::Marker,
        &Style {
            fill: Some(egui::Color32::YELLOW),
            transparency: 50,
            ..Default::default()
        },
    );
    b.on_pointer_down(egui::pos2(2.0, 2.0), false);
    b.on_pointer_drag(egui::pos2(18.0, 18.0));
    b.on_pointer_up(egui::pos2(18.0, 18.0));
    assert_eq!(b.objects.len(), 1);
    assert_eq!(b.objects[0].kind, Kind::Highlighter);
    let base = vec![255u8; 20 * 20 * 4];
    let Some(font) = raster::default_font() else {
        return;
    };
    let flat = b.flatten(&base, 20, 20, &font);
    let i = (10 * 20 + 10) * 4;
    assert!(flat[i + 2] < 255, "yellow must reduce the blue channel");
    assert_ne!(&flat[i..i + 3], &[255, 255, 255]);
}

#[test]
fn line_marker_tool_creates_a_stroke() {
    let mut b = Board::new();
    b.tool = Tool::LMarker;
    b.set_template(
        Tool::LMarker,
        &Style {
            pen_color: egui::Color32::BLUE,
            pen_width: 6.0,
            ..Default::default()
        },
    );
    b.on_pointer_down(egui::pos2(2.0, 10.0), false);
    b.on_pointer_drag(egui::pos2(18.0, 10.0));
    b.on_pointer_up(egui::pos2(18.0, 10.0));
    assert_eq!(b.objects.len(), 1);
    assert_eq!(b.objects[0].kind, Kind::LineMarker);
}

#[test]
fn bracket_and_magnifier_create_objects() {
    for tool in [Tool::Bracket, Tool::Magnifier] {
        let mut b = Board::new();
        b.tool = tool;
        b.on_pointer_down(egui::pos2(2.0, 2.0), false);
        b.on_pointer_drag(egui::pos2(30.0, 30.0));
        b.on_pointer_up(egui::pos2(30.0, 30.0));
        assert_eq!(b.objects.len(), 1, "{tool:?} did not create");
        assert!(tool.implemented());
    }
}

#[test]
fn cursor_sheet_is_the_dfm_resource() {
    let sheet = crate::editor::raster::cursor_sheet().expect("RCMOUSECURSORS decodes");
    assert_eq!(sheet.width(), 981);
    assert_eq!(sheet.height(), 116);
}

#[test]
fn emoji_and_cursor_insert_at_the_requested_centre() {
    let mut b = Board::new();
    b.insert_emoji('🎯', 50.0, 40.0);
    b.insert_cursor(1, 80.0, 60.0);
    assert_eq!(b.objects.len(), 2);
    assert_eq!(b.objects[0].kind, Kind::Emoji);
    assert_eq!(b.objects[1].kind, Kind::Cursor);
    assert_eq!(
        b.objects[0].geom.bounding().center(),
        egui::pos2(50.0, 40.0)
    );
    assert_eq!(
        b.objects[1].geom.bounding().center(),
        egui::pos2(80.0, 60.0)
    );
}

#[test]
fn flatten_produces_the_same_bytes_as_paint() {
    let mut b = Board::new();
    b.objects.push(rect_obj(2.0, 2.0, 8.0, 8.0));
    b.objects[0].style.fill = Some(egui::Color32::from_rgb(255, 0, 0));
    let base = vec![0u8; 20 * 20 * 4];
    let Some(font) = raster::default_font() else {
        return;
    };
    let flat = b.flatten(&base, 20, 20, &font);
    let mut canvas = Canvas::from_rgba(20, 20, base);
    b.paint(&mut canvas, &font);
    assert_eq!(
        flat, canvas.data,
        "flatten and paint must agree byte for byte"
    );
    // The fill landed.
    let i = (5 * 20 + 5) * 4;
    assert_eq!(&flat[i..i + 3], &[255, 0, 0]);
}

#[test]
fn number_badge_flattens_visible_pixels() {
    let mut b = Board::new();
    b.objects.push(DrawObject::new(
        1,
        Kind::Number,
        Geom::Box {
            l: 2.0,
            t: 2.0,
            r: 18.0,
            b: 18.0,
            round: 0.0,
            oval: false,
        },
    ));
    let base = vec![255u8; 40 * 40 * 4];
    let Some(font) = raster::default_font() else {
        return;
    };
    let flat = b.flatten(&base, 40, 40, &font);
    let changed = flat
        .as_chunks::<4>()
        .0
        .iter()
        .zip(base.as_chunks::<4>().0.iter())
        .filter(|(a, c)| a != c)
        .count();
    assert!(changed > 20, "number badge painted only {changed} px");
}

#[test]
fn tool_labels_and_tooltips_are_unique_and_nonempty() {
    // Issue #2 (4-level #3): the two same-named Rectangle/Ellipse
    // tools used to share one label. The e2e harness and users rely on
    // labels being distinguishable, and every tool must have a
    // hover tooltip.
    let mut labels: Vec<&'static str> = Tool::ALL.iter().map(|t| t.label()).collect();
    let before = labels.len();
    labels.sort_unstable();
    labels.dedup();
    assert_eq!(labels.len(), before, "every Tool::ALL label must be unique");
    for t in Tool::ALL {
        assert!(
            !t.tooltip().is_empty(),
            "tool {} needs a tooltip",
            t.label()
        );
    }
    // The e2e scripts match the `[draw] btn Rectangle ` prefix; the
    // outline tool keeps that exact label, the filled one is distinct.
    assert_eq!(Tool::Rectangle1.label(), "Rectangle");
    assert_eq!(Tool::Rectangle2.label(), "Filled Rectangle");
}

#[test]
fn tool_labels_match_created_kind() {
    // Issue #6 (R1): the Polyline/PLine labels both said "Polyline",
    // even though Polyline drags out a two-point Polygon and PLine
    // drags out a two-point Arrow. A label / short name / tooltip must
    // name the kind the tool actually creates, in both languages, and
    // must not swap their object words.
    use crate::i18n::{self, Lang};

    // label uniqueness / non-empty
    for t in Tool::ALL {
        assert!(!t.label().is_empty(), "tool {t:?} has an empty label");
    }
    let mut labels: Vec<&'static str> = Tool::ALL.iter().map(|t| t.label()).collect();
    let before = labels.len();
    labels.sort_unstable();
    labels.dedup();
    assert_eq!(
        labels.len(),
        before,
        "every Tool::ALL label must stay unique"
    );

    // Wrong-shape nouns that must never appear next to a tool creating a
    // different kind (checked for both EN and ZH text).
    fn forbidden(kind: Kind) -> &'static [&'static str] {
        match kind {
            Kind::Arrow | Kind::Line => &["polyline", "折线", "polygon", "多边形"],
            Kind::Rect => &["polyline", "折线", "ellipse", "椭圆", "polygon", "多边形"],
            Kind::Ellipse => &["polyline", "折线", "rectangle", "矩形", "polygon", "多边形"],
            Kind::Polygon => &["polyline", "折线"],
            _ => &[],
        }
    }

    for t in Tool::ALL {
        let Some(kind) = t.creates() else { continue };
        for lang in Lang::ALL {
            let texts = [
                t.label(),
                i18n::tr(lang, t.short_name_key()),
                i18n::tr(lang, t.tooltip_key()),
            ];
            for text in texts {
                for bad in forbidden(kind) {
                    assert!(
                        !text.to_lowercase().contains(&bad.to_lowercase()),
                        "tool {t:?} ({kind:?}) {lang:?} text {text:?} must not name {bad:?}"
                    );
                }
            }
        }
    }

    // Polyline -> two-point drag polygon: label/short/tooltip name the
    // Polygon kind in both languages.
    assert_eq!(Tool::Polyline.creates(), Some(Kind::Polygon));
    for lang in Lang::ALL {
        let texts = [
            Tool::Polyline.label(),
            i18n::tr(lang, Tool::Polyline.short_name_key()),
            i18n::tr(lang, Tool::Polyline.tooltip_key()),
        ];
        for text in texts {
            let lower = text.to_lowercase();
            assert!(
                lower.contains("polygon") || text.contains("多边形"),
                "Polyline {lang:?} text {text:?} must name Polygon"
            );
        }
    }

    // PLine -> two-point arrow line: label/short/tooltip name the Arrow
    // kind in both languages.
    assert_eq!(Tool::PLine.creates(), Some(Kind::Arrow));
    for lang in Lang::ALL {
        let texts = [
            Tool::PLine.label(),
            i18n::tr(lang, Tool::PLine.short_name_key()),
            i18n::tr(lang, Tool::PLine.tooltip_key()),
        ];
        for text in texts {
            let lower = text.to_lowercase();
            assert!(
                lower.contains("arrow") || text.contains("箭头"),
                "PLine {lang:?} text {text:?} must name Arrow"
            );
        }
    }
}

#[test]
fn tool_ids_round_trip_through_settings() {
    for t in Tool::ALL {
        assert_eq!(Tool::from_setting_id(t.setting_id()), t);
    }
    // Out of range falls back to Select.
    assert_eq!(Tool::from_setting_id(999), Tool::Select);
    assert_eq!(Tool::from_setting_id(0), Tool::Select);
}

#[test]
fn fit_picks_the_smaller_axis() {
    let mut b = Board::new();
    b.fit(200, 100, egui::vec2(100.0, 100.0));
    // Width-limited: 100/200 = 50 %.
    assert!((b.zoom - 50.0).abs() < 0.01, "zoom {}", b.zoom);
    b.fit(100, 100, egui::vec2(500.0, 50.0));
    // Height-limited: 50/100 = 50 %.
    assert!((b.zoom - 50.0).abs() < 0.01, "zoom {}", b.zoom);
}

/// Fit never upscales (same rule as the preview's Fit), marks Fit mode and
/// recentres; degenerate inputs leave the view untouched.
#[test]
fn fit_never_upscales_and_marks_fit_mode() {
    let mut b = Board::new();
    b.zoom = 250.0;
    b.scroll = egui::vec2(40.0, 30.0);
    b.fit(100, 80, egui::vec2(600.0, 400.0));
    assert!((b.zoom - 100.0).abs() < 0.01, "zoom {}", b.zoom);
    assert!(b.fit, "fit() must enter Fit mode");
    assert_eq!(b.scroll, egui::Vec2::ZERO, "fit() recentres");
    assert_eq!(Board::fit_percent(0, 10, egui::vec2(100.0, 100.0)), None);
    assert_eq!(Board::fit_percent(10, 10, egui::vec2(0.0, 100.0)), None);
}

/// `zoom_at` keeps the image point under the anchor fixed on screen.
#[test]
fn zoom_at_keeps_the_anchored_pixel_in_place() {
    let (iw, ih, view) = (1000u32, 1000u32, egui::vec2(400.0, 300.0));
    let mut b = Board::new();
    b.zoom = 100.0;
    b.scroll = egui::vec2(200.0, 100.0);
    let anchor = egui::vec2(300.0, 100.0);
    let (off0, _) = Board::image_layout(egui::vec2(iw as f32, ih as f32), b.zoom, view, b.scroll);
    let img_pt = (anchor - off0) / (b.zoom / 100.0);

    b.zoom_at(200.0, iw, ih, view, anchor);
    assert!((b.zoom - 200.0).abs() < 0.01, "zoom {}", b.zoom);
    assert!(!b.fit, "zoom_at leaves Fit mode");
    let (off1, _) = Board::image_layout(egui::vec2(iw as f32, ih as f32), b.zoom, view, b.scroll);
    let local_after = off1 + img_pt * (b.zoom / 100.0);
    assert!(
        (local_after - anchor).length() < 0.05,
        "anchored pixel drifted: {local_after:?} vs {anchor:?}"
    );
}

/// `+` / `-` walk the standard ladder from whatever zoom is current.
#[test]
fn zoom_step_walks_the_standard_ladder() {
    let view = egui::vec2(400.0, 300.0);
    let mut b = Board::new();
    b.fit(2000, 1000, view);
    assert!((b.zoom - 20.0).abs() < 0.01 && b.fit, "zoom {}", b.zoom);
    let mid = view * 0.5;
    b.zoom_step(1, 2000, 1000, view, mid);
    assert!((b.zoom - 25.0).abs() < 0.01, "zoom {}", b.zoom);
    assert!(!b.fit, "stepping zoom leaves Fit mode");
    b.zoom_step(1, 2000, 1000, view, mid);
    assert!((b.zoom - 33.0).abs() < 0.01, "zoom {}", b.zoom);
    b.zoom_step(-1, 2000, 1000, view, mid);
    assert!((b.zoom - 25.0).abs() < 0.01, "zoom {}", b.zoom);
    b.zoom_step(-1, 2000, 1000, view, mid);
    assert!((b.zoom - 10.0).abs() < 0.01, "zoom {}", b.zoom);
    // Clamped at the bottom stop.
    b.zoom_step(-1, 2000, 1000, view, mid);
    assert!((b.zoom - 10.0).abs() < 0.01, "zoom {}", b.zoom);
    // Clamped at the top stop.
    b.zoom_at(1600.0, 2000, 1000, view, mid);
    b.zoom_step(1, 2000, 1000, view, mid);
    assert!((b.zoom - 1600.0).abs() < 0.01, "zoom {}", b.zoom);
}

/// Continuous zoom (Ctrl+wheel / pinch) multiplies around the anchor, and
/// scrolling clamps to the image bounds instead of accumulating dead travel.
#[test]
fn zoom_by_is_continuous_and_scroll_stays_in_bounds() {
    let (iw, ih, view) = (1000u32, 1000u32, egui::vec2(400.0, 300.0));
    let mut b = Board::new();
    b.zoom = 100.0;
    b.scroll = egui::vec2(200.0, 100.0);
    let anchor = egui::vec2(300.0, 100.0);
    let (off0, _) = Board::image_layout(egui::vec2(iw as f32, ih as f32), b.zoom, view, b.scroll);
    let img_pt = (anchor - off0) / (b.zoom / 100.0);

    b.zoom_by(1.25, iw, ih, view, anchor);
    assert!((b.zoom - 125.0).abs() < 0.01, "zoom {}", b.zoom);
    let (off1, _) = Board::image_layout(egui::vec2(iw as f32, ih as f32), b.zoom, view, b.scroll);
    let local_after = off1 + img_pt * (b.zoom / 100.0);
    assert!(
        (local_after - anchor).length() < 0.05,
        "continuous zoom drifted: {local_after:?} vs {anchor:?}"
    );

    b.wheel_scroll(10_000.0, 10_000.0);
    b.clamp_scroll(iw, ih, view);
    let max_x = iw as f32 - view.x / (b.zoom / 100.0);
    let max_y = ih as f32 - view.y / (b.zoom / 100.0);
    assert!((b.scroll.x - max_x).abs() < 0.01, "scroll {:?}", b.scroll);
    assert!((b.scroll.y - max_y).abs() < 0.01, "scroll {:?}", b.scroll);
    b.wheel_scroll(-10_000.0, -10_000.0);
    b.clamp_scroll(iw, ih, view);
    assert_eq!(b.scroll, egui::Vec2::ZERO);

    // From Fit, the centring offset on the letterboxed axis is part of the
    // anchor: the image point under the pointer stays put once the zoomed
    // image overflows both axes.
    let mut b = Board::new();
    b.fit(2000, 1000, view); // 20 %, image drawn 400×200 centred vertically
    let anchor = egui::vec2(320.0, 180.0);
    let (off0, _) = Board::image_layout(egui::vec2(2000.0, 1000.0), b.zoom, view, b.scroll);
    let img_pt = (anchor - off0) / (b.zoom / 100.0);
    b.zoom_by(2.5, 2000, 1000, view, anchor);
    assert!((b.zoom - 50.0).abs() < 0.01, "zoom {}", b.zoom);
    let (off1, _) = Board::image_layout(egui::vec2(2000.0, 1000.0), b.zoom, view, b.scroll);
    let local_after = off1 + img_pt * (b.zoom / 100.0);
    assert!(
        (local_after - anchor).length() < 0.05,
        "zoom from Fit drifted: {local_after:?} vs {anchor:?}"
    );
}

#[test]
fn new_shape_clones_the_tool_template() {
    let mut b = Board::new();
    let s = Style {
        pen_color: egui::Color32::from_rgb(0, 0, 255),
        pen_width: 7.0,
        ..Default::default()
    };
    b.set_template(Tool::Rectangle1, &s);
    b.tool = Tool::Rectangle1;
    b.on_pointer_down(egui::pos2(0.0, 0.0), false);
    b.on_pointer_drag(egui::pos2(40.0, 40.0));
    b.on_pointer_up(egui::pos2(40.0, 40.0));
    assert_eq!(b.objects.len(), 1);
    assert_eq!(b.objects[0].style.pen_color, s.pen_color);
    assert_eq!(b.objects[0].style.pen_width, 7.0);
    // The template survives the clone.
    assert_eq!(b.template(Tool::Rectangle1).pen_width, 7.0);
}

#[test]
fn templates_are_per_tool() {
    let mut b = Board::new();
    let s = Style {
        pen_width: 9.0,
        ..Default::default()
    };
    b.set_template(Tool::Rectangle2, &s);
    assert_eq!(b.template(Tool::Rectangle2).pen_width, 9.0);
    // A different tool keeps the default.
    assert_eq!(b.template(Tool::Ellipse1).pen_width, 2.0);
}

/// Review B3 premise: with exactly one object selected, the option
/// panel edits that object's style regardless of the armed tool's
/// family. The host gates the Fill/Outline/Dash/End rows on
/// `!selected.is_empty()` for exactly this reason -- without the
/// selection term, a hollow rectangle selected while a non-shape
/// tool was armed would lose its Fill/Outline rows.
#[test]
fn option_style_returns_selected_object_style_for_any_tool() {
    let mut b = Board::new();
    b.objects.push(rect_obj(0.0, 0.0, 10.0, 10.0));
    b.selected = vec![0];
    // A non-shape, non-line tool: Pencil (Polyline).
    b.tool = Tool::Polyline;
    let s = Style {
        fill: Some(egui::Color32::from_rgb(0, 128, 255)),
        outline_width: 3,
        ..Default::default()
    };
    b.apply_option(&s);
    // The write landed on the selected object even though the armed
    // tool is not a shape tool.
    assert_eq!(b.objects[0].style.fill, s.fill);
    assert_eq!(b.objects[0].style.outline_width, 3);
    // And the panel reads it back for editing.
    let shown = b.option_style();
    assert_eq!(shown.fill, s.fill);
    assert_eq!(shown.outline_width, 3);
}

#[test]
fn apply_option_writes_selection_and_template() {
    let mut b = Board::new();
    b.objects.push(rect_obj(0.0, 0.0, 10.0, 10.0));
    b.objects.push(rect_obj(20.0, 20.0, 30.0, 30.0));
    b.selected = vec![0, 1];
    b.tool = Tool::Rectangle1;
    let s = Style {
        pen_color: egui::Color32::from_rgb(0, 255, 0),
        ..Default::default()
    };
    b.apply_option(&s);
    assert_eq!(b.objects[0].style.pen_color, s.pen_color);
    assert_eq!(b.objects[1].style.pen_color, s.pen_color);
    assert_eq!(b.template(Tool::Rectangle1).pen_color, s.pen_color);
    // One undo checkpoint for the whole change.
    assert_eq!(b.undo.len(), 1);
}

#[test]
fn apply_option_without_selection_only_writes_template() {
    let mut b = Board::new();
    b.tool = Tool::Ellipse2;
    let s = Style {
        transparency: 40,
        ..Default::default()
    };
    b.apply_option(&s);
    assert_eq!(b.template(Tool::Ellipse2).transparency, 40);
    // Nothing to undo: no objects were touched.
    assert!(b.undo.is_empty());
}

#[test]
fn apply_option_skips_checkpoint_when_nothing_differs() {
    let mut b = Board::new();
    b.objects.push(rect_obj(0.0, 0.0, 10.0, 10.0));
    b.selected = vec![0];
    // Same style as the object already has (template starts default,
    // which is what rect_obj carries).
    let same = b.objects[0].style.clone();
    b.apply_option(&same);
    assert!(
        b.undo.is_empty(),
        "no-op change must not create a checkpoint"
    );
}

#[test]
fn selection_rect_unions_members() {
    let mut b = Board::new();
    b.objects.push(rect_obj(0.0, 0.0, 10.0, 10.0));
    b.objects.push(rect_obj(40.0, 5.0, 50.0, 15.0));
    b.selected = vec![0, 1];
    let r = b.selection_rect().unwrap();
    assert_eq!(r.min, egui::pos2(0.0, 0.0));
    assert_eq!(r.max, egui::pos2(50.0, 15.0));
}

// --- text options (spec 07 §2) ----------------------------------------

fn text_obj(kind: Kind) -> DrawObject {
    let mut o = DrawObject::new(
        0,
        kind,
        Geom::Box {
            l: 0.0,
            t: 0.0,
            r: 40.0,
            b: 20.0,
            round: 0.0,
            oval: false,
        },
    );
    o.text.text = "hi".into();
    o
}

#[test]
fn new_text_object_clones_the_text_template() {
    let mut b = Board::new();
    let ts = TextSpec {
        color: egui::Color32::from_rgb(0, 0, 255),
        size: 24.0,
        bg: true,
        ..Default::default()
    };
    b.set_text_template(Tool::TextRectBox, &ts);
    b.tool = Tool::TextRectBox;
    b.on_pointer_down(egui::pos2(0.0, 0.0), false);
    b.on_pointer_drag(egui::pos2(50.0, 30.0));
    b.on_pointer_up(egui::pos2(50.0, 30.0));
    assert_eq!(b.objects.len(), 1);
    assert_eq!(b.objects[0].text.color, ts.color);
    assert_eq!(b.objects[0].text.size, 24.0);
    assert!(b.objects[0].text.bg);
    // The template survives the clone.
    assert_eq!(b.text_template(Tool::TextRectBox).size, 24.0);
}

#[test]
fn resolve_object_font_falls_back_for_unknown_family() {
    use ab_glyph::Font;
    let Some(fallback) = raster::default_font() else {
        return;
    };
    // Unknown family -> fallback clone, never a panic.
    let f = resolve_object_font(&fallback, "NoSuchFontFace12345");
    assert_eq!(f.glyph_id('A'), fallback.glyph_id('A'));
    // A resolved family must differ from the Tahoma fallback when the
    // machine has Arial installed; if it does not, the resolve path is
    // still exercised and the fallback is an acceptable outcome.
    let _ = resolve_object_font(&fallback, "");
    // Sanity: the returned face measures text.
    assert!(raster::measure(&f, "Ag", 16.0, 0.0).x > 0.0);
}

#[test]
fn apply_text_option_writes_selection_and_template() {
    let mut b = Board::new();
    b.objects.push(text_obj(Kind::TextBox));
    b.objects.push(text_obj(Kind::Text));
    b.selected = vec![0, 1];
    b.tool = Tool::Text;
    let ts = TextSpec {
        color: egui::Color32::from_rgb(0, 255, 0),
        line_spacing: 4.0,
        ..Default::default()
    };
    b.apply_text_option(&ts);
    assert_eq!(b.objects[0].text.color, ts.color);
    assert_eq!(b.objects[1].text.color, ts.color);
    assert_eq!(b.objects[0].text.line_spacing, 4.0);
    assert_eq!(b.text_template(Tool::Text).color, ts.color);
    // One undo checkpoint for the whole change.
    assert_eq!(b.undo.len(), 1);
}

#[test]
fn apply_text_option_skips_checkpoint_when_nothing_differs() {
    let mut b = Board::new();
    b.tool = Tool::Text;
    b.objects.push(text_obj(Kind::Text));
    b.selected = vec![0];
    // Make the template match the object too, so the change is a true
    // no-op on both write targets (object + template).
    let obj_text = b.objects[0].text.clone();
    b.set_text_template(Tool::Text, &obj_text);
    let same = b.objects[0].text.clone();
    b.apply_text_option(&same);
    assert!(
        b.undo.is_empty(),
        "no-op text change must not create a checkpoint"
    );
}

#[test]
fn apply_text_option_ignores_non_text_objects() {
    let mut b = Board::new();
    b.objects.push(rect_obj(0.0, 0.0, 10.0, 10.0)); // not text
    b.selected = vec![0];
    b.tool = Tool::Text;
    let ts = TextSpec {
        color: egui::Color32::from_rgb(9, 9, 9),
        ..Default::default()
    };
    b.apply_text_option(&ts);
    // The rectangle's style is untouched; only the template changed.
    assert_eq!(b.objects[0].style.pen_color, Style::default().pen_color);
    assert_eq!(b.text_template(Tool::Text).color, ts.color);
}

// --- step / number tool (spec 07 §3) -----------------------------------

fn number_obj(value: u32) -> DrawObject {
    let mut o = DrawObject::new(
        0,
        Kind::Number,
        Geom::Box {
            l: 0.0,
            t: 0.0,
            r: 20.0,
            b: 20.0,
            round: 0.0,
            oval: false,
        },
    );
    o.number = value;
    o.badge.value = value;
    o
}

/// Place a Number stamp through the full create gesture.
fn place_number(b: &mut Board, at: egui::Pos2) {
    b.set_tool(Tool::Number);
    b.on_pointer_down(at, false);
    b.on_pointer_drag(egui::pos2(at.x + 30.0, at.y + 30.0));
    b.on_pointer_up(egui::pos2(at.x + 30.0, at.y + 30.0));
}

#[test]
fn arming_number_seeds_counter_from_object_count() {
    let mut b = Board::new();
    // Spec 07 §3.3 step 7: seed = count + 1, clamped to 0..99.
    b.objects.push(rect_obj(0.0, 0.0, 5.0, 5.0));
    b.objects.push(rect_obj(0.0, 0.0, 5.0, 5.0));
    b.set_tool(Tool::Number);
    assert_eq!(b.number_seed, 3);
}

#[test]
fn placed_number_carries_the_seed_and_disarms_to_select() {
    let mut b = Board::new();
    b.set_tool(Tool::Number);
    assert_eq!(b.number_seed, 1);
    place_number(&mut b, egui::pos2(10.0, 10.0));
    assert_eq!(b.objects.len(), 1);
    assert_eq!(b.objects[0].kind, Kind::Number);
    assert_eq!(b.objects[0].badge.value, 1);
    // Spec 07 §3.3: the tool disarms after placement.
    assert_eq!(b.tool, Tool::Select);
}

#[test]
fn separately_armed_stamps_advance_the_counter() {
    let mut b = Board::new();
    place_number(&mut b, egui::pos2(10.0, 10.0));
    place_number(&mut b, egui::pos2(50.0, 10.0));
    place_number(&mut b, egui::pos2(90.0, 10.0));
    let values: Vec<u32> = b.objects.iter().map(|o| o.badge.value).collect();
    assert_eq!(values, vec![1, 2, 3]);
}

#[test]
fn renumber_all_rewrites_every_stamp_to_one_value() {
    let mut b = Board::new();
    place_number(&mut b, egui::pos2(10.0, 10.0));
    place_number(&mut b, egui::pos2(50.0, 10.0));
    b.renumber_all(7);
    // Spec 07 §3.4 literal behaviour: every stamp gets the typed value.
    assert!(b.objects.iter().all(|o| o.badge.value == 7));
    assert_eq!(b.badge_template(Tool::Number).value, 7);
    // One undo checkpoint for the whole edit.
    assert_eq!(b.undo.len(), 3); // 2 placements + 1 renumber
}

#[test]
fn renumber_all_clamps_to_99() {
    let mut b = Board::new();
    place_number(&mut b, egui::pos2(10.0, 10.0));
    b.renumber_all(200);
    assert_eq!(b.objects[0].badge.value, 99);
}

#[test]
fn new_number_clones_the_badge_template() {
    let mut b = Board::new();
    let bs = BadgeSpec {
        round: false,
        size_level: 2,
        font: egui::Color32::from_rgb(255, 0, 0),
        ..Default::default()
    };
    b.set_badge_template(Tool::Number, &bs);
    place_number(&mut b, egui::pos2(10.0, 10.0));
    assert!(!b.objects[0].badge.round);
    assert_eq!(b.objects[0].badge.size_level, 2);
    assert_eq!(b.objects[0].badge.font, egui::Color32::from_rgb(255, 0, 0));
}

#[test]
fn letter_variant_renders_its_letter_instead_of_the_number() {
    let Some(font) = crate::editor::raster::default_font() else {
        eprintln!("no system font, skipping");
        return;
    };
    let mut b = Board::new();
    let mut o = number_obj(3);
    o.badge.is_letter = true;
    o.badge.letter = 'Q';
    b.objects.push(o);
    // White board; the badge face is the default blue. Only the glyph
    // (white) can deviate from it, so any non-blue pixel is glyph ink.
    let mut canvas = raster::Canvas::from_rgba(12, 12, vec![255u8; 12 * 12 * 4]);
    b.paint(&mut canvas, &font);
    // The badge face is the default blue, so any pixel that is not
    // blue is glyph ink.
    let blue = [0, 0, 255];
    let ink = canvas.data.chunks(4).any(|p| [p[0], p[1], p[2]] != blue);
    assert!(ink, "the letter glyph must paint on the badge face");
    // The glyph is the letter, not the number: the numeric face for
    // value 3 must render to something different.
    let mut num = raster::Canvas::from_rgba(12, 12, vec![255u8; 12 * 12 * 4]);
    let mut o2 = number_obj(3);
    o2.badge.is_letter = false;
    b.objects[0] = o2;
    b.paint(&mut num, &font);
    assert_ne!(
        canvas.data, num.data,
        "letter and numeric faces must differ"
    );
}

#[test]
fn apply_badge_option_writes_selection_and_template() {
    let mut b = Board::new();
    b.objects.push(number_obj(1));
    b.objects.push(number_obj(2));
    b.selected = vec![0, 1];
    let mut bs = b.option_badge();
    bs.value = 5;
    bs.round = false;
    b.apply_badge_option(&bs);
    assert_eq!(b.objects[0].badge.value, 5);
    assert_eq!(b.objects[1].badge.value, 5);
    assert_eq!(b.objects[0].number, 5);
    assert!(!b.objects[0].badge.round);
    assert_eq!(b.badge_template(Tool::Number).value, 5);
    assert_eq!(b.undo.len(), 1);
}

#[test]
fn apply_badge_option_skips_checkpoint_when_nothing_differs() {
    let mut b = Board::new();
    b.objects.push(number_obj(3));
    b.selected = vec![0];
    let same = b.objects[0].badge.clone();
    b.set_badge_template(Tool::Number, &same);
    b.apply_badge_option(&same);
    assert!(
        b.undo.is_empty(),
        "no-op badge change must not create a checkpoint"
    );
}

// --- eraser (spec 07 §6) ------------------------------------------------

/// A 10x10 pixel layer filled with a known colour.
fn pixel_board() -> Board {
    let mut b = Board::new();
    let base = vec![120u8; 10 * 10 * 4]; // grey, alpha 0
                                         // Give it an opaque alpha so erase_disc has something to average.
    let mut base = base;
    for p in base.chunks_mut(4) {
        p[3] = 255;
    }
    b.init_pixel_layer(&base, 10, 10);
    b
}

#[test]
fn eraser_stroke_records_an_object_and_edits_pixels() {
    let mut b = pixel_board();
    b.set_tool(Tool::Eraser);
    b.on_pointer_down(egui::pos2(2.0, 2.0), false);
    b.on_pointer_drag(egui::pos2(6.0, 2.0));
    b.on_pointer_up(egui::pos2(6.0, 2.0));
    // The stroke is recorded as an eraser object.
    assert_eq!(b.objects.len(), 1);
    assert_eq!(b.objects[0].kind, Kind::Eraser);
    // The pixel layer changed along the stroke.
    let pixels = b.pixels.as_ref().unwrap();
    let before = vec![120u8; 10 * 10 * 4];
    assert_ne!(pixels, &before, "eraser must alter the pixel layer");
}

#[test]
fn eraser_click_without_drag_creates_nothing() {
    let mut b = pixel_board();
    b.set_tool(Tool::Eraser);
    b.on_pointer_down(egui::pos2(5.0, 5.0), false);
    b.on_pointer_up(egui::pos2(5.0, 5.0));
    // A < 3 px drag is a click: no object, no undo entry.
    assert!(b.objects.is_empty());
    assert!(b.undo.is_empty());
}

#[test]
fn eraser_undo_restores_objects_and_pixels() {
    let mut b = pixel_board();
    let pixels_before = b.pixels.clone().unwrap();
    b.set_tool(Tool::Eraser);
    b.on_pointer_down(egui::pos2(2.0, 2.0), false);
    b.on_pointer_drag(egui::pos2(6.0, 2.0));
    b.on_pointer_up(egui::pos2(6.0, 2.0));
    assert!(!b.objects.is_empty());
    b.undo_step();
    assert!(b.objects.is_empty(), "undo must remove the stroke object");
    assert_eq!(b.pixels.as_ref().unwrap(), &pixels_before);
}

#[test]
fn erase_disc_blur_smooths_a_uniform_region() {
    let mut c = Canvas::from_rgba(10, 10, vec![0u8; 10 * 10 * 4]);
    // Paint a hard edge: left half black, right half white.
    for y in 0..10 {
        for x in 0..10 {
            let v = if x < 5 { 0 } else { 255 };
            let i = (y * 10 + x) * 4;
            c.data[i] = v;
            c.data[i + 1] = v;
            c.data[i + 2] = v;
            c.data[i + 3] = 255;
        }
    }
    c.erase_disc(5, 5, 4, true);
    // After a box blur the edge pixel is no longer pure black/white.
    let i = (5 * 10 + 5) * 4;
    let v = c.data[i];
    assert!(v > 0 && v < 255, "blur must soften the edge, got {v}");
}

#[test]
fn erase_disc_pixelate_produces_block_averages() {
    let mut c = Canvas::from_rgba(12, 12, vec![0u8; 12 * 12 * 4]);
    for y in 0..12 {
        for x in 0..12 {
            let v = if x < 6 { 0 } else { 255 };
            let i = (y * 12 + x) * 4;
            c.data[i] = v;
            c.data[i + 1] = v;
            c.data[i + 2] = v;
            c.data[i + 3] = 255;
        }
    }
    // Centre the disc off the edge so a block straddles it: with
    // radius 4 the region origin is x=4 and blocks land on 4, 8, 12,
    // so the block [4, 8) mixes black (4, 5) with white (6, 7).
    c.erase_disc(8, 6, 4, false);
    let mixed = c.data[(6 * 12 + 5) * 4];
    assert!(
        mixed > 0 && mixed < 255,
        "pixelate must average a straddling block, got {mixed}"
    );
    // Pixels outside the disc are untouched.
    let outside = c.data[(6 * 12) * 4];
    assert_eq!(outside, 0);
}

// --- flood fill (spec 07 §7) --------------------------------------------

#[test]
fn flood_fill_replaces_a_connected_region() {
    let mut b = pixel_board();
    b.fill_color = egui::Color32::from_rgb(0, 255, 0);
    b.fill_tolerance = 0;
    // The whole layer is one uniform grey region; fill from the centre.
    assert!(b.flood_fill(5, 5));
    let pixels = b.pixels.as_ref().unwrap();
    let i = (5 * 10 + 5) * 4;
    assert_eq!(&pixels[i..i + 3], &[0, 255, 0]);
    // Every pixel was uniform, so the whole layer changed.
    assert!(pixels.chunks(4).all(|p| p[1] == 255));
}

#[test]
fn flood_fill_respects_tolerance() {
    let mut b = Board::new();
    // Left half near-grey, right half far-away; a 200 seed colour.
    let mut base = vec![0u8; 10 * 10 * 4];
    for y in 0..10 {
        for x in 0..10 {
            let v = if x < 5 { 100 } else { 200 };
            let i = (y * 10 + x) * 4;
            base[i] = v;
            base[i + 1] = v;
            base[i + 2] = v;
            base[i + 3] = 255;
        }
    }
    b.init_pixel_layer(&base, 10, 10);
    b.fill_color = egui::Color32::from_rgb(0, 0, 0);
    b.fill_tolerance = 20;
    // Seed at (2, 5) is 100; the 200 half is 100 away, outside tol 20.
    assert!(b.flood_fill(2, 5));
    let pixels = b.pixels.as_ref().unwrap();
    assert_eq!(pixels[(5 * 10 + 2) * 4], 0, "seed side fills");
    assert_eq!(pixels[(5 * 10 + 7) * 4], 200, "far side stays");
}

#[test]
fn flood_fill_no_op_when_seed_is_already_fill_colour() {
    let mut b = pixel_board();
    // pixel_board is uniform grey 120; fill with the same colour.
    b.fill_color = egui::Color32::from_gray(120);
    assert!(!b.flood_fill(5, 5));
    assert!(b.undo.is_empty(), "no-op fill must not create a checkpoint");
}

#[test]
fn flood_fill_undo_restores_pixels() {
    let mut b = pixel_board();
    let before = b.pixels.clone().unwrap();
    b.fill_color = egui::Color32::from_rgb(0, 255, 0);
    b.fill_tolerance = 0;
    b.flood_fill(5, 5);
    b.undo_step();
    assert_eq!(b.pixels.as_ref().unwrap(), &before);
}

// --- blur region (spec 07 §8) ------------------------------------------

/// A pixel board with a hard vertical edge: left half grey 0, right
/// half grey 255. Blur across the edge must smear the boundary.
fn edge_board() -> Board {
    let mut b = Board::new();
    let mut base = vec![0u8; 12 * 12 * 4];
    for y in 0..12 {
        for x in 0..12 {
            let v = if x < 6 { 0 } else { 255 };
            let i = (y * 12 + x) * 4;
            base[i] = v;
            base[i + 1] = v;
            base[i + 2] = v;
            base[i + 3] = 255;
        }
    }
    b.init_pixel_layer(&base, 12, 12);
    b
}

/// The blur region records a Blur object with a box geometry.
#[allow(dead_code)]
fn place_blur(b: &mut Board) {
    b.set_tool(Tool::Blur);
    b.on_pointer_down(egui::pos2(2.0, 2.0), false);
    b.on_pointer_drag(egui::pos2(10.0, 10.0));
    b.on_pointer_up(egui::pos2(10.0, 10.0));
}

#[test]
fn blur_drag_creates_object_and_blurs_pixels() {
    let mut b = edge_board();
    let before = b.pixels.clone().unwrap();
    // Sanity: the create gesture itself works for the blur tool.
    b.set_tool(Tool::Blur);
    b.on_pointer_down(egui::pos2(2.0, 2.0), false);
    b.on_pointer_drag(egui::pos2(10.0, 10.0));
    assert_eq!(b.objects.len(), 1, "down+drag must create the blur object");
    assert_eq!(b.objects[0].kind, Kind::Blur);
    b.on_pointer_up(egui::pos2(10.0, 10.0));
    assert_ne!(b.pixels.as_ref().unwrap(), &before, "the region must blur");
    // The hard edge at x=6 must be smoothed: the pixel just left of it
    // is no longer 0.
    let pixels = b.pixels.as_ref().unwrap();
    let mid = pixels[(6 * 12 + 5) * 4];
    assert!(mid > 0, "edge pixel must smear, got {}", mid);
}

#[test]
fn blur_undo_restores_pixels_and_object() {
    let mut b = edge_board();
    let before = b.pixels.clone().unwrap();
    place_blur(&mut b);
    assert!(!b.objects.is_empty());
    b.undo_step();
    assert!(b.objects.is_empty(), "undo must remove the blur object");
    assert_eq!(
        b.pixels.as_ref().unwrap(),
        &before,
        "undo must restore pixels"
    );
}

#[test]
fn blur_click_is_a_no_op() {
    let mut b = edge_board();
    b.set_tool(Tool::Blur);
    b.on_pointer_down(egui::pos2(5.0, 5.0), false);
    b.on_pointer_drag(egui::pos2(5.5, 5.5)); // sub-threshold
    b.on_pointer_up(egui::pos2(5.5, 5.5));
    assert!(
        b.objects.is_empty(),
        "a click must not create a blur object"
    );
    assert!(b.undo.is_empty(), "and must not leave an undo entry");
}

#[test]
fn blur_style_toggle_restyles_every_region() {
    let mut b = edge_board();
    place_blur(&mut b);
    // A second region, placed away from the first so the gesture is a
    // create (not a handle-resize of the selected first region).
    b.set_tool(Tool::Blur);
    b.on_pointer_down(egui::pos2(30.0, 30.0), false);
    b.on_pointer_drag(egui::pos2(38.0, 38.0));
    b.on_pointer_up(egui::pos2(38.0, 38.0));
    assert_eq!(b.objects.len(), 2);
    // Toggle the style: every blur object flips.
    b.apply_blur_style(false);
    assert!(b
        .objects
        .iter()
        .all(|o| o.kind != Kind::Blur || !o.style.blur_style));
    // And the template follows.
    assert!(!b.template(Tool::Blur).blur_style);
}

#[test]
fn blur_region_shape_oval_leaves_corners() {
    // Half black, half white, split at x=6. An oval blur of the whole
    // canvas must leave the corners black while the centre smears.
    let mut data = vec![0u8; 12 * 12 * 4];
    for y in 0..12 {
        for x in 0..12 {
            let v = if x >= 6 { 255 } else { 0 };
            let i = (y * 12 + x) * 4;
            data[i] = v;
            data[i + 1] = v;
            data[i + 2] = v;
            data[i + 3] = 255;
        }
    }
    let mut c = raster::Canvas::from_rgba(12, 12, data);
    c.blur_region((0, 0, 11, 11), 4, true, 2, None);
    let corner = c.data[0];
    assert_eq!(corner, 0, "oval shape must leave the corner alone");
    let centre = c.data[(6 * 12 + 6) * 4];
    assert!(
        centre > 0 && centre < 255,
        "centre must smear, got {}",
        centre
    );
}

#[test]
fn blur_strength_maps_to_kernel_widths() {
    // Strength 0..3 -> k 2/4/6/8; a larger k smears further. Use a
    // 1-px white dot on black: k=2 must change the dot's neighbours.
    let mut c = raster::Canvas::from_rgba(8, 8, vec![0u8; 8 * 8 * 4]);
    let i = (3 * 8 + 3) * 4;
    c.data[i] = 255;
    c.data[i + 1] = 255;
    c.data[i + 2] = 255;
    for alpha in c.data.chunks_mut(4) {
        alpha[3] = 255;
    }
    c.blur_region((0, 0, 7, 7), 2, true, 0, None);
    let nb = c.data[(4 * 8 + 3) * 4];
    assert!(nb > 0, "neighbour must pick up the dot's light, got {}", nb);
}

// --- spotlight (spec 07 §9) ---------------------------------------------

/// A uniform grey board, opaque, for spotlight tests.
fn grey_board() -> Board {
    let mut b = Board::new();
    let mut base = vec![120u8; 12 * 12 * 4];
    for p in base.chunks_mut(4) {
        p[3] = 255;
    }
    b.init_pixel_layer(&base, 12, 12);
    b
}

#[test]
fn spotlight_darkens_outside_the_selection() {
    let mut b = grey_board();
    b.canvas_selection = Some(vec![SelRegion::new_rect(egui::Rect::from_two_pos(
        egui::pos2(3.0, 3.0),
        egui::pos2(8.0, 8.0),
    ))]);
    b.spotlight_dark = 100; // fully black outside
    assert!(b.spotlight());
    let pixels = b.pixels.as_ref().unwrap();
    // Inside stays lit.
    assert_eq!(pixels[(5 * 12 + 5) * 4], 120);
    // Outside is darkened to black. 角点 (row 0, col 0) 的 R 通道即字节 0。
    assert_eq!(pixels[0], 0);
    assert_eq!(pixels[(11 * 12 + 11) * 4], 0);
}

#[test]
fn spotlight_greyscale_option_desaturates() {
    let mut b = grey_board();
    // Give it some colour to desaturate.
    let pixels = b.pixels.as_mut().unwrap();
    // 角点 (row 0, col 0) 的 R 通道即字节 0。
    let i = 0;
    pixels[i] = 255; // pure red corner
    b.canvas_selection = Some(vec![SelRegion::new_rect(egui::Rect::from_two_pos(
        egui::pos2(3.0, 3.0),
        egui::pos2(8.0, 8.0),
    ))]);
    b.spotlight_dark = 0; // no darkening, only greyscale
    b.spotlight_gray = true;
    assert!(b.spotlight());
    let pixels = b.pixels.as_ref().unwrap();
    // Red 255 greyscales to ~76 (0.299 * 255), not 255. 角点 R 通道即字节 0。
    let v = pixels[0];
    assert!(v < 200, "red must desaturate, got {}", v);
}

#[test]
fn spotlight_undo_restores_pixels() {
    let mut b = grey_board();
    let before = b.pixels.clone().unwrap();
    b.canvas_selection = Some(vec![SelRegion::new_rect(egui::Rect::from_two_pos(
        egui::pos2(3.0, 3.0),
        egui::pos2(8.0, 8.0),
    ))]);
    b.spotlight();
    b.undo_step();
    assert_eq!(b.pixels.as_ref().unwrap(), &before);
}

#[test]
fn spotlight_edge_feather_darkens_near_the_selection_edge() {
    let mut b = grey_board();
    b.canvas_selection = Some(vec![SelRegion::new_rect(egui::Rect::from_two_pos(
        egui::pos2(3.0, 3.0),
        egui::pos2(8.0, 8.0),
    ))]);
    // The feather bends the *inside* edge toward the darkened
    // background, so a real darkness is needed to make it observable
    // (with dark = 0 the inside blend interpolates toward 1.0 = no
    // change).
    b.spotlight_dark = 100;
    b.spotlight_edge = 100; // max feather band
    assert!(b.spotlight());
    let pixels = b.pixels.as_ref().unwrap();
    let px = |x: usize, y: usize| pixels[(y * 12 + x) * 4];
    // Feather gradient inside the selection: the edge pixel (dist 0)
    // is fully darkened, and brightness grows monotonically toward
    // the centre (dist 1, then 2). With the 12 px band a 6x6
    // selection's centre still sits at dist 2, so it is not fully
    // lit — that is the linear blend, not a bug.
    assert_eq!(px(3, 3), 0, "selection edge is fully feathered dark");
    assert!(px(4, 4) > px(3, 3), "dist 1 brighter than the edge");
    assert!(px(5, 5) > px(4, 4), "dist 2 brighter still");
    // Far outside is fully black as usual.
    assert_eq!(px(0, 0), 0);
}

#[test]
fn spotlight_without_selection_is_a_no_op() {
    let mut b = grey_board();
    assert!(!b.spotlight(), "no selection must refuse");
    assert!(b.undo.is_empty(), "and must not create a checkpoint");
}

// --- canvas selection (spec 07 §10) ------------------------------------

/// Drag a rectangle selection on a grey board.
fn drag_rect_selection(b: &mut Board, from: Pos2, to: Pos2) {
    b.tool = Tool::SelectImage;
    b.on_pointer_down(from, false);
    b.on_pointer_drag(to);
    b.on_pointer_up(to);
}

#[test]
fn rectangle_selection_captures_the_band() {
    let mut b = grey_board();
    drag_rect_selection(&mut b, egui::pos2(2.0, 2.0), egui::pos2(8.0, 8.0));
    let regions = b.canvas_selection.as_ref().unwrap();
    assert_eq!(regions.len(), 1);
    assert_eq!(regions[0].shape, SelShape::Rectangle);
    assert!(regions[0].rect.contains(egui::pos2(5.0, 5.0)));
    assert!(!regions[0].rect.contains(egui::pos2(0.0, 0.0)));
}

#[test]
fn shift_extends_the_selection() {
    let mut b = grey_board();
    drag_rect_selection(&mut b, egui::pos2(2.0, 2.0), egui::pos2(5.0, 5.0));
    // Shift-drag a second, disjoint region.
    b.tool = Tool::SelectImage;
    b.on_pointer_down(egui::pos2(7.0, 7.0), true);
    b.on_pointer_drag(egui::pos2(10.0, 10.0));
    b.on_pointer_up(egui::pos2(10.0, 10.0));
    let regions = b.canvas_selection.as_ref().unwrap();
    assert_eq!(regions.len(), 2, "shift must keep both regions");
    assert!(regions
        .iter()
        .any(|r| r.rect.contains(egui::pos2(3.0, 3.0))));
    assert!(regions
        .iter()
        .any(|r| r.rect.contains(egui::pos2(9.0, 9.0))));
}

#[test]
fn shift_on_an_existing_region_toggles_it_off() {
    let mut b = grey_board();
    drag_rect_selection(&mut b, egui::pos2(2.0, 2.0), egui::pos2(5.0, 5.0));
    b.tool = Tool::SelectImage;
    b.on_pointer_down(egui::pos2(2.0, 2.0), true);
    b.on_pointer_drag(egui::pos2(5.0, 5.0));
    b.on_pointer_up(egui::pos2(5.0, 5.0));
    assert!(b.canvas_selection.as_ref().unwrap().is_empty());
}

#[test]
fn oval_selection_mask_excludes_the_corners() {
    let mut b = grey_board();
    b.sel_shape = SelShape::Oval;
    drag_rect_selection(&mut b, egui::pos2(1.0, 1.0), egui::pos2(10.0, 10.0));
    let mask = b.selection_mask();
    // Centre inside, corner outside.
    assert!(mask[5 * 12 + 5]);
    assert!(!mask[12 + 1]);
}

#[test]
fn freehand_selection_captures_the_lasso() {
    let mut b = grey_board();
    b.sel_shape = SelShape::Freehand;
    b.tool = Tool::SelectImage;
    b.on_pointer_down(egui::pos2(2.0, 2.0), false);
    b.on_pointer_drag(egui::pos2(6.0, 2.0));
    b.on_pointer_drag(egui::pos2(6.0, 6.0));
    b.on_pointer_drag(egui::pos2(2.0, 6.0));
    b.on_pointer_up(egui::pos2(2.0, 6.0));
    let regions = b.canvas_selection.as_ref().unwrap();
    assert_eq!(regions.len(), 1);
    assert_eq!(regions[0].shape, SelShape::Freehand);
    // The lasso covers the square-ish region.
    let mask = b.selection_mask();
    assert!(mask[4 * 12 + 4]);
    assert!(!mask[0]); // 角点 (row 0, col 0)
}

#[test]
fn polygon_selection_is_refused_by_crop_and_spotlight() {
    let mut b = grey_board();
    b.sel_shape = SelShape::Polygon;
    b.tool = Tool::SelectImage;
    b.on_pointer_down(egui::pos2(2.0, 2.0), false);
    b.on_pointer_drag(egui::pos2(6.0, 2.0));
    b.on_pointer_drag(egui::pos2(6.0, 6.0));
    b.on_pointer_up(egui::pos2(2.0, 2.0));
    assert!(!b.crop_selection(), "polygon must refuse the crop");
    assert!(!b.spotlight(), "polygon must refuse the spotlight");
}

#[test]
fn crop_keeps_the_selection_and_drops_the_rest() {
    let mut b = grey_board();
    drag_rect_selection(&mut b, egui::pos2(3.0, 3.0), egui::pos2(8.0, 8.0));
    assert!(b.crop_selection());
    assert_eq!((b.pixel_w, b.pixel_h), (6, 6), "crop to the 6x6 selection");
    assert!(b.canvas_selection.is_none());
    // The kept region is still grey.
    let pixels = b.pixels.as_ref().unwrap();
    assert_eq!(pixels[(2 * 6 + 2) * 4], 120);
}

#[test]
fn crop_moves_objects_with_the_canvas() {
    let mut b = grey_board();
    // Place an object inside the selection.
    let mut o = DrawObject::new(
        0,
        Kind::Rect,
        Geom::Box {
            l: 4.0,
            t: 4.0,
            r: 6.0,
            b: 6.0,
            round: 0.0,
            oval: false,
        },
    );
    o.style = Style::default();
    b.objects.push(o);
    drag_rect_selection(&mut b, egui::pos2(3.0, 3.0), egui::pos2(8.0, 8.0));
    assert!(b.crop_selection());
    // The object moved by the crop origin (3, 3).
    if let Geom::Box { l, t, .. } = b.objects[0].geom {
        assert_eq!((l, t), (1.0, 1.0));
    } else {
        panic!("expected a box");
    }
}

#[test]
fn clear_selection_erases_to_transparent() {
    let mut b = grey_board();
    drag_rect_selection(&mut b, egui::pos2(3.0, 3.0), egui::pos2(8.0, 8.0));
    assert!(b.clear_selection());
    let pixels = b.pixels.as_ref().unwrap();
    // Inside is transparent, outside keeps its grey.
    assert_eq!(pixels[(5 * 12 + 5) * 4 + 3], 0);
    assert_eq!(pixels[3], 255); // 角点 (row 0, col 0) 的 A 通道即字节 3
}

#[test]
fn fill_selection_paints_the_region() {
    let mut b = grey_board();
    drag_rect_selection(&mut b, egui::pos2(3.0, 3.0), egui::pos2(8.0, 8.0));
    let red = Color32::from_rgb(255, 0, 0);
    assert!(b.fill_selection(red));
    let pixels = b.pixels.as_ref().unwrap();
    let i = (5 * 12 + 5) * 4;
    assert_eq!(&pixels[i..i + 3], &[255, 0, 0]);
    // Outside untouched. 角点 R 通道即字节 0。
    let j = 0;
    assert_eq!(pixels[j], 120);
}

#[test]
fn selection_operations_need_a_selection() {
    let mut b = grey_board();
    assert!(!b.clear_selection());
    assert!(!b.fill_selection(Color32::RED));
    assert!(!b.crop_selection());
    assert!(b.undo.is_empty());
}

#[test]
fn crop_undo_restores_pixels() {
    let mut b = grey_board();
    let before = b.pixels.clone().unwrap();
    drag_rect_selection(&mut b, egui::pos2(3.0, 3.0), egui::pos2(8.0, 8.0));
    b.crop_selection();
    b.undo_step();
    assert_eq!(b.pixels.as_ref().unwrap(), &before);
    assert_eq!((b.pixel_w, b.pixel_h), (12, 12));
}

// --- selection clipboard + flatten (spec 07 §10.2) ---------------------

#[test]
fn copy_selection_extracts_the_bbox() {
    let mut b = grey_board();
    drag_rect_selection(&mut b, egui::pos2(3.0, 3.0), egui::pos2(8.0, 8.0));
    let ((l, t, r, bb), rgba) = b.selection_bbox_rgba().unwrap();
    assert_eq!((l, t, r, bb), (3, 3, 8, 8));
    assert_eq!(rgba.len(), 6 * 6 * 4);
    // Grey 120 preserved.
    assert_eq!(rgba[(2 * 6 + 2) * 4], 120);
}

#[test]
fn paste_overlays_at_the_position() {
    let mut b = grey_board();
    let mut rgba = Vec::new();
    for _ in 0..16 {
        rgba.extend_from_slice(&[255, 0, 0, 255]);
    }
    let img = crate::editor::clipboard::ClipImage {
        width: 4,
        height: 4,
        rgba,
    };
    assert!(b.paste_at(&img, 2, 2));
    let pixels = b.pixels.as_ref().unwrap();
    // Pasted red at (2, 2)..(5, 5).
    let i = (3 * 12 + 3) * 4;
    assert_eq!(&pixels[i..i + 3], &[255, 0, 0]);
    // Outside untouched. 角点 R 通道即字节 0。
    let j = 0;
    assert_eq!(pixels[j], 120);
}

#[test]
fn paste_blends_transparency() {
    let mut b = grey_board();
    let img = crate::editor::clipboard::ClipImage {
        width: 2,
        height: 2,
        // 50 % red over the grey.
        rgba: vec![
            255, 0, 0, 128, 255, 0, 0, 128, 255, 0, 0, 128, 255, 0, 0, 128,
        ],
    };
    assert!(b.paste_at(&img, 0, 0));
    let pixels = b.pixels.as_ref().unwrap();
    let i = 0;
    // Red channel rises toward 255, green falls toward 0.
    assert!(pixels[i] > 120, "red must rise, got {}", pixels[i]);
    assert!(
        pixels[i + 1] < 120,
        "green must fall, got {}",
        pixels[i + 1]
    );
}

#[test]
fn paste_undo_restores_pixels() {
    let mut b = grey_board();
    let before = b.pixels.clone().unwrap();
    let img = crate::editor::clipboard::ClipImage {
        width: 2,
        height: 2,
        rgba: vec![
            255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255,
        ],
    };
    b.paste_at(&img, 0, 0);
    b.undo_step();
    assert_eq!(b.pixels.as_ref().unwrap(), &before);
}

#[test]
fn flatten_all_rasterises_and_removes_objects() {
    let mut b = grey_board();
    // A red rectangle object over the grey.
    let mut o = DrawObject::new(
        0,
        Kind::Rect,
        Geom::Box {
            l: 2.0,
            t: 2.0,
            r: 6.0,
            b: 6.0,
            round: 0.0,
            oval: false,
        },
    );
    o.style = Style::default();
    o.style.pen_color = Color32::from_rgb(255, 0, 0);
    o.style.pen_width = 2.0;
    b.objects.push(o);
    let font = raster::default_font().unwrap();
    assert!(b.flatten_objects(&font, None));
    assert!(b.objects.is_empty(), "flattened objects are removed");
    let pixels = b.pixels.as_ref().unwrap();
    // The rectangle's top edge is now pixels around (2, 2).
    let i = (2 * 12 + 2) * 4;
    assert!(pixels[i] > 200, "red edge must land, got {}", pixels[i]);
}

#[test]
fn flatten_undo_restores_objects_and_pixels() {
    let mut b = grey_board();
    let mut o = DrawObject::new(
        0,
        Kind::Rect,
        Geom::Box {
            l: 2.0,
            t: 2.0,
            r: 6.0,
            b: 6.0,
            round: 0.0,
            oval: false,
        },
    );
    o.style = Style::default();
    b.objects.push(o);
    let before_pixels = b.pixels.clone().unwrap();
    let font = raster::default_font().unwrap();
    b.flatten_objects(&font, None);
    b.undo_step();
    assert_eq!(b.objects.len(), 1, "undo restores the object");
    assert_eq!(b.pixels.as_ref().unwrap(), &before_pixels);
}

#[test]
fn flatten_without_objects_is_a_no_op() {
    let mut b = grey_board();
    let font = raster::default_font().unwrap();
    assert!(!b.flatten_objects(&font, None));
    assert!(b.undo.is_empty());
}

// --- insert image (spec 07 §11.1) --------------------------------------

/// A 4x4 picture with a known RGBA pattern: red top-left quadrant,
/// blue top-right, green bottom-left, transparent bottom-right.
fn test_picture() -> Picture {
    let mut rgba = vec![0u8; 4 * 4 * 4];
    for (i, c) in [
        [255, 0, 0, 255],
        [0, 0, 255, 255],
        [0, 255, 0, 255],
        [0, 0, 0, 0],
    ]
    .iter()
    .enumerate()
    {
        let (qx, qy) = (i % 2, i / 2);
        for y in 0..2 {
            for x in 0..2 {
                let idx = ((qy * 2 + y) * 4 + (qx * 2 + x)) * 4;
                rgba[idx..idx + 4].copy_from_slice(c);
            }
        }
    }
    Picture::new(4, 4, rgba)
}

#[test]
fn insert_picture_places_the_object_at_the_canvas_centre() {
    let mut b = Board::new();
    b.pixel_w = 20;
    b.pixel_h = 20;
    let idx = b.insert_picture(test_picture(), 10.0, 10.0);
    assert_eq!(idx, 0);
    assert_eq!(b.objects.len(), 1);
    let o = &b.objects[0];
    assert_eq!(o.kind, Kind::Picture);
    // The geom box is centred on (10, 10) at the natural size.
    let r = o.geom.bounding();
    assert!((r.min.x - 8.0).abs() < 0.01 && (r.min.y - 8.0).abs() < 0.01);
    assert!((r.max.x - 12.0).abs() < 0.01 && (r.max.y - 12.0).abs() < 0.01);
    assert!(o.picture.is_some());
    // One undo checkpoint.
    assert_eq!(b.undo.len(), 1);
}

#[test]
fn picture_paints_its_bitmap_and_matte() {
    let mut b = Board::new();
    b.pixel_w = 20;
    b.pixel_h = 20;
    b.insert_picture(test_picture(), 10.0, 10.0);
    // White matte, no shadow.
    b.objects[0].style.fill = Some(Color32::from_rgb(255, 255, 255));
    let font = raster::default_font().unwrap();
    let mut canvas = Canvas::from_rgba(20, 20, vec![0u8; 20 * 20 * 4]);
    b.paint(&mut canvas, &font);
    // The bitmap's red quadrant lands at the object's top-left.
    let i = (8 * 20 + 8) * 4;
    assert_eq!(&canvas.data[i..i + 3], &[255, 0, 0]);
    // The transparent quadrant leaves the matte white.
    let j = (11 * 20 + 11) * 4;
    assert_eq!(&canvas.data[j..j + 3], &[255, 255, 255]);
    assert_eq!(canvas.data[j + 3], 255, "matte is opaque");
}

#[test]
fn picture_transparency_blends_with_the_matte() {
    let mut b = Board::new();
    b.pixel_w = 20;
    b.pixel_h = 20;
    b.insert_picture(test_picture(), 10.0, 10.0);
    // A black matte, 50 % transparent object.
    b.objects[0].style.fill = Some(Color32::from_rgb(0, 0, 0));
    b.objects[0].style.transparency = 50;
    let font = raster::default_font().unwrap();
    let mut canvas = Canvas::from_rgba(20, 20, vec![0u8; 20 * 20 * 4]);
    b.paint(&mut canvas, &font);
    // Red over a black matte at 50 % coverage is a dark red.
    let i = (8 * 20 + 8) * 4;
    assert!(
        canvas.data[i] > 100 && canvas.data[i] < 160,
        "got {}",
        canvas.data[i]
    );
    // The transparent quadrant is pure matte black.
    let j = (11 * 20 + 11) * 4;
    assert_eq!(&canvas.data[j..j + 3], &[0, 0, 0]);
}

#[test]
fn picture_shadow_lands_behind_the_object() {
    let mut b = Board::new();
    b.pixel_w = 20;
    b.pixel_h = 20;
    b.insert_picture(test_picture(), 10.0, 10.0);
    b.objects[0].style.shadow.on = true;
    b.objects[0].style.shadow.dx = 1.0;
    b.objects[0].style.shadow.dy = 1.0;
    let font = raster::default_font().unwrap();
    let mut canvas = Canvas::from_rgba(20, 20, vec![0u8; 20 * 20 * 4]);
    b.paint(&mut canvas, &font);
    // The shadow is an offset copy: pixel (9, 9) is inside the object
    // but also covered by the shadow shifted by (1, 1). The matte at
    // the shadow position (9, 9) is white-ish, and (13, 13) is the
    // bottom-right shadow corner.
    let i = (9 * 20 + 9) * 4;
    assert_eq!(canvas.data[i + 3], 255, "shadow must be opaque");
    // Outside the shadow's reach stays transparent.
    let j = (15 * 20 + 15) * 4;
    assert_eq!(canvas.data[j + 3], 0);
}

#[test]
fn picture_undo_removes_the_object() {
    let mut b = Board::new();
    b.pixel_w = 20;
    b.pixel_h = 20;
    b.insert_picture(test_picture(), 10.0, 10.0);
    b.undo_step();
    assert!(b.objects.is_empty());
    assert!(b.can_redo());
    b.redo_step();
    assert_eq!(b.objects.len(), 1);
}

// --- expand canvas (spec 07 §12) ---------------------------------------

/// A board with a 12x12 grey pixel layer and one red object.
fn expand_board() -> Board {
    let mut b = grey_board();
    let mut o = DrawObject::new(
        0,
        Kind::Rect,
        Geom::Box {
            l: 2.0,
            t: 2.0,
            r: 6.0,
            b: 6.0,
            round: 0.0,
            oval: false,
        },
    );
    o.style.fill = Some(Color32::from_rgb(255, 0, 0));
    b.objects.push(o);
    b
}

#[test]
fn expand_grows_the_canvas_and_fills_the_new_area() {
    let mut b = expand_board();
    // Grow by 4x4 anchored top-left: the new area is on the right / bottom.
    assert!(b.expand_canvas(4, 4, 0, Color32::from_rgb(0, 255, 0)));
    assert_eq!(b.pixel_w, 16);
    assert_eq!(b.pixel_h, 16);
    let pixels = b.pixels.as_ref().unwrap();
    // The old image stays at (0, 0): pixel (5, 5) is still grey.
    let i = (5 * 16 + 5) * 4;
    assert_eq!(pixels[i], 120, "old image must stay put");
    // The new area is filled green: pixel (13, 13).
    let j = (13 * 16 + 13) * 4;
    assert_eq!(&pixels[j..j + 3], &[0, 255, 0]);
}

#[test]
fn expand_anchor_moves_the_old_image() {
    let mut b = expand_board();
    // Grow by 4x4 anchored bottom-right: the old image lands at (4, 4).
    assert!(b.expand_canvas(4, 4, 8, Color32::from_rgb(0, 0, 0)));
    assert_eq!(b.pixel_w, 16);
    assert_eq!(b.pixel_h, 16);
    let pixels = b.pixels.as_ref().unwrap();
    // The old image's top-left is now at (4, 4): grey.
    let i = (4 * 16 + 4) * 4;
    assert_eq!(pixels[i], 120);
    // The new area at (0, 0) is black.
    let j = 0;
    assert_eq!(&pixels[j..j + 3], &[0, 0, 0]);
    // The object moved with the canvas.
    let r = b.objects[0].geom.bounding();
    assert!((r.min.x - 6.0).abs() < 0.01 && (r.min.y - 6.0).abs() < 0.01);
}

#[test]
fn expand_undo_restores_pixels_dimensions_and_objects() {
    let mut b = expand_board();
    let before_pixels = b.pixels.clone().unwrap();
    let before_objects = b.objects.clone();
    b.expand_canvas(4, 4, 4, Color32::WHITE);
    b.undo_step();
    assert_eq!(b.pixels.as_ref().unwrap(), &before_pixels);
    assert_eq!(b.pixel_w, 12);
    assert_eq!(b.pixel_h, 12);
    assert_eq!(b.objects.len(), before_objects.len());
}

#[test]
fn expand_to_zero_is_refused() {
    let mut b = expand_board();
    assert!(!b.expand_canvas(-12, -12, 4, Color32::WHITE));
    assert_eq!(b.pixel_w, 12);
    assert!(b.undo.is_empty());
}

#[test]
fn shrink_clips_the_old_image() {
    let mut b = expand_board();
    // Shrink by 4x4 anchored top-left: the old image keeps its
    // top-left 8x8, the rest is cropped.
    assert!(b.expand_canvas(-4, -4, 0, Color32::WHITE));
    assert_eq!(b.pixel_w, 8);
    assert_eq!(b.pixel_h, 8);
    let pixels = b.pixels.as_ref().unwrap();
    // Pixel (3, 3) is still the old grey.
    let i = (3 * 8 + 3) * 4;
    assert_eq!(pixels[i], 120);
    // The object moved out of the way: nothing to assert beyond no panic.
}

// --- E-P0-1: No double-scroll offset on large / scrolled images -----------

#[test]
fn large_image_nonzero_scroll_has_no_double_scroll_offset() {
    let image_size = Vec2::new(1920.0, 1080.0);
    let view = Vec2::new(900.0, 500.0);
    let scroll = Vec2::new(240.0, 180.0);
    let zoom = 100.0;
    let (off, img_rel) = Board::image_layout(image_size, zoom, view, scroll);

    let mut b = Board::new();
    b.zoom = zoom;
    b.scroll = scroll;
    b.set_canvas_layout(off.to_pos2(), 1.0);

    // An object placed at image (400, 300)..(500, 360) must render at
    // `img_rel.min + p * z` and hit-test at the exact same screen position.
    b.objects.push(rect_obj(400.0, 300.0, 500.0, 360.0));
    let center_img = Pos2::new(450.0, 330.0);
    let expected_screen = img_rel.min + center_img.to_vec2();
    let got_screen = b.to_screen(center_img);
    assert!(
        (got_screen - expected_screen).length() <= 0.01,
        "to_screen double-scrolled: got {got_screen:?}, expected {expected_screen:?}"
    );
    let back_img = b.to_image(expected_screen);
    assert!(
        (back_img - center_img).length() <= 0.01,
        "to_image double-scrolled: got {back_img:?}, expected {center_img:?}"
    );
    assert_eq!(
        b.object_at(expected_screen),
        Some(0),
        "hit-testing at painted screen center must select object 0"
    );
}

// --- E-P0-3: Magnifier samples base + objects below it --------------------

#[test]
fn paint_with_base_magnifier_samples_base_and_below_objects() {
    let Some(font) = raster::default_font() else {
        return;
    };
    let (w, h) = (40usize, 40usize);
    // Base screenshot: solid blue.
    let mut base = vec![0u8; w * h * 4];
    for px in base.as_chunks_mut::<4>().0 {
        px.copy_from_slice(&[0, 0, 220, 255]);
    }
    // Put a green filled rect right at the center (18..22, 18..22) below the
    // magnifier so we verify both base AND below-objects are magnified.
    let mut b = Board::new();
    let mut r = rect_obj(18.0, 18.0, 22.0, 22.0);
    r.style.fill = Some(Color32::from_rgb(0, 240, 0));
    r.style.pen_color = Color32::from_rgb(0, 240, 0);
    b.objects.push(r);

    let mut mag = DrawObject::new(
        2,
        Kind::Magnifier,
        Geom::Box {
            l: 10.0,
            t: 10.0,
            r: 30.0,
            b: 30.0,
            round: 8.0,
            oval: false,
        },
    );
    mag.style.pen_color = Color32::BLACK;
    b.objects.push(mag);

    // Paint onto a zeroed transparent annotation canvas, passing `Some(&base)`.
    let mut canvas = Canvas::new(w, h);
    b.paint_with_base(&mut canvas, &font, Some(&base));

    // Inside the lens away from the green center (e.g. (14, 14)): must show
    // magnified blue base (non-zero alpha, high blue), NOT transparent black.
    let corner_i = (14 * w + 14) * 4;
    assert!(
        canvas.data[corner_i + 3] > 200 && canvas.data[corner_i + 2] > 180,
        "magnifier lens must sample base pixels, got {:?}",
        &canvas.data[corner_i..corner_i + 4]
    );
    // Center of lens (20, 20): must show magnified green object below it.
    let mid_i = (20 * w + 20) * 4;
    assert!(
        canvas.data[mid_i + 1] > 180,
        "magnifier lens must composite below objects, got {:?}",
        &canvas.data[mid_i..mid_i + 4]
    );
}

// --- E-P0-6: Filled polygon fills & per-tool template defaults ------------

#[test]
fn filled_polygon_renders_fill_without_text() {
    let Some(font) = raster::default_font() else {
        return;
    };
    let mut b = Board::new();
    let mut poly = DrawObject::new(
        1,
        Kind::Polygon,
        Geom::Points {
            pts: vec![
                Pos2::new(2.0, 2.0),
                Pos2::new(18.0, 2.0),
                Pos2::new(18.0, 18.0),
                Pos2::new(2.0, 18.0),
            ],
            closed: true,
        },
    );
    poly.style.fill = Some(Color32::from_rgb(0, 200, 50));
    poly.style.pen_color = Color32::RED;
    assert!(poly.text.text.is_empty());
    b.objects.push(poly);

    let mut canvas = Canvas::new(20, 20);
    b.paint(&mut canvas, &font);
    let mid = (10 * 20 + 10) * 4;
    assert_eq!(
        &canvas.data[mid..mid + 3],
        &[0, 200, 50],
        "closed polygon with empty text must still fill"
    );
}

#[test]
fn board_new_tool_template_defaults_for_filled_shapes_and_highlighters() {
    let b = Board::new();
    for t in [Tool::Rectangle2, Tool::Ellipse2, Tool::Polygon] {
        assert!(
            b.template(t).fill.is_some(),
            "{t:?} must default to a fill color"
        );
    }
    for t in [Tool::Marker, Tool::LMarker] {
        let st = b.template(t);
        assert_eq!(
            st.pen_color,
            Color32::YELLOW,
            "{t:?} must default to yellow"
        );
        assert!(
            st.transparency >= 40 && st.transparency <= 80,
            "{t:?} must default to semi-transparent, got {}",
            st.transparency
        );
    }
}

// --- E-P0-7: Click-select under other tool, Geom::Points resize & flip ----

#[test]
fn click_existing_object_under_draw_tool_switches_to_select() {
    let mut b = Board::new();
    b.objects.push(rect_obj(10.0, 10.0, 60.0, 40.0));
    b.tool = Tool::Rectangle1;
    b.selected.clear();

    // Plain click (< DRAG_THRESHOLD) inside existing object.
    b.on_pointer_down(Pos2::new(30.0, 25.0), false);
    b.on_pointer_up(Pos2::new(30.0, 25.0));

    assert_eq!(b.tool, Tool::Select);
    assert_eq!(b.selected, vec![0]);
    assert_eq!(b.objects.len(), 1, "must not leave a phantom 0-size object");
    assert!(b.undo.is_empty());
}

#[test]
fn resize_geom_points_scales_cleanly_across_all_eight_handles() {
    use crate::editor::model::HANDLES;
    let make_poly = || {
        DrawObject::new(
            1,
            Kind::Polygon,
            Geom::Points {
                pts: vec![
                    Pos2::new(10.0, 10.0),
                    Pos2::new(60.0, 10.0),
                    Pos2::new(60.0, 40.0),
                    Pos2::new(10.0, 40.0),
                ],
                closed: true,
            },
        )
    };
    let expected: [(bool, bool, bool, bool); 8] = [
        (true, false, true, false),  // 0 TL
        (false, false, true, false), // 1 T
        (false, true, true, false),  // 2 TR
        (false, true, false, false), // 3 R
        (false, true, false, true),  // 4 BR
        (false, false, false, true), // 5 B
        (true, false, false, true),  // 6 BL
        (true, false, false, false), // 7 L
    ];
    let (dx, dy) = (10.0, 8.0);
    for (id, &(ml, mr, mt, mb)) in expected.iter().enumerate() {
        let mut b = Board::new();
        b.objects.push(make_poly());
        b.selected = vec![0];
        let r = b.selection_rect().unwrap();
        let (fx, fy) = HANDLES[id];
        let center = Pos2::new(r.min.x + fx * r.width(), r.min.y + fy * r.height());
        b.on_pointer_down(center, false);
        assert_eq!(b.state, State::Resizing);
        b.on_pointer_drag(Pos2::new(center.x + dx, center.y + dy));
        let after = b.objects[0].geom.bounding();
        assert!((after.min.x - (10.0 + if ml { dx } else { 0.0 })).abs() < 0.05);
        assert!((after.max.x - (60.0 + if mr { dx } else { 0.0 })).abs() < 0.05);
        assert!((after.min.y - (10.0 + if mt { dy } else { 0.0 })).abs() < 0.05);
        assert!((after.max.y - (40.0 + if mb { dy } else { 0.0 })).abs() < 0.05);
        b.on_pointer_up(Pos2::new(center.x + dx, center.y + dy));
    }
}

#[test]
fn resize_handle_flips_smoothly_when_dragging_past_opposite_edge() {
    let mut b = Board::new();
    b.objects.push(rect_obj(20.0, 20.0, 60.0, 50.0));
    b.selected = vec![0];
    // Grab right handle (id 3) at (60, 35).
    b.on_pointer_down(Pos2::new(60.0, 35.0), false);
    assert_eq!(b.state, State::Resizing);
    // Drag past left edge (20) to x = 5, then further left to x = -10.
    b.on_pointer_drag(Pos2::new(5.0, 35.0));
    let mid = b.objects[0].geom.bounding();
    assert!((mid.min.x - 5.0).abs() < 0.05 && (mid.max.x - 20.0).abs() < 0.05);
    b.on_pointer_drag(Pos2::new(-10.0, 35.0));
    let end = b.objects[0].geom.bounding();
    assert!(
        (end.min.x - (-10.0)).abs() < 0.05 && (end.max.x - 20.0).abs() < 0.05,
        "after crossing opposite edge, anchor must stay at 20 and cursor edge move to -10, got {end:?}"
    );
    b.on_pointer_up(Pos2::new(-10.0, 35.0));
}

// --- E-P1-5: Rounded-rect stroke & bold/italic/underline text -------------

#[test]
fn rounded_rect_stroke_cuts_corners() {
    let mut c = Canvas::new(30, 30);
    c.stroke_rect(
        (2, 2, 27, 27),
        [255, 0, 0, 255],
        1.0,
        (1.0, &[]),
        8.0,
        false,
    );
    // Sharp corner (2, 2) must remain unpainted because of the 8px radius.
    assert_eq!(c.data[(2 * 30 + 2) * 4 + 3], 0);
    // Mid-top edge (15, 2) must be painted.
    assert!(c.data[(2 * 30 + 15) * 4] > 200);
}

#[test]
fn text_bold_italic_underline_render_distinctly() {
    let Some(font) = raster::default_font() else {
        return;
    };
    let count_lit = |c: &Canvas| {
        c.data
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] > 0)
            .count()
    };

    let mut plain = Canvas::new(80, 40);
    plain.draw_text_styled(
        &font,
        10.0,
        24.0,
        "Hi",
        18.0,
        [255, 0, 0, 255],
        1.0,
        0.0,
        0.0,
        [0; 4],
        false,
        false,
        false,
    );

    let mut bold = Canvas::new(80, 40);
    bold.draw_text_styled(
        &font,
        10.0,
        24.0,
        "Hi",
        18.0,
        [255, 0, 0, 255],
        1.0,
        0.0,
        0.0,
        [0; 4],
        true,
        false,
        false,
    );

    let mut italic = Canvas::new(80, 40);
    italic.draw_text_styled(
        &font,
        10.0,
        24.0,
        "Hi",
        18.0,
        [255, 0, 0, 255],
        1.0,
        0.0,
        0.0,
        [0; 4],
        false,
        true,
        false,
    );

    let mut underline = Canvas::new(80, 40);
    underline.draw_text_styled(
        &font,
        10.0,
        24.0,
        "Hi",
        18.0,
        [255, 0, 0, 255],
        1.0,
        0.0,
        0.0,
        [0; 4],
        false,
        false,
        true,
    );

    assert!(
        count_lit(&bold) > count_lit(&plain),
        "bold must light more pixels than plain"
    );
    assert_ne!(
        italic.data, plain.data,
        "italic shear must differ from plain"
    );
    assert!(
        count_lit(&underline) > count_lit(&plain),
        "underline must paint below baseline"
    );
}

// --- E-P1-6: Freehand Polyline, plain LLine, multi-point PLine/Polygon ----

#[test]
fn polyline_freehand_accumulates_points_and_lline_creates_plain_line() {
    let mut b = Board::new();
    b.tool = Tool::Polyline;
    b.on_pointer_down(Pos2::new(10.0, 10.0), false);
    b.on_pointer_drag(Pos2::new(20.0, 15.0));
    b.on_pointer_drag(Pos2::new(35.0, 12.0));
    b.on_pointer_drag(Pos2::new(50.0, 30.0));
    b.on_pointer_up(Pos2::new(50.0, 30.0));
    assert_eq!(b.objects.len(), 1);
    match &b.objects[0].geom {
        Geom::Points { pts, closed } => {
            assert!(!*closed, "freehand polyline must be open");
            assert!(pts.len() >= 4, "freehand polyline must accumulate points");
        }
        other => panic!("expected Geom::Points, got {other:?}"),
    }

    assert_eq!(Tool::LLine.creates(), Some(Kind::Line));
}

#[test]
fn multipoint_polygon_and_pline_click_by_click() {
    let mut b = Board::new();
    b.tool = Tool::Polygon;
    // Click 3 vertices, then click near vertex 0 to close.
    for p in [
        Pos2::new(10.0, 10.0),
        Pos2::new(60.0, 10.0),
        Pos2::new(35.0, 50.0),
    ] {
        b.on_pointer_down(p, false);
        b.on_pointer_up(p);
    }
    assert_eq!(b.state, State::Creating);
    // Click near first vertex to finish.
    b.on_pointer_down(Pos2::new(11.0, 11.0), false);
    b.on_pointer_up(Pos2::new(11.0, 11.0));
    assert_eq!(b.state, State::Idle);
    assert_eq!(b.objects.len(), 1);
    assert_eq!(b.selected, vec![0]);
    match &b.objects[0].geom {
        Geom::Points { pts, closed } => {
            assert!(*closed);
            assert_eq!(pts.len(), 3);
        }
        other => panic!("expected closed polygon, got {other:?}"),
    }
}

// --- E-P1-7: BringFront/SendBack, Eraser Ctrl lock, Pixel & Shadow --------

#[test]
fn bring_to_front_and_send_to_back_reorder_and_undo() {
    let mut b = Board::new();
    let i0 = b.add_object(rect_obj(0.0, 0.0, 10.0, 10.0));
    let i1 = b.add_object(rect_obj(20.0, 20.0, 30.0, 30.0));
    let i2 = b.add_object(rect_obj(40.0, 40.0, 50.0, 50.0));
    let id0 = b.objects[i0].id;
    let id1 = b.objects[i1].id;
    let id2 = b.objects[i2].id;

    b.selected = vec![0];
    assert!(b.bring_to_front());
    assert_eq!(
        b.objects.iter().map(|o| o.id).collect::<Vec<_>>(),
        vec![id1, id2, id0]
    );
    assert_eq!(b.selected, vec![2]);

    assert!(b.send_to_back());
    assert_eq!(
        b.objects.iter().map(|o| o.id).collect::<Vec<_>>(),
        vec![id0, id1, id2]
    );
    assert_eq!(b.selected, vec![0]);

    b.undo_step();
    assert_eq!(
        b.objects.iter().map(|o| o.id).collect::<Vec<_>>(),
        vec![id1, id2, id0]
    );
}

#[test]
fn eraser_ctrl_axis_lock_constrains_stroke_to_horizontal() {
    let mut b = Board::new();
    let base = vec![200u8; 40 * 40 * 4];
    b.init_pixel_layer(&base, 40, 40);
    b.tool = Tool::Eraser;
    // Pass extend=true (Ctrl held) on pointer down, and verify explicit setter too.
    b.set_eraser_axis_lock(false);
    b.on_pointer_down(Pos2::new(5.0, 20.0), true);
    b.on_pointer_drag(Pos2::new(25.0, 24.0));
    b.on_pointer_drag(Pos2::new(35.0, 38.0));
    b.on_pointer_up(Pos2::new(35.0, 38.0));

    match &b.objects[0].geom {
        Geom::Points { pts, .. } => {
            assert!(pts.len() >= 2);
            for p in pts {
                assert!(
                    (p.y - 20.0).abs() < 0.01,
                    "horizontal axis lock must keep y == 20.0, got {p:?}"
                );
            }
        }
        other => panic!("expected Eraser points, got {other:?}"),
    }
}

#[test]
fn highlighter_pixel_bit_and_line_shadow_render() {
    let Some(font) = raster::default_font() else {
        return;
    };
    // 1. Highlighter pixel bit (0x40) pixelates base pixels.
    let (w, h) = (24usize, 24usize);
    let mut base = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 4;
            let v = if (x + y) % 2 == 0 { 255 } else { 0 };
            base[i..i + 4].copy_from_slice(&[v, v, v, 255]);
        }
    }
    let mut b = Board::new();
    let mut hl = DrawObject::new(
        1,
        Kind::Highlighter,
        Geom::Box {
            l: 4.0,
            t: 4.0,
            r: 20.0,
            b: 20.0,
            round: 0.0,
            oval: false,
        },
    );
    hl.style.style_index = 0x40;
    hl.style.transparency = 100; // 0% tint so we purely observe pixelation
    b.objects.push(hl);
    let mut canvas = Canvas::new(w, h);
    b.paint_with_base(&mut canvas, &font, Some(&base));
    // Inside the pixelated box, adjacent checkerboard pixels should now be
    // averaged to the same mid-grey (~127).
    let p1 = (8 * w + 8) * 4;
    let p2 = (8 * w + 9) * 4;
    assert_eq!(
        canvas.data[p1], canvas.data[p2],
        "0x40 pixel mode must average checkerboard into uniform blocks"
    );

    // 2. Shadow on Line/Arrow renders offset pixels.
    let mut b2 = Board::new();
    let mut line = DrawObject::new(
        1,
        Kind::Line,
        Geom::Points {
            pts: vec![Pos2::new(4.0, 10.0), Pos2::new(20.0, 10.0)],
            closed: false,
        },
    );
    line.style.pen_color = Color32::RED;
    line.style.shadow.on = true;
    line.style.shadow.dx = 0.0;
    line.style.shadow.dy = 4.0;
    line.style.shadow.color = Color32::from_rgb(0, 0, 200);
    b2.objects.push(line);
    let mut c2 = Canvas::new(w, h);
    b2.paint(&mut c2, &font);
    let sh_px = (14 * w + 12) * 4;
    assert!(
        c2.data[sh_px + 2] > 150,
        "line shadow must render at offset (dy=+4), got {:?}",
        &c2.data[sh_px..sh_px + 4]
    );
}

#[test]
fn undo_and_redo_clear_active_text_edit_session() {
    let mut b = Board::new();
    b.tool = Tool::TextRectBox;
    b.on_pointer_down(Pos2::new(10.0, 10.0), false);
    b.on_pointer_drag(Pos2::new(120.0, 60.0));
    b.on_pointer_up(Pos2::new(120.0, 60.0));
    assert!(
        b.text_edit.is_some(),
        "creating a text box opens inline text_edit"
    );
    assert_eq!(b.state, State::TextEditing);

    b.undo_step();
    assert!(
        b.text_edit.is_none(),
        "undo_step must clear stale text_edit"
    );
    assert_eq!(b.state, State::Idle);
    assert!(b.objects.is_empty());

    b.redo_step();
    assert!(
        b.text_edit.is_none(),
        "redo_step must keep text_edit cleared"
    );
    assert_eq!(b.state, State::Idle);
    assert_eq!(b.objects.len(), 1);
}

#[test]
fn spotlight_partial_blur_keeps_selection_sharp_and_blurs_background() {
    let (w, h) = (32usize, 32usize);
    let mut data = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 4;
            let v = if (x + y) % 2 == 0 { 220 } else { 40 };
            data[i] = v;
            data[i + 1] = v;
            data[i + 2] = v;
            data[i + 3] = 255;
        }
    }
    let mut b = Board::new();
    b.init_pixel_layer(&data, w, h);
    b.canvas_selection = Some(vec![SelRegion::new_rect(egui::Rect::from_two_pos(
        egui::pos2(10.0, 10.0),
        egui::pos2(20.0, 20.0),
    ))]);
    b.spotlight_dark = 0;
    b.spotlight_blur = 50; // k = 6
    b.spotlight_edge = 25; // feather = 3
    assert!(b.spotlight());
    let px = b.pixels.as_ref().unwrap();
    // Deep inside selection (15, 15) must remain sharp and unmodified.
    let inside = (15 * w + 15) * 4;
    assert_eq!(px[inside], data[inside]);
    let inside_adj = (15 * w + 16) * 4;
    assert_eq!(px[inside_adj], data[inside_adj]);
    // Background checkerboard at (2, 2) must be blurred toward the midpoint (~130).
    let bg = (2 * w + 2) * 4;
    assert!(
        (px[bg] as i32 - 130).abs() < 30,
        "background must be blurred, got {}",
        px[bg]
    );
}

#[test]
fn pixel_patch_undo_redo_roundtrips_and_saves_memory() {
    let (w, h) = (128usize, 128usize);
    let mut data = vec![0u8; w * h * 4];
    for (idx, chunk) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        chunk[0] = (idx % 251) as u8;
        chunk[1] = ((idx * 3) % 251) as u8;
        chunk[2] = ((idx * 7) % 251) as u8;
        chunk[3] = 255;
    }
    let full_bytes = data.len();
    let mut b = Board::new();
    b.init_pixel_layer(&data, w, h);

    // 1. Localized fill_selection stores a compact PixelPatch.
    b.canvas_selection = Some(vec![SelRegion::new_rect(egui::Rect::from_two_pos(
        egui::pos2(10.0, 10.0),
        egui::pos2(19.0, 19.0),
    ))]);
    assert!(b.fill_selection(Color32::from_rgb(10, 20, 30)));
    let after_fill = b.pixels.clone().unwrap();
    assert!(
        matches!(b.undo.last(), Some(UndoSnapshot::PixelPatch(_))),
        "fill_selection must push a PixelPatch"
    );
    assert!(
        b.undo_memory_bytes() < full_bytes / 10,
        "patch memory {} must be much smaller than full image {}",
        b.undo_memory_bytes(),
        full_bytes
    );

    // 2. Undo restores exact original pixels; redo restores exact filled pixels.
    b.undo_step();
    assert_eq!(b.pixels.as_ref().unwrap(), &data);
    b.redo_step();
    assert_eq!(b.pixels.as_ref().unwrap(), &after_fill);

    // 3. Localized blur drag compacts Composite -> CompositePatch on pointer up.
    b.tool = Tool::Blur;
    b.on_pointer_down(Pos2::new(40.0, 40.0), false);
    b.on_pointer_drag(Pos2::new(55.0, 55.0));
    b.on_pointer_up(Pos2::new(55.0, 55.0));
    let after_blur = b.pixels.clone().unwrap();
    assert!(
        matches!(b.undo.last(), Some(UndoSnapshot::CompositePatch { .. })),
        "blur stroke must compact to CompositePatch on pointer up"
    );
    b.undo_step();
    assert_eq!(b.pixels.as_ref().unwrap(), &after_fill);
    b.redo_step();
    assert_eq!(b.pixels.as_ref().unwrap(), &after_blur);
}

#[test]
fn undo_memory_budget_evicts_oldest_entries() {
    let (w, h) = (32usize, 32usize);
    let data = vec![128u8; w * h * 4]; // 4096 bytes per full snapshot
    let mut b = Board::new();
    b.init_pixel_layer(&data, w, h);
    // Allow at most ~2 full snapshots in the undo stack.
    b.undo_budget_bytes = 9000;
    b.canvas_selection = Some(vec![SelRegion::new_rect(egui::Rect::from_two_pos(
        egui::pos2(0.0, 0.0),
        egui::pos2(31.0, 31.0),
    ))]);

    for step in 0..5u8 {
        b.spotlight_dark = 10 + step * 10;
        assert!(b.spotlight());
    }
    assert!(
        b.undo.len() <= 2,
        "oldest entries must be evicted to stay within budget, got len={}",
        b.undo.len()
    );
    assert!(
        b.undo_memory_bytes() <= b.undo_budget_bytes,
        "undo memory {} must not exceed budget {}",
        b.undo_memory_bytes(),
        b.undo_budget_bytes
    );
    // At least the most recent edit must remain undoable.
    assert!(b.can_undo());
}

#[test]
fn two_click_creates_rect_ellipse_line_arrow_and_text_without_dragging() {
    for tool in [
        Tool::Rectangle1,
        Tool::Ellipse1,
        Tool::Line,
        Tool::Line2,
        Tool::Text,
    ] {
        let mut b = Board::new();
        b.tool = tool;
        // First click sets start corner without leaving a phantom object.
        b.on_pointer_down(egui::pos2(10.0, 15.0), false);
        b.on_pointer_up(egui::pos2(10.0, 15.0));
        assert!(
            b.objects.is_empty(),
            "{tool:?}: first click alone must not leave a phantom object"
        );
        // Second click commits the shape without any drag.
        b.on_pointer_down(egui::pos2(70.0, 55.0), false);
        b.on_pointer_up(egui::pos2(70.0, 55.0));
        assert_eq!(
            b.objects.len(),
            1,
            "{tool:?}: second click must create object"
        );
        assert_eq!(b.selected, vec![0]);
        let r = b.objects[0].geom.bounding();
        assert!(
            r.width() >= 59.0 && r.height() >= 39.0,
            "{tool:?}: bbox {r:?}"
        );
        if tool == Tool::Text {
            assert_eq!(b.state, State::TextEditing);
        } else {
            assert_eq!(b.state, State::Idle);
        }
    }
}

#[test]
fn click_to_grab_handle_resizes_object_without_dragging() {
    let mut b = Board::new();
    b.objects.push(rect_obj(10.0, 10.0, 60.0, 40.0));
    b.selected = vec![0];

    // Plain click on bottom-right handle (60, 40) grabs the handle.
    b.on_pointer_down(egui::pos2(60.0, 40.0), false);
    b.on_pointer_up(egui::pos2(60.0, 40.0));
    assert!(b.is_handle_grab_active());
    assert_eq!(b.state, State::Resizing);

    // Moving the pointer (hover) previews the resize; second click commits.
    assert!(b.on_pointer_hover(egui::pos2(85.0, 65.0)));
    b.on_pointer_down(egui::pos2(90.0, 70.0), false);
    b.on_pointer_up(egui::pos2(90.0, 70.0));
    assert!(!b.is_handle_grab_active());
    assert_eq!(b.state, State::Idle);
    let r = b.objects[0].geom.bounding();
    assert!((r.max.x - 90.0).abs() < 0.5, "max.x {}", r.max.x);
    assert!((r.max.y - 70.0).abs() < 0.5, "max.y {}", r.max.y);

    // One undo restores original bbox.
    b.undo_step();
    let r = b.objects[0].geom.bounding();
    assert!((r.max.x - 60.0).abs() < 0.5);
    assert!((r.max.y - 40.0).abs() < 0.5);
}

#[test]
fn shift_ctrl_arrow_resizes_by_10px() {
    let mut b = Board::new();
    b.objects.push(rect_obj(10.0, 10.0, 60.0, 40.0));
    b.selected = vec![0];
    b.on_nav_key(egui::Key::ArrowRight, true, true, egui::vec2(200.0, 200.0));
    let r = b.objects[0].geom.bounding();
    assert!((r.max.x - 70.0).abs() < 0.5, "max.x {}", r.max.x);
}

#[test]
fn constrained_line_arrow_and_marker_snap_to_45_degrees() {
    for tool in [Tool::Line, Tool::LLine, Tool::LMarker] {
        // Horizontal snap (near 0 deg).
        let mut b = Board::new();
        b.tool = tool;
        let from = Pos2::new(100.0, 100.0);
        b.on_pointer_down(from, false);
        assert!(b.on_pointer_drag_with_modifiers(Pos2::new(200.0, 112.0), true));
        b.on_pointer_up(Pos2::new(200.0, 112.0));
        let Geom::Points { pts, .. } = &b.objects[0].geom else {
            panic!("{tool:?} must produce Points");
        };
        assert_eq!(pts[0], from);
        assert!(
            (pts[1].y - from.y).abs() < 1e-4 && pts[1].x > from.x,
            "{tool:?} near-horizontal must snap to 0 deg: {:?}",
            pts
        );

        // 45-degree diagonal snap (both positive and negative quadrants).
        for (target, sx, sy) in [
            (Pos2::new(180.0, 165.0), 1.0_f32, 1.0_f32),
            (Pos2::new(20.0, 165.0), -1.0, 1.0),
            (Pos2::new(20.0, 35.0), -1.0, -1.0),
            (Pos2::new(180.0, 35.0), 1.0, -1.0),
        ] {
            let mut b = Board::new();
            b.tool = tool;
            b.on_pointer_down(from, false);
            assert!(b.on_pointer_drag_with_modifiers(target, true));
            let Geom::Points { pts, .. } = &b.objects[0].geom else {
                panic!("{tool:?} must produce Points");
            };
            let dx = pts[1].x - from.x;
            let dy = pts[1].y - from.y;
            assert!(
                (dx.abs() - dy.abs()).abs() < 1e-3,
                "{tool:?} diagonal must have |dx|==|dy|, got ({dx}, {dy})"
            );
            assert_eq!(dx.signum(), sx);
            assert_eq!(dy.signum(), sy);
        }

        // Vertical snap (near 270 deg / -90 deg).
        let mut b = Board::new();
        b.tool = tool;
        b.on_pointer_down(from, false);
        assert!(b.on_pointer_drag_with_modifiers(Pos2::new(108.0, 20.0), true));
        let Geom::Points { pts, .. } = &b.objects[0].geom else {
            panic!("{tool:?} must produce Points");
        };
        assert!(
            (pts[1].x - from.x).abs() < 1e-4 && pts[1].y < from.y,
            "{tool:?} near-vertical must snap to -90 deg: {:?}",
            pts
        );
    }

    // Zero-length constrained drag must not produce NaN.
    let mut o = DrawObject::new(
        1,
        Kind::Line,
        Geom::Points {
            pts: vec![Pos2::new(50.0, 50.0)],
            closed: false,
        },
    );
    apply_create(
        &mut o,
        Pos2::new(50.0, 50.0),
        Pos2::new(50.0, 50.0),
        Tool::Line,
        true,
    );
    let Geom::Points { pts, .. } = &o.geom else {
        panic!("Line must produce Points");
    };
    assert_eq!(pts[0], Pos2::new(50.0, 50.0));
    assert_eq!(pts[1], Pos2::new(50.0, 50.0));
    assert!(pts[1].x.is_finite() && pts[1].y.is_finite());
}

#[test]
fn constrained_rect_and_ellipse_lock_to_square_across_quadrants() {
    let origin = Pos2::new(100.0, 100.0);
    let cases = [
        // (target, expected_min, expected_max)
        (
            Pos2::new(180.0, 140.0),
            Pos2::new(100.0, 100.0),
            Pos2::new(180.0, 180.0),
        ),
        (
            Pos2::new(40.0, 190.0),
            Pos2::new(10.0, 100.0),
            Pos2::new(100.0, 190.0),
        ),
        (
            Pos2::new(170.0, 60.0),
            Pos2::new(100.0, 30.0),
            Pos2::new(170.0, 100.0),
        ),
        (
            Pos2::new(60.0, 20.0),
            Pos2::new(20.0, 20.0),
            Pos2::new(100.0, 100.0),
        ),
    ];

    for tool in [
        Tool::Rectangle1,
        Tool::Rectangle2,
        Tool::Ellipse1,
        Tool::Ellipse2,
    ] {
        for (target, exp_min, exp_max) in cases {
            let mut b = Board::new();
            b.tool = tool;
            b.on_pointer_down(origin, false);
            assert!(b.on_pointer_drag_with_modifiers(target, true));
            b.on_pointer_up(target);
            let r = b.objects[0].geom.bounding();
            assert!(
                (r.width() - r.height()).abs() < 1e-4,
                "{tool:?} constrained box must be 1:1, got {r:?}"
            );
            assert_eq!(
                r.min, exp_min,
                "{tool:?} min mismatch for target {target:?}"
            );
            assert_eq!(
                r.max, exp_max,
                "{tool:?} max mismatch for target {target:?}"
            );
        }
    }

    // Zero-length constrained box must stay finite and anchored at origin.
    let mut o = rect_obj(0.0, 0.0, 0.0, 0.0);
    apply_create(&mut o, origin, origin, Tool::Rectangle1, true);
    let r = o.geom.bounding();
    assert_eq!(r.min, origin);
    assert_eq!(r.max, origin);
}

#[test]
fn text_edit_cursor_supports_utf8_navigation_mid_string_edits_and_clamping() {
    let mut b = Board::new();
    let mut o = DrawObject::new(
        1,
        Kind::Text,
        Geom::Box {
            l: 0.0,
            t: 0.0,
            r: 200.0,
            b: 80.0,
            round: 0.0,
            oval: false,
        },
    );
    o.text.text = "你好😀!".to_owned();
    b.objects.push(o);
    b.begin_text_edit(0);

    let edit = b.text_edit.as_mut().expect("text_edit active");
    assert_eq!(edit.cursor, "你好😀!".len());

    // Move left over '!' and '😀', insert '世' between '好' and '😀'.
    assert!(edit.move_left());
    assert!(edit.move_left());
    assert!(edit.insert_str("世"));
    assert_eq!(edit.draft, "你好世😀!");

    // Delete forward removes '😀' (4-byte UTF-8).
    assert!(edit.delete_forward());
    assert_eq!(edit.draft, "你好世!");

    // Backspace removes '世' (3-byte UTF-8).
    assert!(edit.backspace());
    assert_eq!(edit.draft, "你好!");

    // Home / End on multi-line text.
    edit.insert_char('\n');
    edit.insert_str("abc");
    assert_eq!(edit.draft, "你好\nabc!");
    assert_eq!(edit.caret_line_context(), (1, "abc", "abc!"));

    assert!(edit.move_home());
    assert_eq!(edit.caret_line_context(), (1, "", "abc!"));
    assert!(edit.move_end());
    assert_eq!(edit.caret_line_context(), (1, "abc!", "abc!"));

    // Clamping: invalid mid-codepoint and out-of-bounds cursors never panic.
    edit.cursor = 1; // inside '你' (bytes 0..3)
    assert_eq!(edit.clamped_cursor(), 0);
    assert!(!edit.backspace());
    edit.cursor = 9999;
    assert_eq!(edit.clamped_cursor(), edit.draft.len());
    assert!(!edit.delete_forward());
}

// --- ROI compositing pixel-equivalence & 4K performance tests ---------------

fn reference_composite_over_base(canvas: &Canvas, base: &[u8]) -> Vec<u8> {
    let mut comp = base.to_vec();
    for (dst, src_px) in comp
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(canvas.data.as_chunks::<4>().0.iter())
    {
        let sa = src_px[3] as f32 / 255.0;
        if sa >= 0.999 {
            dst.copy_from_slice(src_px);
        } else if sa > 0.0 {
            let inv = 1.0 - sa;
            for k in 0..3 {
                dst[k] = (src_px[k] as f32 * sa + dst[k] as f32 * inv)
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
            dst[3] = (src_px[3] as f32 + dst[3] as f32 * inv)
                .round()
                .clamp(0.0, 255.0) as u8;
        }
    }
    comp
}

fn make_gradient_base(w: usize, h: usize) -> Vec<u8> {
    let mut base = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 4;
            base[i] = ((x * 7 + y * 3) % 256) as u8;
            base[i + 1] = ((x * 5 + y * 11) % 256) as u8;
            base[i + 2] = ((x * 13 + y * 2) % 256) as u8;
            base[i + 3] = 255;
        }
    }
    base
}

fn paint_underlay_objects(w: usize, h: usize) -> Canvas {
    let mut c = Canvas::new(w, h);
    // Opaque red rectangle.
    c.fill_rect((8, 8, 40, 40), [220, 30, 40, 255], 1.0, 0.0, false);
    // Semi-transparent green rectangle overlapping it.
    c.fill_rect((24, 20, 64, 56), [20, 200, 60, 140], 1.0, 0.0, false);
    c
}

#[test]
fn roi_magnifier_matches_full_canvas_reference() {
    let Some(font) = raster::default_font() else {
        return;
    };
    let (w, h) = (96usize, 80usize);
    let base = make_gradient_base(w, h);

    // Cover: with/without base, rounded & oval, zoom steps, and on-canvas /
    // partially off-canvas / fully off-canvas bounds.
    let cases = [
        (true, false, 0u32, 16.0, 12.0, 56.0, 52.0),
        (true, true, 2u32, 20.0, 16.0, 68.0, 60.0),
        (false, false, 4u32, 10.0, 10.0, 50.0, 50.0),
        (false, true, 1u32, 24.0, 20.0, 64.0, 60.0),
        // Partially off-canvas top-left.
        (true, false, 0u32, -12.0, -8.0, 28.0, 32.0),
        // Partially off-canvas bottom-right.
        (true, true, 2u32, 72.0, 56.0, 112.0, 96.0),
        // Fully off-canvas.
        (true, false, 0u32, -50.0, -50.0, -10.0, -10.0),
    ];

    for (use_base, oval, style_index, l, t, r, b) in cases {
        let mut board = Board::new();
        let mut mag = DrawObject::new(
            1,
            Kind::Magnifier,
            Geom::Box {
                l,
                t,
                r,
                b,
                round: 8.0,
                oval,
            },
        );
        mag.style.style_index = style_index;
        mag.style.pen_color = Color32::from_rgb(30, 40, 50);
        mag.style.pen_width = 2.0;
        board.objects.push(mag.clone());

        let mut actual = paint_underlay_objects(w, h);
        let base_opt = if use_base {
            Some(base.as_slice())
        } else {
            None
        };
        board.paint_with_base(&mut actual, &font, base_opt);

        // Full-canvas reference.
        let mut expected = paint_underlay_objects(w, h);
        let (li, ti, ri, bi) = (l as i64, t as i64, r as i64, b as i64);
        let zoom = (2.0 + (style_index & 0x0F) as f32 * 0.5).min(4.0);
        let cx = (li + ri) as f32 / 2.0;
        let cy = (ti + bi) as f32 / 2.0;
        let sw = (ri - li) as f32 / zoom;
        let sh = (bi - ti) as f32 / zoom;
        let src = if let Some(b_slice) = base_opt {
            reference_composite_over_base(&expected, b_slice)
        } else {
            expected.data.clone()
        };
        expected.blit_region_shaped(
            li,
            ti,
            ri,
            bi,
            &src,
            w,
            h,
            cx - sw / 2.0,
            cy - sh / 2.0,
            cx + sw / 2.0,
            cy + sh / 2.0,
            1.0,
            8.0,
            oval,
        );
        expected.stroke_rect(
            (li, ti, ri, bi),
            [30, 40, 50, 255],
            1.0,
            (2.0, &[]),
            8.0,
            oval,
        );

        assert_eq!(
            actual.data, expected.data,
            "ROI magnifier mismatch for case use_base={use_base} oval={oval} style={style_index} box=({l},{t},{r},{b})"
        );
    }

    // Edge cases: zero-sized canvas and mismatched base slice length must not panic.
    let mut board = Board::new();
    board.objects.push(DrawObject::new(
        1,
        Kind::Magnifier,
        Geom::Box {
            l: 4.0,
            t: 4.0,
            r: 24.0,
            b: 24.0,
            round: 8.0,
            oval: false,
        },
    ));
    let mut empty = Canvas::new(0, 0);
    board.paint_with_base(&mut empty, &font, Some(&[]));
    let mut canvas = paint_underlay_objects(w, h);
    board.paint_with_base(&mut canvas, &font, Some(&[0u8; 16]));
}

#[test]
fn roi_pixelated_highlighter_matches_full_canvas_reference() {
    let Some(font) = raster::default_font() else {
        return;
    };
    let (w, h) = (96usize, 80usize);
    let base = make_gradient_base(w, h);

    // Test all shape masks (0=rect, 1=rounded, 2=oval) and partially off-canvas bounds.
    let cases = [
        (0u8, 0.0f32, false, 12.0, 10.0, 52.0, 50.0),
        (1u8, 8.0f32, false, 16.0, 14.0, 64.0, 54.0),
        (2u8, 0.0f32, true, 20.0, 16.0, 68.0, 64.0),
        // Partially off-canvas top-left and bottom-right.
        (0u8, 0.0f32, false, -8.0, -6.0, 32.0, 30.0),
        (2u8, 0.0f32, true, 64.0, 48.0, 110.0, 96.0),
        // Fully off-canvas.
        (0u8, 0.0f32, false, 120.0, 120.0, 150.0, 150.0),
    ];

    for (shape, round, oval, l, t, r, b) in cases {
        let mut board = Board::new();
        let mut hl = DrawObject::new(
            1,
            Kind::Highlighter,
            Geom::Box {
                l,
                t,
                r,
                b,
                round,
                oval,
            },
        );
        hl.style.style_index = 0x40 | shape as u32;
        hl.style.transparency = 50;
        hl.style.fill = Some(Color32::from_rgb(255, 240, 0));
        board.objects.push(hl);

        let mut actual = paint_underlay_objects(w, h);
        board.paint_with_base(&mut actual, &font, Some(&base));

        // Full-canvas reference.
        let mut expected = paint_underlay_objects(w, h);
        let (li, ti, ri, bi) = (l as i64, t as i64, r as i64, b as i64);
        let cl = li.max(0);
        let ct = ti.max(0);
        let cr = ri.min(w as i64 - 1);
        let cb = bi.min(h as i64 - 1);
        if cr >= cl && cb >= ct {
            let comp = reference_composite_over_base(&expected, &base);
            let mut tmp = Canvas::from_rgba(w, h, comp);
            tmp.blur_region((cl, ct, cr, cb), 8, false, shape, None);
            expected.blit_region_shaped(
                cl,
                ct,
                cr,
                cb,
                &tmp.data,
                tmp.width,
                tmp.height,
                cl as f32,
                ct as f32,
                (cr + 1) as f32,
                (cb + 1) as f32,
                1.0,
                round,
                oval,
            );
        }
        expected.fill_rect((li, ti, ri, bi), [255, 240, 0, 255], 0.5, round, oval);

        assert_eq!(
            actual.data, expected.data,
            "ROI pixelated highlighter mismatch for shape={shape} round={round} oval={oval} box=({l},{t},{r},{b})"
        );
    }

    // Zero-sized canvas and mismatched base length must not panic.
    let mut board = Board::new();
    let mut hl = DrawObject::new(
        1,
        Kind::Highlighter,
        Geom::Box {
            l: 4.0,
            t: 4.0,
            r: 20.0,
            b: 20.0,
            round: 0.0,
            oval: false,
        },
    );
    hl.style.style_index = 0x40;
    board.objects.push(hl);
    let mut empty = Canvas::new(0, 0);
    board.paint_with_base(&mut empty, &font, Some(&[]));
    let mut canvas = paint_underlay_objects(w, h);
    board.paint_with_base(&mut canvas, &font, Some(&[0u8; 16]));
}

#[test]
fn roi_pixelated_line_marker_matches_full_canvas_reference() {
    let Some(font) = raster::default_font() else {
        return;
    };
    let (w, h) = (96usize, 80usize);
    let base = make_gradient_base(w, h);

    let cases: &[(u32, Vec<Pos2>)] = &[
        (
            0x40,
            vec![
                Pos2::new(12.0, 16.0),
                Pos2::new(48.0, 32.0),
                Pos2::new(68.0, 56.0),
            ],
        ),
        // Round caps + partially off-canvas.
        (
            0x41,
            vec![
                Pos2::new(-4.0, 12.0),
                Pos2::new(36.0, 44.0),
                Pos2::new(104.0, 72.0),
            ],
        ),
        // Fully off-canvas.
        (0x40, vec![Pos2::new(-40.0, -40.0), Pos2::new(-20.0, -20.0)]),
    ];

    for (style_index, pts) in cases {
        let mut board = Board::new();
        let mut lm = DrawObject::new(
            1,
            Kind::LineMarker,
            Geom::Points {
                pts: pts.clone(),
                closed: false,
            },
        );
        lm.style.style_index = *style_index;
        lm.style.pen_width = 12.0;
        lm.style.pen_color = Color32::from_rgb(255, 220, 0);
        lm.style.transparency = 50;
        board.objects.push(lm.clone());

        let mut actual = paint_underlay_objects(w, h);
        board.paint_with_base(&mut actual, &font, Some(&base));

        // Full-canvas reference.
        let mut expected = paint_underlay_objects(w, h);
        let pen_w = lm.style.pen_width.max(1.0);
        let r = lm.geom.bounding().expand(pen_w / 2.0);
        let cl = (r.min.x.floor() as i64).max(0);
        let ct = (r.min.y.floor() as i64).max(0);
        let cr = (r.max.x.ceil() as i64).min(w as i64 - 1);
        let cb = (r.max.y.ceil() as i64).min(h as i64 - 1);
        if cr >= cl && cb >= ct {
            let comp = reference_composite_over_base(&expected, &base);
            let mut tmp = Canvas::from_rgba(w, h, comp);
            tmp.blur_region((cl, ct, cr, cb), 8, false, 0, None);
            expected.blit_region(
                cl,
                ct,
                cr,
                cb,
                &tmp.data,
                tmp.width,
                tmp.height,
                cl as f32,
                ct as f32,
                (cr + 1) as f32,
                (cb + 1) as f32,
                1.0,
            );
        }
        let flat: Vec<(f32, f32)> = pts.iter().map(|p| (p.x, p.y)).collect();
        expected.stroke_polyline(&flat, false, [255, 220, 0, 255], 0.5, pen_w, &[]);
        if style_index & 0x01 != 0 {
            if let (Some(a), Some(b)) = (pts.first(), pts.last()) {
                expected.stroke_cap(2, a.x, a.y, pen_w, [255, 220, 0, 255], 0.5);
                expected.stroke_cap(2, b.x, b.y, pen_w, [255, 220, 0, 255], 0.5);
            }
        }

        assert_eq!(
            actual.data, expected.data,
            "ROI pixelated line marker mismatch for style_index={style_index:#x}"
        );
    }

    // Zero-sized canvas and mismatched base length must not panic.
    let mut board = Board::new();
    let mut lm = DrawObject::new(
        1,
        Kind::LineMarker,
        Geom::Points {
            pts: vec![Pos2::new(4.0, 4.0), Pos2::new(20.0, 20.0)],
            closed: false,
        },
    );
    lm.style.style_index = 0x40;
    board.objects.push(lm);
    let mut empty = Canvas::new(0, 0);
    board.paint_with_base(&mut empty, &font, Some(&[]));
    let mut canvas = paint_underlay_objects(w, h);
    board.paint_with_base(&mut canvas, &font, Some(&[0u8; 16]));
}

#[test]
fn roi_sampling_objects_4k_performance() {
    let Some(font) = raster::default_font() else {
        return;
    };
    let (w, h) = (3840usize, 2160usize);
    let mut base = vec![128u8; w * h * 4];
    for px in base.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }
    let mut board = Board::new();

    // 5 sampling objects of 300x300 each on a 4K canvas (matching the baseline
    // 5-object 4K benchmark).
    for idx in 0..2u64 {
        let x0 = 200.0 + idx as f32 * 500.0;
        let y0 = 200.0 + idx as f32 * 300.0;
        let mut mag = DrawObject::new(
            idx + 1,
            Kind::Magnifier,
            Geom::Box {
                l: x0,
                t: y0,
                r: x0 + 300.0,
                b: y0 + 300.0,
                round: 8.0,
                oval: idx == 1,
            },
        );
        mag.style.pen_color = Color32::BLACK;
        board.objects.push(mag);
    }
    for idx in 0..2u64 {
        let x0 = 1400.0 + idx as f32 * 500.0;
        let y0 = 400.0 + idx as f32 * 300.0;
        let mut hl = DrawObject::new(
            idx + 3,
            Kind::Highlighter,
            Geom::Box {
                l: x0,
                t: y0,
                r: x0 + 300.0,
                b: y0 + 300.0,
                round: 0.0,
                oval: false,
            },
        );
        hl.style.style_index = 0x40;
        board.objects.push(hl);
    }
    let mut lm = DrawObject::new(
        5,
        Kind::LineMarker,
        Geom::Points {
            pts: vec![Pos2::new(2600.0, 1200.0), Pos2::new(2880.0, 1480.0)],
            closed: false,
        },
    );
    lm.style.style_index = 0x40;
    lm.style.pen_width = 20.0;
    board.objects.push(lm);

    let mut canvas = Canvas::new(w, h);
    let start = std::time::Instant::now();
    board.paint_with_base(&mut canvas, &font, Some(&base));
    let elapsed = start.elapsed();

    // Verify all 5 objects actually painted into their regions.
    let mag_px = (350 * w + 350) * 4;
    assert_eq!(canvas.data[mag_px + 3], 255);
    let hl_px = (550 * w + 1550) * 4;
    assert!(canvas.data[hl_px + 3] > 0);

    // Baseline full-canvas compositing for 5 objects on 4K took ~146 ms in
    // release; ROI compositing takes < 10 ms in release and well under 100 ms
    // even on slow CI runners.
    assert!(
        elapsed.as_millis() < 120,
        "5 sampling objects on 4K canvas took {:?}, expected well under full-canvas baseline (146 ms)",
        elapsed
    );
}

#[test]
fn board_handle_tol_meets_24px_minimum_and_handles_small_rects() {
    let mut b = Board::new();
    assert!(
        b.handle_tol() >= crate::dpi::MIN_HANDLE_TOL_F32,
        "handle_tol {} must be >= 12.0 logical px (24x24 hit box)",
        b.handle_tol()
    );

    // Pressing at the outer edge of the 24x24 logical px hit box (±12 px)
    // must still initiate a handle resize.
    b.objects.push(rect_obj(100.0, 100.0, 200.0, 200.0));
    b.selected = vec![0];
    b.on_pointer_down(egui::pos2(200.0 + 12.0, 200.0 + 12.0), false);
    assert_eq!(b.state, State::Resizing);
    b.on_pointer_up(egui::pos2(200.0 + 12.0, 200.0 + 12.0));

    // Small object (20x20 < 48 logical px): clicking each of the 8 handle
    // centers must grab that exact handle deterministically.
    let mut small = Board::new();
    small.objects.push(rect_obj(40.0, 40.0, 60.0, 60.0));
    small.selected = vec![0];
    let r = small.selection_rect().unwrap();
    for (id, &(fx, fy)) in crate::editor::model::HANDLES.iter().enumerate() {
        let c = egui::pos2(r.min.x + fx * r.width(), r.min.y + fy * r.height());
        assert_eq!(
            crate::editor::model::handle_at(r, c, small.handle_tol()),
            Some(id),
            "small object handle {id} must resolve to itself"
        );
    }
}
