#[path = "shell_live.rs"]
mod live;
#[path = "shell_activity_view.rs"]
mod view;

pub(crate) use live::{Live, LiveMessage, recording_dot};

use super::{Message, Shell};
use enzimos_shell::activity::{self, Event, Request, Requests, Snapshot, Windows};
use enzimos_shell::activity_panel::{self, Tray};
use enzimos_shell::i18n::tr;
use enzimos_shell::search::{AppTarget, catalogue};
use enzimos_shell::tr;
use iced::advanced::{Layout, Widget, layout, renderer, widget::Tree};
use iced::widget::{container, stack};
use iced::{Element, Length, Rectangle, Size, Subscription, Task, mouse};
use std::fmt::Write as _;
use std::time::Instant;

const SETTINGS: &str = "dev.enzim.Settings";

#[derive(Clone, Debug, Default)]
pub(crate) struct Activity {
    snapshot: Option<Snapshot>,
    gate: activity::RevealGate,
    reveal_generation: u64,
    windows: Windows,
    read_for: Vec<(u32, Option<String>)>,
    reading: bool,
    generation: u64,
    windows_current: bool,
    tray: Tray,
    requests: Option<Requests>,
}

impl Activity {
    fn invalidate_windows(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.windows_current = false;
    }

    fn visible<'a>(&self, snapshot: &'a Snapshot) -> Vec<&'a activity::Job> {
        activity::visible(snapshot, &self.windows)
            .into_iter()
            .filter(|job| {
                self.gate.is_revealed(job)
                    && (self.windows_current || job.work.visibility == activity::Visibility::Always)
            })
            .collect()
    }
}

#[derive(Clone, Debug)]
pub(crate) enum ActivityMessage {
    Service(Event),
    /// A later success settled the failures shown with this symbol.
    Settled(&'static str),
    Focus,
    Windows(u64, Result<Windows, String>),
    RevealCheck(u64),
    Tick,
    /// Asks a job's publisher to cancel or retry it.
    Ask(Request, String),
    /// Asks for another try of each of these.
    RetryAll(Vec<String>),
    /// Opens the app of a failure, by its ID and the job's symbol.
    Open(String, Option<String>),
    Launch(String),
    Dismiss(String),
    /// Dismisses every finished row.
    Clear,
}

impl Shell {
    fn activity_enabled(&self) -> bool {
        self.desired_settings.activity_status
    }

    pub(crate) fn dock_progress(&self, desktop_id: &str, launcher_entry: Option<u8>) -> Option<u8> {
        if !self.activity_enabled() {
            return None;
        }
        let app_id = desktop_id.strip_suffix(".desktop")?;
        let Some(snapshot) = &self.activity.snapshot else {
            return launcher_entry;
        };
        let mut jobs = snapshot
            .jobs
            .iter()
            .filter(|job| job.app_id == app_id && job.outcome.is_none());
        let Some(job) = jobs.next() else {
            return launcher_entry;
        };
        if jobs.next().is_some()
            || !self.activity.gate.is_revealed(job)
            || job.work.state == activity::State::Paused
            || (job.work.visibility != activity::Visibility::Always
                && (!self.activity.windows_current || self.activity.windows.is_origin(job)))
        {
            return None;
        }
        activity::fraction(job).map(|fraction| (fraction * 100.0).round() as u8)
    }

    pub(crate) fn activity_subscription(&self) -> Subscription<Message> {
        let tick = self.live_tick().map_or_else(Subscription::none, |period| {
            iced::time::every(period).map(|_| Message::Activity(ActivityMessage::Tick))
        });
        Subscription::batch([self.background_work_subscription(), tick])
    }

    fn background_work_subscription(&self) -> Subscription<Message> {
        let Some(endpoint) = activity::endpoint().filter(|_| self.activity_enabled()) else {
            return Subscription::none();
        };
        let needs_focus = self.activity.snapshot.as_ref().is_some_and(|snapshot| {
            snapshot
                .jobs
                .iter()
                .any(|job| job.work.visibility == activity::Visibility::WhenUnfocused)
        });
        Subscription::batch([
            activity::subscription(endpoint)
                .map(|event| Message::Activity(ActivityMessage::Service(event))),
            if needs_focus {
                self.compositor
                    .focus_changes()
                    .map(|()| Message::Activity(ActivityMessage::Focus))
            } else {
                Subscription::none()
            },
        ])
    }

    pub(crate) fn activity_message(&mut self, message: ActivityMessage) -> Task<Message> {
        match message {
            ActivityMessage::Service(Event::Snapshot(snapshot)) => {
                if !self.activity_enabled() {
                    return Task::none();
                }
                let now = Instant::now();
                self.activity
                    .tray
                    .sync(self.activity.snapshot.as_ref(), &snapshot);
                if self.activity.tray.failed_download(&snapshot) {
                    self.activity.tray.downloads_settled(
                        &snapshot,
                        &enzimos_shell::local_ai::download::readings(),
                    );
                }
                self.activity.gate.sync(&snapshot, now);
                let owners: Vec<(u32, Option<String>)> = snapshot
                    .jobs
                    .iter()
                    .filter(|job| job.work.visibility == activity::Visibility::WhenUnfocused)
                    .map(|job| (job.peer_pid, job.work.window_token.clone()))
                    .collect();
                self.activity.snapshot = Some(*snapshot);
                let reveal = self.schedule_activity_reveal(now);
                if !owners.is_empty()
                    && (!self.activity.windows_current
                        || owners
                            .iter()
                            .any(|owner| !self.activity.read_for.contains(owner)))
                {
                    self.activity.read_for = owners;
                    self.activity.invalidate_windows();
                    return Task::batch([reveal, self.read_activity_windows()]);
                }
                Task::batch([reveal, self.sync_activity_panel()])
            }
            ActivityMessage::Service(Event::Connected(requests)) => {
                self.activity.requests = Some(requests);
                self.quiet = true;
                Task::none()
            }
            ActivityMessage::Service(Event::Reply(reply)) => {
                self.activity.tray.answered(&reply);
                self.quiet = reply.error.is_none();
                Task::none()
            }
            ActivityMessage::Service(Event::Cleared) => {
                self.quiet = self.activity.snapshot.is_none();
                self.activity.tray.cleared(self.activity.snapshot.as_ref());
                self.activity.requests = None;
                self.activity.snapshot = None;
                self.activity.gate.clear();
                self.activity.reveal_generation = self.activity.reveal_generation.wrapping_add(1);
                self.activity.read_for.clear();
                self.activity.invalidate_windows();
                self.sync_activity_panel()
            }
            ActivityMessage::Focus => {
                // Only starts a read; the windows it finds may change the bar.
                self.quiet = false;
                self.activity.invalidate_windows();
                self.read_activity_windows()
            }
            ActivityMessage::Windows(generation, result) => {
                self.activity.reading = false;
                if generation != self.activity.generation {
                    // A focus change during the query needs a fresh read, not a stale reply.
                    return self.read_activity_windows();
                }
                self.quiet = false;
                self.activity.windows_current = result.is_ok();
                if let Ok(windows) = result {
                    self.activity.windows = windows;
                }
                self.sync_activity_panel()
            }
            ActivityMessage::RevealCheck(generation) => {
                if generation != self.activity.reveal_generation {
                    self.quiet = true;
                    return Task::none();
                }
                let now = Instant::now();
                let revealed = self
                    .activity
                    .snapshot
                    .as_ref()
                    .is_some_and(|snapshot| self.activity.gate.evaluate(snapshot, now));
                let next = self.schedule_activity_reveal(now);
                if !revealed {
                    self.quiet = true;
                    return next;
                }
                self.quiet = false;
                Task::batch([next, self.sync_activity_panel()])
            }
            ActivityMessage::Tick => {
                self.live_ticked();
                Task::none()
            }
            ActivityMessage::Ask(request, id) => {
                if self.activity.tray.ask(request, &id)
                    && !self
                        .activity
                        .requests
                        .as_ref()
                        .is_some_and(|requests| requests.send(request, &id))
                {
                    self.activity.tray.forget(request, &id);
                }
                Task::none()
            }
            ActivityMessage::RetryAll(ids) => Task::batch(
                ids.into_iter()
                    .map(|id| self.activity_message(ActivityMessage::Ask(Request::Retry, id)))
                    .collect::<Vec<_>>(),
            ),
            ActivityMessage::Open(app, symbol) => {
                let next = if app == SETTINGS {
                    Message::SettingsPage(match symbol.as_deref() {
                        Some("refresh-cw") => "updates",
                        Some("hard-drive") => "backups",
                        _ => "ai",
                    })
                } else {
                    Message::Activity(ActivityMessage::Launch(app))
                };
                match self.activity_panel_window() {
                    Some(panel) => self.queue_panel_action(panel, next),
                    None => Task::done(next),
                }
            }
            ActivityMessage::Launch(app) => {
                let compositor = self.compositor.clone();
                let root = self.root.clone();
                Task::perform(
                    async move {
                        let gone = || tr("shell-application-is-no-longer-installed").to_owned();
                        let target = tokio::task::spawn_blocking(move || {
                            let path = catalogue::installed_entry(&app)?;
                            let identity = catalogue::FileIdentity::capture(&path).ok()?;
                            Some(AppTarget::Desktop { path, identity })
                        })
                        .await
                        .ok()
                        .flatten()
                        .ok_or_else(gone)?;
                        compositor.launch_dock_app(&root, target).await
                    },
                    Message::NoticePosted,
                )
            }
            ActivityMessage::Settled(symbol) => {
                self.activity
                    .tray
                    .settled(symbol, self.activity.snapshot.as_ref());
                self.sync_activity_panel()
            }
            ActivityMessage::Dismiss(id) => {
                self.activity.tray.dismiss(&id);
                self.sync_activity_panel()
            }
            ActivityMessage::Clear => {
                let visible: Vec<activity::Job> =
                    self.visible_activity().into_iter().cloned().collect();
                let refs: Vec<&activity::Job> = visible.iter().collect();
                self.activity.tray.clear(&refs);
                self.sync_activity_panel()
            }
        }
    }

    fn read_activity_windows(&mut self) -> Task<Message> {
        if !self.activity_enabled() || std::mem::replace(&mut self.activity.reading, true) {
            return Task::none();
        }
        let compositor = self.compositor.clone();
        let generation = self.activity.generation;
        Task::perform(
            async move { compositor.activity_windows().await },
            move |result| Message::Activity(ActivityMessage::Windows(generation, result)),
        )
    }

    fn schedule_activity_reveal(&mut self, now: Instant) -> Task<Message> {
        let Some(deadline) = self
            .activity
            .snapshot
            .as_ref()
            .and_then(|snapshot| self.activity.gate.next_deadline(snapshot, now))
        else {
            return Task::none();
        };
        self.activity.reveal_generation = self.activity.reveal_generation.wrapping_add(1);
        let generation = self.activity.reveal_generation;
        let wait = deadline.saturating_duration_since(now);
        Task::perform(
            async move { tokio::time::sleep(wait).await },
            move |()| Message::Activity(ActivityMessage::RevealCheck(generation)),
        )
    }

    pub(crate) fn activity_settings_changed(&mut self) {
        if !self.activity_enabled() {
            self.activity.tray = Tray::default();
            self.activity.snapshot = None;
            self.activity.gate.clear();
            self.activity.reveal_generation = self.activity.reveal_generation.wrapping_add(1);
            self.activity.read_for.clear();
            self.activity.invalidate_windows();
        }
    }

    /// The panel was open and shows no longer: its failures leave the bar.
    pub(crate) fn activity_seen(&mut self) {
        let visible: Vec<activity::Job> = self.visible_activity().into_iter().cloned().collect();
        let refs: Vec<&activity::Job> = visible.iter().collect();
        self.activity.tray.seen(&refs);
    }

    fn visible_activity(&self) -> Vec<&activity::Job> {
        self.activity
            .snapshot
            .as_ref()
            .filter(|_| self.activity_enabled())
            .map(|snapshot| self.activity.visible(snapshot))
            .unwrap_or_default()
    }

    /// The background work the bar and its panel show.
    fn activity_rows(&self) -> Vec<activity_panel::Row<'_>> {
        if !self.activity_enabled() {
            return Vec::new();
        }
        self.activity.tray.rows(&self.visible_activity())
    }
}

fn activity_trigger<'a>(
    content: Element<'a, Message>,
    metrics: enzimos_shell::settings::Metrics,
    id: &'static str,
    label: String,
) -> Element<'a, Message> {
    let content = container(content)
        .padding([0.0, f32::from(metrics.bar_padding(10))])
        .width(Length::Shrink.min(28.0))
        .center_y(Length::Fill);
    let content = stack![content, Element::new(ActivityMousePress)];
    enzimos_shell::bar_item::trigger(
        enzui_widgets::clickable::enz_clickable(
            content,
            Message::Notification(crate::notification_panel::Message::ToggleActivity),
        ),
        metrics,
    )
    .padding(0)
    .aria_label(label)
    .id(id.into())
    .into_element()
}

struct ActivityMousePress;

impl Widget<Message, iced::Theme, iced::Renderer> for ActivityMousePress {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, tree: &mut Tree, _: &iced::Renderer, limits: &layout::Limits) {
        tree.size = limits.max();
    }

    fn draw(
        &self,
        _: &Tree,
        _: &mut iced::Renderer,
        _: &iced::Theme,
        _: &renderer::Style,
        _: Layout,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
    }

    fn update(
        &mut self,
        _: &mut Tree,
        event: &iced::Event,
        layout: Layout,
        cursor: mouse::Cursor,
        _: &iced::Renderer,
        shell: &mut iced::advanced::Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if matches!(
            event,
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
        ) && !shell.is_event_captured()
            && cursor.is_over(layout.bounds())
            && cursor.is_over(*viewport)
        {
            // Mapping the hover preview can change focus between press and release.
            shell.publish(Message::Notification(
                crate::notification_panel::Message::ToggleActivity,
            ));
            shell.capture_event();
        }
    }
}

fn percent(fraction: f32) -> String {
    tr!("shell-activity-percent", "arg0" => enzimos_shell::i18n::number(format!("{:.0}", fraction * 100.0)))
}

impl Shell {
    // Notify only new controller connections, suppressing startup inventory and rapid
    // reconnects.
    pub(crate) fn controllers_changed(
        &mut self,
        generation: u64,
        list: Vec<enzimos_shell::controllers::Controller>,
    ) -> Task<Message> {
        if generation != self.controllers_generation
            || !self.desired_settings.controller_notifications
        {
            return Task::none();
        }
        let mut tasks = Vec::new();
        for controller in self.controllers.connected(
            &list,
            self.desired_settings.controller_notifications,
            std::time::Instant::now(),
        ) {
            let mut body = format!("{} · {}", controller.name, controller.transport.label());
            if let Some(battery) = controller.battery {
                let _ = write!(body, " · {}", battery.label());
            }
            tasks.push(Task::perform(
                enzimos_shell::battery_warnings::notify(
                    tr("shell-controller-connected").into(),
                    body,
                    false,
                ),
                Message::ControllerNotified,
            ));
        }
        Task::batch(tasks)
    }
}
