use super::dispatch::{
    explorer_exe_path, explorer_path_from_windows_dir, plan_capture_outcome, resolve_explorer_path,
    resolve_explorer_path_from, windows_directory_with,
};
use super::hotkeys::{
    mode_for_slot, mode_label, reload_hotkeys, slot_statuses_from_slots, vk_label,
    MODE_ACTIVE_WINDOW, MODE_CROSSHAIR, MODE_FIXED_REGION, MODE_FOCUS, MODE_FREEHAND,
    MODE_FULL_SCREEN, MODE_MAGNIFIER, MODE_PASTE_CLIPBOARD, MODE_PICKER, MODE_REPEAT, MODE_RULER,
    MODE_SETTINGS,
};
use super::menu::{delay_menu_index, delay_secs_from_menu_index, CaptureDest};
use super::output::{
    auto_save_extension, auto_save_image, debug_dump_path, decide_direct_draw_route,
    expand_filename_template, find_next_available_path, is_debug_dump_enabled,
    resolve_auto_save_target, resolve_capture_route, sanitize_filename_stem, save_rgba_to_path,
    spawn_background_save, DirectDrawRoute, LocalDateTime, ResolvedCaptureRoute,
};
use super::tray::{
    decode_tray_event, render_tray_bgra, tray_icon_for, tray_tooltip_text, TrayAction,
    TrayIconSink, TrayLifecycle,
};
use super::*;
use crate::winvis::{Action, Role, WinEvent};

fn slot(id: i32, mods: u32, vk: u32, mode: i32, registered: bool, last_error: u32) -> Slot {
    Slot {
        id,
        mods,
        vk,
        mode,
        registered,
        last_error,
    }
}

/// Test sink: records every tier it was asked to apply, so the
/// tier-change path can be asserted without a real notification icon
/// (issue #22 验收③).
struct RecordingSink {
    calls: std::sync::Mutex<Vec<IconSize>>,
}

impl TrayIconSink for RecordingSink {
    fn set_tier(&self, tier: IconSize) {
        self.calls.lock().expect("recording sink lock").push(tier);
    }
}

#[test]
fn icon_size_change_refreshes_panel_slot_and_tray_sink() {
    let sink = RecordingSink {
        calls: std::sync::Mutex::new(Vec::new()),
    };
    apply_icon_size_change(std::ptr::null_mut(), &None, &sink, IconSize::XL);
    let calls = sink.calls.lock().expect("recording sink lock").clone();
    assert_eq!(calls, vec![IconSize::XL]);
    assert_eq!(crate::main_panel::active_tier(), IconSize::XL);
}

#[test]
fn tray_icon_for_maps_each_tier_to_its_logical_edge() {
    let sizes: Vec<i32> = IconSize::ALL
        .iter()
        .map(|t| tray_icon_for(*t).size)
        .collect();
    assert_eq!(sizes, [16, 20, 24, 32]);
    for w in sizes.windows(2) {
        assert!(
            w[0] < w[1],
            "tray icon edge must grow across tiers: {sizes:?}"
        );
    }
    for tier in IconSize::ALL {
        let spec = tray_icon_for(tier);
        assert_eq!(spec.size, tier.pixels());
        let bgra = render_tray_bgra(spec.size);
        assert_eq!(bgra.len(), (spec.size * spec.size * 4) as usize);
        assert!(bgra.as_chunks::<4>().0.iter().any(|px| px[3] == 0xFF));
    }
}

#[test]
fn tray_tooltip_uses_localized_app_title_not_skeleton() {
    let tip = tray_tooltip_text();
    assert_eq!(tip, crate::i18n::t("app.title"));
    assert!(
        !tip.contains("skeleton"),
        "placeholder tooltip leaked: {tip}"
    );
}

#[test]
fn tray_v4_event_decoding_handles_keyboard_and_pointer_events() {
    use super::tray::NIN_KEYSELECT;
    use windows_sys::Win32::UI::Shell::NIN_SELECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        WM_CONTEXTMENU, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_RBUTTONUP,
    };

    // High word of lParam carries the tray icon ID under NOTIFYICON_VERSION_4.
    let pack_lp = |ev: u32| ((1usize << 16) | (ev as usize)) as isize;
    let pack_wp = |x: i16, y: i16| ((y as u16 as usize) << 16) | (x as u16 as usize);

    assert_eq!(
        decode_tray_event(0, pack_lp(NIN_KEYSELECT), true),
        Some(TrayAction::Activate)
    );
    assert_eq!(
        decode_tray_event(0, pack_lp(NIN_SELECT), true),
        Some(TrayAction::Activate)
    );
    assert_eq!(
        decode_tray_event(0, pack_lp(WM_LBUTTONUP), true),
        Some(TrayAction::Activate)
    );
    assert_eq!(
        decode_tray_event(0, pack_lp(WM_LBUTTONDBLCLK), true),
        Some(TrayAction::Activate)
    );
    assert_eq!(
        decode_tray_event(pack_wp(1200, 1020), pack_lp(WM_CONTEXTMENU), true),
        Some(TrayAction::ContextMenu {
            anchor: Some((1200, 1020))
        })
    );
    // Keyboard WM_CONTEXTMENU with zeroed wParam yields anchor: None so caller uses Shell_NotifyIconGetRect.
    assert_eq!(
        decode_tray_event(0, pack_lp(WM_CONTEXTMENU), true),
        Some(TrayAction::ContextMenu { anchor: None })
    );
    // In v4 mode WM_RBUTTONUP is ignored because Windows follows it with WM_CONTEXTMENU.
    assert_eq!(decode_tray_event(0, pack_lp(WM_RBUTTONUP), true), None);
    // In legacy fallback mode WM_RBUTTONUP opens the context menu.
    assert_eq!(
        decode_tray_event(0, WM_RBUTTONUP as isize, false),
        Some(TrayAction::ContextMenu { anchor: None })
    );
    // Clicking an update-ready tray balloon decodes to TrayAction::BalloonClick.
    assert_eq!(
        decode_tray_event(
            0,
            pack_lp(windows_sys::Win32::UI::Shell::NIN_BALLOONUSERCLICK),
            true
        ),
        Some(TrayAction::BalloonClick)
    );
    assert_eq!(
        decode_tray_event(
            0,
            windows_sys::Win32::UI::Shell::NIN_BALLOONUSERCLICK as isize,
            false
        ),
        Some(TrayAction::BalloonClick)
    );
}

#[test]
fn tray_menu_entries_show_dynamic_update_labels_for_checking_downloading_and_ready() {
    use super::menu::{tray_menu_entries_with_update, MenuEntry};
    use crate::updater::{UpdateInfo, UpdateState};

    let settings = ProgramSettings::default();
    let find_item = |entries: &[MenuEntry], target_id: usize| -> Option<String> {
        entries.iter().find_map(|entry| match entry {
            MenuEntry::Item { id, label, .. } if *id == target_id => Some(label.clone()),
            _ => None,
        })
    };

    // Idle shows static Check for Updates and no Install Update item.
    let idle = tray_menu_entries_with_update(&settings, &UpdateState::Idle);
    assert_eq!(
        find_item(&idle, TRAY_CHECK_UPDATE).as_deref(),
        Some(crate::i18n::t("tray.check_update"))
    );
    assert_eq!(find_item(&idle, TRAY_INSTALL_UPDATE), None);

    // Checking shows dynamic checking label.
    let checking = tray_menu_entries_with_update(&settings, &UpdateState::Checking);
    assert_eq!(
        find_item(&checking, TRAY_CHECK_UPDATE).as_deref(),
        Some(crate::i18n::t("tray.checking_update"))
    );

    let info = UpdateInfo {
        version: "2026.1226.120000".into(),
        html_url: "https://github.com/ID-VerNe/fsc-rs/releases/tag/v2026.1226.120000".into(),
        download_url: Some(
            "https://github.com/ID-VerNe/fsc-rs/releases/download/v1/setup.exe".into(),
        ),
        asset_name: Some("setup.exe".into()),
        asset_size: Some(4 * 1024 * 1024),
        sha256: None,
        notes: "Release notes".into(),
    };

    // Downloading with known total shows percentage.
    let dl_pct = tray_menu_entries_with_update(
        &settings,
        &UpdateState::Downloading {
            info: info.clone(),
            downloaded: 2 * 1024 * 1024,
            total: Some(4 * 1024 * 1024),
            speed_bps: 512 * 1024,
        },
    );
    let pct_label = find_item(&dl_pct, TRAY_CHECK_UPDATE).expect("check item");
    assert!(pct_label.contains("50%"), "label: {pct_label}");

    // Downloading with unknown total shows downloaded bytes.
    let dl_bytes = tray_menu_entries_with_update(
        &settings,
        &UpdateState::Downloading {
            info: info.clone(),
            downloaded: 1024 * 1024,
            total: None,
            speed_bps: 0,
        },
    );
    let bytes_label = find_item(&dl_bytes, TRAY_CHECK_UPDATE).expect("check item");
    assert!(bytes_label.contains("1.0 MB"), "label: {bytes_label}");

    // Ready adds the Install Update v{version} item.
    let ready = tray_menu_entries_with_update(
        &settings,
        &UpdateState::Ready {
            info,
            installer: PathBuf::from("setup.exe"),
        },
    );
    let install_label = find_item(&ready, TRAY_INSTALL_UPDATE).expect("install item");
    assert!(
        install_label.contains("2026.1226.120000"),
        "label: {install_label}"
    );
}

#[test]
fn slot_mode_mapping_matches_spec_04() {
    assert_eq!(mode_for_slot(1), MODE_ACTIVE_WINDOW);
    assert_eq!(mode_for_slot(2), MODE_WINDOW_OBJECT);
    assert_eq!(mode_for_slot(3), MODE_RECTANGLE);
    assert_eq!(mode_for_slot(4), MODE_FREEHAND);
    assert_eq!(mode_for_slot(5), MODE_FULL_SCREEN);
    assert_eq!(mode_for_slot(6), MODE_SCROLLING);
    assert_eq!(mode_for_slot(7), MODE_MAGNIFIER);
    assert_eq!(mode_for_slot(8), MODE_PICKER);
    assert_eq!(mode_for_slot(9), MODE_RULER);
    assert_eq!(mode_for_slot(10), MODE_FIXED_REGION);
    assert_eq!(mode_for_slot(11), MODE_REPEAT);
    assert_eq!(mode_for_slot(12), MODE_PASTE_CLIPBOARD);
    assert_eq!(mode_for_slot(13), MODE_CROSSHAIR);
    assert_eq!(mode_for_slot(14), MODE_SETTINGS);
    assert_eq!(mode_for_slot(15), MODE_FOCUS);
    assert_eq!(mode_for_slot(0), 0);
    assert_eq!(mode_for_slot(16), 0);
}

#[test]
fn vk_label_maps_printscreen_and_comma_correctly() {
    // VK_SNAPSHOT is 0x2C (PrintScreen); VK_OEM_COMMA is 0xBC.
    assert_eq!(vk_label(0x2C), "PrintScreen");
    assert_eq!(vk_label(0xBC), crate::i18n::t("combo.vk_comma"));
    assert_eq!(
        combo_label(0, 0x2C),
        format!("{}+PrintScreen", crate::i18n::t("combo.no_modifiers"))
    );
}

#[test]
fn capture_dest_setting_and_menu_round_trip() {
    let cases = [
        (0i8, CaptureDest::Editor, 0usize),
        (9i8, CaptureDest::Draw, 1usize),
        (1i8, CaptureDest::Clipboard, 2usize),
        (2i8, CaptureDest::File, 3usize),
        (3i8, CaptureDest::AutoSave, 4usize),
        (4i8, CaptureDest::Printer, 5usize),
        (10i8, CaptureDest::PinToScreen, 6usize),
    ];
    for (setting, expected, menu_idx) in cases {
        let decoded = CaptureDest::from_setting(Some(setting));
        assert_eq!(decoded, expected);
        assert_eq!(decoded.as_setting(), setting);
        assert_eq!(decoded.menu_index(), menu_idx);
        assert_eq!(CaptureDest::from_menu_index(menu_idx), Some(expected));
    }
    assert_eq!(CaptureDest::from_setting(None), CaptureDest::Editor);
    assert_eq!(CaptureDest::from_setting(Some(99)), CaptureDest::Editor);
    for greyed in 7..12 {
        assert_eq!(CaptureDest::from_menu_index(greyed), None);
    }
}

#[test]
fn capture_output_override_pin_to_screen_takes_precedence_over_destination() {
    use crate::capture::overlay::CaptureOutputOverride;

    assert_eq!(
        resolve_capture_route(CaptureOutputOverride::PinToScreen, CaptureDest::Editor),
        ResolvedCaptureRoute::OverridePinToScreen
    );
    assert_eq!(
        resolve_capture_route(CaptureOutputOverride::PinToScreen, CaptureDest::Clipboard),
        ResolvedCaptureRoute::OverridePinToScreen
    );
    assert_eq!(
        resolve_capture_route(CaptureOutputOverride::Default, CaptureDest::PinToScreen),
        ResolvedCaptureRoute::Destination(CaptureDest::PinToScreen)
    );
}

#[test]
fn delay_menu_mapping_avoids_off_by_one() {
    assert_eq!(delay_menu_index(0), 0);
    assert_eq!(delay_secs_from_menu_index(0), Some(0));
    // Index 1 is the separator row and must not resolve to a delay.
    assert_eq!(delay_secs_from_menu_index(1), None);
    for secs in 1..=9 {
        let idx = delay_menu_index(secs);
        assert_eq!(idx, (secs + 1) as usize);
        assert_eq!(delay_secs_from_menu_index(idx), Some(secs));
    }
}

#[test]
fn expand_filename_template_expands_tokens_and_serial() {
    let dt = LocalDateTime {
        year: 2026,
        month: 4,
        day: 9,
        hour: 7,
        minute: 5,
        second: 3,
    };
    assert_eq!(
        expand_filename_template("$Y-$M-$D_#####", dt, 42),
        "2026-04-09_00042"
    );
    assert_eq!(
        expand_filename_template("cap_$y$M$D_$H$N$S_###", dt, 7),
        "cap_260409_070503_007"
    );
    // Empty template uses default.
    assert_eq!(expand_filename_template("   ", dt, 1), "2026-04-09_00001");
    // Illegal Windows filename characters are sanitized.
    assert_eq!(
        expand_filename_template("shot:$H:$N?$S*#", dt, 3),
        "shot_07_05_03_3"
    );
}

#[test]
fn auto_save_extension_maps_format_settings() {
    let mut s = ProgramSettings::default();
    assert_eq!(auto_save_extension(&s), "png");
    s.auto_output_format = Some(0);
    assert_eq!(auto_save_extension(&s), "bmp");
    s.auto_output_format = Some(2);
    assert_eq!(auto_save_extension(&s), "jpg");
    s.auto_output_format = Some(4);
    assert_eq!(auto_save_extension(&s), "png");
    s.auto_output_format = None;
    s.new_image_save_format = Some(".JPEG".into());
    assert_eq!(auto_save_extension(&s), "jpg");
}

#[test]
fn readiness_marker_matches_the_e2e_stderr_regex() {
    // Issue #9 NIT-4: every e2e startup loop greps `skeleton running` out
    // of the stderr log. The marker string must keep that substring and
    // report the slot count; the call site logs it via `eprintln!`.
    let marker = readiness_marker(3);
    assert!(marker.contains("skeleton running"), "marker: {marker}");
    assert!(marker.contains("3"), "marker: {marker}");
    assert_eq!(marker, "skeleton running, 3 hotkey slot(s):");
}

#[test]
fn combo_labels_match_issue_combos() {
    // fsc.db decoded values: slot 2 ctrl=5 code=65; slot 6 ctrl=7 code=65;
    // slot 3 ctrl=1 code=65. Modifier/VK proper nouns are ASCII; only the
    // two fallback placeholders resolve through i18n (#31).
    assert_eq!(combo_label(5, 65), "Alt+Shift+A");
    assert_eq!(combo_label(7, 65), "Ctrl+Alt+Shift+A");
    assert_eq!(combo_label(1, 65), "Alt+A");
    assert_eq!(
        combo_label(0, 0),
        format!(
            "{}+{}",
            crate::i18n::t("combo.no_modifiers"),
            crate::i18n::t("combo.vk_unassigned")
        )
    );
}

#[test]
fn conflict_report_lists_combo_mode_and_suggestion() {
    let failed = vec![
        slot(2, 5, 65, MODE_WINDOW_OBJECT, false, 1409),
        slot(6, 7, 65, MODE_SCROLLING, false, 0),
    ];
    let report = build_conflict_report(&failed);
    // Combo letters are ASCII proper nouns; mode names and suggestions
    // resolve through i18n (#31). Assert against the resolved zh-CN
    // values (the test process defaults to ZhCn) instead of hardcoded
    // Chinese literals.
    assert!(report.contains("Alt+Shift+A"), "report: {report}");
    assert!(
        report.contains(crate::i18n::tr(
            crate::i18n::Lang::ZhCn,
            "mode.window_object"
        )),
        "report: {report}"
    );
    assert!(
        report.contains(crate::i18n::tr(
            crate::i18n::Lang::ZhCn,
            "hk.suggest.window_object"
        )),
        "report: {report}"
    );
    assert!(report.contains("Ctrl+Alt+Shift+A"), "report: {report}");
    assert!(
        report.contains(crate::i18n::tr(crate::i18n::Lang::ZhCn, "mode.scrolling")),
        "report: {report}"
    );
    assert!(
        report.contains(crate::i18n::tr(
            crate::i18n::Lang::ZhCn,
            "hk.suggest.scrolling"
        )),
        "report: {report}"
    );
    assert!(
        report.contains(
            &crate::i18n::tr(crate::i18n::Lang::ZhCn, "hk.conflict_error_code")
                .replace("{code}", "1409")
        ),
        "report: {report}"
    );
}

#[test]
fn mode_label_is_nonempty_for_known_modes() {
    for mode in [
        MODE_MAGNIFIER,
        MODE_WINDOW_OBJECT,
        MODE_RECTANGLE,
        MODE_SCROLLING,
        MODE_ACTIVE_WINDOW,
        MODE_FULL_SCREEN,
    ] {
        assert!(!mode_label(mode).is_empty());
    }
    // Fallback resolves through the i18n unknown-mode key, not a literal.
    assert_eq!(mode_label(999), crate::i18n::t("mode.unknown"));
}

#[test]
fn capture_failure_channel_records_then_clears() {
    // A fresh thread has no recorded failure; take returns None.
    assert!(crate::capture::take_capture_failure().is_none());
    crate::capture::note_capture_failure("overlay window failed");
    assert_eq!(
        crate::capture::take_capture_failure().as_deref(),
        Some("overlay window failed")
    );
    // take clears the value: the next capture starts clean.
    assert!(crate::capture::take_capture_failure().is_none());
}

/// Issue #21 项1: the active-window capture success path must advance the
/// visibility state to Previewing (`CaptureAccepted`); the failure /
/// no-foreground path must not produce that accepted transition.
#[test]
fn active_window_outcome_accepts_only_on_success() {
    let mut accepted = VisState::new();
    let _ = accepted.plan(WinEvent::CaptureStart);
    let accepted_actions = plan_capture_outcome(&mut accepted, true);
    assert!(
        has_action(&accepted_actions, Action::Show(Role::Preview)),
        "accepted path must show the preview: {accepted_actions:?}"
    );
    assert!(
        has_action(&accepted_actions, Action::Foreground(Role::Preview)),
        "accepted path must foreground the preview: {accepted_actions:?}"
    );

    let mut failed = VisState::new();
    let _ = failed.plan(WinEvent::CaptureStart);
    let failed_actions = plan_capture_outcome(&mut failed, false);
    assert!(
        !has_action(&failed_actions, Action::Foreground(Role::Preview)),
        "cancel path must not foreground the preview: {failed_actions:?}"
    );
    assert!(
        !has_action(&failed_actions, Action::Show(Role::Preview)),
        "cancel path must not show the preview: {failed_actions:?}"
    );
}

fn has_action(actions: &[Action], action: Action) -> bool {
    actions.contains(&action)
}

/// Symptom-level guard (issue #16): an overlay start failure must be
/// distinguishable from a user cancel. On the base build both returned
/// `None` with no reason; after the patch the failure records a reason
/// that `handle_capture_result` surfaces as an error message, while a
/// cancel still reads `None`.
#[test]
fn failure_is_distinguishable_from_cancel() {
    // No recorded reason => the dispatch layer treats this as cancel.
    assert!(crate::capture::take_capture_failure().is_none());
    // A startup failure records a concrete reason.
    crate::capture::note_capture_failure("create overlay window failed");
    let reason = crate::capture::take_capture_failure();
    assert_eq!(reason.as_deref(), Some("create overlay window failed"));
    // Consumed: a later cancel must not inherit the stale reason.
    assert!(crate::capture::take_capture_failure().is_none());
}

#[test]
fn tray_lifecycle_destroys_previous_icons_and_deletes_on_drop() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let destroyed: Rc<RefCell<Vec<usize>>> = Rc::new(RefCell::new(Vec::new()));
    let deleted: Rc<RefCell<usize>> = Rc::new(RefCell::new(0));

    {
        let d = Rc::clone(&destroyed);
        let r = Rc::clone(&deleted);
        let mut tray = TrayLifecycle::new(
            move |h| d.borrow_mut().push(h),
            move || *r.borrow_mut() += 1,
        );
        // Initial NIM_ADD succeeds with handle 1.
        tray.add(1, true);
        assert!(destroyed.borrow().is_empty());
        assert_eq!(*deleted.borrow(), 0);

        // NIM_MODIFY succeeds with handle 2 -> handle 1 must be destroyed.
        tray.update(2, true);
        assert_eq!(&*destroyed.borrow(), &[1]);

        // Failed NIM_MODIFY with handle 3 -> handle 3 is destroyed immediately,
        // handle 2 remains active.
        tray.update(3, false);
        assert_eq!(&*destroyed.borrow(), &[1, 3]);

        // Explicit teardown calls NIM_DELETE and destroys active handle 2 once.
        tray.teardown();
        assert_eq!(*deleted.borrow(), 1);
        assert_eq!(&*destroyed.borrow(), &[1, 3, 2]);
        // Drop after explicit teardown must be a no-op.
    }

    assert_eq!(*deleted.borrow(), 1);
    assert_eq!(&*destroyed.borrow(), &[1, 3, 2]);

    // Verify Drop triggers NIM_DELETE + DestroyIcon automatically without an
    // explicit teardown call (e.g., on early return or unwind).
    let destroyed2: Rc<RefCell<Vec<usize>>> = Rc::new(RefCell::new(Vec::new()));
    let deleted2: Rc<RefCell<usize>> = Rc::new(RefCell::new(0));
    {
        let d = Rc::clone(&destroyed2);
        let r = Rc::clone(&deleted2);
        let mut tray = TrayLifecycle::new(
            move |h| d.borrow_mut().push(h),
            move || *r.borrow_mut() += 1,
        );
        tray.add(10, true);
        tray.update(11, true);
    }
    assert_eq!(*deleted2.borrow(), 1);
    assert_eq!(&*destroyed2.borrow(), &[10, 11]);

    // Failed NIM_ADD destroys the candidate icon and never invokes NIM_DELETE.
    let destroyed3: Rc<RefCell<Vec<usize>>> = Rc::new(RefCell::new(Vec::new()));
    let deleted3: Rc<RefCell<usize>> = Rc::new(RefCell::new(0));
    {
        let d = Rc::clone(&destroyed3);
        let r = Rc::clone(&deleted3);
        let mut tray = TrayLifecycle::new(
            move |h| d.borrow_mut().push(h),
            move || *r.borrow_mut() += 1,
        );
        tray.add(99, false);
    }
    assert_eq!(*deleted3.borrow(), 0);
    assert_eq!(&*destroyed3.borrow(), &[99]);
}

#[test]
fn save_rgba_to_path_overwrites_atomically_and_preserves_target_on_failure() {
    let dir = std::env::temp_dir().join(format!(
        "fsc_rs_shell_atomic_save_test_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp test dir");
    let path = dir.join("capture.png");

    let img1 = crate::image::RgbaImage::from_raw(2, 2, [255, 0, 0, 255].repeat(4))
        .expect("valid 2x2 image 1");
    save_rgba_to_path(&img1, &path, 90).expect("initial save_rgba_to_path");
    let first_bytes = std::fs::read(&path).expect("read initial png");
    assert!(
        first_bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]),
        "output must be a valid PNG"
    );

    // Overwrite cleanly with a distinct image.
    let img2 = crate::image::RgbaImage::from_raw(3, 2, [0, 255, 0, 255].repeat(6))
        .expect("valid 3x2 image 2");
    save_rgba_to_path(&img2, &path, 90).expect("overwrite save_rgba_to_path");
    let second_bytes = std::fs::read(&path).expect("read overwritten png");
    assert_ne!(first_bytes, second_bytes);

    // Failure with a zero-sized image must preserve the existing file and leave
    // no temporary files behind.
    let empty_img = crate::image::RgbaImage::new(0, 0);
    assert!(save_rgba_to_path(&empty_img, &path, 90).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), second_bytes);

    // On Windows, hold an exclusive handle (share_mode = 0) so MoveFileExW
    // fails with ERROR_SHARING_VIOLATION; verify the existing file survives
    // untouched and no temp files remain.
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .expect("open exclusive lock on target");
        let img3 = crate::image::RgbaImage::from_raw(1, 1, vec![0, 0, 255, 255])
            .expect("valid 1x1 image 3");
        let err = save_rgba_to_path(&img3, &path, 90);
        assert!(
            err.is_err(),
            "replacing an exclusively locked file must fail"
        );
        drop(lock);
        assert_eq!(
            std::fs::read(&path).unwrap(),
            second_bytes,
            "existing file must remain untouched after failed atomic replace"
        );
    }

    // Attempting to replace a directory must also fail cleanly without leaving
    // temp files behind.
    let dir_target = dir.join("subdir.png");
    std::fs::create_dir_all(&dir_target).expect("create blocking subdir");
    assert!(save_rgba_to_path(&img2, &dir_target, 90).is_err());
    std::fs::remove_dir(&dir_target).expect("remove blocking subdir");

    let entries: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name())
        .collect();
    assert_eq!(
        entries.len(),
        1,
        "no leftover temp files expected: {entries:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sanitize_filename_strips_control_chars_traversal_trailing_dots_and_reserved_names() {
    let dt = LocalDateTime {
        year: 2026,
        month: 4,
        day: 9,
        hour: 7,
        minute: 5,
        second: 3,
    };

    // ASCII control characters (0x00..=0x1F and 0x7F) are stripped.
    assert_eq!(
        expand_filename_template("shot\x00_\x07\r\n\x1Fok\x7F_#", dt, 5),
        "shot_ok_5"
    );
    assert_eq!(
        sanitize_filename_stem("\x00\x01\x1F\x7F", "fallback"),
        "fallback"
    );

    // Path traversal segments and separators are neutralized.
    let trav1 = expand_filename_template("../../etc/passwd", dt, 1);
    assert!(!trav1.contains(".."), "must not contain ..: {trav1}");
    assert!(!trav1.contains('/'), "must not contain /: {trav1}");
    assert!(!trav1.contains('\\'), "must not contain \\: {trav1}");
    assert_eq!(trav1, "__etc_passwd");

    let trav2 = expand_filename_template("..\\..\\secret\\file", dt, 1);
    assert!(!trav2.contains(".."), "must not contain ..: {trav2}");
    assert!(!trav2.contains('\\'), "must not contain \\: {trav2}");
    assert_eq!(trav2, "__secret_file");

    assert_eq!(expand_filename_template("..", dt, 1), "2026-04-09_00001");
    assert_eq!(expand_filename_template("...", dt, 2), "2026-04-09_00002");
    assert_eq!(expand_filename_template(".", dt, 3), "2026-04-09_00003");

    // Trailing dots and spaces are trimmed.
    assert_eq!(expand_filename_template("capture...", dt, 1), "capture");
    assert_eq!(expand_filename_template("capture. . . ", dt, 1), "capture");
    assert_eq!(sanitize_filename_stem("name . .  ", "fallback"), "name");

    // Windows reserved device names (case-insensitive, with or without extension)
    // are neutralized by prefixing `_`.
    for reserved in [
        "CON",
        "con",
        "Prn",
        "AUX",
        "NUL",
        "nul.png",
        "com1.txt",
        "COM9",
        "lpt1",
        "LPT9",
        "LPT9.tar.gz",
        "CON .txt",
    ] {
        let sanitized = expand_filename_template(reserved, dt, 1);
        assert!(
            sanitized.starts_with('_'),
            "reserved name {reserved:?} must be neutralized: {sanitized:?}"
        );
    }

    // Non-reserved lookalikes are preserved.
    assert_eq!(expand_filename_template("CONSOLE", dt, 1), "CONSOLE");
    assert_eq!(expand_filename_template("COM10", dt, 1), "COM10");
    assert_eq!(expand_filename_template("LPT0", dt, 1), "LPT0");

    // Empty inputs fall back to a safe non-empty default stem.
    assert_eq!(expand_filename_template("", dt, 1), "2026-04-09_00001");
    assert_eq!(expand_filename_template("   ", dt, 1), "2026-04-09_00001");
    assert_eq!(
        expand_filename_template("\x00\x01\x1F\x7F", dt, 4),
        "2026-04-09_00004"
    );
    assert_eq!(sanitize_filename_stem("", ""), "capture");
}

#[test]
fn auto_save_image_increments_serial_past_127_with_single_probe() {
    let dir = std::env::temp_dir().join(format!(
        "fsc_rs_autosave_serial_test_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let mut settings = ProgramSettings {
        last_save_as_path_w: Some(dir.to_string_lossy().into_owned()),
        filename_template_w: Some("shot_#####".into()),
        auto_output_format: Some(4), // png
        auto_serial: Some(126),
        ..Default::default()
    };

    let img = crate::image::RgbaImage::from_raw(2, 2, [10, 20, 30, 255].repeat(4))
        .expect("valid 2x2 image");

    // 126 -> 127 -> 128 -> 129: must increment monotonically past 127 without wrapping.
    let p127 = auto_save_image(&img, &mut settings, None).expect("save 127");
    assert_eq!(settings.auto_serial, Some(127));
    assert_eq!(p127.file_name().unwrap(), "shot_00127.png");

    let p128 = auto_save_image(&img, &mut settings, None).expect("save 128");
    assert_eq!(settings.auto_serial, Some(128));
    assert_eq!(p128.file_name().unwrap(), "shot_00128.png");

    let p129 = auto_save_image(&img, &mut settings, None).expect("save 129");
    assert_eq!(settings.auto_serial, Some(129));
    assert_eq!(p129.file_name().unwrap(), "shot_00129.png");

    // With no external collision at 130, resolve_auto_save_target completes in 1 probe.
    let dt = LocalDateTime {
        year: 2026,
        month: 4,
        day: 9,
        hour: 7,
        minute: 5,
        second: 3,
    };
    let (target, chosen, probes) = resolve_auto_save_target(&dir, "shot_#####", "png", dt, 130);
    assert_eq!(chosen, 130);
    assert_eq!(probes, 1, "expected exactly 1 exists() probe");
    assert_eq!(target.file_name().unwrap(), "shot_00130.png");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn explorer_path_from_windows_dir_rejects_empty_relative_and_missing_paths() {
    assert_eq!(explorer_path_from_windows_dir(Path::new("")), None);
    assert_eq!(explorer_path_from_windows_dir(Path::new(".")), None);
    assert_eq!(explorer_path_from_windows_dir(Path::new("Windows")), None);
    assert_eq!(
        explorer_path_from_windows_dir(Path::new("..\\Windows")),
        None
    );
    assert_eq!(explorer_path_from_windows_dir(Path::new("\\Windows")), None);
    assert_eq!(explorer_path_from_windows_dir(Path::new("C:Windows")), None);

    let dir =
        std::env::temp_dir().join(format!("fsc_rs_explorer_path_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    // Absolute directory without explorer.exe must fail closed.
    assert_eq!(explorer_path_from_windows_dir(&dir), None);

    // A directory named explorer.exe is not a file and must be rejected.
    let fake_dir = dir.join("explorer.exe");
    std::fs::create_dir(&fake_dir).expect("create fake explorer.exe dir");
    assert_eq!(explorer_path_from_windows_dir(&dir), None);
    std::fs::remove_dir(&fake_dir).expect("remove fake explorer.exe dir");

    // A regular file named explorer.exe inside an absolute directory is accepted.
    let fake_exe = dir.join("explorer.exe");
    std::fs::write(&fake_exe, b"stub").expect("create stub explorer.exe");
    let resolved = explorer_path_from_windows_dir(&dir).expect("valid explorer path");
    assert!(
        resolved.is_absolute(),
        "path must be absolute: {resolved:?}"
    );
    assert_eq!(resolved, fake_exe);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn windows_directory_with_handles_zero_retry_and_failure() {
    // Returning 0 signals GetWindowsDirectoryW failure.
    assert_eq!(windows_directory_with(|_| 0), None);

    // Fits in the initial buffer on the first call.
    let mut calls = 0usize;
    let short = windows_directory_with(|buf| {
        calls += 1;
        let units: Vec<u16> = "C:\\Windows".encode_utf16().collect();
        buf[..units.len()].copy_from_slice(&units);
        units.len() as u32
    });
    assert_eq!(calls, 1);
    assert_eq!(short, Some(PathBuf::from("C:\\Windows")));

    // Requires a larger buffer than INITIAL_LEN (260): first call returns the
    // required length including NUL, second call fills the resized buffer.
    let long_path = format!("C:\\{}", "w".repeat(300));
    let long_units: Vec<u16> = long_path.encode_utf16().collect();
    let mut retry_calls = 0usize;
    let retried = windows_directory_with(|buf| {
        retry_calls += 1;
        let required = long_units.len() + 1;
        if buf.len() < required {
            required as u32
        } else {
            buf[..long_units.len()].copy_from_slice(&long_units);
            long_units.len() as u32
        }
    });
    assert_eq!(retry_calls, 2);
    assert_eq!(retried, Some(PathBuf::from(&long_path)));

    // Fails closed if the retry still fails or returns an oversized length.
    assert_eq!(windows_directory_with(|buf| (buf.len() + 10) as u32), None);
}

#[test]
#[cfg(windows)]
fn resolve_explorer_path_returns_absolute_existing_system_explorer() {
    let resolved = resolve_explorer_path().expect("system explorer.exe must resolve on Windows");
    assert!(
        resolved.is_absolute(),
        "resolved explorer path must be absolute: {resolved:?}"
    );
    assert!(
        resolved.is_file(),
        "resolved explorer path must exist as a file: {resolved:?}"
    );
    assert_eq!(
        resolved
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("explorer.exe")
    );
}

#[test]
fn resolve_explorer_path_prefers_windows_dir_and_falls_back_to_system_root() {
    let win_dir = Path::new(r"C:\Windows");
    assert_eq!(
        resolve_explorer_path_from(Some(win_dir), Some(r"D:\AltWindows")),
        Some(PathBuf::from(r"C:\Windows\explorer.exe"))
    );

    // Falls back to %SystemRoot% when GetWindowsDirectoryW result is absent or invalid.
    assert_eq!(
        resolve_explorer_path_from(None, Some(r"  C:\Windows  ")),
        Some(PathBuf::from(r"C:\Windows\explorer.exe"))
    );
    assert_eq!(
        resolve_explorer_path_from(Some(Path::new("relative\\dir")), Some(r"C:\Windows")),
        Some(PathBuf::from(r"C:\Windows\explorer.exe"))
    );
}

#[test]
fn resolve_explorer_path_rejects_relative_empty_traversal_unc_and_nul() {
    for bad in [
        "",
        "   ",
        "Windows",
        r".\Windows",
        r"\Windows",
        r"C:\Windows\..\evil",
        "C:\\Windows\0evil",
        r"\\attacker\share\Windows",
    ] {
        assert_eq!(
            resolve_explorer_path_from(Some(Path::new(bad)), Some(bad)),
            None,
            "untrusted windows root {bad:?} must be rejected"
        );
    }
}

#[cfg(windows)]
#[test]
fn explorer_exe_path_resolves_to_existing_system_binary() {
    let path = explorer_exe_path().expect("explorer.exe path must resolve on Windows");
    assert!(path.is_absolute(), "path must be absolute: {path:?}");
    assert_eq!(
        path.file_name().and_then(|n| n.to_str()),
        Some("explorer.exe")
    );
    assert!(path.is_file(), "resolved explorer.exe must exist: {path:?}");
}

#[test]
fn debug_dump_is_disabled_by_default_and_requires_explicit_opt_in() {
    // Default off: unset, empty, whitespace, or falsy values never dump even if FSC_RS_OUT is set.
    for val in [
        None,
        Some(""),
        Some("   "),
        Some("0"),
        Some("false"),
        Some("off"),
        Some("no"),
    ] {
        assert!(!is_debug_dump_enabled(val), "val={val:?} should be off");
        assert_eq!(
            debug_dump_path(val, Some(r"C:\tmp\custom.png")),
            None,
            "val={val:?} must not produce a dump path"
        );
    }

    // Explicit opt-in truthy values enable dumping.
    for val in ["1", "true", "TRUE", " yes ", "On"] {
        assert!(is_debug_dump_enabled(Some(val)), "val={val:?} should be on");
        let default_path = debug_dump_path(Some(val), None)
            .expect("enabled debug dump without FSC_RS_OUT should use temp dir");
        assert_eq!(
            default_path,
            std::env::temp_dir().join("fsc-rs-capture.png")
        );
        let custom = debug_dump_path(Some(val), Some("  /tmp/out.png  "))
            .expect("enabled debug dump with FSC_RS_OUT should use custom path");
        assert_eq!(custom, PathBuf::from("/tmp/out.png"));
        let blank_out = debug_dump_path(Some(val), Some("   "))
            .expect("blank FSC_RS_OUT should fall back to temp dir");
        assert_eq!(blank_out, std::env::temp_dir().join("fsc-rs-capture.png"));
    }
}

fn assert_clean_menu_tree(entries: &[super::menu::MenuEntry], path: &str) {
    use super::menu::MenuEntry;
    use windows_sys::Win32::UI::WindowsAndMessaging::MF_GRAYED;

    assert!(!entries.is_empty(), "menu {path} must not be empty");
    assert!(
        !matches!(entries.first(), Some(MenuEntry::Separator)),
        "menu {path} must not start with a separator"
    );
    assert!(
        !matches!(entries.last(), Some(MenuEntry::Separator)),
        "menu {path} must not end with a separator"
    );
    for pair in entries.windows(2) {
        assert!(
            !(matches!(pair[0], MenuEntry::Separator) && matches!(pair[1], MenuEntry::Separator)),
            "menu {path} must not contain adjacent separators"
        );
    }
    for entry in entries {
        match entry {
            MenuEntry::Item { flags, label, .. } => {
                assert_eq!(
                    flags & MF_GRAYED,
                    0,
                    "menu {path} item {label:?} must not have MF_GRAYED"
                );
            }
            MenuEntry::Separator => {}
            MenuEntry::Submenu { label, items } => {
                assert_clean_menu_tree(items, &format!("{path} > {label}"));
            }
        }
    }
}

fn collect_menu_labels(entries: &[super::menu::MenuEntry], out: &mut Vec<String>) {
    use super::menu::MenuEntry;

    for entry in entries {
        match entry {
            MenuEntry::Item { label, .. } => out.push(label.clone()),
            MenuEntry::Separator => {}
            MenuEntry::Submenu { label, items } => {
                out.push(label.clone());
                collect_menu_labels(items, out);
            }
        }
    }
}

#[test]
fn output_menu_lists_only_six_supported_destinations_without_grayed_items() {
    use super::menu::{output_menu_entries, MenuEntry, DESTINATIONS, TRAY_DEST_BASE};
    use windows_sys::Win32::UI::WindowsAndMessaging::{MF_CHECKED, MF_GRAYED};

    let settings = ProgramSettings {
        capture_destination: Some(CaptureDest::File.as_setting()),
        ..ProgramSettings::default()
    };

    for include_options in [false, true] {
        let entries = output_menu_entries(&settings, include_options);
        assert_clean_menu_tree(&entries, "output");

        let dest_items: Vec<(usize, u32, &str)> = entries
            .iter()
            .filter_map(|e| match e {
                MenuEntry::Item { flags, id, label }
                    if (TRAY_DEST_BASE..TRAY_DEST_BASE + 12).contains(id) =>
                {
                    Some((*id, *flags, label.as_str()))
                }
                _ => None,
            })
            .collect();

        assert_eq!(dest_items.len(), DESTINATIONS.len());
        for (i, (id, flags, label)) in dest_items.iter().enumerate() {
            assert_eq!(*id, TRAY_DEST_BASE + i);
            assert_eq!(*flags & MF_GRAYED, 0);
            assert_eq!(*label, crate::i18n::t(DESTINATIONS[i]));
            let expect_checked = i == CaptureDest::File.menu_index();
            assert_eq!((*flags & MF_CHECKED) != 0, expect_checked);
        }
    }
}

#[test]
fn tray_menu_omits_unimplemented_commands_and_empty_separators() {
    use super::menu::tray_menu_entries;

    let settings = ProgramSettings::default();
    let entries = tray_menu_entries(&settings);
    assert_clean_menu_tree(&entries, "tray");

    let mut labels = Vec::new();
    collect_menu_labels(&entries, &mut labels);

    let omitted_keys = [
        "tray.auto_caption",
        "tray.auto_watermark",
        "tray.open_file_new",
        "cmd.interval_capture",
        "cmd.recorder",
        "cmd.acquire_scanner",
        "cmd.to_pdf",
        "cmd.join_images",
        "tray.dest.6",
        "tray.dest.7",
        "tray.dest.8",
        "tray.dest.9",
        "tray.dest.10",
        "tray.dest.11",
    ];
    for key in omitted_keys {
        let text = crate::i18n::t(key);
        assert!(
            !labels.iter().any(|l| l == text),
            "unimplemented menu item {key} ({text:?}) must be omitted from tray menu"
        );
    }
}

#[test]
fn direct_draw_routing_copies_to_clipboard_or_falls_back_to_preview() {
    // When preview_in_editor is true, open Preview directly without touching clipboard.
    let mut copy_called = false;
    let route = decide_direct_draw_route(true, || {
        copy_called = true;
        true
    });
    assert_eq!(route, DirectDrawRoute::OpenPreview);
    assert!(
        !copy_called,
        "preview_in_editor=true must not invoke clipboard copy"
    );

    // When preview_in_editor is false and clipboard succeeds, route to clipboard.
    let mut copy_called = false;
    let route = decide_direct_draw_route(false, || {
        copy_called = true;
        true
    });
    assert_eq!(route, DirectDrawRoute::CopiedToClipboard);
    assert!(copy_called);

    // When preview_in_editor is false and clipboard fails, fall back to Preview so edits are kept.
    let mut copy_called = false;
    let route = decide_direct_draw_route(false, || {
        copy_called = true;
        false
    });
    assert_eq!(route, DirectDrawRoute::ClipboardFailedFallbackPreview);
    assert!(copy_called);
}

#[test]
fn find_next_available_path_skips_many_existing_files_and_in_flight_reservations() {
    use std::collections::HashSet;

    let dir = std::env::temp_dir().join(format!("fsc_rs_seq_probe_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");

    let dt = LocalDateTime {
        year: 2026,
        month: 4,
        day: 9,
        hour: 7,
        minute: 5,
        second: 3,
    };

    // Fast path: empty directory picks serial 1 immediately.
    let empty_reserved = HashSet::new();
    let (p0, s0) = find_next_available_path(&dir, "$Y-$M-$D_#####", dt, "png", 1, &empty_reserved);
    assert_eq!(s0, 1);
    assert_eq!(p0, dir.join("2026-04-09_00001.png"));

    // Populate 500 sequential files (simulating a busy screenshot folder).
    for i in 1..=500u32 {
        let name = format!("2026-04-09_{i:05}.png");
        std::fs::write(dir.join(name), b"").expect("create placeholder file");
    }

    // Reserve slot 501 as in-flight (e.g. concurrent background auto-save).
    let mut reserved = HashSet::new();
    reserved.insert(
        dir.join("2026-04-09_00501.png")
            .to_string_lossy()
            .to_ascii_lowercase(),
    );

    let (p_next, s_next) =
        find_next_available_path(&dir, "$Y-$M-$D_#####", dt, "png", 1, &reserved);
    assert_eq!(s_next, 502);
    assert_eq!(p_next, dir.join("2026-04-09_00502.png"));

    // Non-serial template collision uses _2, _3, ... suffix.
    std::fs::write(dir.join("2026-04-09.png"), b"").expect("create base file");
    std::fs::write(dir.join("2026-04-09_2.png"), b"").expect("create _2 file");
    let (p_noserial, s_noserial) =
        find_next_available_path(&dir, "$Y-$M-$D", dt, "png", 1, &empty_reserved);
    assert_eq!(s_noserial, 3);
    assert_eq!(p_noserial, dir.join("2026-04-09_3.png"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn spawn_background_save_writes_valid_png_atomically_off_thread() {
    use std::sync::{Arc, Mutex};

    let dir = std::env::temp_dir().join(format!("fsc_rs_bg_save_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let path = dir.join("bg_capture.png");

    let img = crate::image::RgbaImage::from_raw(4, 3, [12, 34, 56, 255].repeat(12))
        .expect("valid 4x3 image");
    let outcome: Arc<Mutex<Option<bool>>> = Arc::new(Mutex::new(None));
    let outcome_cb = Arc::clone(&outcome);

    let handle = spawn_background_save(img, path.clone(), 90, move |res| {
        *outcome_cb.lock().expect("lock outcome") = Some(res.is_ok());
    })
    .expect("background save thread must spawn");
    handle.join().expect("background save thread panicked");

    assert_eq!(*outcome.lock().expect("lock outcome"), Some(true));
    let bytes = std::fs::read(&path).expect("read background-saved png");
    assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn resolve_save_dialog_defaults_expands_template_extension_and_directory() {
    let dt = LocalDateTime {
        year: 2026,
        month: 4,
        day: 9,
        hour: 7,
        minute: 5,
        second: 3,
    };

    // Configured template, serial, JPG format, and explicit last_save_as_path_w.
    let settings = ProgramSettings {
        filename_template_w: Some("Shot_$Y$M$D_###".into()),
        auto_serial: Some(41),
        auto_output_format: Some(2), // jpg
        last_save_as_path_w: Some("D:\\Captures\\Work".into()),
        ..ProgramSettings::default()
    };
    let defaults = super::output::resolve_save_dialog_defaults_at(&settings, dt);
    assert_eq!(defaults.filename, "Shot_20260409_042.jpg");
    assert_eq!(defaults.initial_dir, PathBuf::from("D:\\Captures\\Work"));

    // Falls back to NewImageSaveFormat when AutoOutputFormat is unset, and non-empty dir.
    let fallback = ProgramSettings {
        filename_template_w: None,
        auto_serial: Some(0),
        auto_output_format: None,
        new_image_save_format: Some("tif".into()),
        last_save_as_path_w: Some("   ".into()),
        ..ProgramSettings::default()
    };
    let fb_defaults = super::output::resolve_save_dialog_defaults_at(&fallback, dt);
    assert_eq!(fb_defaults.filename, "2026-04-09_00001.tif");
    assert!(!fb_defaults.initial_dir.as_os_str().is_empty());
}

#[test]
fn record_last_saved_path_from_ui_updates_shared_state() {
    let path = PathBuf::from("D:\\Captures\\Saved\\clip_001.png");
    super::record_last_saved_path_from_ui(&path);

    let recorded = LAST_SAVED_PATH.lock().ok().and_then(|g| g.clone());
    assert_eq!(recorded, Some(path.clone()));

    let snap = super::current_settings_snapshot();
    assert_eq!(
        snap.lastest_file_name_w.as_deref(),
        Some("D:\\Captures\\Saved\\clip_001.png")
    );
    assert_eq!(
        snap.last_save_as_path_w.as_deref(),
        Some("D:\\Captures\\Saved")
    );
}

#[test]
fn startup_conflict_warning_shows_by_default_unless_suppressed() {
    assert!(should_show_startup_conflict_warning(None));
    assert!(should_show_startup_conflict_warning(Some(false)));
    assert!(!should_show_startup_conflict_warning(Some(true)));
}

#[test]
fn slot_statuses_from_slots_maps_registered_failed_and_unassigned() {
    let empty = slot_statuses_from_slots(&[]);
    assert_eq!(empty, [HotkeyRegStatus::Unassigned; 15]);

    let slots = vec![
        slot(1, 1, 0x41, MODE_ACTIVE_WINDOW, true, 0),
        slot(3, 2, 0x42, MODE_RECTANGLE, false, 1409),
        slot(15, 4, 0x43, MODE_FOCUS, false, 0),
        // Out-of-range IDs must be ignored without panicking.
        slot(0, 1, 0x44, 0, true, 0),
        slot(16, 1, 0x45, 0, false, 5),
    ];
    let statuses = slot_statuses_from_slots(&slots);
    assert_eq!(statuses[0], HotkeyRegStatus::Registered);
    assert_eq!(statuses[1], HotkeyRegStatus::Unassigned);
    assert_eq!(statuses[2], HotkeyRegStatus::Failed(1409));
    assert_eq!(statuses[14], HotkeyRegStatus::Failed(0));
    for status in &statuses[3..14] {
        assert_eq!(*status, HotkeyRegStatus::Unassigned);
    }
}

#[test]
fn reload_hotkeys_with_null_hwnd_returns_empty_without_panicking() {
    let settings = ProgramSettings::default();
    let failed = reload_hotkeys(std::ptr::null_mut(), &settings);
    assert!(failed.is_empty());
}
