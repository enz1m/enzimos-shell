use super::*;

fn controls_shell() -> Shell {
    let compositor = Compositor::new(PathBuf::from("/usr/bin/true"), "fixture".into()).unwrap();
    let (mut shell, _) = Shell::new(compositor, PathBuf::from("/"));
    shell.control_center = Some(window::Id::unique());
    shell.control_started = true;
    shell.control_size = iced::Size::new(296.0, 180.0);
    shell.control_attachment = enzimos_shell::reveal::Attachment::RightFrame;
    shell.control_anchor = Some(iced::Rectangle {
        x: 1350.0,
        y: 4.0,
        width: 80.0,
        height: 28.0,
    });
    shell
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
        use enzimos_shell::settings::QuickAction;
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
        preferences.fonts.weight = enzimos_shell::font_settings::Weight::Light;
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
        black.chrome.color = enzimos_shell::chrome_style::ChromeColor::Custom(0x000000);
        black.chrome.opacity = 80;
        let _ = shell.update(Message::SettingsLoaded(3, Ok(black)));
        assert!(!shell.settings_reread);
        let theme = shell.base_tokens();
        assert_eq!(
            (theme.palette.surface.r, theme.palette.surface.a),
            (0.0, 0.8)
        );
        assert!(enzimos_shell::chrome_style::is_light(theme.palette.text));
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
        use enzimos_shell::compositor::OutputChange;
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
        use enzimos_shell::commands::Command;
        use enzimos_shell::compositor::OutputChange;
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
            .bar_zone(enzimos_shell::bar_layout::Section::End, true)
            .is_some()
    );
    shell.privacy.microphone.clear();
    assert!(!shown(&shell));
}

#[test]
fn capture_sources_hide_the_clipboard_preview_but_a_sharing_grant_does_not() {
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
    // Allowing desktop sharing is not a viewer; a connected one captures through the compositor.
    shell.remote_sharing = Some(enzimos_shell::remote_access::SharingGrant::ViewOnly);
    assert!(!shell.screen_may_be_seen());
    shell.compositor_capture = true;
    assert!(shell.screen_may_be_seen());
}

#[test]
fn old_reads_cannot_replace_live_controls() {
    let mut shell = controls_shell();
    shell.system.network.wifi_enabled = Some(true);
    shell.network_generation = 2;
    let mut old = SystemSnapshot::default();
    old.network.wifi_enabled = Some(false);
    let _ = shell.update(Message::SystemRefreshed(
        shell.system_generation,
        0,
        1,
        Some(Action::Wifi(false)),
        Some(old),
    ));
    assert_eq!(shell.system.network.wifi_enabled, Some(true));
    shell.disk_probe_pending = true;
    let _ = shell.update(Message::DiskChecked(Instant::now(), true));
    assert!(!shell.disk_probe_pending && shell.notice.is_none());
    shell.setup_errors.settings = Some("settings".into());
    shell.setup_errors.lock = Some("lock".into());
    assert_eq!(shell.setup_errors.message(), Some("lock"));
}

#[tokio::test]
async fn reconcile_mixed_audio_and_delayed_brightness() {
    use enzimos_shell::commands::Command;
    use enzimos_shell::system_controls::{Audio, Brightness, Lane};
    let mut shell = controls_shell();
    shell.system.audio = Some(Audio {
        percent: 40,
        muted: false,
    });
    shell.system.brightness = Some(Brightness {
        device: "panel".into(),
        percent: 50,
    });
    let _ = shell.run_command(Command::VolumeUp);
    let _ = shell.enqueue_system(Action::MicrophoneMute(true));
    let _ = shell.update(Message::ActionFinished(Action::Volume(45), Ok(())));
    assert!(!shell.system_queue.volume_pending());
    assert!(shell.system_queue.busy(Lane::Audio));
    let _ = shell.update(Message::ActionFinished(
        Action::MicrophoneMute(true),
        Ok(()),
    ));
    let _ = shell.run_command(Command::BrightnessUp);
    let _ = shell.update(Message::ActionFinished(Action::Brightness(55), Ok(())));
    let old = shell.system_generation;
    let _ = shell.close_controls();
    assert_eq!(shell.system_generation, old);
    let _ = shell.run_command(Command::BrightnessUp);
    assert_eq!(shell.brightness_draft, Some(60));
    let _ = shell.update(Message::ActionFinished(Action::Brightness(60), Ok(())));
    let mut snapshot = shell.system.clone();
    snapshot.audio.as_mut().unwrap().percent = 45;
    snapshot.brightness.as_mut().unwrap().percent = 60;
    let _ = shell.update(Message::SystemRefreshed(
        old,
        0,
        0,
        None,
        Some(snapshot.clone()),
    ));
    assert_eq!(shell.volume_draft, Some(45));
    let _ = shell.update(Message::SystemRefreshed(
        shell.system_generation,
        shell.audio_generation,
        shell.network_generation,
        Some(Action::Brightness(60)),
        Some(snapshot),
    ));
    assert_eq!((shell.volume_draft, shell.brightness_draft), (None, None));
    assert_eq!(shell.system.audio.unwrap().percent, 45);
    assert_eq!(shell.system.brightness.unwrap().percent, 60);
    assert!(shell.reconcile.is_empty());
}

#[test]
fn stay_awake_hiding_restart_readd_and_policy() {
    use enzimos_shell::{
        idle::{Config as IdleConfig, Event as IdleEvent, Notice as IdleNotice},
        session_preferences::LidAction,
        settings::{Change, QuickAction, Settings},
        stay_awake,
        system_controls::{Action, Lane},
    };
    use std::time::Duration;

    let temp = tempfile::tempdir().unwrap();
    let marker = temp.path().join("enzimos-shell").join("stay-awake");
    let boot = stay_awake::boot_id();
    let recipe_ids = |sub: iced::Subscription<Message>| -> Vec<u64> {
        use std::hash::Hasher as _;
        iced::advanced::subscription::into_recipes(sub)
            .into_iter()
            .map(|recipe| {
                let mut hasher = iced::advanced::subscription::Hasher::default();
                recipe.hash(&mut hasher);
                hasher.finish()
            })
            .collect()
    };
    let stay_awake_recipe =
        recipe_ids(stay_awake::subscription(true).map(Message::PowerPolicy))[0];
    let has_stay_awake_subscription = |shell: &Shell| -> bool {
        let installed = recipe_ids(
            shell.session_subscription_for(enzimos_shell::desktop_session::Mode::Installed, false),
        )
        .contains(&stay_awake_recipe);
        let top_level = recipe_ids(shell.subscription()).contains(&stay_awake_recipe);
        assert_eq!(installed, top_level);
        installed
    };

    let isolated_shell = |store: Option<SettingsStore>, marker_path: PathBuf| -> Shell {
        let compositor = Compositor::new(PathBuf::from("/usr/bin/true"), "fixture".into()).unwrap();
        let (mut shell, _) =
            Shell::new_with_storage(compositor, PathBuf::from("/"), store, Some(marker_path));
        shell.idle_inhibition_ready = true;
        shell.controls.allow_power = true;
        shell
    };

    let mut shell = isolated_shell(None, marker.clone());
    assert!(!has_stay_awake_subscription(&shell));

    let armed = shell.idle_config();
    assert_eq!(armed.blank, Some(Duration::from_secs(10 * 60)));
    assert_eq!(armed.lock, Some(Duration::from_secs(10 * 60)));
    assert_eq!(armed.suspend, Some(Duration::from_secs(15 * 60)));

    // Enable Stay awake: timers disarm, marker is written, and Shell::subscription includes it.
    let _ = shell.update(Message::StayAwake(true));
    assert!(shell.stay_awake_active());
    assert!(marker.exists());
    assert_eq!(shell.idle_config(), IdleConfig::default());
    assert!(has_stay_awake_subscription(&shell));

    // Stale idle Lock and Suspend notices are ignored while Stay awake is on.
    let [blank_lock_part, suspend_part] = armed.parts();
    let _ = shell.update(Message::Idle(
        blank_lock_part,
        IdleNotice::fresh(IdleEvent::Lock),
    ));
    let _ = shell.update(Message::Idle(
        suspend_part,
        IdleNotice::fresh(IdleEvent::Suspend),
    ));
    assert!(!shell.system_queue.busy(Lane::Lock));
    assert!(!shell.system_queue.busy(Lane::Power));

    // Manual lock and lid-close suspend remain unblocked while Stay awake is on.
    assert_eq!(shell.desired_settings.session.lid, LidAction::LockSuspend);
    let _ = shell.update(Message::SystemAction(Action::Lock));
    assert!(shell.system_queue.busy(Lane::Lock));
    shell.system_queue.finish(Lane::Lock);

    // Hide Stay awake in the Control Center editor: clears active state, marker, subscription, and re-arms idle.
    let mut hidden = Settings::default();
    hidden
        .preview(Change::QuickAction(QuickAction::StayAwake, false))
        .unwrap();
    let _ = shell.accept_settings(Ok(hidden.clone()));
    assert!(!shell.stay_awake);
    assert!(!shell.stay_awake_active());
    assert!(!marker.exists());
    assert_eq!(shell.idle_config(), armed);
    assert!(!has_stay_awake_subscription(&shell));

    // Restart with readable settings hiding Stay awake: constructor immediately clears stale marker.
    stay_awake::save_for_boot(&marker, true, boot.as_deref()).unwrap();
    assert!(marker.exists());
    let settings_file = temp.path().join("settings.json");
    let store = SettingsStore::at(settings_file.clone()).unwrap();
    store
        .update(Change::QuickAction(QuickAction::StayAwake, false))
        .unwrap();
    let compositor = Compositor::new(PathBuf::from("/usr/bin/true"), "fixture".into()).unwrap();
    let (mut restarted, _) =
        Shell::new_with_storage(compositor, PathBuf::from("/"), Some(store), Some(marker.clone()));
    restarted.idle_inhibition_ready = true;
    assert!(!restarted.stay_awake);
    assert!(!restarted.stay_awake_deferred);
    assert!(!marker.exists());
    assert_eq!(restarted.idle_config(), armed);

    // Re-adding Stay awake does not resurrect it; it stays off until explicitly enabled.
    let mut readded = hidden.clone();
    readded
        .preview(Change::QuickAction(QuickAction::StayAwake, true))
        .unwrap();
    let _ = restarted.accept_settings(Ok(hidden.clone()));
    let _ = restarted.accept_settings(Ok(readded));
    assert!(!restarted.stay_awake);
    assert!(!restarted.stay_awake_active());
    assert_eq!(restarted.idle_config(), armed);

    // Startup with an unreadable settings file defers restoration until visibility is confirmed.
    stay_awake::save_for_boot(&marker, true, boot.as_deref()).unwrap();
    let bad_file = temp.path().join("corrupt-settings.json");
    std::fs::write(&bad_file, "{not-json").unwrap();
    let bad_store = SettingsStore::at(bad_file).unwrap();
    let compositor = Compositor::new(PathBuf::from("/usr/bin/true"), "fixture".into()).unwrap();
    let (mut deferred, _) = Shell::new_with_storage(
        compositor,
        PathBuf::from("/"),
        Some(bad_store.clone()),
        Some(marker.clone()),
    );
    deferred.idle_inhibition_ready = true;
    assert!(!deferred.stay_awake);
    assert!(deferred.stay_awake_deferred);
    assert_eq!(deferred.idle_config(), armed);
    let _ = deferred.accept_settings(Err("corrupt settings".into()));
    assert!(!deferred.stay_awake);
    assert!(deferred.stay_awake_deferred);
    let _ = deferred.accept_settings(Ok(Settings::default()));
    assert!(deferred.stay_awake);
    assert!(!deferred.stay_awake_deferred);
    assert_eq!(deferred.idle_config(), IdleConfig::default());

    // Failed marker cleanup surfaces the error and retries before re-add so stale state cannot return.
    let blocker = temp.path().join("blocked-marker");
    std::fs::create_dir_all(blocker.join("child")).unwrap();
    let mut cleanup = isolated_shell(None, blocker.clone());
    cleanup.stay_awake = true;
    let _ = cleanup.accept_settings(Ok(hidden.clone()));
    assert!(!cleanup.stay_awake);
    assert!(cleanup.stay_awake_cleanup_pending);
    assert!(cleanup.notice.is_some());
    // Replace the blocking directory with a stale marker file, then re-add Stay awake.
    std::fs::remove_dir_all(&blocker).unwrap();
    stay_awake::save_for_boot(&blocker, true, boot.as_deref()).unwrap();
    assert!(blocker.exists());
    let _ = cleanup.accept_settings(Ok(Settings::default()));
    assert!(!cleanup.stay_awake);
    assert!(!cleanup.stay_awake_cleanup_pending);
    assert!(!blocker.exists());

    // ScreenSaver inhibitor overlap: turning Stay awake off while another inhibitor is active
    // keeps idle timers disarmed until that inhibitor clears.
    let _ = restarted.update(Message::StayAwake(true));
    assert!(has_stay_awake_subscription(&restarted));
    let _ = restarted.update(Message::IdleInhibited(Ok(true)));
    assert_eq!(restarted.idle_config(), IdleConfig::default());

    let _ = restarted.update(Message::StayAwake(false));
    assert!(!restarted.stay_awake);
    assert!(!has_stay_awake_subscription(&restarted));
    assert!(restarted.idle_inhibited);
    assert_eq!(restarted.idle_config(), IdleConfig::default());

    let _ = restarted.update(Message::IdleInhibited(Ok(false)));
    assert!(!restarted.idle_inhibited);
    assert_eq!(restarted.idle_config(), armed);
}
