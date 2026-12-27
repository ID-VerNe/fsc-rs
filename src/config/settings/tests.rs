use super::*;

#[test]
fn icon_size_round_trips_through_props() {
    for tier in IconSize::ALL {
        let s = ProgramSettings {
            icon_size: Some(tier.as_i8()),
            ..Default::default()
        };
        let back = ProgramSettings::from_props(s.to_props());
        assert_eq!(back.icon_size(), tier, "{tier:?} did not round-trip");
    }
}

#[test]
fn missing_or_invalid_icon_size_falls_back_to_small() {
    let s = ProgramSettings::default();
    assert_eq!(s.icon_size(), IconSize::Small);
    let s = ProgramSettings {
        icon_size: Some(99),
        ..Default::default()
    };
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
        let s = ProgramSettings {
            single_key_shortcut_mode: Some(mode.as_i8()),
            ..Default::default()
        };
        let back = ProgramSettings::from_props(s.to_props());
        assert_eq!(back.single_key_shortcut_mode(), mode);
    }

    let invalid = ProgramSettings {
        single_key_shortcut_mode: Some(42),
        ..Default::default()
    };
    assert_eq!(
        invalid.single_key_shortcut_mode(),
        SingleKeyShortcutMode::Enabled
    );
}

#[test]
fn single_key_shortcut_mode_matches_modifiers() {
    assert!(SingleKeyShortcutMode::Enabled.matches_single_key(false, false));
    assert!(!SingleKeyShortcutMode::Enabled.matches_single_key(true, false));
    assert!(!SingleKeyShortcutMode::Enabled.matches_single_key(false, true));
    assert!(!SingleKeyShortcutMode::Enabled.matches_single_key(true, true));

    assert!(!SingleKeyShortcutMode::RequireAlt.matches_single_key(false, false));
    assert!(!SingleKeyShortcutMode::RequireAlt.matches_single_key(true, false));
    assert!(SingleKeyShortcutMode::RequireAlt.matches_single_key(false, true));
    assert!(!SingleKeyShortcutMode::RequireAlt.matches_single_key(true, true));

    assert!(!SingleKeyShortcutMode::Disabled.matches_single_key(false, false));
    assert!(!SingleKeyShortcutMode::Disabled.matches_single_key(true, false));
    assert!(!SingleKeyShortcutMode::Disabled.matches_single_key(false, true));
    assert!(!SingleKeyShortcutMode::Disabled.matches_single_key(true, true));
}

#[test]
fn auto_serial_round_trips_narrowest_tpf0_tags_and_reads_legacy_int8() {
    use crate::config::tpf0::{self, Root, Value};

    // Narrowest tag encoding: Int8 for 0..=127, Int16 for 128..=32767, Int32 for 32768+.
    let cases: [(u32, Value); 7] = [
        (0, Value::Int8(0)),
        (1, Value::Int8(1)),
        (127, Value::Int8(127)),
        (128, Value::Int16(128)),
        (2_000, Value::Int16(2_000)),
        (32_767, Value::Int16(32_767)),
        (32_768, Value::Int32(32_768)),
    ];
    for (serial, expected_val) in cases {
        let s = ProgramSettings {
            auto_serial: Some(serial),
            ..Default::default()
        };
        let props = s.to_props();
        let encoded_val = props
            .iter()
            .find(|(k, _)| k == b"AutoSerial")
            .map(|(_, v)| v)
            .expect("AutoSerial property must be encoded");
        assert_eq!(encoded_val, &expected_val, "wrong TPF0 tag for {serial}");

        // Full binary fsc.db round-trip through tpf0::encode -> tpf0::parse.
        let bytes = crate::config::to_bytes(&s);
        let root = tpf0::parse(&bytes).expect("parse encoded fsc.db");
        let decoded = ProgramSettings::from_props(root.props);
        assert_eq!(decoded.auto_serial, Some(serial));
    }

    // Backward compatibility: legacy Int8, Int16, and Int32 payloads decode cleanly.
    for (raw, expected) in [
        (Value::Int8(42), Some(42)),
        (Value::Int16(500), Some(500)),
        (Value::Int32(100_000), Some(100_000)),
        (Value::Int8(-1), None),
    ] {
        let bytes = tpf0::encode(&Root {
            class: b"TProgramSettings".to_vec(),
            name: Vec::new(),
            props: vec![(b"AutoSerial".to_vec(), raw)],
        });
        let root = tpf0::parse(&bytes).expect("parse legacy fsc.db");
        let decoded = ProgramSettings::from_props(root.props);
        assert_eq!(decoded.auto_serial, expected);
    }
}
