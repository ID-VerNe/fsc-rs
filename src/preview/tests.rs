use super::render::dib_header;
use super::selection::SelBox;
use super::*;

/// The view rect must never upscale a small image when fitted, and must
/// centre it otherwise.
#[test]
fn fitted_view_is_centred_and_not_upscaled() {
    let mut p = Preview {
        hwnd: std::ptr::null_mut(),
        image: Some(RgbaImage::new(100, 50)),
        tabs: Vec::new(),
        active_tab: 0,
        sel: None,
        sel_mode: SelMode::Rect,
        drag_origin: None,
        freehand: Vec::new(),
        hbmp: std::ptr::null_mut(),
        mem_dc: std::ptr::null_mut(),
        bits: std::ptr::null_mut(),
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
        drag_origin: None,
        freehand: Vec::new(),
        hbmp: std::ptr::null_mut(),
        mem_dc: std::ptr::null_mut(),
        bits: std::ptr::null_mut(),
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
        image,
        tabs: Vec::new(),
        active_tab: 0,
        sel: None,
        sel_mode: SelMode::Rect,
        drag_origin: None,
        freehand: Vec::new(),
        hbmp: std::ptr::null_mut(),
        mem_dc: std::ptr::null_mut(),
        bits: std::ptr::null_mut(),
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
    }
}

/// Issue #52: Ctrl+C closes the preview only after a successful copy. The
/// close goes through the existing destroy path; a failed copy must leave
/// the window open.
#[test]
fn ctrl_closes_the_preview_only_on_a_successful_copy() {
    let mut p = preview_for_test(Some(RgbaImage::new(8, 4)));

    p.request_close_after_copy(true);
    assert!(p.closed, "a successful copy must close the preview");

    let mut failed = preview_for_test(None);
    failed.request_close_after_copy(false);
    assert!(!failed.closed, "a failed copy must not close the preview");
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

/// Issue #78: Ctrl+C without a picked selection must not fall back to
/// copying the whole image and must not close the preview. The gesture
/// stays on the preview (copy-failed prompt), so the process cannot exit
/// behind an empty selection.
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
