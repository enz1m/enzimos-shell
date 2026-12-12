use super::*;
use enzui_shell::settings::{Metric, QuickAction};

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
            .poll(std::time::Duration::from_secs(2))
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

        use enzui_shell::font_settings::{FontChange, Slot, Weight};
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
fn compose_key_warns_only_when_right_alt_replaces_altgr() {
    use enzui_core::collect::SemanticsCollector;
    use enzui_shell::desktop_preferences::{ComposeKey, OptionKey, SystemKeyboard};
    use iced::advanced::{
        layout::{Limits, Measure as _},
        renderer,
        widget::Tree,
    };
    use iced::{Rectangle, Size};
    use ComposeKey::{Default, Menu, RightAlt, RightCtrl};

    let directory = tempfile::tempdir().unwrap();
    let store = Store::at(directory.path().join("settings.json")).unwrap();
    let mut app = SettingsApp::model(store);
    app.system.sign_in = Some(SystemKeyboard {
        layout: "us".into(),
        model: "pc105".into(),
        ..SystemKeyboard::default()
    });
    let renderer = iced::futures::executor::block_on(<iced::Renderer as renderer::Headless>::new(
        renderer::Settings::default(),
        Some("tiny-skia"),
    ))
    .unwrap();
    let size = Size::new(900.0, 250.0);
    let all = enzui_shell::i18n::tr("shell-compose-key-altgr-note").to_owned();
    let german_only = enzui_shell::tr!(
        "shell-compose-key-altgr-note-some",
        "count" => 1,
        "layouts" => "DE"
    );
    for (layouts, compose, expected) in [
        (&["de"][..], Default, None),
        (&["de"][..], Menu, None),
        (&["de"][..], RightAlt, Some(&all)),
        (&["de"][..], RightCtrl, None),
        (&["fr"][..], Menu, None),
        (&["fr"][..], RightAlt, Some(&all)),
        (&["fr"][..], RightCtrl, None),
        (&["us"][..], RightAlt, None),
        // Compose takes Right Alt from the first layout only.
        (&["us", "de"][..], RightAlt, None),
        (&["de", "us"][..], RightAlt, Some(&all)),
        (&["de", "fr"][..], RightAlt, Some(&german_only)),
        (&["us(intl)"][..], RightAlt, Some(&all)),
    ] {
        let layout_codes: Vec<String> = layouts.iter().map(|layout| (*layout).into()).collect();
        let compose_value = ComposeKey::ALL
            .iter()
            .position(|&key| key == compose)
            .unwrap();
        let preferences = &mut app.settings.compositor;
        preferences.set_layouts(&layout_codes).unwrap();
        preferences
            .set(OptionKey::ComposeKey, compose_value as i32)
            .unwrap();
        let mut row = app.compositor_row(OptionKey::ComposeKey);
        let widget = row.as_widget_mut();
        let mut tree = Tree::new(&*widget);
        let node = widget.measure_snapshot(&mut tree, &renderer, &Limits::new(Size::ZERO, size));
        let mut semantics = SemanticsCollector::new();
        widget.operate(
            &mut tree,
            iced::advanced::Layout::of(&node),
            &Rectangle::with_size(size),
            &renderer,
            &mut semantics,
        );
        let notes = [&all, &german_only];
        let shown = semantics.collected().iter().find_map(|node| {
            let text = &node.semantics;
            [&text.label, &text.description, &text.value]
                .into_iter()
                .flatten()
                .find_map(|value| notes.into_iter().find(|note| *note == value))
        });
        assert_eq!(shown, expected, "layouts: {layouts:?}, compose: {compose:?}");
    }
}

#[test]
fn settings_pages_publish_routable_controls() {
    use enzui_core::collect::SemanticsCollector;
    use iced::advanced::{
        layout::{Limits, Measure as _},
        renderer,
        widget::Tree,
    };
    use iced::{Rectangle, Size};

    let directory = tempfile::tempdir().unwrap();
    let store = Store::at(directory.path().join("settings.json")).unwrap();
    let mut app = SettingsApp::model(store);
    app.layout_preview = true;
    app.wallpaper.supported = true;
    app.system.platform = Some(enzui_shell::platform::Platform::everything());
    let renderer = iced::futures::executor::block_on(<iced::Renderer as renderer::Headless>::new(
        renderer::Settings::default(),
        Some("tiny-skia"),
    ))
    .unwrap();
    let size = Size::new(900.0, 100_000.0);
    let mut failures = Vec::new();
    for category in enzui_shell::settings_catalog::Category::ALL {
        app.page = category;
        let mut page = app.settings_page(&[]);
        let widget = page.as_widget_mut();
        let mut tree = Tree::new(&*widget);
        tree.diff(&mut *widget);
        let node = widget.measure_snapshot(&mut tree, &renderer, &Limits::new(Size::ZERO, size));
        let mut semantics = SemanticsCollector::new();
        widget.operate(
            &mut tree,
            iced::advanced::Layout::of(&node),
            &Rectangle::with_size(size),
            &renderer,
            &mut semantics,
        );
        let anonymous: Vec<_> = semantics
            .collected()
            .iter()
            .filter(|node| node.id.is_none() && node.semantics.advertises_action())
            .map(|node| (node.semantics.role, node.semantics.label.clone()))
            .collect();
        let duplicates = semantics.duplicate_ids();
        if !anonymous.is_empty() || !duplicates.is_empty() {
            failures.push(format!("{category:?}: {anonymous:?} {duplicates:?}"));
        }
    }
    assert!(
        failures.is_empty(),
        "Settings pages published unroutable controls:\n{}",
        failures.join("\n")
    );
}

#[test]
fn settings_window_size_restores_user_geometry_within_work_area() {
    let saved = iced::Size::new(820.0, 610.0);
    let size = iced::Size::new;
    let default = requested_window_size(Some("1024"), Some("768"));
    assert_eq!(initial_window_size(Some(saved), default, None), Some(saved));
    // A smaller work area than the remembered size wins.
    assert_eq!(
        initial_window_size(
            Some(saved),
            requested_window_size(Some("446"), Some("733")),
            work_area_size(Some("446"), Some("733")),
        ),
        Some(size(446.0, 610.0))
    );
    // A size larger than the default comes back only where it fits.
    let large = size(1600.0, 1000.0);
    assert_eq!(
        initial_window_size(Some(large), default, work_area_size(Some("2560"), Some("1392"))),
        Some(large)
    );
    assert_eq!(
        initial_window_size(Some(large), default, work_area_size(Some("1280"), Some("752"))),
        Some(size(1280.0, 752.0))
    );
    // Without a reported work area it stays within the default size.
    assert_eq!(initial_window_size(Some(large), default, None), Some(size(1024.0, 768.0)));
    assert_eq!(initial_window_size(Some(large), None, None), Some(size(1024.0, 768.0)));
    assert_eq!(initial_window_size(Some(saved), None, None), Some(saved));
    assert_eq!(initial_window_size(None, default, None), default);
    assert_eq!(work_area_size(Some("100"), Some("768")), None);
    // A window filling the work area is maximized and is not remembered.
    let area = work_area_size(Some("1440"), Some("852"));
    assert!(fills_work_area(size(1440.0, 852.0), area));
    assert!(!fills_work_area(size(1440.0, 700.0), area));
    assert!(!fills_work_area(size(1440.0, 852.0), None));

    let directory = tempfile::tempdir().unwrap();
    let store = Store::at(directory.path().join("settings.json")).unwrap();
    let mut app = SettingsApp::model(store);
    let id = window::Id::unique();
    let _ = app.update(Message::Opened(id));
    let _ = app.update(Message::WindowResized(id, saved));
    assert_eq!(app.window_size, Some(saved));
    let _ = app.update(Message::WindowResized(id, iced::Size::new(100.0, 100.0)));
    assert_eq!(app.window_size, Some(saved));
    // The compositor reports every mapped window as maximized; a resize still counts.
    let _ = app.update(Message::WindowState(
        enzui_widgets::app_shell::ShellWindowEvent::MaximizedChanged {
            window: id,
            maximized: true,
        },
    ));
    let _ = app.update(Message::WindowResized(id, size(900.0, 640.0)));
    assert_eq!(app.window_size, Some(size(900.0, 640.0)));
}

#[test]
fn refining_search_reuses_unscrolled_results_and_resets_scrolled_results() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::at(directory.path().join("settings.json")).unwrap();
    let mut app = SettingsApp::model(store);
    let initial = app.navigation.scroll_generation;
    let _ = app.update(Message::Filter("dis".into()));
    let results = app.navigation.scroll_generation;
    assert_ne!(results, initial);
    let _ = app.update(Message::Filter("disp".into()));
    assert_eq!(app.navigation.scroll_generation, results);
    app.navigation.scroll.set(iced::Vector::new(0.0, 100.0));
    let _ = app.update(Message::Filter("display".into()));
    let reset = app.navigation.scroll_generation;
    assert_ne!(reset, results);
    assert_eq!(app.navigation.scroll.get().y, 0.0);
    let _ = app.update(Message::Filter(String::new()));
    assert_ne!(app.navigation.scroll_generation, reset);
}

#[test]
fn navigation_history_tracks_pages_sections_search_and_scroll_offsets() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::at(directory.path().join("settings.json")).unwrap();
    let mut app = SettingsApp::model_with_initial_view(store, true, Some("network".into()), None);
    app.system.platform = Some(enzui_shell::platform::Platform::everything());
    assert_eq!(app.page, Page::Network);
    assert!(!app.navigation.can_go_back());
    assert!(!app.navigation.can_go_forward());

    app.navigation.scroll.set(iced::Vector::new(0.0, 240.0));
    let _ = app.update(Message::Filter("display".into()));
    let _ = app.update(Message::Page(Page::Display));
    assert_eq!(app.page, Page::Display);
    assert!(app.navigation.can_go_back());
    assert!(!app.navigation.can_go_forward());

    let _ = app.update(Message::NavigateBack);
    assert_eq!(app.page, Page::Network);
    assert!(app.navigation.can_go_forward());
    assert!(!app.navigation.can_go_back());
    assert_eq!(app.take_restored_scroll(), Some(240.0));

    let _ = app.update(Message::NavigateForward);
    assert_eq!(app.page, Page::Display);
    assert!(app.navigation.can_go_back());
    assert!(!app.navigation.can_go_forward());

    let _ = app.update(Message::Reveal("sound/output"));
    assert_eq!(app.page, Page::Sound);
    let _ = app.update(Message::NavigateBack);
    assert_eq!(app.page, Page::Display);
    assert!(app.navigation.can_go_forward());

    // Navigating to a new page drops the forward branch.
    let _ = app.update(Message::Page(Page::Appearance));
    assert_eq!(app.page, Page::Appearance);
    assert!(!app.navigation.can_go_forward());

    // History is bounded when many pages are visited.
    for index in 0..80 {
        let next = if index % 2 == 0 {
            Page::Display
        } else {
            Page::Sound
        };
        let _ = app.update(Message::Page(next));
    }
    assert!(app.navigation.back.len() <= 64);
}
