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
