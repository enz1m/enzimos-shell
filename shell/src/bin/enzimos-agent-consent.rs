//! MCP Center consent dialog; unanswered requests remain subject to the broker's deny timeout.

#[path = "enzimos-agent-consent/summary.rs"]
mod summary;

use enzimos_shell::agent_center::{self, Decision, Pending};
use enzimos_shell::arm_delay::ArmGate;
use enzimos_shell::i18n::{self, tr};
use enzimos_shell::system_dialog::{self, Refit};
use enzimos_shell::{icon_theme, tr};
use enzui_theme::EnzTheme;
use enzui_widgets::{
    button::{ButtonKind, ButtonSize, enz_button},
    icon::IconSource,
    radio_group::{Orientation, RadioChoice, enz_radio_group_keyed},
    text::{TextSize, TextTone, enz_text},
};
use iced::widget::{Space, column, container, row};
use iced::{Alignment, Element, Length, Subscription, Task, window};
use std::time::Duration;

#[derive(Clone, Debug)]
enum Message {
    Pending(Vec<Pending>),
    Icons(String, Option<Icons>),
    Details(window::Id),
    Select(window::Id, Decision),
    Decide(window::Id, Decision),
    Decided(String, Result<(), String>),
    Shown(window::Id),
    Focused(window::Id),
    Armed,
    Idle,
}

struct Dialog {
    request: Pending,
    summary: Option<summary::Summary>,
    icons: Icons,
    choices: Vec<RadioChoice<'static, Decision>>,
    selected: Option<Decision>,
    details: bool,
    window: window::Id,
    height: f32,
    deciding: bool,
    shown_at: Option<std::time::Instant>,
    notice: Option<String>,
    gate: ArmGate,
}

struct App {
    current: Option<Dialog>,
    queue: Vec<Pending>,
    // Requests already answered. The broker may keep listing a request
    // whose agent session ended; it must not be asked again.
    answered: std::collections::HashSet<String>,
    theme: EnzTheme,
}

const APP_ID: &str = "dev.enzim.AgentConsent";
const AGENT_SIZE: u32 = 36;
const APP_SIZE: u32 = 22;

#[derive(Clone, Debug)]
struct Icons {
    agent: IconSource,
    app: IconSource,
}

fn debug(message: impl FnOnce() -> String) {
    if std::env::var_os("ENZUI_AGENT_CONSENT_DEBUG").is_some() {
        eprintln!("enzimos-agent-consent: {}", message());
    }
}

fn risk(risk: &str) -> &'static str {
    tr(match risk {
        "read_only" => "shell-reads-information",
        "sensitive_read" => "shell-reads-private-information",
        "mutating" => "shell-makes-changes",
        "destructive" => "shell-can-delete-or-overwrite-data",
        "external_side_effect" => "shell-acts-outside-this-computer",
        _ => "shell-unknown-effect",
    })
}

fn resolve_icon(id: &str, size: u32, fallback: IconSource) -> IconSource {
    if id.contains('/') {
        return fallback;
    }
    icon_theme::lookup(id, size)
        .or_else(|| match id {
            "dev.enzim.Assistant" => icon_theme::lookup("enzui-assistant", size),
            _ => None,
        })
        .map_or(fallback, |path| icon_theme::source(&path))
}

impl Dialog {
    fn new(request: Pending) -> Self {
        let choices = [
            (Decision::Once, "shell-consent-once"),
            (Decision::Session, "shell-consent-session"),
            (Decision::Always, "shell-consent-always"),
        ]
        .into_iter()
        .filter(|(d, _)| request.allowed.iter().any(|a| a == scope_key(*d)))
        .map(|(d, label)| {
            let title = match d {
                Decision::Session if request.agent_id == "dev.enzim.Assistant" => {
                    tr("shell-consent-chat")
                }
                Decision::Always => tr("shell-always-allow"),
                _ => tr(label),
            };
            RadioChoice::new(scope_key(d), d, title)
        })
        .collect();
        Self {
            summary: summary::summarize(&request),
            icons: Icons {
                agent: IconSource::Named("shield-question-mark".into()),
                app: IconSource::Named("app-window".into()),
            },
            selected: request
                .allowed
                .iter()
                .any(|a| a == "once")
                .then_some(Decision::Once),
            details: false,
            choices,
            request,
            window: window::Id::unique(),
            height: 0.0,
            deciding: false,
            shown_at: None,
            notice: None,
            gate: ArmGate::default(),
        }
    }

    fn actions(&self, app: String, action: String) -> Element<'_, Message> {
        let window = self.window;
        let deny = enz_button(tr("shell-deny"), Message::Decide(window, Decision::Deny))
            .kind(ButtonKind::Secondary)
            .size(ButtonSize::Lg)
            .id("agent-consent-deny".into())
            .enabled(!self.deciding)
            .into_element();
        let never = self.details.then(|| {
            enz_button(
                tr("shell-never-allow"),
                Message::Decide(window, Decision::Never),
            )
            .kind(ButtonKind::Quiet)
            .id("agent-consent-never".into())
            .enabled(!self.deciding)
            .into_element()
        });
        let confirm = self.selected.map(|scope| {
            let decision = tr(match scope {
                Decision::Session if self.request.agent_id == "dev.enzim.Assistant" => "shell-consent-allow-chat",
                Decision::Session => "shell-allow-this-session",
                Decision::Always => "shell-always-allow",
                _ => "shell-allow-once",
            });
            enz_button(decision, Message::Decide(window, scope))
                .kind(ButtonKind::Accent)
                .size(ButtonSize::Lg)
                .id("agent-consent-confirm".into())
                .aria_label(
                    tr!("shell-consent-confirm", "decision" => decision, "action" => action, "app" => app),
                )
                .enabled(self.accepts(window, scope))
                .into_element()
        });
        let buttons = row(never.into_iter().chain([deny]).chain(confirm))
            .align_y(Alignment::Center)
            .spacing(8)
            .wrap()
            .align_x(iced::alignment::Horizontal::Right);
        container(buttons)
            .width(Length::Fill)
            .align_x(iced::alignment::Horizontal::Right)
            .into()
    }

    fn accepts(&self, window: window::Id, decision: Decision) -> bool {
        window == self.window
            && !self.deciding
            && match decision {
                Decision::Deny => true,
                Decision::Never => self.details,
                _ => {
                    self.gate.armed()
                        && self.selected == Some(decision)
                        && self
                            .request
                            .allowed
                            .iter()
                            .any(|a| a == scope_key(decision))
                }
            }
    }
}

impl App {
    fn new() -> (Self, Task<Message>) {
        (
            Self {
                current: None,
                queue: Vec::new(),
                answered: Default::default(),
                theme: Self::appearance(),
            },
            Task::none(),
        )
    }
    fn appearance_from(light: bool, document: &enzui_core::theme_file::ThemeDocument) -> EnzTheme {
        use enzui_theme::EnzThemeMode;

        let (mut theme, mode) = if light {
            (EnzTheme::light(), EnzThemeMode::Light)
        } else {
            (EnzTheme::dark(), EnzThemeMode::Dark)
        };
        document.apply(&mut theme, mode);
        theme
    }
    fn appearance() -> EnzTheme {
        use enzui_core::theme_file::ThemePaths;

        let light = enzimos_shell::settings::Store::from_environment()
            .and_then(|s| s.load().ok())
            .is_some_and(|s| s.light);
        let store = enzimos_shell::theme_store::Store::read(&ThemePaths::from_env());
        Self::appearance_from(light, store.document())
    }
    fn tokens(&self) -> EnzTheme {
        self.theme.clone()
    }
    fn open_next(&mut self) -> Task<Message> {
        let Some(request) = self.queue.first().cloned() else {
            return Task::none();
        };
        self.theme = Self::appearance();
        let mut dialog = Dialog::new(request);
        dialog.height = system_dialog::height(self.measured(&dialog), 360.0);
        let (window, open) = window::open(system_dialog::window_settings(APP_ID, dialog.height));
        dialog.window = window;
        let request_id = dialog.request.request_id.clone();
        let agent = dialog.request.agent_id.clone();
        let app = dialog.request.app_id.clone();
        let fallback = dialog.icons.clone();
        let icons = Task::future(async move {
            let result = tokio::task::spawn_blocking(move || Icons {
                agent: resolve_icon(&agent, AGENT_SIZE, fallback.agent),
                app: resolve_icon(&app, APP_SIZE, fallback.app),
            })
            .await;
            Message::Icons(request_id, result.ok())
        });
        self.current = Some(dialog);
        Task::batch([open.map(Message::Shown), icons])
    }
    // The compositor fixes height at map time. Expanding details or wrapping actions
    // can require a fresh window and a new arming delay.
    fn refit(&mut self) -> Task<Message> {
        let needed = match self.current.as_ref() {
            Some(dialog) => system_dialog::height(self.measured(dialog), dialog.height),
            None => return Task::none(),
        };
        let Some(dialog) = self.current.as_mut() else {
            return Task::none();
        };
        match system_dialog::refit(needed, dialog.height) {
            Refit::Keep => Task::none(),
            Refit::Shrink(height) => {
                dialog.height = height;
                system_dialog::shrink(APP_ID, height)
            }
            Refit::Reopen(height) => {
                let (window, open) = window::open(system_dialog::window_settings(APP_ID, height));
                let previous = std::mem::replace(&mut dialog.window, window);
                dialog.height = height;
                dialog.gate = ArmGate::default();
                window::close(previous).chain(open.map(Message::Shown))
            }
        }
    }
    fn measured<'a>(&'a self, dialog: &'a Dialog) -> Element<'a, Message> {
        i18n::localizer().view(|| self.body(dialog, false))
    }
    fn close_current(&mut self) -> Task<Message> {
        self.current
            .take()
            .map_or_else(Task::none, |dialog| window::close(dialog.window))
    }
    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            // Waiting for the blocking broker poll at shutdown would delay the next prompt.
            Message::Idle if self.current.is_none() && self.queue.is_empty() => {
                std::process::exit(0)
            }
            Message::Idle => Task::none(),
            Message::Icons(id, icons) => {
                if let Some(icons) = icons
                    && let Some(dialog) =
                        self.current.as_mut().filter(|d| d.request.request_id == id)
                {
                    dialog.icons = icons;
                }
                Task::none()
            }
            Message::Pending(mut list) => {
                debug(|| {
                    format!(
                        "pending {:?}",
                        list.iter().map(|p| &p.request_id).collect::<Vec<_>>()
                    )
                });
                self.answered
                    .retain(|id| list.iter().any(|p| p.request_id == *id));
                list.retain(|p| !self.answered.contains(&p.request_id));
                list.sort_by_key(|p| p.created_unix_ms);
                self.queue = list;
                let gone = self.current.as_ref().is_some_and(|d| {
                    !d.deciding
                        && !self
                            .queue
                            .iter()
                            .any(|p| p.request_id == d.request.request_id)
                });
                let close = if gone {
                    self.close_current()
                } else {
                    Task::none()
                };
                if self.current.is_none() {
                    return close.chain(self.open_next());
                }
                close
            }
            Message::Shown(window) => {
                if let Some(dialog) = self.current.as_mut().filter(|d| d.window == window) {
                    dialog.shown_at.get_or_insert_with(std::time::Instant::now);
                    dialog.gate.shown(std::time::Instant::now());
                    return ArmGate::wake(Message::Armed);
                }
                Task::none()
            }
            Message::Focused(window) => {
                if let Some(dialog) = self.current.as_mut().filter(|d| d.window == window)
                    && dialog.gate.focused(std::time::Instant::now())
                {
                    return ArmGate::wake(Message::Armed);
                }
                Task::none()
            }
            Message::Armed => Task::none(),
            Message::Details(window) => {
                if let Some(dialog) = self
                    .current
                    .as_mut()
                    .filter(|d| d.window == window && !d.deciding)
                {
                    dialog.details = !dialog.details;
                    return self.refit();
                }
                Task::none()
            }
            Message::Select(window, scope) => {
                if let Some(dialog) = self
                    .current
                    .as_mut()
                    .filter(|d| d.window == window && !d.deciding)
                    && dialog.choices.iter().any(|c| *c.value() == scope)
                {
                    dialog.selected = Some(scope);
                    return self.refit();
                }
                Task::none()
            }
            Message::Decide(window, decision) => {
                let Some(dialog) = self
                    .current
                    .as_mut()
                    .filter(|d| d.accepts(window, decision))
                else {
                    return Task::none();
                };
                if let Some(start) = dialog.shown_at.take() {
                    eprintln!(
                        "agent-consent system_approval_wait_ms={}",
                        start.elapsed().as_millis()
                    );
                }
                dialog.deciding = true;
                dialog.notice = None;
                let id = dialog.request.request_id.clone();
                debug(|| format!("deciding {id}: {decision:?}"));
                Task::perform(
                    async move {
                        let result = tokio::task::spawn_blocking({
                            let id = id.clone();
                            move || agent_center::decide(&id, decision)
                        })
                        .await
                        .unwrap_or_else(|_| Err(tr("shell-the-decision-could-not-be-sent").into()));
                        (id, result)
                    },
                    |(id, result)| Message::Decided(id, result),
                )
            }
            Message::Decided(id, result) => {
                debug(|| format!("decided {id}: {result:?}"));
                let Some(dialog) = self.current.as_mut().filter(|d| d.request.request_id == id)
                else {
                    return Task::none();
                };
                let gone = result.as_ref().is_err_and(|e| e == agent_center::GONE);
                match result {
                    _ if gone => {
                        self.answered.insert(id.clone());
                        self.queue.retain(|p| p.request_id != id);
                        let close = self.close_current();
                        close.chain(self.open_next())
                    }
                    Ok(()) => {
                        self.answered.insert(id.clone());
                        self.queue.retain(|p| p.request_id != id);
                        let close = self.close_current();
                        close.chain(self.open_next())
                    }
                    Err(error) => {
                        dialog.deciding = false;
                        dialog.notice = Some(error);
                        self.refit()
                    }
                }
            }
        }
    }
    fn view(&self, window: window::Id) -> Element<'_, Message> {
        let Some(dialog) = self.current.as_ref().filter(|d| d.window == window) else {
            return Space::new().into();
        };
        system_dialog::surface(
            i18n::localizer().view(|| self.body(dialog, true)),
            &self.tokens().palette,
        )
    }
    fn body<'a>(&'a self, dialog: &'a Dialog, constrained: bool) -> Element<'a, Message> {
        let palette = self.tokens().palette;
        let request = &dialog.request;
        let window = dialog.window;
        let named = |name: &str, id: &str| {
            if name.is_empty() {
                id.to_owned()
            } else {
                name.to_owned()
            }
        };
        let app = named(&request.app_name, &request.app_id);
        let agent = named(&request.agent_name, &request.agent_id);
        let text = |value: String, size| {
            enz_text(value)
                .size(size)
                .width(Length::Fill)
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
                .into_element()
        };
        let muted = |value: &str| {
            enz_text(value.to_owned())
                .muted_on(palette.surface)
                .width(Length::Fill)
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
                .into_element()
        };
        let mut identity = column![
            text(agent, TextSize::Title3),
            muted(tr("shell-consent-request"))
        ]
        .spacing(2)
        .width(Length::Fill);
        if self.queue.len() > 1 {
            let at = self
                .queue
                .iter()
                .position(|p| p.request_id == request.request_id)
                .map_or(1, |i| i + 1);
            identity = identity.push(muted(
                &tr!("shell-of", "arg0" => at.to_string(), "arg1" => self.queue.len().to_string()),
            ));
        }
        let details = enz_button(
            tr(if dialog.details {
                "shell-hide"
            } else {
                "shell-details"
            }),
            Message::Details(window),
        )
        .id("agent-consent-details".into())
        .aria_label(tr(if dialog.details {
            "shell-consent-hide"
        } else {
            "shell-consent-details"
        }))
        .icon(if dialog.details {
            "chevron-up"
        } else {
            "chevron-down"
        })
        .kind(ButtonKind::Quiet)
        .enabled(!dialog.deciding)
        .into_element();
        let header = row![
            dialog.icons.agent.clone().into_element(AGENT_SIZE as f32),
            identity,
            details
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        let label = |key| container(muted(key)).width(92);
        let field = |key, value| {
            row![label(key), text(value, TextSize::Headline)]
                .spacing(8)
                .align_y(Alignment::Center)
        };
        let line = container(Space::new())
            .width(Length::Fill)
            .height(1)
            .style(move |_| container::Style {
                background: Some(palette.border.into()),
                ..Default::default()
            });
        let panel = |content: Element<'a, Message>| {
            container(content)
                .padding(14)
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(palette.surface_alt.into()),
                    border: iced::Border {
                        radius: 12.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                })
        };
        let action = dialog.summary.as_ref().map_or_else(
            || named(&request.function_title, &request.function_id),
            |s| s.action.clone(),
        );
        let mut fields = column![
            row![
                label(tr("shell-app")),
                dialog.icons.app.clone().into_element(APP_SIZE as f32),
                text(app.clone(), TextSize::Headline)
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            line,
            field(tr("shell-action"), action.clone())
        ]
        .spacing(10);
        if let Some(summary) = &dialog.summary {
            fields = fields.push(field(summary.target_label, summary.target.clone()));
        }
        let mut content = column![header, panel(fields.into())]
            .spacing(16)
            .width(Length::Fill);
        if let Some(summary) = &dialog.summary {
            content = content.push(muted(&summary.effect));
        } else {
            let mut effect =
                column![text(risk(&request.risk).into(), TextSize::Headline)].spacing(4);
            if !request.function_description.is_empty() {
                effect = effect.push(muted(&request.function_description));
            }
            content = content.push(effect);
        }
        if dialog.details || dialog.summary.is_none() {
            let mut info = column![].spacing(6);
            if dialog.details {
                let requester = tr!("shell-consent-agent-id", "arg0" => request.agent_id.clone());
                let function = tr!("shell-consent-app-function", "arg0" => request.app_id.clone(), "arg1" => request.function_id.clone());
                info = info
                    .push(text(requester, TextSize::Footnote))
                    .push(text(function, TextSize::Footnote));
            }
            if let Some(args) = &request.arguments {
                info = info.push(
                    enz_text(summary::details(args))
                        .size(TextSize::Footnote)
                        .font_role(enzui_theme::FontRole::Monospace)
                        .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
                        .width(Length::Fill)
                        .into_element(),
                );
            }
            if dialog.details || request.arguments.is_some() {
                content = content.push(panel(info.into()));
            }
        }
        if !dialog.choices.is_empty() {
            let duration = tr!("shell-consent-duration", "app" => app.clone());
            let vertical = dialog
                .choices
                .iter()
                .map(|c| c.label().chars().count())
                .sum::<usize>()
                > 28
                || enzui_theme::text_scale::published().factor() > 1.15;
            let group = enz_radio_group_keyed(
                "",
                &dialog.choices,
                dialog.selected.as_ref(),
                move |scope| Message::Select(window, *scope),
            )
            .id("agent-consent-duration".into())
            .aria_label(duration.clone())
            .orientation(if vertical {
                Orientation::Vertical
            } else {
                Orientation::Horizontal
            })
            .spacing(if vertical { 10. } else { 22. })
            .enabled(!dialog.deciding)
            .into_element();
            content = content.push(column![text(duration, TextSize::Headline), group].spacing(10));
            if dialog.choices.len() > 1 {
                let explanation = match (request.app_id.as_str(), request.function_id.as_str()) {
                    ("dev.enzim.Settings", "desktop.open") if dialog.summary.is_some() => None,
                    ("dev.enzim.Text", "read_document" | "switch_document")
                        if dialog.summary.is_some() =>
                    {
                        None
                    }
                    ("dev.enzim.Browser", "new_page")
                    | ("dev.enzim.Files", "open_folder")
                    | ("dev.enzim.Text", "read_document" | "switch_document")
                    | ("dev.enzim.Calendar", "list_events" | "go_to_date")
                    | ("dev.enzim.Mail", "list_messages" | "select_mailbox" | "review_status") => {
                        Some(tr("shell-consent-same-target").to_owned())
                    }
                    ("dev.enzim.Settings", "desktop.open" | "settings.change") => {
                        Some(tr("shell-consent-exact").to_owned())
                    }
                    ("dev.enzim.Calendar", "create_event") => {
                        Some(tr("shell-consent-future-events").to_owned())
                    }
                    _ => Some(
                        tr!("shell-consent-function-only", "action" => named(&request.function_title, &request.function_id), "app" => app.clone()),
                    ),
                };
                if let Some(explanation) = explanation {
                    content = content.push(muted(&explanation));
                }
            }
        }
        if let Some(notice) = &dialog.notice {
            content = content.push(
                enz_text(notice.clone())
                    .size(TextSize::Footnote)
                    .tone_on(TextTone::Danger, palette.surface)
                    .width(Length::Fill)
                    .into_element(),
            );
        }
        let actions = dialog.actions(app, action);
        // Measure the full request first. At the compositor’s height limit the footer stays visible.
        let content: Element<'_, Message> = if constrained {
            enzui_widgets::scrollable(content)
                .height(Length::Fill)
                .into()
        } else {
            content.into()
        };
        column![content, actions]
            .spacing(16)
            .width(Length::Fill)
            .into()
    }
    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            if self.current.is_none() && self.queue.is_empty() {
                iced::time::every(Duration::from_secs(10)).map(|_| Message::Idle)
            } else {
                Subscription::none()
            },
            Subscription::run(poll).map(Message::Pending),
            window::close_requests().map(dismiss),
            window::events().filter_map(|(id, event)| {
                matches!(event, window::Event::Focused).then_some(Message::Focused(id))
            }),
            iced::event::listen_with_interest(
                iced::event::Interest::KEYBOARD,
                |event, _, window| match event {
                    iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                        key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                        ..
                    }) => Some(dismiss(window)),
                    _ => None,
                },
            ),
        ])
    }
}

fn dismiss(window: window::Id) -> Message {
    Message::Decide(window, Decision::Deny)
}

fn scope_key(decision: Decision) -> &'static str {
    match decision {
        Decision::Once => "once",
        Decision::Session => "session",
        Decision::Always => "always",
        Decision::Deny => "deny",
        Decision::Never => "never",
    }
}

// Prefer broker long-polling; temporarily poll when wait_pending is unavailable.
fn poll() -> impl iced::futures::Stream<Item = Vec<Pending>> {
    iced::stream::channel(4, async move |mut output| {
        use iced::futures::SinkExt;
        let mut last: Option<Vec<Pending>> = None;
        let mut version: Option<u64> = None;
        let mut wait_after = std::time::Instant::now();
        loop {
            let available = agent_center::available();
            let mut waited = false;
            if available {
                let since = version;
                let wait = if std::time::Instant::now() >= wait_after {
                    tokio::task::spawn_blocking(move || agent_center::wait_pending(since))
                        .await
                        .ok()
                } else {
                    None
                };
                let list = match wait {
                    Some(Ok((list, next))) => {
                        version = Some(next);
                        waited = true;
                        Some(list)
                    }
                    failed => {
                        if failed.is_some() {
                            wait_after = std::time::Instant::now() + Duration::from_secs(60);
                        }
                        version = None;
                        match tokio::task::spawn_blocking(agent_center::pending).await {
                            Ok(Ok(list)) => Some(list),
                            Ok(Err(error)) => {
                                eprintln!("enzimos-agent-consent: {error}");
                                None
                            }
                            Err(_) => None,
                        }
                    }
                };
                if let Some(list) = list
                    && last.as_ref() != Some(&list)
                {
                    last = Some(list.clone());
                    if output.send(list).await.is_err() {
                        return;
                    }
                }
            }
            if !waited {
                tokio::time::sleep(Duration::from_millis(if available { 800 } else { 5000 })).await;
            }
        }
    })
}

fn main() -> iced::Result {
    i18n::initialize();
    enzimos_shell::polkit_agent::exit_with_parent();
    enzui_widgets::app_setup::run_with_services(
        iced::daemon(App::new, App::update, App::view)
            .title(|_: &App, _| tr("shell-agent-request").to_owned())
            .theme(|app: &App, _| app.tokens().iced_theme())
            .subscription(App::subscription),
        enzui_widgets::app_setup::AppServices::default()
            .localizer(enzimos_shell::i18n::localizer().clone()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn folder(scopes: &[&str], preview: &str) -> Pending {
        agent_center::pending_from(&serde_json::json!({"requests": [{
            "request_id": "a",
            "agent_id": "dev.enzim.Assistant",
            "agent_name": "Assistant",
            "app_id": "dev.enzim.Files",
            "app_name": "Files",
            "function_id": "open_folder",
            "function_title": "Open folder",
            "risk": "mutating",
            "allowed_consent": scopes,
            "arguments_preview": preview,
        }]}))
        .pop()
        .expect("pending request")
    }

    fn request(scopes: &[&str]) -> Pending {
        folder(scopes, r#"{"name":"Invoices"}"#)
    }

    #[test]
    fn icons_from_an_earlier_request_cannot_replace_the_fallbacks() {
        let dialog = Dialog::new(request(&["once"]));
        let id = dialog.request.request_id.clone();
        let mut app = App {
            current: Some(dialog),
            queue: Vec::new(),
            answered: Default::default(),
            theme: EnzTheme::dark(),
        };
        let icons = Icons {
            agent: IconSource::Named("user".into()),
            app: IconSource::Named("folder".into()),
        };
        let _ = app.update(Message::Icons("old".into(), Some(icons.clone())));
        let current = |app: &App| {
            let dialog = app.current.as_ref().expect("dialog");
            matches!(&dialog.icons.app, IconSource::Named(name) if name == "folder")
        };
        assert!(!current(&app));
        let _ = app.update(Message::Icons(id, Some(icons)));
        assert!(current(&app));
    }

    #[test]
    fn decoded_targets_distinguish_controls_from_literal_escapes() {
        for c in [
            '\u{061c}', '\u{200e}', '\u{202e}', '\u{2067}', '\u{2028}', '\u{2029}',
        ] {
            let code = format!("\\u{:04x}", u32::from(c));
            let literal = format!(r#"{{"name":"Invoices{c}2026"}}"#);
            let encoded = format!(r#"{{"name":"Invoices{code}2026"}}"#);
            let backslash = format!(r#"{{"name":"Invoices\{code}2026"}}"#);
            let shown = format!("Invoices{code}2026");
            let doubled = format!(r"Invoices\{code}2026");
            for (preview, target, details) in [
                (&literal, &shown, &encoded),
                (&encoded, &shown, &encoded),
                (&backslash, &doubled, &backslash),
            ] {
                let r = folder(&["once"], preview);
                let raw = r.arguments.as_deref().expect("preview");
                assert_eq!(raw, preview);
                assert_eq!(&summary::summarize(&r).expect("folder").target, target);
                assert_eq!(&summary::details(raw), details);
            }
        }
    }

    #[test]
    fn calendar_uses_the_saved_duration_and_escapes_title_separators() {
        let mut r = request(&["once"]);
        r.app_id = "dev.enzim.Calendar".into();
        r.function_id = "create_event".into();
        for duration in [5, 14, 15] {
            let args = |start: u32| {
                serde_json::json!({
                    "title": "Design\u{2028}review\u{2029}",
                    "date": "2027-01-08", "start_minute": start, "duration_minutes": duration
                })
                .to_string()
            };
            r.arguments = Some(args(600));
            let event = summary::summarize(&r).expect("event");
            assert!(event.action.contains(r"Design\u2028review\u2029"));
            assert_eq!(event.target, "8 Jan 2027 · 10:00–10:15");
            assert!(event.effect.contains("15"));
            r.arguments = Some(args(1425));
            assert_eq!(
                summary::summarize(&r).expect("midnight").target,
                "8 Jan 2027 · 23:45–9 Jan 2027 · 00:00"
            );
        }
    }

    #[test]
    fn dismissal_denies_even_before_arming_and_after_selecting_always() {
        let mut d = Dialog::new(request(&["always", "once"]));
        assert_eq!(d.selected, Some(Decision::Once));
        assert!(!d.accepts(d.window, Decision::Once));
        for scope in [Decision::Once, Decision::Always] {
            d.selected = Some(scope);
            assert!(
                matches!(dismiss(d.window), Message::Decide(id, Decision::Deny) if d.accepts(id, Decision::Deny))
            );
            d.gate.shown(Instant::now() - Duration::from_secs(1));
        }
        assert!(!d.accepts(d.window, Decision::Never));
        d.details = true;
        assert!(d.accepts(d.window, Decision::Never));
    }

    #[test]
    fn grants_require_the_current_window_selection_and_broker_scope() {
        let mut d = Dialog::new(request(&["session", "unknown"]));
        let id = d.window;
        assert_eq!(d.selected, None);
        assert_eq!(d.choices.len(), 1);
        d.gate.shown(Instant::now() - Duration::from_secs(1));
        assert!(!d.accepts(id, Decision::Session));
        d.selected = Some(Decision::Always);
        assert!(!d.accepts(id, Decision::Always));
        d.selected = Some(Decision::Session);
        assert!(d.accepts(id, Decision::Session));
        assert!(!d.accepts(window::Id::unique(), Decision::Session));
        d.deciding = true;
        assert!(!d.accepts(id, Decision::Session));
    }

    #[test]
    fn calendar_summaries_include_the_complete_date_and_time() {
        let mut r = request(&["once"]);
        r.app_id = "dev.enzim.Calendar".into();
        r.risk = "sensitive_read".into();
        r.function_id = "list_events".into();
        r.arguments = Some(r#"{"from":"2026-12-29","to":"2027-01-03"}"#.into());
        assert_eq!(
            summary::summarize(&r).expect("date range").target,
            "29 Dec 2026–3 Jan 2027"
        );
        r.risk = "mutating".into();
        r.function_id = "create_event".into();
        r.arguments = Some(
            r#"{"title":"Review","date":"2027-01-08","start":"10:00","duration_minutes":30}"#
                .into(),
        );
        let event = summary::summarize(&r).expect("event");
        assert!(event.action.contains("Review"));
        assert_eq!(event.target, "8 Jan 2027 · 10:00–10:30");
        r.arguments = Some(r#"{"title":"Review","date":"2027-01-08","start":"10:00","end":"10:15","location":"Studio"}"#.into());
        assert_eq!(
            summary::summarize(&r).expect("explicit end").target,
            "8 Jan 2027 · 10:00–10:15 · Studio"
        );
        for fields in [
            serde_json::json!({"start":"10:00","end":"10:15","duration_minutes":30}),
            serde_json::json!({"start":"10:00","end":"10:05"}),
            serde_json::json!({"start":"10:60","duration_minutes":15}),
            serde_json::json!({"start":"10:00","start_minute":10,"duration_minutes":15}),
        ] {
            let mut args = fields;
            args["title"] = "Review".into();
            args["date"] = "2027-01-08".into();
            r.arguments = Some(args.to_string());
            assert!(summary::summarize(&r).is_none());
        }
    }

    #[test]
    fn summaries_require_matching_identity_effect_and_complete_arguments() {
        let mut r = request(&["once"]);
        assert_eq!(summary::summarize(&r).expect("folder").target, "Invoices");
        r.risk = "destructive".into();
        assert!(summary::summarize(&r).is_none());
        r.risk = "mutating".into();
        r.app_id = "another.app".into();
        assert!(summary::summarize(&r).is_none());
        r.app_id = "dev.enzim.Files".into();
        for args in [r#"{"name":"file","extra":true}"#, "{…"] {
            r.arguments = Some(args.into());
            assert!(summary::summarize(&r).is_none());
        }
    }
}

#[test]
fn launch_summary_shows_the_specific_target_including_empty_folder_launches() {
    let mut r = agent_center::pending_from(&serde_json::json!({"requests":[{
        "app_id":"dev.enzim.Settings","function_id":"desktop.open","risk":"mutating",
        "arguments_preview":r#"{"app":"Calendar","folder":""}"#
    }]}))
    .remove(0);
    assert_eq!(summary::summarize(&r).unwrap().target, "Calendar");
    r.arguments = Some(r#"{"app":"Files","folder":"Downloads"}"#.into());
    assert_eq!(summary::summarize(&r).unwrap().target, "Downloads");
    r.arguments = Some(r#"{"app":"Calendar","folder":"Downloads"}"#.into());
    assert!(summary::summarize(&r).is_none());
}

#[test]
fn scoped_folders_include_the_parent_and_long_edits_keep_the_tail() {
    let r = agent_center::pending_from(&serde_json::json!({"requests":[{
        "app_id":"dev.enzim.Files","function_id":"open_folder","risk":"mutating",
        "arguments_preview":r#"{"parent":"~/Work","name":"Notes"}"#
    }]}))
    .remove(0);
    assert_eq!(summary::summarize(&r).unwrap().target, "~/Work/Notes");
    let edit = serde_json::json!({"document_id":"Notes","text":format!("{}END","é".repeat(8000))})
        .to_string();
    assert_eq!(summary::details(&edit), edit);
}

#[test]
fn appearance_applies_desktop_theme_accent() {
    use enzui_core::theme_file::{ThemeDocument, registry::TokenValue};
    use enzui_theme::EnzThemeMode;

    let mut doc = ThemeDocument::default();
    let accent = iced::Color::from_rgb8(0xe0, 0x7a, 0x18);
    assert!(doc.set("palette.accent", EnzThemeMode::Dark, TokenValue::Color(accent)));
    let applied = App::appearance_from(false, &doc);
    assert_eq!(applied.palette.accent, accent);
    assert_ne!(applied.palette.accent, EnzTheme::dark().palette.accent);
}
