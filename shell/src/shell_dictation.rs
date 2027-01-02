use super::{Message, Shell, window_settings};
use enzimos_shell::{
    commands::{DictationButton, DictationContact},
    compositor::ControlGeometry,
    i18n::tr,
    local_ai,
    reveal::Attachment,
    settings::BarEdge,
    system_dialog,
};
use enzui_core::live_region::Announcement;
use enzui_widgets::{
    button::{ButtonIconPosition, ButtonKind, ButtonSize, enz_button},
    frame_clock::{FrameClockPhase, enz_frame_clock},
    icon::enz_icon,
    progress_bar::enz_progress_bar,
    progress_text::enz_progress_text,
    semantics_container::SemanticsContainer,
    text::{TextSize, enz_text},
};
use iced::advanced::{
    Layout, Renderer as _, Widget, layout, renderer,
    widget::{Operation, Tree},
};
use iced::futures::SinkExt as _;
use iced::widget::{container, row};
use iced::{Alignment, Color, Element, Length, Rectangle, Size, Subscription, Task, mouse, window};
use std::{cell::Cell, path::PathBuf, rc::Rc, time::Duration};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::UnixStream;

const INTRO: Duration = Duration::from_millis(450);
const RESULT: Duration = Duration::from_millis(1500);
const TOUCHED: Duration = Duration::from_secs(4);
const BUTTON: f32 = 28.0;
const BUTTON_INSET: f32 = 3.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Status {
    #[default]
    Idle,
    Permission,
    DownloadSpeech,
    Ready,
    Listening,
    Transcribing,
    /// Cancelled, and the service still keeps the words for an undo.
    Cancelled,
    Inserted,
    Copied,
    NoMicrophone,
    NoModel,
    NothingHeard,
    Disabled,
    Failed,
}

impl Status {
    fn parse(line: &str) -> Option<Self> {
        Some(match line {
            "idle" => Self::Idle,
            "permission" => Self::Permission,
            "download-speech" => Self::DownloadSpeech,
            "listening" => Self::Listening,
            "transcribing" => Self::Transcribing,
            "cancelled" => Self::Cancelled,
            "inserted" => Self::Inserted,
            "copied" => Self::Copied,
            "no-microphone" => Self::NoMicrophone,
            "no-model" => Self::NoModel,
            "nothing-heard" => Self::NothingHeard,
            "disabled" => Self::Disabled,
            "failed" => Self::Failed,
            _ => return None,
        })
    }

    fn label(self) -> &'static str {
        match self {
            Self::Idle | Self::Permission | Self::DownloadSpeech => "",
            Self::Ready => tr("shell-dictation-ready"),
            Self::Listening => tr("shell-dictation-listening"),
            Self::Transcribing => tr("shell-dictation-transcribing"),
            Self::Cancelled => tr("shell-cancelled"),
            Self::Inserted => tr("shell-dictation-inserted"),
            Self::Copied => tr("shell-dictation-copied"),
            Self::NoMicrophone => tr("shell-dictation-no-microphone"),
            Self::NoModel => tr("shell-dictation-no-model"),
            Self::NothingHeard => tr("shell-dictation-nothing-heard"),
            Self::Disabled => tr("shell-dictation-disabled"),
            Self::Failed => tr("shell-dictation-failed"),
        }
    }

    fn surface(self) -> Option<Surface> {
        match self {
            Self::Idle => None,
            Self::Permission | Self::DownloadSpeech => Some(Surface::Permission),
            _ => Some(Surface::Indicator),
        }
    }

    fn finished(self) -> bool {
        self.surface() == Some(Surface::Indicator)
            && !matches!(self, Self::Listening | Self::Transcribing | Self::Cancelled)
    }

    fn buttons(self) -> [Option<DictationButton>; 2] {
        match self {
            Self::Listening => [Some(DictationButton::Cancel), Some(DictationButton::Done)],
            Self::Transcribing => [Some(DictationButton::Cancel), None],
            Self::Cancelled => [None, Some(DictationButton::Undo)],
            _ => [None, None],
        }
    }

    fn error(self) -> bool {
        self.finished() && !matches!(self, Self::Inserted | Self::Copied | Self::Ready)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Surface {
    Indicator,
    Permission,
}

impl Surface {
    fn class(self) -> &'static str {
        match self {
            Self::Indicator => "dev.enzim.Dictation",
            Self::Permission => "dev.enzim.DictationPermission",
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum Event {
    State(Status),
    Level(u8),
    Contact(DictationContact),
    Press(DictationButton),
    Pressed(u64, bool),
    TouchOver(u64),
    Watched,
    Reposition,
    Placed(Surface, BarEdge, Result<ControlGeometry, String>),
    Reveal(window::Id),
    BeginWave(u64),
    Expire(u64),
    Hidden(window::Id),
    Permission(bool),
    PermissionSent,
    Dismiss(window::Id),
    DownloadSpeech,
    DownloadQueued(Result<(), String>),
    DownloadTick,
    DismissDownload(window::Id),
}

#[derive(Default)]
pub(super) struct Dictation {
    status: Status,
    painted: Status,
    serial: u64,
    placing: bool,
    revealed: bool,
    indicator: Option<(window::Id, BarEdge, Attachment)>,
    size: Size,
    over: Option<Option<DictationButton>>,
    touched: bool,
    touch: u64,
    /// The state a button was already pressed in, so a second press changes nothing.
    pressed: Option<u64>,
    permission: Option<window::Id>,
    permission_answer: Option<bool>,
    pub(super) downloaded: bool,
    download_queuing: bool,
    download_error: Option<String>,
    download_progress: Vec<local_ai::download::Reading>,
    wave: bool,
    level: Rc<Cell<f32>>,
    phase: FrameClockPhase,
}

impl Dictation {
    pub(super) fn indicator(&self, id: window::Id) -> bool {
        self.indicator.is_some_and(|(window, ..)| window == id)
    }

    pub(super) fn permission(&self, id: window::Id) -> bool {
        self.permission == Some(id)
    }

    pub(super) fn owns(&self, id: window::Id) -> bool {
        self.indicator(id) || self.permission(id)
    }

    fn timer(&self) -> Task<Message> {
        let (delay, event) = match self.status {
            Status::Listening => (INTRO, Event::BeginWave(self.serial)),
            status if status.finished() => (RESULT, Event::Expire(self.serial)),
            _ => return Task::none(),
        };
        Task::perform(tokio::time::sleep(delay), move |()| {
            Message::Dictation(event)
        })
    }
}

fn socket() -> Option<PathBuf> {
    let runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    runtime
        .is_absolute()
        .then(|| runtime.join("enzimos-dictation/control.sock"))
}

// Reconnects at once after a disconnect; an absent service is retried less and less often.
fn reconnect_delay(failures: u32) -> Duration {
    Duration::from_secs(1 << failures.min(5)).min(Duration::from_secs(30))
}

fn updates() -> impl iced::futures::Stream<Item = Event> {
    iced::stream::channel(8, async |mut output| {
        let Some(path) = socket() else { return };
        let mut failures = 0;
        let mut undo = true;
        loop {
            failures += 1;
            let request: &[u8] = if std::mem::replace(&mut undo, true) {
                b"subscribe undo\n"
            } else {
                b"subscribe\n"
            };
            if let Ok(mut stream) = UnixStream::connect(&path).await
                && stream.write_all(request).await.is_ok()
            {
                failures = 0;
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                loop {
                    line.clear();
                    if !matches!((&mut reader).take(64).read_line(&mut line).await, Ok(n) if n > 0)
                        || !line.ends_with('\n')
                    {
                        break;
                    }
                    let line = line.trim_end();
                    let event = if let Some(status) = Status::parse(line) {
                        Event::State(status)
                    } else if let Some(level) = line
                        .strip_prefix("level ")
                        .and_then(|number| number.parse().ok())
                    {
                        Event::Level(level)
                    } else {
                        // A service without undo only knows the plain request.
                        undo = line != "unknown command" || request == b"subscribe\n";
                        break;
                    };
                    if output.send(event).await.is_err() {
                        return;
                    }
                }
                if !undo {
                    continue;
                }
                if output.send(Event::State(Status::Idle)).await.is_err() {
                    return;
                }
            }
            tokio::time::sleep(reconnect_delay(failures)).await;
        }
    })
}

async fn send(command: &'static [u8]) -> std::io::Result<()> {
    let path = socket().ok_or(std::io::ErrorKind::NotFound)?;
    UnixStream::connect(path).await?.write_all(command).await
}

impl Shell {
    pub(super) fn dictation_subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            Subscription::run(updates),
            if self.dictation.status == Status::DownloadSpeech
                && self.dictation.permission.is_some()
            {
                iced::time::every(Duration::from_millis(500)).map(|_| Event::DownloadTick)
            } else {
                Subscription::none()
            },
            if self.dictation.indicator.is_some() && !self.dictation.revealed {
                iced::event::listen_raw(|event, _, id| match event {
                    iced::Event::Window(window::Event::RedrawRequested(_)) => {
                        Some(Event::Reveal(id))
                    }
                    _ => None,
                })
            } else {
                Subscription::none()
            },
        ])
        .map(Message::Dictation)
    }

    pub(super) fn dictation_message(&mut self, event: Event) -> Task<Message> {
        let id = self.dictation.indicator.map(|(id, ..)| id);
        self.redraw_only = id;
        match event {
            Event::State(status) => self.dictation_state(status),
            Event::Level(level) if self.dictation.status == Status::Listening => {
                self.dictation.level.set(f32::from(level.min(100)) / 100.0);
                self.quiet = !self.dictation.wave || !self.tokens().motion.reduced_motion;
                Task::none()
            }
            Event::Contact(contact) => self.dictation_contact(contact),
            Event::Press(button) => self.press_dictation(button),
            Event::Pressed(serial, sent) => {
                if !sent && self.dictation.pressed == Some(serial) {
                    self.dictation.pressed = None;
                }
                self.quiet = true;
                Task::none()
            }
            Event::TouchOver(touch) if touch == self.dictation.touch => {
                self.dictation.touched = false;
                Task::none()
            }
            Event::Reposition => self.place_dictation(),
            Event::Placed(kind, bar, geometry) => {
                self.dictation.placing = false;
                if self.dictation.status.surface() != Some(kind) {
                    return self.place_dictation();
                }
                let geometry = match geometry {
                    Ok(geometry) => geometry,
                    Err(error) => {
                        eprintln!("enzimos-shell dictation: {error}");
                        return Task::none();
                    }
                };
                // prepare_overlay also resizes and centres an existing prompt.
                if kind == Surface::Permission
                    && let Some(id) = self.dictation.permission
                {
                    return crate::resize_chrome(id, Size::new(geometry.width, geometry.height));
                }
                let (id, open) = window::open(window_settings(
                    kind.class(),
                    geometry.width,
                    geometry.height,
                ));
                match kind {
                    Surface::Indicator => {
                        self.dictation.indicator = Some((id, bar, geometry.attachment));
                        self.dictation.size = Size::new(geometry.width, geometry.height);
                        self.dictation.revealed = false;
                    }
                    Surface::Permission => self.dictation.permission = Some(id),
                }
                open.map(Message::Opened)
            }
            Event::Reveal(id) if self.dictation.indicator(id) && !self.dictation.revealed => {
                self.dictation.revealed = true;
                Task::batch([self.dictation.timer(), self.watch_dictation()])
            }
            Event::BeginWave(serial)
                if serial == self.dictation.serial
                    && self.dictation.status == Status::Listening =>
            {
                self.dictation.wave = true;
                Task::none()
            }
            Event::Expire(serial) if serial == self.dictation.serial => {
                self.dictation_state(Status::Idle)
            }
            Event::Hidden(id)
                if self.dictation.indicator(id)
                    && self.dictation.status.surface() != Some(Surface::Indicator) =>
            {
                self.dictation.indicator = None;
                Task::batch([window::close(id), self.watch_dictation()])
            }
            Event::DismissDownload(id) if self.dictation.permission(id) => window::close(id),
            Event::Dismiss(id) if self.dictation.status == Status::DownloadSpeech => {
                self.dictation_message(Event::DismissDownload(id))
            }
            Event::Dismiss(_) => self.dictation_message(Event::Permission(false)),
            Event::DownloadSpeech if self.dictation.status == Status::DownloadSpeech => {
                self.dictation.download_queuing = true;
                self.dictation.download_error = None;
                Task::perform(
                    async {
                        tokio::task::spawn_blocking(local_ai::download_streaming_speech)
                            .await
                            .unwrap_or_else(|_| Err(tr("shell-model-download-interrupted").into()))
                    },
                    |result| Message::Dictation(Event::DownloadQueued(result)),
                )
            }
            Event::DownloadQueued(result) => {
                self.dictation.download_queuing = false;
                self.dictation.download_error = result.err();
                Task::none()
            }
            Event::DownloadTick => {
                self.dictation.download_progress = local_ai::STREAMING_ASSETS
                    .iter()
                    .filter_map(|id| local_ai::download::reading(id))
                    .collect();
                if !self.dictation.download_queuing && local_ai::streaming_speech_ready() {
                    self.dictation.downloaded = true;
                    self.dictation_state(Status::Ready)
                } else {
                    Task::none()
                }
            }
            Event::Permission(allowed) if self.dictation.status == Status::Permission => {
                let Some(id) = self.dictation.permission else {
                    return Task::none();
                };
                self.dictation.permission_answer = Some(allowed);
                window::close(id)
            }
            _ => {
                self.quiet = true;
                Task::none()
            }
        }
    }

    fn dictation_state(&mut self, status: Status) -> Task<Message> {
        if self.dictation.status == status && !status.finished() {
            self.quiet = true;
            return Task::none();
        }
        self.dictation.status = status;
        self.dictation.serial = self.dictation.serial.wrapping_add(1);
        if !matches!(status, Status::Listening | Status::Transcribing) {
            self.dictation.touched = false;
        }
        if status.surface() == Some(Surface::Indicator) {
            self.dictation.painted = status;
            self.dictation.wave = false;
            self.dictation.level.set(0.0);
            self.dictation.phase.set(0.0);
        }
        let timer = if self.dictation.indicator.is_some() && self.dictation.revealed {
            self.dictation.timer()
        } else {
            Task::none()
        };
        let close = self
            .dictation
            .permission
            .filter(|_| status.surface() != Some(Surface::Permission))
            .map_or_else(Task::none, window::close);
        let indicator = if status.surface() != Some(Surface::Indicator) && !self.dictation.revealed
        {
            self.dictation
                .indicator
                .take()
                .map_or_else(Task::none, |(id, ..)| window::close(id))
        } else {
            Task::none()
        };
        let watch = self.watch_dictation();
        Task::batch([timer, close, indicator, watch, self.place_dictation()])
    }

    fn dictation_contact(&mut self, contact: DictationContact) -> Task<Message> {
        match contact {
            DictationContact::Out => self.dictation.over = None,
            DictationContact::Over(button) => self.dictation.over = Some(button),
            DictationContact::Click(button) => return self.press_dictation(button),
            DictationContact::Tap(Some(button))
                if self.dictation.touched || button == DictationButton::Undo =>
            {
                return self.press_dictation(button);
            }
            DictationContact::Tap(_) => {
                self.dictation.touched = !self.dictation.touched;
                self.dictation.touch = self.dictation.touch.wrapping_add(1);
                let touch = self.dictation.touch;
                if self.dictation.touched {
                    return Task::perform(tokio::time::sleep(TOUCHED), move |()| {
                        Message::Dictation(Event::TouchOver(touch))
                    });
                }
            }
        }
        Task::none()
    }

    fn press_dictation(&mut self, button: DictationButton) -> Task<Message> {
        let serial = self.dictation.serial;
        if !self.dictation.status.buttons().contains(&Some(button))
            || self.dictation.pressed == Some(serial)
        {
            return Task::none();
        }
        self.dictation.pressed = Some(serial);
        let command: &[u8] = match button {
            DictationButton::Cancel => b"cancel\n",
            DictationButton::Done => b"stop\n",
            DictationButton::Undo => b"undo\n",
        };
        Task::perform(send(command), move |result| {
            if let Err(error) = &result {
                eprintln!("enzimos-shell dictation: {error}");
            }
            Message::Dictation(Event::Pressed(serial, result.is_ok()))
        })
    }

    fn watch_dictation(&self) -> Task<Message> {
        let areas = self
            .dictation
            .indicator
            .filter(|_| {
                self.dictation.revealed
                    && self.dictation.status.surface() == Some(Surface::Indicator)
            })
            .map(|(_, bar, attachment)| {
                let pill = Rectangle::with_size(self.dictation.size).shrink(
                    enzimos_shell::reveal::margins(bar == BarEdge::Bottom, attachment),
                );
                let pill = pill.shrink(self.dictation_padding(bar, attachment));
                let side = (BUTTON + 2.0 * BUTTON_INSET) * self.metrics.text_scale().max(1.0);
                let [left, right] = self.dictation.status.buttons();
                let area = |x| Rectangle {
                    x,
                    width: side,
                    ..pill
                };
                let buttons = [
                    left.map(|button| (button, area(pill.x))),
                    right.map(|button| (button, area(pill.x + pill.width - side))),
                ];
                (pill, buttons.into_iter().flatten().collect())
            });
        let compositor = self.compositor.clone();
        Task::perform(
            async move {
                let _ = compositor.watch_dictation(areas).await;
            },
            |()| Message::Dictation(Event::Watched),
        )
    }

    /// The room the indicator's content leaves to the curves that join it to the bar.
    fn dictation_padding(&self, bar: BarEdge, attachment: Attachment) -> iced::Padding {
        let radius = f32::from(self.metrics.radius);
        let (left, right) = attachment.insets(radius);
        let join = attachment.join(radius);
        let bottom = bar == BarEdge::Bottom;
        iced::Padding {
            top: if bottom { join } else { 0.0 },
            bottom: if bottom { 0.0 } else { join },
            left,
            right,
        }
    }

    /// The status between its two buttons. Hidden buttons stay there for screen readers.
    fn dictation_content<'a>(&self, status: Element<'a, Message>) -> Element<'a, Message> {
        let scale = self.metrics.text_scale().max(1.0);
        let side = BUTTON * scale;
        let shown = self.dictation.over.is_some()
            || self.dictation.touched
            || self.dictation.painted == Status::Cancelled;
        let wash = self.tokens().palette.overlay_hover();
        let button = |button: Option<DictationButton>| -> Element<'a, Message> {
            let Some(button) = button else {
                return iced::widget::space().into();
            };
            let (icon, label, kind) = match button {
                DictationButton::Cancel => ("x", tr("shell-cancel"), ButtonKind::Quiet),
                DictationButton::Done => ("check", tr("shell-done"), ButtonKind::Ghost),
                DictationButton::Undo => ("undo-2", tr("shell-undo"), ButtonKind::Quiet),
            };
            let over = self.dictation.over == Some(Some(button));
            let face = enz_button(label, Message::Dictation(Event::Press(button)))
                .kind(kind)
                .size(ButtonSize::Lg)
                .icon(icon)
                .icon_position(ButtonIconPosition::Only)
                .tooltip("")
                .width(side)
                .height(side)
                .id(format!("dictation-{}", button.name()).into())
                .into_element();
            let face = container(face).style(move |_| container::Style {
                background: over.then(|| wash.into()),
                border: iced::border::rounded(side / 2.0),
                ..container::Style::default()
            });
            Element::new(Veil {
                child: face.into(),
                shown,
            })
        };
        let [left, right] = self.dictation.painted.buttons();
        iced::widget::stack![
            container(status).center(Length::Fill),
            container(
                row![
                    button(left),
                    iced::widget::space().width(Length::Fill),
                    button(right)
                ]
                .align_y(Alignment::Center)
            )
            .padding([0.0, BUTTON_INSET * scale])
            .center_y(Length::Fill)
            .width(Length::Fill),
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    fn place_dictation(&mut self) -> Task<Message> {
        let Some(kind) = self.dictation.status.surface() else {
            return Task::none();
        };
        if self.dictation.placing
            || (kind == Surface::Indicator
                && (!self.bar_ready || self.dictation.indicator.is_some()))
        {
            return Task::none();
        }
        self.dictation.placing = true;
        let (metrics, bar, compositor) = (self.metrics, self.bar, self.compositor.clone());
        let (width, height) = match kind {
            Surface::Indicator => {
                let scale = metrics.text_scale().max(1.0);
                (156.0 * scale, 34.0 * scale)
            }
            Surface::Permission => (
                system_dialog::WIDTH,
                system_dialog::height(self.dictation_prompt_body(window::Id::unique()), 180.0),
            ),
        };
        let obstacle = self
            .assistant_popup_bounds()
            .filter(|_| kind == Surface::Permission)
            .map(|(output, panel, _)| (output.to_owned(), panel));
        Task::perform(
            async move {
                compositor
                    .prepare_overlay_avoiding(
                        kind.class(),
                        (width, height),
                        kind == Surface::Permission,
                        metrics,
                        bar,
                        obstacle,
                    )
                    .await
            },
            move |result| Message::Dictation(Event::Placed(kind, bar, result)),
        )
    }

    pub(super) fn dictation_closed(&mut self, id: window::Id) -> Task<Message> {
        if self.dictation.indicator(id) {
            self.dictation.indicator = None;
            return Task::none();
        }
        self.dictation.permission = None;
        if self.dictation.status == Status::DownloadSpeech {
            return self.dictation_state(Status::Idle);
        }
        let answer = self.dictation.permission_answer.take().unwrap_or(false);
        if self.dictation.status != Status::Permission {
            return Task::none();
        }
        Task::perform(
            async move {
                if let Err(error) = send(if answer { b"allow\n" } else { b"deny\n" }).await {
                    eprintln!("enzimos-shell dictation permission: {error}");
                }
            },
            |()| Message::Dictation(Event::PermissionSent),
        )
    }

    pub(super) fn dictation_view(&self, id: window::Id) -> Option<Element<'_, Message>> {
        if self.dictation.permission(id) {
            return Some(system_dialog::surface(
                self.dictation_prompt_body(id),
                &self.tokens().palette,
            ));
        }
        let (window, bar, attachment) = self.dictation.indicator?;
        if window != id {
            return None;
        }
        let status = self.dictation.painted;
        let theme = self.tokens();
        let palette = theme.palette;
        let bottom = bar == BarEdge::Bottom;
        let content: Element<'_, Message> = match status {
            Status::Listening if self.dictation.wave && theme.motion.reduced_motion => container(
                enz_progress_bar(self.dictation.level.get())
                    .bar_height(4.0)
                    .into_element(),
            )
            .width(70)
            .into(),
            Status::Listening if self.dictation.wave => self.dictation_wave(palette.accent),
            Status::Transcribing => enz_progress_text(status.label())
                .size(TextSize::Caption)
                .backdrop(palette.surface)
                .into_element(),
            Status::Cancelled => enz_text(status.label())
                .size(TextSize::Caption)
                .into_element(),
            _ => {
                let (icon, color) = match status {
                    Status::Listening => ("mic", palette.accent),
                    Status::Inserted | Status::Copied | Status::Ready => {
                        ("check", palette.tone_success_fg)
                    }
                    _ => ("circle-alert", palette.tone_error_fg),
                };
                row![
                    enz_icon(icon).size(15.0).tint(color).into_element(),
                    enz_text(status.label())
                        .size(TextSize::Caption)
                        .into_element(),
                ]
                .spacing(6)
                .align_y(Alignment::Center)
                .into()
            }
        };
        let announcement = if status.error() {
            Announcement::Alert
        } else {
            Announcement::Status
        };
        let status_region: Element<'_, Message> =
            SemanticsContainer::leaf(content, announcement.region(status.label()))
                .id("dictation-status".into())
                .into();
        let content = container(self.dictation_content(status_region))
            .center(Length::Fill)
            .padding(self.dictation_padding(bar, attachment));
        let mut popup = self.popup(
            id,
            self.dictation.revealed && self.dictation.status.surface() == Some(Surface::Indicator),
            attachment,
            Message::Dictation(Event::Hidden(id)),
        );
        popup.bottom = bottom;
        if matches!(attachment, Attachment::Island { .. }) {
            popup.radius = 18.0 * self.metrics.text_scale().max(1.0);
        }
        popup.glass = None;
        Some(crate::region::popup(content.into(), popup))
    }

    fn dictation_wave(&self, accent: Color) -> Element<'_, Message> {
        let phase = Rc::clone(&self.dictation.phase);
        let wave = Element::new(Wave {
            accent,
            phase: Rc::clone(&phase),
            level: Rc::clone(&self.dictation.level),
        });
        enz_frame_clock(wave, phase)
            .active(self.dictation.status == Status::Listening)
            .reduced_motion(false)
            .into_element()
    }

    /// The permission and model download prompts, laid out like the desktop's
    /// other system prompts.
    fn dictation_prompt_body(&self, id: window::Id) -> Element<'_, Message> {
        let palette = self.tokens().palette;
        if self.dictation.status != Status::DownloadSpeech {
            return system_dialog::body(
                [
                    system_dialog::header("mic", tr("shell-dictation-permission")),
                    system_dialog::message(tr("shell-dictation-permission-detail"), &palette),
                ],
                system_dialog::actions(
                    None,
                    [
                        enz_button(
                            tr("shell-dictation-deny"),
                            Message::Dictation(Event::Permission(false)),
                        )
                        .kind(ButtonKind::Secondary)
                        .id("dictation-permission-deny".into())
                        .into_element(),
                        enz_button(
                            tr("shell-dictation-allow"),
                            Message::Dictation(Event::Permission(true)),
                        )
                        .id("dictation-permission-allow".into())
                        .into_element(),
                    ],
                ),
            );
        }
        let running = self
            .dictation
            .download_progress
            .iter()
            .find(|state| state.pending());
        let detail = running.or_else(|| {
            self.dictation
                .download_progress
                .iter()
                .find(|state| matches!(state.phase, local_ai::download::Phase::Failed(_)))
        });
        let message = self
            .dictation
            .download_error
            .clone()
            .or_else(|| detail.map(local_ai::download::Reading::label))
            .unwrap_or_else(|| tr("shell-dictation-streaming-download-description").into());
        let close = enz_button(
            tr("shell-close"),
            Message::Dictation(Event::DismissDownload(id)),
        )
        .kind(ButtonKind::Secondary)
        .into_element();
        // The progress bar takes the Download button's place, so the prompt keeps its height.
        let actions = if let Some(progress) = running {
            row![
                container(
                    enz_progress_bar(progress.fraction())
                        .bar_height(4.0)
                        .label(&progress.label())
                        .into_element()
                )
                .width(Length::Fill),
                close,
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .into()
        } else {
            system_dialog::actions(
                None,
                [
                    close,
                    enz_button(
                        tr("shell-download"),
                        Message::Dictation(Event::DownloadSpeech),
                    )
                    .enabled(!self.dictation.download_queuing)
                    .id("dictation-download-speech".into())
                    .into_element(),
                ],
            )
        };
        system_dialog::body(
            [
                system_dialog::header("download", tr("shell-dictation-streaming-english")),
                system_dialog::message(message, &palette),
            ],
            actions,
        )
    }
}

/// Draws its child only while `shown`; assistive technology reaches it either way.
struct Veil<'a> {
    child: Element<'a, Message>,
    shown: bool,
}

impl Widget<Message, iced::Theme, iced::Renderer> for Veil<'_> {
    fn size(&self) -> Size<Length> {
        self.child.as_widget().size()
    }

    fn diff(&mut self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_mut(&mut self.child));
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) {
        self.child
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        tree.size = tree.children[0].size;
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        let layout = layout.child(&tree.children, 0);
        self.child.as_widget_mut().operate(
            &mut tree.children[0],
            layout,
            viewport,
            renderer,
            operation,
        );
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &iced::Event,
        layout: Layout,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        shell: &mut iced::advanced::Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let layout = layout.child(&tree.children, 0);
        self.child.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            shell,
            viewport,
        );
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        if self.shown {
            self.child.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout.child(&tree.children, 0),
                cursor,
                viewport,
            );
        }
    }
}

struct Wave {
    accent: Color,
    phase: FrameClockPhase,
    level: Rc<Cell<f32>>,
}

#[derive(Default)]
struct WaveState {
    time: Cell<f32>,
    envelope: Cell<f32>,
}

impl Widget<Message, iced::Theme, iced::Renderer> for Wave {
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        iced::advanced::widget::tree::Tag::of::<WaveState>()
    }

    fn state(&self) -> iced::advanced::widget::tree::State {
        iced::advanced::widget::tree::State::new(WaveState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(59.0.into(), 23.0.into())
    }

    fn layout(&mut self, tree: &mut Tree, _: &iced::Renderer, limits: &layout::Limits) {
        tree.size = layout::atomic(limits, 59.0, 23.0);
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _: &iced::Theme,
        _: &renderer::Style,
        layout: Layout,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<WaveState>();
        let time = self.phase.get();
        let elapsed = (time - state.time.replace(time)).clamp(0.0, 0.1);
        let level = self.level.get();
        let last = state.envelope.get();
        let rate = if level > last { 24.0 } else { 11.0 };
        let envelope = level + (last - level) * (-rate * elapsed).exp();
        state.envelope.set(envelope);

        let bounds = layout.bounds();
        for index in 0..9 {
            let offset = index as f32 - 4.0;
            let pulse = 0.55 + 0.45 * (time * 12.0 - offset * 0.85).cos();
            let taper = 1.0 - offset.abs() * 0.15;
            let height = 3.0 + 20.0 * envelope * taper * pulse;
            let color = Color {
                a: 1.0 - offset.abs() * 0.11,
                ..self.accent
            };
            renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle {
                        x: bounds.x + index as f32 * 7.0,
                        y: bounds.center_y() - height / 2.0,
                        width: 3.0,
                        height,
                    },
                    border: iced::border::rounded(2),
                    ..Default::default()
                },
                color,
            );
        }
    }
}
