//! MCP Center consent dialog; unanswered requests remain subject to the broker's deny timeout.

use enzimos_shell::agent_center::{self, Decision, Pending};
use enzimos_shell::arm_delay::ArmGate;
use enzimos_shell::i18n::{self, tr};
use enzimos_shell::system_dialog::{self, Refit};
use enzimos_shell::tr;
use enzui_theme::EnzTheme;
use enzui_widgets::{
    badge::{BadgeTone, enz_badge},
    button::{ButtonKind, enz_button},
    text::{TextSize, TextTone, enz_text},
};
use iced::widget::{Space, column, container, row};
use iced::{Alignment, Element, Length, Subscription, Task, window};
use std::time::Duration;

#[derive(Clone, Debug)]
enum Message {
    Pending(Vec<Pending>),
    Decide(Decision),
    Decided(String, Result<(), String>),
    Closed(window::Id),
    Key(iced::keyboard::Key),
    Shown(window::Id),
    Focused(window::Id),
    Armed,
    Idle,
}

struct Dialog {
    request: Pending,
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
    light: bool,
}

const ICON: &str = "shield-question-mark";
const APP_ID: &str = "dev.enzim.AgentConsent";
const DETAILS_HEIGHT: f32 = 120.0;
const DETAILS_PADDING: f32 = 10.0;

fn debug(message: impl FnOnce() -> String) {
    if std::env::var_os("ENZUI_AGENT_CONSENT_DEBUG").is_some() {
        eprintln!("enzimos-agent-consent: {}", message());
    }
}

fn risk(risk: &str) -> (&'static str, BadgeTone) {
    match risk {
        "read_only" => (tr("shell-reads-information"), BadgeTone::Default),
        "sensitive_read" => (tr("shell-reads-private-information"), BadgeTone::Warning),
        "mutating" => (tr("shell-makes-changes"), BadgeTone::Warning),
        "destructive" => (tr("shell-can-delete-or-overwrite-data"), BadgeTone::Error),
        "external_side_effect" => (tr("shell-acts-outside-this-computer"), BadgeTone::Error),
        _ => (tr("shell-unknown-effect"), BadgeTone::Error),
    }
}

impl App {
    fn new() -> (Self, Task<Message>) {
        let light = enzimos_shell::settings::Store::from_environment()
            .and_then(|s| s.load().ok())
            .is_some_and(|s| s.light);
        (
            Self {
                current: None,
                queue: Vec::new(),
                answered: Default::default(),
                light,
            },
            Task::none(),
        )
    }
    fn tokens(&self) -> EnzTheme {
        if self.light {
            EnzTheme::light()
        } else {
            EnzTheme::dark()
        }
    }
    fn open_next(&mut self) -> Task<Message> {
        let Some(request) = self.queue.first().cloned() else {
            return Task::none();
        };
        let mut dialog = Dialog {
            request,
            window: window::Id::unique(),
            height: 0.0,
            deciding: false,
            shown_at: None,
            notice: None,
            gate: ArmGate::default(),
        };
        dialog.height = system_dialog::height(self.measured(&dialog), 360.0);
        let (window, open) = window::open(system_dialog::window_settings(APP_ID, dialog.height));
        dialog.window = window;
        self.current = Some(dialog);
        open.map(Message::Shown)
    }
    // A notice can make the dialog taller than the compositor's fixed size for
    // it; reopen at the new height, which also restarts the arming delay. A
    // shorter notice afterwards shrinks the dialog back in place.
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
        i18n::localizer().view(|| self.body(dialog))
    }
    fn close_current(&mut self) -> Task<Message> {
        self.current
            .take()
            .map_or_else(Task::none, |dialog| window::close(dialog.window))
    }
    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            // Waiting for the blocking broker poll at shutdown would delay the next prompt.
            Message::Idle if self.current.is_none() && self.queue.is_empty() => std::process::exit(0),
            Message::Idle => Task::none(),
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
            Message::Decide(decision) => {
                let Some(dialog) = self.current.as_mut().filter(|d| !d.deciding) else {
                    return Task::none();
                };
                if grants(decision)
                    && (!dialog.gate.armed()
                        || !dialog
                            .request
                            .allowed
                            .iter()
                            .any(|scope| scope == scope_key(decision)))
                {
                    return Task::none();
                }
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
            // Dismissing the dialog is a refusal, never a silent approval.
            Message::Closed(window)
                if self.current.as_ref().is_some_and(|d| d.window == window) =>
            {
                self.update(Message::Decide(Decision::Deny))
            }
            Message::Closed(_) => Task::none(),
            Message::Key(iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape)) => {
                self.update(Message::Decide(Decision::Deny))
            }
            Message::Key(_) => Task::none(),
        }
    }
    fn view(&self, window: window::Id) -> Element<'_, Message> {
        let Some(dialog) = self.current.as_ref().filter(|d| d.window == window) else {
            return Space::new().into();
        };
        system_dialog::surface(self.measured(dialog), &self.tokens().palette)
    }
    fn body<'a>(&'a self, dialog: &'a Dialog) -> Element<'a, Message> {
        let palette = self.tokens().palette;
        let request = &dialog.request;
        let named = |name: &str, id: &str| {
            if name.is_empty() {
                id.to_owned()
            } else {
                name.to_owned()
            }
        };
        let (effect, tone) = risk(&request.risk);
        let allowed = |decision: Decision| {
            request
                .allowed
                .iter()
                .any(|scope| scope == scope_key(decision))
        };
        let position = (self.queue.len() > 1).then(|| {
            let at = self
                .queue
                .iter()
                .position(|p| p.request_id == request.request_id)
                .map_or(1, |i| i + 1);
            enz_text(tr!("shell-of", "arg0" => format!("{:}", at), "arg1" => format!("{:}", self.queue.len())))
                .size(TextSize::Footnote)
                .muted_on(palette.surface)
                .into_element()
        });
        let header = system_dialog::header_with(
            enzui_widgets::icon::enz_icon(ICON)
                .size(20.0)
                .into_element(),
            tr!("shell-consent-allow-agent-to-use-app", "arg0" => named(&request.agent_name, &request.agent_id), "arg1" => named(&request.app_name, &request.app_id)),
            position,
        );
        let mut function = column![
            row![
                enz_text(named(&request.function_title, &request.function_id))
                    .weight_rung(enzui_theme::WeightRung::Semibold)
                    .into_element(),
                enz_badge(effect).tone(tone).into_element(),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(4);
        if !request.function_description.is_empty() {
            function = function.push(system_dialog::message(
                request.function_description.clone(),
                &palette,
            ));
        }
        let mut sections = vec![header, function.into()];
        // What exactly is being allowed: the call's own arguments.
        if let Some(arguments) = &request.arguments {
            let fill = palette.surface_alt;
            let text = || {
                enz_text(arguments.clone())
                    .size(TextSize::Footnote)
                    .font_role(enzui_theme::FontRole::Monospace)
                    .width(Length::Fill)
                    .into_element()
            };
            // Short arguments take only their own height; long ones scroll.
            let inner = system_dialog::WIDTH - 2.0 * system_dialog::PADDING - 2.0 * DETAILS_PADDING;
            let box_height = system_dialog::measure::<Message>(text(), inner)
                .map_or(DETAILS_HEIGHT, |height| height.min(DETAILS_HEIGHT))
                + 2.0 * DETAILS_PADDING;
            sections.push(
                column![
                    enz_text(tr("shell-consent-details"))
                        .size(TextSize::Footnote)
                        .weight_rung(enzui_theme::WeightRung::Semibold)
                        .into_element(),
                    container(enzui_widgets::scrollable(text()).height(Length::Fill))
                        .padding(DETAILS_PADDING)
                        .height(Length::Fixed(box_height))
                        .width(Length::Fill)
                        .style(move |_| container::Style {
                            background: Some(fill.into()),
                            border: iced::Border {
                                radius: 8.0.into(),
                                ..Default::default()
                            },
                            ..Default::default()
                        }),
                ]
                .spacing(6)
                .into(),
            );
        }
        sections.push(
            column![
                enz_text(tr!("shell-consent-agent-id", "arg0" => request.agent_id.clone()))
                    .size(TextSize::Footnote)
                    .muted_on(palette.surface)
                    .into_element(),
                enz_text(tr!("shell-consent-app-function", "arg0" => request.app_id.clone(), "arg1" => request.function_id.clone()))
                    .size(TextSize::Footnote)
                    .muted_on(palette.surface)
                    .into_element(),
            ]
            .spacing(2)
            .into(),
        );
        if let Some(notice) = &dialog.notice {
            sections.push(
                enz_text(notice.clone())
                    .size(TextSize::Footnote)
                    .tone_on(TextTone::Danger, palette.surface)
                    .width(Length::Fill)
                    .into_element(),
            );
        }
        let busy = dialog.deciding;
        let can_grant = !busy && dialog.gate.armed();
        // The narrowest grant is the default action; broader ones sit above it.
        let mut scopes: Vec<(Decision, &str)> = [
            (Decision::Always, tr("shell-always-allow")),
            (Decision::Session, tr("shell-allow-this-session")),
            (Decision::Once, tr("shell-allow-once")),
        ]
        .into_iter()
        .filter(|(decision, _)| allowed(*decision))
        .collect();
        let default = scopes.pop().map(|(decision, label)| {
            enz_button(label, Message::Decide(decision))
                .enabled(can_grant)
                .into_element()
        });
        let grants: Vec<Element<'_, Message>> = scopes
            .into_iter()
            .map(|(decision, label)| {
                enz_button(label, Message::Decide(decision))
                    .kind(ButtonKind::Secondary)
                    .enabled(can_grant)
                    .into_element()
            })
            .collect();
        let never = enz_button(tr("shell-never-allow"), Message::Decide(Decision::Never))
            .kind(ButtonKind::Plain)
            .enabled(!busy)
            .into_element();
        let deny = enz_button(
            enzimos_shell::i18n::tr("shell-deny"),
            Message::Decide(Decision::Deny),
        )
        .kind(ButtonKind::Secondary)
        .id("agent-consent-deny".into())
        .enabled(!busy)
        .into_element();
        let decide = system_dialog::actions(Some(never), [deny].into_iter().chain(default));
        let actions = if grants.is_empty() {
            decide
        } else {
            column![system_dialog::actions(None, grants), decide]
                .spacing(8)
                .into()
        };
        system_dialog::body(sections, actions)
    }
    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            if self.current.is_none() && self.queue.is_empty() {
                iced::time::every(Duration::from_secs(10)).map(|_| Message::Idle)
            } else {
                Subscription::none()
            },
            Subscription::run(poll).map(Message::Pending),
            window::close_requests().map(Message::Closed),
            window::events().filter_map(|(id, event)| {
                matches!(event, window::Event::Focused).then_some(Message::Focused(id))
            }),
            iced::event::listen_with_interest(
                iced::event::Interest::KEYBOARD,
                |event, status, _| match (event, status) {
                    (
                        iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { key, .. }),
                        iced::event::Status::Ignored,
                    ) => Some(Message::Key(key)),
                    _ => None,
                },
            ),
        ])
    }
}

fn grants(decision: Decision) -> bool {
    !matches!(decision, Decision::Deny | Decision::Never)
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
