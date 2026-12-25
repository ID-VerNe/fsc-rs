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
