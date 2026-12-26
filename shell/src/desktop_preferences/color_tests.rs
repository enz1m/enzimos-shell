use super::*;

#[test]
fn incomplete_or_invalid_color_data_never_enables_a_transform() {
    let mut bytes = *include_bytes!("fixtures/embedded-cta.edid");
    for i in 0..128 {
        assert!(edid::parse(&bytes[..i]).gamut.is_none());
    }
    bytes[25..35].fill(0);
    bytes[127] = bytes[..127].iter().fold(0u8, |s, b| s.wrapping_sub(*b));
    assert!(edid::parse(&bytes[..128]).gamut.is_none());
    let panel = edid::parse(&bytes[..256]);
    assert_eq!(panel.gamut, Some("P3"));
    assert!(panel.hdr);
    bytes[0xC9] = 0x10;
    bytes[0xfe] = bytes[0xfe].wrapping_add(0x40);
    assert!(!edid::parse(&bytes[..256]).hdr);
    assert!(edid::parse(&bytes).hdr);
    bytes[127] ^= 1;
    assert!(edid::parse(&bytes).gamut.is_none());
}

#[test]
fn matching_panels_keep_independent_profiles_and_rollback_by_identity() {
    use profiles::transition;
    let panel = |name, mode| {
        describe_color(
            name,
            mode,
            true,
            edid::parse(include_bytes!("fixtures/embedded-cta.edid")),
            Some(true),
        )
    };
    let before = [panel("DP-1", "srgb"), panel("DP-2", "srgb")];
    let mut prefs = CompositorPreferences::default();
    assert_ne!(before[0].key, before[1].key);
    let mut after = [panel("DP-2", "srgb"), panel("DP-1", "edid")];
    assert!(
        transition(&before, &after, &prefs, false)
            .unwrap()
            .contains("DP-2")
    );
    assert!(
        transition(&before, &after, &prefs, true)
            .unwrap()
            .contains("DP-1")
    );
    assert!(transition(&before, &after[..1], &prefs, false).is_none());
    after[1].key = "replacement".into();
    assert!(
        transition(&before, &after, &prefs, true)
            .unwrap()
            .is_empty()
    );
    prefs
        .color_modes
        .insert(before[1].key.clone(), "vibrant".into());
    assert_eq!(color_lua(&prefs, &before), color_lua(&prefs, &before[..1]));
    prefs.color_modes.insert("HDMI-A-1".into(), "hdr".into());
    prefs.retire_port_modes(&DisplayChange::ColorMode {
        output: before[1].key.clone(),
        mode: Some("vibrant".into()),
    });
    assert_eq!(prefs.color_modes.len(), 1);
}
