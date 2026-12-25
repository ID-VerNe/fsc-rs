use super::*;

#[test]
fn icon_size_round_trips_through_props() {
    for tier in IconSize::ALL {
        let mut s = ProgramSettings::default();
        s.icon_size = Some(tier.as_i8());
        let back = ProgramSettings::from_props(s.to_props());
        assert_eq!(back.icon_size(), tier, "{tier:?} did not round-trip");
    }
}

#[test]
fn missing_or_invalid_icon_size_falls_back_to_small() {
    let s = ProgramSettings::default();
    assert_eq!(s.icon_size(), IconSize::Small);
    let mut s = ProgramSettings::default();
    s.icon_size = Some(99);
    assert_eq!(s.icon_size(), IconSize::Small);
}

#[test]
fn single_key_shortcut_mode_round_trips_and_omits_when_absent() {
    let empty = ProgramSettings::default();
    assert_eq!(
        empty.single_key_shortcut_mode(),
        SingleKeyShortcutMode::Enabled
    );
    assert!(
        empty.to_props().is_empty(),
        "absent SingleKeyShortcutMode must not materialize extra props"
    );

    for mode in SingleKeyShortcutMode::ALL {
        let mut s = ProgramSettings::default();
        s.single_key_shortcut_mode = Some(mode.as_i8());
        let back = ProgramSettings::from_props(s.to_props());
        assert_eq!(back.single_key_shortcut_mode(), mode);
    }

    let mut invalid = ProgramSettings::default();
    invalid.single_key_shortcut_mode = Some(42);
    assert_eq!(
        invalid.single_key_shortcut_mode(),
        SingleKeyShortcutMode::Enabled
    );
}
