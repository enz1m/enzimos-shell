//! Settings › AI › Chat: which AI answers, and what belongs to that choice.

use super::{Message, SignIn, State, send};
use crate::settings_app::{Message as ParentMessage, SettingsApp, settings_row};
use enzimos_shell::{agent_accounts, i18n::tr};
use enzui_widgets::button::{ButtonKind, enz_button};
use iced::{
    Element, Task,
    widget::{Column, column},
};

const CHATGPT: &str = "chatgpt-login";
const LOCAL: &str = "local";

/// One AI that can answer in Chat.
struct Answer {
    id: String,
    title: String,
    detail: String,
    /// What the line needs before it can answer.
    missing: Option<Missing>,
    /// Off while there is no model that could answer.
    choosable: bool,
}

struct Missing {
    state: Option<&'static str>,
    label: &'static str,
    message: Message,
    enabled: bool,
}

impl State {
    /// Whether the account being set up from Chat can answer now.
    fn set_up_for_chat(&self) -> Option<String> {
        let id = self.for_chat.as_deref()?;
        let ready = if id == CHATGPT {
            self.sign_in == SignIn::Idle && self.chatgpt_signed_in() && self.busy.is_none()
        } else {
            self.agents.signed_in().any(|agent| agent == id)
        };
        // ChatGPT's own name differs from the kind of its provider.
        ready.then(|| match self.chatgpt_provider() {
            Some(provider) if id == CHATGPT => provider.id.clone(),
            _ => id.to_owned(),
        })
    }
}

impl SettingsApp {
    /// Has Chat use an account whose set-up was started from Chat, and reads
    /// the models of the AI that answers while its page is open.
    pub(in crate::settings_app) fn settle_chat(&mut self) -> Task<ParentMessage> {
        let ready = if self.local_ai.wanted_for_chat(LOCAL) {
            (self.local_ai.enabled && !self.local_text_model_ids().is_empty())
                .then(|| LOCAL.to_owned())
        } else {
            self.local_ai.set_up_for_chat()
        };
        if let Some(id) = ready
            && self.local_ai.provider_selectable(&id)
            && !self.assistant.busy()
            && self.controls_live()
        {
            self.local_ai.for_chat = None;
            return self.assistant_use(id);
        }
        if self.page == crate::settings_app::Page::Ai
            && self.subpage() == Some("ai/chat")
            && self.assistant_provider().is_some_and(|id| {
                id != LOCAL
                    && self
                        .answers()
                        .iter()
                        .any(|it| it.id == id && it.missing.is_none())
            })
        {
            return self.assistant.read_models();
        }
        Task::none()
    }

    pub(super) fn set_up_message(&mut self, id: String) -> Task<ParentMessage> {
        let open = self.update(ParentMessage::Section("ai/accounts"));
        Task::batch([open, Task::done(send(Message::StartForChat(id)))])
    }

    pub(super) fn start_for_chat(&mut self, id: String) -> Task<ParentMessage> {
        let start = if id == CHATGPT {
            Some(Message::SignIn)
        } else {
            agent_accounts::ids()
                .find(|agent| *agent == id)
                .and_then(|agent| self.local_ai.agents.set_up(agent))
                .map(Message::Agents)
        };
        self.local_ai.for_chat = Some(id);
        start.map_or_else(Task::none, |message| self.local_ai_message(message))
    }

    /// Why the AI `id` can't answer Chat, for example "Signed out".
    pub(super) fn chat_problem(&self, id: &str) -> Option<&'static str> {
        self.answers()
            .into_iter()
            .find(|answer| answer.id == id)?
            .missing
            .map(|missing| missing.state.unwrap_or_else(|| tr("shell-not-set-up")))
    }

    fn answers(&self) -> Vec<Answer> {
        let state = &self.local_ai;
        let live = self.controls_live() && state.busy.is_none() && !state.agents.working();
        let set_up = |id: &str, state, label| Missing {
            state,
            label,
            message: Message::SetUpForChat(id.to_owned()),
            enabled: live,
        };
        let current = self.assistant_provider();
        let mut answers = Vec::new();
        if matches!(state.gateway, Some(Ok(_))) {
            let provider = state.chatgpt_provider();
            let id = provider.map_or_else(|| CHATGPT.to_owned(), |it| it.id.clone());
            let signed_in = state.chatgpt_signed_in() && provider.is_some();
            let missing = (!signed_in).then(|| {
                if current.as_ref() == Some(&id) {
                    set_up(
                        CHATGPT,
                        Some(tr("ai-account-signed-out")),
                        "ai-account-sign-in-again",
                    )
                } else {
                    set_up(CHATGPT, None, "shell-sign-in")
                }
            });
            answers.push(Answer {
                id,
                title: tr("shell-chatgpt").to_owned(),
                detail: tr("ai-chat-chatgpt").to_owned(),
                missing,
                choosable: true,
            });
            answers.extend(
                state
                    .online()
                    .map(|provider| (provider, "ai-chat-key"))
                    .chain(state.servers().map(|provider| (provider, "ai-chat-server")))
                    .filter(|(provider, _)| provider.selectable)
                    .map(|(provider, detail)| Answer {
                        id: provider.id.clone(),
                        title: self.provider_title(&provider.id).to_owned(),
                        detail: tr(detail).to_owned(),
                        missing: None,
                        choosable: true,
                    }),
            );
        }
        answers.push(self.local_answer());
        for agent in agent_accounts::ids() {
            let signed_in = state.agents.signed_in().any(|id| id == agent);
            let added = state.agents.added().any(|id| id == agent);
            answers.push(Answer {
                id: agent.to_owned(),
                title: self.provider_title(agent).to_owned(),
                detail: tr(match agent {
                    "agent-codex" => "ai-chat-codex",
                    "agent-claude" => "ai-chat-claude",
                    _ => "ai-chat-antigravity",
                })
                .to_owned(),
                missing: (!signed_in && state.agents.known()).then(|| {
                    if added {
                        set_up(agent, Some(tr("ai-account-signed-out")), "shell-sign-in")
                    } else {
                        set_up(agent, None, "shell-set-up")
                    }
                }),
                choosable: true,
            });
        }
        // An AI that was taken away can still be the one that is chosen.
        if let Some(id) =
            current.filter(|id| !id.is_empty() && !answers.iter().any(|it| it.id == *id))
        {
            answers.push(Answer {
                title: self.provider_title(&id).to_owned(),
                detail: String::new(),
                missing: None,
                choosable: true,
                id,
            });
        }
        answers
    }

    /// Answers from this computer need a model first.
    fn local_answer(&self) -> Answer {
        let state = &self.local_ai;
        let live = self.controls_live() && !state.model_busy();
        let detail = tr("ai-chat-local").to_owned();
        let mut answer = Answer {
            id: LOCAL.to_owned(),
            title: tr("ai-this-computer").to_owned(),
            detail,
            missing: None,
            choosable: true,
        };
        if !state.enabled || !self.local_text_model_ids().is_empty() {
            return answer;
        }
        answer.choosable = state
            .offers
            .iter()
            .any(|offer| !offer.speech && offer.added);
        let offer = |default: bool| {
            state
                .offers
                .iter()
                .find(|offer| !offer.speech && !offer.added && (offer.default || !default))
        };
        if let Some(offer) = offer(true).or_else(|| offer(false)) {
            let download = state.downloads.iter().find(|it| it.model == offer.id);
            if let Some(download) = download.filter(|it| it.pending()) {
                answer.detail = format!("{}\n{}", answer.detail, download.label());
            } else {
                answer.detail = format!("{} · {}", answer.detail, offer.size);
                answer.missing = Some(Missing {
                    state: None,
                    label: "shell-download",
                    message: Message::FetchForChat(offer.id.clone()),
                    enabled: live && !offer.needs_runtime,
                });
            }
        }
        answer
    }

    fn answer_row(&self, answer: Answer, chosen: bool, live: bool) -> Element<'_, ParentMessage> {
        let pick = answer.missing.as_ref().map_or_else(
            || Message::UseInChat(answer.id.clone()),
            |missing| missing.message.clone(),
        );
        let mut row = settings_row(answer.title)
            .subtitle(answer.detail)
            .subtitle_wrap(true)
            .radio(chosen, send(pick))
            .id(format!("ai-chat-{}", answer.id).into())
            .enabled(live && answer.choosable);
        if let Some(missing) = answer.missing {
            row = row.suffix(
                iced::widget::row![
                    missing.state.map(|state| {
                        enzui_widgets::text::enz_text(state)
                            .size_px(self.text_px(12.0))
                            .muted_on(self.tokens().palette.surface)
                            .into_element()
                    }),
                    enz_button(tr(missing.label), send(missing.message))
                        .id(format!("ai-chat-set-up-{}", answer.id).into())
                        .kind(ButtonKind::Secondary)
                        .enabled(live && missing.enabled)
                        .into_element(),
                ]
                .spacing(10)
                .align_y(iced::Center),
            );
        }
        row.into_element()
    }

    fn answers_card(&self) -> Element<'_, ParentMessage> {
        let mut rows = column![].spacing(2);
        if let Some(Err(error)) = &self.assistant.config {
            rows = rows.push(
                settings_row(tr("shell-the-assistant-cannot-be-set-up"))
                    .subtitle(error.clone())
                    .subtitle_wrap(true)
                    .icon("triangle-alert")
                    .into_element(),
            );
        }
        let current = self
            .assistant_provider()
            .unwrap_or_else(|| LOCAL.to_owned());
        let live = self.controls_live()
            && !self.assistant.busy()
            && matches!(self.assistant.config, Some(Ok(_)));
        if current.is_empty() {
            rows = rows.push(
                settings_row(tr("ai-chat-choose"))
                    .subtitle(tr("ai-chat-none-detail"))
                    .subtitle_wrap(true)
                    .icon("circle-alert")
                    .into_element(),
            );
        }
        for answer in self.answers() {
            let chosen = answer.id == current;
            rows = rows.push(self.answer_row(answer, chosen, live));
        }
        if let Some(error) = &self.assistant.error {
            rows = rows.push(self.caption_row_text(error.clone()));
        }
        self.section_card_for("ai/chat", self.mark_setting("ai/chat-provider", rows))
            .title(tr("ai-chat-answers"))
            .description(tr("ai-chat-answers-detail"))
            .into_element()
    }

    fn chat_more_card(&self) -> Element<'_, ParentMessage> {
        let model = self
            .local_ai
            .inference()
            .filter(|inference| !inference.models.is_empty())
            .map_or_else(
                || tr("shell-none").to_owned(),
                |inference| {
                    self.model_title(&inference.preferences.default_model)
                        .to_owned()
                },
            );
        self.section_card(
            column![
                settings_row(tr("ai-may-title"))
                    .icon("shield-check")
                    .action(
                        self.approval_default(),
                        ParentMessage::Section("ai/permissions"),
                    )
                    .id("ai-chat-permissions".into())
                    .into_element(),
                self.assistant_window_line(),
                settings_row(tr("ai-chat-models"))
                    .icon("laptop")
                    .action(model, ParentMessage::Section("ai/models"))
                    .id("ai-chat-models".into())
                    .into_element(),
                settings_row(tr("ai-accounts-title"))
                    .icon("user-round")
                    .action(
                        self.accounts_summary(),
                        ParentMessage::Section("ai/accounts"),
                    )
                    .id("ai-chat-accounts".into())
                    .into_element(),
            ]
            .spacing(2),
        )
        .title(tr("ai-chat-more"))
        .into_element()
    }

    pub(super) fn chat_page<'a>(
        &'a self,
        mut body: Column<'a, ParentMessage>,
    ) -> Column<'a, ParentMessage> {
        if enzimos_shell::agent_harness::installed() {
            body = body.push(self.answers_card());
            if let Some(rows) = self.assistant_model_rows() {
                let provider = self.assistant_provider().unwrap_or_default();
                let title = if provider == LOCAL {
                    tr("ai-this-computer").to_owned()
                } else {
                    self.provider_title(&provider).to_owned()
                };
                body = body.push(self.section_card(rows).title(&title).into_element());
            }
        }
        body.push(self.chat_more_card())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use enzimos_shell::agent_setup::Message as Agents;

    #[test]
    fn an_unfinished_set_up_never_replaces_a_later_choice() {
        let directory = tempfile::tempdir().unwrap();
        let store =
            enzimos_shell::settings::Store::at(directory.path().join("settings.json")).unwrap();
        let mut app = SettingsApp::model(store);
        let claude = || Some("agent-claude".to_owned());
        let _ = app.local_ai_message(Message::Agents(Agents::ClaudeAccount(Some(0))));
        app.local_ai.for_chat = claude();
        let _ = app.local_ai_message(Message::Agents(Agents::ClaudeAccount(None)));
        assert_eq!(app.local_ai.for_chat, None);
        app.local_ai.for_chat = claude();
        let _ = app.local_ai_message(Message::UseInChat("agent-codex".into()));
        assert_eq!(app.local_ai.for_chat, None);
    }
}
