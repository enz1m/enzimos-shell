use super::*;

#[test]
fn profiles_follow_native_primaries_and_hdr_requires_a_driver() {
    macro_rules! corpus {
        ($(($file:literal,$gamut:literal,$hdr:literal)),* $(,)?) => {
            [$((include_bytes!(concat!("fixtures/",$file,".edid")).as_slice(),$gamut,$hdr)),*]
        };
    }
    for (bytes, gamut, hdr) in corpus![
        ("embedded-cta", "P3", true),
        ("asus-ux3405", "P3", true),
        ("p3-lcd", "P3", false),
        ("jdi-lpm135m467-edp", "sRGB", false),
        ("ayaneo-wxga", "sRGB", false),
        ("amazon-fire-tv-48", "P3", true),
        ("hisense-55u8k", "P3", true),
        ("apple-xdr-dp", "P3", true),
        ("samsung-odyssey-g60sd", "P3", true),
        ("dell-2408wfp-dp", "Adobe RGB", false),
        ("lenovo-t24s28", "P3", false),
        ("lenovo-t27p10", "P3", false),
        ("msi-mag321curv-dp", "sRGB", true),
        ("viewsonic-vp2768-dp", "sRGB", false),
    ] {
        let mut prefs = CompositorPreferences::default();
        let laptop = describe_color("eDP-1", "srgb", true, edid::parse(bytes), Some(true));
        assert_eq!(laptop.gamut.as_deref(), Some(gamut));
        assert_eq!(laptop.hdr, hdr);
        let wide = gamut != "sRGB";
        assert_eq!(laptop.natural.is_some(), wide);
        assert_eq!(
            !color_lua(&prefs, std::slice::from_ref(&laptop)).is_empty(),
            wide
        );
        let dock = describe_color("DP-3", "srgb", true, edid::parse(bytes), Some(false));
        assert_eq!(dock.panel_hdr, hdr);
        assert!(!dock.hdr);
        assert_eq!(dock.profile(&prefs) == "natural", wide);
        prefs.color_modes.insert(dock.key.clone(), "vibrant".into());
        assert_eq!(dock.profile(&prefs), "vibrant");
        prefs.color_modes.insert(dock.key.clone(), "natural".into());
        assert_eq!(color_lua(&prefs, &[dock]).contains("cm = \"edid\""), wide);
    }
}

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

#[test]
fn display_id_only_wide_gamut_uses_an_estimate() {
    let mut bytes = *include_bytes!("fixtures/embedded-cta.edid");
    for i in 0..bytes.len() {
        let _ = edid::parse(&bytes[..i]);
    }
    bytes[25..35].fill(0);
    bytes[127] = bytes[..127].iter().fold(0u8, |s, b| s.wrapping_sub(*b));
    let fix = |data: &mut [u8]| {
        data[254] = data[129..254].iter().fold(0u8, |s, b| s.wrapping_sub(*b));
    };
    bytes[172..175].copy_from_slice(&[0x85, 0x0b, 0x40]);
    fix(&mut bytes);
    let panel = edid::parse(&bytes[..256]);
    assert!(panel.gamut.is_some());
    let output = describe_color("DP-1", "srgb", false, panel, Some(true));
    assert_ne!(output.natural.as_deref(), Some("edid"));
    assert!(output.natural.is_some());
    bytes[162] = 28;
    fix(&mut bytes);
    assert!(edid::parse(&bytes[..256]).gamut.is_none());
}

#[test]
fn display_id_uv_coordinates_match_xy_and_bad_checksums_are_ignored() {
    let mut bytes = *include_bytes!("fixtures/embedded-cta.edid");
    bytes[25..35].fill(0);
    bytes[127] = bytes[..127].iter().fold(0u8, |s, b| s.wrapping_sub(*b));
    let xy = edid::parse(&bytes[..256]);
    bytes[171] |= 0x40;
    for (i, (x, y)) in [
        (0.683, 0.317),
        (0.240, 0.730),
        (0.138, 0.045),
        (0.3127, 0.329),
    ]
    .into_iter()
    .enumerate()
    {
        let d: f64 = -2. * x + 12. * y + 3.;
        let u = (4096. * 4. * x / d).round() as u16;
        let v = (4096. * 9. * y / d).round() as u16;
        bytes[172 + 3 * i..175 + 3 * i].copy_from_slice(&[
            u as u8,
            ((u >> 8) | (v << 4)) as u8,
            (v >> 4) as u8,
        ]);
    }
    bytes[254] = bytes[129..254].iter().fold(0u8, |s, b| s.wrapping_sub(*b));
    assert_eq!(edid::parse(&bytes[..256]).gamut, xy.gamut);
    bytes[254] ^= 1;
    bytes[255] = bytes[128..255].iter().fold(0u8, |s, b| s.wrapping_sub(*b));
    assert!(edid::parse(&bytes[..256]).gamut.is_none());
}
