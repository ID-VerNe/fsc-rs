use crate::config::{IconSize, SingleKeyShortcutMode};

use super::*;

#[test]
fn settings_dialog_state_round_trips_all_fields() {
    let s = ProgramSettings {
        delay_before_capture: Some(5),
        display_mouse_cursor: Some(true),
        auto_copy_to_clipboard: Some(true),
        preview_in_editor: Some(false),
        minimize_at_start_up: Some(true),
        start_to_tray: Some(true),
        capture_destination: Some(9), // Draw
        last_save_as_path_w: Some(r"C:\Shots".to_string()),
        filename_template_w: Some("$Y-$M-$D_#####".to_string()),
        auto_output_format: Some(2), // JPEG
        language_no: Some(2),        // ZhCn
        icon_size: Some(IconSize::Large.as_i8()),
        single_key_shortcut_mode: Some(SingleKeyShortcutMode::RequireAlt.as_i8()),
        not_show_hotkey_conflict: Some(true),
        hotkey_ctrl3: Some(1),    // Alt
        hotkey_code3: Some(0x41), // 'A'
        ..Default::default()
    };

    let mut st = SettingsDialogState::from_settings(&s);
    assert_eq!(st.delay_seconds, 5);
    assert!(st.include_cursor);
    assert!(st.auto_copy_to_clipboard);
    assert!(!st.preview_in_editor);
    assert!(st.minimize_at_start_up);
    assert!(st.start_to_tray);
    assert_eq!(st.destination, 9);
    assert_eq!(st.auto_save_dir, r"C:\Shots");
    assert_eq!(st.filename_template, "$Y-$M-$D_#####");
    assert_eq!(st.output_format, 2);
    assert_eq!(st.language_no, 2);
    assert_eq!(st.icon_size, IconSize::Large);
    assert_eq!(st.single_key_shortcuts, SingleKeyShortcutMode::RequireAlt);
    assert!(st.not_show_hotkey_conflict);
    assert_eq!(st.hotkeys[2], (1, 0x41));

    // Mutate and apply back to a fresh ProgramSettings.
    st.delay_seconds = 9;
    st.destination = 3; // AutoSave
    st.output_format = 4; // PNG
    st.language_no = 1; // English
    st.icon_size = IconSize::XL;
    st.single_key_shortcuts = SingleKeyShortcutMode::Disabled;
    st.not_show_hotkey_conflict = false;
    st.hotkeys[4] = (2 | 4, 0x2C); // Ctrl+Shift+PrintScreen

    let mut out = ProgramSettings::default();
    st.apply_to(&mut out);
    assert_eq!(out.delay_before_capture, Some(9));
    assert_eq!(out.capture_destination, Some(3));
    assert_eq!(out.auto_output_format, Some(4));
    assert_eq!(out.new_image_save_format.as_deref(), Some("PNG"));
    assert_eq!(out.language_no, Some(1));
    assert_eq!(out.icon_size, Some(IconSize::XL.as_i8()));
    assert_eq!(
        out.single_key_shortcut_mode,
        Some(SingleKeyShortcutMode::Disabled.as_i8())
    );
    assert_eq!(out.not_show_hotkey_conflict, Some(false));
    assert_eq!(out.hotkey_ctrl5, Some(6));
    assert_eq!(out.hotkey_code5, Some(0x2C));
}

#[test]
fn hotkey_and_destination_formatters() {
    assert_eq!(format_hotkey(0, 0), "(None)");
    assert_eq!(format_hotkey(1, 0x41), "Alt+A");
    assert_eq!(format_hotkey(1 | 2 | 4, 0x2C), "Ctrl+Alt+Shift+PrintScreen");
    assert_eq!(destination_from_index(destination_index(9)), 9);
    assert_eq!(destination_from_index(destination_index(3)), 3);
    assert_eq!(format_name(2), "JPEG");
    for &(code, name) in FORMATS {
        assert_eq!(format_from_index(format_index(code)), code);
        let mut s = ProgramSettings::default();
        let mut st = SettingsDialogState::from_settings(&s);
        st.output_format = code;
        st.apply_to(&mut s);
        let expected_ext = match name {
            "PNG" => "png",
            "JPEG" => "jpg",
            "BMP" => "bmp",
            "GIF" => "gif",
            "TIFF" => "tif",
            _ => unreachable!(),
        };
        assert_eq!(crate::shell::auto_save_extension(&s), expected_ext);
    }
}

#[test]
fn destinations_and_hotkey_slots_resolve_in_both_languages() {
    for lang in crate::i18n::Lang::ALL {
        for &(_, key) in DESTINATIONS {
            let text = crate::i18n::tr(lang, key);
            assert!(!text.is_empty(), "{key} empty in {lang:?}");
            assert_ne!(text, key, "{key} leaked in {lang:?}");
        }
        assert_eq!(HOTKEY_SLOT_KEYS.len(), 15);
        for key in HOTKEY_SLOT_KEYS {
            let text = crate::i18n::tr(lang, key);
            assert!(!text.is_empty(), "{key} empty in {lang:?}");
            assert_ne!(text, key, "{key} leaked in {lang:?}");
        }
        let sys_default = crate::i18n::tr(lang, LANGUAGES[0].1);
        assert!(!sys_default.is_empty());
        assert_ne!(sys_default, LANGUAGES[0].1);
    }
}

fn dummy_dialog_runtime() -> Box<DialogRuntime> {
    // SAFETY: All control structs contain only nullable Win32 HWND pointers,
    // which are zero-initialized here for headless unit tests.
    let capture: CaptureControls = unsafe { std::mem::zeroed() };
    let output: OutputControls = unsafe { std::mem::zeroed() };
    let general: GeneralControls = unsafe { std::mem::zeroed() };
    let hotkeys: HotkeyControls = unsafe { std::mem::zeroed() };
    Box::new(DialogRuntime {
        hwnd: std::ptr::null_mut(),
        dpi: 96,
        font: std::ptr::null_mut(),
        layouts: Vec::new(),
        tab_ctrl: std::ptr::null_mut(),
        error_label: std::ptr::null_mut(),
        bg_brush: std::ptr::null_mut(),
        state: SettingsDialogState::from_settings(&ProgramSettings::default()),
        hotkey_statuses: [HotkeyRegStatus::Unassigned; 15],
        hotkey_editor_dirty: false,
        active_tab: 0,
        tab_pages: [Vec::new(), Vec::new(), Vec::new(), Vec::new()],
        capture,
        output,
        general,
        hotkeys,
        accepted: false,
        done: false,
    })
}

#[test]
fn with_dlg_rejects_reentrant_borrow_without_aliasing() {
    let _guard = DialogSessionGuard::enter(dummy_dialog_runtime());
    let nested = with_dlg(|outer| {
        outer.active_tab = 2;
        with_dlg(|_inner| 42usize)
    });
    assert_eq!(
        nested,
        Some(None),
        "re-entrant with_dlg must not alias &mut DialogRuntime"
    );
    assert_eq!(with_dlg(|d| d.active_tab), Some(2));
}

#[test]
fn with_dlg_dispatch_drains_deferred_actions_after_borrow_ends() {
    let _guard = DialogSessionGuard::enter(dummy_dialog_runtime());
    let active = with_dlg_dispatch(|d| {
        let ops = collect_tab_show_ops(d, 3);
        defer_action(DeferredAction::ShowControls(ops));
        defer_action(DeferredAction::WakeLoop(std::ptr::null_mut()));
        d.active_tab
    });
    assert_eq!(active, Some(3));
    let remaining = PENDING_ACTIONS.with(|q| q.borrow().len());
    assert_eq!(
        remaining, 0,
        "deferred actions must be drained once the RefCell borrow ends"
    );
}

#[test]
fn dialog_session_guard_clears_dlg_and_pending_actions_on_panic() {
    let res = std::panic::catch_unwind(|| {
        let _guard = DialogSessionGuard::enter(dummy_dialog_runtime());
        assert!(with_dlg(|_| ()).is_some());
        defer_action(DeferredAction::WakeLoop(std::ptr::null_mut()));
        panic!("simulated settings dialog panic");
    });
    assert!(res.is_err());
    assert!(
        with_dlg(|_| ()).is_none(),
        "DLG must be cleared after panic unwind"
    );
    let remaining = PENDING_ACTIONS.with(|q| q.borrow().len());
    assert_eq!(
        remaining, 0,
        "PENDING_ACTIONS must be cleared after panic unwind"
    );
}

#[test]
fn scaled_control_rect_scales_linearly_across_dpis() {
    assert_eq!(scaled_control_rect(20, 62, 140, 22, 96), (20, 62, 140, 22));
    assert_eq!(scaled_control_rect(20, 62, 140, 22, 144), (30, 93, 210, 33));
    assert_eq!(
        scaled_control_rect(20, 62, 140, 22, 192),
        (40, 124, 280, 44)
    );
    // Zero/invalid DPI falls back safely to 96 DPI.
    assert_eq!(scaled_control_rect(20, 62, 140, 22, 0), (20, 62, 140, 22));
}

#[test]
fn from_settings_clamps_legacy_delay_to_zero_through_nine() {
    let mut s = ProgramSettings {
        delay_before_capture: Some(30),
        ..Default::default()
    };
    let st = SettingsDialogState::from_settings(&s);
    assert_eq!(st.delay_seconds, 9);

    s.delay_before_capture = Some(-5);
    let st_neg = SettingsDialogState::from_settings(&s);
    assert_eq!(st_neg.delay_seconds, 0);

    let mut out = ProgramSettings::default();
    let mut overflow = st;
    overflow.delay_seconds = 25;
    overflow.apply_to(&mut out);
    assert_eq!(out.delay_before_capture, Some(9));
}

#[test]
fn validate_inputs_accepts_valid_delay_and_template() {
    assert_eq!(
        validate_inputs("0", "$Y-$M-$D"),
        Ok((0, "$Y-$M-$D".to_string()))
    );
    assert_eq!(
        validate_inputs(" 9 ", "  shot_###  "),
        Ok((9, "shot_###".to_string()))
    );
}

#[test]
fn validate_inputs_rejects_invalid_delay() {
    for bad in ["", "   ", "-1", "10", "30", "999", "abc"] {
        let err = validate_inputs(bad, "$Y-$M-$D").unwrap_err();
        assert_eq!(err, ValidationError::InvalidDelay, "input: {bad:?}");
        assert_eq!(err.tab_index(), 0);
        assert_eq!(err.message_key(), "settings.err.invalid_delay");
    }
}

#[test]
fn validate_inputs_rejects_empty_filename_template() {
    for bad in ["", "   ", "\t\n"] {
        let err = validate_inputs("3", bad).unwrap_err();
        assert_eq!(
            err,
            ValidationError::EmptyFilenameTemplate,
            "input: {bad:?}"
        );
        assert_eq!(err.tab_index(), 1);
        assert_eq!(err.message_key(), "settings.err.empty_template");
    }
}

#[test]
fn settings_dialog_i18n_keys_resolve_in_both_languages() {
    use crate::i18n::{tr, Lang};

    let mut keys: Vec<&str> = Vec::new();
    keys.extend(DESTINATIONS.iter().map(|&(_, k)| k));
    keys.extend(LANGUAGES.iter().map(|&(_, k)| k));
    keys.extend(HOTKEY_SLOT_NAMES.iter().copied());
    keys.push(ValidationError::InvalidDelay.message_key());
    keys.push(ValidationError::EmptyFilenameTemplate.message_key());
    keys.push(
        ValidationError::DuplicateHotkey {
            ctrl_mask: 2,
            vk: 0x41,
        }
        .message_key(),
    );
    keys.extend([
        "settings.tab.capture",
        "settings.tab.output",
        "settings.tab.general",
        "settings.tab.hotkeys",
        "settings.capture.delay",
        "settings.output.browse",
        "settings.output.browse_title",
        "settings.output.template_hint",
        "settings.general.single_key_shortcuts",
        "settings.shortcuts.enabled",
        "settings.shortcuts.require_alt",
        "settings.shortcuts.disabled",
        "settings.hotkeys.list_label",
        "settings.hotkeys.modifiers_group",
        "settings.hotkeys.key_label",
        "settings.hotkeys.none",
        "settings.hotkeys.status_registered",
        "settings.hotkeys.status_failed",
        "settings.hotkeys.warn_conflict",
        "settings.btn.ok",
        "settings.btn.cancel",
    ]);

    for key in keys {
        for lang in Lang::ALL {
            let val = tr(lang, key);
            assert!(!val.is_empty(), "{key} empty in {lang:?}");
            assert_ne!(val, key, "{key} leaked in {lang:?}");
        }
    }
}

#[test]
fn not_show_hotkey_conflict_defaults_to_false_in_dialog_state() {
    let st = SettingsDialogState::from_settings(&ProgramSettings::default());
    assert!(
        !st.not_show_hotkey_conflict,
        "startup hotkey conflict warning should be enabled by default"
    );
}

#[test]
fn validate_hotkeys_allows_unique_and_unassigned_slots() {
    let mut hotkeys = [(0u8, 0u8); 15];
    hotkeys[0] = (1, 0x41); // Alt+A
    hotkeys[1] = (2, 0x41); // Ctrl+A
    hotkeys[2] = (1, 0x42); // Alt+B
    assert_eq!(validate_hotkeys(&hotkeys), Ok(()));
}

#[test]
fn validate_hotkeys_rejects_duplicate_non_empty_shortcut() {
    let mut hotkeys = [(0u8, 0u8); 15];
    hotkeys[1] = (2 | 4, 0x53); // Ctrl+Shift+S
    hotkeys[6] = (2 | 4, 0x53); // Ctrl+Shift+S
    let err = validate_hotkeys(&hotkeys).unwrap_err();
    assert_eq!(
        err,
        ValidationError::DuplicateHotkey {
            ctrl_mask: 6,
            vk: 0x53
        }
    );
    assert_eq!(err.tab_index(), 3);
    assert_eq!(err.message_key(), "settings.err.duplicate_hotkey");
    let msg = err.format_message();
    assert!(
        msg.contains("Ctrl+Shift+S"),
        "duplicate error message should name the shortcut: {msg}"
    );
}

#[test]
fn find_duplicate_hotkey_ignores_unassigned_and_detects_conflicts() {
    let mut hotkeys = [(0u8, 0u8); 15];
    // Multiple unassigned (0, 0) slots must never trigger a duplicate error.
    assert_eq!(find_duplicate_hotkey(&hotkeys), None);

    // Non-zero modifier with vk == 0 is still unassigned and ignored.
    hotkeys[0] = (2, 0);
    hotkeys[1] = (2, 0);
    assert_eq!(find_duplicate_hotkey(&hotkeys), None);

    // Distinct assigned bindings pass cleanly.
    hotkeys[0] = (1, 0x41); // Alt+A
    hotkeys[1] = (2, 0x41); // Ctrl+A
    hotkeys[2] = (1, 0x42); // Alt+B
    assert_eq!(find_duplicate_hotkey(&hotkeys), None);

    // Duplicate assigned binding across distinct slots is detected.
    hotkeys[7] = (1, 0x41); // Alt+A
    assert_eq!(find_duplicate_hotkey(&hotkeys), Some((0, 7)));

    // Clearing the conflicting slot resolves the duplicate.
    hotkeys[7] = (0, 0);
    assert_eq!(find_duplicate_hotkey(&hotkeys), None);
}

#[test]
fn duplicate_hotkey_validation_error_routes_to_hotkeys_tab() {
    let err = ValidationError::DuplicateHotkey {
        ctrl_mask: 1,
        vk: 0x41,
    };
    assert_eq!(err.tab_index(), 3);
    assert_eq!(err.message_key(), "settings.err.duplicate_hotkey");
    assert!(err.format_message().contains("Alt+A"));
}

#[test]
fn format_hotkey_listbox_row_renders_status_suffixes() {
    let slot_name = crate::i18n::t(HOTKEY_SLOT_NAMES[0]);
    let reg_tag = crate::i18n::t("settings.hotkeys.status_registered");
    let fail_tag = crate::i18n::t("settings.hotkeys.status_failed");

    let unassigned = format_hotkey_listbox_row(0, (0, 0), HotkeyRegStatus::Unassigned);
    assert!(unassigned.starts_with(slot_name));
    assert!(!unassigned.contains(reg_tag));
    assert!(!unassigned.contains(fail_tag));

    // Even if a stale status is passed for an unassigned (0, 0) slot, omit the suffix.
    let unassigned_stale = format_hotkey_listbox_row(0, (0, 0), HotkeyRegStatus::Registered);
    assert_eq!(unassigned_stale, unassigned);

    // Edited slot with cleared status omits the suffix until reload confirms registration.
    let edited = format_hotkey_listbox_row(0, (1, 0x41), HotkeyRegStatus::Unassigned);
    assert!(edited.contains("Alt+A"));
    assert!(!edited.contains(reg_tag));
    assert!(!edited.contains(fail_tag));

    let registered = format_hotkey_listbox_row(0, (1, 0x41), HotkeyRegStatus::Registered);
    assert!(registered.contains("Alt+A"));
    assert!(registered.contains(reg_tag));

    let failed_zero = format_hotkey_listbox_row(0, (1, 0x41), HotkeyRegStatus::Failed(0));
    assert!(failed_zero.contains("Alt+A"));
    assert!(failed_zero.contains(fail_tag));
    assert!(!failed_zero.contains("(0)"));

    let failed_code = format_hotkey_listbox_row(0, (1, 0x41), HotkeyRegStatus::Failed(1409));
    assert!(failed_code.contains("Alt+A"));
    assert!(failed_code.contains(fail_tag));
    assert!(failed_code.contains("(1409)"));
}
