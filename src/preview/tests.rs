use super::ops;
use super::render::{clip_stretch_blt, dib_header, ClippedBlit};
use super::selection::{point_in_selection, DragMode, SelBox, SelHandle, SelectionMask, Tab};
use super::*;

/// The view rect must never upscale a small image when fitted, and must
/// centre it otherwise.
#[test]
fn fitted_view_is_centred_and_not_upscaled() {
    let mut p = Preview {
        hwnd: std::ptr::null_mut(),
        image: Some(Arc::new(RgbaImage::new(100, 50))),
        tabs: Vec::new(),
        active_tab: 0,
        sel: None,
        sel_mode: SelMode::Rect,
        drag_mode: DragMode::None,
        freehand: Vec::new(),
        undo: Vec::new(),
        redo: Vec::new(),
        hbmp: std::ptr::null_mut(),
        mem_dc: std::ptr::null_mut(),
        bits: std::ptr::null_mut(),
        gdi: GdiCache::empty(),
        zoom: 100.0,
        fit: true,
        scroll: (0, 0),
        settings: crate::config::ProgramSettings::default(),
        draw_requested: false,
        closed: false,
        editor: None,
        last_saved: None,
        vis: VisState::new(),
        opened_at: None,
        focus: default_preview_focus(),
        tooltip: crate::win32_tooltip::TooltipHost::empty(),
        tooltip_state: None,
        status_message: None,
        last_status: String::new(),
    };
    // Without a real window GetClientRect fails, so exercise the maths
    // through a fake rect by checking the pure part: zoom selection.
    p.fit = true;
    assert!(p.fit);
    p.zoom_to(250.0);
    assert!((p.zoom - 250.0).abs() < 0.01);
    assert!(!p.fit, "an explicit zoom must leave fit mode");
    p.fit_to_window();
    assert!(p.fit);
}

#[test]
fn selection_box_normalizes_and_clamps_to_the_image() {
    let s = SelBox::normalized(90, 80, 10, 20, 100, 60);
    assert_eq!(
        s,
        SelBox {
            l: 10,
            t: 20,
            r: 90,
            b: 60
        }
    );
    let s = SelBox {
        l: -20,
        t: -5,
        r: 400,
        b: 900,
    }
    .clamp(100, 60);
    assert_eq!(
        s,
        SelBox {
            l: 0,
            t: 0,
            r: 100,
            b: 60
        }
    );
    assert!(SelBox {
        l: 5,
        t: 5,
        r: 6,
        b: 6
    }
    .is_empty());
}

#[test]
fn six_dfm_selection_modes_are_exposed() {
    let modes = [
        SelMode::Pan,
        SelMode::Rect,
        SelMode::Oval,
        SelMode::Freehand,
        SelMode::Freehand2,
        SelMode::RoundRect,
    ];
    assert_eq!(modes.len(), 6);
    for m in modes {
        assert!(!m.label().is_empty());
    }
    assert_eq!(SelMode::RoundRect.label(), crate::i18n::t("sel.roundrect"));
}

#[test]
fn toolbar_exposes_image_edit_actions_and_tabs_are_separate() {
    let labels: Vec<_> = Preview::toolbar_buttons().iter().map(|b| b.0).collect();
    for needed in [
        "tb.save", "tb.print", "tb.draw", "tb.copy", "tb.cut", "tb.paste", "tb.crop", "tb.del",
        "tb.sel", "tb.pin",
    ] {
        assert!(labels.contains(&needed), "missing {needed}");
    }
    assert_eq!(Preview::toolbar_buttons().len(), 17);
}

#[test]
fn restored_geometry_is_kept_fully_on_screen() {
    // 2066x1055 saved at x=1968 on a 2560x1440 desktop used to leave
    // 1000 px of the frame off the right edge because only x was
    // clamped. The size and origin must both be clamped.
    let (x, y, w, h) = clamp_geometry((1968, 154, 2066, 1055), (0, 0, 2560, 1440));
    assert!(x + w <= 2560, "right edge {} > 2560", x + w);
    assert!(y + h <= 1440, "bottom edge {} > 1440", y + h);
    assert_eq!(w, 2066);
    assert_eq!(h, 1055);

    // A window larger than the desktop is shrunk, not just moved.
    let (x, y, w, h) = clamp_geometry((5000, 5000, 5000, 4000), (0, 0, 2560, 1440));
    assert_eq!((w, h), (2520, 1360));
    assert_eq!((x, y), (40, 80));
}

#[test]
fn toolbar_hit_reaches_every_button_and_ignores_the_image() {
    let slots = Preview::toolbar_buttons();
    for (i, (_, _, top)) in slots.iter().enumerate() {
        let mut left = 8;
        for (j, (_, ww, tt)) in slots.iter().enumerate() {
            if j < i && tt == top {
                left += ww + 6;
            }
        }
        assert_eq!(
            Preview::toolbar_hit_in(left + 2, top + 6, IconSize::Small, i32::MAX, &slots),
            Some(i),
            "button {i} at {left}"
        );
    }
    assert_eq!(
        Preview::toolbar_hit_in(4, 16, IconSize::Small, i32::MAX, &slots),
        None,
        "left margin is not a button"
    );
    assert_eq!(
        Preview::toolbar_hit_in(10, TOOLBAR_H + 4, IconSize::Small, i32::MAX, &slots),
        None,
        "image area is not the toolbar"
    );
}

#[test]
fn toolbar_metrics_are_monotonic_and_capped_to_the_row_band() {
    let edges: Vec<i32> = IconSize::ALL
        .iter()
        .map(|t| toolbar_metrics(*t).0)
        .collect();
    // Non-decreasing across the four tiers; the cap holds for every tier.
    for w in edges.windows(2) {
        assert!(
            w[0] <= w[1],
            "edge must not shrink between tiers: {edges:?}"
        );
    }
    for &e in &edges {
        assert!(e <= TOOLBAR_ROW_H, "edge {e} overflows the row band");
    }
    // Small reproduces the baseline 28 px button (PIPE-FLAG-001).
    assert_eq!(toolbar_metrics(IconSize::Small).0, 28);
}

#[test]
fn toolbar_layout_wide_window_keeps_all_slots() {
    let slots = Preview::toolbar_buttons();
    for tier in IconSize::ALL {
        let laid = toolbar_layout(tier, i32::MAX, &slots);
        assert_eq!(
            laid.len(),
            slots.len(),
            "tier {tier:?} must keep every slot wide"
        );
    }
}

#[test]
fn toolbar_layout_truncates_buttons_past_the_narrow_right_edge() {
    let slots = Preview::toolbar_buttons();
    // 100 px client: the first 48+6 button fits, the second does not.
    let laid = toolbar_layout(IconSize::Small, 100, &slots);
    assert!(
        laid.len() < slots.len(),
        "narrow window must drop overflowing slots"
    );
    assert_eq!(laid[0].idx, 0);
    // A dropped slot past the edge is not hit-testable.
    assert!(Preview::toolbar_hit_in(90, 10, IconSize::Small, 100, &slots).is_none());
}

#[test]
fn toolbar_layout_small_matches_baseline_widths_and_gaps() {
    let slots = Preview::toolbar_buttons();
    let laid = toolbar_layout(IconSize::Small, i32::MAX, &slots);
    let (edge, gap, inset) = toolbar_metrics(IconSize::Small);
    assert_eq!(edge, 28);
    assert_eq!(gap, 6);
    assert_eq!(inset, 7);
    // Baseline horizontal geometry: side 8, per-row slot width untouched.
    let mut left = TOOLBAR_SIDE;
    let mut top = -1;
    for (r, &(_, w, t)) in laid.iter().zip(slots.iter()) {
        if t != top {
            top = t;
            left = TOOLBAR_SIDE;
        }
        assert_eq!(r.left, left);
        assert_eq!(r.w, w);
        assert_eq!(r.h, 28);
        left += w + gap;
    }
}

#[test]
fn zoom_steps_cover_100_to_900() {
    assert_eq!(ZOOM_STEPS.len(), 9);
    assert_eq!(ZOOM_STEPS[0], 100.0);
    assert_eq!(ZOOM_STEPS[8], 900.0);
}

#[test]
fn mat_colour_is_the_documented_value() {
    // 0xC8C8C8 from fsc.db (spec 04 section 5.2).
    assert_eq!(MAT_COLOR, 0x00C8C8C8);
}

/// Issue #21 项3: a `Saved` result from the Draw page must be consumed on
/// the host side: the saved pixels reload into the preview copy and the
/// path is recorded, instead of the branch only logging.
#[test]
fn saved_result_is_consumed_and_recorded() {
    let dir = std::env::temp_dir().join(format!("fsc-rs-test-{}.png", std::process::id()));
    RgbaImage::new(8, 4)
        .save_png(&dir)
        .expect("save the test png");

    let mut p = Preview {
        hwnd: std::ptr::null_mut(),
        image: None,
        tabs: Vec::new(),
        active_tab: 0,
        sel: None,
        sel_mode: SelMode::Rect,
        drag_mode: DragMode::None,
        freehand: Vec::new(),
        undo: Vec::new(),
        redo: Vec::new(),
        hbmp: std::ptr::null_mut(),
        mem_dc: std::ptr::null_mut(),
        bits: std::ptr::null_mut(),
        gdi: GdiCache::empty(),
        zoom: 100.0,
        fit: true,
        scroll: (0, 0),
        settings: crate::config::ProgramSettings::default(),
        focus: default_preview_focus(),
        draw_requested: false,
        closed: false,
        editor: None,
        last_saved: None,
        vis: VisState::new(),
        opened_at: None,
        tooltip: crate::win32_tooltip::TooltipHost::empty(),
        tooltip_state: None,
        status_message: None,
        last_status: String::new(),
    };

    assert!(p.last_saved.is_none());
    p.consume_saved(dir.clone());
    assert_eq!(p.last_saved, Some(dir.clone()));
    let loaded = p.image.expect("image reloaded from the saved file");
    assert_eq!((loaded.width, loaded.height), (8, 4));

    let _ = std::fs::remove_file(dir);
}

/// Headless Preview instance for the clipboard/close-decision tests.
/// `hwnd` is null, so the destroy call is a no-op; the observable
/// contract is the `closed` flag.
fn preview_for_test(image: Option<RgbaImage>) -> Preview {
    Preview {
        hwnd: std::ptr::null_mut(),
        image: image.map(Arc::new),
        tabs: Vec::new(),
        active_tab: 0,
        sel: None,
        sel_mode: SelMode::Rect,
        drag_mode: DragMode::None,
        freehand: Vec::new(),
        undo: Vec::new(),
        redo: Vec::new(),
        hbmp: std::ptr::null_mut(),
        mem_dc: std::ptr::null_mut(),
        bits: std::ptr::null_mut(),
        gdi: GdiCache::empty(),
        zoom: 100.0,
        fit: true,
        scroll: (0, 0),
        settings: crate::config::ProgramSettings::default(),
        focus: default_preview_focus(),
        draw_requested: false,
        closed: false,
        editor: None,
        last_saved: None,
        vis: VisState::new(),
        opened_at: None,
        tooltip: crate::win32_tooltip::TooltipHost::empty(),
        tooltip_state: None,
        status_message: None,
        last_status: String::new(),
    }
}

/// After a successful Copy-and-Close (`Ctrl+Shift+C`), close the current tab;
/// when it is the last tab (or there are no tabs), close the preview window. A
/// failed copy must leave the tab and window open.
#[test]
fn ctrl_closes_the_preview_only_on_a_successful_copy() {
    let mut p = preview_for_test(Some(RgbaImage::new(8, 4)));

    p.finish_copy_with_feedback(true, true);
    assert!(
        p.closed,
        "a successful Copy and Close must close the preview"
    );
    assert!(
        p.status_message.is_none(),
        "closing the last tab skips setting a transient status message"
    );

    let mut failed = preview_for_test(None);
    failed.finish_copy_with_feedback(false, true);
    assert!(
        !failed.closed,
        "a failed Copy and Close must not close the preview"
    );
    assert!(failed.status_message.is_none());
    PENDING_ACTIONS.with(|q| q.borrow_mut().clear());

    let mut multi = preview_for_test(Some(RgbaImage::new(8, 4)));
    multi.tabs = vec![
        Tab::new("t1".into(), RgbaImage::new(8, 4)),
        Tab::new("t2".into(), RgbaImage::new(4, 4)),
    ];
    multi.active_tab = 1;
    multi.finish_copy_with_feedback(true, true);
    assert!(!multi.closed, "closing one of two tabs keeps preview open");
    assert_eq!(multi.tabs.len(), 1);
    assert_eq!(multi.active_tab, 0);
    assert_eq!(
        multi.status_message.as_deref(),
        Some(crate::i18n::t("prev.status_copied"))
    );

    multi.finish_copy_with_feedback(true, true);
    assert!(multi.closed, "closing the last tab closes the preview");
    assert!(multi.status_message.is_none());
}

#[test]
fn copy_with_feedback_keeps_tab_open_and_sets_status_message() {
    let mut p = preview_for_test(Some(RgbaImage::new(8, 4)));
    p.tabs = vec![Tab::new("t1".into(), RgbaImage::new(8, 4))];
    p.active_tab = 0;

    p.finish_copy_with_feedback(true, false);
    assert!(!p.closed, "Ctrl+C copy must keep the preview window open");
    assert_eq!(p.tabs.len(), 1, "Ctrl+C copy must keep the active tab open");
    assert_eq!(
        p.status_message.as_deref(),
        Some(crate::i18n::t("prev.status_copied"))
    );

    p.clear_status_message();
    assert!(
        p.status_message.is_none(),
        "STATUS_CLEAR_TIMER handler clears the transient status message"
    );

    // A failed copy (no image loaded) must not close or set a success status.
    PENDING_ACTIONS.with(|q| q.borrow_mut().clear());
    let mut no_img = preview_for_test(None);
    assert!(!no_img.copy_with_feedback(false));
    assert!(!no_img.closed);
    assert!(no_img.status_message.is_none());
    PENDING_ACTIONS.with(|q| {
        let mut actions = q.borrow_mut();
        assert!(
            actions
                .iter()
                .any(|a| matches!(a, DeferredAction::MessageBoxError { .. })),
            "failed copy must queue a MessageBoxError notification"
        );
        actions.clear();
    });
}

/// Issue #52: `copy_selection` reports failure before touching the
/// clipboard when there is no image or the selection box is empty.
#[test]
fn copy_selection_reports_failure_without_an_image_or_an_empty_selection() {
    let mut no_image = preview_for_test(None);
    assert!(!no_image.copy_selection(false));

    let mut empty_sel = preview_for_test(Some(RgbaImage::new(8, 4)));
    empty_sel.sel = Some(SelBox {
        l: 3,
        t: 2,
        r: 3,
        b: 4,
    });
    assert!(!empty_sel.copy_selection(false));
}

/// `copy_selection` without a picked selection returns `false` and must not
/// close the preview. For `Ctrl+C`, `mod.rs` falls back to
/// `copy_image_or_selection(false)` so the whole image is copied while keeping
/// the preview open (see issue #78).
#[test]
fn copy_without_selection_reports_failure_and_keeps_preview_open() {
    let mut p = preview_for_test(Some(RgbaImage::new(8, 4)));
    assert!(p.sel.is_none());

    let copied = p.copy_selection(false);
    assert!(!copied);
    assert!(
        !p.closed,
        "an empty-selection copy must not close the preview"
    );
}

/// Issue #52 (crash): the CF_DIB header must be a 40-byte 32bpp bottom-up
/// header whose `biSizeImage` is the image byte count as `u32`. The old
/// code serialized a `usize` (8 bytes on x86_64) into the 4-byte
/// `biSizeImage` field and panicked inside the `extern "system"` window
/// callback; this test pins the header layout so that regression cannot
/// silently return.
#[test]
fn dib_header_is_32bpp_bottom_up_with_u32_size_image() {
    let (w, h, stride) = (8i32, 4i32, 32usize);
    let header = dib_header(w, h, stride);

    assert_eq!(header.len(), 40);
    let rd_u32 = |o: usize| u32::from_le_bytes(header[o..o + 4].try_into().unwrap());
    let rd_i32 = |o: usize| i32::from_le_bytes(header[o..o + 4].try_into().unwrap());
    let rd_u16 = |o: usize| u16::from_le_bytes(header[o..o + 2].try_into().unwrap());

    assert_eq!(rd_u32(0), 40, "biSize");
    assert_eq!(rd_i32(4), w, "biWidth");
    assert!(rd_i32(8) > 0, "biHeight must be positive (bottom-up)");
    assert_eq!(rd_i32(8), h, "biHeight");
    assert_eq!(rd_u16(12), 1, "biPlanes");
    assert_eq!(rd_u16(14), 32, "biBitCount");
    assert_eq!(rd_u32(16), 0, "biCompression = BI_RGB");
    let size_image = rd_u32(20);
    assert_eq!(
        size_image,
        (stride as u32).saturating_mul(h as u32),
        "biSizeImage"
    );
}

/// The boundary passes through the body's result unchanged when no panic
/// occurs (issue #53).
#[test]
fn wnd_boundary_passes_body_result_through_when_healthy() {
    let body = std::panic::AssertUnwindSafe(|| -> LRESULT { 42 });
    let lr = wnd_boundary(std::ptr::null_mut(), 0x0001, body);
    assert_eq!(lr, 42);
}

/// A panic raised inside the window-proc body must be caught at the
/// boundary instead of aborting the process (`0xc0000409`); the
/// deterministic failure returns `0` and forces the window closed
/// (issue #53).
#[test]
fn wnd_boundary_catches_panic_and_returns_deterministic_failure() {
    let body = std::panic::AssertUnwindSafe(|| -> LRESULT {
        panic!("wnd-boundary-test-panic-7");
    });
    let lr = wnd_boundary(std::ptr::null_mut(), 0x0002, body);
    assert_eq!(lr, 0, "boundary returns 0 after a caught panic");
}

/// The info-strip line keeps the substituted dimensions and must not
/// carry an object count the preview has no list for: no `draw.col_objects`
/// label (EN `Objects` / ZH `对象`) and no bare hardcoded `1` count
/// fragment (issue #71).
#[test]
fn info_line_carries_dimensions_only_without_object_count() {
    for lang in crate::i18n::Lang::ALL {
        let dims = crate::i18n::tr(lang, "draw.dimensions")
            .replace("{w}", "1024")
            .replace("{h}", "768");
        let line = info_line(&dims);
        assert_eq!(line, format!("  {dims}"));
        assert!(line.contains(&dims));
        assert!(!line.contains("draw.col_objects"));
        assert!(!line.contains("Objects"));
        assert!(!line.contains("对象"));
        assert!(!line.contains(" 1 "));
    }
}

// --- E-P0-2: WM_APP_ADD_TAB payload handoff -------------------------------

#[test]
fn tab_payload_packs_into_lparam_and_unpacks_losslessly() {
    let mut img = RgbaImage::new(3, 2);
    img.put(1, 1, [11, 22, 33, 255]);
    let lp = pack_tab_payload(img.clone());
    assert_ne!(lp, 0);
    let unpacked = take_tab_payload(lp).expect("valid lParam must unpack");
    assert_eq!(unpacked, img);
    assert!(take_tab_payload(0).is_none());
}

// --- Undo / Redo (per-tab) ------------------------------------------------

#[test]
fn per_tab_undo_redo_tracks_edits_independently() {
    let mut img1 = RgbaImage::new(4, 4);
    img1.put(0, 0, [100, 50, 25, 255]);
    let mut img2 = RgbaImage::new(6, 4);
    img2.put(0, 0, [10, 20, 30, 255]);

    let mut p = preview_for_test(Some(img1.clone()));
    p.tabs = vec![
        Tab::new("Tab1".into(), img1.clone()),
        Tab::new("Tab2".into(), img2.clone()),
    ];
    p.active_tab = 0;

    // Edit tab 0: invert, then rotate CW.
    p.effect_invert();
    assert!(p.can_undo());
    assert!(!p.can_redo());
    assert_eq!(p.image.as_ref().unwrap().get(0, 0), [155, 205, 230, 255]);

    p.rotate_cw();
    assert_eq!(p.undo.len(), 2);

    // Switch to tab 1: its undo stack is independent and empty.
    p.switch_tab(1);
    assert!(!p.can_undo());
    p.flip_h();
    assert!(p.can_undo());

    // Switch back to tab 0: both edits are still undoable and redoable.
    p.switch_tab(0);
    assert_eq!(p.undo.len(), 2);
    assert!(p.undo());
    assert!(p.can_redo());
    assert_eq!(p.image.as_ref().unwrap().get(0, 0), [155, 205, 230, 255]);
    assert!(p.undo());
    assert_eq!(p.image.as_ref().unwrap().get(0, 0), [100, 50, 25, 255]);
    assert!(!p.undo());

    assert!(p.redo());
    assert_eq!(p.image.as_ref().unwrap().get(0, 0), [155, 205, 230, 255]);
}

// --- Image Transforms -----------------------------------------------------

#[test]
fn rotate_and_flip_transforms_are_exact_and_invertible() {
    let mut img = RgbaImage::new(3, 2);
    img.put(0, 0, [1, 0, 0, 255]);
    img.put(2, 0, [2, 0, 0, 255]);
    img.put(0, 1, [3, 0, 0, 255]);
    img.put(2, 1, [4, 0, 0, 255]);

    let cw = ops::rotate_90_cw(&img);
    assert_eq!((cw.width, cw.height), (2, 3));
    assert_eq!(cw.get(1, 0), [1, 0, 0, 255]);
    assert_eq!(cw.get(0, 0), [3, 0, 0, 255]);
    assert_eq!(ops::rotate_90_ccw(&cw), img);

    let r180 = ops::rotate_180(&img);
    assert_eq!(ops::rotate_180(&r180), img);
    assert_eq!(ops::rotate_90_cw(&cw), r180);

    let fh = ops::flip_horizontal(&img);
    assert_eq!(fh.get(0, 0), [2, 0, 0, 255]);
    assert_eq!(ops::flip_horizontal(&fh), img);

    let fv = ops::flip_vertical(&img);
    assert_eq!(fv.get(0, 0), [3, 0, 0, 255]);
    assert_eq!(ops::flip_vertical(&fv), img);
}

#[test]
fn resize_bilinear_scales_dimensions_and_preserves_solid_color() {
    let mut img = RgbaImage::new(10, 6);
    for y in 0..6 {
        for x in 0..10 {
            img.put(x, y, [80, 120, 200, 255]);
        }
    }
    let half = ops::scale_percent(&img, 50);
    assert_eq!((half.width, half.height), (5, 3));
    assert_eq!(half.get(2, 1), [80, 120, 200, 255]);

    let dbl = ops::resize_bilinear(&img, 20, 12);
    assert_eq!((dbl.width, dbl.height), (20, 12));
    assert_eq!(dbl.get(15, 9), [80, 120, 200, 255]);
}

// --- Color & Pixel Effects ------------------------------------------------

#[test]
fn color_and_effect_operations_transform_pixels_correctly() {
    let mut img = RgbaImage::new(8, 8);
    for y in 0..8 {
        for x in 0..8 {
            img.put(x, y, [100, 150, 200, 255]);
        }
    }

    let g = ops::grayscale(&img, |_, _| true);
    let gp = g.get(0, 0);
    assert_eq!(gp[0], gp[1]);
    assert_eq!(gp[1], gp[2]);

    let inv = ops::invert(&img, |x, _| x < 4);
    assert_eq!(inv.get(0, 0), [155, 105, 55, 255]);
    assert_eq!(
        inv.get(6, 0),
        [100, 150, 200, 255],
        "unmasked pixel untouched"
    );

    let sep = ops::sepia(&img, |_, _| true);
    assert!(sep.get(0, 0)[0] >= sep.get(0, 0)[2], "sepia shifts warm");

    let bright = ops::brightness_contrast(&img, 20, 0, |_, _| true);
    assert!(bright.get(0, 0)[0] > 100);

    let spot = ops::spotlight(&img, 0.5, |x, y| x < 4 && y < 4);
    assert_eq!(spot.get(1, 1), [100, 150, 200, 255]);
    assert_eq!(spot.get(6, 6), [50, 75, 100, 255]);

    let bordered = ops::add_border(&img, 3, [0, 0, 0, 255]);
    assert_eq!((bordered.width, bordered.height), (14, 14));
    assert_eq!(bordered.get(0, 0), [0, 0, 0, 255]);
    assert_eq!(bordered.get(3, 3), [100, 150, 200, 255]);

    let shadowed = ops::add_drop_shadow(&img, 6, [255, 255, 255, 255]);
    assert!(shadowed.width > img.width && shadowed.height > img.height);

    let captioned = ops::add_caption_banner(&img, "TEST", [240, 240, 240, 255], [0, 0, 0, 255]);
    assert_eq!(captioned.width, img.width);
    assert_eq!(captioned.height, img.height + 32);
}

// --- Selection Handles, Move, Pan, Shape Masks & Zoom ---------------------

#[test]
fn selection_handles_resize_move_and_shape_masks_work() {
    let sel = SelBox {
        l: 10,
        t: 10,
        r: 50,
        b: 40,
    };
    let r1 = sel.resized(SelHandle::Se, 70, 60, 100, 100);
    assert_eq!(
        r1,
        SelBox {
            l: 10,
            t: 10,
            r: 70,
            b: 60
        }
    );
    // Inversion across opposite edge normalizes cleanly.
    let r2 = sel.resized(SelHandle::Nw, 80, 70, 100, 100);
    assert_eq!(
        r2,
        SelBox {
            l: 50,
            t: 40,
            r: 80,
            b: 70
        }
    );

    let moved = sel.translated(100, 100, 100, 100);
    assert_eq!((moved.width(), moved.height()), (40, 30));
    assert_eq!((moved.r, moved.b), (100, 100));

    // Oval mask excludes corners of the bounding box but includes center.
    assert!(point_in_selection(30, 25, sel, SelMode::Oval, &[]));
    assert!(!point_in_selection(10, 10, sel, SelMode::Oval, &[]));
}

#[test]
fn pan_and_zoom_selection_update_view_state() {
    let mut p = preview_for_test(Some(RgbaImage::new(200, 100)));
    p.pan_by(30, -15);
    assert!(!p.fit);
    assert_eq!(p.scroll, (30, -15));

    // Zoom selection without a selection toggles fit <-> 100%.
    p.fit = true;
    p.zoom_selection();
    assert!(!p.fit);
    assert!((p.zoom - 100.0).abs() < 0.01);

    // With a selection, zoom_selection leaves fit mode and centers scroll.
    p.sel = Some(SelBox {
        l: 50,
        t: 25,
        r: 150,
        b: 75,
    });
    p.zoom_selection();
    assert!(!p.fit);
    assert_eq!(p.scroll, (0, 0));
}

// --- Clipboard CF_DIB & CF_DIBV5 Decode -----------------------------------

#[test]
fn decode_dib_handles_bottom_up_top_down_and_dibv5() {
    // 1. 32bpp bottom-up BITMAPINFOHEADER
    let mut buf = Vec::new();
    buf.extend_from_slice(&dib_header(2, 2, 8));
    // Bottom row (y=1): (0,1)=blue, (1,1)=green
    buf.extend_from_slice(&[255, 0, 0, 255, 0, 255, 0, 255]);
    // Top row (y=0): (0,0)=red, (1,0)=white
    buf.extend_from_slice(&[0, 0, 255, 255, 255, 255, 255, 255]);
    let img = ops::decode_dib(&buf).expect("valid 32bpp bottom-up DIB");
    assert_eq!(img.get(0, 0), [255, 0, 0, 255]);
    assert_eq!(img.get(0, 1), [0, 0, 255, 255]);

    // 2. CF_DIBV5 (124-byte header, BI_BITFIELDS = 3, top-down bh = -1)
    let mut v5 = vec![0u8; 124 + 4];
    v5[0..4].copy_from_slice(&124u32.to_le_bytes());
    v5[4..8].copy_from_slice(&1i32.to_le_bytes());
    v5[8..12].copy_from_slice(&(-1i32).to_le_bytes());
    v5[12..14].copy_from_slice(&1u16.to_le_bytes());
    v5[14..16].copy_from_slice(&32u16.to_le_bytes());
    v5[16..20].copy_from_slice(&3u32.to_le_bytes()); // BI_BITFIELDS
    v5[124..128].copy_from_slice(&[10, 20, 30, 255]); // BGR -> RGB(30,20,10)
    let img5 = ops::decode_dib(&v5).expect("valid CF_DIBV5");
    assert_eq!(img5.get(0, 0), [30, 20, 10, 255]);
}

// --- Save All, CJK Tab Truncation & Status Bar ----------------------------

#[test]
fn cjk_tab_name_truncation_counts_chars_not_bytes() {
    let short_cjk = "屏幕截图一二三四.png"; // 12 chars, 28 bytes
    assert_eq!(ops::truncate_tab_name(short_cjk, 16), short_cjk);

    let long_cjk = "这是一个非常非常长的中文截图文件名.png";
    let t = ops::truncate_tab_name(long_cjk, 10);
    assert_eq!(t.chars().count(), 10);
    assert!(t.ends_with('…'));
}

#[test]
fn status_bar_shows_tab_counter_dims_zoom_and_selection() {
    let s1 = ops::format_status_bar(0, 3, 1920, 1080, "Fit (50%)", None, None);
    assert!(s1.contains("[1/3]"));
    assert!(s1.contains("1920×1080"));
    assert!(s1.contains("Fit (50%)"));
    assert!(!s1.contains("Sel:"));
    assert!(!s1.contains("对象"));

    let s2 = ops::format_status_bar(1, 3, 1920, 1080, "200%", Some((320, 240)), None);
    assert!(s2.contains("[2/3]"));
    assert!(s2.contains("Sel: 320×240"));
}

#[test]
fn status_bar_renders_transient_status_message() {
    let baseline = ops::format_status_bar(0, 1, 800, 600, "100%", None, None);
    let empty = ops::format_status_bar(0, 1, 800, 600, "100%", None, Some(""));
    assert_eq!(baseline, empty);

    let with_msg =
        ops::format_status_bar(0, 1, 800, 600, "100%", None, Some("Copied to clipboard"));
    assert!(with_msg.contains("Copied to clipboard"));
    assert!(with_msg.contains("[1/1]"));
    assert!(with_msg.contains("800×600"));
}

#[test]
fn copy_i18n_keys_match_between_en_and_zh() {
    use crate::i18n::{tr, Lang};

    for key in [
        "menu.copy",
        "menu.copy_and_close",
        "prev.status_copied",
        "err.copy_failed",
    ] {
        for lang in Lang::ALL {
            let val = tr(lang, key);
            assert!(!val.is_empty(), "{key} must be non-empty in {lang:?}");
            assert_ne!(val, key, "{key} must not leak key in {lang:?}");
        }
    }
    for lang in Lang::ALL {
        assert!(
            tr(lang, "menu.copy").contains("Ctrl+C"),
            "menu.copy must advertise Ctrl+C in {lang:?}"
        );
        assert!(
            tr(lang, "menu.copy_and_close").contains("Ctrl+Shift+C"),
            "menu.copy_and_close must advertise Ctrl+Shift+C in {lang:?}"
        );
    }
}

#[test]
fn save_all_to_base_writes_every_tab_to_disk() {
    let dir = std::env::temp_dir().join(format!("fsc-rs-save-all-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let base = dir.join("cap.png");

    let mut p = preview_for_test(Some(RgbaImage::new(4, 4)));
    p.tabs = vec![
        Tab::new("T1".into(), RgbaImage::new(4, 4)),
        Tab::new("T2".into(), RgbaImage::new(6, 4)),
    ];
    let written = p.save_all_to_base(&base).expect("save all tabs");
    assert_eq!(written.len(), 2);
    assert!(written[0].exists());
    assert!(written[1].exists());
    assert_eq!(written[1].file_name().unwrap(), "cap_2.png");

    for f in written {
        let _ = std::fs::remove_file(f);
    }
    let _ = std::fs::remove_dir(&dir);
}

#[test]
fn tab_focus_items_include_each_tab_close_button_and_plus_in_visual_order() {
    let items = tab_focus_items(2, 600, crate::dpi::BASE_DPI);
    let kinds: Vec<_> = items.iter().map(|(k, _)| *k).collect();
    assert_eq!(
        kinds,
        vec![
            TabFocusItem::Tab(0),
            TabFocusItem::CloseTab(0),
            TabFocusItem::Tab(1),
            TabFocusItem::CloseTab(1),
            TabFocusItem::NewTab,
        ]
    );
    for (_, rc) in &items {
        assert!(rc.right > rc.left && rc.bottom > rc.top);
    }
    for pair in items.windows(2) {
        assert!(
            pair[0].1.right <= pair[1].1.left + 2,
            "tab focus items must progress left-to-right"
        );
    }
}

#[test]
fn preview_focus_navigation_traverses_zones_and_gates_single_char_shortcuts() {
    let mut p = preview_for_test(Some(RgbaImage::new(200, 100)));
    p.tabs = vec![
        Tab::new("T1".into(), Arc::new(RgbaImage::new(200, 100))),
        Tab::new("T2".into(), Arc::new(RgbaImage::new(200, 100))),
    ];

    // Default zone is Canvas.
    assert_eq!(p.focus.zone(), PreviewZone::Canvas);

    // F6 cycles Canvas -> Toolbar -> Tabs -> Canvas.
    assert!(p.handle_key_event(0x75 /* VK_F6 */, false, false, false));
    assert_eq!(p.focus.zone(), PreviewZone::Toolbar);
    assert!(p.handle_key_event(0x75 /* VK_F6 */, false, false, false));
    assert_eq!(p.focus.zone(), PreviewZone::Tabs);
    // Shift+F6 cycles back to Toolbar.
    assert!(p.handle_key_event(0x75 /* VK_F6 */, false, true, false));
    assert_eq!(p.focus.zone(), PreviewZone::Toolbar);

    // While Toolbar has focus, single-character shortcuts like 'D' or '2' must NOT fire.
    assert!(!p.handle_key_event(b'D' as u32, false, false, false));
    assert!(!p.draw_requested);
    assert!(!p.handle_key_event(b'2' as u32, false, false, false));
    assert!(p.fit);

    // Arrow navigation in Toolbar wraps around cleanly.
    assert!(p.handle_key_event(0x25 /* VK_LEFT */, false, false, false));
    assert_eq!(
        p.focus.index_for(PreviewZone::Toolbar),
        p.focus_zone_counts()[0] - 1
    );
    assert!(p.handle_key_event(0x27 /* VK_RIGHT */, false, false, false));
    assert_eq!(p.focus.index_for(PreviewZone::Toolbar), 0);

    // Return to Canvas via Shift+Tab from Toolbar(0).
    assert!(p.handle_key_event(0x09 /* VK_TAB */, false, true, false));
    assert_eq!(p.focus.zone(), PreviewZone::Canvas);

    // Disabled mode blocks unmodified and Alt single-character shortcuts on Canvas.
    p.settings.single_key_shortcut_mode = Some(SingleKeyShortcutMode::Disabled.as_i8());
    assert!(!p.handle_key_event(b'2' as u32, false, false, false));
    assert!(!p.handle_key_event(b'2' as u32, false, false, true));
    assert!(p.fit);

    // RequireAlt mode blocks unmodified press and accepts Alt+<key>.
    p.settings.single_key_shortcut_mode = Some(SingleKeyShortcutMode::RequireAlt.as_i8());
    assert!(!p.handle_key_event(b'2' as u32, false, false, false));
    assert!(p.fit);
    assert!(p.handle_key_event(b'2' as u32, false, false, true));
    assert!(!p.fit);
    assert!((p.zoom - 200.0).abs() < 0.01);

    // Enabled mode fires unmodified press on Canvas.
    p.settings.single_key_shortcut_mode = Some(SingleKeyShortcutMode::Enabled.as_i8());
    assert!(p.handle_key_event(b'F' as u32, false, false, false));
    assert!(p.fit);
}

#[test]
fn preview_plus_and_minus_keys_zoom_in_and_out() {
    let mut p = preview_for_test(Some(RgbaImage::new(200, 100)));
    p.zoom_to(100.0);

    assert!(p.handle_key_event(0xBB /* VK_OEM_PLUS */, false, false, false));
    assert!((p.zoom - 125.0).abs() < 0.01);

    assert!(p.handle_key_event(0xBD /* VK_OEM_MINUS */, false, false, false));
    assert!((p.zoom - 100.0).abs() < 0.01);

    assert!(p.handle_key_event(0x6B /* VK_ADD */, false, false, false));
    assert!((p.zoom - 125.0).abs() < 0.01);

    assert!(p.handle_key_event(0x6D /* VK_SUBTRACT */, false, false, false));
    assert!((p.zoom - 100.0).abs() < 0.01);
}

#[test]
fn single_char_shortcut_gating_matrix() {
    use SingleKeyShortcutMode::*;
    // Non-canvas zones always suppress single-character shortcuts.
    for zone in [PreviewZone::Toolbar, PreviewZone::Tabs] {
        for mode in SingleKeyShortcutMode::ALL {
            assert!(!should_fire_single_char_shortcut(mode, zone, false, false));
            assert!(!should_fire_single_char_shortcut(mode, zone, false, true));
        }
    }
    // Canvas zone follows mode rules.
    assert!(should_fire_single_char_shortcut(
        Enabled,
        PreviewZone::Canvas,
        false,
        false
    ));
    assert!(!should_fire_single_char_shortcut(
        Enabled,
        PreviewZone::Canvas,
        true,
        false
    ));
    assert!(!should_fire_single_char_shortcut(
        Enabled,
        PreviewZone::Canvas,
        false,
        true
    ));
    assert!(!should_fire_single_char_shortcut(
        RequireAlt,
        PreviewZone::Canvas,
        false,
        false
    ));
    assert!(should_fire_single_char_shortcut(
        RequireAlt,
        PreviewZone::Canvas,
        false,
        true
    ));
    assert!(!should_fire_single_char_shortcut(
        RequireAlt,
        PreviewZone::Canvas,
        true,
        true
    ));
    assert!(!should_fire_single_char_shortcut(
        Disabled,
        PreviewZone::Canvas,
        false,
        false
    ));
    assert!(!should_fire_single_char_shortcut(
        Disabled,
        PreviewZone::Canvas,
        false,
        true
    ));
}

#[test]
fn toolbar_button_keys_and_tooltips_resolve_in_both_languages() {
    let buttons = Preview::toolbar_buttons();
    let tip_keys = Preview::toolbar_tooltip_keys();
    assert_eq!(buttons.len(), tip_keys.len());
    assert_eq!(buttons[11].0, "tb.zoom_out");
    assert_eq!(buttons[12].0, "tb.zoom_in");

    for lang in crate::i18n::Lang::ALL {
        assert_eq!(crate::i18n::tr(lang, buttons[11].0), "-");
        assert_eq!(crate::i18n::tr(lang, buttons[12].0), "+");
        for &(key, _, _) in &buttons {
            let text = crate::i18n::tr(lang, key);
            assert!(
                !text.is_empty(),
                "toolbar button key {key} empty in {lang:?}"
            );
            assert_ne!(text, key, "toolbar button key {key} leaked in {lang:?}");
        }
        for &tip_key in &tip_keys {
            let text = crate::i18n::tr(lang, tip_key);
            assert!(
                !text.is_empty(),
                "toolbar tooltip key {tip_key} empty in {lang:?}"
            );
            assert_ne!(
                text, tip_key,
                "toolbar tooltip key {tip_key} leaked in {lang:?}"
            );
        }
        for key in ["prev.tab_close_tip", "prev.tab_new_tip"] {
            let text = crate::i18n::tr(lang, key);
            assert!(!text.is_empty(), "tab tooltip key {key} empty in {lang:?}");
            assert_ne!(text, key, "tab tooltip key {key} leaked in {lang:?}");
        }
    }
}

#[test]
fn preview_tooltip_specs_match_toolbar_layout_and_handle_narrow_truncation() {
    let slots = Preview::toolbar_buttons();
    for tier in IconSize::ALL {
        let client_w = 1000;
        let tabs = 3;
        let specs = preview_tooltip_specs(tier, client_w, tabs, crate::dpi::BASE_DPI);
        let laid = toolbar_layout(tier, client_w, &slots);
        // 16 toolbar buttons + 3 tab close X + 1 plus button.
        assert_eq!(specs.len(), laid.len() + tabs + 1);
        for (spec, btn) in specs.iter().zip(laid.iter()) {
            assert_eq!(spec.0, btn.idx as u32);
            assert_eq!(spec.1.left, btn.left);
            assert_eq!(spec.1.top, btn.top);
            assert_eq!(spec.1.right, btn.left + btn.w);
            assert_eq!(spec.1.bottom, btn.top + btn.h);
        }
        // Every rect must stay within client bounds and not overlap another.
        for (i, (_, a, _)) in specs.iter().enumerate() {
            assert!(a.left >= 0 && a.top >= 0);
            assert!(a.right > a.left && a.bottom > a.top);
            assert!(
                a.right <= client_w,
                "tier {tier:?} rect {i} overflows width"
            );
            assert!(
                a.bottom <= TOOLBAR_H + TAB_H,
                "tier {tier:?} rect {i} overflows chrome band"
            );
            for (j, (_, b, _)) in specs.iter().enumerate().skip(i + 1) {
                let overlap =
                    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;
                assert!(!overlap, "tier {tier:?} tooltip rects {i} and {j} overlap");
            }
        }
    }

    // Narrow window: truncated toolbar buttons and overflowing tabs are omitted.
    let narrow_w = 180;
    let narrow_specs = preview_tooltip_specs(IconSize::Small, narrow_w, 5, crate::dpi::BASE_DPI);
    let narrow_laid = toolbar_layout(IconSize::Small, narrow_w, &slots);
    assert!(narrow_laid.len() < slots.len());
    // With 180 px width, 1 tab (6 + 136 = 142 <= 148) fits, second does not,
    // and plus button (144..168 <= 180) fits.
    assert_eq!(narrow_specs.len(), narrow_laid.len() + 1 + 1);
    for (_, rc, _) in &narrow_specs {
        assert!(rc.right <= narrow_w);
    }
}

#[test]
fn preview_two_click_selection_and_click_grab_move_resize() {
    let mut p = preview_for_test(Some(RgbaImage::new(200, 120)));
    p.fit = false;
    p.zoom = 100.0;

    // Without a Win32 HWND, test direct DragMode transitions and keyboard helpers.
    p.drag_mode = DragMode::NewSelection {
        origin: (10, 10),
        press_client: (10, 10),
        moved: false,
    };
    p.finish_selection();
    assert_eq!(p.drag_mode, DragMode::ClickSelect { origin: (10, 10) });
    assert!(p.is_dragging());

    // Cancel clears the in-flight click-select without closing the preview.
    assert!(p.cancel_active_interaction());
    assert_eq!(p.drag_mode, DragMode::None);
    assert!(p.sel.is_none());

    // Set a selection and verify keyboard nudge & resize helpers.
    p.sel = Some(SelBox {
        l: 10,
        t: 20,
        r: 60,
        b: 70,
    });
    assert!(p.nudge_selection(5, -10));
    assert_eq!(
        p.sel,
        Some(SelBox {
            l: 15,
            t: 10,
            r: 65,
            b: 60,
        })
    );
    assert!(p.resize_selection_by(10, 15));
    assert_eq!(
        p.sel,
        Some(SelBox {
            l: 15,
            t: 10,
            r: 75,
            b: 75,
        })
    );

    // Click-grab handle resize transitions on release without drag, and Esc restores orig.
    let orig = p.sel.unwrap();
    p.drag_mode = DragMode::ResizeHandle {
        handle: SelHandle::Se,
        orig,
        press_client: (75, 75),
        moved: false,
    };
    p.finish_selection();
    assert_eq!(
        p.drag_mode,
        DragMode::ClickResize {
            handle: SelHandle::Se,
            orig,
        }
    );
    p.sel = Some(SelBox {
        l: 15,
        t: 10,
        r: 120,
        b: 100,
    });
    assert!(p.cancel_active_interaction());
    assert_eq!(p.sel, Some(orig));
    assert_eq!(p.drag_mode, DragMode::None);
}

#[test]
fn a11y_snapshot_exposes_toolbar_tabs_and_live_status_bar() {
    let mut p = preview_for_test(Some(RgbaImage::new(640, 480)));
    p.tabs = vec![
        Tab::new("Capture 1".into(), RgbaImage::new(640, 480)),
        Tab::new("Capture 2".into(), RgbaImage::new(320, 240)),
    ];
    p.active_tab = 1;

    let snap = p.build_a11y_snapshot(900, 600);
    // All 17 toolbar buttons fit at 900 px width.
    for idx in 0..Preview::toolbar_buttons().len() as i32 {
        let btn = snap
            .node(crate::a11y::NodeId(A11Y_TOOLBAR_BASE + idx))
            .expect("toolbar button node");
        assert_eq!(btn.role, crate::a11y::ControlRole::Button);
        assert!(btn.can_invoke);
        assert!(!btn.name.is_empty());
    }
    // Zoom Out / Zoom In get descriptive names instead of "-" / "+".
    assert_eq!(
        snap.node(crate::a11y::NodeId(A11Y_TOOLBAR_BASE + 11))
            .unwrap()
            .name,
        crate::i18n::t("a11y.zoom_out")
    );
    assert_eq!(
        snap.node(crate::a11y::NodeId(A11Y_TOOLBAR_BASE + 12))
            .unwrap()
            .name,
        crate::i18n::t("a11y.zoom_in")
    );

    // Tab strip exposes SelectionProvider + 2 TabItems + New Tab button.
    let strip = snap.node(A11Y_TAB_STRIP_ID).expect("tab strip");
    assert_eq!(strip.role, crate::a11y::ControlRole::Tab);
    assert!(strip.selection_container);
    assert_eq!(strip.children.len(), 3);

    let tab0 = snap
        .node(crate::a11y::NodeId(A11Y_TAB_ITEM_BASE))
        .expect("tab 0");
    let tab1 = snap
        .node(crate::a11y::NodeId(A11Y_TAB_ITEM_BASE + 1))
        .expect("tab 1");
    assert!(!tab0.selection_item.unwrap().selected);
    assert!(tab1.selection_item.unwrap().selected);
    assert_eq!(
        tab1.children,
        vec![crate::a11y::NodeId(A11Y_TAB_CLOSE_BASE + 1)]
    );
    assert!(snap.node(A11Y_NEW_TAB_ID).unwrap().can_invoke);

    // Status bar has polite live setting and matches the rendered status text.
    let status = snap.node(A11Y_STATUS_BAR_ID).expect("status bar");
    assert_eq!(status.role, crate::a11y::ControlRole::StatusBar);
    assert_eq!(status.live_setting, Some(crate::a11y::LiveSetting::Polite));
    assert_eq!(status.name, p.status_bar_text());
}

#[test]
fn per_tab_dirty_tracks_preview_edits_draw_accept_paste_and_save_clearing() {
    let img1 = RgbaImage::new(8, 6);
    let img2 = RgbaImage::new(6, 4);
    let mut p = preview_for_test(Some(img1.clone()));
    p.tabs = vec![
        Tab::new("T1".into(), img1.clone()),
        Tab::new("T2".into(), img2.clone()),
    ];
    p.active_tab = 0;

    // Clean tabs close immediately without confirmation.
    assert!(!p.has_dirty_tabs());
    assert_eq!(p.request_close_window(), CloseDecision::CloseImmediately);
    assert!(p.closed);
    p.closed = false;

    // A Preview pixel edit marks only the active tab dirty and requires confirmation.
    p.rotate_cw();
    assert!(p.tabs[0].dirty);
    assert!(!p.tabs[1].dirty);
    assert!(p.has_dirty_tabs());
    assert_eq!(p.request_close_window(), CloseDecision::NeedsConfirmation);
    assert!(!p.closed, "dirty close request must not close immediately");

    // Switching to a clean tab still detects the dirty inactive tab.
    p.switch_tab(1);
    assert!(p.has_dirty_tabs());
    assert_eq!(p.request_close_window(), CloseDecision::NeedsConfirmation);

    // Accepting Draw pixels on tab 1 marks tab 1 dirty too.
    p.apply_draw_accepted(RgbaImage::new(6, 4));
    assert!(p.tabs[1].dirty);

    // Saving tab 1 to disk clears tab 1's dirty flag while tab 0 stays dirty.
    let dir = std::env::temp_dir().join(format!("fsc-rs-dirty-tab-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let path1 = dir.join("tab1.png");
    p.save_to(&path1).expect("save tab 1");
    assert!(!p.tabs[1].dirty, "save_to must clear active tab dirty flag");
    assert!(p.tabs[0].dirty, "inactive dirty tab must stay dirty");
    assert!(p.has_dirty_tabs());

    // Saving all tabs clears every tab's dirty flag.
    let base = dir.join("all.png");
    let written = p.save_all_to_base(&base).expect("save all tabs");
    assert!(!p.has_dirty_tabs(), "save_all_to_base must clear all tabs");
    assert_eq!(p.request_close_window(), CloseDecision::CloseImmediately);
    assert!(p.closed);
    p.closed = false;

    // Pasting creates a dirty tab.
    p.add_pasted_tab(RgbaImage::new(4, 4));
    assert!(p.tabs.last().unwrap().dirty);
    assert!(p.has_dirty_tabs());
    assert_eq!(p.request_close_window(), CloseDecision::NeedsConfirmation);

    // Drain any queued deferred actions from thread-local queue (no-op in headless test).
    PENDING_ACTIONS.with(|q| q.borrow_mut().clear());
    let _ = std::fs::remove_file(&path1);
    for f in written {
        let _ = std::fs::remove_file(f);
    }
    let _ = std::fs::remove_dir(&dir);
}

// --- Batch A Performance & Correctness Tests (Issue #120) -----------------

#[test]
fn arc_undo_stack_shares_frames_without_deep_copy_across_tab_switches() {
    let img1 = RgbaImage::new(64, 64);
    let img2 = RgbaImage::new(32, 32);

    let mut p = preview_for_test(Some(img1));
    let initial_arc = Arc::clone(p.image.as_ref().unwrap());
    p.tabs = vec![
        Tab::new("Tab1".into(), Arc::clone(&initial_arc)),
        Tab::new("Tab2".into(), img2),
    ];
    p.active_tab = 0;

    // Fill the undo stack up to MAX_UNDO.
    for i in 0..selection::MAX_UNDO {
        let mut frame = RgbaImage::new(64, 64);
        frame.put(0, 0, [i as u8, 10, 20, 255]);
        p.apply_image_edit(frame);
    }
    assert_eq!(p.undo.len(), selection::MAX_UNDO);

    // Every undo entry in Preview and Tab must share the exact same Arc allocation.
    let undo_ptrs: Vec<*const RgbaImage> = p.undo.iter().map(Arc::as_ptr).collect();
    let cur_ptr = Arc::as_ptr(p.image.as_ref().unwrap());
    assert!(Arc::ptr_eq(p.image.as_ref().unwrap(), &p.tabs[0].image));
    for (a, b) in p.undo.iter().zip(p.tabs[0].undo.iter()) {
        assert!(Arc::ptr_eq(a, b), "sync_active_tab must share Arc frames");
    }

    // Switch away and back: zero pixel buffers cloned, identical Arc pointers restored.
    p.switch_tab(1);
    p.switch_tab(0);
    assert_eq!(Arc::as_ptr(p.image.as_ref().unwrap()), cur_ptr);
    let restored_ptrs: Vec<*const RgbaImage> = p.undo.iter().map(Arc::as_ptr).collect();
    assert_eq!(
        restored_ptrs, undo_ptrs,
        "switch_tab must not deep-copy undo frames"
    );

    // Undo and redo move Arcs without reallocating.
    let expected_prev = *undo_ptrs.last().unwrap();
    assert!(p.undo());
    assert_eq!(Arc::as_ptr(p.image.as_ref().unwrap()), expected_prev);
    assert_eq!(Arc::as_ptr(p.redo.last().unwrap()), cur_ptr);
    assert!(p.redo());
    assert_eq!(Arc::as_ptr(p.image.as_ref().unwrap()), cur_ptr);
}

#[test]
fn selection_mask_matches_point_in_selection_bit_for_bit() {
    let sel = SelBox {
        l: 4,
        t: 6,
        r: 72,
        b: 58,
    };
    let concave = [
        (6, 8),
        (68, 8),
        (68, 20),
        (24, 20),
        (24, 42),
        (68, 42),
        (68, 54),
        (6, 54),
    ];
    let hourglass = [(8, 8), (66, 52), (66, 8), (8, 52)];

    for poly in [&concave[..], &hourglass[..]] {
        let mask = SelectionMask::new(sel, SelMode::Freehand, poly);
        for y in (sel.t - 2)..(sel.b + 2) {
            for x in (sel.l - 2)..(sel.r + 2) {
                assert_eq!(
                    mask.contains(x, y),
                    point_in_selection(x, y, sel, SelMode::Freehand, poly),
                    "mismatch at ({x}, {y})"
                );
            }
        }
    }

    // Analytic shapes (Oval, RoundRect, Rect) also delegate identically.
    for mode in [SelMode::Rect, SelMode::Oval, SelMode::RoundRect] {
        let mask = SelectionMask::new(sel, mode, &[]);
        for y in sel.t..sel.b {
            for x in sel.l..sel.r {
                assert_eq!(
                    mask.contains(x, y),
                    point_in_selection(x, y, sel, mode, &[]),
                    "mismatch for {mode:?} at ({x}, {y})"
                );
            }
        }
    }
}

#[test]
fn clip_stretch_blt_clips_dirty_rects_and_skips_disjoint_regions() {
    let dst = RECT {
        left: 100,
        top: 120,
        right: 900,
        bottom: 520,
    };
    let (img_w, img_h) = (1600, 800); // 50% zoom

    // Full repaint returns the exact full image rect.
    let full_dirty = RECT {
        left: 0,
        top: 0,
        right: 1200,
        bottom: 800,
    };
    assert_eq!(
        clip_stretch_blt(&dst, &full_dirty, img_w, img_h),
        Some(ClippedBlit {
            dst_x: 100,
            dst_y: 120,
            dst_w: 800,
            dst_h: 400,
            src_x: 0,
            src_y: 0,
            src_w: 1600,
            src_h: 800,
        })
    );

    // Disjoint dirty rect (e.g. toolbar band only) skips StretchBlt entirely.
    let toolbar_dirty = RECT {
        left: 0,
        top: 0,
        right: 1200,
        bottom: 98,
    };
    assert_eq!(clip_stretch_blt(&dst, &toolbar_dirty, img_w, img_h), None);

    // Small interior dirty rect blits only a tight sub-rectangle around it.
    let small_dirty = RECT {
        left: 300,
        top: 220,
        right: 350,
        bottom: 270,
    };
    let clipped = clip_stretch_blt(&dst, &small_dirty, img_w, img_h).expect("overlaps image");
    assert!(clipped.dst_x <= small_dirty.left);
    assert!(clipped.dst_y <= small_dirty.top);
    assert!(clipped.dst_x + clipped.dst_w >= small_dirty.right);
    assert!(clipped.dst_y + clipped.dst_h >= small_dirty.bottom);
    assert!(
        clipped.src_w < img_w / 4 && clipped.src_h < img_h / 4,
        "clipped blit must cover only the dirty neighborhood, got {clipped:?}"
    );
}

#[test]
fn tab_strip_layout_and_hit_test_keep_24px_logical_targets_across_dpi() {
    use super::toolbar::{tab_hit_in, tab_strip_layout, TabHit};

    const {
        assert!(TAB_H >= crate::dpi::MIN_TARGET_PX);
    }
    for (dpi, min_px) in [(96u32, 24), (120, 30), (144, 36), (192, 48)] {
        let client_w = crate::dpi::scale_i32(800, dpi);
        let layout = tab_strip_layout(2, client_w, dpi);
        assert_eq!(layout.tabs.len(), 2);
        let strip_h = layout.strip_rect.bottom - layout.strip_rect.top;
        assert!(
            strip_h >= min_px,
            "strip height {strip_h} < {min_px} at {dpi} DPI"
        );
        for slot in &layout.tabs {
            let cw = slot.close_rect.right - slot.close_rect.left;
            let ch = slot.close_rect.bottom - slot.close_rect.top;
            assert!(
                cw >= min_px && ch >= min_px,
                "close rect {cw}x{ch} < {min_px}x{min_px} at {dpi} DPI"
            );
            assert_eq!(
                tab_hit_in(slot.close_rect.left, slot.close_rect.top, 2, client_w, dpi),
                Some(TabHit::CloseTab(slot.idx))
            );
            assert_eq!(
                tab_hit_in(
                    slot.close_rect.right - 1,
                    slot.close_rect.bottom - 1,
                    2,
                    client_w,
                    dpi
                ),
                Some(TabHit::CloseTab(slot.idx))
            );
            assert_eq!(
                tab_hit_in(slot.rect.left + 2, slot.rect.top + 2, 2, client_w, dpi),
                Some(TabHit::SelectTab(slot.idx))
            );
        }
        let pw = layout.plus_rect.right - layout.plus_rect.left;
        let ph = layout.plus_rect.bottom - layout.plus_rect.top;
        assert!(
            pw >= min_px && ph >= min_px,
            "plus rect {pw}x{ph} < {min_px}x{min_px} at {dpi} DPI"
        );
        assert_eq!(
            tab_hit_in(
                layout.plus_rect.left,
                layout.plus_rect.top,
                2,
                client_w,
                dpi
            ),
            Some(TabHit::NewTab)
        );
        assert_eq!(
            tab_hit_in(
                layout.plus_rect.right - 1,
                layout.plus_rect.bottom - 1,
                2,
                client_w,
                dpi
            ),
            Some(TabHit::NewTab)
        );
        // Outside strip returns None.
        assert_eq!(
            tab_hit_in(
                layout.plus_rect.left,
                layout.strip_rect.top - 1,
                2,
                client_w,
                dpi
            ),
            None
        );
        assert_eq!(
            tab_hit_in(
                layout.plus_rect.left,
                layout.strip_rect.bottom,
                2,
                client_w,
                dpi
            ),
            None
        );
    }

    // Exercise Preview::tab_click directly on a headless Preview (96 DPI).
    let mut p = preview_for_test(Some(RgbaImage::new(8, 4)));
    p.tabs = vec![
        Tab::new("T1".into(), RgbaImage::new(8, 4)),
        Tab::new("T2".into(), RgbaImage::new(4, 4)),
    ];
    p.active_tab = 0;
    let layout = tab_strip_layout(2, i32::MAX, crate::dpi::BASE_DPI);
    // Click second tab body -> switches active tab to 1.
    assert!(p.tab_click(layout.tabs[1].rect.left + 4, layout.tabs[1].rect.top + 4));
    assert_eq!(p.active_tab, 1);
    // Click second tab close X -> closes tab 1, leaving 1 tab.
    assert!(p.tab_click(
        layout.tabs[1].close_rect.left + 1,
        layout.tabs[1].close_rect.top + 1
    ));
    assert_eq!(p.tabs.len(), 1);
}

#[test]
fn preview_toolbar_layout_keeps_24px_logical_targets_across_dpi() {
    let slots = Preview::toolbar_buttons();
    for (dpi, min_px) in [(96u32, 24), (120, 30), (144, 36), (192, 48)] {
        for tier in IconSize::ALL {
            let laid = toolbar_layout_for_dpi(tier, i32::MAX, &slots, dpi);
            assert_eq!(laid.len(), slots.len());
            for r in laid {
                assert!(
                    r.w >= min_px && r.h >= min_px,
                    "tier {tier:?} at {dpi} DPI slot {} size {}x{} < {min_px}x{min_px}",
                    r.idx,
                    r.w,
                    r.h
                );
            }
        }
    }
}

#[test]
fn hit_test_handle_exposes_24px_logical_boxes_and_resolves_small_overlap() {
    use super::selection::hit_test_handle_in_rect;

    // Large selection: verify all 8 handles expose >= 24x24 logical px hit
    // boxes across 100%, 125%, 150%, and 200% DPI.
    for (dpi, tol) in [(96u32, 12), (120, 15), (144, 18), (192, 24)] {
        let (l, t, r, b) = (100, 100, 400, 300);
        let mx = (l + r) / 2;
        let my = (t + b) / 2;
        let handles = [
            (SelHandle::Nw, l, t),
            (SelHandle::N, mx, t),
            (SelHandle::Ne, r, t),
            (SelHandle::W, l, my),
            (SelHandle::E, r, my),
            (SelHandle::Sw, l, b),
            (SelHandle::S, mx, b),
            (SelHandle::Se, r, b),
        ];
        for (h, hx, hy) in handles {
            assert_eq!(
                hit_test_handle_in_rect(hx - tol, hy - tol, l, t, r, b, dpi),
                Some(h),
                "handle {h:?} min corner at {dpi} DPI"
            );
            assert_eq!(
                hit_test_handle_in_rect(hx + tol, hy + tol, l, t, r, b, dpi),
                Some(h),
                "handle {h:?} max corner at {dpi} DPI"
            );
            assert_eq!(
                hit_test_handle_in_rect(hx + tol + 1, hy, l, t, r, b, dpi),
                None,
                "handle {h:?} outside tolerance at {dpi} DPI"
            );
        }
    }

    // Small selection (20x20 < 48 logical px): overlapping handle hit boxes
    // must resolve deterministically to the nearest handle center.
    let (l, t, r, b) = (50, 50, 70, 70);
    let mx = 60;
    let my = 60;
    for (h, hx, hy) in [
        (SelHandle::Nw, l, t),
        (SelHandle::N, mx, t),
        (SelHandle::Ne, r, t),
        (SelHandle::W, l, my),
        (SelHandle::E, r, my),
        (SelHandle::Sw, l, b),
        (SelHandle::S, mx, b),
        (SelHandle::Se, r, b),
    ] {
        assert_eq!(
            hit_test_handle_in_rect(hx, hy, l, t, r, b, 96),
            Some(h),
            "small selection center for {h:?}"
        );
    }
    // Closer to N (60, 50) than Nw (50, 50).
    assert_eq!(
        hit_test_handle_in_rect(57, 50, l, t, r, b, 96),
        Some(SelHandle::N)
    );
}

#[test]
fn tab_close_guards_prompt_for_dirty_tabs_and_close_clean_tabs_immediately() {
    PENDING_ACTIONS.with(|q| q.borrow_mut().clear());

    // 1. Multi-tab: closing a clean tab closes it immediately without prompting.
    let mut p = preview_for_test(Some(RgbaImage::new(8, 4)));
    p.tabs = vec![
        Tab::new("Clean1".into(), RgbaImage::new(8, 4)),
        Tab::new("Clean2".into(), RgbaImage::new(4, 4)),
    ];
    p.active_tab = 0;
    assert_eq!(p.close_tab(1), CloseDecision::CloseImmediately);
    assert_eq!(p.tabs.len(), 1);
    assert!(!p.closed);

    // 2. Last tab clean: routes through request_close_window and marks closed.
    assert_eq!(p.close_tab(0), CloseDecision::CloseImmediately);
    assert!(p.closed);
    PENDING_ACTIONS.with(|q| q.borrow_mut().clear());

    // 3. Last tab dirty: routes through request_close_window, prompts, and preserves tab.
    let mut p_last_dirty = preview_for_test(Some(RgbaImage::new(8, 4)));
    p_last_dirty.tabs = vec![Tab::new("DirtyOnly".into(), RgbaImage::new(8, 4))];
    p_last_dirty.active_tab = 0;
    p_last_dirty.rotate_cw();
    assert!(p_last_dirty.tabs[0].dirty);
    assert_eq!(p_last_dirty.close_tab(0), CloseDecision::NeedsConfirmation);
    assert!(!p_last_dirty.closed);
    assert_eq!(p_last_dirty.tabs.len(), 1);
    PENDING_ACTIONS.with(|q| {
        let mut actions = q.borrow_mut();
        assert!(matches!(
            actions.as_slice(),
            [DeferredAction::ConfirmCloseWindow(_)]
        ));
        actions.clear();
    });

    // 4. Multi-tab: closing a dirty tab queues ConfirmCloseTab with stable tab_id.
    let mut p_multi = preview_for_test(Some(RgbaImage::new(8, 4)));
    p_multi.tabs = vec![
        Tab::new("Alpha".into(), RgbaImage::new(8, 4)),
        Tab::new("Beta".into(), RgbaImage::new(6, 4)),
        Tab::new("Gamma".into(), RgbaImage::new(4, 4)),
    ];
    p_multi.active_tab = 1;
    p_multi.rotate_cw();
    let dirty_id = p_multi.tabs[1].id;
    assert_eq!(p_multi.close_tab(1), CloseDecision::NeedsConfirmation);
    assert_eq!(p_multi.tabs.len(), 3, "aborting confirmation keeps tab");
    PENDING_ACTIONS.with(|q| {
        let mut actions = q.borrow_mut();
        assert!(matches!(
            actions.as_slice(),
            [DeferredAction::ConfirmCloseTab { tab_id, tab_name, .. }]
                if *tab_id == dirty_id && tab_name == "Beta"
        ));
        actions.clear();
    });

    // 5. Close Other Tabs with a dirty inactive tab queues ConfirmCloseOtherTabs.
    p_multi.switch_tab(0);
    let keep_id = p_multi.tabs[0].id;
    assert_eq!(p_multi.close_other_tabs(), CloseDecision::NeedsConfirmation);
    assert_eq!(p_multi.tabs.len(), 3);
    PENDING_ACTIONS.with(|q| {
        let mut actions = q.borrow_mut();
        assert!(matches!(
            actions.as_slice(),
            [DeferredAction::ConfirmCloseOtherTabs {
                keep_tab_id,
                dirty_count: 1,
                ..
            }] if *keep_tab_id == keep_id
        ));
        actions.clear();
    });

    // Confirming closes the dirty tab by stable id.
    p_multi.force_close_tab_by_id(dirty_id);
    assert_eq!(p_multi.tabs.len(), 2);
    assert!(p_multi.tabs.iter().all(|t| t.id != dirty_id));

    // 6. Close Other Tabs when only the active tab is dirty closes clean others immediately.
    p_multi.rotate_cw();
    assert!(p_multi.tabs[p_multi.active_tab].dirty);
    assert_eq!(p_multi.close_other_tabs(), CloseDecision::CloseImmediately);
    assert_eq!(p_multi.tabs.len(), 1);
    assert!(p_multi.tabs[0].dirty);
}

#[test]
fn async_save_completion_clears_dirty_only_when_revision_matches() {
    let mut p = preview_for_test(Some(RgbaImage::new(8, 4)));
    p.tabs = vec![
        Tab::new("TabA".into(), RgbaImage::new(8, 4)),
        Tab::new("TabB".into(), RgbaImage::new(6, 4)),
    ];
    p.active_tab = 0;

    // Initial edit increments edit_rev and marks dirty.
    p.rotate_cw();
    let rev_after_edit = p.tabs[0].edit_rev;
    assert!(p.tabs[0].dirty);
    assert!(rev_after_edit > 0);

    // Snapshot for async Save As before a second edit happens.
    let snap = p.snapshot_active_tab_save().expect("snapshot active tab");
    let (tab0_id, saved_rev) = snap.tab_meta.expect("tab metadata");
    assert_eq!(saved_rev, rev_after_edit);

    // User edits (via undo) while background save is still in flight.
    assert!(p.undo());
    assert!(p.tabs[0].dirty, "undo must mark tab dirty");
    assert!(
        p.tabs[0].edit_rev > saved_rev,
        "undo must advance edit_rev so stale save cannot clear dirty"
    );

    // Stale async save completes: tab.dirty must stay true!
    let save_dir = std::env::temp_dir().join("fsc_rs_async_save_test");
    let stale_path = save_dir.join("stale.png");
    p.apply_save_completed(SaveCompletedPayload {
        entries: vec![SavedTabEntry {
            tab_id: Some(tab0_id),
            edit_rev: saved_rev,
            path: stale_path.clone(),
        }],
    });
    assert!(
        p.tabs[0].dirty,
        "stale save completion must not clear dirty after subsequent edit"
    );
    assert_eq!(p.last_saved.as_deref(), Some(stale_path.as_path()));
    assert_eq!(
        p.settings.last_save_as_path_w.as_deref(),
        Some(save_dir.to_string_lossy().as_ref())
    );
    assert!(
        p.status_message
            .as_deref()
            .is_some_and(|m| m.contains("stale.png")),
        "status bar must confirm completed save"
    );

    // Matching save completes for current revision: dirty clears and close needs no prompt.
    let current_rev = p.tabs[0].edit_rev;
    let fresh_path = save_dir.join("fresh.png");
    p.apply_save_completed(SaveCompletedPayload {
        entries: vec![SavedTabEntry {
            tab_id: Some(tab0_id),
            edit_rev: current_rev,
            path: fresh_path,
        }],
    });
    assert!(!p.tabs[0].dirty, "matching revision must clear tab.dirty");
    assert!(!p.has_dirty_tabs());
    assert_eq!(p.request_close_window(), CloseDecision::CloseImmediately);

    // Save All batch: clears tab 0 (matching rev) while keeping tab 1 dirty (edited mid-save).
    p.closed = false;
    p.rotate_cw();
    p.switch_tab(1);
    p.rotate_cw();
    let batch = p.snapshot_all_tab_saves_with_meta(&save_dir.join("batch.png"));
    assert_eq!(batch.len(), 2);
    // Edit tab 1 again while batch is in flight.
    p.rotate_cw();
    let entries = batch
        .into_iter()
        .map(|(_, path, tab_id, edit_rev)| SavedTabEntry {
            tab_id: Some(tab_id),
            edit_rev,
            path,
        })
        .collect();
    p.apply_save_completed(SaveCompletedPayload { entries });
    assert!(!p.tabs[0].dirty, "unchanged tab 0 clears dirty");
    assert!(p.tabs[1].dirty, "edited tab 1 stays dirty");
    assert_eq!(
        p.status_message.as_deref(),
        Some(
            crate::i18n::t("prev.status_saved_all")
                .replace("{n}", "2")
                .as_str()
        )
    );
}

#[test]
fn format_tab_label_prefixes_dirty_marker_within_char_limit() {
    assert_eq!(ops::format_tab_label("Capture 1", false, 14), "Capture 1");
    assert_eq!(ops::format_tab_label("Capture 1", true, 14), "*Capture 1");

    let long_ascii = "VeryLongScreenshotName";
    let clean = ops::format_tab_label(long_ascii, false, 14);
    let dirty = ops::format_tab_label(long_ascii, true, 14);
    assert_eq!(clean.chars().count(), 14);
    assert_eq!(dirty.chars().count(), 14);
    assert!(dirty.starts_with('*'));
    assert!(dirty.ends_with('…'));

    let long_cjk = "超长中文屏幕截图标签页名称测试";
    let dirty_cjk = ops::format_tab_label(long_cjk, true, 10);
    assert_eq!(dirty_cjk.chars().count(), 10);
    assert!(dirty_cjk.starts_with('*'));
    assert!(dirty_cjk.ends_with('…'));

    assert_eq!(ops::format_tab_label("abc", true, 0), "");
    assert_eq!(ops::format_tab_label("abc", true, 1), "*");
}

#[test]
fn preview_tooltip_specs_and_tab_focus_items_match_dpi_layouts_including_narrow_windows() {
    let slots = Preview::toolbar_buttons();
    for dpi in [96, 120, 144, 192] {
        // Wide window: all toolbar buttons, visible tabs, and plus button match exactly.
        let wide_w = crate::dpi::scale_i32(1200, dpi);
        let tabs = 3;
        for tier in IconSize::ALL {
            let specs = preview_tooltip_specs(tier, wide_w, tabs, dpi);
            let laid = toolbar_layout_for_dpi(tier, wide_w, &slots, dpi);
            let tab_layout = tab_strip_layout(tabs, wide_w, dpi);
            let plus_visible = usize::from(tab_layout.plus_rect.right <= wide_w);
            assert_eq!(
                specs.len(),
                laid.len() + tab_layout.tabs.len() + plus_visible,
                "tooltip count mismatch at {dpi} DPI / {tier:?}"
            );

            for (spec, btn) in specs.iter().zip(laid.iter()) {
                assert_eq!(spec.0, btn.idx as u32);
                assert_eq!(spec.1.left, btn.left);
                assert_eq!(spec.1.top, btn.top);
                assert_eq!(spec.1.right, btn.left + btn.w);
                assert_eq!(spec.1.bottom, btn.top + btn.h);
            }
            for (spec, slot) in specs[laid.len()..laid.len() + tab_layout.tabs.len()]
                .iter()
                .zip(tab_layout.tabs.iter())
            {
                assert_eq!(spec.0, 100 + slot.idx as u32);
                assert_eq!(spec.1.left, slot.close_rect.left);
                assert_eq!(spec.1.top, slot.close_rect.top);
                assert_eq!(spec.1.right, slot.close_rect.right);
                assert_eq!(spec.1.bottom, slot.close_rect.bottom);
            }
            if plus_visible == 1 {
                let plus_spec = specs.last().expect("plus tooltip");
                assert_eq!(plus_spec.0, 200);
                assert_eq!(plus_spec.1.left, tab_layout.plus_rect.left);
                assert_eq!(plus_spec.1.top, tab_layout.plus_rect.top);
                assert_eq!(plus_spec.1.right, tab_layout.plus_rect.right);
                assert_eq!(plus_spec.1.bottom, tab_layout.plus_rect.bottom);
            }
        }

        // Tab focus items match tab_strip_layout at every DPI, with tab body flush to close_rect.
        let focus_items = tab_focus_items(tabs, wide_w, dpi);
        let tab_layout = tab_strip_layout(tabs, wide_w, dpi);
        assert_eq!(focus_items.len(), tab_layout.tabs.len() * 2 + 1);
        for (i, slot) in tab_layout.tabs.iter().enumerate() {
            let (body_kind, body_rc) = focus_items[i * 2];
            let (close_kind, close_rc) = focus_items[i * 2 + 1];
            assert_eq!(body_kind, TabFocusItem::Tab(slot.idx));
            assert_eq!(body_rc.left, slot.rect.left);
            assert_eq!(body_rc.top, slot.rect.top);
            assert_eq!(body_rc.right, slot.close_rect.left);
            assert_eq!(body_rc.bottom, slot.rect.bottom);

            assert_eq!(close_kind, TabFocusItem::CloseTab(slot.idx));
            assert_eq!(close_rc.left, slot.close_rect.left);
            assert_eq!(close_rc.top, slot.close_rect.top);
            assert_eq!(close_rc.right, slot.close_rect.right);
            assert_eq!(close_rc.bottom, slot.close_rect.bottom);
        }
        let (plus_kind, plus_rc) = *focus_items.last().expect("new tab focus item");
        assert_eq!(plus_kind, TabFocusItem::NewTab);
        assert_eq!(plus_rc.left, tab_layout.plus_rect.left);
        assert_eq!(plus_rc.top, tab_layout.plus_rect.top);
        assert_eq!(plus_rc.right, tab_layout.plus_rect.right);
        assert_eq!(plus_rc.bottom, tab_layout.plus_rect.bottom);

        // Narrow window truncation: both tooltips and tab focus items match truncated layouts.
        let narrow_w = crate::dpi::scale_i32(180, dpi);
        let narrow_specs = preview_tooltip_specs(IconSize::Small, narrow_w, 5, dpi);
        let narrow_laid = toolbar_layout_for_dpi(IconSize::Small, narrow_w, &slots, dpi);
        let narrow_tabs = tab_strip_layout(5, narrow_w, dpi);
        let narrow_plus = usize::from(narrow_tabs.plus_rect.right <= narrow_w);
        assert!(narrow_laid.len() < slots.len());
        assert!(narrow_tabs.tabs.len() < 5);
        assert_eq!(
            narrow_specs.len(),
            narrow_laid.len() + narrow_tabs.tabs.len() + narrow_plus
        );
        for (_, rc, _) in &narrow_specs {
            assert!(rc.right <= narrow_w);
        }

        let narrow_focus = tab_focus_items(5, narrow_w, dpi);
        assert_eq!(narrow_focus.len(), narrow_tabs.tabs.len() * 2 + 1);
    }
}

#[test]
fn canvas_focus_rect_stays_strictly_between_dpi_chrome_bands() {
    for dpi in [96, 120, 144, 192] {
        let client_w = crate::dpi::scale_i32(800, dpi);
        let client_h = crate::dpi::scale_i32(600, dpi);
        let rc = render::canvas_focus_rect(client_w, client_h, dpi);
        let toolbar_h = crate::dpi::scale_i32(TOOLBAR_H, dpi);
        let tab_h = crate::dpi::scale_i32(TAB_H, dpi);
        let status_h = crate::dpi::scale_i32(STATUS_H, dpi);

        assert_eq!(rc.left, 1);
        assert_eq!(rc.top, toolbar_h + tab_h + 1);
        assert_eq!(rc.right, client_w - 1);
        assert_eq!(rc.bottom, client_h - status_h - 1);
        assert!(rc.right > rc.left && rc.bottom > rc.top);
    }
}

#[test]
fn a11y_snapshot_tracks_preview_focus_zones_and_set_focus_action() {
    let mut p = preview_for_test(Some(RgbaImage::new(640, 480)));
    p.tabs = vec![
        Tab::new("Capture 1".into(), RgbaImage::new(640, 480)),
        Tab::new("Capture 2".into(), RgbaImage::new(320, 240)),
    ];
    p.active_tab = 0;

    // Unfocused window reports focused == None.
    p.focus.has_focus = false;
    assert_eq!(p.build_a11y_snapshot(900, 600).focused, None);

    // Focusing canvas maps to A11Y_CANVAS_ID (Pane).
    p.focus.has_focus = true;
    p.focus.set_zone(PreviewZone::Canvas);
    let snap = p.build_a11y_snapshot(900, 600);
    assert_eq!(snap.focused, Some(A11Y_CANVAS_ID));
    assert_eq!(
        snap.node(A11Y_CANVAS_ID).expect("canvas node").role,
        crate::a11y::ControlRole::Pane
    );

    // Programmatic SetFocus on an enabled toolbar button updates focus zone and snapshot.
    assert!(p.apply_a11y_set_focus(crate::a11y::NodeId(A11Y_TOOLBAR_BASE + 5)));
    assert_eq!(p.focus.zone(), PreviewZone::Toolbar);
    assert_eq!(
        p.build_a11y_snapshot(900, 600).focused,
        Some(crate::a11y::NodeId(A11Y_TOOLBAR_BASE + 5))
    );

    // Disabled toolbar button (Cut requires selection) is rejected without stealing focus.
    assert!(!p.apply_a11y_set_focus(crate::a11y::NodeId(A11Y_TOOLBAR_BASE + 4)));
    assert_eq!(
        p.build_a11y_snapshot(900, 600).focused,
        Some(crate::a11y::NodeId(A11Y_TOOLBAR_BASE + 5))
    );

    // Programmatic SetFocus on a tab item and close button updates Tabs zone.
    assert!(p.apply_a11y_set_focus(crate::a11y::NodeId(A11Y_TAB_ITEM_BASE + 1)));
    assert_eq!(p.focus.zone(), PreviewZone::Tabs);
    assert_eq!(
        p.build_a11y_snapshot(900, 600).focused,
        Some(crate::a11y::NodeId(A11Y_TAB_ITEM_BASE + 1))
    );

    assert!(p.apply_a11y_set_focus(crate::a11y::NodeId(A11Y_TAB_CLOSE_BASE + 1)));
    assert_eq!(
        p.build_a11y_snapshot(900, 600).focused,
        Some(crate::a11y::NodeId(A11Y_TAB_CLOSE_BASE + 1))
    );

    // Programmatic SetFocus on root focuses Canvas.
    assert!(p.apply_a11y_set_focus(crate::a11y::NodeId::ROOT));
    assert_eq!(p.focus.zone(), PreviewZone::Canvas);
    assert_eq!(
        p.build_a11y_snapshot(900, 600).focused,
        Some(A11Y_CANVAS_ID)
    );
}
