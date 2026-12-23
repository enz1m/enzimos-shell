use super::{Message as ParentMessage, SettingsApp};
use enzimos_shell::agent_harness::terminal::{self, Action};
use enzimos_shell::agent_harness::{self, ApprovalMode, Edit, Server, Summary};
use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use enzui_widgets::modal_host::ModalHostEvent;
use enzui_widgets::{
    button::{ButtonKind, enz_button},
    icon::enz_icon,
    text::enz_text,
    text_field::enz_text_field,
};
use iced::{
    Element, Task,
    widget::{Column, column, row, text_editor},
};

#[derive(Default)]
pub(super) struct State {
    loading: bool,
    // `Ok(None)`: no configuration yet.
    pub(super) config: Option<Result<Option<serde_json::Value>, String>>,
    running: bool,
    models: Option<Result<Vec<agent_harness::ChatModel>, String>>,
    reading_models: bool,
    root: String,
    skills: String,
    pub(super) error: Option<String>,
    busy: bool,
    // What the running harness lists; `None` until read.
    found: Option<Result<Vec<agent_harness::Skill>, String>>,
    server: Option<ServerDraft>,
    skill: Option<SkillDraft>,
    // Turning on terminal commands waits for an explicit confirmation.
    pub(super) terminal: terminal::Control,
}

#[derive(Default)]
struct ServerDraft {
    name: String,
    web: bool,
    program: String,
    arguments: text_editor::Content,
    url: String,
    authorization: String,
    reveal: bool,
    error: Option<String>,
}

#[derive(Default)]
struct SkillDraft {
    folder: String,
    name: String,
    description: String,
    instructions: text_editor::Content,
    error: Option<String>,
    busy: bool,
}

// Secret drafts must remain redacted in Debug output.
#[derive(Clone)]
pub(super) struct Secret(String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret")
    }
}

#[derive(Clone, Debug)]
pub(super) enum Field {
    Name(String),
    Program(String),
    Arguments(text_editor::Action),
    Url(String),
    Authorization(Secret),
    SkillFolder(String),
    SkillName(String),
    Description(String),
    Instructions(text_editor::Action),
}

#[derive(Clone, Debug)]
pub(super) enum Message {
    Host(ModalHostEvent),
    Field(Field),
    OpenServer,
    ServerWeb(bool),
    Reveal,
    SaveServer,
    OpenSkill,
    CreateSkill,
    Created(Result<(), String>),
    Listed(Result<Vec<agent_harness::Skill>, String>),
    Close,
    Loaded(bool, terminal::Snapshot),
    Create,
    Edit(Edit),
    Root(String),
    Skills(String),
    ListModels,
    Models(String, Result<Vec<agent_harness::ChatModel>, String>),
    Run(bool),
    Ran(Result<(), String>),
    Terminal(Action),
    ConfigChanged,
    ConfigRead(terminal::Snapshot),
}

impl State {
    pub(super) fn busy(&self) -> bool {
        self.busy
    }

    /// Reads the models of the chosen provider, once.
    pub(super) fn read_models(&mut self) -> Task<ParentMessage> {
        if self.models.is_some() || self.reading_models || self.busy || self.loading {
            return Task::none();
        }
        self.reading_models = true;
        Task::done(ParentMessage::Assistant(Message::ListModels))
    }
}

fn list() -> Task<ParentMessage> {
    Task::perform(
        async {
            tokio::task::spawn_blocking(|| {
                agent_harness::request("skills.list", serde_json::json!({}))
                    .map(|listed| agent_harness::skills(&listed))
            })
            .await
            .unwrap_or_else(|_| Err(tr("shell-the-skills-could-not-be-listed").into()))
        },
        |skills| ParentMessage::Assistant(Message::Listed(skills)),
    )
}

fn load(terminal: &mut terminal::Control) -> Task<ParentMessage> {
    let read = terminal.refresh();
    Task::perform(
        async move { tokio::join!(agent_harness::running(), read) },
        |(running, snapshot)| ParentMessage::Assistant(Message::Loaded(running, snapshot)),
    )
}

impl SettingsApp {
    pub(super) fn assistant_read(&mut self) -> Task<ParentMessage> {
        if self.assistant.config.is_some() || self.assistant.loading || !agent_harness::installed()
        {
            return Task::none();
        }
        self.assistant.loading = true;
        load(&mut self.assistant.terminal)
    }
    /// Has new chats answered by `provider`, setting the Assistant up if needed.
    pub(super) fn assistant_use(&mut self, provider: String) -> Task<ParentMessage> {
        if !self.controls_live()
            || self.assistant.busy
            || !self.local_ai.provider_selectable(&provider)
        {
            return Task::none();
        }
        self.assistant.busy = true;
        self.assistant.error = None;
        self.assistant.models = None;
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || agent_harness::use_provider(&provider))
                    .await
                    .unwrap_or_else(|_| Err(tr("shell-the-configuration-cannot-be-written").into()))
            },
            |result| ParentMessage::Assistant(Message::Ran(result)),
        )
    }
    pub(super) fn assistant_message(&mut self, message: Message) -> Task<ParentMessage> {
        let state = &mut self.assistant;
        match message {
            Message::Loaded(running, snapshot) => {
                let Some(config) = state.terminal.accept(snapshot) else {
                    return Task::none();
                };
                state.loading = false;
                state.busy = false;
                state.running = running;
                let configured = matches!(config, Ok(Some(_)));
                state.config = Some(config);
                state.found = None;
                // Only a running harness can list or create skills.
                if running && configured {
                    list()
                } else {
                    Task::none()
                }
            }
            Message::Listed(skills) => {
                state.found = Some(skills);
                Task::none()
            }
            Message::Host(ModalHostEvent::Dismissed(_)) | Message::Close => {
                state.server = None;
                state.skill = state.skill.take().filter(|draft| draft.busy);
                Task::none()
            }
            Message::Host(event) => enzui_widgets::modal_host::focus_wrap_operation(event)
                .map_or_else(Task::none, iced::advanced::widget::operate),
            Message::OpenServer => {
                state.server = Some(ServerDraft::default());
                Task::none()
            }
            Message::ServerWeb(web) => {
                if let Some(draft) = &mut state.server {
                    draft.web = web;
                    draft.error = None;
                }
                Task::none()
            }
            Message::Reveal => {
                if let Some(draft) = &mut state.server {
                    draft.reveal = !draft.reveal;
                }
                Task::none()
            }
            Message::Field(field) => {
                match (field, &mut state.server, &mut state.skill) {
                    (Field::Name(text), Some(draft), _) => {
                        draft.name = text.chars().take(24).collect();
                    }
                    (Field::Program(text), Some(draft), _) => {
                        draft.program = text.chars().take(4096).collect();
                    }
                    (Field::Arguments(action), Some(draft), _) => {
                        draft.arguments.perform(action);
                    }
                    (Field::Url(text), Some(draft), _) => {
                        draft.url = text.chars().take(4096).collect();
                    }
                    (Field::Authorization(Secret(text)), Some(draft), _) => {
                        draft.authorization = text.chars().take(4096).collect();
                    }
                    (Field::SkillFolder(folder), _, Some(draft)) if !draft.busy => {
                        draft.folder = folder;
                    }
                    (Field::SkillName(text), _, Some(draft)) if !draft.busy => {
                        draft.name = text.chars().take(64).collect();
                    }
                    (Field::Description(text), _, Some(draft)) if !draft.busy => {
                        draft.description = text.chars().take(1024).collect();
                    }
                    (Field::Instructions(action), _, Some(draft))
                        if !draft.busy || !action.is_edit() =>
                    {
                        draft.instructions.perform(action);
                    }
                    _ => {}
                }
                Task::none()
            }
            Message::SaveServer => {
                let (Some(draft), Some(Ok(Some(config)))) = (&mut state.server, &state.config)
                else {
                    return Task::none();
                };
                let server = if draft.web {
                    Server::Web {
                        url: draft.url.trim().to_owned(),
                        authorization: Some(draft.authorization.trim().to_owned())
                            .filter(|token| !token.is_empty()),
                    }
                } else {
                    let program = draft.program.trim();
                    let runnable = std::fs::metadata(program).is_ok_and(|meta| {
                        use std::os::unix::fs::PermissionsExt;
                        meta.is_file() && meta.permissions().mode() & 0o111 != 0
                    });
                    if !runnable {
                        draft.error =
                            Some(tr("shell-there-is-no-runnable-program-at-that-path").into());
                        return Task::none();
                    }
                    let arguments = draft.arguments.text();
                    let argv = std::iter::once(program.to_owned())
                        .chain(
                            arguments
                                .lines()
                                .map(str::trim)
                                .filter(|arg| !arg.is_empty())
                                .map(str::to_owned),
                        )
                        .collect();
                    Server::Program { argv }
                };
                let mut config = config.clone();
                match agent_harness::apply(
                    &mut config,
                    &Edit::AddServer(draft.name.trim().to_owned(), server),
                ) {
                    Ok(()) => {
                        state.server = None;
                        self.assistant_save(config)
                    }
                    Err(error) => {
                        draft.error = Some(error);
                        Task::none()
                    }
                }
            }
            Message::OpenSkill => {
                let Some(Ok(Some(config))) = &state.config else {
                    return Task::none();
                };
                let folder = agent_harness::summary(config)
                    .writable_skills
                    .into_iter()
                    .next()
                    .unwrap_or_default();
                state.skill = Some(SkillDraft {
                    folder,
                    ..SkillDraft::default()
                });
                Task::none()
            }
            Message::CreateSkill => {
                let Some(draft) = &mut state.skill else {
                    return Task::none();
                };
                if draft.busy {
                    return Task::none();
                }
                let (folder, name, description, instructions) = (
                    draft.folder.clone(),
                    draft.name.trim().to_owned(),
                    draft.description.trim().to_owned(),
                    draft.instructions.text(),
                );
                if let Err(error) = agent_harness::new_skill(&name, &description, &instructions) {
                    draft.error = Some(error);
                    return Task::none();
                }
                draft.busy = true;
                draft.error = None;
                let fields = serde_json::json!({"directory": folder, "name": name, "description": description, "instructions": instructions});
                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            agent_harness::request("skills.create", fields).map(drop)
                        })
                        .await
                        .unwrap_or_else(|_| Err(tr("shell-the-skill-could-not-be-created").into()))
                    },
                    |result| ParentMessage::Assistant(Message::Created(result)),
                )
            }
            Message::Created(result) => {
                match (result, &mut state.skill) {
                    (Ok(()), _) => {
                        state.skill = None;
                        return list();
                    }
                    (Err(error), Some(draft)) => {
                        draft.busy = false;
                        draft.error = Some(error);
                    }
                    (Err(error), None) => state.error = Some(error),
                }
                Task::none()
            }
            Message::Create => self.assistant_save(agent_harness::starter()),
            Message::ConfigChanged => {
                if !state.loading && !state.busy {
                    return Task::perform(state.terminal.refresh(), |snapshot| {
                        ParentMessage::Assistant(Message::ConfigRead(snapshot))
                    });
                }
                Task::none()
            }
            Message::ConfigRead(snapshot) => {
                if !state.loading
                    && !state.busy
                    && let Some(config) = state.terminal.accept(snapshot)
                {
                    state.config = Some(config);
                }
                Task::none()
            }
            Message::Terminal(action) => {
                if matches!(action, Action::Arm(_) | Action::Cancel) {
                    state.terminal.request(action);
                    return Task::none();
                }
                if state.busy || state.loading || self.closing {
                    return Task::none();
                }
                let Some(on) = state.terminal.request(action) else {
                    if matches!(action, Action::Switch(true)) && state.terminal.confirming() {
                        return Task::batch([
                            iced::widget::operation::focus("assistant-terminal-cancel"),
                            Task::perform(state.terminal.arm_after_delay(), |action| {
                                ParentMessage::Assistant(Message::Terminal(action))
                            }),
                        ]);
                    }
                    return Task::none();
                };
                state.busy = true;
                state.error = None;
                Task::perform(terminal::set(on), |result| {
                    ParentMessage::Assistant(Message::Ran(result))
                })
            }
            Message::Edit(Edit::TerminalCommands(_)) => Task::none(),
            Message::Edit(edit) => {
                if let Edit::ApproveProvider(id) = &edit
                    && !self.local_ai.provider_selectable(id)
                {
                    return Task::none();
                }
                let Some(Ok(Some(mut config))) = state.config.clone() else {
                    return Task::none();
                };
                match agent_harness::apply(&mut config, &edit) {
                    Ok(()) => {
                        match edit {
                            Edit::AddRoot(_) => state.root.clear(),
                            Edit::AddSkills(_) => state.skills.clear(),
                            Edit::Provider(_) | Edit::ApproveProvider(_) => {
                                state.models = None;
                            }
                            _ => {}
                        }
                        self.assistant_save(config)
                    }
                    Err(error) => {
                        state.error = Some(error);
                        Task::none()
                    }
                }
            }
            Message::Root(text) => {
                state.root = text;
                Task::none()
            }
            Message::Skills(text) => {
                state.skills = text;
                Task::none()
            }
            Message::ListModels => {
                state.reading_models = false;
                let Some(Ok(Some(config))) = &state.config else {
                    return Task::none();
                };
                let Summary {
                    gateway, provider, ..
                } = agent_harness::summary(config);
                state.models = None;
                state.reading_models = true;
                Task::perform(
                    async move {
                        if enzimos_shell::agent_accounts::name(&provider).is_some()
                            && let Err(error) = agent_harness::ready().await
                        {
                            return (provider, Err(error));
                        }
                        let selected = provider.clone();
                        let models = tokio::task::spawn_blocking(move || {
                            agent_harness::model_catalogue(&gateway, &provider)
                        })
                        .await
                        .unwrap_or_else(|_| Err(tr("shell-the-ai-gateway-did-not-answer").into()));
                        (selected, models)
                    },
                    |(provider, models)| {
                        ParentMessage::Assistant(Message::Models(provider, models))
                    },
                )
            }
            Message::Models(provider, models) => {
                state.reading_models = false;
                if let Some(Ok(Some(config))) = &state.config
                    && agent_harness::summary(config).provider == provider
                {
                    state.models = Some(models);
                }
                Task::none()
            }
            Message::Run(on) => {
                state.busy = true;
                state.error = None;
                Task::perform(agent_harness::set_running(on), |result| {
                    ParentMessage::Assistant(Message::Ran(result))
                })
            }
            Message::Ran(result) => {
                state.error = result.err();
                load(&mut state.terminal)
            }
        }
    }
    fn assistant_save(&mut self, config: serde_json::Value) -> Task<ParentMessage> {
        let state = &mut self.assistant;
        let previous = state
            .config
            .as_ref()
            .and_then(|v| v.as_ref().ok())
            .cloned()
            .flatten();
        state.busy = true;
        state.error = None;
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || agent_harness::save(&config, previous.as_ref()))
                    .await
                    .unwrap_or_else(|_| Err(tr("shell-the-configuration-cannot-be-written").into()))
            },
            |result| {
                ParentMessage::Assistant(match result {
                    Ok(()) => Message::Ran(Ok(())),
                    Err(error) => Message::Ran(Err(error)),
                })
            },
        )
    }
    /// The Assistant's own file, or one row that says why it can't be used yet.
    fn assistant_file(&self) -> Result<Summary, Element<'_, ParentMessage>> {
        let state = &self.assistant;
        let live = self.controls_live() && !state.busy;
        let note = if !agent_harness::installed() {
            crate::settings_app::settings_row(tr("shell-the-assistant-is-not-installed"))
                .subtitle(tr("shell-assistant-not-installed-detail"))
        } else {
            match &state.config {
                None => crate::settings_app::settings_row(tr("shell-reading")),
                Some(Err(error)) => {
                    crate::settings_app::settings_row(tr("shell-the-assistant-cannot-be-set-up"))
                        .subtitle(error.clone())
                }
                Some(Ok(None)) => {
                    crate::settings_app::settings_row(tr("shell-set-up-the-assistant"))
                        .subtitle(tr("shell-uses-the-local-provider-only-with-no-folders-and-no-action-without-asking-no"))
                        .control(
                            enz_button(
                                tr("shell-set-up"),
                                ParentMessage::Assistant(Message::Create),
                            )
                            .id("assistant-set-up".into())
                            .kind(ButtonKind::Secondary)
                            .enabled(live)
                            .into_element(),
                        )
                }
                Some(Ok(Some(config))) => return Ok(agent_harness::summary(config)),
            }
        };
        Err(note.subtitle_wrap(true).icon("bot").into_element())
    }

    /// Why the last change was not saved, and when a saved one counts.
    fn assistant_note(&self) -> Option<Element<'_, ParentMessage>> {
        let state = &self.assistant;
        self.assistant_error().or_else(|| {
            state.running.then(|| {
                self.assistant_line(tr("shell-changes-reach-the-service-when-it-starts-again"))
            })
        })
    }

    /// Why the last change was not saved, or the service did not start or stop.
    pub(super) fn assistant_error(&self) -> Option<Element<'_, ParentMessage>> {
        let error = self.assistant.error.as_deref()?;
        Some(self.assistant_line(error))
    }

    fn assistant_line(&self, text: &str) -> Element<'_, ParentMessage> {
        enz_text(text.to_owned())
            .size_px(self.text_px(12.0))
            .muted_on(self.tokens().palette.background)
            .wrap(true)
            .into_element()
    }

    /// The approval mode of new chats, for the line that leads to it.
    pub(super) fn approval_default(&self) -> String {
        match &self.assistant.config {
            Some(Ok(Some(config))) => agent_harness::summary(config)
                .approval_default
                .label()
                .to_owned(),
            _ => String::new(),
        }
    }

    /// Settings › AI › Chat › What AI may do.
    pub(super) fn permissions_page<'a>(
        &'a self,
        body: Column<'a, ParentMessage>,
    ) -> Column<'a, ParentMessage> {
        let live = self.controls_live() && !self.assistant.busy;
        let summary = match self.assistant_file() {
            Ok(summary) => summary,
            Err(note) => {
                return body
                    .push(self.section_card_for("ai/permissions", note).into_element())
                    .push(self.app_permissions_card())
                    .push(self.activity_card())
                    .push(self.assistant_note());
            }
        };
        // Commands that are allowed stay in sight.
        let commands = self.assistant.terminal.enabled();
        let shown = commands || self.advanced_open("ai/permissions");
        body.push(
            self.section_card_for("ai/permissions", self.approval_rows(&summary, live))
                .title(tr("ai-may-ask-title"))
                .into_element(),
        )
        .push(self.app_permissions_card())
        .push(
            self.section_card(self.mark_setting("ai/folders", self.folder_rows(&summary, live)))
                .title(tr("ai-may-folders-title"))
                .description(tr("ai-may-folders-detail"))
                .into_element(),
        )
        .push(self.activity_card())
        .push((!commands).then(|| self.advanced_line("ai/permissions")))
        .push(shown.then(|| self.section_card(self.command_rows(live)).into_element()))
        .push(self.assistant_note())
    }

    /// Settings › AI › Advanced › Tool servers and skills.
    pub(super) fn tools_page<'a>(
        &'a self,
        body: Column<'a, ParentMessage>,
    ) -> Column<'a, ParentMessage> {
        let live = self.controls_live() && !self.assistant.busy;
        let body = match self.assistant_file() {
            Err(note) => body.push(self.section_card_for("ai/tools", note).into_element()),
            Ok(summary) => body
                .push(
                    self.section_card_for("ai/tools", self.server_rows(&summary, live))
                        .title(tr("ai-tool-servers-title"))
                        .description(tr("ai-tool-servers-detail"))
                        .into_element(),
                )
                .push(
                    self.section_card(
                        self.mark_setting("ai/skills", self.skill_rows(&summary, live)),
                    )
                    .title(tr("shell-skills"))
                    .description(tr(
                        "shell-instructions-you-can-add-to-a-message-in-the-assistant-they-never-grant-file",
                    ))
                    .into_element(),
                ),
        };
        body.push(self.assistant_extensions_section())
            .push(self.assistant_note())
    }

    pub(super) fn assistant_service_row(&self) -> Element<'_, ParentMessage> {
        let state = &self.assistant;
        crate::settings_app::settings_row(tr("ai-assistant-service-title"))
            .subtitle(if state.running {
                tr("shell-running")
            } else {
                tr("shell-stopped")
            })
            .icon("bot")
            .control(
                enz_button(
                    if state.running {
                        tr("shell-stop")
                    } else {
                        tr("shell-start")
                    },
                    ParentMessage::Assistant(Message::Run(!state.running)),
                )
                .id("assistant-run".into())
                .kind(ButtonKind::Secondary)
                .enabled(
                    self.controls_live()
                        && !state.busy
                        && matches!(state.config, Some(Ok(Some(_)))),
                )
                .into_element(),
            )
            .into_element()
    }

    /// The model of the AI that answers in Chat.
    pub(super) fn assistant_model_rows(&self) -> Option<Column<'_, ParentMessage>> {
        use enzui_widgets::combo_box::enz_combo_box;
        let state = &self.assistant;
        let Some(Ok(Some(config))) = &state.config else {
            return None;
        };
        let summary = agent_harness::summary(config);
        if summary.provider.is_empty() {
            return None;
        }
        let local = summary.provider == "local";
        let mut models: Vec<(String, String)> = if local {
            self.local_text_model_ids()
                .into_iter()
                .map(|id| (self.model_title(&id).to_owned(), id))
                .collect()
        } else {
            state
                .models
                .iter()
                .flatten()
                .flatten()
                .map(|model| {
                    let title = model.name.as_ref().unwrap_or(&model.id);
                    (title.clone(), model.id.clone())
                })
                .collect()
        };
        if local && models.is_empty() {
            return None;
        }
        models.insert(0, (tr("shell-automatic").to_owned(), String::new()));
        if !models.iter().any(|(_, id)| *id == summary.model) {
            let title = self.model_title(&summary.model).to_owned();
            models.push((title, summary.model.clone()));
        }
        let selected = models.iter().position(|(_, id)| *id == summary.model);
        let (titles, ids): (Vec<_>, Vec<_>) = models.into_iter().unzip();
        let reading = !local && state.models.is_none();
        let picker = enz_combo_box("", titles, None, |_| ParentMessage::Noop)
            .aria_label(tr("shell-model"))
            .selected_index(selected)
            .on_select_index(move |index| {
                ids.get(index).map_or(ParentMessage::Noop, |model| {
                    ParentMessage::Assistant(Message::Edit(Edit::Model(model.clone())))
                })
            })
            .id("assistant-model".into())
            .enabled(self.controls_live() && !state.busy && !reading)
            .width(220)
            .into_element();
        let mut row = crate::settings_app::settings_row(tr("shell-model"))
            .icon("box")
            .control(picker);
        if reading && state.reading_models {
            row = row.subtitle(tr("shell-reading"));
        }
        let mut rows = column![self.mark_setting("ai/chat-model", row.into_element())].spacing(2);
        if let Some(Err(error)) = state.models.as_ref().filter(|_| !local) {
            rows = rows.push(
                crate::settings_app::settings_row(tr("ai-chat-models-failed"))
                    .subtitle(error.clone())
                    .subtitle_wrap(true)
                    .icon("triangle-alert")
                    .action(
                        tr("shell-try-again"),
                        ParentMessage::Assistant(Message::ListModels),
                    )
                    .id("assistant-list-models".into())
                    .into_element(),
            );
        }
        Some(rows)
    }

    fn approval_rows<'a>(&'a self, summary: &Summary, live: bool) -> Column<'a, ParentMessage> {
        let edit = |edit: Edit| ParentMessage::Assistant(Message::Edit(edit));
        column![
            self.mark_setting(
                "ai/approval",
                crate::settings_app::settings_row(tr("shell-agent-approval-default"))
                    .icon("shield-check")
                    .subtitle(tr("shell-agent-approval-default-detail"))
                    .subtitle_wrap(true)
                    .value_menu(
                        summary.approval_default.label().to_owned(),
                        self.menu.as_deref() == Some("assistant-approval-default"),
                        ParentMessage::Menu("assistant-approval-default".into(), true),
                        ParentMessage::Menu("assistant-approval-default".into(), false),
                        ApprovalMode::ALL
                            .into_iter()
                            .map(|mode| (
                                mode.label().to_owned(),
                                edit(Edit::ApprovalDefault(mode))
                            ))
                            .collect(),
                    )
                    .enabled(live)
                    .into_element()
            )
        ]
        .spacing(2)
    }

    fn command_rows(&self, live: bool) -> Column<'_, ParentMessage> {
        let state = &self.assistant;
        let palette = self.tokens().palette;
        let mut rows = column![
            self.mark_setting(
                "ai/commands",
                crate::settings_app::settings_row(tr("shell-agent-terminal"))
                    .icon("terminal")
                    .subtitle(
                        state
                            .terminal
                            .blocked()
                            .unwrap_or_else(|| tr("shell-agent-terminal-detail"))
                            .to_owned(),
                    )
                    .subtitle_wrap(true)
                    .id_prefix("assistant-terminal".to_owned())
                    .switch(state.terminal.enabled(), |on| {
                        ParentMessage::Assistant(Message::Terminal(Action::Switch(on)))
                    })
                    .enabled(
                        live && state.terminal.blocked().is_none() && !state.terminal.confirming(),
                    )
                    .into_element(),
            )
        ]
        .spacing(2);
        if state.terminal.confirming() {
            rows = rows.push(
                column![
                    row![
                        enz_icon("triangle-alert")
                            .size(16.0)
                            .tint(palette.danger)
                            .into_element(),
                        enz_text(tr("shell-agent-terminal-warning"))
                            .size_px(self.text_px(13.0))
                            .color(palette.text)
                            .wrap(true)
                            .width(iced::Length::Fill)
                            .into_element(),
                    ]
                    .spacing(8),
                    row![
                        iced::widget::space().width(iced::Length::Fill),
                        enz_button(
                            tr("shell-cancel"),
                            ParentMessage::Assistant(Message::Terminal(Action::Cancel)),
                        )
                        .aria_label(format!(
                            "{}, {}",
                            tr("shell-cancel"),
                            tr("shell-agent-terminal-warning")
                        ))
                        .id("assistant-terminal-cancel".into())
                        .kind(ButtonKind::Quiet)
                        .into_element(),
                        enz_button(
                            tr("shell-agent-terminal-confirm"),
                            ParentMessage::Assistant(Message::Terminal(
                                state.terminal.confirm_action()
                            )),
                        )
                        .id("assistant-terminal-confirm".into())
                        .kind(ButtonKind::Destructive)
                        .enabled(live && state.terminal.armed())
                        .into_element(),
                    ]
                    .spacing(8),
                ]
                .spacing(8)
                .padding([6, 10]),
            );
        }
        rows
    }

    fn folder_rows<'a>(&'a self, summary: &Summary, live: bool) -> Column<'a, ParentMessage> {
        let state = &self.assistant;
        let edit = |edit: Edit| ParentMessage::Assistant(Message::Edit(edit));
        let mut rows = column![].spacing(2);
        if summary.roots.is_empty() {
            rows = rows.push(
                crate::settings_app::settings_row(tr("shell-no-folders-yet"))
                    .subtitle(tr(
                        "shell-a-session-can-only-work-inside-a-folder-listed-here",
                    ))
                    .into_element(),
            );
        }
        for root in &summary.roots {
            rows = rows.push(
                crate::settings_app::settings_row(root.clone())
                    .icon("folder")
                    .action(tr("shell-remove"), edit(Edit::RemoveRoot(root.clone())))
                    .enabled(live)
                    .into_element(),
            );
        }
        rows = rows.push(
            iced::widget::container(
                enz_text_field("", "/home/you/Projects", &state.root, |text| {
                    ParentMessage::Assistant(Message::Root(text))
                })
                .submit_action(tr("shell-add-2"), edit(Edit::AddRoot(state.root.clone())))
                .submit_action_id("assistant-add-root".into())
                .submit_action_enabled(live)
                .into_element(),
            )
            .padding([4, 10]),
        );
        rows
    }

    fn skill_rows<'a>(&'a self, summary: &Summary, live: bool) -> Column<'a, ParentMessage> {
        let state = &self.assistant;
        let edit = |edit: Edit| ParentMessage::Assistant(Message::Edit(edit));
        let mut rows = column![].spacing(2);
        for folder in &summary.skills {
            rows = rows.push(
                crate::settings_app::settings_row(folder.clone())
                    .icon("book-open")
                    .action(tr("shell-remove"), edit(Edit::RemoveSkills(folder.clone())))
                    .enabled(live)
                    .into_element(),
            );
        }
        rows = rows.push(
            iced::widget::container(
                enz_text_field(
                    "",
                    "/home/you/.config/enzimos/skills",
                    &state.skills,
                    |text| ParentMessage::Assistant(Message::Skills(text)),
                )
                .submit_action(tr("shell-add-2"), edit(Edit::AddSkills(state.skills.clone())))
                .submit_action_id("assistant-add-skills".into())
                .submit_action_enabled(live)
                .into_element(),
            )
            .padding([4, 10]),
        );
        rows = rows.push(match &state.found {
            _ if !state.running => crate::settings_app::settings_row(tr("shell-skills"))
                .subtitle(tr("shell-start-the-assistant-to-see-and-create-its-skills"))
                .subtitle_wrap(true)
                .icon("ai.assistant")
                .into_element(),
            None => crate::settings_app::settings_row(tr("shell-skills"))
                .subtitle(tr("shell-reading"))
                .icon("ai.assistant")
                .into_element(),
            Some(Err(error)) => {
                crate::settings_app::settings_row(tr("shell-skills-are-unavailable"))
                    .subtitle(error.clone())
                    .subtitle_wrap(true)
                    .icon("triangle-alert")
                    .into_element()
            }
            Some(Ok(found)) => crate::settings_app::settings_row(match found.len() {
                0 => tr("shell-no-skills-yet").to_owned(),
                1 => "1 skill".to_owned(),
                count => tr!("shell-skills-2", "arg0" => format!("{:}", count)),
            })
            .icon("ai.assistant")
            .action(tr("shell-new-skill"), ParentMessage::Assistant(Message::OpenSkill))
            .enabled(live && !summary.writable_skills.is_empty())
            .into_element(),
        });
        for skill in state
            .found
            .as_ref()
            .and_then(|found| found.as_ref().ok())
            .into_iter()
            .flatten()
            .filter(|_| state.running)
            .take(32)
        {
            rows = rows.push(
                crate::settings_app::settings_row(skill.name.clone())
                    .subtitle(skill.description.clone())
                    .subtitle_wrap(true)
                    .into_element(),
            );
        }
        rows
    }

    fn server_rows<'a>(&'a self, summary: &Summary, live: bool) -> Column<'a, ParentMessage> {
        let edit = |edit: Edit| ParentMessage::Assistant(Message::Edit(edit));
        let mut rows = column![].spacing(2);
        rows = rows.push(
            crate::settings_app::settings_row(if summary.servers.is_empty() {
                tr("shell-no-servers")
            } else {
                tr("shell-add-a-tool-server")
            })
            .action(
                tr("shell-add"),
                ParentMessage::Assistant(Message::OpenServer),
            )
            .enabled(live && summary.servers.len() < 8)
            .into_element(),
        );
        for (name, enabled, target) in &summary.servers {
            let name_owned = name.clone();
            let control = row![
                enzui_widgets::toggle::enz_toggle(*enabled, "", move |on| {
                    ParentMessage::Assistant(Message::Edit(Edit::ServerEnabled(
                        name_owned.clone(),
                        on,
                    )))
                })
                .aria_label(enzimos_shell::tr!("shell-a11y-use", "arg0" => enzimos_shell::i18n::argument(&(name))))
                .enabled(live)
                .into_element(),
                enzui_widgets::toolbar_icon::enz_toolbar_icon(
                    "x",
                    edit(Edit::RemoveServer(name.clone()))
                )
                .id(format!("assistant-server-remove-{name}").into())
                .aria_label(enzimos_shell::tr!("shell-remove-3", "arg0" => enzimos_shell::i18n::argument(&(name))))
                .tooltip("")
                .enabled(live)
                .into_element(),
            ]
            .spacing(8)
            .align_y(iced::Alignment::Center);
            rows = rows.push(
                crate::settings_app::settings_row(name.clone())
                    .subtitle(target.clone())
                    .icon("plug")
                    .control(control)
                    .into_element(),
            );
        }
        rows
    }
}

impl SettingsApp {
    pub(super) fn assistant_dialog(&self) -> Option<Element<'_, ParentMessage>> {
        let state = &self.assistant;
        let palette = self.tokens().palette;
        let field = |message: fn(String) -> Field| {
            move |text: String| ParentMessage::Assistant(Message::Field(message(text)))
        };
        let heading = |title: &'static str, text: &'static str| -> Element<'_, ParentMessage> {
            column![
                enz_text(title)
                    .size_px(self.text_px(18.0))
                    .weight_rung(enzui_theme::WeightRung::Semibold)
                    .into_element(),
                enz_text(text)
                    .size_px(self.text_px(12.0))
                    .muted_on(palette.surface)
                    .wrap(true)
                    .into_element(),
            ]
            .spacing(4)
            .into()
        };
        let close = ParentMessage::Assistant(Message::Close);
        let (header, body, footer, close_label): (
            Element<'_, ParentMessage>,
            Element<'_, ParentMessage>,
            Element<'_, ParentMessage>,
            &str,
        ) = if let Some(draft) = &state.server {
            let mut body = column![
                enz_text_field(
                    enzimos_shell::i18n::current().text("shell-name"),
                    "docs",
                    &draft.name,
                    field(Field::Name)
                )
                .id("assistant-server-name".into())
                .into_element(),
                enzui_widgets::view_switcher::enz_view_switcher(
                    vec![
                        enzui_widgets::view_switcher::SwitcherPage::new(
                            "program",
                            enzimos_shell::i18n::tr("shell-program")
                        )
                        .with_icon("terminal"),
                        enzui_widgets::view_switcher::SwitcherPage::new(
                            "web",
                            tr("shell-web-address")
                        )
                        .with_icon("globe"),
                    ],
                    usize::from(draft.web),
                    |index| ParentMessage::Assistant(Message::ServerWeb(index == 1)),
                )
                .aria_label(tr("shell-server-kind"))
                .into_element(),
            ]
            .spacing(12);
            if draft.web {
                body = body
                    .push(enz_text_field(enzimos_shell::i18n::current().text("shell-address"), "https://example.org/mcp", &draft.url, field(Field::Url)).id("assistant-server-url".into()).into_element())
                    .push(
                        enzui_widgets::secure_field::enz_secure_field(&draft.authorization, |text| ParentMessage::Assistant(Message::Field(Field::Authorization(Secret(text)))), draft.reveal, ParentMessage::Assistant(Message::Reveal))
                            .label(enzimos_shell::i18n::current().text("shell-authorization-optional"))
                            .id("assistant-server-authorization".into()).into_element(),
                    )
                    .push(enz_text(tr("shell-sent-as-the-authorization-header-and-stored-only-in-your-private-configurati")).size_px(self.text_px(12.0)).muted_on(palette.surface).wrap(true).into_element());
            } else {
                body = body
                    .push(enz_text_field(enzimos_shell::i18n::current().text("shell-program"), "/usr/bin/enzui-mcp", &draft.program, field(Field::Program)).id("assistant-server-program".into()).into_element())
                    .push(enzui_widgets::text_area::enz_text_area(&draft.arguments, |action| ParentMessage::Assistant(Message::Field(Field::Arguments(action)))).label(enzimos_shell::i18n::current().text("shell-arguments-one-per-line")).rows(3).id("assistant-server-arguments").into_element())
                    .push(enz_text(tr("shell-the-program-runs-with-your-own-permissions-outside-the-command-sandbox-whene")).size_px(self.text_px(12.0)).muted_on(palette.surface).wrap(true).into_element());
            }
            if let Some(error) = &draft.error {
                body = body.push(
                    enz_text(error.clone())
                        .size_px(self.text_px(12.0))
                        .wrap(true)
                        .into_element(),
                );
            }
            let footer = row![
                iced::widget::space::horizontal(),
                enz_button(enzimos_shell::i18n::tr("shell-cancel"), close.clone())
                    .id("assistant-server-cancel".into())
                    .kind(ButtonKind::Secondary)
                    .into_element(),
                enz_button(
                    enzimos_shell::i18n::tr("shell-add-2"),
                    ParentMessage::Assistant(Message::SaveServer)
                )
                .id("assistant-server-save".into())
                .kind(ButtonKind::Primary)
                .enabled(
                    !draft.name.trim().is_empty()
                        && if draft.web {
                            !draft.url.trim().is_empty()
                        } else {
                            !draft.program.trim().is_empty()
                        }
                )
                .into_element(),
            ]
            .spacing(8)
            .into();
            (
                heading(
                    tr("shell-add-a-tool-server"),
                    tr("shell-changes-reach-the-service-when-it-starts-again"),
                ),
                body.into(),
                footer,
                tr("shell-close-add-a-tool-server"),
            )
        } else if let Some(draft) = &state.skill {
            let folders = self
                .assistant
                .config
                .as_ref()
                .and_then(|config| config.as_ref().ok())
                .and_then(Option::as_ref)
                .map(|config| agent_harness::summary(config).writable_skills)
                .unwrap_or_default();
            let mut body = column![
                enz_text_field(
                    enzimos_shell::i18n::current().text("shell-name"),
                    "release-notes",
                    &draft.name,
                    field(Field::SkillName)
                )
                .id("assistant-skill-name".into())
                .into_element(),
                enz_text_field(
                    enzimos_shell::i18n::current().text("shell-description"),
                    enzimos_shell::i18n::current().text("shell-when-to-use-it-in-one-line"),
                    &draft.description,
                    field(Field::Description)
                )
                .id("assistant-skill-description".into())
                .into_element(),
                enzui_widgets::text_area::enz_text_area(&draft.instructions, |action| {
                    ParentMessage::Assistant(Message::Field(Field::Instructions(action)))
                })
                .label(enzimos_shell::i18n::current().text("shell-instructions"))
                .rows(8)
                .id("assistant-skill-instructions")
                .into_element(),
            ]
            .spacing(12);
            if folders.len() > 1 {
                let choices = folders
                    .iter()
                    .map(|folder| {
                        (
                            folder.clone(),
                            ParentMessage::Assistant(Message::Field(Field::SkillFolder(
                                folder.clone(),
                            ))),
                        )
                    })
                    .collect();
                body = body.push(
                    crate::settings_app::settings_row(tr("shell-save-in"))
                        .value_menu(
                            draft.folder.clone(),
                            self.menu.as_deref() == Some("assistant-skill-folder"),
                            ParentMessage::Menu("assistant-skill-folder".into(), true),
                            ParentMessage::Menu("assistant-skill-folder".into(), false),
                            choices,
                        )
                        .enabled(!draft.busy)
                        .into_element(),
                );
            } else {
                body = body.push(
                    enz_text(tr!("shell-saved-in", "arg0" => draft.folder.clone()))
                        .size_px(self.text_px(12.0))
                        .muted_on(palette.surface)
                        .wrap(true)
                        .into_element(),
                );
            }
            if let Some(error) = &draft.error {
                body = body.push(
                    enz_text(error.clone())
                        .size_px(self.text_px(12.0))
                        .wrap(true)
                        .into_element(),
                );
            }
            let footer = row![
                iced::widget::space::horizontal(),
                enz_button(enzimos_shell::i18n::tr("shell-cancel"), close.clone())
                    .id("assistant-skill-cancel".into())
                    .kind(ButtonKind::Secondary)
                    .enabled(!draft.busy)
                    .into_element(),
                enz_button(
                    if draft.busy {
                        enzimos_shell::i18n::tr("shell-creating")
                    } else {
                        enzimos_shell::i18n::tr("shell-create")
                    },
                    ParentMessage::Assistant(Message::CreateSkill)
                )
                .id("assistant-skill-create".into())
                .kind(ButtonKind::Primary)
                .enabled(!draft.busy && !draft.name.trim().is_empty())
                .into_element(),
            ]
            .spacing(8)
            .into();
            (
                heading(
                    tr("shell-new-skill-2"),
                    tr(
                        "shell-a-skill-adds-these-instructions-to-a-message-when-you-choose-it-it-never-run",
                    ),
                ),
                body.into(),
                footer,
                tr("shell-close-new-skill"),
            )
        } else {
            return None;
        };
        let scroll = enzui_widgets::scroll_view::enz_scroll_view(Element::from(
            iced::widget::container(body).padding(iced::Padding {
                right: 12.0,
                ..Default::default()
            }),
        ))
        .id("assistant-dialog-body".into())
        .scrollbar_tokens(self.tokens().scrollbar)
        .into_element();
        let content = enzui_widgets::capped_dialog_body::enz_capped_dialog_body(
            vec![header],
            scroll,
            vec![footer],
            16.0,
            600.0,
        )
        .into_element();
        Some(
            enzui_widgets::modal_surface::enz_modal_surface(content)
                .width(480.0)
                .padding(20.0)
                .on_dismiss(move || close.clone())
                .close_label(close_label)
                .into_element(),
        )
    }
}
