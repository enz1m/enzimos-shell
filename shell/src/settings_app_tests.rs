use super::*;
use enzimos_shell::settings::{Metric, QuickAction};

#[test]
fn stale_reads_and_queued_edits_do_not_replace_current_settings() {
    {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::at(directory.path().join("settings.json")).unwrap();
        let mut app = SettingsApp::model(store.clone());
        app.page = Page::Windows;
        let background_generation = app.generation;
        let background_snapshot = store.load().unwrap();
        store.update(Change::Metric(Metric::Bar, 47)).unwrap();
        let refresh = app.refresh_settings_read();
        let _ = app.update(Message::Loaded(
            background_generation,
            Ok(background_snapshot),
        ));
        assert!(
            app.reading,
            "a late background result cleared the window's pending read"
        );
        assert!(navigation::locate_rendered(&app, "windows/gaps_inner").is_none());
        let tasks = enzui_agent::center::task_host::TaskHost::spawn().unwrap();
        tasks.submit(refresh).unwrap();
        let loaded = tasks
            .poll(std::time::Duration::from_secs(30))
            .unwrap()
            .unwrap();
        let _ = app.update(loaded);
        assert!(navigation::locate_rendered(&app, "windows/gaps_inner").is_some());
        assert!(
            !app.reading,
            "window navigation remained blocked after its snapshot arrived"
        );
        assert_eq!(
            app.settings.metrics.bar, 47,
            "presentation did not load current persisted settings"
        );
    }
    {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::at(temp.path().join("settings.json")).unwrap();
        let (mut app, _) = SettingsApp::new(store.clone());
        let opening_read = app.generation;
        let _ = app.update(Message::Change(Change::Metric(Metric::Bar, 40)));
        for value in 41..=60 {
            let _ = app.update(Message::Change(Change::Metric(Metric::Bar, value)));
        }
        let _ = app.update(Message::Loaded(opening_read, store.load()));
        assert!(
            !app.reading,
            "an edit made during a read left navigation waiting for that read"
        );
        assert_eq!(app.settings.metrics.bar, 60);
        let _ = app.update(Message::Change(Change::QuickAction(
            QuickAction::Screenshot,
            false,
        )));
        assert_eq!(app.pending.len(), 2);
        assert_eq!(app.settings.metrics.bar, 60);
        assert!(!app.settings.shows(QuickAction::Screenshot));
        let _ = app.update(Message::Close);
        assert!(app.closing);
        let mut stored = Settings::default();
        stored.metrics.bar = 40;
        let _ = app.update(Message::Saved(Ok(stored.clone())));
        assert!(app.busy);
        assert_eq!(app.settings.metrics.bar, 60);
        assert_eq!(app.pending.len(), 1);
        stored.metrics.bar = 60;
        let _ = app.update(Message::Saved(Ok(stored.clone())));
        assert!(app.busy);
        assert!(app.pending.is_empty());
        stored
            .preview(Change::QuickAction(QuickAction::Screenshot, false))
            .unwrap();
        let _ = app.update(Message::Saved(Ok(stored)));
        assert!(!app.busy);
        assert!(app.closing);

        use enzimos_shell::font_settings::{FontChange, Slot, Weight};
        let store = Store::at(temp.path().join("fonts.json")).unwrap();
        let mut app = SettingsApp::model(store);
        let _ = app.update(Message::Change(Change::Font(FontChange::Family(
            Slot::Interface,
            Some("First UI".into()),
        ))));
        for (slot, family) in [
            (Slot::Document, "Prose"),
            (Slot::Monospace, "Code"),
            (Slot::Interface, "Final UI"),
        ] {
            let _ = app.update(Message::Change(Change::Font(FontChange::Family(
                slot,
                Some(family.into()),
            ))));
        }
        for weight in [Weight::Heavy, Weight::Light] {
            let _ = app.update(Message::Change(Change::Font(FontChange::Weight(weight))));
        }
        assert_eq!(
            app.pending.len(),
            4,
            "different font roles and weight must survive queued edits"
        );
        assert_eq!(app.settings.fonts.interface.as_deref(), Some("Final UI"));
        assert_eq!(app.settings.fonts.document.as_deref(), Some("Prose"));
        assert_eq!(app.settings.fonts.monospace.as_deref(), Some("Code"));
        assert_eq!(app.settings.fonts.weight, Weight::Light);
    }
}

#[test]
fn a_jump_marks_the_section_that_holds_the_setting() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::at(directory.path().join("settings.json")).unwrap();
    let mut app = SettingsApp::model(store);
    let _ = app.update(Message::Reveal("shell/chrome_opacity"));
    let _ = app.reveal_route("shell/chrome_opacity");
    let marked = app.navigation.selected.unwrap();
    assert!(
        app.sections(app.page)
            .iter()
            .any(|section| section.route == marked && section.label == "shell-color-shadows")
    );
}

#[test]
fn repeated_reveal_restarts_the_highlight_and_reduced_motion_skips_the_fade() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::at(directory.path().join("settings.json")).unwrap();
    let mut app = SettingsApp::model(store);
    let at = std::time::Instant::now();
    let _ = app.update(Message::Reveal("ai/chat-provider"));
    app.highlight.start(at, false);
    app.highlight
        .advance(at + Duration::from_millis(999), false);
    assert_eq!(app.highlight.opacity(), 1.0);
    app.highlight
        .advance(at + Duration::from_millis(1200), false);
    assert_eq!(app.highlight.opacity(), 0.5);
    app.highlight
        .advance(at + Duration::from_millis(1400), false);
    assert_eq!(app.highlight.opacity(), 0.0);
    assert_eq!(app.highlight.subscription().units(), 0);
    assert_eq!(app.highlighted, Some("ai/chat-provider"));

    let _ = app.update(Message::Reveal("ai/chat-provider"));
    let again = at + Duration::from_secs(2);
    app.highlight.start(again, true);
    app.highlight
        .advance(again + Duration::from_millis(1499), true);
    assert_eq!(app.highlight.opacity(), 1.0);
    app.highlight
        .advance(again + Duration::from_millis(1500), true);
    assert_eq!(app.highlight.opacity(), 0.0);
    assert_eq!(app.highlight.subscription().units(), 0);
}

#[test]
fn removal_waits_for_the_answer() {
    use enzui_core::modal::DismissCause;
    use enzui_widgets::confirm_dialog::ConfirmDialogEvent;
    let directory = tempfile::tempdir().unwrap();
    let store = Store::at(directory.path().join("settings.json")).unwrap();
    let mut app = SettingsApp::model(store);
    let ask = || {
        removal::forget(
            "Home",
            "",
            "opener",
            Message::Menu("forgotten".into(), true),
        )
    };
    let answer = |cause| {
        Message::Removal(removal::Message::Dialog(ConfirmDialogEvent::Resolved(
            cause,
        )))
    };

    let _ = app.update(ask());
    let _ = app.update(answer(DismissCause::CancelAction));
    assert!(app.menu.is_none() && app.removal_dialog().is_none());

    let _ = app.update(ask());
    assert!(app.menu.is_none());
    let _ = app.update(answer(DismissCause::DefaultAction));
    assert_eq!(app.menu.as_deref(), Some("forgotten"));
}

#[test]
fn the_settings_file_decides_light_or_dark() {
    use enzui_core::theme_file::integration::{
        ThemeEvent, ThemeIntegration, ThemeIntegrationConfig,
    };
    let directory = tempfile::tempdir().unwrap();
    let store = Store::at(directory.path().join("settings.json")).unwrap();
    let mut app = SettingsApp::model(store);
    app.themes = Some(ThemeIntegration::boot_with(ThemeIntegrationConfig::from_env()).0);
    let settings = Settings {
        light: true,
        ..Settings::default()
    };
    let _ = app.update(Message::Loaded(app.generation, Ok(settings)));
    assert_eq!(app.theme_mode(), enzui_theme::EnzThemeMode::Light);
    let late = ThemeEvent::OsChanged(Box::new(EnzTheme::dark()));
    let _ = app.update(Message::SharedTheme(Box::new(late)));
    assert_eq!(app.theme_mode(), enzui_theme::EnzThemeMode::Light);
}
