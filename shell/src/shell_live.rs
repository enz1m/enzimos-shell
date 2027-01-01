//! What is going on right now: beside the clock, and in the panel under it.
//!
//! One thing gets words and the others are rings. A recording always keeps its
//! red dot and time, a phone that sees or controls the computer always has its
//! name and Stop, and something that ends says so before the rest.

use super::view::{Look, PANEL_WIDTH, divider, figure_text, symbol};
use super::{ActivityMessage, Message, Shell, activity_trigger, percent};
use enzimos_shell::activity::{self, State};
use enzimos_shell::activity_panel::{self, Action, Figure, Phase, Row};
use enzimos_shell::alarms::{self, Answer, Countdown, Notice, Source};
use enzimos_shell::bar_layout::Section;
use enzimos_shell::i18n::tr;
use enzimos_shell::media::{Player, Status};
use enzimos_shell::notifications::model::Notification;
use enzimos_shell::phone_link::{self, View, ViewKind};
use enzimos_shell::recording::elapsed_text;
use enzimos_shell::tr;
use enzui_core::semantics::{Role, Semantics};
use enzui_theme::WeightRung;
use enzui_widgets::button::{ButtonKind, ButtonSize, enz_button};
use enzui_widgets::clickable::enz_clickable;
use enzui_widgets::gauge::{GaugeTokens, enz_gauge};
use enzui_widgets::icon::enz_icon;
use enzui_widgets::reveal_width::reveal_width;
use enzui_widgets::scroll_view::enz_scroll_view;
use enzui_widgets::semantics_container::SemanticsContainer;
use enzui_widgets::text::enz_text;
use iced::widget::{column, container, mouse_area, row, space, stack};
use iced::{Alignment, Border, Color, Element, Length, Task};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

const CLOCK: &str = "builtin.clock";
const RINGS: usize = 3;
/// How many fit on a bar narrower than [`NARROW`].
const NARROW_RINGS: usize = 1;
const NARROW: f32 = 1100.0;
const WORDS: f32 = 220.0;
const NARROW_WORDS: f32 = 110.0;
/// A failure has words this long, then it is a ring until it is dismissed.
const SPEAKS: Duration = Duration::from_secs(10);
/// A ring moves in this many steps, so it is drawn only when it looks different.
const RING_STEPS: u32 = 48;
const SECOND: Duration = Duration::from_secs(1);
const PANEL_RING: f32 = 32.0;
/// The most that the label of a row takes, beside its value.
const LABEL: f32 = 180.0;
/// Between the player and the rows under it.
const PLAYER_GAP: f32 = 18.0;

/// The timer that the alarm service runs, also while Clock is closed.
#[derive(Clone, Debug, Default)]
pub(crate) struct Live {
    timer: Option<Countdown>,
    time_up: bool,
    phones: Vec<View>,
}

#[derive(Clone, Debug)]
pub(crate) enum LiveMessage {
    ExtendTimer,
    StopTimer,
    /// Answers the timer that rings; `true` for one more minute.
    TimeUp(bool),
    Phones(Vec<View>),
    /// Ends these views of phones.
    StopPhones(Vec<String>),
}

enum What<'a> {
    TimeUp,
    Timer(Countdown),
    Job(Box<Row<'a>>),
    Music(&'a Player),
    /// A call or progress that an app tells of in a notification.
    Note(&'a Notification),
}

struct Item<'a> {
    what: What<'a>,
    /// It has just ended and says so.
    speaks: bool,
    ends_in: Option<Duration>,
    /// Further failures of the same kind, which the bar tells of together.
    with: Vec<Row<'a>>,
}

impl Item<'_> {
    /// News of an end first, then whatever ends soonest, and music last.
    fn order(&self) -> (u8, Duration) {
        (
            match self.what {
                What::TimeUp => 0,
                _ if self.speaks => 1,
                _ if self.on_call() => 2,
                What::Music(_) => 4,
                _ => 3,
            },
            self.ends_in.unwrap_or(Duration::MAX),
        )
    }
}

/// Clock tells of its timer as background work too. The alarm service knows it
/// better, except while it is paused.
fn is_running_clock_timer(job: &activity::Job) -> bool {
    job.app_id == alarms::CLIENT
        && job.work.job.starts_with("clock-0-")
        && (job.outcome.is_some() || job.work.state == State::Running)
}

fn countdown_text(left: Duration) -> String {
    // The last second counts as one, so the timer ends when it reads zero.
    elapsed_text(left + Duration::from_millis(999))
}

fn timer_share(timer: Countdown) -> f32 {
    let total = timer.total.max(1) as f32;
    (timer.left().as_millis() as f32 / total).clamp(0.0, 1.0)
}

fn track_share(player: &Player) -> Option<f32> {
    let length = player.duration()?.as_secs_f32();
    Some((player.progress()?.as_secs_f32() / length).clamp(0.0, 1.0))
}

fn job_share(row: &Row<'_>) -> Option<f32> {
    if row.phase == Phase::Running {
        activity::fraction(row.job)
    } else {
        None
    }
}

fn figure(row: &Row<'_>) -> Option<String> {
    Some(match activity_panel::figure(row.job)? {
        Figure::Percent(value) => percent(f32::from(value) / 100.0),
        Figure::Step { current, total } => {
            tr!("shell-activity-step-short", "arg0" => current.to_string(), "arg1" => total.to_string())
        }
    })
}

impl<'a> Item<'a> {
    /// The items as the bar shows them: one for all failures of the same kind.
    fn together(items: Vec<Self>) -> Vec<Self> {
        let mut all: Vec<Self> = Vec::new();
        for item in items {
            let kind = |item: &Self| match &item.what {
                What::Job(row) if row.phase == Phase::Failed => {
                    Some((row.job.app_id.clone(), row.job.work.symbol.clone()))
                }
                _ => None,
            };
            let first = kind(&item).and_then(|this| {
                all.iter_mut()
                    .find(|first| kind(first).as_ref() == Some(&this))
            });
            match (first, item.what) {
                (Some(first), What::Job(row)) => {
                    first.speaks |= item.speaks;
                    first.with.push(*row);
                }
                (_, what) => all.push(Self { what, ..item }),
            }
        }
        all
    }
}

impl Item<'_> {
    /// What failed, for the bar.
    fn failure(&self) -> String {
        match &self.what {
            What::Job(row) if !self.with.is_empty() => {
                activity_panel::failed_together(row.job, self.with.len() + 1)
            }
            What::Job(row) => row.job.work.label.clone(),
            _ => String::new(),
        }
    }

    fn on_call(&self) -> bool {
        matches!(self.what, What::Note(note) if note.draft.on_call)
    }

    fn share(&self) -> Option<f32> {
        match &self.what {
            What::TimeUp => None,
            What::Timer(timer) => Some(timer_share(*timer)),
            What::Job(row) => job_share(row),
            What::Music(player) => track_share(player),
            What::Note(note) => note.draft.value.map(|value| f32::from(value) / 100.0),
        }
    }

    /// What a screen reader says for it.
    fn name(&self) -> String {
        match &self.what {
            What::TimeUp => tr("shell-alarm-timer").into(),
            What::Music(player) => Shell::media_name(player),
            What::Note(note) => format!("{}, {}", note.draft.summary, note_state(note)),
            What::Timer(timer) => format!(
                "{}, {}",
                tr("shell-live-timer"),
                countdown_text(timer.left())
            ),
            What::Job(row) => {
                let label = &row.job.work.label;
                match row.phase {
                    Phase::Failed => {
                        let mut words = vec![self.failure()];
                        if self.with.is_empty() && !activity_panel::names_failure(row.job) {
                            words.push(tr("shell-failed").into());
                        }
                        for row in std::iter::once(&**row).chain(&self.with) {
                            let reason = activity_panel::failure_reason(row.job);
                            if !words.contains(&reason) {
                                words.push(reason);
                            }
                        }
                        words.join(", ")
                    }
                    Phase::Done => format!("{label}, {}", tr("shell-done")),
                    Phase::Running => figure(row)
                        .map_or_else(|| label.clone(), |figure| format!("{label}, {figure}")),
                }
            }
        }
    }
}

/// How long a call has lasted, or how far the progress is.
fn note_state(note: &Notification) -> String {
    if note.draft.on_call {
        elapsed_text(note.received_at.elapsed())
    } else {
        percent(f32::from(note.draft.value.unwrap_or_default()) / 100.0)
    }
}

impl Shell {
    fn live_items(&self) -> Vec<Item<'_>> {
        let now = Instant::now();
        let received = self
            .activity
            .snapshot
            .as_ref()
            .map_or(now, |snapshot| snapshot.received);
        let mut items: Vec<Item<'_>> = self
            .activity_rows()
            .into_iter()
            .filter(|row| !is_running_clock_timer(row.job))
            .map(|row| {
                let age =
                    Duration::from_millis(row.job.age_ms) + now.saturating_duration_since(received);
                Item {
                    speaks: match row.phase {
                        Phase::Running => false,
                        Phase::Done => true,
                        Phase::Failed => age < SPEAKS,
                    },
                    ends_in: (row.phase == Phase::Running)
                        .then_some(row.job.work.eta_ms)
                        .flatten()
                        .map(|eta| Duration::from_millis(eta).saturating_sub(age)),
                    what: What::Job(Box::new(row)),
                    with: Vec::new(),
                }
            })
            .collect();
        items.extend(self.live.timer.map(|timer| Item {
            what: What::Timer(timer),
            speaks: false,
            ends_in: Some(timer.left()),
            with: Vec::new(),
        }));
        items.extend(self.live.time_up.then_some(Item {
            what: What::TimeUp,
            speaks: true,
            ends_in: None,
            with: Vec::new(),
        }));
        items.extend(self.live_player().map(|player| Item {
            what: What::Music(player),
            speaks: false,
            ends_in: None,
            with: Vec::new(),
        }));
        items.extend(
            self.notification
                .snapshot()
                .into_iter()
                .flat_map(|snapshot| &snapshot.active)
                .filter(|note| note.is_live() && (note.draft.on_call || self.activity_enabled()))
                .map(|note| Item {
                    what: What::Note(note),
                    speaks: false,
                    ends_in: None,
                    with: Vec::new(),
                }),
        );
        items.sort_by_key(Item::order);
        items
    }

    /// Whether the first has words. A recording and a phone have their own, so
    /// only news and a call have some beside them.
    fn live_speaks(&self, items: &[Item<'_>]) -> bool {
        items.first().is_some_and(|item| {
            item.speaks || item.on_call() || self.recording.is_none() && self.live.phones.is_empty()
        })
    }

    pub(crate) fn has_live_items(&self) -> bool {
        self.recording.is_some() || !self.live.phones.is_empty() || !self.live_items().is_empty()
    }

    /// Whether the bar shows the clock, which what is going on stands beside.
    fn clock_placed(&self) -> bool {
        Section::ALL.iter().any(|section| {
            self.desired_settings
                .layout
                .items(*section)
                .iter()
                .any(|item| item.enabled() && item.id() == CLOCK)
        })
    }

    /// Whether what is going on needs a place of its own.
    pub(crate) fn live_apart(&self) -> bool {
        !self.clock_placed() && self.has_live_items()
    }

    /// The item of the bar that the panel opens from.
    pub(crate) fn live_anchor(&self) -> &'static str {
        if self.clock_placed() {
            "bar-island-builtin.clock"
        } else {
            "bar-island-builtin.activity"
        }
    }

    pub(crate) fn live_message(&mut self, message: LiveMessage) -> Task<Message> {
        match message {
            LiveMessage::ExtendTimer => alarms::extend_timer(),
            LiveMessage::StopTimer => alarms::stop_timer(),
            LiveMessage::TimeUp(more) => alarms::answer(
                Source::Timer,
                if more {
                    Answer::Snooze
                } else {
                    Answer::Dismiss
                },
            ),
            LiveMessage::Phones(views) => {
                self.live.phones = views;
                return self.sync_activity_panel();
            }
            LiveMessage::StopPhones(views) => {
                self.quiet = true;
                return Task::future(phone_link::stop_views(views)).discard();
            }
        }
        self.quiet = true;
        Task::none()
    }

    pub(crate) fn live_alarm(&mut self, notice: &Notice) -> Task<Message> {
        match notice {
            Notice::Timer(timer) => self.live.timer = *timer,
            Notice::Ring(card) if card.source == Source::Timer => self.live.time_up = true,
            Notice::Stop(Source::Timer) => self.live.time_up = false,
            _ => return Task::none(),
        }
        self.sync_activity_panel()
    }

    /// How often what is shown changes by itself.
    pub(super) fn live_tick(&self) -> Option<Duration> {
        let items = self.live_items();
        if self.activity_panel_window().is_some() {
            return items
                .iter()
                .any(|item| {
                    item.ends_in.is_some()
                        || item.on_call()
                        || matches!(item.what, What::Music(player) if player.status == Status::Playing)
                })
                .then_some(SECOND);
        }
        if items.iter().any(|item| {
            item.speaks && matches!(&item.what, What::Job(row) if row.phase == Phase::Failed)
        }) {
            return Some(SECOND);
        }
        let words = usize::from(self.live_speaks(&items));
        items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                let ring = |length: Duration| (length / RING_STEPS).max(SECOND);
                match &item.what {
                    What::Timer(_) if index < words => Some(SECOND),
                    What::Note(note) if index < words && note.draft.on_call => Some(SECOND),
                    What::Timer(timer) => {
                        Some(ring(Duration::from_millis(timer.total.unsigned_abs())))
                    }
                    What::Music(player) if index >= words && player.status == Status::Playing => {
                        player.duration().map(ring)
                    }
                    _ => None,
                }
            })
            .min()
    }

    pub(super) fn live_ticked(&mut self) {
        // The bar shows only the date and the time over an open panel.
        self.redraw_only = match self.activity_panel_window() {
            Some(_) if self.notification.passive_activity_open() => None,
            None if !self.secondary_bars.is_empty() => None,
            Some(panel) => Some(panel),
            None => Some(self.panel),
        };
    }

    fn live_symbol<'a>(&self, item: &Item<'_>, size: f32, look: &Look) -> Element<'a, Message> {
        let (name, tint) = match &item.what {
            What::TimeUp => ("circle-check", look.ok),
            What::Music(player) => return self.cover(player, size, size / 4.0),
            What::Note(note) => return self.note_picture(note, size),
            What::Timer(_) => ("timer", look.fg),
            What::Job(row) => match row.phase {
                Phase::Running => return symbol(row.job, size, look.fg),
                Phase::Failed => ("circle-alert", look.err),
                Phase::Done => ("circle-check", look.ok),
            },
        };
        enz_icon(name).size(size).tint(tint).into_element()
    }

    fn note_picture(&self, note: &Notification, size: f32) -> Element<'static, Message> {
        self.row_picture(
            &note.draft.summary,
            note.draft.image.as_ref(),
            note.origin.app_icon.as_deref(),
            &note.origin.icon,
            size,
            false,
        )
    }

    fn live_ring<'a>(&self, item: &Item<'_>, size: f32, look: &Look) -> Element<'a, Message> {
        let glyph = match &item.what {
            // The cover fills the ring, a little apart from it.
            What::Music(player) => {
                let inner = size - 8.0;
                self.cover(player, inner, inner / 2.0)
            }
            _ => self.live_symbol(item, (size * 0.52).round(), look),
        };
        let glyph = container(glyph).center(size);
        let failed = matches!(&item.what, What::Job(row) if row.phase == Phase::Failed);
        let steps = RING_STEPS as f32;
        let tokens = GaugeTokens {
            track_color: if failed { look.err } else { look.track },
            ..GaugeTokens::from_palette(&self.tokens().palette)
        };
        let share = item.share().unwrap_or(0.0);
        let ring = enz_gauge((share * steps).ceil() / steps)
            .diameter(size)
            .track_width(if size < 30.0 { 2.0 } else { 2.5 })
            .value_text("")
            .fill(look.accent)
            .tokens(tokens)
            // Each step lands at once instead of being animated.
            .reduced_motion(true)
            .into_element();
        stack![ring, glyph].into()
    }

    // The width for a name beside the clock, within what the sides of the bar leave.
    fn live_room(&self, look: &Look, state: bool) -> f32 {
        let most = if self.bar_size.width < NARROW {
            NARROW_WORDS
        } else {
            WORDS
        };
        let Some((_, geometry)) = &self.bar_geometry else {
            return most;
        };
        let (mut left, mut right) = (0.0_f32, geometry.size.width);
        for island in &geometry.islands {
            let within = |section| {
                let items = self.desired_settings.layout.items(section);
                items.iter().any(|item| item.id() == island.key)
            };
            if within(Section::Start) {
                left = left.max(island.clip.x + island.clip.width);
            } else if !within(Section::Middle) && island.key != "builtin.sharing" {
                right = right.min(island.clip.x);
            }
        }
        // The time, the symbol and the space around them, in heights of the text.
        let rest = if state { 14.0 } else { 11.0 } * look.text;
        (right - left - rest).clamp(0.0, most)
    }

    fn live_words<'a>(&self, item: &Item<'_>, look: &Look) -> Element<'a, Message> {
        let text = look.text;
        let state = matches!(&item.what, What::Note(_))
            || matches!(&item.what, What::Job(row) if match row.phase {
                Phase::Running => figure(row).is_some(),
                Phase::Failed => item.with.is_empty() && !activity_panel::names_failure(row.job),
                Phase::Done => true,
            });
        let room = self.live_room(look, state);
        let label = |label: &str, weight| {
            container(
                enz_text(label.to_owned())
                    .size_px(text)
                    .weight_rung(weight)
                    .color(look.fg)
                    .single_line_elided()
                    .into_element(),
            )
            .width(Length::Shrink.max(room))
        };
        let symbol = if matches!(item.what, What::Music(_) | What::Note(_)) {
            look.icon + 4.0
        } else {
            look.icon
        };
        let mut words = row![self.live_symbol(item, symbol, look)]
            .spacing(7)
            .align_y(Alignment::Center);
        match &item.what {
            What::TimeUp => {
                words = words.push(label(tr("shell-alarm-timer"), WeightRung::Semibold));
            }
            What::Music(player) => {
                words = words.push(label(&Self::media_title(player), WeightRung::Medium));
                if player.status != Status::Playing {
                    words = words.push(
                        enz_icon("pause")
                            .size(look.icon - 3.0)
                            .tint(look.muted)
                            .into_element(),
                    );
                }
            }
            What::Note(note) => {
                words = words.push(label(&note.draft.summary, WeightRung::Medium));
                let tint = if note.draft.on_call {
                    look.ok
                } else {
                    look.muted
                };
                words = words.push(figure_text(note_state(note), text, tint));
            }
            What::Timer(timer) => {
                words = words.push(figure_text(countdown_text(timer.left()), text, look.fg));
            }
            What::Job(row) => {
                let name = if row.phase == Phase::Failed {
                    item.failure()
                } else {
                    row.job.work.label.clone()
                };
                words = words.push(label(
                    &name,
                    if row.phase == Phase::Running {
                        WeightRung::Medium
                    } else {
                        WeightRung::Semibold
                    },
                ));
                let state = match row.phase {
                    Phase::Running => figure(row),
                    Phase::Failed => state.then(|| tr("shell-failed").to_owned()),
                    Phase::Done => Some(tr("shell-done").to_owned()),
                };
                if let Some(state) = state {
                    words = words.push(figure_text(state, text, look.muted));
                }
            }
        }
        words.into()
    }

    /// The answers to something that has just ended, on the bar.
    fn live_answers<'a>(&self, item: &Item<'_>) -> Vec<Element<'a, Message>> {
        let answer = |label: &'static str, id: &'static str, message| {
            enz_button(label, message)
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .id(id.into())
                .into_element()
        };
        match &item.what {
            What::TimeUp => vec![
                answer(
                    tr("shell-live-one-more-minute"),
                    "live-more-time",
                    Message::Live(LiveMessage::TimeUp(true)),
                ),
                answer(
                    tr("shell-stop"),
                    "live-time-up",
                    Message::Live(LiveMessage::TimeUp(false)),
                ),
            ],
            What::Job(row) if row.phase == Phase::Failed => {
                let again: Vec<String> = std::iter::once(&**row)
                    .chain(&item.with)
                    .filter(|row| row.retry == Action::Offered)
                    .map(|row| row.job.id.clone())
                    .collect();
                if again.is_empty() {
                    return Vec::new();
                }
                vec![answer(
                    tr("shell-try-again"),
                    "live-retry",
                    Message::Activity(ActivityMessage::RetryAll(again)),
                )]
            }
            _ => Vec::new(),
        }
    }

    pub(crate) fn phone_in(&self, section: Section) -> bool {
        !self.live.phones.is_empty()
            && (self.live_apart() && section == Section::End
                || self
                    .desired_settings
                    .layout
                    .items(section)
                    .iter()
                    .any(|item| item.enabled() && item.id() == CLOCK))
    }

    /// What is going on, for the bar.
    fn live_part(&self, width: f32) -> Element<'_, Message> {
        use crate::notification_panel::Message as Panel;
        let items = Item::together(self.live_items());
        let look = self.activity_look();
        let mut part = row![].align_y(Alignment::Center);
        let mut recording = self.recording_indicator();
        // A call comes before the recording.
        if !items.first().is_some_and(Item::on_call) {
            part = part.push(recording.take());
        }
        part = part.push(self.phone_indicator(&look, width));
        let in_words = usize::from(self.live_speaks(&items));
        if let Some(first) = items.first() {
            let size = f32::from(self.metrics.icon) + 7.0;
            let room = if self.bar_size.width < NARROW {
                NARROW_RINGS
            } else {
                RINGS
            };
            let mut shown = row![].spacing(8).align_y(Alignment::Center);
            if in_words > 0 {
                shown = shown.push(self.live_words(first, &look));
            }
            // The rest steps aside while something says that it has ended.
            let others = if first.speaks {
                &[]
            } else {
                &items[in_words..]
            };
            // One more fits in place of its count.
            let rings = if others.len() == room + 1 {
                room + 1
            } else {
                room
            };
            for item in others.iter().take(rings) {
                shown = shown.push(self.live_ring(item, size, &look));
            }
            if others.len() > rings {
                shown = shown.push(figure_text(
                    format!("+{}", others.len() - rings),
                    look.text,
                    look.muted,
                ));
            }
            let names: Vec<_> = items.iter().map(Item::name).collect();
            part = part.push(
                mouse_area(activity_trigger(
                    shown.into(),
                    self.metrics,
                    "bar-activity",
                    tr!("shell-live-open", "items" => names.join("; ")),
                ))
                .on_enter(Message::Notification(Panel::ActivityTriggerHover(true)))
                .on_exit(Message::Notification(Panel::ActivityTriggerHover(false))),
            );
            let answers = self.live_answers(first);
            if first.speaks && !answers.is_empty() {
                let end = f32::from(self.metrics.bar_padding(4));
                part = part.push(
                    container(row(answers).spacing(6)).padding(iced::Padding::default().right(end)),
                );
            }
        }
        part.push(recording).into()
    }

    /// Who sees or controls the computer from a phone, and the way to end that.
    fn phone_indicator(&self, look: &Look, width: f32) -> Option<Element<'_, Message>> {
        use crate::notification_panel::Message as Panel;
        let phones = &self.live.phones;
        let first = &phones.first()?.device_name;
        let names: BTreeSet<_> = phones.iter().map(|view| &view.device_name).collect();
        let words = if names.len() > 1 {
            tr!("shell-shared-with-phones", "count" => names.len())
        } else {
            tr!("shell-shared-with-phone", "phone" => first.clone())
        };
        let room = if width < NARROW { NARROW_WORDS } else { WORDS };
        let shown = row![
            recording_dot(self.tokens().palette.destructive),
            container(
                enz_text(words.clone())
                    .size_px(look.text)
                    .weight_rung(WeightRung::Medium)
                    .color(look.fg)
                    .single_line_elided()
                    .into_element()
            )
            .width(Length::Shrink.max(room)),
        ]
        .spacing(7)
        .align_y(Alignment::Center);
        let trigger = mouse_area(activity_trigger(
            shown.into(),
            self.metrics,
            "bar-phones",
            tr!("shell-live-open", "items" => words),
        ))
        .on_enter(Message::Notification(Panel::ActivityTriggerHover(true)))
        .on_exit(Message::Notification(Panel::ActivityTriggerHover(false)));
        let stop = stop_phones_button(
            phones.iter().map(|view| view.id.clone()).collect(),
            width < NARROW,
        );
        let end = f32::from(self.metrics.bar_padding(4));
        Some(
            row![
                container(trigger).width(Length::Fluid(
                    iced::advanced::graphics::core::length::Constraint::Max
                )),
                container(stop).padding(iced::Padding::default().right(end))
            ]
            .align_y(Alignment::Center)
            .into(),
        )
    }

    /// What is going on, in a bar without the clock.
    pub(crate) fn live_item(&self, width: f32) -> Option<Element<'_, Message>> {
        self.live_apart().then(|| self.live_part(width))
    }

    /// The clock, which grows to show what is going on. The date makes room
    /// for it, and comes back while the panel below shows it all.
    pub(crate) fn live_clock(&self, width: f32) -> Element<'_, Message> {
        use crate::notification_panel::Message as Panel;
        let look = self.activity_look();
        let open =
            self.activity_panel_window().is_some() && !self.notification.passive_activity_open();
        let grown = !open && self.has_live_items();
        let words = |text: &str| {
            enz_text(text.to_owned())
                .size_px(look.text)
                .weight_rung(WeightRung::Medium)
                .announce(false)
                .into_element()
        };
        let (date, time) = self.clock.rsplit_once("   ").unwrap_or(("", &self.clock));
        let clock = enzimos_shell::bar_item::trigger(
            enz_clickable(
                row![
                    reveal_width(
                        container(words(date)).padding(iced::Padding::default().right(12.0)),
                        !grown
                    ),
                    words(time),
                ]
                .align_y(Alignment::Center),
                Message::Notification(if open {
                    Panel::ToggleActivity
                } else {
                    Panel::ToggleCalendar
                }),
            ),
            self.metrics,
        )
        .align_y(Alignment::Center)
        .aria_label(tr!("shell-open-the-calendar", "arg0" => self.clock.clone()))
        .id("clock-trigger".into())
        .into_element();
        let part: Element<'_, Message> = if grown {
            let line = look.divider;
            row![
                container(space())
                    .width(1)
                    .height(16)
                    .style(move |_| container::Style {
                        background: Some(line.into()),
                        ..Default::default()
                    }),
                self.live_part(width),
            ]
            .spacing(4)
            .align_y(Alignment::Center)
            .into()
        } else {
            space().into()
        };
        // The reveal measures without a width limit, which would hide Stop.
        let detail = if grown && !self.live.phones.is_empty() {
            part
        } else {
            reveal_width(part, grown)
        };
        row![clock, detail].align_y(Alignment::Center).into()
    }

    fn live_row_height(&self) -> f32 {
        2.0 * activity_panel::ROW_PADDING + PANEL_RING.max(ButtonSize::Sm.tokens().height)
    }

    /// A call or progress has a second line under its name.
    fn note_row_height(&self) -> f32 {
        let m = self.panel_metrics();
        2.0 * activity_panel::ROW_PADDING
            + PANEL_RING.max(m.body + activity_panel::LINE_GAP + m.small)
    }

    /// Finished rows can be cleared together once there are several.
    fn live_clearable(items: &[Item<'_>]) -> bool {
        items
            .iter()
            .filter(|item| matches!(&item.what, What::Job(row) if row.phase != Phase::Running))
            .count()
            > 1
    }

    pub(crate) fn activity_panel_size(&self) -> iced::Size {
        let items = self.live_items();
        let m = self.panel_metrics();
        let music = items.iter().any(|item| matches!(item.what, What::Music(_)));
        let extra = usize::from(self.recording.is_some()) + self.live.phones.len();
        let rows = items.len() + extra - usize::from(music);
        let player = match (music, rows > 0) {
            (true, true) => self.player_height() + PLAYER_GAP,
            (true, false) => self.player_height(),
            _ => 0.0,
        };
        let items_height: f32 = items
            .iter()
            .map(|item| match &item.what {
                What::Job(row) => activity_panel::row_height(row, m),
                What::Music(_) => 0.0,
                What::Note(_) => self.note_row_height(),
                _ => self.live_row_height(),
            })
            .sum();
        let header = if Self::live_clearable(&items) {
            activity_panel::HEADER + m.gap
        } else {
            0.0
        };
        let height = 2.0 * m.inset
            + player
            + header
            + extra as f32 * self.live_row_height()
            + items_height
            + rows.saturating_sub(1) as f32;
        iced::Size::new(
            PANEL_WIDTH,
            height.min(activity_panel::MAX_PANEL_HEIGHT).ceil(),
        )
    }

    /// A row of the panel for something other than background work.
    fn live_row<'a>(
        &self,
        ring: Element<'a, Message>,
        label: &str,
        value: Option<String>,
        buttons: Vec<Element<'a, Message>>,
        look: &Look,
    ) -> Element<'a, Message> {
        let summary = value
            .iter()
            .fold(label.to_owned(), |all, value| format!("{all}, {value}"));
        let mut content = row![
            container(ring).center(PANEL_RING),
            container(
                enz_text(label.to_owned())
                    .size_px(look.text)
                    .weight_rung(WeightRung::Semibold)
                    .color(look.fg)
                    .single_line_elided()
                    .into_element(),
            )
            .width(if value.is_some() {
                Length::Shrink.max(LABEL)
            } else {
                Length::Fill
            }),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        if let Some(value) = value {
            content = content.push(
                container(
                    enz_text(value)
                        .size_px(look.text)
                        .weight_rung(WeightRung::Medium)
                        .tabular_figures(true)
                        .color(look.muted)
                        .single_line_elided()
                        .into_element(),
                )
                .align_right(Length::Fill)
                .padding(iced::Padding::default().right(6.0)),
            );
        }
        let content = buttons.into_iter().fold(content, iced::widget::Row::push);
        SemanticsContainer::new(
            container(content)
                // The label lines up with those of the background work.
                .padding(iced::Padding::default().left(6.0).right(12.0))
                .center_y(self.live_row_height()),
            Semantics::new(Role::Group).label(summary),
        )
        .into()
    }

    fn live_note_row<'a>(
        &self,
        item: &Item<'_>,
        note: &'a Notification,
        look: &Look,
    ) -> Element<'a, Message> {
        use crate::notification_panel::Message as Panel;
        let draft = &note.draft;
        let small = look.text - 1.0;
        let detail = draft.body.lines().find(|line| !line.trim().is_empty());
        let (picture, under) = if draft.on_call {
            (
                self.note_picture(note, PANEL_RING),
                figure_text(note_state(note), small, look.ok),
            )
        } else {
            let state = note_state(note);
            let under = detail.map_or_else(|| state.clone(), |line| format!("{state} · {line}"));
            (
                self.live_ring(item, PANEL_RING, look),
                enz_text(under)
                    .size_px(small)
                    .tabular_figures(true)
                    .color(look.muted)
                    .single_line_elided()
                    .width(Length::Fill)
                    .into_element(),
            )
        };
        let words = column![
            enz_text(draft.summary.clone())
                .size_px(look.text)
                .weight_rung(WeightRung::Semibold)
                .color(look.fg)
                .single_line_elided()
                .width(Length::Fill)
                .into_element(),
            under,
        ]
        .spacing(activity_panel::LINE_GAP)
        .width(Length::Fill);
        let mut content = row![container(picture).center(PANEL_RING), words]
            .spacing(6)
            .align_y(Alignment::Center);
        let ready = self.note_ready(note);
        for action in draft
            .actions
            .iter()
            .filter(|action| !matches!(action.key.as_str(), "default" | "inline-reply"))
            .take(2)
        {
            content = content.push(
                enz_button(
                    action.label.clone(),
                    Message::Notification(Panel::Invoke(note.key, action.key.clone())),
                )
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .enabled(ready)
                .id(format!("live-note:{}:{}", note.key.id, action.key).into())
                .into_element(),
            );
        }
        SemanticsContainer::new(
            container(content)
                .padding(iced::Padding::default().left(6.0).right(12.0))
                .center_y(self.note_row_height()),
            Semantics::new(Role::Group).label(item.name()),
        )
        .into()
    }

    pub(crate) fn activity_view(&self) -> Element<'_, Message> {
        let look = self.activity_look();
        let m = self.panel_metrics();
        let items = self.live_items();
        let button = |label: &'static str, id: &'static str, message| {
            enz_button(label, message)
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .id(id.into())
                .into_element()
        };
        let mut rows: Vec<Element<'_, Message>> = Vec::new();
        let received = self.activity.snapshot.as_ref().map(|s| s.received);
        for item in &items {
            rows.push(match &item.what {
                What::Music(_) => continue,
                What::Job(row) => self.activity_row(row, &look, received),
                What::Note(note) => self.live_note_row(item, note, &look),
                What::TimeUp => self.live_row(
                    self.live_symbol(item, 20.0, &look),
                    tr("shell-alarm-timer"),
                    None,
                    self.live_answers(item),
                    &look,
                ),
                What::Timer(timer) => self.live_row(
                    self.live_ring(item, PANEL_RING, &look),
                    tr("shell-live-timer"),
                    Some(countdown_text(timer.left())),
                    vec![
                        button(
                            tr("shell-live-one-more-minute"),
                            "live-extend-timer",
                            Message::Live(LiveMessage::ExtendTimer),
                        ),
                        button(
                            tr("shell-stop"),
                            "live-stop-timer",
                            Message::Live(LiveMessage::StopTimer),
                        ),
                    ],
                    &look,
                ),
            });
        }
        // A call comes before the recording and the phones.
        let calls = items
            .iter()
            .rposition(Item::on_call)
            .map_or(0, |last| last + 1);
        for view in self.live.phones.iter().rev() {
            let icon = enz_icon("smartphone").size(20.0).tint(look.fg);
            rows.insert(
                calls,
                self.live_row(
                    icon.into_element(),
                    match view.kind {
                        ViewKind::Desktop => tr("shell-phone-whole-desktop"),
                        ViewKind::Control => tr("shell-phone-keyboard-pointer"),
                        ViewKind::App => view.app_name.as_deref().unwrap_or_else(|| tr("shell-app")),
                    },
                    Some(view.device_name.clone()),
                    vec![stop_phones_button(vec![view.id.clone()], false)],
                    &look,
                ),
            );
        }
        if let Some(recording) = &self.recording {
            rows.insert(
                calls,
                self.live_row(
                    recording_dot(self.tokens().palette.destructive),
                    tr("shell-live-recording"),
                    Some(elapsed_text(recording.started.elapsed())),
                    vec![button(
                        tr("shell-stop"),
                        "live-stop-recording",
                        Message::StopRecording,
                    )],
                    &look,
                ),
            );
        }
        let mut content = column![].spacing(m.gap);
        let alone = rows.is_empty();
        if let Some(player) = self.player_view() {
            content = content.push(container(player).padding(
                iced::Padding::default().bottom(if alone { 0.0 } else { PLAYER_GAP - m.gap }),
            ));
        }
        if alone {
            return content.into();
        }
        let mut group = column![].width(Length::Fill);
        for (index, row) in rows.into_iter().enumerate() {
            if index > 0 {
                group = group.push(divider(look.divider));
            }
            group = group.push(row);
        }
        let fill = look.group;
        let group = SemanticsContainer::new(
            container(group)
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(fill.into()),
                    border: Border {
                        radius: 14.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
            Semantics::new(Role::Group).label(tr("shell-live-title")),
        );
        if Self::live_clearable(&items) {
            content = content.push(
                container(
                    enz_button(tr("shell-clear"), Message::Activity(ActivityMessage::Clear))
                        .kind(ButtonKind::Ghost)
                        .size(ButtonSize::Sm)
                        .aria_label(tr("shell-clear-finished-tasks"))
                        .into_element(),
                )
                .height(activity_panel::HEADER)
                .align_right(Length::Fill),
            );
        }
        content
            .push(enz_scroll_view(group).height(Length::Fill).into_element())
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }
}

fn stop_phones_button<'a>(views: Vec<String>, compact: bool) -> Element<'a, Message> {
    let id = format!("live-stop-phone:{}", views.join(","));
    let stop = Message::Live(LiveMessage::StopPhones(views));
    if compact {
        enz_button("", stop)
            .icon("square")
            .icon_position(enzui_widgets::button::ButtonIconPosition::Only)
            .tooltip(tr("shell-stop-sharing"))
    } else {
        enz_button(tr("shell-stop"), stop)
    }
    .kind(ButtonKind::Secondary)
    .size(ButtonSize::Sm)
    .aria_label(tr("shell-stop-sharing"))
    .id(id.into())
    .into_element()
}

pub(crate) fn recording_dot<'a>(danger: Color) -> Element<'a, Message> {
    container(space())
        .width(10)
        .height(10)
        .style(move |_| container::Style {
            background: Some(danger.into()),
            border: Border {
                radius: 5.0.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}
