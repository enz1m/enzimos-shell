//! Settings > Apps > Startup: parts of the system that can be turned off, the services a person
//! added, and the apps that open at sign-in.

use super::{Message as Parent, SettingsApp, settings_row, settings_row_tokens};
use enzimos_shell::{
    i18n::{self, tr},
    memory_size::memory_text,
    services::{self, Listing, Part, Run, Service, Starts},
    startup_apps::Inventory,
    system_settings::Request,
    tr,
};
use enzui_widgets::{
    button::{ButtonKind, ButtonSize, enz_button},
    icon::enz_icon,
    pressable::{PressableStyle, enz_pressable},
    status_dot::{StatusKind, enz_status_dot},
    text::{TextSize, TextTone, enz_text},
    toolbar_icon::enz_toolbar_icon,
};
use iced::{
    Alignment, Element, Length, Padding, Task,
    widget::{Column, Space, column, container, row},
};
use std::time::{Duration, Instant};

const ROUTE: &str = "apps/startup";
const REFRESH: Duration = Duration::from_secs(30);
const RESET: &str = "reset";

pub(super) struct State {
    available: bool,
    listing: Option<Result<Listing, String>>,
    read_at: Option<Instant>,
    reading: bool,
    /// A change was made while an older read was still under way.
    reread: bool,
    /// The row that is changing, and the position its switch was moved to.
    busy: Option<(String, Option<bool>)>,
    /// The part whose devices are being looked up before it is turned off.
    checking: Option<Part>,
    ask: Option<(Part, String)>,
    open: Option<String>,
    more: bool,
    /// Why the last change of a row did not happen.
    notice: Option<(String, String)>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            available: services::available(),
            listing: None,
            read_at: None,
            reading: false,
            reread: false,
            busy: None,
            checking: None,
            ask: None,
            open: None,
            more: false,
            notice: None,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum Message {
    Read(Result<Listing, String>),
    Part(Part, bool),
    Uses(Part, Vec<String>),
    TurnOff(Part),
    Keep,
    Service(String, bool),
    Run(String, Run),
    Open(String),
    More,
    Reset,
    Changed(String, Result<(), String>),
}

impl State {
    /// Puts away questions and messages when the page is left.
    pub(super) fn close(&mut self) {
        self.checking = None;
        self.ask = None;
        self.notice = None;
    }
    fn listing(&self) -> Option<&Listing> {
        self.listing.as_ref()?.as_ref().ok()
    }
    fn service(&self, key: &str) -> Option<&Service> {
        self.listing()?
            .services
            .iter()
            .find(|service| service.key() == key)
    }
    fn shown(&self, key: &str, on: bool) -> bool {
        match &self.busy {
            Some((row, Some(wanted))) if row == key => *wanted,
            _ => on,
        }
    }
}

/// Runs off the UI thread, because parts of the work block.
fn background<T: Send + 'static>(
    work: impl Future<Output = Result<T, String>> + Send + 'static,
    done: impl Fn(Result<T, String>) -> Message + Send + 'static,
) -> Task<Parent> {
    Task::perform(
        async move {
            tokio::spawn(work)
                .await
                .unwrap_or_else(|_| Err(tr("shell-service-change-failed").into()))
        },
        move |result| Parent::Startup(done(result)),
    )
}

/// What a change does to the preview's own listing.
fn pretend(listing: &mut Listing, key: &str, on: Option<bool>, run: Option<Run>) {
    for (part, state) in &mut listing.parts {
        if part.id() == key {
            *state = on.unwrap_or(*state);
        }
    }
    for service in &mut listing.services {
        if service.key() == key {
            service.on = on.unwrap_or(service.on);
            service.state = match (on, run) {
                (Some(false), _) | (_, Some(Run::Stop)) => services::State::Stopped,
                _ => services::State::Running,
            };
        }
    }
}

impl SettingsApp {
    fn services_live(&self) -> bool {
        self.controls_live() && self.startup.busy.is_none() && self.startup.checking.is_none()
    }

    pub(super) fn services_read(&mut self, force: bool) -> Task<Parent> {
        let demo = self.system_backend().demo;
        let state = &mut self.startup;
        if demo {
            if state.listing.is_none() {
                state.listing = Some(Ok(services::demo()));
            }
            return Task::none();
        }
        let fresh = state.read_at.is_some_and(|at| at.elapsed() < REFRESH);
        if !state.available || state.busy.is_some() || fresh && !force {
            return Task::none();
        }
        if state.reading {
            return Task::none();
        }
        state.reading = true;
        background(services::read(), Message::Read)
    }

    fn change_service(
        &mut self,
        key: String,
        on: Option<bool>,
        run: Option<Run>,
        work: impl Future<Output = Result<(), String>> + Send + 'static,
    ) -> Task<Parent> {
        if self.system_backend().demo {
            if let Some(Ok(listing)) = &mut self.startup.listing {
                pretend(listing, &key, on, run);
            }
            return Task::none();
        }
        self.startup.busy = Some((key.clone(), on));
        background(work, move |result| Message::Changed(key.clone(), result))
    }

    pub(super) fn startup_message(&mut self, message: Message) -> Task<Parent> {
        match message {
            Message::Read(listing) => {
                self.startup.reading = false;
                self.startup.read_at = Some(Instant::now());
                if std::mem::take(&mut self.startup.reread) {
                    return self.services_read(true);
                }
                // A list that was read once stays when a later read fails.
                if listing.is_ok() || self.startup.listing().is_none() {
                    self.startup.listing = Some(listing);
                }
                return Task::none();
            }
            Message::Changed(key, result) => {
                if let (Some(Ok(listing)), Some((_, Some(on))), Ok(())) =
                    (&mut self.startup.listing, &self.startup.busy, &result)
                {
                    pretend(listing, &key, Some(*on), None);
                }
                self.startup.busy = None;
                self.startup.notice = result.err().map(|error| (key, error));
                self.startup.reread = self.startup.reading;
                return Task::batch([self.services_read(true), self.read_system(true)]);
            }
            Message::Uses(part, devices) => {
                if self.startup.checking.take() != Some(part) {
                    return Task::none();
                }
                match part.loss(&devices) {
                    Some(loss) => self.startup.ask = Some((part, loss)),
                    None => return self.startup_message(Message::TurnOff(part)),
                }
                return Task::none();
            }
            _ => {}
        }
        if !self.services_live() {
            return Task::none();
        }
        self.startup.notice = None;
        let ask = self.startup.ask.take();
        match message {
            Message::Part(part, false) if ask.is_none_or(|(asked, _)| asked != part) => {
                if self.system_backend().demo {
                    let devices = match part {
                        Part::Bluetooth => vec!["Mouse".to_owned(), "Headphones".to_owned()],
                        Part::Printers => vec!["Office".to_owned()],
                        _ => Vec::new(),
                    };
                    self.startup.checking = Some(part);
                    return self.startup_message(Message::Uses(part, devices));
                }
                self.startup.checking = Some(part);
                background(
                    async move { Ok(services::devices(part).await) },
                    move |devices| Message::Uses(part, devices.unwrap_or_default()),
                )
            }
            Message::Part(part, on) => self.change_service(
                part.id().into(),
                Some(on),
                None,
                services::set_parts(vec![(part, on)]),
            ),
            Message::TurnOff(part) => self.change_service(
                part.id().into(),
                Some(false),
                None,
                services::set_parts(vec![(part, false)]),
            ),
            Message::Reset => {
                let Some(changed) = self.startup.listing().map(Listing::changed) else {
                    return Task::none();
                };
                let demo = self.system_backend().demo;
                if let (true, Some(Ok(listing))) = (demo, &mut self.startup.listing) {
                    for (part, on) in changed {
                        pretend(listing, part.id(), Some(on), None);
                    }
                    return Task::none();
                }
                self.change_service(RESET.into(), None, None, services::set_parts(changed))
            }
            Message::Service(key, on) => match self.startup.service(&key).cloned() {
                Some(service) => {
                    self.change_service(key, Some(on), None, services::set_service(service, on))
                }
                None => Task::none(),
            },
            Message::Run(key, run) => match self.startup.service(&key).cloned() {
                Some(service) => {
                    self.change_service(key, None, Some(run), services::run(service, run))
                }
                None => Task::none(),
            },
            Message::Open(key) => {
                self.startup.open = (self.startup.open.as_ref() != Some(&key)).then_some(key);
                Task::none()
            }
            Message::More => {
                self.startup.more = !self.startup.more;
                Task::none()
            }
            _ => Task::none(),
        }
    }

    pub(super) fn push_startup_cards<'a>(
        &'a self,
        mut body: Column<'a, Parent>,
        apps: Option<&Inventory>,
    ) -> Column<'a, Parent> {
        let services = self.startup.available || self.system_backend().demo;
        if services {
            body = body.push(self.system_services_card());
            if let Some(listing) = self
                .startup
                .listing()
                .filter(|listing| !listing.services.is_empty())
            {
                body = body.push(self.your_services_card(&listing.services));
            }
        }
        body.push(self.startup_apps_card(apps, !services))
    }

    /// The Printers page while printing is turned off.
    pub(super) fn printing_off_row<'a>(&self) -> Element<'a, Parent> {
        let state = &self.startup;
        let title = tr("shell-the-printing-service-is-not-running");
        let printers = Part::Printers.id();
        let detail = match &state.notice {
            Some((row, why)) if row == printers => why.clone(),
            _ => tr("shell-service-printing-off-detail").to_owned(),
        };
        let row = settings_row(title).subtitle(detail).icon("printer");
        if !state.available && !self.system_backend().demo {
            return row.into_element();
        }
        row.control(self.service_button(tr("shell-turn-on"), Message::Part(Part::Printers, true)))
            .into_element()
    }

    fn service_button<'a>(&self, label: &str, message: Message) -> Element<'a, Parent> {
        enz_button(label, Parent::Startup(message))
            .kind(ButtonKind::Secondary)
            .size(ButtonSize::Sm)
            .enabled(self.services_live())
            .into_element()
    }

    fn system_services_card<'a>(&'a self) -> Element<'a, Parent> {
        let rows: Element<'a, Parent> = match &self.startup.listing {
            None => self.loading_row(),
            Some(Err(error)) => self.info_row(
                "triangle-alert",
                tr("shell-services-could-not-be-read"),
                error.clone(),
            ),
            Some(Ok(listing)) => {
                let mut rows = column![].spacing(2);
                for &(part, on) in &listing.parts {
                    rows = rows.push(self.part_row(part, on));
                }
                let changed = listing.changed().len();
                if changed > 0 {
                    rows = rows.push(
                        settings_row(tr!("shell-services-changed", "count" => changed))
                            .icon("rotate-ccw")
                            .control(self.service_button(tr("shell-reset"), Message::Reset))
                            .into_element(),
                    );
                    if let Some(why) = self.service_notice(RESET) {
                        rows = rows.push(why);
                    }
                }
                rows.into()
            }
        };
        self.section_card_for(ROUTE, self.mark_setting(ROUTE, rows))
            .title(tr("shell-system-services"))
            .description(tr("shell-system-services-detail"))
            .into_element()
    }

    fn part_row<'a>(&'a self, part: Part, on: bool) -> Element<'a, Parent> {
        let id = part.id();
        let line = settings_row(part.name())
            .subtitle(part.description())
            .icon(part.icon())
            .id_prefix(format!("service-{id}"))
            .switch(self.startup.shown(id, on), move |on| {
                Parent::Startup(Message::Part(part, on))
            })
            .enabled(self.services_live())
            .into_element();
        let mut rows = column![line];
        if let Some((_, loss)) = self
            .startup
            .ask
            .as_ref()
            .filter(|(asked, _)| *asked == part)
        {
            rows = rows.push(under_name(
                column![
                    enz_text(loss.clone())
                        .size(TextSize::Footnote)
                        .wrap(true)
                        .into_element(),
                    row![
                        self.service_button(tr("shell-turn-off"), Message::TurnOff(part)),
                        self.service_button(tr("shell-service-keep-on"), Message::Keep),
                    ]
                    .spacing(8),
                ]
                .spacing(8),
            ));
        }
        rows.push(self.service_notice(id)).into()
    }

    /// Why the row still is as it was.
    fn service_notice<'a>(&self, key: &str) -> Option<Element<'a, Parent>> {
        let (_, why) = self.startup.notice.as_ref().filter(|(row, _)| row == key)?;
        Some(under_name(
            enz_text(why.clone())
                .size(TextSize::Footnote)
                .tone(TextTone::Danger)
                .wrap(true)
                .into_element(),
        ))
    }

    fn details_arrow<'a>(open: bool, message: Message) -> Element<'a, Parent> {
        let (icon, label) = if open {
            ("chevron-down", "shell-hide-details")
        } else {
            ("chevron-right", "shell-service-show-details")
        };
        enz_toolbar_icon(icon, Parent::Startup(message))
            .aria_label(tr(label))
            .tooltip("")
            .into_element()
    }

    fn your_services_card<'a>(&'a self, services: &'a [Service]) -> Element<'a, Parent> {
        let (unused, used): (Vec<_>, Vec<_>) = services.iter().partition(|it| it.unused);
        let mut rows = column![].spacing(2);
        for service in used {
            rows = rows.push(self.service_row(service));
        }
        if !unused.is_empty() {
            let title = tr!("shell-services-more-off", "count" => unused.len());
            rows = rows.push(Self::with_app_icon(
                Self::details_arrow(self.startup.more, Message::More),
                settings_row(title),
            ));
            if self.startup.more {
                for service in unused {
                    let key = service.key();
                    let line = self.service_switch(service, &key);
                    rows = rows.push(Self::with_app_icon(Space::new().into(), line));
                    rows = rows.push(self.service_notice(&key));
                }
            }
        }
        self.section_card(rows)
            .title(tr("shell-your-services"))
            .description(tr("shell-your-services-detail"))
            .into_element()
    }

    fn service_switch<'a>(
        &self,
        service: &Service,
        key: &str,
    ) -> enzui_widgets::preferences_row::EnzPreferencesRow<'a, Parent> {
        // Some programs bring the same service twice: for the computer and for one account.
        let twin = service.scope == services::Scope::User
            && self.startup.listing().is_some_and(|listing| {
                listing
                    .services
                    .iter()
                    .any(|it| it.scope == services::Scope::System && it.name == service.name)
            });
        let mut description = service.description.clone();
        if twin {
            if !description.is_empty() {
                description.push_str(" · ");
            }
            description.push_str(tr("shell-service-only-you"));
        }
        let line = settings_row(service.name.clone())
            .subtitle(description)
            .id_prefix(format!("service-{key}"));
        if !service.can_switch {
            return line;
        }
        let row = key.to_owned();
        line.switch(self.startup.shown(key, service.on), move |on| {
            Parent::Startup(Message::Service(row.clone(), on))
        })
        .enabled(self.services_live())
    }

    fn service_row<'a>(&'a self, service: &'a Service) -> Element<'a, Parent> {
        use services::State;
        let key = service.key();
        let open = self.startup.open.as_ref() == Some(&key);
        let clock_24h = self.settings.session.clock_24h;
        let local = |seconds: i64| {
            chrono::DateTime::from_timestamp(seconds, 0)
                .map(|time| time.with_timezone(&chrono::Local))
        };
        // A run within a day needs no date.
        let when = |seconds: i64| {
            local(seconds).map(|time| {
                if (time - chrono::Local::now()).abs() < chrono::TimeDelta::days(1) {
                    i18n::time(&time, clock_24h)
                } else {
                    i18n::local_timestamp(time, clock_24h)
                }
            })
        };
        let (kind, word) = match service.state {
            State::Running => (StatusKind::Ok, tr("shell-running").to_owned()),
            State::Waiting => (
                StatusKind::Neutral,
                service.next.and_then(when).map_or_else(
                    || tr("shell-not-running").to_owned(),
                    |time| tr!("shell-service-next-at", "time" => time),
                ),
            ),
            State::Stopped => (StatusKind::Neutral, tr("shell-not-running").to_owned()),
            State::Failed => (StatusKind::Error, tr("shell-failed").to_owned()),
        };
        let dot = enz_status_dot(kind)
            .opacity(if kind == StatusKind::Neutral {
                0.4
            } else {
                1.0
            })
            .decorative()
            .into_element();
        let status = row![dot, self.caption(word)]
            .spacing(6)
            .align_y(Alignment::Center);
        let line = self.service_switch(service, &key).suffix(status);
        let mut rows = column![Self::with_app_icon(
            Self::details_arrow(open, Message::Open(key.clone())),
            line,
        )]
        .push(self.service_notice(&key));
        if !open {
            return rows.into();
        }
        let quiet = |text: String| {
            enz_text(text)
                .size(TextSize::Caption)
                .muted_on(self.tokens().palette.surface)
                .wrap(true)
                .into_element()
        };
        let mut facts = column![].spacing(4).width(Length::Fill);
        if service.state == State::Failed {
            let mut text = match service.since.and_then(when) {
                Some(time) => tr!("shell-service-stopped-itself-at", "time" => time),
                None => tr("shell-service-stopped-itself").to_owned(),
            };
            if !service.reason.is_empty() {
                text = format!("{text} {}", service.reason);
            }
            facts = facts.push(
                enz_text(text)
                    .size(TextSize::Caption)
                    .wrap(true)
                    .into_element(),
            );
        }
        let mut starts = tr(match service.starts {
            Starts::Computer => "shell-service-starts-computer",
            Starts::SignIn => "shell-service-starts-sign-in",
            Starts::Schedule => "shell-service-starts-schedule",
            Starts::Needed => "shell-service-starts-needed",
            Starts::Never => "shell-service-starts-never",
        })
        .to_owned();
        if service.state == State::Running && service.memory > 0 {
            let memory = tr!("shell-service-memory", "size" => memory_text(service.memory));
            starts = format!("{starts} · {memory}");
        }
        facts = facts
            .push(quiet(starts))
            .push(quiet(service.units.join(", ")));
        let button = |label, run| self.service_button(tr(label), Message::Run(key.clone(), run));
        let buttons = match service.state {
            State::Running => row![
                button("shell-restart", Run::Restart),
                button("shell-stop", Run::Stop),
            ],
            State::Waiting => row![button("shell-service-run-now", Run::Start)],
            State::Stopped => row![button("shell-start", Run::Start)],
            State::Failed => row![button("shell-service-start-again", Run::Start)],
        };
        rows = rows.push(under_name(
            row![facts, buttons.spacing(8)]
                .spacing(12)
                .align_y(Alignment::Center),
        ));
        rows.into()
    }

    fn startup_apps_card<'a>(
        &'a self,
        inventory: Option<&Inventory>,
        first: bool,
    ) -> Element<'a, Parent> {
        let mut content = column![].spacing(12);
        if let Some(inventory) = inventory {
            if let Some(error) = &inventory.error {
                content = content.push(self.info_row(
                    "triangle-alert",
                    tr("shell-some-startup-settings-could-not-be-read"),
                    error.clone(),
                ));
            }
            content = content.push(self.startup_tiles(inventory));
        } else {
            content = content.push(self.loading_row());
        }
        content = content.push(self.switch_setting(
            "windows/restore_apps",
            self.settings.restore_apps,
            |on| Parent::Change(enzimos_shell::settings::Change::RestoreApps(on)),
        ));
        let content: Element<'a, Parent> = if first {
            self.mark_setting(ROUTE, content)
        } else {
            content.into()
        };
        self.section_card(content)
            .title(tr("shell-startup-apps"))
            .description(tr("shell-startup-apps-click"))
            .into_element()
    }

    fn startup_tiles<'a>(&'a self, inventory: &Inventory) -> Element<'a, Parent> {
        let live = self.controls_live() && self.system_idle() && self.system_writes_allowed();
        let started = inventory.apps.iter().map(|app| {
            (
                (&app.name, &app.id, &app.icon, &app.review),
                (app.enabled, app.enabled || app.can_enable, false),
                app.reason.as_deref(),
            )
        });
        let others = inventory.candidates.iter().map(|app| {
            (
                (&app.name, &app.id, &app.icon, &app.review),
                (false, true, true),
                None,
            )
        });
        let mut apps: Vec<_> = started.chain(others).collect();
        apps.sort_by_key(|((name, id, ..), ..)| (name.to_lowercase(), *id));
        let palette = self.tokens().palette;
        let tiles = apps.into_iter().map(
            |((name, id, icon, review), (on, possible, adding), reason)| {
                let picture: Element<'a, Parent> = match icon {
                    Some(path) => enzimos_shell::icon_theme::source(path).into_element(40.0),
                    None => enz_icon("app-window")
                        .size(40.0)
                        .tint(palette.text)
                        .into_element(),
                };
                let mark: Element<'a, Parent> = if on {
                    enz_icon("check")
                        .size(16.0)
                        .tint(palette.text)
                        .into_element()
                } else {
                    Space::new().width(16).height(16).into()
                };
                let mut face = column![
                    picture,
                    enz_text(name.clone())
                        .size(TextSize::Footnote)
                        .single_line_elided()
                        .into_element(),
                ]
                .spacing(8)
                .align_x(Alignment::Center);
                if let Some(reason) = reason {
                    face = face.push(
                        enz_text(reason.to_owned())
                            .size(TextSize::Caption)
                            .muted_on(palette.surface)
                            .wrap(true)
                            .into_element(),
                    );
                }
                let content = iced::widget::stack![
                    container(face)
                        .center_x(Length::Fill)
                        .padding(Padding::from([14.0, 6.0])),
                    container(mark).align_right(Length::Fill).padding(8.0),
                ];
                let request = Request::StartupApp {
                    id: id.clone(),
                    review: review.clone(),
                    enabled: !on,
                    adding,
                };
                enz_pressable(
                    content.into(),
                    Parent::System(super::system_pages::Message::Request(request)),
                )
                .style(PressableStyle::Row)
                .selected(on)
                .selectable(true)
                .enabled(live && possible)
                .aria_label(name.clone())
                .width(108.0)
                .into_element()
            },
        );
        let grid = iced::widget::Row::with_children(tiles)
            .spacing(8)
            .wrap()
            .vertical_spacing(8);
        container(grid).padding([4.0, 8.0]).into()
    }
}

/// Lines a row's own text and buttons up under its name.
fn under_name<'a>(content: impl Into<Element<'a, Parent>>) -> Element<'a, Parent> {
    let tokens = settings_row_tokens();
    container(content)
        .padding(Padding {
            top: 0.0,
            right: 10.0,
            bottom: 10.0,
            left: 10.0 + tokens.icon_slot + tokens.gap,
        })
        .width(Length::Fill)
        .into()
}
