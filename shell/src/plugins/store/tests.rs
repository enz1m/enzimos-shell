use super::super::manifest::{Package, Permission};
use super::*;
use crate::settings;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs::{self},
    path::Path,
};

fn fixture(id: &str, version: &str) -> Package {
    Package::parse(&serde_json::to_vec(&json!({"format":1,"id":id,"name":"Fixture","version":version,"description":"Disposable package","permissions":["shell.bar"],"elements":[{"id":"status","section":"end","before":null}],"settings":[{"key":"count","label":"Count","kind":"integer","default":4,"min":1,"max":10}],"program":"print('fixture')"})).unwrap()).unwrap()
}
fn attached(root: &Path) -> (Store, settings::Store) {
    let settings = settings::Store::at(root.join("custom-settings.json")).unwrap();
    (Store::for_settings(settings.clone()).unwrap(), settings)
}

#[test]
fn store_behaviour() {
    {
        let temp = tempfile::tempdir().unwrap();
        let (store, _) = attached(temp.path());
        let package = fixture("fixture", "1");
        let old = store
            .install(&package, None, BTreeSet::from([Permission::Bar]), false)
            .unwrap();
        let current = store
            .install(
                &package,
                Some(old.digest()),
                BTreeSet::from([Permission::Bar]),
                false,
            )
            .unwrap();
        assert_ne!(old.activation(), current.activation());
        assert!(
            store
                .remove(old.id(), old.digest(), old.activation())
                .is_err()
        );
        assert_eq!(
            store.registry().unwrap().entries[0].activation(),
            current.activation()
        );
        store
            .remove(current.id(), current.digest(), current.activation())
            .unwrap();
    }
    {
        let temp = tempfile::tempdir().unwrap();
        let (store, settings) = attached(temp.path());
        for i in 0..8 {
            let mut value: Value =
                serde_json::from_slice(fixture(&format!("fixture-{i}"), "1").bytes()).unwrap();
            value["elements"] = Value::Array(
                (0..if i == 7 { 2 } else { 8 })
                    .map(|n| json!({"id":format!("entry-{n}"),"section":"end","before":null}))
                    .collect(),
            );
            let package = Package::parse(&serde_json::to_vec(&value).unwrap()).unwrap();
            store
                .install(&package, None, BTreeSet::from([Permission::Bar]), false)
                .unwrap();
            store.reconcile_layout(false).unwrap();
        }
        assert_eq!(settings.load().unwrap().layout.len(), 64);
        let state = fs::read(store.root.join("state.json")).unwrap();
        let saved = fs::read(settings.path()).unwrap();
        let overflow = fixture("overflow", "1");
        assert!(
            store
                .install(&overflow, None, BTreeSet::from([Permission::Bar]), false)
                .is_err()
        );
        assert_eq!(fs::read(store.root.join("state.json")).unwrap(), state);
        assert_eq!(fs::read(settings.path()).unwrap(), saved);
        assert!(!store.package_path("overflow", overflow.digest()).exists());
        let first = store.registry().unwrap().entries[0].clone();
        store
            .remove(first.id(), first.digest(), first.activation())
            .unwrap();
        store
            .install(&overflow, None, BTreeSet::from([Permission::Bar]), false)
            .unwrap();
        assert_eq!(store.reconcile_layout(false).unwrap().layout.len(), 57);
    }
    {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::at(temp.path().join("plugins")).unwrap();
        let first = fixture("first", "1");
        let second = fixture("second", "1");
        let a = store
            .install(&first, None, BTreeSet::from([Permission::Bar]), false)
            .unwrap();
        store
            .install(&second, None, BTreeSet::new(), false)
            .unwrap();
        store
            .configure(a.id(), a.digest(), "count", json!(7))
            .unwrap();
        assert!(
            store
                .install(&fixture("first", "2"), None, BTreeSet::new(), true)
                .is_err()
        );
        let updated = store
            .install(
                &fixture("first", "2"),
                Some(a.digest()),
                BTreeSet::new(),
                true,
            )
            .unwrap();
        assert_eq!(updated.config()["count"], 7);
        assert_eq!(store.registry().unwrap().entries.len(), 2);
        assert!(
            store
                .configure(a.id(), a.digest(), "count", json!(8))
                .is_err()
        );
        assert_eq!(store.package(&updated).unwrap().digest(), updated.digest());
    }
    {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::at(temp.path().join("plugins")).unwrap();
        let package = fixture("first", "1");
        let record = store
            .install(&package, None, BTreeSet::new(), false)
            .unwrap();
        let outside = temp.path().join("outside");
        fs::write(&outside, b"unchanged").unwrap();
        let path = store.package_path(record.id(), record.digest());
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&outside, &path).unwrap();
        assert!(store.package(&record).is_err());
        assert!(Store::read_package(&path).is_err());
        store
            .remove(record.id(), record.digest(), record.activation())
            .unwrap();
        assert_eq!(fs::read(outside).unwrap(), b"unchanged");
        assert!(store.registry().unwrap().entries.is_empty());
    }
    {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::at(temp.path().join("plugins")).unwrap();
        let grants = BTreeSet::from([Permission::Bar]);
        let old = store
            .install(&fixture("clipboard", "1.3.1"), None, grants.clone(), true)
            .unwrap();
        store
            .configure(old.id(), old.digest(), "count", json!(7))
            .unwrap();
        assert!(
            !store
                .refresh_bundled(&fixture("clipboard", "1.3.1"))
                .unwrap()
        );
        assert!(
            store
                .refresh_bundled(&fixture("clipboard", "1.3.2"))
                .unwrap()
        );
        let record = store.registry().unwrap().entries[0].clone();
        assert_ne!(record.digest(), old.digest());
        assert_eq!(store.package(&record).unwrap().manifest().version, "1.3.2");
        assert!(record.enabled);
        assert_eq!(record.grants, grants);
        assert_eq!(record.config["count"], 7);
        assert!(
            !store
                .refresh_bundled(&fixture("clipboard", "1.3.0"))
                .unwrap()
        );
        let mut wider: Value = serde_json::from_slice(fixture("clipboard", "9").bytes()).unwrap();
        wider["permissions"] = json!(["shell.bar", "shell.panels"]);
        let wider = Package::parse(&serde_json::to_vec(&wider).unwrap()).unwrap();
        assert!(!store.refresh_bundled(&wider).unwrap());
        assert!(!store.refresh_bundled(&fixture("other", "2")).unwrap());
    }
}

#[test]
fn dock_starts_off_and_uses_the_desktop_presets_until_customized() {
    use crate::{
        dock::{Position, Style, Visibility},
        settings::BarEdge,
        shell_style::ShellStyle,
    };

    let temp = tempfile::tempdir().unwrap();
    let (store, _) = attached(temp.path());
    store.initialize_defaults().unwrap();
    let dock = || store.bundled_dock().unwrap().unwrap();
    let effective = |record: &Record, style| {
        let package = store.package(record).unwrap();
        super::super::applications::preferences(package.manifest(), record.config())
            .unwrap()
            .effective(BarEdge::Top, style)
    };
    let seeded = dock();
    assert!(!seeded.enabled());
    store.enable_dock(seeded.digest(), true).unwrap();
    let enabled = dock();
    assert!(enabled.enabled());
    assert_eq!(
        enabled.config()["pins"],
        json!([
            "app:desktop/org.enzim.Browser.desktop",
            "app:files-app",
            "app:desktop/io.github.enzui.Store.desktop",
            "app:enzui-settings"
        ])
    );
    for (style, size, visibility) in [
        (ShellStyle::Frame, 24, Visibility::Fullscreen),
        (ShellStyle::Islands, 28, Visibility::Overlap),
    ] {
        let preferences = effective(&enabled, style);
        assert!(preferences.enabled);
        assert_eq!(preferences.position, Position::Bottom);
        assert_eq!(preferences.style, Style::Desktop);
        assert_eq!(preferences.icon_size, size);
        assert_eq!(preferences.visibility, visibility);
    }

    for (key, value) in [
        ("icon_size", json!(24)),
        ("pins", json!([])),
        ("position", json!("right")),
        ("visibility", json!("never")),
    ] {
        store
            .configure(enabled.id(), enabled.digest(), key, value)
            .unwrap();
    }
    store.enable_dock(enabled.digest(), false).unwrap();
    store.initialize_defaults().unwrap();
    assert!(!dock().enabled());
    store.enable_dock(enabled.digest(), true).unwrap();
    let customized = effective(&dock(), ShellStyle::Islands);
    assert!(customized.pins.is_empty());
    assert_eq!(customized.icon_size, 24);
    assert_eq!(customized.position, Position::Right);
    assert_eq!(customized.visibility, Visibility::Never);
}

#[test]
fn dock_upgrade_keeps_an_enabled_installation_and_its_previous_preferences() {
    let temp = tempfile::tempdir().unwrap();
    let (store, _) = attached(temp.path());
    let previous = Package::parse(include_bytes!(
        "../../../../tests/fixtures/app-dock-1.3.0.json"
    ))
    .unwrap();
    let installed = store
        .install(
            &previous,
            None,
            previous.manifest().permissions.clone(),
            true,
        )
        .unwrap();
    let configured = store
        .configure(
            installed.id(),
            installed.digest(),
            "position",
            json!("right"),
        )
        .unwrap();
    let configured = store
        .configure(
            configured.id(),
            configured.digest(),
            "pins",
            json!([
                "app:files-app",
                "app:enzui-assistant",
                "app:desktop/dev.enzui.Assistant.desktop",
                "app:enzui-settings"
            ]),
        )
        .unwrap();
    store.initialize_defaults().unwrap();
    let upgraded = store.bundled_dock().unwrap().unwrap();
    assert!(upgraded.enabled());
    assert_ne!(upgraded.digest(), configured.digest());
    assert_eq!(upgraded.config()["position"], "right");
    assert_eq!(upgraded.config()["radius"], 32);
    assert_eq!(
        upgraded.config()["pins"],
        json!(["app:files-app", "app:enzui-settings"])
    );
    assert!(!store.initialize_defaults().unwrap());
    for (key, value) in configured.config().as_object().unwrap() {
        if !matches!(key.as_str(), "radius" | "downloads" | "pins") {
            assert_eq!(upgraded.config()[key], *value);
        }
    }
    assert!(upgraded.config().get("downloads").is_none());
}

#[test]
fn dock_upgrade_from_1_4_keeps_follow_settings_and_hides_the_active_background() {
    let temp = tempfile::tempdir().unwrap();
    let (store, _) = attached(temp.path());
    let previous = Package::parse(include_bytes!(
        "../../../../tests/fixtures/app-dock-1.4.0.json"
    ))
    .unwrap();
    let mut installed = store
        .install(
            &previous,
            None,
            previous.manifest().permissions.clone(),
            true,
        )
        .unwrap();
    for (key, value) in [
        ("follow_desktop_icon_size", json!(true)),
        ("follow_dock_highlight", json!(false)),
        ("highlight_radius", json!(6)),
    ] {
        installed = store
            .configure(installed.id(), installed.digest(), key, value)
            .unwrap();
    }
    store.initialize_defaults().unwrap();
    let upgraded = store.bundled_dock().unwrap().unwrap();
    assert_ne!(upgraded.digest(), installed.digest());
    assert_eq!(upgraded.config()["active_background"], false);
    assert_eq!(upgraded.config()["follow_desktop_icon_size"], true);
    assert_eq!(upgraded.config()["follow_dock_highlight"], false);
    assert_eq!(upgraded.config()["highlight_radius"], 6);
}

#[test]
fn dock_seed_imports_an_explicit_legacy_selection() {
    let temp = tempfile::tempdir().unwrap();
    let (store, settings) = attached(temp.path());
    fs::write(
        settings.path(),
        br#"{"dock":{"enabled":true,"position":"left","visibility":"always","icon_size":32}}"#,
    )
    .unwrap();
    store.initialize_defaults().unwrap();
    let dock = store.bundled_dock().unwrap().unwrap();
    assert!(dock.enabled());
    assert_eq!(dock.config()["position"], "left");
    assert_eq!(dock.config()["visibility"], "always");
    assert_eq!(dock.config()["icon_size"], 32);
    assert_eq!(dock.config()[crate::dock::FOLLOW_DESKTOP_ICON_SIZE], false);
}

#[test]
fn search_opt_in_persists_the_pin_and_activation_together() {
    let temp = tempfile::tempdir().unwrap();
    let (store, _) = attached(temp.path());
    store.initialize_defaults().unwrap();
    let record = store
        .registry()
        .unwrap()
        .entries
        .into_iter()
        .find(Record::dock_can_enable_from_search)
        .unwrap();
    let id = "app:desktop/org.example.New.desktop".to_owned();

    assert!(
        store
            .enable_dock_and_pin(&record, "invalid".into())
            .is_err()
    );
    let saved = store
        .registry()
        .unwrap()
        .entries
        .into_iter()
        .find(|current| current.id() == record.id())
        .unwrap();
    assert!(!saved.enabled());
    assert_eq!(saved.config(), record.config());

    store.enable_dock_and_pin(&record, id.clone()).unwrap();
    let saved = store
        .registry()
        .unwrap()
        .entries
        .into_iter()
        .find(|current| current.id() == record.id())
        .unwrap();
    assert!(saved.enabled());
    assert_eq!(saved.config()["visible"], true);
    let pins = saved.config()["pins"].as_array().unwrap();
    assert_eq!(pins.len(), 5);
    assert_eq!(pins.last().and_then(Value::as_str), Some(id.as_str()));
    assert!(
        store
            .enable_dock_and_pin(&record, "app:other".into())
            .is_err()
    );
}

#[test]
fn clipboard_upgrade_turns_on_the_bar_preview_and_keeps_existing_settings() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::at(temp.path().join("plugins")).unwrap();
    let mut value: Value = serde_json::from_str(include_str!(
        "../../../../examples/plugins/clipboard/manifest.json"
    ))
    .unwrap();
    value["program"] = json!("pass");
    let bundled = Package::parse(&serde_json::to_vec(&value).unwrap()).unwrap();
    let mut previous = value.clone();
    previous["version"] = json!("1.3.6");
    previous["settings"]
        .as_array_mut()
        .unwrap()
        .retain(|spec| spec["key"] != "show_preview");
    let previous = Package::parse(&serde_json::to_vec(&previous).unwrap()).unwrap();
    let grants = previous.manifest().permissions.clone();
    let old = store.install(&previous, None, grants, true).unwrap();
    assert!(old.config.get("show_preview").is_none());
    store
        .configure(old.id(), old.digest(), "collect", json!(false))
        .unwrap();
    store
        .configure(old.id(), old.digest(), "retention_minutes", json!(30))
        .unwrap();
    assert!(store.refresh_bundled(&bundled).unwrap());
    let record = store.registry().unwrap().entries[0].clone();
    assert_eq!(record.config["show_preview"], true);
    assert_eq!(record.config["collect"], false);
    assert_eq!(record.config["retention_minutes"], 30);
    assert!(record.enabled);
}
