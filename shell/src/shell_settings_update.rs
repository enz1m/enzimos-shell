use super::{Message, Shell, resize_chrome};
use enzimos_shell::tr;
use iced::{Task, window};
use std::time::{Duration, Instant};

impl Shell {
    pub(crate) fn update_settings(&mut self, message: Message) -> Task<Message> {
        if matches!(
            &message,
            Message::SettingsPage(_) | Message::SettingsPlugin(_)
        ) && let Some(id) = self
            .control_center
            .filter(|_| self.control_visible || self.control_requested)
        {
            return self.queue_panel_action(id, message);
        }
        match message {
            Message::SettingsPlugin(id) => {
                let compositor = self.compositor.clone();
                let root = self.root.clone();
                let serial = self.panel_action_serial;
                Task::perform(
                    async move { compositor.launch_settings_plugin(&root, &id).await },
                    move |result| Message::SettingsLaunched(serial, result),
                )
            }
            Message::SettingsPage(page) => {
                let compositor = self.compositor.clone();
                let root = self.root.clone();
                let serial = self.panel_action_serial;
                Task::perform(
                    async move { compositor.launch_settings_page(&root, page).await },
                    move |result| Message::SettingsLaunched(serial, result),
                )
            }
            Message::SettingsLaunched(serial, result) => {
                // Reopening the panel invalidates a toast, not the helper's health.
                self.setup_errors.settings = result.err();
                if serial == self.panel_action_serial && !self.control_visible {
                    self.notice.clone_from(&self.setup_errors.settings);
                }
                self.control_body = None;
                self.reflow_controls()
            }
            Message::CheckHdr => {
                if self.preferences_busy || self.checking_hdr {
                    return Task::none();
                }
                if self.hdr_safety.pending || self.desired_settings.compositor.hdr_trial.is_some() {
                    return Task::none();
                }
                self.checking_hdr = true;
                let compositor = self.compositor.clone();
                let prefs = self.desired_settings.compositor.clone();
                Task::perform(
                    async move {
                        compositor.color_support().await.is_ok_and(|outputs| {
                            outputs.iter().any(|o| {
                                !o.disabled
                                    && prefs.hdr_enabled.contains(&o.key)
                                    && (o.bad_link || (o.pq && !o.hdr_ready(o.white(&prefs))))
                            })
                        })
                    },
                    Message::HdrChecked,
                )
            }
            Message::HdrChecked(recheck) => {
                self.checking_hdr = false;
                if recheck && !self.preferences_busy {
                    // Re-read before taking action so a stale check cannot reset a new display.
                    self.hdr_safety.pending = true;
                }
                Task::none()
            }
            Message::DesktopPreferencesApplied(safety, wanted, result) => {
                self.hdr_safety = safety;
                self.preferences_busy = false;
                match result {
                    Ok(()) => {
                        self.desktop_applied = (!self.outputs_changed).then_some(wanted);
                        self.desktop_retry_at = self
                            .hdr_safety
                            .pending
                            .then(|| Instant::now() + Duration::from_millis(750));
                        self.setup_errors.preferences = None;
                        return self.shortcuts_refresh();
                    }
                    Err(error) => {
                        self.setup_errors.preferences =
                            Some(tr!("shell-desktop-preferences", "arg0" => error));
                        self.desktop_retry_at =
                            Some(Instant::now() + std::time::Duration::from_secs(3));
                    }
                }
                Task::none()
            }
            Message::SidebarSurfaceReady(id, result) => {
                self.pending_surface_requests.remove(&id);
                if Some(id) != self.sidebar_rail {
                    if let Ok(input) = result {
                        input.invalidate();
                    }
                    Task::none()
                } else {
                    let previous = self.setup_errors.sidebar.clone();
                    match result {
                        Ok(input) => {
                            if self.metrics.islands.is_none()
                                && self
                                    .sidebar
                                    .as_ref()
                                    .is_some_and(enzimos_shell::sidebar::Snapshot::visible)
                            {
                                input.reset();
                            }
                            self.setup_errors.sidebar = None;
                            self.surface_globals = Some(input.globals());
                            self.surface_inputs.insert(id, input);
                            self.sidebar_input_failed = false;
                        }
                        Err(error) => {
                            self.sidebar_input_failed = true;
                            self.setup_errors.sidebar = Some(error);
                        }
                    }
                    if previous != self.setup_errors.sidebar {
                        self.control_body = None;
                        self.reflow_controls()
                    } else {
                        Task::none()
                    }
                }
            }
            Message::SurfaceInputReady(id, result) => {
                self.pending_surface_requests.remove(&id);
                let focused = self.pending_surface_focus.remove(&id);
                if !self.input_region_window(id) {
                    if let Ok(input) = result {
                        input.invalidate();
                    }
                    Task::none()
                } else {
                    match result {
                        Ok(input) => {
                            self.surface_globals = Some(input.globals());
                            self.surface_inputs.insert(id, input);
                            if Some(id) == self.control_center {
                                self.controls_ready()
                            } else if Some(id) == self.dock.window
                                || self.notification.passive_activity(id)
                            {
                                Task::done(Message::Opened(id))
                            } else if Some(id) == self.search.window {
                                self.search_opened(id)
                            } else if self.assistant.owns_trigger(id) {
                                // The corner button never takes focus.
                                self.assistant_mapped(id)
                            } else {
                                Task::done(Message::Opened(id)).chain(if focused {
                                    Task::done(Message::Window(id, window::Event::Focused))
                                } else {
                                    window::gain_focus(id)
                                })
                            }
                        }
                        Err(error) => {
                            let close = self.close_input_window(id);
                            self.notice = Some(error);
                            close
                        }
                    }
                }
            }
            Message::SettingsLoaded(generation, result) => {
                self.settings_read_busy = false;
                let again = if std::mem::take(&mut self.settings_reread) && !self.settings_save_busy
                {
                    self.read_settings()
                } else {
                    Task::none()
                };
                if self.settings_save_busy || generation != self.settings_generation {
                    self.quiet = again.units() == 0;
                    again
                } else {
                    let result = self.with_assistant(result);
                    let same = result
                        .as_ref()
                        .is_ok_and(|settings| *settings == self.desired_settings);
                    let theme = std::sync::Arc::clone(&self.theme_document);
                    let night_light = self.night_light_target;
                    let glass = self.bar_glass_on;
                    let task =
                        Task::batch([self.accept_settings(result), self.refresh_bar_glass()]);
                    self.quiet = same
                        && task.units() == 0
                        && again.units() == 0
                        && self.theme_document == theme
                        && self.night_light_target == night_light
                        && glass == self.bar_glass_on;
                    Task::batch([task, again])
                }
            }
            Message::SettingsSaved(result) => {
                self.settings_save_busy = false;
                if let Err(error) = &result {
                    self.search.feedback = Some(error.clone());
                }
                let result = self.with_assistant(result);
                let applied = Task::batch([self.accept_settings(result), self.refresh_bar_glass()]);
                if let Some(change) = self.settings_queue.pop_front() {
                    Task::batch([applied, self.save_setting(change)])
                } else if std::mem::take(&mut self.settings_reread) && !self.settings_read_busy {
                    Task::batch([applied, self.read_settings()])
                } else {
                    applied
                }
            }
            Message::BarGeometry(epoch, serial, geometry) => {
                if self.bar_busy
                    || epoch != self.bar_applied_epoch
                    || !geometry.valid()
                    // Compare measurement serials only within an epoch because rebuilding the bar
                    // restarts the observer.
                    || (self.bar_geometry_epoch == epoch
                        && self
                            .bar_geometry
                            .as_ref()
                            .is_some_and(|(last, _)| serial <= *last))
                {
                    return Task::none();
                }
                self.bar_geometry_epoch = epoch;
                self.bar_geometry = Some((serial, geometry));
                self.update_frame();
                Task::batch([
                    self.publish_bar_regions(),
                    self.refresh_bar_glass(),
                    Task::done(Message::WarmControls),
                    self.warm_search(),
                ])
            }
            Message::BarGlassReady(result) => {
                self.bar_glass_pending = false;
                match result {
                    Ok(input) => {
                        self.bar_glass = Some(input);
                        self.refresh_bar_glass()
                    }
                    Err(error) => {
                        eprintln!("enzimos-shell bar glass: {error}");
                        Task::none()
                    }
                }
            }
            Message::BarRegionsApplied(epoch, serial, result) => {
                self.bar_regions_busy = false;
                if epoch == self.bar_applied_epoch && epoch == self.bar_epoch && !self.bar_busy {
                    match result {
                        Ok(()) => {
                            self.bar_regions_sent = Some((epoch, serial));
                            self.bar_regions_retry = None;
                            self.setup_errors.bar = None;
                        }
                        Err(error) => {
                            self.bar_regions_retry = Some(Instant::now() + Duration::from_secs(1));
                            self.setup_errors.bar = Some(error);
                        }
                    }
                }
                self.publish_bar_regions()
            }
            Message::FrameFadeTick => self.frame_fade_tick(),
            Message::RailAlphaTick => self.rail_alpha_tick(),
            Message::RailAlphaSurface(id, result) => self.rail_alpha_surface_ready(id, result),
            Message::BarStyleHidden if !self.bar_busy => self.apply_bar(),
            Message::BarStyleHidden => {
                self.bar_style_fade = false;
                Task::none()
            }
            Message::SecondaryBarsReady(result) => self.secondary_bars_ready(result),
            Message::BarApplied(edge, metrics, result) => {
                self.bar_busy = false;
                self.bar_style_fade = false;
                match result {
                    Ok(geometry) => {
                        self.setup_errors.bar = None;
                        self.bar = edge;
                        let restyled = !self.chrome_styled
                            || self.metrics.islands.is_some() != metrics.islands.is_some();
                        self.chrome_styled = true;
                        // During a scale change it waits for the placement on
                        // the settled output; one that output changed under
                        // places it again first.
                        let fade = if let Some(hold) = self.rescale_hold {
                            if hold.placing && !self.bar_output_stale {
                                self.release_rescale_hold()
                            } else {
                                Task::none()
                            }
                        } else if restyled || self.frame_fade.is_some_and(|(_, out)| out) {
                            self.start_frame_fade(false)
                        } else {
                            Task::none()
                        };
                        self.metrics = metrics;
                        self.bar_applied_epoch = self.bar_epoch;
                        self.sidebar_configured = None;
                        self.bar_ready = true;
                        self.private_preview_replace();
                        self.update_frame();
                        let size = iced::Size::new(geometry.width, geometry.height);
                        let resize = if self.bar_size != size {
                            self.bar_size = size;
                            resize_chrome(self.panel, size)
                        } else {
                            Task::none()
                        };
                        let next = Task::batch([
                            self.update_bar_preferences(),
                            self.refresh_sidebar(None),
                            self.sync_sidebar_input(),
                        ]);
                        resize.chain(Task::batch([
                            fade,
                            next,
                            self.settings_shortcut(),
                            self.sync_secondary_bars(),
                            self.notification_geometry_changed(),
                            // Measure after this update publishes the new text scale.
                            Task::done(Message::Dictation(crate::shell_dictation::Event::Reposition)),
                            Task::done(Message::WarmControls),
                        ]))
                    }
                    Err(error) => {
                        self.setup_errors.bar = Some(tr!("shell-desktop-bar", "arg0" => error));
                        self.chrome_styled = true;
                        self.update_frame();
                        self.release_rescale_hold()
                    }
                }
            }
            Message::SettingsShortcutReady(result) => {
                self.settings_shortcut_busy = false;
                let before = (
                    self.setup_errors.shortcut.clone(),
                    self.setup_errors.settings.clone(),
                );
                match result {
                    Ok(available) => {
                        if !available {
                            self.setup_errors.settings = Some(
                                enzimos_shell::i18n::tr("shell-settings-executable-is-unavailable")
                                    .into(),
                            );
                        }
                        self.setup_errors.shortcut = None;
                        self.settings_shortcut_retry_at = None;
                    }
                    Err(error) => {
                        self.setup_errors.shortcut =
                            Some(tr!("shell-settings-shortcut", "arg0" => error));
                        self.settings_shortcut_retry_at =
                            Some(Instant::now() + Duration::from_secs(3));
                    }
                }
                self.quiet = self.setup_errors.shortcut == before.0
                    && self.setup_errors.settings == before.1;
                if self.quiet {
                    Task::none()
                } else {
                    self.control_body = None;
                    self.reflow_controls()
                }
            }
            _ => Task::none(),
        }
    }
}

impl Shell {
    pub(crate) fn sync_secondary_bars(&mut self) -> Task<Message> {
        if !self.bar_ready
            || !enzimos_shell::desktop_session::mode().managed()
            || (!self.desired_settings.bar_all_displays
                && self.secondary_bars.is_empty()
                && !self.secondary_busy)
        {
            return Task::none();
        }
        if self.secondary_busy {
            self.secondary_dirty = true;
            return Task::none();
        }
        self.secondary_busy = true;
        let compositor = self.compositor.clone();
        let (show, edge, metrics) = (
            self.desired_settings.bar_all_displays,
            self.bar,
            self.metrics,
        );
        Task::perform(
            async move { compositor.prepare_secondary_bars(show, edge, metrics).await },
            Message::SecondaryBarsReady,
        )
    }

    fn secondary_bars_ready(
        &mut self,
        result: Result<Vec<enzimos_shell::compositor::ControlGeometry>, String>,
    ) -> Task<Message> {
        self.secondary_busy = false;
        let mut tasks = Vec::new();
        if let Ok(bars) = result {
            let mut old = std::mem::take(&mut self.secondary_bars);
            for (slot, geometry) in bars.into_iter().enumerate() {
                let size = iced::Size::new(geometry.width, geometry.height);
                let existing = old.remove(&geometry.output);
                let id = match existing {
                    Some(bar) if bar.slot == slot => {
                        if bar.size != size {
                            tasks.push(resize_chrome(bar.id, size));
                        }
                        bar.id
                    }
                    previous => {
                        if let Some(bar) = previous {
                            tasks.push(window::close(bar.id));
                        }
                        let app_id = format!("dev.enzim.SecondaryBar-{slot}");
                        let (id, open) =
                            window::open(super::window_settings(&app_id, size.width, size.height));
                        tasks.push(open.map(Message::Opened));
                        id
                    }
                };
                self.secondary_bars
                    .insert(geometry.output, super::SecondaryBar { slot, id, size });
            }
            tasks.extend(old.into_values().map(|bar| window::close(bar.id)));
        }
        if std::mem::take(&mut self.secondary_dirty) {
            tasks.push(self.sync_secondary_bars());
        }
        Task::batch(tasks)
    }
}
