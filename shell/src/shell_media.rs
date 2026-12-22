use super::{Message, Shell};
use enzimos_shell::commands::Command;
use enzimos_shell::i18n::tr;
use enzimos_shell::media::{self, Control, Player, Repeat, Status};
use enzimos_shell::recording::elapsed_text;
use enzimos_shell::tr;
use enzui_theme::text_scale::ui_px;
use enzui_widgets::{
    button::{ButtonSize, enz_filter_chip},
    clickable::enz_clickable,
    icon::enz_icon,
    image::enz_image_handle,
    slider::enz_slider,
    text::enz_text,
    toolbar_icon::{ToolbarIconVariant, enz_toolbar_icon},
};
use iced::widget::{column, container, image::Handle, row, space};
use iced::{Alignment, Element, Length, Task};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How long paused music stays beside the clock.
const PAUSED: Duration = Duration::from_secs(10 * 60);
/// A player reports a stop between two tracks.
const STOPPED: Duration = Duration::from_secs(3);
/// A moved seek bar is applied when it has rested this long.
const SEEK_REST: Duration = Duration::from_millis(200);
const COVER: f32 = 84.0;
const CONTROLS: f32 = 40.0;
const SMALL: f32 = 32.0;
const GAP: f32 = 12.0;
const SEEK: f32 = 24.0;

#[derive(Clone, Debug, Default)]
pub(crate) struct Media {
    players: Vec<Player>,
    // The player last controlled, preferred while several are idle.
    last: Option<String>,
    // The one of several players that the open panel shows.
    chosen: Option<String>,
    // When each player was last heard, by its bus name.
    heard: HashMap<String, Instant>,
    covers: HashMap<PathBuf, Handle>,
    // Where the seek bar is held, in seconds.
    seeking: Option<f32>,
    seek_serial: u64,
}

#[derive(Clone, Debug)]
pub(crate) enum MediaMessage {
    Players(Vec<Player>),
    Cover(PathBuf, Option<Handle>),
    /// Paused music has been beside the clock for long enough.
    Expired,
    Control(Control),
    /// Shows another player in the open panel.
    Choose(String),
    /// Controls the player that the open panel shows.
    Panel(Control),
    Seeking(f32),
    Seek(u64),
    SeekReleased,
    Done(Result<(), String>),
}

impl Media {
    /// Whether the player belongs beside the clock: it plays, or did until
    /// a moment ago.
    fn live(&self, player: &Player) -> bool {
        let quiet = self.heard.get(&player.bus).map(Instant::elapsed);
        match player.status {
            Status::Playing => true,
            Status::Paused => quiet.is_some_and(|quiet| quiet < PAUSED),
            Status::Stopped => quiet.is_some_and(|quiet| quiet < STOPPED),
        }
    }

    pub(crate) fn unpin(&mut self) {
        self.chosen = None;
        self.seeking = None;
    }
}

impl Shell {
    pub(crate) fn media_title(player: &Player) -> String {
        title(player)
    }
}

fn title(player: &Player) -> String {
    if player.title.is_empty() {
        player.identity.clone()
    } else {
        player.title.clone()
    }
}

impl Shell {
    pub(crate) fn media_subscription(&self) -> iced::Subscription<Message> {
        media::subscription().map(|players| Message::Media(MediaMessage::Players(players)))
    }

    fn active_player(&self) -> Option<&Player> {
        media::active(&self.media.players, self.media.last.as_deref())
    }

    /// The music beside the clock.
    pub(crate) fn live_player(&self) -> Option<&Player> {
        self.active_player()
            .filter(|player| self.media.live(player))
    }

    fn panel_player(&self) -> Option<&Player> {
        let live = self.live_player()?;
        self.media
            .chosen
            .as_ref()
            .and_then(|bus| self.media.players.iter().find(|player| player.bus == *bus))
            .or(Some(live))
    }

    fn control_player(&mut self, bus: String, control: Control) -> Task<Message> {
        self.media.last = Some(bus.clone());
        Task::perform(media::control(bus, control), |result| {
            Message::Media(MediaMessage::Done(result))
        })
    }

    pub(crate) fn media_message(&mut self, message: MediaMessage) -> Task<Message> {
        match message {
            MediaMessage::Players(players) => self.players_changed(players),
            MediaMessage::Cover(path, cover) => {
                if let Some(cover) = cover {
                    self.media.covers.insert(path, cover);
                }
                Task::none()
            }
            MediaMessage::Expired => self.sync_activity_panel(),
            MediaMessage::Choose(bus) => {
                self.media.seeking = None;
                self.media.chosen = Some(bus);
                self.sync_activity_panel()
            }
            MediaMessage::Control(control) => match self.active_player() {
                Some(player) => self.control_player(player.bus.clone(), control),
                None => Task::none(),
            },
            MediaMessage::Panel(control) => match self.panel_player() {
                Some(player) => self.control_player(player.bus.clone(), control),
                None => Task::none(),
            },
            MediaMessage::Seeking(at) => {
                self.media.seeking = Some(at);
                self.media.seek_serial = self.media.seek_serial.wrapping_add(1);
                let serial = self.media.seek_serial;
                Task::perform(tokio::time::sleep(SEEK_REST), move |()| {
                    Message::Media(MediaMessage::Seek(serial))
                })
            }
            MediaMessage::Seek(serial) if serial == self.media.seek_serial => self.seek(),
            MediaMessage::Seek(_) => Task::none(),
            MediaMessage::SeekReleased => {
                self.media.seek_serial = self.media.seek_serial.wrapping_add(1);
                self.seek()
            }
            MediaMessage::Done(result) => {
                if let Err(error) = result {
                    self.notice = Some(error);
                }
                Task::none()
            }
        }
    }

    fn players_changed(&mut self, players: Vec<Player>) -> Task<Message> {
        let now = Instant::now();
        let media = &mut self.media;
        for player in media.players.iter().chain(&players) {
            if player.status == Status::Playing {
                media.heard.insert(player.bus.clone(), now);
            }
        }
        media
            .heard
            .retain(|bus, _| players.iter().any(|player| player.bus == *bus));
        let present = |bus: &String| players.iter().any(|player| player.bus == *bus);
        media.chosen = media.chosen.take().filter(present);
        media.covers.retain(|path, _| {
            players
                .iter()
                .any(|player| player.art.as_ref() == Some(path))
        });
        let covers: Vec<_> = players
            .iter()
            .filter_map(|player| player.art.clone())
            .filter(|path| !media.covers.contains_key(path))
            .collect();
        let expiry = players
            .iter()
            .filter(|player| media.live(player))
            .filter_map(|player| match player.status {
                Status::Playing => None,
                Status::Paused => Some(PAUSED),
                Status::Stopped => Some(STOPPED),
            })
            .min();
        media.players = players;
        let covers = covers.into_iter().map(|path| {
            Task::perform(
                async move {
                    tokio::task::spawn_blocking(move || {
                        let cover = media::cover(&path).map(|image| {
                            Handle::from_rgba(image.width(), image.height(), image.into_raw())
                        });
                        (path, cover)
                    })
                    .await
                },
                |read| {
                    let (path, cover) = read.unwrap_or_default();
                    Message::Media(MediaMessage::Cover(path, cover))
                },
            )
        });
        let expiry = expiry.map_or_else(Task::none, |wait| {
            Task::perform(
                tokio::time::sleep(wait + Duration::from_millis(100)),
                |()| Message::Media(MediaMessage::Expired),
            )
        });
        Task::batch(covers.chain([expiry, self.sync_activity_panel()]))
    }

    fn seek(&mut self) -> Task<Message> {
        let (Some(at), Some(player)) = (self.media.seeking.take(), self.panel_player()) else {
            return Task::none();
        };
        let to = (f64::from(at) * 1e6) as i64;
        let from = player.progress().unwrap_or_default().as_micros() as i64;
        let (bus, track) = (player.bus.clone(), player.track.clone());
        // The bar stays where it was let go until the player answers.
        if let Some(player) = self
            .media
            .players
            .iter_mut()
            .find(|player| player.bus == bus)
        {
            player.position = Some(media::Position {
                at: to,
                read: Instant::now(),
            });
        }
        self.control_player(
            bus,
            Control::Seek {
                to,
                offset: to - from,
                track,
            },
        )
    }

    pub(crate) fn media_command(&mut self, command: Command) -> Task<Message> {
        let control = match command {
            Command::MediaPlayPause => Control::PlayPause,
            Command::MediaNext => Control::Next,
            Command::MediaPrevious => Control::Previous,
            Command::MediaStop => Control::Stop,
            _ => return Task::none(),
        };
        self.media_message(MediaMessage::Control(control))
    }

    pub(crate) fn media_name(player: &Player) -> String {
        let title = title(player);
        if player.artist.is_empty() {
            title
        } else {
            format!("{title}, {}", player.artist)
        }
    }

    pub(crate) fn cover(
        &self,
        player: &Player,
        size: f32,
        radius: f32,
    ) -> Element<'static, Message> {
        let palette = self.tokens().palette;
        match player
            .art
            .as_ref()
            .and_then(|path| self.media.covers.get(path))
        {
            Some(cover) => enz_image_handle(cover.clone())
                .width(size.into())
                .height(size.into())
                .radius(radius)
                .into_element(),
            None => container(
                enz_icon("music")
                    .size((size * 0.5).round())
                    .tint(palette.text_muted)
                    .into_element(),
            )
            .center(size)
            .style(move |_| container::Style {
                background: Some(palette.surface_alt.into()),
                border: iced::Border {
                    radius: radius.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .into(),
        }
    }

    /// The players to choose from, when there are several.
    fn media_choices(&self) -> Vec<&Player> {
        let players: Vec<_> = self
            .media
            .players
            .iter()
            .filter(|player| player.status != Status::Stopped && !player.title.is_empty())
            .collect();
        if players.len() > 1 {
            players
        } else {
            Vec::new()
        }
    }

    pub(crate) fn player_height(&self) -> f32 {
        let Some(player) = self.panel_player() else {
            return 0.0;
        };
        let times = enzui_widgets::text::line_box_px(f32::from(self.metrics.text) - 1.0);
        let seek = if player.duration().is_some() {
            GAP + SEEK + times
        } else {
            0.0
        };
        let choices = if self.media_choices().is_empty() {
            0.0
        } else {
            GAP + ButtonSize::Sm.tokens().height
        };
        COVER + seek + GAP + ui_px(CONTROLS) + choices
    }

    fn transport<'a>(
        &self,
        icon: &'static str,
        label: &'static str,
        id: &'static str,
        size: f32,
        press: Message,
    ) -> enzui_widgets::toolbar_icon::EnzToolbarIcon<'a, Message> {
        enz_toolbar_icon(icon, press)
            .tokens(self.icon_tokens())
            .variant(ToolbarIconVariant::Primary)
            .size(size, (size * 0.56).round())
            .aria_label(label)
            .tooltip("")
            .id(id.into())
    }

    /// The full controls of what plays, in the panel under the clock.
    pub(crate) fn player_view(&self) -> Option<Element<'_, Message>> {
        let player = self.panel_player()?;
        let palette = self.tokens().palette;
        let font = f32::from(self.metrics.text);
        let panel = |control| Message::Media(MediaMessage::Panel(control));
        let about = [player.artist.as_str(), player.album.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        let about = if about.is_empty() {
            player.identity.clone()
        } else {
            about
        };
        let cover = self.cover(player, COVER, 12.0);
        let cover = if player.can_raise {
            enz_clickable(cover, panel(Control::Raise))
                .padding(0)
                .radius(12.0)
                .aria_label(tr!("shell-live-show-player", "app" => player.identity.clone()))
                .id("live-player-cover".into())
                .into_element()
        } else {
            cover
        };
        let mut content = column![
            row![
                cover,
                column![
                    enz_text(title(player))
                        .size_px(font + 2.0)
                        .weight_rung(enzui_theme::WeightRung::Semibold)
                        .lines(2)
                        .into_element(),
                    enz_text(about)
                        .size_px(font)
                        .muted_on(palette.surface)
                        .single_line_elided()
                        .into_element(),
                ]
                .spacing(3)
                .width(Length::Fill),
            ]
            .spacing(14)
            .align_y(Alignment::Center),
        ]
        .spacing(GAP);
        if let Some(length) = player.duration() {
            let total = length.as_secs_f32();
            let at = self
                .media
                .seeking
                .unwrap_or_else(|| player.progress().unwrap_or_default().as_secs_f32())
                .clamp(0.0, total);
            let time = |at: Duration| {
                enz_text(elapsed_text(at))
                    .size_px(font - 1.0)
                    .tabular_figures(true)
                    .muted_on(palette.surface)
                    .into_element()
            };
            content = content.push(column![
                container(
                    enz_slider(0.0..=total, at, |at| Message::Media(MediaMessage::Seeking(
                        at
                    )))
                    .on_release(Message::Media(MediaMessage::SeekReleased))
                    .track_height(4.0)
                    .thumb_width(14.0)
                    .thumb_height(14.0)
                    .enabled(player.can_seek)
                    .aria_label(tr("shell-live-position"))
                    .value_format(|at| elapsed_text(Duration::from_secs_f32(at.max(0.0))))
                    .id("live-seek".into())
                    .into_element()
                )
                .center_y(SEEK),
                row![
                    time(Duration::from_secs_f32(at)),
                    space().width(Length::Fill),
                    time(length)
                ]
                .height(enzui_widgets::text::line_box_px(font - 1.0)),
            ]);
        }
        let playing = player.status == Status::Playing;
        let play = ui_px(CONTROLS);
        let mut controls = row![].spacing(8).align_y(Alignment::Center);
        if let Some(shuffle) = player.shuffle {
            controls = controls.push(
                self.transport(
                    "shuffle",
                    tr("shell-live-shuffle"),
                    "live-shuffle",
                    SMALL,
                    panel(Control::Shuffle(!shuffle)),
                )
                .variant(ToolbarIconVariant::Standard)
                .active(shuffle)
                .into_element(),
            );
        }
        controls = controls
            .push(
                self.transport(
                    "skip-back",
                    tr("shell-previous-track"),
                    "live-previous",
                    SMALL,
                    panel(Control::Previous),
                )
                .enabled(player.can_previous)
                .into_element(),
            )
            .push(
                enz_clickable(
                    container(
                        enz_icon(if playing { "pause" } else { "play" })
                            .size(ui_px(20.0))
                            .tint(palette.text)
                            .into_element(),
                    )
                    .center(play)
                    .style(move |_| container::Style {
                        background: Some(palette.surface_alt.into()),
                        border: iced::Border {
                            radius: (play / 2.0).into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
                    panel(Control::PlayPause),
                )
                .padding(0)
                .radius(play / 2.0)
                .enabled(player.can_play_pause)
                .aria_label(if playing {
                    tr("shell-a11y-pause")
                } else {
                    tr("shell-key-play")
                })
                .id("live-play-pause".into())
                .into_element(),
            )
            .push(
                self.transport(
                    "skip-forward",
                    tr("shell-next-track"),
                    "live-next",
                    SMALL,
                    panel(Control::Next),
                )
                .enabled(player.can_next)
                .into_element(),
            );
        if let Some(repeat) = player.repeat {
            let (icon, label, next) = match repeat {
                Repeat::Off => ("repeat", tr("shell-live-repeat-off"), Repeat::All),
                Repeat::All => ("repeat", tr("shell-live-repeat-all"), Repeat::Track),
                Repeat::Track => ("repeat-1", tr("shell-live-repeat-track"), Repeat::Off),
            };
            controls = controls.push(
                self.transport(
                    icon,
                    label,
                    "live-repeat",
                    SMALL,
                    panel(Control::Repeat(next)),
                )
                .variant(ToolbarIconVariant::Standard)
                .active(repeat != Repeat::Off)
                .into_element(),
            );
        }
        content = content.push(container(controls).center_x(Length::Fill));
        let choices = self.media_choices();
        if !choices.is_empty() {
            content = content.push(
                container(
                    row(choices.into_iter().take(4).map(|choice| {
                        enz_filter_chip(
                            choice.identity.clone(),
                            choice.bus == player.bus,
                            Message::Media(MediaMessage::Choose(choice.bus.clone())),
                        )
                        .size(ButtonSize::Sm)
                        .id(format!("live-player:{}", choice.bus).into())
                        .into_element()
                    }))
                    .spacing(6),
                )
                .center_x(Length::Fill),
            );
        }
        Some(content.into())
    }

    /// A player that is not beside the clock, for the panel with the calendar.
    fn waiting_player(&self) -> Option<&Player> {
        self.active_player()
            .filter(|player| !self.media.live(player))
    }

    pub(crate) fn waiting_player_height(&self) -> f32 {
        if self.waiting_player().is_some() {
            64.0
        } else {
            0.0
        }
    }

    pub(crate) fn waiting_player_view(&self) -> Option<Element<'_, Message>> {
        let player = self.waiting_player()?;
        let palette = self.tokens().palette;
        let font = f32::from(self.metrics.text);
        let subtitle = if player.artist.is_empty() {
            player.identity.clone()
        } else {
            player.artist.clone()
        };
        let button = |icon, label, id, control, enabled| {
            self.transport(
                icon,
                label,
                id,
                SMALL,
                Message::Media(MediaMessage::Control(control)),
            )
            .enabled(enabled)
            .into_element()
        };
        Some(
            row![
                self.cover(player, 44.0, 8.0),
                column![
                    enz_text(title(player))
                        .size_px(font)
                        .weight_rung(enzui_theme::WeightRung::Semibold)
                        .single_line_elided()
                        .into_element(),
                    enz_text(subtitle)
                        .size_px((font - 1.0).max(10.0))
                        .muted_on(palette.surface)
                        .single_line_elided()
                        .into_element(),
                ]
                .spacing(2)
                .width(Length::Fill),
                button(
                    "skip-back",
                    tr("shell-previous-track"),
                    "media-previous",
                    Control::Previous,
                    player.can_previous
                ),
                button(
                    "play",
                    tr("shell-key-play"),
                    "media-play-pause",
                    Control::PlayPause,
                    player.can_play_pause
                ),
                button(
                    "skip-forward",
                    tr("shell-next-track"),
                    "media-next",
                    Control::Next,
                    player.can_next
                ),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .into(),
        )
    }
}
