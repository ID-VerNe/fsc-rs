use super::dispatch::plan_capture_outcome;
use super::hotkeys::{mode_for_slot, mode_label, vk_label};
use super::tray::{render_tray_bgra, tray_icon_for};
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
        assert!(bgra.chunks_exact(4).any(|px| px[3] == 0xFF));
    }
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
    for greyed in 6..12 {
        assert_eq!(CaptureDest::from_menu_index(greyed), None);
    }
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
