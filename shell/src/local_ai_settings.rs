use super::{Message as ParentMessage, SettingsApp, model_downloads};
use enzimos_shell::ai_services::ServiceId;
use enzimos_shell::i18n::tr;
use enzimos_shell::local_ai::{
    self, Change, ChatGpt, Failure, Gateway, Inference, ModelOffer, Online, PRESETS, ProviderEdit,
    Service,
};
use enzimos_shell::{tr, writing_tools};
use enzui_widgets::button::{ButtonKind, enz_button};
use enzui_widgets::combo_box::enz_combo_box;
use enzui_widgets::text_field::enz_text_field_owned;
use iced::{Element, Task, futures::SinkExt as _, widget::column};
use std::sync::Arc;
use tokio::sync::Notify;

#[path = "ai_control.rs"]
pub(super) mod control;
#[path = "ai_page.rs"]
mod page;

#[derive(Default)]
pub(super) struct State {
    inference: Option<Result<Inference, Failure>>,
    components: Option<enzimos_shell::ai_components::Status>,
    component_job: Option<(String, bool)>,
    component_plan: Option<enzimos_shell::system_settings::enzimos::Planned>,
    components_stale: bool,
    component_error: Option<String>,
    component_details: bool,
    control: Option<control::Snapshot>,
    channel: control::Channel,
    native_drop: Option<enzui_widgets::file_drop::FileDrop>,
    gateway: Option<Result<Gateway, Failure>>,
    reading: bool,
    read_serial: u64,
    sign_in: SignIn,
    busy: Option<Service>,
    notice: Option<(Service, String)>,
    chatgpt: Option<ChatGpt>,
    copy_serial: u64,
    link_copied: bool,
    offers: Vec<ModelOffer>,
    downloads: Vec<model_downloads::Reading>,
    /// Suggested models still missing; read while on-device AI is on.
    recommended: enzimos_shell::ai_recommended::Plan,
    hardware: enzimos_shell::ai_services::Hardware,
    extensions: super::local_ai_extensions::State,
    agents: super::agent_account_settings::State,
    translate: super::local_ai_translate::State,
    /// The model and runtime being measured.
    benchmark: Option<(String, String, Arc<Notify>, iced::task::Handle)>,
    control_download: Option<(String, Option<u8>)>,
    benchmark_serial: u64,
    benchmarks: std::collections::BTreeMap<
        enzimos_shell::ai_services::BenchmarkKey,
        Result<local_ai::Benchmark, String>,
    >,
    enabled: bool,
    streaming_enabled: bool,
    writing: writing_tools::Preferences,
    writing_error: Option<String>,
    /// The provider being added: preset (past the presets: another), name, address, key.
    preset: usize,
    name: String,
    url: String,
    key: String,
}

#[derive(Default, PartialEq, Eq)]
enum SignIn {
    #[default]
    Idle,
    Starting,
    Waiting,
}

/// What one read of the services found.
type Readings = (
    Result<Inference, Failure>,
    Result<Gateway, Failure>,
    Option<ChatGpt>,
    Vec<ModelOffer>,
    Vec<model_downloads::Reading>,
    bool,
    bool,
    writing_tools::Preferences,
    enzimos_shell::ai_services::Hardware,
    Option<control::Snapshot>,
    Option<enzimos_shell::ai_components::Status>,
    enzimos_shell::ai_recommended::Plan,
);

#[derive(Clone, Debug)]
pub(super) enum Message {
    Read(u64, Box<Readings>),
    Preset(usize),
    Name(String),
    Url(String),
    Key(String),
    /// Add the provider in the form, or remove one by name.
    Edit(ProviderEdit),
    Edited(Result<(), String>),
    SignIn,
    SignOut,
    AccountChanged(Result<(), String>),
    CopyLink,
    LinkCopied(u64, bool),
    ClearCopied(u64),
    Set(Change),
    Control(ControlChange),
    ControlDone(Result<(), String>),
    /// Make an always-allowed app ask again.
    RevokeApp(String),
    /// Start the updated Settings in place of this one.
    RestartSettings,
    ControlProgress(u8),
    Applied(Service, Result<String, Failure>),
    /// `enzimos-inference-models add`'s answer for a chosen file.
    ModelAdded(Result<String, String>),
    Dropped(enzui_widgets::file_drop::FileDrop),
    /// Switch Voice Typing to a batch speech model (turns off streaming).
    SelectVoiceModel(String),
    StreamingSpeech(bool),
    StreamingSpeechSet(Result<(), String>),
    Fetch(String),
    /// Fetch every missing suggested model in one job.
    FetchRecommended,
    CancelDownload(String),
    RemoveModel(String),
    Queued(Result<(), String>),
    RefreshStatus,
    ComponentChange(String, bool),
    ComponentPlanned(Result<enzimos_shell::system_settings::enzimos::Planned, String>),
    ComponentConfirm,
    ComponentCancel,
    ComponentDetails(bool),
    RunCalibration,
    CalibrationRequested(Result<(), String>),
    ComponentChanged(Result<(), String>),
    RefreshCatalog,
    Benchmark(ServiceId, String, String),
    BenchmarkFinished(u64, String, String, Result<local_ai::Benchmark, String>),
    CancelBenchmark,
    Extensions(super::local_ai_extensions::Message),
    Agents(super::agent_account_settings::Message),
    Translate(super::local_ai_translate::Message),
    SetEnabled(bool),
    WritingEnabled(bool),
    WritingModel(Option<String>),
    Enabled(Result<(), String>),
    /// The model tool's answer to a choice or a download.
    ToolDone(Result<String, String>),
}

#[derive(Clone, Debug)]
pub(super) enum ControlChange {
    Runtime(ServiceId, String),
    Select(ServiceId, String),
    Install(String),
    Remove(String),
    Memory(&'static str, u32),
}

fn models_tool(args: &[&std::ffi::OsStr]) -> Result<String, String> {
    let output = std::process::Command::new(local_ai::MODELS_TOOL)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|_| tr("shell-the-model-tool-is-not-installed").to_owned())?;
    let text = |bytes: &[u8]| {
        let text = String::from_utf8_lossy(bytes);
        text.lines()
            .last()
            .unwrap_or_default()
            .trim()
            .trim_start_matches("enzimos-inference-models: ")
            .to_owned()
    };
    if output.status.success() {
        Ok(text(&output.stdout))
    } else {
        Err(text(&output.stderr))
    }
}

fn tool_task(
    args: Vec<std::ffi::OsString>,
    done: fn(Result<String, String>) -> Message,
) -> Task<ParentMessage> {
    Task::perform(
        async move {
            tokio::task::spawn_blocking(move || {
                models_tool(
                    &args
                        .iter()
                        .map(std::ffi::OsString::as_os_str)
                        .collect::<Vec<_>>(),
                )
            })
            .await
            .unwrap_or_else(|_| Err(tr("shell-the-model-tool-is-not-installed").to_owned()))
        },
        move |result| send(done(result)),
    )
}

fn send(message: Message) -> ParentMessage {
    ParentMessage::LocalAi(message)
}

fn read(serial: u64, channel: control::Channel) -> Task<ParentMessage> {
    Task::perform(
        async move {
            let control = channel.snapshot();
            let legacy = tokio::task::spawn_blocking(|| {
                let gateway = local_ai::read_gateway();
                let chatgpt = gateway
                    .as_ref()
                    .is_ok_and(|g| g.providers.iter().any(|p| p.kind == "chatgpt-login"))
                    .then(|| local_ai::chatgpt().ok())
                    .flatten();
                let catalog = local_ai::read_model_catalog();
                let downloads = catalog
                    .iter()
                    .map(|offer| offer.id.as_str())
                    .chain([enzimos_shell::ai_recommended::BATCH])
                    .filter_map(model_downloads::reading)
                    .collect();
                let enabled = local_ai::enabled();
                let recommended = if enabled && !catalog.is_empty() {
                    enzimos_shell::ai_recommended::read_with(&catalog)
                } else {
                    enzimos_shell::ai_recommended::Plan::default()
                };
                (
                    local_ai::read_inference(),
                    gateway,
                    chatgpt,
                    catalog,
                    downloads,
                    enabled,
                    local_ai::streaming_speech_enabled(),
                    writing_tools::Preferences::load(),
                    enzimos_shell::ai_services::read_hardware(),
                    recommended,
                )
            });
            let components = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                enzimos_shell::ai_components::read(),
            );
            let (legacy, control, components) = tokio::join!(legacy, control, components);
            let (
                inference,
                gateway,
                chatgpt,
                offers,
                downloads,
                enabled,
                streaming,
                writing,
                hardware,
                recommended,
            ) = legacy.unwrap_or_else(|_| {
                (
                    Err(Failure::Unavailable),
                    Err(Failure::Unavailable),
                    None,
                    Vec::new(),
                    Vec::new(),
                    false,
                    false,
                    Default::default(),
                    Default::default(),
                    Default::default(),
                )
            });
            (
                inference,
                gateway,
                chatgpt,
                offers,
                downloads,
                enabled,
                streaming,
                writing,
                hardware,
                control,
                components.ok().flatten(),
                recommended,
            )
        },
        move |readings| send(Message::Read(serial, Box::new(readings))),
    )
}

// Choices around a current value: the presets, plus the current one when it
// is not among them.
fn presets(current: u32, values: &[u32]) -> Vec<u32> {
    let mut all = values.to_vec();
    if !all.contains(&current) {
        all.push(current);
        all.sort_unstable();
    }
    all
}

/// Start the browser only. The AI page refreshes account status while it is open.
fn sign_in(add: bool) -> Result<(), String> {
    let failed = |failure: Failure| failure.message(Service::Gateway);
    if add {
        local_ai::change_providers(&ProviderEdit::AddChatGpt)?;
    }
    // A restarted gateway takes a moment to listen again.
    let mut url = Err(Failure::Unavailable);
    for _ in 0..50 {
        url = local_ai::chatgpt_sign_in();
        if url != Err(Failure::Unavailable) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let url = url.map_err(failed)?;
    open_page(&url)
}

pub(super) fn open_page(url: &str) -> Result<(), String> {
    std::process::Command::new("/usr/bin/xdg-open")
        .arg(url)
        .current_dir("/")
        .stdin(std::process::Stdio::null())
        .spawn()
        .map_err(|_| tr("shell-the-browser-could-not-be-opened").to_owned())?;
    Ok(())
}

fn blocking(
    work: impl FnOnce() -> Result<(), String> + Send + 'static,
    done: fn(Result<(), String>) -> Message,
) -> Task<ParentMessage> {
    Task::perform(
        async move {
            tokio::task::spawn_blocking(work)
                .await
                .unwrap_or_else(|_| Err(tr("shell-it-gave-no-reason").into()))
        },
        move |result| send(done(result)),
    )
}

fn seconds(n: u32) -> String {
    match n {
        n if n < 60 => tr!("shell-after-seconds", "arg0" => format!("{:}", n)),
        60 => enzimos_shell::i18n::tr("shell-after-1-minute").into(),
        n if n < 3600 => tr!("shell-after-minutes", "arg0" => format!("{:}", n / 60)),
        _ => enzimos_shell::i18n::tr("shell-after-1-hour").into(),
    }
}

impl State {
    fn read(&mut self) -> Task<ParentMessage> {
        self.read_serial += 1;
        self.reading = true;
        read(self.read_serial, self.channel.clone())
    }

    pub(super) fn close_channel(&self) {
        self.channel.close();
    }

    fn update_account(&mut self, account: Option<ChatGpt>) -> bool {
        if self.sign_in == SignIn::Starting {
            return false;
        }
        let mut changed = self.chatgpt != account;
        if changed {
            self.copy_serial += 1;
            self.link_copied = false;
        }
        if let Some(status) = &account {
            if status.waiting {
                self.sign_in = SignIn::Waiting;
            } else if self.sign_in == SignIn::Waiting {
                self.sign_in = SignIn::Idle;
                if let Some(error) = &status.error {
                    self.notice = Some((Service::Gateway, error.clone()));
                    changed = true;
                }
            }
        }
        self.chatgpt = account;
        changed
    }

    fn update_components(&mut self, fresh: Option<enzimos_shell::ai_components::Status>) -> bool {
        let stale = fresh.is_none();
        let changed = self.components_stale != stale
            || fresh
                .as_ref()
                .is_some_and(|status| self.components.as_ref() != Some(status));
        self.components_stale = stale;
        if let Some(status) = fresh {
            self.components = Some(status);
        }
        changed
    }

    fn inference(&self) -> Option<&Inference> {
        self.inference.as_ref()?.as_ref().ok()
    }

    pub(super) fn provider_selectable(&self, id: &str) -> bool {
        id == "local"
            || self.agents.added().any(|added| added == id)
            || self
                .gateway
                .as_ref()
                .and_then(|gateway| gateway.as_ref().ok())
                .is_some_and(|gateway| {
                    gateway
                        .providers
                        .iter()
                        .any(|provider| provider.id == id && provider.selectable)
                })
    }

    fn model_busy(&self) -> bool {
        self.busy.is_some()
            || self.benchmark.is_some()
            || self.downloads.iter().any(model_downloads::Reading::pending)
    }
}

impl SettingsApp {
    pub(super) fn local_text_model_ids(&self) -> Vec<String> {
        self.local_ai
            .inference()
            .map_or_else(Vec::new, |inference| inference.models.clone())
    }

    pub(super) fn selectable_providers(&self) -> Vec<String> {
        let mut ids = vec!["local".to_owned()];
        if let Some(Ok(gateway)) = &self.local_ai.gateway {
            ids.extend(
                gateway
                    .providers
                    .iter()
                    .filter(|provider| provider.id != "local" && provider.selectable)
                    .map(|provider| provider.id.clone()),
            );
        }
        ids.extend(self.local_ai.agents.added().map(str::to_owned));
        ids
    }

    pub(super) fn agent_accounts(&self) -> &super::agent_account_settings::State {
        &self.local_ai.agents
    }

    pub(super) fn provider_title<'a>(&self, id: &'a str) -> &'a str {
        match id {
            "local" => tr("shell-on-this-computer"),
            "chatgpt" | "chatgpt-login" => tr("shell-chatgpt"),
            _ => enzimos_shell::agent_accounts::name(id).unwrap_or(id),
        }
    }

    /// Adds the model file the user chose to this account's registry.
    pub(super) fn local_ai_add_model(&mut self, path: std::path::PathBuf) -> Task<ParentMessage> {
        if self.local_ai.model_busy() || !self.controls_live() {
            return Task::none();
        }
        self.local_ai.busy = Some(Service::Inference);
        self.local_ai.notice = Some((Service::Inference, tr("shell-adding-the-model").to_owned()));
        let use_control = self.local_ai.control.is_some();
        Task::perform(
            async move {
                if use_control {
                    let client = control::Client::connect()
                        .await
                        .map_err(control::error_message)?;
                    match client.add_model(ServiceId::Chat, &path).await {
                        Ok(id) => return Ok(id),
                        Err(error) if control::unsupported(&error) => {}
                        Err(error) => return Err(control::error_message(error)),
                    }
                }
                tokio::task::spawn_blocking(move || {
                    models_tool(&[std::ffi::OsStr::new("add"), path.as_os_str()])
                })
                .await
                .map_err(|_| tr("shell-the-model-tool-is-not-installed").to_owned())?
            },
            |result| send(Message::ModelAdded(result)),
        )
    }

    // Adding a model needs the on-device AI service's model tool: offered
    // while the service answers, or where its tool is installed.
    pub(super) fn model_import_offered(&self) -> bool {
        if self.local_ai.control.as_ref().is_some_and(|snapshot| {
            snapshot
                .services
                .iter()
                .any(|service| service.id == ServiceId::Chat && service.importable)
        }) {
            return true;
        }
        match &self.local_ai.inference {
            Some(Ok(_)) => true,
            Some(Err(_)) => std::path::Path::new(local_ai::MODELS_TOOL).is_file(),
            None => false,
        }
    }

    pub(super) fn local_ai_route_shown(&self, route: &str) -> bool {
        let inference = self
            .local_ai
            .inference
            .as_ref()
            .and_then(|state| state.as_ref().ok());
        let runtime = self.local_ai.enabled && inference.is_some();
        let control_runtime = self.local_ai.enabled && self.local_ai.control.is_some();
        match route {
            "ai/local-ai-enable" | "ai/add-model" => self.model_import_offered(),
            "ai/default-text-model" => {
                self.local_ai.enabled && inference.is_some_and(|state| !state.models.is_empty())
            }
            "ai/streaming-speech" => local_ai::streaming_speech_installed(),
            "ai/add-provider" | "ai/chatgpt" | "ai/default-provider" => {
                self.local_ai.gateway.as_ref().is_some_and(Result::is_ok)
            }
            "ai/memory-limit" | "ai/idle-unload" => runtime || control_runtime,
            "ai/gpu" => runtime,
            "ai/threads" | "ai/context" | "ai/speech-model" => runtime,
            _ => true,
        }
    }

    pub(super) fn read_local_ai_for_search(&mut self) -> Task<ParentMessage> {
        if self.local_ai.inference.is_some() || self.local_ai.reading {
            return Task::none();
        }
        if enzimos_shell::settings_catalog::search(&self.filter)
            .iter()
            .any(|entry| !self.local_ai_route_shown(entry.route))
        {
            self.local_ai_read()
        } else {
            Task::none()
        }
    }

    pub(super) fn local_ai_ready(&self) -> bool {
        self.local_ai.inference.is_some()
    }

    pub(super) fn local_ai_read(&mut self) -> Task<ParentMessage> {
        if self.local_ai.reading || self.local_ai_ready() {
            return Task::none();
        }
        self.local_ai.read()
    }

    pub(super) fn local_ai_message(&mut self, message: Message) -> Task<ParentMessage> {
        let live = self.controls_live();
        let import_offered = self.model_import_offered() && self.page == super::Page::Ai;
        let state = &mut self.local_ai;
        match message {
            Message::Extensions(message) => return state.extensions.update(message, live),
            Message::Agents(message) => return state.agents.update(message, live),
            Message::Translate(message) => return state.translate.update(message),
            Message::Read(serial, readings) => {
                if serial != state.read_serial {
                    return Task::none();
                }
                let (
                    inference,
                    gateway,
                    chatgpt,
                    offers,
                    downloads,
                    enabled,
                    streaming_enabled,
                    writing,
                    hardware,
                    control,
                    components,
                    recommended,
                ) = *readings;
                let components_changed = state.update_components(components);
                let account_changed = state.update_account(chatgpt);
                state.reading = false;
                if !components_changed
                    && state.inference.as_ref() == Some(&inference)
                    && state.gateway.as_ref() == Some(&gateway)
                    && !account_changed
                    && state.offers == offers
                    && state.downloads == downloads
                    && state.enabled == enabled
                    && state.streaming_enabled == streaming_enabled
                    && state.writing == writing
                    && state.hardware == hardware
                    && state.control == control
                    && state.recommended == recommended
                {
                    return iced::window::invalidate(iced::window::Invalidation::none());
                }
                state.writing = writing;
                state.hardware = hardware;
                state.control = control;
                state.downloads = downloads;
                state.recommended = recommended;
                state.enabled = enabled;
                state.streaming_enabled = streaming_enabled;
                state.offers = offers;
                state.inference = Some(inference);
                state.gateway = Some(gateway);
                return super::local_ai_translate::refresh();
            }
            Message::WritingEnabled(_) | Message::WritingModel(_) => {
                if !live {
                    return Task::none();
                }
                let mut preferences = writing_tools::Preferences::load();
                match message {
                    Message::WritingEnabled(enabled) => preferences.enabled = enabled,
                    Message::WritingModel(model) => preferences.model = model,
                    _ => return Task::none(),
                }
                state.writing_error = preferences.save().err();
                if state.writing_error.is_none() {
                    state.writing = preferences;
                }
            }
            Message::RefreshCatalog => {
                if !live || state.model_busy() {
                    return Task::none();
                }
                state.busy = Some(Service::Inference);
                return blocking(local_ai::refresh_model_catalog, Message::Queued);
            }
            Message::ComponentChange(package, install) => {
                if !live || state.components_stale || state.component_job.is_some() {
                    return Task::none();
                }
                state.component_error = None;
                state.component_details = false;
                state.component_job = Some((package.clone(), install));
                return Task::perform(
                    enzimos_shell::ai_components::plan(package, install),
                    |result| send(Message::ComponentPlanned(result)),
                );
            }
            Message::ComponentPlanned(result) => match result {
                Ok(plan) => state.component_plan = Some(plan),
                Err(error) => {
                    state.component_job = None;
                    state.component_error = Some(error);
                }
            },
            Message::ComponentConfirm => {
                if !live || state.components_stale {
                    return Task::none();
                }
                if let Some((_, install)) = state.component_job
                    && let Some(plan) = state.component_plan.take()
                {
                    return Task::perform(
                        enzimos_shell::ai_components::change(plan, install),
                        |result| send(Message::ComponentChanged(result)),
                    );
                }
            }
            Message::ComponentDetails(open) => state.component_details = open,
            Message::ComponentCancel => {
                state.component_plan = None;
                state.component_job = None;
            }
            Message::ComponentChanged(result) => {
                state.component_job = None;
                state.component_error = result.err();
                if !state.reading {
                    return state.read();
                }
            }
            Message::RefreshStatus => {
                let task = if live && !state.reading && state.busy.is_none() {
                    state.read()
                } else {
                    Task::none()
                };
                return Task::batch([
                    task,
                    state
                        .agents
                        .update(super::agent_account_settings::Message::Refresh, live),
                    iced::window::invalidate(iced::window::Invalidation::none()),
                ]);
            }
            Message::Benchmark(service, model, runtime) => {
                if !live || !state.enabled || state.model_busy() {
                    return Task::none();
                }
                let bus = state.control.as_ref().map(|snapshot| {
                    if service == ServiceId::Writing && snapshot.independent_writing {
                        "writing"
                    } else {
                        service.bus_id()
                    }
                });
                let legacy = state.inference().is_some_and(|inference| {
                    (service == ServiceId::Chat
                        && inference.models.contains(&model)
                        && (runtime == "auto" || runtime == state.benchmark_runtime()))
                        || (service == ServiceId::Transcription
                            && inference.speech_models.contains(&model))
                });
                if bus.is_none() && !legacy {
                    return Task::none();
                }
                state.benchmarks.remove(&(model.clone(), runtime.clone()));
                let id = model.clone();
                let benchmark_on = runtime.clone();
                let cancel = Arc::new(Notify::new());
                let cancel_requested = Arc::clone(&cancel);
                let (benchmark_id, benchmark_runtime) = (model.clone(), runtime.clone());
                state.benchmark_serial = state.benchmark_serial.wrapping_add(1);
                let serial = state.benchmark_serial;
                let (task, handle) = Task::perform(
                    async move {
                        if let Some(bus) = bus {
                            let client = control::Client::connect()
                                .await
                                .map_err(control::error_message)?;
                            match client
                                .benchmark(
                                    bus,
                                    &benchmark_runtime,
                                    &benchmark_id,
                                    &cancel_requested,
                                )
                                .await
                            {
                                Ok(result) => {
                                    return Ok(local_ai::Benchmark::Control {
                                        runtime: result["runtime"]
                                            .as_str()
                                            .unwrap_or(&benchmark_runtime)
                                            .into(),
                                        first_ms: result["first_result_ms"]
                                            .as_f64()
                                            .unwrap_or_default(),
                                        throughput: result["throughput"]
                                            .as_f64()
                                            .unwrap_or_default(),
                                        unit: result["unit"].as_str().unwrap_or_default().into(),
                                        memory_mib: result["peak_memory_mib"]
                                            .as_f64()
                                            .unwrap_or_default(),
                                    });
                                }
                                Err(error) if legacy && control::unsupported(&error) => {}
                                Err(error) if control::cancelled(&error) => {
                                    return Err(tr("shell-cancel").into());
                                }
                                Err(error) => return Err(control::error_message(error)),
                            }
                        }
                        tokio::select! {
                            result = local_ai::benchmark(benchmark_id) => result,
                            () = cancel_requested.notified() => Err(tr("shell-cancel").to_owned()),
                        }
                    },
                    move |result| send(Message::BenchmarkFinished(serial, model, runtime, result)),
                )
                .abortable();
                state.benchmark = Some((id, benchmark_on, cancel, handle.abort_on_drop()));
                return task;
            }
            Message::BenchmarkFinished(serial, id, runtime, result) => {
                if state.benchmark_serial == serial && state.benchmark.is_some() {
                    state.benchmark = None;
                    if !result
                        .as_ref()
                        .is_err_and(|error| error == tr("shell-cancel"))
                    {
                        let runtime = match &result {
                            Ok(local_ai::Benchmark::Control { runtime, .. }) => runtime.clone(),
                            _ => runtime,
                        };
                        state.benchmarks.insert((id, runtime), result);
                    }
                }
            }
            Message::CancelBenchmark => {
                if let Some((_, _, cancel, _)) = &state.benchmark {
                    cancel.notify_one();
                }
            }
            Message::SetEnabled(enabled) => {
                if state.model_busy() || !live {
                    return Task::none();
                }
                state.busy = Some(Service::Inference);
                state.notice = None;
                return blocking(move || local_ai::set_enabled(enabled), Message::Enabled);
            }
            Message::Enabled(result) => {
                state.busy = None;
                state.notice = result.err().map(|error| (Service::Inference, error));
                return state.read();
            }
            Message::Preset(index) => {
                state.preset = index;
                let (name, url) = PRESETS.get(index).copied().unwrap_or(("", "https://"));
                name.clone_into(&mut state.name);
                url.clone_into(&mut state.url);
            }
            Message::Name(text) => state.name = text,
            Message::Url(text) => state.url = text,
            Message::Key(text) => state.key = text,
            Message::Edit(edit) => {
                if state.busy.is_some() || !live {
                    return Task::none();
                }
                state.busy = Some(Service::Gateway);
                state.notice = None;
                return blocking(move || local_ai::change_providers(&edit), Message::Edited);
            }
            Message::Edited(result) => {
                state.busy = None;
                match result {
                    Ok(()) => {
                        state.name.clear();
                        state.url.clear();
                        state.key.clear();
                    }
                    Err(error) => state.notice = Some((Service::Gateway, error)),
                }
                return Task::perform(
                    async { tokio::time::sleep(std::time::Duration::from_millis(600)).await },
                    |()| ParentMessage::Noop,
                )
                .chain(state.read());
            }
            Message::SignIn => {
                if state.busy.is_some() || !live {
                    return Task::none();
                }
                let add = !state
                    .gateway
                    .as_ref()
                    .and_then(|g| g.as_ref().ok())
                    .is_some_and(|g| g.providers.iter().any(|p| p.kind == "chatgpt-login"));
                state.busy = Some(Service::Gateway);
                state.notice = None;
                state.sign_in = SignIn::Starting;
                state.read_serial += 1;
                state.reading = false;
                if let Some(account) = &mut state.chatgpt {
                    account.authorize_url = None;
                }
                state.copy_serial += 1;
                state.link_copied = false;
                return blocking(move || sign_in(add), Message::AccountChanged);
            }
            Message::CopyLink => {
                if !live || state.busy.is_some() {
                    return Task::none();
                }
                let Some(url) = state
                    .chatgpt
                    .as_ref()
                    .filter(|c| c.waiting)
                    .and_then(|c| c.authorize_url.clone())
                else {
                    return Task::none();
                };
                state.copy_serial += 1;
                let serial = state.copy_serial;
                return iced::clipboard::write(url)
                    .map(move |result| send(Message::LinkCopied(serial, result.is_ok())));
            }
            Message::LinkCopied(serial, success) => {
                if serial != state.copy_serial {
                    return Task::none();
                }
                state.link_copied = success;
                if !success {
                    state.notice = Some((
                        Service::Gateway,
                        tr("shell-clipboard-copy-could-not-be-confirmed-try-again").into(),
                    ));
                    return Task::none();
                }
                state.notice = None;
                return Task::perform(
                    async { tokio::time::sleep(std::time::Duration::from_secs(2)).await },
                    move |()| send(Message::ClearCopied(serial)),
                );
            }
            Message::ClearCopied(serial) => {
                if serial == state.copy_serial {
                    state.link_copied = false;
                }
            }
            Message::SignOut => {
                if state.busy.is_some() || !live {
                    return Task::none();
                }
                state.busy = Some(Service::Gateway);
                state.notice = None;
                return blocking(
                    || local_ai::chatgpt_sign_out().map_err(|f| f.message(Service::Gateway)),
                    Message::AccountChanged,
                );
            }
            Message::AccountChanged(result) => {
                state.busy = None;
                state.sign_in = if state.sign_in == SignIn::Starting && result.is_ok() {
                    SignIn::Waiting
                } else {
                    SignIn::Idle
                };
                state.notice = result.err().map(|error| (Service::Gateway, error));
                return state.read();
            }
            Message::Control(change) => {
                if !live || !state.enabled || state.model_busy() {
                    return Task::none();
                }
                let Some(snapshot) = &state.control else {
                    return Task::none();
                };
                let revision = snapshot.memory.revision.clone();
                let independent_writing = snapshot.independent_writing;
                let bus_id = move |service: ServiceId| {
                    if service == ServiceId::Writing && independent_writing {
                        "writing"
                    } else {
                        service.bus_id()
                    }
                };
                state.busy = Some(Service::Inference);
                state.notice = None;
                if let ControlChange::Install(model) = change {
                    state.control_download = Some((model.clone(), None));
                    return Task::run(
                        iced::stream::channel::<ParentMessage>(16, async move |mut messages| {
                            let result = async {
                            let client = control::Client::connect().await?;
                            let (updates, mut progress) = tokio::sync::watch::channel(None);
                            let job = client.install(&model, false, &updates);
                            tokio::pin!(job);
                            loop {
                                tokio::select! {
                                    result = &mut job => return result,
                                    Ok(()) = progress.changed() => {
                                        let percent = *progress.borrow_and_update();
                                        if let Some(percent) = percent {
                                            let _ = messages.send(send(Message::ControlProgress(percent))).await;
                                        }
                                    }
                                }
                            }
                        }.await.map_err(control::error_message);
                            let _ = messages.send(send(Message::ControlDone(result))).await;
                        }),
                        |message| message,
                    );
                }
                let fallback = state
                    .inference()
                    .map(|inference| (inference.revision.clone(), inference.persistent));
                return Task::perform(
                    async move {
                        let result = async {
                            let client = control::Client::connect().await?;
                            match &change {
                                ControlChange::Runtime(service, runtime) => {
                                    client.set_runtime(bus_id(*service), runtime).await
                                }
                                ControlChange::Select(service, model) => {
                                    client.select(bus_id(*service), model).await
                                }
                                ControlChange::Install(_) => unreachable!(),
                                ControlChange::Remove(model) => client.remove(model).await,
                                ControlChange::Memory(key, value) => {
                                    client.set_memory(key, *value, &revision).await
                                }
                            }
                        }
                        .await;
                        if result.as_ref().is_err_and(control::unsupported)
                            && let Some((revision, persistent)) = fallback
                        {
                            let fallback = match change {
                                ControlChange::Runtime(
                                    ServiceId::Chat | ServiceId::Writing,
                                    runtime,
                                ) if !independent_writing => Some(Change::Backend(runtime)),
                                ControlChange::Select(ServiceId::Chat, model) => {
                                    Some(Change::DefaultModel(model))
                                }
                                _ => None,
                            };
                            if let Some(change) = fallback {
                                return tokio::task::spawn_blocking(move || {
                                    local_ai::apply(&change, &revision, persistent)
                                })
                                .await
                                .unwrap_or(Err(Failure::ReplyLost))
                                .map(|_| ())
                                .map_err(|error| error.message(Service::Inference));
                            }
                        }
                        result.map_err(control::error_message)
                    },
                    |result| send(Message::ControlDone(result)),
                );
            }
            Message::ControlProgress(percent) => {
                if let Some((_, progress)) = &mut state.control_download {
                    *progress = Some(percent);
                }
            }
            Message::RestartSettings => {
                let error = enzimos_shell::system_settings::live_updates::restart_self();
                eprintln!("enzimos-settings: restart into the updated version failed: {error}");
            }
            Message::RevokeApp(app_id) => {
                if !live {
                    return Task::none();
                }
                state.notice = None;
                return Task::perform(
                    async move {
                        let client = control::Client::connect().await?;
                        client.revoke(&app_id).await
                    },
                    |result| send(Message::ControlDone(result.map_err(control::error_message))),
                );
            }
            Message::ControlDone(result) => {
                state.control_download = None;
                state.busy = None;
                state.notice = result.err().map(|message| (Service::Inference, message));
                return state.read();
            }
            Message::RunCalibration => {
                if state.model_busy() || !live || !state.enabled {
                    return Task::none();
                }
                state.notice = None;
                return blocking(
                    || local_ai::request_calibration().map_err(|e| e.message(Service::Inference)),
                    Message::CalibrationRequested,
                );
            }
            Message::CalibrationRequested(result) => {
                if let Err(error) = result {
                    state.notice = Some((Service::Inference, error));
                }
                return state.read();
            }
            Message::Set(change) => {
                if state.busy.is_some() || !live {
                    return Task::none();
                }
                let service = change.service();
                if service == Service::Inference && state.model_busy() {
                    return Task::none();
                }
                let known = match service {
                    Service::Inference => state
                        .inference
                        .as_ref()
                        .and_then(|r| r.as_ref().ok())
                        .map(|i| (i.revision.clone(), i.persistent)),
                    Service::Gateway => state
                        .gateway
                        .as_ref()
                        .and_then(|r| r.as_ref().ok())
                        .map(|g| (g.revision.clone(), g.persistent)),
                };
                let Some((revision, persistent)) = known else {
                    return Task::none();
                };
                state.busy = Some(service);
                state.notice = None;
                if matches!(change, Change::DefaultModel(_)) {
                    state
                        .benchmarks
                        .retain(|_, res| !matches!(res, Err(e) if is_memory_error(e)));
                }
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            local_ai::apply(&change, &revision, persistent)
                        })
                        .await
                        .unwrap_or(Err(Failure::ReplyLost))
                    },
                    move |result| send(Message::Applied(service, result)),
                );
            }
            Message::Dropped(drop) => {
                if !live
                    || !import_offered
                    || state.model_busy()
                    || state.native_drop.is_some()
                    || drop.paths().len() != 1
                    || drop
                        .action()
                        .is_some_and(|action| action != enzui_widgets::file_drop::DragAction::Copy)
                {
                    return Task::none();
                }
                let path = drop.paths()[0].clone();
                state.native_drop = Some(drop);
                return self.local_ai_add_model(path);
            }
            Message::ModelAdded(result) => {
                if let Some(drop) = state.native_drop.take()
                    && result.is_ok()
                {
                    drop.finish();
                }
                state.busy = None;
                let text = match result {
                    Ok(added) => {
                        tr!("shell-model-added", "arg0" => added.trim_start_matches("added ").to_owned())
                    }
                    Err(error) => tr!("shell-model-not-added", "arg0" => error),
                };
                state.notice = Some((Service::Inference, text));
                return state.read();
            }
            Message::StreamingSpeech(enabled) => {
                if state.model_busy() || !live || !state.enabled {
                    return Task::none();
                }
                state.busy = Some(Service::Inference);
                return blocking(
                    move || {
                        if enabled && !local_ai::streaming_speech_ready() {
                            local_ai::download_streaming_speech()?;
                        }
                        local_ai::set_streaming_speech_enabled(enabled)
                    },
                    Message::StreamingSpeechSet,
                );
            }
            Message::StreamingSpeechSet(result) => {
                state.busy = None;
                state.notice = result.err().map(|error| (Service::Inference, error));
                return state.read();
            }
            Message::SelectVoiceModel(id) => {
                if state.model_busy() || !live {
                    return Task::none();
                }
                state.busy = Some(Service::Inference);
                return blocking(
                    move || {
                        local_ai::set_streaming_speech_enabled(false)?;
                        models_tool(&[std::ffi::OsStr::new("default"), std::ffi::OsStr::new(&id)])
                            .map(|_| ())
                    },
                    Message::StreamingSpeechSet,
                );
            }
            Message::Fetch(id) => {
                if state.model_busy() || !live {
                    return Task::none();
                }
                state.busy = Some(Service::Inference);
                state.notice = None;
                return blocking(
                    move || model_downloads::queue(&[id], false),
                    Message::Queued,
                );
            }
            Message::FetchRecommended => {
                if state.model_busy() || !live {
                    return Task::none();
                }
                state.busy = Some(Service::Inference);
                state.notice = None;
                return blocking(model_downloads::queue_recommended, Message::Queued);
            }
            Message::CancelDownload(id) => {
                if !live {
                    return Task::none();
                }
                return blocking(move || model_downloads::cancel(&id), Message::Queued);
            }
            Message::RemoveModel(id) => {
                if !live
                    || state.model_busy()
                    || !state
                        .offers
                        .iter()
                        .any(|offer| offer.id == id && offer.removable)
                {
                    return Task::none();
                }
                state.busy = Some(Service::Inference);
                return tool_task(vec!["remove".into(), id.into()], Message::ToolDone);
            }
            Message::Queued(result) => {
                state.busy = None;
                state.notice = result.err().map(|error| (Service::Inference, error));
                return state.read();
            }
            Message::ToolDone(result) => {
                state.busy = None;
                state.notice = match result {
                    Ok(message) if message.starts_with("added ") => Some((
                        Service::Inference,
                        tr!("shell-model-added", "arg0" => message.trim_start_matches("added ").to_owned()),
                    )),
                    Ok(_) => None,
                    Err(error) => Some((
                        Service::Inference,
                        tr!("shell-model-not-added", "arg0" => error),
                    )),
                };
                return state.read();
            }
            Message::Applied(service, result) => {
                state.busy = None;
                if let Err(failure) = &result {
                    state.notice = Some((service, failure.message(service)));
                }
                return state.read();
            }
        }
        Task::none()
    }

    fn local_ai_notice<'a>(&self, service: Service) -> Option<Element<'a, ParentMessage>> {
        let (from, text) = self.local_ai.notice.as_ref()?;
        (*from == service).then(|| self.caption_row_text(text.clone()))
    }

    fn caption_row_text<'a>(&self, text: String) -> Element<'a, ParentMessage> {
        iced::widget::container(
            enzui_widgets::text::enz_text(text)
                .size(enzui_widgets::text::TextSize::Footnote)
                .muted_on(self.tokens().palette.surface)
                .wrap(true)
                .into_element(),
        )
        .padding([6, 12])
        .into()
    }

    fn openai_row<'a>(&self, row: Element<'a, ParentMessage>) -> Element<'a, ParentMessage> {
        use iced::widget::svg;
        static MARK: std::sync::LazyLock<svg::Handle> = std::sync::LazyLock::new(|| {
            svg::Handle::from_memory(include_bytes!("../../assets/brand/openai-blossom.svg"))
        });
        // The official artwork includes clear space equal to half its width.
        let mark = enzui_widgets::icon::enz_icon_from_handle(MARK.clone())
            .size((crate::settings_app::settings_row_tokens().icon_size * 2.0).round())
            .tint(self.tokens().palette.text);
        iced::widget::row![mark, row]
            .align_y(iced::Alignment::Center)
            .into()
    }

    fn gateway_rows<'a>(&self, gateway: &Gateway) -> iced::widget::Column<'a, ParentMessage> {
        let live = gateway.persistent && self.local_ai.busy.is_none() && self.controls_live();
        let selectable: Vec<String> = gateway
            .providers
            .iter()
            .filter(|p| p.selectable)
            .map(|p| p.id.clone())
            .collect();
        let selected = selectable
            .iter()
            .position(|id| *id == gateway.default_provider);
        let choices = selectable.clone();
        let control = enz_combo_box(
            "",
            selectable
                .iter()
                .map(|id| self.provider_title(id).to_owned())
                .collect::<Vec<_>>(),
            None,
            |_| ParentMessage::Noop,
        )
        .aria_label(tr("shell-default-provider"))
        .on_select_index(move |index| {
            choices
                .get(index)
                .cloned()
                .map_or(ParentMessage::Noop, |id| {
                    send(Message::Set(Change::DefaultProvider(id)))
                })
        })
        .selected_index(selected)
        .enabled(live)
        .width(220)
        .id("local-ai-provider".into())
        .into_element();
        let default_row: Element<'a, ParentMessage> = self.mark_setting(
            "ai/default-provider",
            crate::settings_app::settings_row(tr("ai-other-apps-provider"))
                .subtitle(tr("ai-other-apps-provider-detail"))
                .subtitle_wrap(true)
                .control(control)
                .into_element(),
        );
        let mut rows = column![].spacing(2);
        let editing = self.local_ai.busy.is_none() && self.controls_live();
        let chatgpt = self.local_ai.chatgpt.clone().unwrap_or_default();
        let account_button = |signed_in: bool| -> Element<'a, ParentMessage> {
            if chatgpt.waiting {
                let retry = enz_button(tr("shell-try-again"), send(Message::SignIn))
                    .id("local-ai-chatgpt-sign-in".into())
                    .enabled(editing)
                    .kind(ButtonKind::Secondary)
                    .into_element();
                let mut actions = iced::widget::row![].spacing(8);
                if chatgpt.authorize_url.is_some() {
                    let label = if self.local_ai.link_copied {
                        tr("ai-chatgpt-copied")
                    } else {
                        tr("ai-chatgpt-copy-link")
                    };
                    actions = actions.push(
                        enz_button(label, send(Message::CopyLink))
                            .id("local-ai-chatgpt-copy-link".into())
                            .enabled(editing)
                            .kind(ButtonKind::Secondary)
                            .into_element(),
                    );
                }
                return actions.push(retry).into();
            }
            if signed_in {
                enz_button(tr("shell-sign-out"), send(Message::SignOut))
                    .id("local-ai-chatgpt-sign-out".into())
            } else {
                enz_button(tr("shell-sign-in"), send(Message::SignIn))
                    .id("local-ai-chatgpt-sign-in".into())
            }
            .kind(ButtonKind::Secondary)
            .enabled(editing)
            .into_element()
        };
        if !gateway.providers.iter().any(|p| p.kind == "chatgpt-login") {
            let row = crate::settings_app::settings_row(tr("ai-chatgpt-sign-in"))
                .subtitle(tr("ai-chatgpt-sign-in-detail"))
                .subtitle_wrap(true)
                .control(account_button(false))
                .into_element();
            rows = rows.push(self.mark_setting("ai/chatgpt", self.openai_row(row)));
        }
        let mut providers: Vec<_> = gateway.providers.iter().collect();
        providers.sort_by_key(|provider| provider.kind != "chatgpt-login");
        for provider in providers {
            let state = match (provider.enabled, provider.kind.as_str()) {
                (_, "chatgpt-login") if chatgpt.waiting => tr("ai-chatgpt-waiting").into(),
                (_, "chatgpt-login") => match (&chatgpt.email, chatgpt.signed_in) {
                    (Some(email), true) => tr!("shell-signed-in-as", "arg0" => email.clone()),
                    (None, true) => tr("shell-signed-in").into(),
                    _ => tr("shell-not-signed-in").into(),
                },
                (false, _) => tr("shell-off").into(),
                (true, "local") => tr("shell-on-this-computer").into(),
                (true, _) => tr("shell-sends-requests-over-the-internet").into(),
            };
            if provider.kind == "local" {
                continue;
            }
            let mut row =
                crate::settings_app::settings_row(self.provider_title(&provider.id).to_owned())
                    .subtitle(state);
            row = match provider.kind.as_str() {
                "chatgpt-login" => row
                    .subtitle_wrap(true)
                    .control(account_button(chatgpt.signed_in)),
                _ => row.control(
                    enz_button(
                        tr("shell-remove"),
                        send(Message::Edit(ProviderEdit::Remove(provider.id.clone()))),
                    )
                    .id(format!("local-ai-provider-remove-{}", provider.id).into())
                    .kind(ButtonKind::Secondary)
                    .enabled(editing)
                    .into_element(),
                ),
            };
            rows = rows.push(if provider.kind == "chatgpt-login" {
                self.mark_setting("ai/chatgpt", self.openai_row(row.into_element()))
            } else if provider.id.eq_ignore_ascii_case("openai") {
                self.openai_row(row.into_element())
            } else {
                row.icon("cloud").into_element()
            });
        }
        rows = rows.push(self.provider_form(editing)).push(default_row);
        if !gateway.persistent {
            rows = rows.push(self.caption_row_text(Failure::ReadOnly.message(Service::Gateway)));
        }
        rows
    }

    /// Adding an OpenAI-compatible provider: a preset or another address, and its key.
    fn provider_form<'a>(&self, editing: bool) -> Element<'a, ParentMessage> {
        let state = &self.local_ai;
        let mut names: Vec<String> = PRESETS.iter().map(|(name, _)| (*name).to_owned()).collect();
        names.push(tr("shell-another-provider").into());
        let preset = enz_combo_box("", names, None, |_| ParentMessage::Noop)
            .id("local-ai-provider-preset".into())
            .aria_label(tr("shell-provider"))
            .on_select_index(|index| send(Message::Preset(index)))
            .selected_index((!state.url.is_empty()).then_some(state.preset))
            .enabled(editing)
            .width(220)
            .into_element();
        let name =
            enz_text_field_owned(tr("shell-name"), "openrouter", state.name.clone(), |text| {
                send(Message::Name(text))
            })
            .id("ai-provider-name".into())
            .into_element();
        let url =
            enz_text_field_owned(tr("shell-address"), "https://", state.url.clone(), |text| {
                send(Message::Url(text))
            })
            .id("ai-provider-url".into())
            .into_element();
        let key = enz_text_field_owned(tr("shell-api-key"), "", state.key.clone(), |text| {
            send(Message::Key(text))
        })
        .secure(true)
        .id("ai-provider-key".into())
        .into_element();
        let ready = local_ai::provider_name(&state.name) && local_ai::endpoint(&state.url);
        let edit = ProviderEdit::AddOnline(Online {
            name: state.name.clone(),
            base_url: state.url.clone(),
            key: Some(state.key.clone()).filter(|k| !k.trim().is_empty()),
        });
        let add = enz_button(tr("shell-add"), send(Message::Edit(edit)))
            .id("local-ai-provider-add".into())
            .kind(ButtonKind::Secondary)
            .enabled(editing && ready)
            .into_element();
        let mut form = column![
            crate::settings_app::settings_row(tr("ai-add-api-key"))
                .subtitle(tr("ai-add-api-key-detail"))
                .subtitle_wrap(true)
                .icon("plus")
                .control(preset)
                .into_element()
        ]
        .spacing(6);
        if !state.url.is_empty() || state.preset >= PRESETS.len() {
            form = form.push(
                column![
                    name,
                    url,
                    key,
                    iced::widget::row![iced::widget::space().width(iced::Length::Fill), add]
                ]
                .spacing(6)
                .padding([4, 16]),
            );
        }
        self.mark_setting("ai/add-provider", form)
    }

    pub(super) fn translation_test_rows<'a>(&self) -> Option<Element<'a, ParentMessage>> {
        self.local_ai.translate.rows(self.controls_live())
    }

    pub(super) fn assistant_extensions_section(&self) -> Element<'_, ParentMessage> {
        self.section_card_for(
            "agents/skills",
            self.mark_setting("agents/skills", self.local_ai.extensions.view(self)),
        )
        .title(tr("ai-assistant-extensions-title"))
        .description(tr("ai-assistant-extensions-description"))
        .into_element()
    }

    pub(super) fn model_title<'a>(&'a self, id: &'a str) -> &'a str {
        self.local_ai
            .offers
            .iter()
            .find(|offer| offer.id == id)
            .map(|offer| offer.title.as_str())
            .or_else(|| {
                self.local_ai
                    .inference()?
                    .model_titles
                    .get(id)
                    .map(String::as_str)
            })
            .unwrap_or(id)
    }

    /// One measured result as its table cells: first result, speed, memory.
    fn benchmark_cells(result: &local_ai::Benchmark) -> [String; 3] {
        let seconds =
            |ms: f64| tr!("ai-benchmark-seconds", "value" => format!("{:.2}", ms / 1000.0));
        let memory = |mib: f64| tr!("ai-benchmark-megabytes", "value" => format!("{mib:.0}"));
        match result {
            local_ai::Benchmark::Text {
                first_ms,
                tokens_per_second,
                memory_mib,
            } => [
                seconds(*first_ms),
                tr!("ai-benchmark-tokens-rate", "value" => format!("{tokens_per_second:.1}")),
                memory(*memory_mib),
            ],
            local_ai::Benchmark::Speech {
                audio_seconds,
                elapsed_seconds,
                memory_mib,
            } => [
                seconds(elapsed_seconds * 1000.0),
                tr!("ai-benchmark-realtime",
                    "value" => format!("{:.1}", audio_seconds / elapsed_seconds.max(0.001))),
                memory(*memory_mib),
            ],
            local_ai::Benchmark::Control {
                first_ms,
                throughput,
                unit,
                memory_mib,
                ..
            } => [
                seconds(*first_ms),
                format!("{throughput:.1} {unit}"),
                memory(*memory_mib),
            ],
        }
    }

    /// Measured results for one model: a row per runtime it can use, with the
    /// same columns for every model so results line up.
    fn benchmark_table<'a>(
        &self,
        service: ServiceId,
        model: &str,
        runtimes: &[String],
    ) -> Element<'a, ParentMessage> {
        use enzui_widgets::{enz_text, text::TextSize, text::TextTone};
        use iced::Length::{Fill, FillPortion};
        use iced::widget::{container, row};
        let state = &self.local_ai;
        let busy = state.benchmark.is_some();
        let live = self.controls_live() && state.enabled;
        // Every row has the same three outer columns, so the runtime column
        // keeps one width whether a row shows results or a single message.
        let columns = |runtime: Element<'a, ParentMessage>,
                       middle: Element<'a, ParentMessage>,
                       action: Element<'a, ParentMessage>| {
            row![
                container(runtime).width(FillPortion(3)),
                container(middle)
                    .width(FillPortion(7))
                    .padding(iced::Padding::ZERO.left(8.0).right(8.0)),
                container(action)
                    .width(BENCHMARK_BUTTON_WIDTH)
                    .align_right(BENCHMARK_BUTTON_WIDTH),
            ]
            .align_y(iced::Alignment::Center)
        };
        let cells = |texts: [Element<'a, ParentMessage>; 3]| -> Element<'a, ParentMessage> {
            let [first, speed, memory] = texts;
            row![
                container(first).width(FillPortion(2)),
                container(speed).width(FillPortion(3)),
                container(memory).width(FillPortion(2)),
            ]
            .spacing(8)
            .width(Fill)
            .into()
        };
        let header = |key: &'static str| -> Element<'a, ParentMessage> {
            enz_text(tr(key))
                .size(TextSize::Caption)
                .tone(TextTone::Muted)
                .single_line_elided()
                .into_element()
        };
        let mut table = column![columns(
            header("ai-benchmark-runtime"),
            cells([
                header("ai-benchmark-first"),
                header("ai-benchmark-speed"),
                header("ai-benchmark-memory"),
            ]),
            enz_text("").into_element(),
        )]
        .spacing(6);
        for runtime in runtimes {
            let running = state
                .benchmark
                .as_ref()
                .is_some_and(|(id, on, _, _)| id == model && on == runtime);
            let result = state.benchmarks.get(&(model.to_owned(), runtime.clone()));
            let value = |text: String| -> Element<'a, ParentMessage> {
                enz_text(text).single_line_elided().into_element()
            };
            let note = |text: String| -> Element<'a, ParentMessage> {
                enz_text(text)
                    .tone(TextTone::Muted)
                    .wrap(true)
                    .into_element()
            };
            let middle = match (running, result) {
                (true, _) => note(tr("shell-ai-benchmark-running").to_owned()),
                (false, Some(Ok(result))) => {
                    let [first, speed, memory] = Self::benchmark_cells(result);
                    cells([value(first), value(speed), value(memory)])
                }
                (false, Some(Err(error))) => {
                    if service == ServiceId::Chat && is_memory_error(error) {
                        let msg = tr!(
                            "ai-model-memory-error",
                            "model" => self.model_title(model).to_owned()
                        );
                        let can_switch = model != "lfm3-vl-2b"
                            && state.inference().is_some_and(|inf| {
                                inf.preferences.default_model != "lfm3-vl-2b"
                                    && inf.models.iter().any(|m| m == "lfm3-vl-2b")
                            });
                        if can_switch {
                            iced::widget::column![
                                note(msg),
                                enz_button(
                                    tr("ai-model-switch-default"),
                                    send(Message::Set(Change::DefaultModel(
                                        "lfm3-vl-2b".into()
                                    ))),
                                )
                                .id(format!("local-ai-switch-default-{model}").into())
                                .kind(ButtonKind::Secondary)
                                .enabled(live && !state.model_busy())
                                .into_element(),
                            ]
                            .spacing(6)
                            .into()
                        } else {
                            note(msg)
                        }
                    } else {
                        note(benchmark_failure(error))
                    }
                }
                (false, None) => note(tr("ai-benchmark-not-run").to_owned()),
            };
            let (label, action, enabled) = if running {
                (
                    tr("shell-cancel"),
                    Message::CancelBenchmark,
                    self.controls_live(),
                )
            } else {
                (
                    tr(if result.is_some() {
                        "ai-benchmark-run-again"
                    } else {
                        "ai-benchmark-run"
                    }),
                    Message::Benchmark(service, model.to_owned(), runtime.clone()),
                    live && !busy && !state.model_busy(),
                )
            };
            table = table.push(columns(
                value(page::runtime_title(runtime)),
                middle,
                enz_button(label, send(action))
                    .id(format!("local-ai-benchmark-{}-{model}-{runtime}", service.key()).into())
                    .kind(ButtonKind::Secondary)
                    .enabled(enabled)
                    .into_element(),
            ));
        }
        container(table)
            .padding(iced::Padding::ZERO.left(36.0).right(BENCHMARK_TABLE_RIGHT))
            .into()
    }

    fn benchmark_rows<'a>(
        &self,
        mut rows: iced::widget::Column<'a, ParentMessage>,
        models: &[String],
        speech: bool,
    ) -> iced::widget::Column<'a, ParentMessage> {
        let state = &self.local_ai;
        let service = if speech {
            ServiceId::Transcription
        } else {
            ServiceId::Chat
        };
        let mut runtimes: Vec<String> = state
            .control
            .as_ref()
            .and_then(|snapshot| snapshot.services.iter().find(|row| row.id == service))
            .map(|service| service.runtimes.clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|runtime| runtime != "auto")
            .collect();
        if runtimes.is_empty() {
            runtimes.push(if speech {
                "cpu".to_owned()
            } else {
                state.benchmark_runtime()
            });
        }
        for model in models {
            let mut row = crate::settings_app::settings_row(self.model_title(model).to_owned())
                .icon(if speech { "mic" } else { "cpu" });
            if speech {
                let streaming_active = local_ai::streaming_speech_installed()
                    && local_ai::streaming_speech_ready()
                    && state.streaming_enabled;
                let active = !streaming_active
                    && state.inference().and_then(local_ai::Inference::voice_model)
                        == Some(model.as_str());
                let subtitle = if active {
                    format!(
                        "{} · {}",
                        tr("shell-dictation-mode-accurate"),
                        tr("shell-dictation-active-badge")
                    )
                } else {
                    tr("shell-dictation-mode-accurate").to_owned()
                };
                row = row.subtitle(subtitle);
            } else if let Some(details) = state
                .inference()
                .and_then(|inference| inference.model_details.get(model))
            {
                let mut parts = Vec::new();
                if let Some(arch) = &details.architecture {
                    parts.push(arch.clone());
                }
                if let Some(max_ctx) = details.max_context {
                    if let Some(active) = details.context.filter(|&c| c != max_ctx) {
                        parts.push(format!("{}K / {}K", active / 1024, max_ctx / 1024));
                    } else {
                        parts.push(format!("{}K", max_ctx / 1024));
                    }
                } else if let Some(active) = details.context {
                    parts.push(format!("{}K", active / 1024));
                }
                if details.has_chat_template == Some(true) {
                    parts.push(tr("ai-model-chat-template").to_owned());
                }
                if details.supports_tools == Some(true) {
                    parts.push(tr("ai-model-tools").to_owned());
                }
                if details.supports_reasoning == Some(true) {
                    parts.push(tr("ai-model-thinking").to_owned());
                }
                if !parts.is_empty() {
                    row = row.subtitle(parts.join(" · ")).subtitle_wrap(true);
                }
            }
            if state
                .offers
                .iter()
                .any(|offer| offer.id == *model && offer.removable)
            {
                row = row.control(
                    enz_button(
                        tr("shell-remove"),
                        send(Message::RemoveModel(model.clone())),
                    )
                    .id(format!("local-ai-model-remove-{model}").into())
                    .kind(ButtonKind::Secondary)
                    .enabled(self.controls_live() && !state.model_busy())
                    .into_element(),
                );
            }
            rows = rows
                .push(row.into_element())
                .push(self.benchmark_table(service, model, &runtimes));
            if !speech
                && let Some(inference) = state.inference()
                && inference.preferences.default_model == *model
                && inference.failure.as_deref().is_some_and(is_memory_error)
            {
                let msg = tr!(
                    "ai-model-memory-error",
                    "model" => self.model_title(model).to_owned()
                );
                let mut notice = crate::settings_app::settings_row(msg)
                    .icon("triangle-alert");
                if model != "lfm3-vl-2b" && inference.models.iter().any(|m| m == "lfm3-vl-2b") {
                    notice = notice.control(
                        enz_button(
                            tr("ai-model-switch-default"),
                            send(Message::Set(Change::DefaultModel("lfm3-vl-2b".into()))),
                        )
                        .id("local-ai-memory-switch-default".into())
                        .kind(ButtonKind::Secondary)
                        .enabled(self.controls_live() && !state.model_busy())
                        .into_element(),
                    );
                }
                rows = rows.push(notice.into_element());
            }
        }
        rows
    }

    fn available_model_rows<'a>(
        &self,
        mut rows: iced::widget::Column<'a, ParentMessage>,
        speech: bool,
        id_prefix: &str,
    ) -> iced::widget::Column<'a, ParentMessage> {
        let state = &self.local_ai;
        let live = !state.model_busy() && self.controls_live();
        let registered = state.inference().map(|inference| {
            if speech {
                &inference.speech_models
            } else {
                &inference.models
            }
        });
        for offer in state.offers.iter().filter(|offer| {
            offer.speech == speech
                && !(speech && offer.streaming)
                && (!offer.added || registered.is_none_or(|models| !models.contains(&offer.id)))
        }) {
            let current = state
                .downloads
                .iter()
                .find(|download| download.model == offer.id);
            let status = current
                .filter(|download| {
                    offer.added || download.phase != model_downloads::Phase::Installed
                })
                .map(model_downloads::Reading::label);
            let mut row = crate::settings_app::settings_row(offer.title.clone())
                .subtitle(status.unwrap_or_else(|| {
                    let availability = if offer.added {
                        tr("shell-model-installed")
                    } else if offer.needs_runtime {
                        tr("shell-model-runtime-required")
                    } else {
                        offer.size.as_str()
                    };
                    format!("{} · {availability}", offer.description)
                }))
                .subtitle_wrap(true)
                .icon(if speech { "mic" } else { "cpu" });
            let button = if current.is_some_and(model_downloads::Reading::pending) {
                Some((
                    tr("shell-cancel"),
                    Message::CancelDownload(offer.id.clone()),
                    self.controls_live(),
                ))
            } else if offer.removable {
                Some((
                    tr("shell-remove"),
                    Message::RemoveModel(offer.id.clone()),
                    live,
                ))
            } else if !offer.added {
                let label = if matches!(
                    current.map(|state| &state.phase),
                    Some(model_downloads::Phase::Failed(_) | model_downloads::Phase::Cancelled)
                ) {
                    tr("shell-retry")
                } else {
                    tr("shell-download")
                };
                Some((
                    label,
                    Message::Fetch(offer.id.clone()),
                    live && !offer.needs_runtime,
                ))
            } else {
                None
            };
            if let Some((label, action, enabled)) = button {
                row = row.control(
                    enz_button(label, send(action))
                        .id(format!("{id_prefix}-{}", offer.id).into())
                        .kind(ButtonKind::Secondary)
                        .enabled(enabled)
                        .into_element(),
                );
            }
            rows = rows.push(row.into_element());
        }
        rows
    }

    fn writing_model_row(&self) -> Element<'_, ParentMessage> {
        use crate::settings_app::settings_row;
        let state = &self.local_ai;
        let mut models = vec![None];
        if let Some(Ok(inference)) = &state.inference {
            models.extend(inference.models.iter().cloned().map(Some));
        }
        if let Some(preferred) = &state.writing.model
            && !models.iter().any(|model| model.as_ref() == Some(preferred))
        {
            models.push(Some(preferred.clone()));
        }
        let selected = models
            .iter()
            .position(|model| *model == state.writing.model);
        let names = models
            .iter()
            .map(|model| {
                model
                    .as_deref()
                    .map_or_else(|| tr("writing-automatic"), |id| self.model_title(id))
                    .to_owned()
            })
            .collect();
        let model = enz_combo_box("", names, None, |_| ParentMessage::Noop)
            .aria_label(tr("writing-model"))
            .on_select_index(move |index| {
                models.get(index).map_or(ParentMessage::Noop, |id| {
                    send(Message::WritingModel(id.clone()))
                })
            })
            .selected_index(selected)
            .enabled(self.controls_live() && state.writing.enabled)
            .width(240)
            .id("writing-model".into())
            .into_element();
        self.mark_setting(
            "ai/writing-model",
            settings_row(tr("writing-model"))
                .control(model)
                .into_element(),
        )
    }
}

/// Width of the benchmark table's action column.
const BENCHMARK_BUTTON_WIDTH: f32 = 112.0;
/// Right inset that lines the table's buttons up with the model row's.
const BENCHMARK_TABLE_RIGHT: f32 = 10.0;

fn is_memory_error(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    lower.contains("memory")
        || lower.contains("budget")
        || lower.contains("oom")
        || lower.contains("allocate")
}

/// A benchmark failure in words a person can act on, without service internals.
fn benchmark_failure(error: &str) -> String {
    let lower = error.to_ascii_lowercase();
    let key = if lower.contains("gpu") || lower.contains("device") || lower.contains("vulkan") {
        "ai-benchmark-failed-gpu"
    } else if is_memory_error(error) {
        "ai-benchmark-failed-memory"
    } else if lower.contains("timeout") || lower.contains("timed out") {
        "ai-benchmark-failed-timeout"
    } else if error == tr("shell-cancel") {
        "ai-benchmark-not-run"
    } else {
        "ai-benchmark-failed"
    };
    tr(key).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use enzimos_shell::settings::Store;

    fn status(serial: u64, account: ChatGpt) -> Message {
        Message::Read(
            serial,
            Box::new((
                Err(Failure::Unavailable),
                Ok(Gateway {
                    revision: String::new(),
                    persistent: true,
                    default_provider: "chatgpt".into(),
                    providers: vec![local_ai::Provider {
                        id: "chatgpt".into(),
                        kind: "chatgpt-login".into(),
                        enabled: true,
                        selectable: true,
                    }],
                }),
                Some(account),
                vec![],
                vec![],
                false,
                false,
                Default::default(),
                Default::default(),
                None,
                None,
                Default::default(),
            )),
        )
    }

    fn waiting(link: &str) -> ChatGpt {
        ChatGpt {
            waiting: true,
            authorize_url: Some(link.into()),
            ..Default::default()
        }
    }

    #[test]
    fn retry_rejects_stale_links_and_copy_feedback() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = SettingsApp::model(Store::at(dir.path().join("settings.json")).unwrap());
        let _ = app.local_ai_message(status(0, waiting("https://example.org/old")));
        assert!(app.local_ai_message(Message::CopyLink).units() > 0);
        let old_copy = app.local_ai.copy_serial;
        let _ = app.local_ai.read();
        let delayed = status(app.local_ai.read_serial, waiting("https://example.org/old"));
        let _ = app.local_ai_message(Message::SignIn);
        assert!(
            app.local_ai
                .chatgpt
                .as_ref()
                .unwrap()
                .authorize_url
                .is_none()
        );
        assert_eq!(app.local_ai_message(Message::CopyLink).units(), 0);
        let _ = app.local_ai_message(Message::AccountChanged(Ok(())));
        let _ = app.local_ai_message(delayed.clone());
        assert_eq!(app.local_ai_message(Message::CopyLink).units(), 0);
        let fresh = waiting("https://example.org/new");
        let _ = app.local_ai_message(status(app.local_ai.read_serial, fresh.clone()));
        let _ = app.local_ai_message(delayed);
        let _ = app.local_ai_message(Message::LinkCopied(old_copy, true));
        assert_eq!(app.local_ai.chatgpt, Some(fresh));
        assert!(!app.local_ai.link_copied);
        assert!(app.local_ai_message(Message::CopyLink).units() > 0);
    }

    #[test]
    fn sign_in_failures_survive_idle_reads_with_or_without_a_waiting_poll() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = SettingsApp::model(Store::at(dir.path().join("settings.json")).unwrap());
        let _ = app.local_ai_message(status(0, waiting("https://example.org/old")));
        let _ = app.local_ai_message(Message::SignIn);
        let _ = app.local_ai_message(Message::AccountChanged(Err("start failed".into())));
        let _ = app.local_ai_message(status(app.local_ai.read_serial, ChatGpt::default()));
        assert_eq!(
            app.local_ai.notice,
            Some((Service::Gateway, "start failed".into()))
        );

        for observed_wait in [false, true] {
            let _ = app.local_ai_message(Message::SignIn);
            let _ = app.local_ai_message(Message::AccountChanged(Ok(())));
            if observed_wait {
                let _ = app.local_ai_message(status(
                    app.local_ai.read_serial,
                    waiting("https://example.org/new"),
                ));
                let _ = app.local_ai.read();
            }
            let terminal = ChatGpt {
                error: Some("declined".into()),
                ..Default::default()
            };
            let _ = app.local_ai_message(status(app.local_ai.read_serial, terminal));
            let _ = app.local_ai.read();
            let _ = app.local_ai_message(status(app.local_ai.read_serial, ChatGpt::default()));
            assert_eq!(
                app.local_ai.notice,
                Some((Service::Gateway, "declined".into()))
            );
        }
    }
}
