//! MCP Center consent dialog; unanswered requests remain subject to the broker's deny timeout.

#[path = "enzimos-agent-consent/summary.rs"]
mod summary;

use enzimos_shell::agent_center::{self, AppGrant, Decision, Pending};
use enzimos_shell::arm_delay::ArmGate;
use enzimos_shell::i18n::{self, tr};
use enzimos_shell::system_dialog::{self, Refit};
use enzimos_shell::{icon_theme, tr};
use enzui_core::theme_file::integration::{ThemeEvent, ThemeIntegration};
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
    Theme(Box<ThemeEvent>),
    Idle,
}

struct Dialog {
    request: Pending,
    summary: Option<summary::Summary>,
    // The arguments in words, where neither the summary nor the app covers them.
    arguments: Option<Vec<(String, String)>>,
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
    themes: ThemeIntegration,
}

const APP_ID: &str = "dev.enzim.AgentConsent";
const OPENS: &str = "opens";
// Longer text gets its own scrolling area, so the choices below stay in view.
const LONG_TEXT: usize = 400;
const LONG_LINES: usize = 8;
const LONG_HEIGHT: f32 = 160.0;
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
    icon_theme::lookup(id, size).map_or(fallback, |path| icon_theme::source(&path))
}

impl Dialog {
    fn new(request: Pending) -> Self {
        let choices = [Decision::Once, Decision::Session, Decision::Always]
            .into_iter()
            .chain(request.app_grants.iter().copied().map(Decision::App))
            .filter(|decision| offers(&request, *decision))
            .map(|decision| {
                let title = match decision {
                    Decision::Session if request.agent_id == "dev.enzim.Assistant" => {
                        "shell-consent-chat"
                    }
                    Decision::Session => "shell-consent-session",
                    Decision::Always => "shell-always-allow",
                    Decision::App(AppGrant::Look) => "shell-consent-app-look",
                    Decision::App(AppGrant::Change) => "shell-consent-app-change",
                    Decision::App(AppGrant::Everything) => "shell-consent-app-everything",
                    _ => "shell-consent-once",
                };
                RadioChoice::new(decision.key(), decision, tr(title))
            })
            .collect();
        let summary = summary::summarize(&request);
        Self {
            arguments: (summary.is_none() && !request.subject_complete)
                .then(|| summary::arguments(&request))
                .flatten(),
            summary,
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
                Decision::Always | Decision::App(_) => "shell-always-allow",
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

    /// The app's sentence for a call that only opens the item it names.
    fn opens(&self) -> Option<&str> {
        (self.request.risk == "mutating")
            .then(|| self.request.subject.iter().find(|row| row.label == OPENS))
            .flatten()
            .map(|row| row.value.as_str())
    }

    /// The raw request hides only behind words that say everything it does.
    fn shows_request(&self) -> bool {
        self.details
            || (self.summary.is_none()
                && !self.request.subject_complete
                && self.arguments.is_none())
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
                        && offers(&self.request, decision)
                }
            }
    }
}

impl App {
    fn new() -> (Self, Task<Message>) {
        let (themes, boot) = system_dialog::themes();
        (
            Self {
                current: None,
                queue: Vec::new(),
                answered: Default::default(),
                themes,
            },
            boot.map(|event| Message::Theme(Box::new(event))),
        )
    }
    fn tokens(&self) -> &EnzTheme {
        self.themes.theme()
    }
    fn open_next(&mut self) -> Task<Message> {
        let Some(request) = self.queue.first().cloned() else {
            return Task::none();
        };
        system_dialog::follow_appearance(&mut self.themes);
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
            Message::Theme(event) => {
                let feed = system_dialog::change_theme(&mut self.themes, *event)
                    .map(|event| Message::Theme(Box::new(event)));
                Task::batch([feed, self.refit()])
            }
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
        let palette = &self.tokens().palette;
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
        let opens = dialog.opens();
        for row in request.subject.iter().filter(|row| row.label != OPENS) {
            let full = row.full.as_ref().filter(|_| dialog.details);
            fields = fields.push(field(
                summary::subject_label(&row.label),
                full.unwrap_or(&row.value).clone(),
            ));
        }
        for (name, value) in dialog.arguments.iter().flatten() {
            let lines = value.lines().count();
            let long = value.chars().count() > LONG_TEXT || lines > LONG_LINES;
            let value = text(value.clone(), TextSize::Headline);
            let value: Element<'a, Message> = if long {
                column![
                    enzui_widgets::scrollable(value).height(LONG_HEIGHT),
                    muted(tr("shell-consent-scroll")),
                ]
                .spacing(6)
                .into()
            } else {
                value
            };
            fields = fields.push(row![label(name), value].spacing(8));
        }
        let mut content = column![header, panel(fields.into())]
            .spacing(16)
            .width(Length::Fill);
        if let Some(summary) = &dialog.summary {
            content = content.push(muted(&summary.effect));
        } else if let Some(effect) = opens {
            content = content.push(muted(effect));
        } else {
            let mut effect =
                column![text(risk(&request.risk).into(), TextSize::Headline)].spacing(4);
            // The app's words replace a description written for the model.
            if !request.function_description.is_empty()
                && request.subject.is_empty()
            {
                let description = match (request.app_id.as_str(), request.function_id.as_str()) {
                    ("dev.enzim.Mail", "search_messages") => tr("shell-consent-mail-search"),
                    ("dev.enzim.Mail", "read_message") => tr("shell-consent-mail-read"),
                    ("dev.enzim.Photos", "list_albums") => tr("shell-consent-photos-albums"),
                    ("dev.enzim.Messages", "list_conversations") => {
                        tr("shell-consent-messages-list")
                    }
                    ("dev.enzim.Messages", "search_messages") => {
                        tr("shell-consent-messages-search")
                    }
                    _ => &request.function_description,
                };
                effect = effect.push(muted(description));
            }
            content = content.push(effect);
        }
        if request.subject_unknown {
            content = content.push(text(
                tr!("shell-consent-unknown", "app" => app.clone()),
                TextSize::Headline,
            ));
        }
        if dialog.shows_request() {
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
            let app_wide = !request.app_grants.is_empty();
            let duration = if app_wide {
                tr!("shell-consent-app-scope", "app" => app.clone())
            } else {
                tr!("shell-consent-duration", "app" => app.clone())
            };
            if request.new_function {
                content = content.push(muted(
                    &tr!("shell-consent-new-action", "app" => app.clone()),
                ));
            }
            let vertical = app_wide || dialog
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
            if request.app_grants.contains(&AppGrant::Everything) {
                content = content.push(muted(tr("shell-consent-app-sends")));
            }
            if dialog.choices.len() > 1 && !app_wide {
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
            system_dialog::theme_changes(&self.themes, self.current.is_some())
                .map(|event| Message::Theme(Box::new(event))),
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

// App-wide grants replace the narrower lasting choices.
fn offers(request: &Pending, decision: Decision) -> bool {
    match decision {
        Decision::App(grant) => request.app_grants.contains(&grant),
        Decision::Session | Decision::Always if !request.app_grants.is_empty() => false,
        _ => request.allowed.iter().any(|scope| scope == decision.key()),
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
            themes: system_dialog::themes().0,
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
    fn app_wide_grants_replace_the_narrower_lasting_choices() {
        let mut r = request(&["once", "session", "always"]);
        r.app_grants = vec![AppGrant::Change, AppGrant::Everything];
        let mut d = Dialog::new(r);
        let keys: Vec<_> = d.choices.iter().map(|c| c.value().key()).collect();
        assert_eq!(keys, ["once", "app_change", "app_everything"]);
        assert_eq!(d.selected, Some(Decision::Once));
        d.gate.shown(Instant::now() - Duration::from_secs(1));
        d.selected = Some(Decision::App(AppGrant::Look));
        assert!(!d.accepts(d.window, Decision::App(AppGrant::Look)));
        d.selected = Some(Decision::App(AppGrant::Change));
        assert!(d.accepts(d.window, Decision::App(AppGrant::Change)));
    }

    /// Whatever the app does not say itself stays visible: in words, or as the
    /// raw request when words cannot show it. A summary made from the agent's
    /// arguments never stands in for an app that cannot answer.
    #[test]
    fn the_request_stays_visible_unless_the_app_says_everything() {
        let dialog = |subject: serde_json::Value| {
            let mut request = serde_json::json!({
                "app_id": "dev.enzim.Text",
                "function_id": "switch_document",
                "risk": "mutating",
                "arguments_preview": r#"{"document_id":"Notes · 1a2b"}"#,
            });
            for (key, value) in subject.as_object().expect("object") {
                request[key] = value.clone();
            }
            let payload = serde_json::json!({"requests": [request]});
            Dialog::new(agent_center::pending_from(&payload).remove(0))
        };
        assert!(dialog(serde_json::json!({})).summary.is_some());
        let unknown = dialog(serde_json::json!({"subject_unknown": true}));
        assert!(unknown.summary.is_none() && !unknown.shows_request());
        assert_eq!(
            unknown.arguments,
            Some(vec![("ID".into(), "Notes · 1a2b".into())])
        );
        let rows = serde_json::json!([{"label": "document", "value": "Notes"}]);
        let partial = |arguments: &str| {
            dialog(serde_json::json!({"subject": rows, "arguments_preview": arguments}))
        };
        let text = partial(r#"{"document_id":"Notes · 1a2b","text":"Hello\nBen\u202e"}"#);
        assert!(text.summary.is_none() && !text.shows_request());
        assert_eq!(
            text.arguments,
            Some(vec![("New text".into(), "Hello\nBen\\u202e".into())])
        );
        assert!(partial(r#"{"text":{"nested":1}}"#).shows_request());
        let complete = dialog(serde_json::json!({"subject": rows, "subject_complete": true}));
        assert_eq!(
            complete.request.subject,
            [agent_center::SubjectRow {
                label: "document".into(),
                value: "Notes".into(),
                full: None,
            }]
        );
        assert!(!complete.shows_request() && complete.arguments.is_none());
        let opens = |risk: &str| {
            let rows = serde_json::json!([
                {"label": "document", "value": "Notes"},
                {"label": "opens", "value": "Text shows this document."},
            ]);
            let dialog = dialog(serde_json::json!({"subject": rows, "risk": risk}));
            dialog.opens().map(str::to_owned)
        };
        assert_eq!(opens("mutating").as_deref(), Some("Text shows this document."));
        assert_eq!(opens("destructive"), None);
        let search = dialog(serde_json::json!({
            "app_id": "dev.enzim.Music",
            "function_id": "search_tracks",
            "risk": "sensitive_read",
            "arguments_preview": r#"{"query":"Blue\nAllow"}"#,
        }));
        assert_eq!(search.summary.expect("search").target, r"Blue\u000aAllow");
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

