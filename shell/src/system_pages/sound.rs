use super::*;
mod audio_test;
mod microphone;
use enzimos_shell::audio_devices::Kind;
use enzimos_shell::i18n::tr;
use enzimos_shell::system_settings::{Level, Sound};
use enzui_widgets::{slider::enz_slider, toolbar_icon::enz_toolbar_icon};
use iced::{
    widget::{column, container, row, sensor::Sensor},
};
pub(super) use microphone::{Event as MicrophoneEvent, Microphone};

impl SettingsApp {
    pub(in crate::settings_app) fn alert_sounds<'a>(&self) -> iced::widget::Column<'a, Parent> {
        use enzimos_shell::notifications::{alert_sound::Sound, preferences::Change};
        let alerts = self.settings.notifications.policy.alerts;
        let change = |value| Parent::Change(enzimos_shell::settings::Change::Notification(value));
        let preview = enz_toolbar_icon("play", Parent::PreviewAlertSound)
            .aria_label(tr("shell-test"))
            .tooltip("")
            .enabled(!alerts.muted && alerts.volume > 0 && self.controls_live())
            .into_element();
        let volume = enz_slider(0.0..=100.0, f32::from(alerts.volume), move |value| {
            change(Change::AlertVolume(value.round() as u8))
        })
        .step(1.0)
        .show_value(false)
        .aria_label(tr("shell-volume"))
        .enabled(self.controls_live())
        .into_element();
        column![
            self.choice_setting(
                "sound/alert_sound",
                alerts.sound.label(),
                Sound::ALL
                    .into_iter()
                    .map(|sound| (sound.label().into(), change(Change::AlertSound(sound))))
                    .collect()
            ),
            self.mark_setting(
                "sound/alert_volume",
                crate::settings_app::settings_row(tr("shell-volume"))
                    .icon("volume-2")
                    .control(self.slider_control(
                        volume,
                        format!("{}%", alerts.volume),
                        Some(preview),
                    ))
                    .into_element()
            ),
            self.switch_setting("sound/alert_mute", alerts.muted, move |muted| {
                change(Change::AlertMute(muted))
            }),
        ]
        .spacing(2)
    }

    fn device_choice<'a>(
        &self,
        route: &'static str,
        kind: Kind,
        sound: Option<&Sound>,
    ) -> Element<'a, Parent> {
        let Some(sound) = sound else {
            return if self.in_popup() {
                self.unread_row(route, enzimos_shell::settings_catalog::icon(route))
            } else {
                self.mark_setting(route, self.loading_row())
            };
        };
        let Some(devices) = sound.devices.as_ref() else {
            return self.mark_setting(
                route,
                self.info_row(
                    "triangle-alert",
                    tr("shell-sound-devices-cannot-be-listed"),
                    "",
                ),
            );
        };
        let nodes: Vec<_> = devices.nodes.iter().filter(|d| d.kind == kind).collect();
        if nodes.is_empty() {
            let (icon, title, hint) = match kind {
                Kind::Output => (
                    "volume-x",
                    tr("shell-no-output-devices"),
                    tr("shell-connect-speakers-or-headphones"),
                ),
                Kind::Input => (
                    "mic-off",
                    tr("shell-no-input-devices"),
                    tr("shell-connect-a-microphone"),
                ),
            };
            return self.mark_setting(route, self.info_row(icon, title, hint));
        }
        let current = nodes
            .iter()
            .find(|d| devices.selected(d))
            .map_or_else(|| tr("shell-choose-2").to_owned(), |d| d.label.clone());
        let choices = nodes
            .iter()
            .map(|device| {
                (
                    device.label.clone(),
                    Self::request(Request::AudioDevice((*device).clone())),
                )
            })
            .collect();
        self.choice_setting(route, current, choices)
    }
    fn level_row<'a>(
        &self,
        route: &'static str,
        level: Option<Level>,
        icons: (&'static str, &'static str),
        on_volume: fn(u8) -> Request,
        on_mute: fn(bool) -> Request,
    ) -> Element<'a, Parent> {
        let entry = enzimos_shell::settings_catalog::find(route).expect("Registered level setting");
        if self.in_popup() && self.sound_read().is_none() {
            return self.unread_row(route, Some(icons.0));
        }
        let Some(level) = level else {
            return self.mark_setting(
                route,
                crate::settings_app::settings_row(entry.title())
                    .icon(icons.0)
                    .subtitle(tr("shell-unavailable"))
                    .enabled(false)
                    .into_element(),
            );
        };
        let live = self.controls_live();
        let value = if level.muted {
            tr("shell-muted").to_owned()
        } else {
            format!("{}%", level.percent)
        };
        let mute = enz_toolbar_icon(
            if level.muted { icons.1 } else { icons.0 },
            Self::request(on_mute(!level.muted)),
        )
        .active(level.muted)
        .aria_label(if level.muted {
            tr("shell-unmute")
        } else {
            tr("shell-mute")
        })
        .tooltip("")
        .id(self.scoped(format!("control-{route}-mute")).into())
        .enabled(live)
        .into_element();
        let slider = enz_slider(0.0..=100.0, f32::from(level.percent), move |v| {
            Self::request(on_volume(v.round() as u8))
        })
        .step(1.0)
        .show_value(false)
        .aria_label(tr("shell-volume"))
        .id(self.scoped(format!("control-{route}")).into())
        .enabled(live)
        .into_element();
        self.mark_setting(
            route,
            crate::settings_app::settings_row(entry.title())
                .icon(if level.muted { icons.1 } else { icons.0 })
                .control(self.slider_control(slider, value, Some(mute)))
                .into_element(),
        )
    }
    /// Holds a row's place in the search popup until its value is known.
    fn unread_row<'a>(
        &self,
        route: &'static str,
        icon: Option<&'static str>,
    ) -> Element<'a, Parent> {
        let entry = enzimos_shell::settings_catalog::find(route).expect("Registered sound setting");
        let mut row = crate::settings_app::settings_row(entry.title()).enabled(false);
        if let Some(icon) = icon {
            row = row.icon(icon);
        }
        self.mark_setting(route, row.into_element())
    }
    fn sound_read(&self) -> Option<Sound> {
        match self.reading(Panel::Sound) {
            Some(Reading::Sound(sound)) => Some(sound),
            _ => None,
        }
    }
    // Choosing a device needs PipeWire's `wpctl` or PulseAudio's `pactl`.
    fn offered_devices<'a>(
        &self,
        route: &'static str,
        kind: Kind,
        sound: Option<&Sound>,
    ) -> Option<Element<'a, Parent>> {
        self.offers(enzimos_shell::platform::Feature::AudioDevices)
            .then(|| self.device_choice(route, kind, sound))
    }
    pub(in crate::settings_app) fn sound_output_rows<'a>(
        &self,
    ) -> iced::widget::Column<'a, Parent> {
        let read = self.sound_read();
        let sound = read.clone().unwrap_or_default();
        let mut output = column![].spacing(2);
        if let Some(choice) = self.offered_devices("sound/output", Kind::Output, read.as_ref()) {
            output = output.push(choice);
        }
        let mut output = output.push(self.level_row(
            "sound/output_volume",
            sound.output,
            ("volume-2", "volume-x"),
            Request::OutputVolume,
            Request::OutputMute,
        ));
        if let Some(error) = &sound.error {
            output = output.push(self.caption(error.clone()));
        }
        output
    }
    pub(in crate::settings_app) fn sound_input_rows<'a>(
        &'a self,
    ) -> iced::widget::Column<'a, Parent> {
        let read = self.sound_read();
        let sound = read.clone().unwrap_or_default();
        let mut input = column![].spacing(2);
        if let Some(choice) = self.offered_devices("sound/input", Kind::Input, read.as_ref()) {
            input = input.push(choice);
        }
        let mut input = input
            .push(self.level_row(
                "sound/input_volume",
                sound.input,
                ("mic", "mic-off"),
                Request::InputVolume,
                Request::InputMute,
            ))
            .push(self.page_only(|| self.microphone_test_view(&sound)));
        if let Some(on) = sound.microphone_cleanup {
            input = input.push(self.switch_setting_noted(
                "sound/microphone_cleanup",
                on,
                tr("shell-microphone-cleanup-note"),
                |on| Self::request(Request::MicrophoneCleanup(on)),
            ));
        }
        input
    }
    pub(super) fn sound_page<'a>(
        &'a self,
        body: iced::widget::Column<'a, Parent>,
    ) -> iced::widget::Column<'a, Parent> {
        let sound = self.sound_read().unwrap_or_default();
        let playback = sound.playback.as_ref().map(|streams| {
            let mut rows = column![].spacing(2);
            if streams.is_empty() {
                rows = rows.push(self.caption_row(tr("shell-no-apps-playing-audio")));
            }
            for stream in streams {
                let (index, client) = (stream.index, stream.client);
                let volume =
                    enz_slider(0.0..=100.0, f32::from(stream.level.percent), move |value| {
                        Self::request(Request::PlaybackVolume {
                            index,
                            client,
                            percent: value.round() as u8,
                        })
                    })
                    .step(1.0)
                    .show_value(false)
                    .aria_label(&stream.name)
                    .id(format!("playback-volume-{index}-{client}").into())
                    .enabled(self.controls_live())
                    .into_element();
                rows = rows.push(
                    crate::settings_app::settings_row(stream.name.clone())
                        .icon(if stream.level.muted {
                            "volume-x"
                        } else {
                            "volume-2"
                        })
                        .control(self.slider_control(
                            volume,
                            format!("{}%", stream.level.percent),
                            None,
                        ))
                        .into_element(),
                );
            }
            self.section_card_for("sound/playback", self.mark_setting("sound/playback", rows))
                .title(tr("shell-app-volume"))
                .into_element()
        });
        let body = body
            .push(
                self.section_card_for("sound/alert_sound", self.alert_sounds())
                    .title(tr("shell-alert-sounds"))
                    .into_element(),
            )
            .push(
                self.section_card_for("sound/output", self.sound_output_rows())
                    .title(tr("shell-output"))
                    .description(tr("shell-where-sound-plays-and-how-loud-it-is"))
                    .into_element(),
            )
            .push(
                Sensor::new(
                    self.section_card_for("sound/input", self.sound_input_rows())
                        .title(tr("shell-input"))
                        .description(tr("shell-the-microphone-applications-record-from"))
                        .into_element(),
                )
                .on_show(|_| Parent::System(Message::Microphone(MicrophoneEvent::Visible(true))))
                .on_hide(Parent::System(Message::Microphone(
                    MicrophoneEvent::Visible(false),
                ))),
            );
        if let Some(playback) = playback {
            body.push(playback)
        } else {
            body
        }
    }
}
