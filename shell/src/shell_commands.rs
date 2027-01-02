use super::{Message, Shell};
use crate::shell_osd::Level;
use enzimos_shell::commands::{Command, Event};
use enzimos_shell::i18n::tr;
use enzimos_shell::settings::Change as SettingChange;
use enzimos_shell::system_controls::Action;
use iced::Task;

const STEP: u8 = 5;

use enzimos_shell::keyboard_light;

impl Shell {
    pub(crate) fn command_subscription(&self) -> iced::Subscription<Message> {
        self.compositor.commands().map(|event| match event {
            Event::Command(command) => Message::Command(command),
            Event::SpreadPosition(active, other, offset) => Message::Spread(
                crate::window_spread::SpreadMessage::Position(active, other, offset),
            ),
            Event::OverviewSwipe(swipe) => Message::OverviewSwipe(swipe),
            Event::AssistantEdge(contact) => {
                crate::assistant::message(crate::assistant::Message::Corner(contact))
            }
            Event::MiddleClickPaste(click) => {
                Message::ClipboardPicker(crate::clipboard_panel::picker::Message::Asked(click))
            }
            Event::Dictation(contact) => {
                Message::Dictation(crate::shell_dictation::Event::Contact(contact))
            }
            Event::DockEdge(contact) => {
                crate::dock_ui::message(crate::dock_ui::Event::Edge(contact))
            }
        })
    }

    pub(crate) fn run_command(&mut self, command: Command) -> Task<Message> {
        match command {
            Command::VolumeUp | Command::VolumeDown => {
                let Some(audio) = self.system.audio else {
                    return Task::none();
                };
                let current = self.volume_draft.unwrap_or(audio.percent);
                let next = if command == Command::VolumeUp {
                    current.saturating_add(STEP).min(100)
                } else {
                    current.saturating_sub(STEP)
                };
                self.volume_draft = Some(next);
                let unmute = if audio.muted && command == Command::VolumeUp {
                    if let Some(audio) = self.system.audio.as_mut() {
                        audio.muted = false;
                    }
                    self.enqueue_system(Action::Mute(false))
                } else {
                    Task::none()
                };
                let muted = self.system.audio.as_ref().is_some_and(|a| a.muted);
                Task::batch([
                    unmute,
                    self.enqueue_system(Action::Volume(next, false)),
                    self.show_osd(Level::Volume, next, muted),
                ])
            }
            Command::VolumeMute => {
                let Some(audio) = self.system.audio.as_mut() else {
                    return Task::none();
                };
                audio.muted = !audio.muted;
                let (muted, percent) = (audio.muted, self.volume_draft.unwrap_or(audio.percent));
                Task::batch([
                    self.enqueue_system(Action::Mute(muted)),
                    self.show_osd(Level::Volume, percent, muted),
                ])
            }
            Command::MicrophoneMute => {
                let Some(microphone) = self.system.microphone.as_mut() else {
                    return Task::none();
                };
                microphone.muted = !microphone.muted;
                let (muted, percent) = (microphone.muted, microphone.percent);
                Task::batch([
                    self.enqueue_system(Action::MicrophoneMute(muted)),
                    self.show_osd(Level::Microphone, percent, muted),
                ])
            }
            Command::BrightnessUp | Command::BrightnessDown => {
                let Some(brightness) = self.system.brightness.clone() else {
                    return Task::none();
                };
                let current = self.brightness_draft.unwrap_or(brightness.percent);
                let next = if command == Command::BrightnessUp {
                    current.saturating_add(STEP).min(100)
                } else {
                    current.saturating_sub(STEP).max(5)
                };
                self.brightness_draft = Some(next);
                Task::batch([
                    self.enqueue_system(Action::Brightness(next)),
                    self.show_osd(Level::Brightness, next, false),
                ])
            }
            Command::KeyboardLightToggle
            | Command::KeyboardLightUp
            | Command::KeyboardLightDown => {
                Task::perform(keyboard_light::change(command), |percent| {
                    Message::Osd(crate::shell_osd::OsdMessage::KeyboardLight(percent))
                })
            }
            _ => self.run_later_command(command),
        }
    }

    fn run_later_command(&mut self, command: Command) -> Task<Message> {
        match command {
            Command::MediaPlayPause
            | Command::MediaNext
            | Command::MediaPrevious
            | Command::MediaStop => self.media_command(command),
            Command::SwitchNext
            | Command::SwitchPrevious
            | Command::SwitchAppNext
            | Command::SwitchCommit
            | Command::SwitchCancel
            | Command::SwitchState => self.switcher_command(command),
            Command::WritingTools => self.open_writing_tools(),
            Command::Assistant => self.assistant_message(crate::assistant::Message::Toggle),
            Command::EmojiPicker => self.open_emoji_picker(),
            Command::Clipboard => self.toggle_clipboard_panel(),
            Command::Record => self.toggle_recording(),
            Command::Capture => self.open_capture(),
            Command::ScreenshotScreen => {
                self.capture_message(crate::shell_capture::CaptureMessage::Screen)
            }
            Command::ScreenshotWindow => {
                self.capture_message(crate::shell_capture::CaptureMessage::ActiveWindow)
            }
            Command::Shortcuts => self.shortcuts_toggle(),
            Command::ShowShortcuts => self.shortcuts_show(),
            Command::Launcher
                if self
                    .search
                    .preferences
                    .shows(enzimos_shell::search::Category::Apps) =>
            {
                self.update(Message::QuickSearch(crate::quick_search::Message::Toggle))
            }
            Command::Launcher => self.update(Message::ShowLauncher),
            Command::Search if self.search.preferences.enabled => {
                self.update(Message::QuickSearch(crate::quick_search::Message::Toggle))
            }
            Command::Search => self.update(Message::ShowLauncher),
            Command::Controls => self.update(Message::ToggleControls),
            Command::Settings => {
                let compositor = self.compositor.clone();
                let root = self.root.clone();
                let serial = self.panel_action_serial;
                Task::perform(
                    async move { compositor.launch_settings_page(&root, "appearance").await },
                    move |result| Message::SettingsLaunched(serial, result),
                )
            }
            Command::DesktopLayout => self.update(Message::Tiling(
                !self
                    .snapshot
                    .as_ref()
                    .is_some_and(|snapshot| snapshot.tiling),
            )),
            Command::FocusDock => self.dock_focus_keyboard(),
            Command::Dock => self.toggle_dock(),
            Command::Notifications => {
                self.notification_message(crate::notification_panel::Message::Shortcut(
                    enzimos_shell::shortcuts::Event::OpenNotifications,
                ))
            }
            Command::Overview => self.update(Message::ToggleOverview),
            Command::WindowSpread => {
                self.spread_message(crate::window_spread::SpreadMessage::Toggle)
            }
            Command::Activities => self.activities_command(true),
            Command::ActivitiesSearch => self.activities_command(false),
            Command::ShowActivities => self.show_activities(),
            Command::DismissActivities => self.close_search(),
            Command::Keyboard => self.toggle_osk(),
            Command::Lock => self.update(Message::SystemAction(Action::Lock)),
            Command::PowerMenu => self.update(Message::TogglePowerMenu),
            Command::ZoomIn | Command::ZoomOut | Command::ZoomReset => self.zoom_command(command),
            Command::PointerPress => self.search_pointer_press(),
            Command::PanelLeft => self.panel_left(),
            Command::OutputRescaling => self.begin_rescale_hold(),
            Command::OutputRescaled => self.rescale_applied(),
            Command::PublishLoginAppearance => self.publish_login_appearance(),
            Command::StopLoginSharing => Self::stop_login_sharing(),
            _ => Task::none(),
        }
    }

    fn toggle_recording(&mut self) -> Task<Message> {
        if self.recording.is_some() {
            return self.stop_recording();
        }
        let compositor = self.compositor.clone();
        Task::perform(
            async move {
                let output = compositor.desktop_output().await?;
                output["name"]
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| tr("shell-there-is-no-display-to-record").to_owned())
            },
            Message::RecordOutput,
        )
    }

    // Starts recording on a worker, so a stuck sound server never holds
    // the shell.
    pub(crate) fn start_recording(
        &mut self,
        target: enzimos_shell::recording::Target,
    ) -> Task<Message> {
        if self.recording.is_some() || self.recording_start.is_some() {
            return Task::none();
        }
        self.recording_start = Some(false);
        Task::perform(
            enzimos_shell::recording::start_in_background(
                self.controls.clone(),
                target,
                self.desired_settings.capture.clone(),
            ),
            Message::RecordingStarted,
        )
    }

    pub(crate) fn recording_started(
        &mut self,
        started: Result<enzimos_shell::recording::Started, String>,
    ) -> Task<Message> {
        let stop = self.recording_start.take().unwrap_or(true);
        match started.map(|started| started.take()) {
            Ok(Some(recording)) => {
                self.recording = Some(recording);
                if stop {
                    return self.stop_recording();
                }
            }
            Ok(None) => {}
            Err(error) => self.notice = Some(error),
        }
        self.sync_activity_panel()
    }

    pub(crate) fn stop_recording(&mut self) -> Task<Message> {
        if let Some(stopping) = self.recording_start.as_mut() {
            *stopping = true;
        }
        let Some(recording) = self.recording.take() else {
            return Task::none();
        };
        let saved = Task::perform(
            async move {
                tokio::task::spawn_blocking(move || recording.stop())
                    .await
                    .unwrap_or_else(|_| {
                        enzimos_shell::recording::Ending::Failed(
                            tr("shell-the-recording-could-not-be-saved").into(),
                        )
                    })
            },
            Message::RecordingSaved,
        );
        Task::batch([saved, self.sync_activity_panel()])
    }

    // Hands the keyboard back to the app used last once a closed panel's
    // focus has settled (see `Compositor::return_focus_to_app`).
    pub(crate) fn return_app_focus(&self) -> Task<Message> {
        let compositor = self.compositor.clone();
        iced_runtime::window::wayland_parent_export(self.panel).then(move |payload| {
            let compositor = compositor.clone();
            Task::perform(
                async move {
                    if !enzimos_shell::surface_input::synchronize(payload).await {
                        return Ok(());
                    }
                    compositor.return_focus_to_app().await
                },
                Message::FocusReturned,
            )
        })
    }

    pub(crate) fn recording_tick(&mut self) -> Task<Message> {
        let Some(recording) = self.recording.as_mut() else {
            return Task::none();
        };
        // The compositor ends screen capture when the session locks; finish
        // the file rather than leave the encoder waiting for frames.
        if enzimos_shell::session_lock::locking() {
            self.recording_stopped = Some(tr("shell-recording-stopped-the-screen-locked"));
            return self.stop_recording();
        }
        if !recording.running() {
            self.recording_stopped = Some(tr("shell-recording-stopped-unexpectedly"));
            return self.stop_recording();
        }
        if self.disk_probe_pending {
            return Task::none();
        }
        self.disk_probe_pending = true;
        let path = recording.path.clone();
        let started = recording.started;
        Task::perform(
            enzimos_shell::recording::probe_disk(move || {
                enzimos_shell::recording::Recording::disk_low(&path)
            }),
            move |low| Message::DiskChecked(started, low),
        )
    }

    fn zoom_command(&mut self, command: Command) -> Task<Message> {
        use enzimos_shell::desktop_preferences::{OptionKey, ZOOM_MAX, ZOOM_MIN, ZOOM_STEP};
        let current = i32::from(self.desired_settings.compositor.zoom);
        let next = match command {
            Command::ZoomIn => (current + ZOOM_STEP).min(ZOOM_MAX),
            Command::ZoomOut => (current - ZOOM_STEP).max(ZOOM_MIN),
            _ if current > ZOOM_MIN => ZOOM_MIN,
            _ => 2 * ZOOM_MIN,
        };
        if next == current {
            return Task::none();
        }
        self.save_setting(SettingChange::Compositor(OptionKey::Zoom, next))
    }
}
