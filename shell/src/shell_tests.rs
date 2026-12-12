use super::*;

fn controls_shell() -> Shell {
    let compositor = Compositor::new(PathBuf::from("/usr/bin/true"), "fixture".into()).unwrap();
    let (mut shell, _) = Shell::new(compositor, PathBuf::from("/"));
    shell.control_center = Some(window::Id::unique());
    shell.control_started = true;
    shell.control_size = iced::Size::new(296.0, 180.0);
    shell.control_attachment = enzui_shell::reveal::Attachment::RightFrame;
    shell.control_anchor = Some(iced::Rectangle {
        x: 1350.0,
        y: 4.0,
        width: 80.0,
        height: 28.0,
    });
    shell
}
#[test]
fn expanding_controls_keeps_the_reserved_window_size() {
    use enzui_shell::{control_layout::Shape, settings::QuickAction};

    let mut shell = controls_shell();
    shell.control_visible = true;
    shell.system.network.ethernet_present = true;
    shell.system.bluetooth = Some(true);
    let layout = std::sync::Arc::make_mut(&mut shell.desired_settings.controls);
    layout.set_shape(QuickAction::Network, Shape::Triple);
    layout.set_shape(QuickAction::Bluetooth, Shape::Wide);
    let reserve = |shell: &Shell| {
        shell
            .control_content()
            .reserved_height(376.0, 44.0, 16.0, 0.0)
    };
    let expected = reserve(&shell);
    let size = shell.control_size;
    for (action, open) in [
        (QuickAction::Network, true),
        (QuickAction::Network, false),
        (QuickAction::Bluetooth, true),
        (QuickAction::Bluetooth, false),
    ] {
        let _ = shell.update_chrome(Message::ControlDetails(Some(action)));
        assert_eq!(shell.control_details_open, open);
        assert!(!shell.control_placing);
        assert_eq!(shell.control_size, size);
        assert_eq!(reserve(&shell), expected);
    }

    shell.control_details = None;
    let id = shell.control_center.unwrap();
    let key = shell.control_body_key();
    let measured = iced::Size::new(shell.control_body_width(), 300.0);
    shell.control_body = Some((key, measured));
    shell.control_body_pending = Some((id, key));
    let _ = shell.update_chrome(Message::ControlBodyMeasured(id, key, Some(measured)));
    assert!(!shell.control_placing);
}

#[test]
fn control_disclosures_switch_without_activating_the_other_tiles_primary_action() {
    use enzui_core::collect::SemanticsCollector;
    use enzui_shell::{
        control_layout,
        settings::{Change, QuickAction},
    };
    use iced::advanced::{
        layout::{Limits, Measure as _},
        renderer,
        shell::{Bus, Shell as EventShell, Waker},
        widget::{Id, Tree},
    };
    use iced::{Event, Point, Rectangle, Size, mouse};
    use std::sync::Arc;

    let mut shell = controls_shell();
    shell.control_visible = true;
    shell.system.network.ethernet_present = true;
    shell.system.bluetooth = Some(true);
    shell.system.system_writes = true;
    shell.desired_settings.quick_actions = 0;
    let mut controls = control_layout::Layout::default();
    for action in [QuickAction::Network, QuickAction::Bluetooth] {
        shell
            .desired_settings
            .preview(Change::QuickAction(action, true))
            .unwrap();
        controls.set_shape(action, control_layout::Shape::Triple);
    }
    shell.desired_settings.controls = Arc::new(controls);
    let _ = shell.update_chrome(Message::ControlDetails(Some(QuickAction::Network)));

    let renderer = iced::futures::executor::block_on(<iced::Renderer as renderer::Headless>::new(
        renderer::Settings::default(),
        Some("tiny-skia"),
    ))
    .unwrap();
    let size = Size::new(260.0, 800.0);
    let viewport = Rectangle::with_size(size);
    for target in [QuickAction::Bluetooth, QuickAction::Network] {
        let message = {
            let mut controls = control_center::controls(&shell);
            let widget = controls.as_widget_mut();
            let mut tree = Tree::new(&*widget);
            tree.diff(&mut *widget);
            let node =
                widget.measure_snapshot(&mut tree, &renderer, &Limits::new(Size::ZERO, size));
            let layout = iced::advanced::Layout::of(&node);
            let mut semantics = SemanticsCollector::new();
            widget.operate(&mut tree, layout, &viewport, &renderer, &mut semantics);
            let control = |part| {
                let id = Id::from(format!("control-{}-{part}", target.key()));
                semantics
                    .collected()
                    .iter()
                    .find(|node| node.id.as_ref() == Some(&id))
                    .unwrap()
            };
            let disclosure = control("details");
            assert!(!disclosure.semantics.disabled && disclosure.semantics.supports_default_action);
            let primary = control("primary");
            assert!(primary.semantics.disabled && !primary.semantics.supports_default_action);

            let mut click = |point: Point, viewport: Rectangle| {
                let mut bus = Bus::new();
                let window = window::Headless;
                for event in [
                    mouse::Event::ButtonPressed(mouse::Button::Left),
                    mouse::Event::ButtonReleased(mouse::Button::Left),
                ] {
                    widget.update(
                        &mut tree,
                        &Event::Mouse(event),
                        layout,
                        mouse::Cursor::Available(point),
                        &renderer,
                        &mut EventShell::new(&window, Waker::noop(), &mut bus),
                        &viewport,
                    );
                }
                bus.drain_messages().collect::<Vec<_>>()
            };
            let center = disclosure.bounds.center();
            let clipped = Rectangle {
                width: center.x - 1.0,
                ..viewport
            };
            assert!(click(center, clipped).is_empty());
            assert!(click(primary.bounds.center(), viewport).is_empty());
            let mut messages = click(center, viewport).into_iter();
            let message = messages.next().unwrap();
            assert!(matches!(message, Message::ControlDetails(Some(action)) if action == target));
            assert!(messages.next().is_none());
            message
        };
        let _ = shell.update_chrome(message);
        assert_eq!(shell.control_details, Some(target));
        assert!(shell.control_details_open);
    }
}

#[test]
fn bar_launcher_press_and_release_closes_the_open_surface() {
    let mut shell = controls_shell();
    shell.search.configured = true;
    shell.search.showing = true;
    shell.bar_busy = false;
    let _ = shell.update(Message::DismissBarRegions);
    assert!(shell.search.showing);
    let _ = shell.update(Message::ShowLauncher);
    assert!(!shell.search.showing);
    let _ = shell.update(Message::ShowLauncher);
    assert!(shell.search.showing);

    shell.search.configured = false;
    shell.launcher_opening = true;
    let generation = shell.launcher_generation;
    let prepared = |generation| {
        Message::LauncherPrepared(
            generation,
            Ok((
                ControlGeometry {
                    width: 640.0,
                    height: 500.0,
                    output: String::new(),
                    attachment: Default::default(),
                },
                vec![shell_chrome::LauncherApp {
                    app: enzui_shell::catalog::APPS[0],
                    installed: true,
                    icon: None,
                }],
            )),
        )
    };
    let _ = shell.update(prepared(generation.wrapping_sub(1)));
    assert!(shell.launcher_apps.is_empty());
    assert!(shell.launcher.is_none());
    let _ = shell.update(prepared(generation));
    assert!(shell.launcher_apps[0].installed);
    assert!(shell.launcher.is_some());
    let _ = shell.update(Message::ShowLauncher);
    assert!(shell.launcher.is_none());
}

#[test]
fn shell_behaviour() {
    {
        let mut shell = controls_shell();
        shell.control_visible = true;
        let id = shell.control_center.unwrap();
        let _ = shell.queue_panel_action(id, Message::ShowPower);
        let serial = shell.panel_action_serial;
        // A bar click can move native focus before its queued handoff runs.
        let _ = shell.update(Message::Window(id, window::Event::Unfocused));
        let _ = shell.update(Message::ControlsHidden(id));
        assert_eq!(shell.control_center, Some(id));
        assert!(shell.control_started);
        let _ = shell.update(Message::PanelActionReady(
            serial,
            Box::new(Message::ShowPower),
        ));
        assert!(shell.power_menu);
        let _ = shell.update(Message::PanelActionReady(
            serial,
            Box::new(Message::ShowPower),
        ));
        assert!(shell.power_menu);
        let mut shell = controls_shell();
        shell.control_visible = true;
        let id = shell.control_center.unwrap();
        let _ = shell.queue_panel_action(id, Message::ShowPower);
        let serial = shell.panel_action_serial;
        let _ = shell.update(Message::ControlsHidden(id));
        let _ = shell.close_controls_for_panel();
        let _ = shell.update(Message::PanelActionReady(
            serial,
            Box::new(Message::ShowPower),
        ));
        assert!(!shell.power_menu);
        let mut shell = controls_shell();
        shell.control_visible = true;
        let _ = shell.update(Message::SettingsPage("phone"));
        assert!(
            !shell.control_visible,
            "Settings must not open behind the quick controls"
        );
        assert!(
            shell
                .panel_action
                .as_ref()
                .is_some_and(|(_, _, action)| matches!(
                    action.as_ref(),
                    Message::SettingsPage("phone")
                ))
        );
    }
    {
        use enzui_core::menu_model::EntryId;
        use enzui_shell::settings::QuickAction;
        let compositor = Compositor::new(PathBuf::from("/usr/bin/true"), "fixture".into()).unwrap();
        let (mut shell, _) = Shell::new(compositor, PathBuf::from("/"));
        shell.snapshot = Some(Snapshot {
            workspace: 3,
            tiling: true,
            keyboard_layout: None,
            keyboard: None,
        });
        shell.desired_settings.tiling = Some(false);
        shell.desired_settings.desktop_tiling = std::collections::BTreeMap::from([(3, true)]);
        let rows = control_center::TileMenu::rows(&shell, QuickAction::Tiling).unwrap();
        let checked = |id: &str| {
            rows.entry(&EntryId::new(id))
                .unwrap()
                .check_state()
                .is_checked()
        };
        assert!(checked("desktop-tile") && !checked("desktop-float"));
        assert!(checked("default-float") && !checked("default-tile"));
        assert!(
            rows.entry(&EntryId::new("desktop-default"))
                .unwrap()
                .is_enabled()
        );
        assert!(control_center::TileMenu::rows(&shell, QuickAction::Volume).is_none());
        let message = |shell: &Shell, id: &str| {
            control_center::TileMenu::message(shell, QuickAction::Tiling, &EntryId::new(id))
        };
        assert!(matches!(
            message(&shell, "default-tile"),
            Some(Message::TilingDefault(true))
        ));
        assert!(matches!(
            message(&shell, "desktop-float"),
            Some(Message::Tiling(false))
        ));
        assert!(matches!(
            message(&shell, "desktop-default"),
            Some(Message::TilingFollowDefault)
        ));
        assert!(message(&shell, "default-rule").is_none());
        shell.settings_save_busy = true;
        let _ = shell.update(Message::Tiling(false));
        let _ = shell.update(Message::TilingDefault(true));
        let _ = shell.update(Message::TilingFollowDefault);
        assert!(matches!(
            shell.settings_queue.front(),
            Some(SettingChange::DesktopTiling(3, Some(false)))
        ));
        assert!(matches!(
            shell.settings_queue.get(1),
            Some(SettingChange::Tiling(true))
        ));
        assert!(matches!(
            shell.settings_queue.get(2),
            Some(SettingChange::DesktopTiling(3, None))
        ));
        shell.desired_settings.desktop_tiling.clear();
        assert!(message(&shell, "desktop-default").is_none());
        let _ = shell.update(Message::ControlMenuOpen(
            QuickAction::Tiling,
            iced::Point::new(40.0, 50.0),
        ));
        assert!(shell.control_menu.is_some());
        let _ = shell.update(Message::ControlMenu(
            enzui_widgets::context_menu_host::ContextMenuEvent::Dismissed(
                enzui_core::menu_model::CloseCause::Escape,
            ),
        ));
        assert!(shell.control_menu.is_none());
        let _ = shell.update(Message::ControlMenuOpen(
            QuickAction::Volume,
            iced::Point::new(40.0, 50.0),
        ));
        assert!(shell.control_menu.is_none());
    }
    {
        let compositor = Compositor::new(PathBuf::from("/usr/bin/true"), "fixture".into()).unwrap();
        let (mut shell, _) = Shell::new(compositor, PathBuf::from("/"));
        shell.chrome_styled = true;
        shell.settings_generation = 3;
        shell.desired_settings.bar = BarEdge::Bottom;
        shell.light = true;
        let _ = shell.update(Message::SettingsLoaded(2, Ok(Settings::default())));
        assert!(shell.light);
        assert_eq!(shell.desired_settings.bar, BarEdge::Bottom);
        let _ = shell.update(Message::BarApplied(
            BarEdge::Bottom,
            Metrics::default(),
            Ok(ControlGeometry {
                width: 1440.0,
                height: 36.0,
                output: "TEST".into(),
                attachment: Default::default(),
            }),
        ));
        assert_eq!(shell.bar, BarEdge::Bottom);
        assert!(shell.frame_appearance.borrow().bottom);
        shell.theme_document = std::sync::Arc::new(enzui_core::theme_file::ThemeDocument::empty());
        let mut preferences = Settings::default();
        preferences.fonts.interface = Some("Desktop Interface".into());
        preferences.fonts.weight = enzui_shell::font_settings::Weight::Light;
        let _ = shell.update(Message::SettingsLoaded(3, Ok(preferences)));
        let _ = shell.update(Message::SettingsLoaded(2, Ok(Settings::default())));
        let theme = shell.base_tokens();
        assert_eq!(
            theme.font_catalog.family(enzui_theme::FontRole::Ui),
            &enzui_theme::FontFamily::Named("Desktop Interface".into())
        );
        assert_eq!(theme.typography.weight_regular, 300);
        shell.settings_read_busy = true;
        let _ = shell.update(Message::SettingsChanged);
        assert!(shell.settings_reread);
        let mut black = shell.desired_settings.clone();
        black.light = true;
        black.chrome.color = enzui_shell::chrome_style::ChromeColor::Custom(0x000000);
        black.chrome.opacity = 80;
        let _ = shell.update(Message::SettingsLoaded(3, Ok(black)));
        assert!(!shell.settings_reread);
        let theme = shell.base_tokens();
        assert_eq!(
            (theme.palette.surface.r, theme.palette.surface.a),
            (0.0, 0.8)
        );
        assert!(enzui_shell::chrome_style::is_light(theme.palette.text));
        let frame = *shell.frame_appearance.borrow();
        assert_eq!(
            (frame.surface, frame.light, frame.transparency),
            (Some([0, 0, 0]), false, 20)
        );
    }
    {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let _runtime = runtime.enter();
        let compositor = Compositor::new(PathBuf::from("/usr/bin/true"), "fixture".into()).unwrap();
        let (mut shell, _) = Shell::new(compositor, PathBuf::from("/"));
        assert_eq!(shell.frame_appearance.borrow().hidden, 100);
        shell.chrome_styled = false;
        shell.update_frame();
        assert!(!shell.chrome_shown());
        assert_eq!(shell.frame_appearance.borrow().hidden, 100);
        let saved = Settings::default();
        let metrics = saved.effective_metrics();
        assert!(metrics.islands.is_some() && shell.metrics.islands.is_none());
        let generation = shell.settings_generation;
        let _ = shell.update(Message::SettingsLoaded(generation, Ok(saved)));
        assert!(!shell.chrome_shown());
        assert_eq!(shell.frame_appearance.borrow().hidden, 100);
        let _ = shell.update(Message::BarApplied(
            BarEdge::Top,
            metrics,
            Ok(ControlGeometry {
                width: 1440.0,
                height: 50.0,
                output: "TEST".into(),
                attachment: Default::default(),
            }),
        ));
        assert!(shell.frame_fade.is_some_and(|(_, out)| !out));
        shell.frame_fade = None;
        shell.update_frame();
        assert!(shell.chrome_shown());
        let frame = *shell.frame_appearance.borrow();
        assert_eq!((frame.hidden, frame.metrics.islands), (0, metrics.islands));
        shell.bar_ready = false;
        assert!(shell.chrome_shown());
        shell.bar_ready = true;
        use enzui_shell::compositor::OutputChange;
        let placed = |shell: &mut Shell, width: f32| {
            let _ = shell.update(Message::BarApplied(
                BarEdge::Top,
                metrics,
                Ok(ControlGeometry {
                    width,
                    height: 50.0,
                    output: "TEST".into(),
                    attachment: Default::default(),
                }),
            ));
        };
        let _ = shell.update(Message::OutputsChecked(OutputChange::Reflow));
        assert!(shell.bar_busy && shell.chrome_shown());
        let _ = shell.update(Message::OutputsChecked(OutputChange::Reflow));
        placed(&mut shell, 1805.0);
        assert_eq!(shell.bar_size, iced::Size::new(1805.0, 50.0));
        assert!(shell.bar_busy && shell.chrome_shown());
        placed(&mut shell, 1504.0);
        assert!(!shell.bar_busy && shell.chrome_shown());
        assert_eq!(shell.bar_size, iced::Size::new(1504.0, 50.0));
        assert!(shell.frame_fade.is_none());
        assert_eq!(shell.frame_appearance.borrow().hidden, 0);
        // Before its saved style is in place, a starting shell leaves the
        // rescale to its first placement, which must not use the default style.
        shell.chrome_styled = false;
        let _ = shell.update(Message::OutputsChecked(OutputChange::Reflow));
        assert!(!shell.bar_busy);
    }
    {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let _runtime = runtime.enter();
        use enzui_shell::commands::Command;
        use enzui_shell::compositor::OutputChange;
        let compositor = Compositor::new(PathBuf::from("/usr/bin/true"), "fixture".into()).unwrap();
        let (mut shell, _) = Shell::new(compositor, PathBuf::from("/"));
        let metrics = Settings::default().effective_metrics();
        shell.desired_settings = Settings::default();
        shell.metrics = metrics;
        shell.chrome_styled = true;
        shell.bar_ready = true;
        shell.frame_fade = None;
        assert!(shell.chrome_shown());
        let placed = |shell: &mut Shell, result: Result<f32, &str>| {
            let _ = shell.update(Message::BarApplied(
                BarEdge::Top,
                metrics,
                result
                    .map(|width| ControlGeometry {
                        width,
                        height: 50.0,
                        output: "TEST".into(),
                        attachment: Default::default(),
                    })
                    .map_err(String::from),
            ));
        };
        let generation = |shell: &Shell| shell.rescale_hold.unwrap().generation;
        let shown_after_fade = |shell: &mut Shell| {
            assert!(shell.rescale_hold.is_none());
            assert!(shell.frame_fade.is_some_and(|(_, out)| !out));
            shell.frame_fade = None;
            shell.update_frame();
            assert!(shell.chrome_shown());
            assert_eq!(shell.frame_appearance.borrow().hidden, 0);
        };

        let _ = shell.update(Message::Command(Command::OutputRescaling));
        assert!(!shell.chrome_shown());
        assert!(shell.frame_fade.is_some_and(|(_, out)| out));
        assert_eq!(shell.frame_appearance.borrow().hidden, 100);
        let first = generation(&shell);
        let _ = shell.update(Message::OutputsChecked(OutputChange::Reflow));
        assert!(!shell.bar_busy && !shell.chrome_shown());
        let _ = shell.update(Message::Command(Command::OutputRescaled));
        assert!(shell.rescale_hold.unwrap().applied.is_some());
        let _ = shell.update(Message::RescaleChecked(
            first,
            OutputChange::Reflow,
            false,
        ));
        assert!(!shell.bar_busy && !shell.chrome_shown());
        let _ = shell.update(Message::RescaleChecked(first, OutputChange::Reflow, true));
        assert!(shell.bar_busy && shell.rescale_hold.unwrap().placing);
        assert!(!shell.chrome_shown());
        let _ = shell.update(Message::OutputsChecked(OutputChange::Reflow));
        placed(&mut shell, Ok(1504.0));
        assert!(shell.bar_busy && shell.rescale_hold.is_some() && !shell.chrome_shown());
        placed(&mut shell, Ok(1805.0));
        assert_eq!(shell.bar_size, iced::Size::new(1805.0, 50.0));
        shown_after_fade(&mut shell);

        // Overlap announcements to exercise ownership by the latest request.
        let _ = shell.update(Message::Command(Command::OutputRescaling));
        let older = generation(&shell);
        let _ = shell.update(Message::Command(Command::OutputRescaled));
        let _ = shell.update(Message::RescaleChecked(older, OutputChange::Reflow, true));
        assert!(shell.bar_busy);
        let _ = shell.update(Message::Command(Command::OutputRescaling));
        let newer = generation(&shell);
        assert_ne!(older, newer);
        assert!(shell.rescale_hold.unwrap().applied.is_none());
        let _ = shell.update(Message::RescaleChecked(older, OutputChange::Reflow, true));
        let _ = shell.update(Message::RescaleLimit(older));
        placed(&mut shell, Ok(1504.0));
        assert!(shell.rescale_hold.is_some_and(|hold| !hold.placing));
        assert!(!shell.chrome_shown());
        let _ = shell.update(Message::Command(Command::OutputRescaled));
        let _ = shell.update(Message::RescaleChecked(newer, OutputChange::Reflow, true));
        placed(&mut shell, Ok(1504.0));
        shown_after_fade(&mut shell);

        let _ = shell.update(Message::Command(Command::OutputRescaling));
        let failed = generation(&shell);
        let _ = shell.update(Message::Command(Command::OutputRescaled));
        let _ = shell.update(Message::RescaleChecked(failed, OutputChange::Same, true));
        assert!(shell.bar_busy && !shell.chrome_shown());
        placed(&mut shell, Err("rejected"));
        shown_after_fade(&mut shell);

        let _ = shell.update(Message::Command(Command::OutputRescaling));
        let lost = generation(&shell);
        let _ = shell.update(Message::RescaleLimit(lost));
        assert!(shell.bar_busy);
        shown_after_fade(&mut shell);
        placed(&mut shell, Ok(1504.0));
        assert!(shell.chrome_shown() && !shell.bar_busy);
        let _ = shell.update(Message::Command(Command::OutputRescaled));
        assert!(shell.rescale_hold.is_none() && shell.chrome_shown());
    }
    {
        for request in [false, true] {
            let mut shell = controls_shell();
            let id = window::Id::unique();
            shell.dock.window = Some(id);
            shell.desired_settings.dock.enabled = true;
            shell.pending_surface_requests.insert(id);
            let task = if request {
                shell.update_windows(Message::Window(id, window::Event::CloseRequested))
            } else {
                shell.close_input_window(id)
            };
            assert!(task.units() > 0);
            assert!(shell.dock.window.is_none());
            assert!(!shell.pending_surface_requests.contains(&id));
            assert!(!shell.desired_settings.dock.enabled);
        }
    }
}

#[test]
fn assistant_focus_loss_respects_preference_and_pin() {
    let mut shell = controls_shell();
    let id = window::Id::unique();
    for (close_on_blur, pinned, should_remain_open) in [
        (true, false, false),
        (true, true, true),
        (false, false, true),
    ] {
        shell.desired_settings.assistant_close_on_blur = close_on_blur;
        shell.desired_settings.assistant_pinned = pinned;
        shell.assistant.panel = Some(assistant::Pane {
            window: id,
            geometry: Default::default(),
            visible: true,
            started: true,
        });

        let _ = shell.assistant_window_event(id, &window::Event::Unfocused);
        assert_eq!(
            shell.assistant.panel.as_ref().unwrap().visible,
            should_remain_open
        );
        let _ = shell.assistant_window_event(id, &window::Event::Focused);
        assert_eq!(
            shell.assistant.panel.as_ref().unwrap().visible,
            should_remain_open
        );
        let _ = shell.assistant_window_event(id, &window::Event::CloseRequested);
        assert!(!shell.assistant.panel.as_ref().unwrap().visible);
    }
}

#[test]
fn desktop_preferences_wait_for_the_saved_settings() {
    let compositor = Compositor::new(PathBuf::from("/usr/bin/true"), "fixture".into()).unwrap();
    let (mut shell, _) = Shell::new(compositor, PathBuf::from("/"));
    // A restarted Shell must not replace the running keymap with default layouts.
    shell.settings_read = false;
    let _ = shell.sync_desktop_preferences();
    assert!(!shell.preferences_busy);
    let mut saved = Settings::default();
    saved
        .compositor
        .set_layouts(&["us".into(), "de".into()])
        .unwrap();
    let generation = shell.settings_generation;
    let _ = shell.update(Message::SettingsLoaded(generation, Ok(saved)));
    assert!(shell.settings_read);
    assert!(shell.preferences_busy);
}

#[test]
fn privacy_indicators_stay_on_a_bar_without_control_center() {
    let compositor = Compositor::new(PathBuf::from("/usr/bin/true"), "fixture".into()).unwrap();
    let (mut shell, _) = Shell::new(compositor, PathBuf::from("/"));
    let shown = |shell: &Shell| {
        shell
            .bar_island_keys()
            .iter()
            .any(|key| key == "builtin.capture-status")
    };
    shell.desired_settings.layout = std::sync::Arc::default();
    shell.privacy.microphone.insert("Recorder".into());
    assert!(!shown(&shell));
    std::sync::Arc::make_mut(&mut shell.desired_settings.layout)
        .set_enabled("builtin.controls", false)
        .unwrap();
    assert!(shown(&shell));
    assert!(
        shell
            .bar_zone(enzui_shell::bar_layout::Section::End, true)
            .is_some()
    );
    shell.privacy.microphone.clear();
    assert!(!shown(&shell));
}

#[test]
fn bar_offers_the_assistant_only_while_it_is_enabled() {
    use enzui_shell::bar_layout::{BarLayout, Section};

    let ids = |layout: &BarLayout| {
        layout
            .items(Section::End)
            .iter()
            .map(|item| item.id().to_owned())
            .collect::<Vec<_>>()
    };
    let layout = BarLayout::default().with_notifications().with_assistant();
    assert_eq!(
        ids(&layout),
        [
            "builtin.assistant",
            "builtin.notifications",
            "builtin.controls"
        ]
    );
    let mut hidden = layout.clone();
    hidden.set_enabled("builtin.assistant", false).unwrap();
    assert_eq!(hidden.clone().with_assistant(), hidden);
    let mut bare = BarLayout::default();
    bare.move_before(&["builtin.controls"], Section::Start, None)
        .unwrap();
    assert_eq!(
        bare.with_assistant().section_of("builtin.assistant"),
        Some(Section::Start)
    );

    let compositor = Compositor::new(PathBuf::from("/usr/bin/true"), "fixture".into()).unwrap();
    let (mut shell, _) = Shell::new(compositor, PathBuf::from("/"));
    shell.desired_settings.layout = std::sync::Arc::new(layout);
    let offered = |shell: &Shell| {
        (
            shell
                .bar_island_keys()
                .iter()
                .any(|key| key == "builtin.assistant"),
            shell.bar_item("builtin.assistant", true).is_some(),
        )
    };
    // The button floats in its corner by default, so the bar leaves it out.
    shell.desired_settings.assistant_enabled = true;
    assert!(!offered(&shell).0);
    shell.desired_settings.assistant_corner_hover = false;
    assert_eq!(offered(&shell), (true, true));
    shell.desired_settings.assistant_enabled = false;
    assert_eq!(offered(&shell), (false, false));
}

#[test]
fn secondary_presses_open_details_on_tiles_without_a_disclosure() {
    use enzui_core::collect::SemanticsCollector;
    use enzui_shell::{
        control_layout,
        settings::{Change, QuickAction},
    };
    use iced::advanced::{
        layout::{Limits, Measure as _},
        renderer,
        shell::{Bus, Shell as EventShell, Waker},
        widget::{Id, Tree, operation::focusable},
    };
    use iced::{Event, Point, Rectangle, Size, Vector, keyboard, mouse, touch};
    use std::{sync::Arc, time::Instant};

    let mut shell = controls_shell();
    shell.control_visible = true;
    shell.system.bluetooth = Some(true);
    shell.system.system_writes = true;
    shell.desired_settings.quick_actions = 0;
    let mut controls = control_layout::Layout::default();
    for action in [QuickAction::Bluetooth, QuickAction::Dnd] {
        shell
            .desired_settings
            .preview(Change::QuickAction(action, true))
            .unwrap();
    }
    controls.set_shape(QuickAction::Bluetooth, control_layout::Shape::Pill);
    controls.set_shape(QuickAction::Dnd, control_layout::Shape::Compact);
    shell.desired_settings.controls = Arc::new(controls);
    assert!(control_center::has_details(&shell, QuickAction::Bluetooth));
    assert!(!control_center::has_details(&shell, QuickAction::Dnd));

    let renderer = iced::futures::executor::block_on(<iced::Renderer as renderer::Headless>::new(
        renderer::Settings::default(),
        Some("tiny-skia"),
    ))
    .unwrap();
    let size = Size::new(260.0, 800.0);
    let viewport = Rectangle::with_size(size);
    let mut controls = control_center::controls(&shell);
    let widget = controls.as_widget_mut();
    let mut tree = Tree::new(&*widget);
    tree.diff(&mut *widget);
    let node = widget.measure_snapshot(&mut tree, &renderer, &Limits::new(Size::ZERO, size));
    let layout = iced::advanced::Layout::of(&node);
    let mut semantics = SemanticsCollector::new();
    widget.operate(&mut tree, layout, &viewport, &renderer, &mut semantics);
    let node = |id: &str| {
        let id = Id::from(id.to_owned());
        semantics
            .collected()
            .iter()
            .find(|node| node.id.as_ref() == Some(&id))
            .cloned()
    };
    let bluetooth = node("control-bluetooth-primary").unwrap().bounds.center();
    let dnd = node("control-dnd-primary").unwrap().bounds.center();
    assert!(node("control-bluetooth-details").is_none());
    let secondary = node("control-bluetooth-secondary").unwrap();
    assert!(secondary.semantics.supports_context_menu);
    assert!(node("control-dnd-secondary").is_none());

    type Tile<'a> = dyn iced::advanced::Widget<Message, iced::Theme, iced::Renderer> + 'a;
    let send = |widget: &mut Tile<'_>, tree: &mut Tree, events: &[Event], point: Point| {
        let mut bus = Bus::new();
        let window = window::Headless;
        for event in events {
            widget.update(
                tree,
                event,
                layout,
                mouse::Cursor::Available(point),
                &renderer,
                &mut EventShell::new(&window, Waker::noop(), &mut bus),
                &viewport,
            );
        }
        bus.drain_messages().collect::<Vec<_>>()
    };
    let opens_details = |messages: &[Message]| {
        matches!(
            messages,
            [Message::ControlDetails(Some(QuickAction::Bluetooth))]
        )
    };
    let later = || {
        Event::Window(window::Event::RedrawRequested(
            Instant::now()
                + enzui_shell::secondary_press::HOLD
                + std::time::Duration::from_millis(50),
        ))
    };
    let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
    let finger = touch::Finger(7);

    let right = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right));
    assert!(opens_details(&send(
        widget,
        &mut tree,
        std::slice::from_ref(&right),
        bluetooth
    )));
    assert!(send(widget, &mut tree, &[right], dnd).is_empty());

    let held = send(
        widget,
        &mut tree,
        &[press.clone(), later(), release.clone()],
        bluetooth,
    );
    assert!(
        opens_details(&held),
        "{:?}",
        held.iter().map(|m| format!("{m:?}")).collect::<Vec<_>>()
    );
    let tap = send(
        widget,
        &mut tree,
        &[press.clone(), release.clone()],
        bluetooth,
    );
    assert!(!tap.is_empty() && !opens_details(&tap));
    let held_dnd = send(widget, &mut tree, &[press, later(), release], dnd);
    assert!(
        !held_dnd
            .iter()
            .any(|message| matches!(message, Message::ControlDetails(_)))
    );

    let lifted = Event::Touch(touch::Event::FingerLifted {
        id: finger,
        position: bluetooth,
    });
    assert!(opens_details(&send(
        widget,
        &mut tree,
        &[
            Event::Touch(touch::Event::FingerPressed {
                id: finger,
                position: bluetooth,
            }),
            later(),
            lifted.clone(),
        ],
        bluetooth,
    )));
    let moved = bluetooth + Vector::new(enzui_shell::secondary_press::MOVE_TOLERANCE + 4.0, 0.0);
    let scrolled = send(
        widget,
        &mut tree,
        &[
            Event::Touch(touch::Event::FingerPressed {
                id: finger,
                position: bluetooth,
            }),
            Event::Touch(touch::Event::FingerMoved {
                id: finger,
                position: moved,
            }),
            later(),
            lifted,
        ],
        bluetooth,
    );
    assert!(!opens_details(&scrolled));

    let shift_f10 = Event::Keyboard(keyboard::Event::KeyPressed {
        key: keyboard::Key::Named(keyboard::key::Named::F10),
        modified_key: keyboard::Key::Named(keyboard::key::Named::F10),
        physical_key: keyboard::key::Physical::Code(keyboard::key::Code::F10),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::SHIFT,
        text: None,
        repeat: false,
    });
    assert!(
        send(
            widget,
            &mut tree,
            std::slice::from_ref(&shift_f10),
            bluetooth
        )
        .is_empty()
    );
    let mut focus = focusable::focus::<()>(Id::from("control-bluetooth-primary".to_owned()));
    widget.operate(&mut tree, layout, &viewport, &renderer, &mut focus);
    assert!(opens_details(&send(
        widget,
        &mut tree,
        &[shift_f10],
        bluetooth
    )));
    drop(controls);

    let _ = shell.update_chrome(Message::ControlDetails(Some(QuickAction::Bluetooth)));
    assert_eq!(shell.control_details, Some(QuickAction::Bluetooth));
    assert!(shell.control_details_open);
    let _ = shell.update_chrome(Message::ControlDetails(Some(QuickAction::Dnd)));
    assert_eq!(shell.control_details, Some(QuickAction::Bluetooth));
}

#[test]
fn details_stay_keyboard_reachable_while_a_tile_cannot_toggle() {
    use enzui_core::collect::SemanticsCollector;
    use enzui_shell::{
        control_layout,
        settings::{Change, QuickAction},
    };
    use iced::advanced::{
        layout::{Limits, Measure as _},
        renderer,
        shell::{Bus, Shell as EventShell, Waker},
        widget::{Id, Tree, operation::focusable},
    };
    use iced::{Event, Rectangle, Size, keyboard, mouse};
    use std::sync::Arc;

    let mut shell = controls_shell();
    shell.control_visible = true;
    shell.system.bluetooth = Some(true);
    shell.system.system_writes = false;
    shell.desired_settings.quick_actions = 0;
    shell
        .desired_settings
        .preview(Change::QuickAction(QuickAction::Bluetooth, true))
        .unwrap();
    let mut controls = control_layout::Layout::default();
    controls.set_shape(QuickAction::Bluetooth, control_layout::Shape::Compact);
    shell.desired_settings.controls = Arc::new(controls);

    let renderer = iced::futures::executor::block_on(<iced::Renderer as renderer::Headless>::new(
        renderer::Settings::default(),
        Some("tiny-skia"),
    ))
    .unwrap();
    let size = Size::new(260.0, 800.0);
    let viewport = Rectangle::with_size(size);
    let mut controls = control_center::controls(&shell);
    let widget = controls.as_widget_mut();
    let mut tree = Tree::new(&*widget);
    tree.diff(&mut *widget);
    let node = widget.measure_snapshot(&mut tree, &renderer, &Limits::new(Size::ZERO, size));
    let layout = iced::advanced::Layout::of(&node);
    let mut semantics = SemanticsCollector::new();
    widget.operate(&mut tree, layout, &viewport, &renderer, &mut semantics);
    let id = Id::from("control-bluetooth-primary".to_owned());
    let primary = semantics
        .collected()
        .iter()
        .find(|node| node.id.as_ref() == Some(&id))
        .unwrap();
    assert!(primary.semantics.disabled);

    let mut focus = focusable::focus::<()>(id);
    widget.operate(&mut tree, layout, &viewport, &renderer, &mut focus);
    let mut bus = Bus::new();
    let window = window::Headless;
    widget.update(
        &mut tree,
        &Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::ContextMenu),
            modified_key: keyboard::Key::Named(keyboard::key::Named::ContextMenu),
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::ContextMenu),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        }),
        layout,
        mouse::Cursor::Unavailable,
        &renderer,
        &mut EventShell::new(&window, Waker::noop(), &mut bus),
        &viewport,
    );
    let messages: Vec<_> = bus.drain_messages().collect();
    assert!(matches!(
        messages.as_slice(),
        [Message::ControlDetails(Some(QuickAction::Bluetooth))]
    ));
}

#[test]
fn every_capture_source_hides_the_clipboard_preview() {
    let compositor = Compositor::new(PathBuf::from("/usr/bin/true"), "fixture".into()).unwrap();
    let (mut shell, _) = Shell::new(compositor, PathBuf::from("/"));
    shell.remote_sharing = None;
    assert!(!shell.screen_may_be_seen());
    // A portal stream before its app connects, then while frames flow.
    shell.privacy.screen_offered = true;
    assert!(shell.screen_may_be_seen());
    shell.privacy.screen_offered = false;
    shell.privacy.screen.insert("Browser".into());
    assert!(shell.screen_may_be_seen());
    shell.privacy.screen.clear();
    // The Shell's own recording, from the request until it ends.
    shell.recording_start = Some(false);
    assert!(shell.screen_may_be_seen());
    shell.recording_start = None;
    shell.compositor_capture = true;
    assert!(shell.screen_may_be_seen());
    shell.compositor_capture = false;
    shell.remote_sharing = Some(enzui_shell::remote_access::SharingGrant::ViewOnly);
    assert!(shell.screen_may_be_seen());
}

#[test]
fn assistant_corner_contacts_are_ignored_while_the_corner_is_off() {
    use enzui_shell::commands::EdgeContact;
    let compositor = Compositor::new(PathBuf::from("/usr/bin/true"), "fixture".into()).unwrap();
    let (mut shell, _) = Shell::new(compositor, PathBuf::from("/"));
    shell.desired_settings.assistant_enabled = true;
    shell.desired_settings.assistant_corner_hover = false;
    let _ = shell.assistant_message(assistant::Message::Corner(EdgeContact::Tap));
    assert!(!shell.assistant.shown);
    shell.desired_settings.assistant_corner_hover = true;
    let _ = shell.assistant_message(assistant::Message::Corner(EdgeContact::Tap));
    assert!(shell.assistant.shown);
}
