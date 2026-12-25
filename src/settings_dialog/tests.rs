use crate::config::IconSize;

use super::*;

#[test]
fn settings_dialog_state_round_trips_all_fields() {
    let mut s = ProgramSettings::default();
    s.delay_before_capture = Some(5);
    s.display_mouse_cursor = Some(true);
    s.auto_copy_to_clipboard = Some(true);
    s.preview_in_editor = Some(false);
    s.minimize_at_start_up = Some(true);
    s.start_to_tray = Some(true);
    s.capture_destination = Some(9); // Draw
    s.last_save_as_path_w = Some(r"C:\Shots".to_string());
    s.filename_template_w = Some("$Y-$M-$D_#####".to_string());
    s.auto_output_format = Some(2); // JPEG
    s.language_no = Some(2); // ZhCn
    s.icon_size = Some(IconSize::Large.as_i8());
    s.hotkey_ctrl3 = Some(1); // Alt
    s.hotkey_code3 = Some(0x41); // 'A'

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
    assert_eq!(st.hotkeys[2], (1, 0x41));

    // Mutate and apply back to a fresh ProgramSettings.
    st.delay_seconds = 10;
    st.destination = 3; // AutoSave
    st.output_format = 4; // PNG
    st.language_no = 1; // English
    st.icon_size = IconSize::XL;
    st.hotkeys[4] = (2 | 4, 0x2C); // Ctrl+Shift+PrintScreen

    let mut out = ProgramSettings::default();
    st.apply_to(&mut out);
    assert_eq!(out.delay_before_capture, Some(10));
    assert_eq!(out.capture_destination, Some(3));
    assert_eq!(out.auto_output_format, Some(4));
    assert_eq!(out.new_image_save_format.as_deref(), Some("PNG"));
    assert_eq!(out.language_no, Some(1));
    assert_eq!(out.icon_size, Some(IconSize::XL.as_i8()));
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
        state: SettingsDialogState::from_settings(&ProgramSettings::default()),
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
