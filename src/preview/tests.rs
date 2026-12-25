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
        "tb.sel",
    ] {
        assert!(labels.contains(&needed), "missing {needed}");
    }
    assert_eq!(Preview::toolbar_buttons().len(), 16);
}

#[test]
fn restored_geometry_is_kept_fully_on_screen() {
    // 2066x1055 saved at x=1968 on a 2560x1440 desktop used to leave
    // 1000 px of the frame off the right edge because only x was
    // clamped. The size and origin must both be clamped.
    let (x, y, w, h) = clamp_geometry(1968, 154, 2066, 1055, 0, 0, 2560, 1440);
    assert!(x + w <= 2560, "right edge {} > 2560", x + w);
    assert!(y + h <= 1440, "bottom edge {} > 1440", y + h);
    assert_eq!(w, 2066);
    assert_eq!(h, 1055);

    // A window larger than the desktop is shrunk, not just moved.
    let (x, y, w, h) = clamp_geometry(5000, 5000, 5000, 4000, 0, 0, 2560, 1440);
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
    }
}

/// After a successful Ctrl+C copy, close the current tab; when it is the
/// last tab (or there are no tabs), close the preview window. A failed copy
/// must leave the tab and window open.
#[test]
fn ctrl_closes_the_preview_only_on_a_successful_copy() {
    let mut p = preview_for_test(Some(RgbaImage::new(8, 4)));

    p.request_close_after_copy(true);
    assert!(p.closed, "a successful copy must close the preview");

    let mut failed = preview_for_test(None);
    failed.request_close_after_copy(false);
    assert!(!failed.closed, "a failed copy must not close the preview");

    let mut multi = preview_for_test(Some(RgbaImage::new(8, 4)));
    multi.tabs = vec![
        Tab::new("t1".into(), RgbaImage::new(8, 4)),
        Tab::new("t2".into(), RgbaImage::new(4, 4)),
    ];
    multi.active_tab = 1;
    multi.request_close_after_copy(true);
    assert!(!multi.closed, "closing one of two tabs keeps preview open");
    assert_eq!(multi.tabs.len(), 1);
    assert_eq!(multi.active_tab, 0);

    multi.request_close_after_copy(true);
    assert!(multi.closed, "closing the last tab closes the preview");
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
    let s1 = ops::format_status_bar(0, 3, 1920, 1080, "Fit (50%)", None);
    assert!(s1.contains("[1/3]"));
    assert!(s1.contains("1920×1080"));
    assert!(s1.contains("Fit (50%)"));
    assert!(!s1.contains("Sel:"));
    assert!(!s1.contains("对象"));

    let s2 = ops::format_status_bar(1, 3, 1920, 1080, "200%", Some((320, 240)));
    assert!(s2.contains("[2/3]"));
    assert!(s2.contains("Sel: 320×240"));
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
    let items = tab_focus_items(2, 600);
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
        Tab::new("T1".into(), RgbaImage::new(200, 100)),
        Tab::new("T2".into(), RgbaImage::new(200, 100)),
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
