//! Settings › AI: every on-device AI service with its model and runtime,
//! how AI runs on this computer, one section per service, and cloud
//! providers. The Assistant's own features stay on the Assistant page.

use super::{ControlChange, Message, State, control, send};
use crate::settings_app::{Message as ParentMessage, SettingsApp, settings_row};
use enzimos_shell::ai_services::{
    self, Availability, HttpInputs, Service as AiService, ServiceId, gigabytes,
};
use enzimos_shell::i18n::tr;
use enzimos_shell::local_ai::{self, Change, Failure, Inference, Service};
use enzimos_shell::tr;
use enzui_widgets::button::{ButtonKind, enz_button};
use enzui_widgets::combo_box::enz_combo_box;
use iced::{Element, widget::column};

type Rows<'a> = iced::widget::Column<'a, ParentMessage>;

fn availability_text(availability: &Availability) -> String {
    match availability {
        Availability::Ready => tr("ai-status-ready").to_owned(),
        Availability::Downloading(Some(percent)) => {
            tr!("ai-status-downloading-percent", "percent" => percent.to_string())
        }
        Availability::Downloading(None) => tr("ai-status-downloading").to_owned(),
        Availability::NotInstalled => tr("ai-status-no-model").to_owned(),
        Availability::Unsupported => tr("ai-status-unsupported").to_owned(),
        // The AI service refuses an updated Settings until it restarts.
        Availability::NeedsUpdate
            if enzimos_shell::system_settings::live_updates::executable_replaced() =>
        {
            tr("shell-settings-restart").to_owned()
        }
        Availability::NeedsUpdate => tr("ai-status-needs-update").to_owned(),
        Availability::Off => tr("shell-off").to_owned(),
    }
}

/// A runtime's name, or its id for a runtime this version does not know.
pub(super) fn runtime_title(runtime: &str) -> String {
    ai_services::runtime_title_key(runtime)
        .map_or_else(|| runtime.to_owned(), |key| tr(key).to_owned())
}

/// The Graphics card choices, Automatic first: offered only when a runtime
/// can pick between cards. Every GPU runtime lists the same card under its
/// own device name, so the runtime is named when more than one lists cards.
fn gpu_choices(gpus: &[local_ai::Gpu]) -> Vec<(Option<String>, String)> {
    let listed = |runtime: &str| gpus.iter().filter(|gpu| gpu.runtime == runtime).count();
    if !gpus.iter().any(|gpu| listed(&gpu.runtime) > 1) {
        return Vec::new();
    }
    let several = gpus.iter().any(|gpu| gpu.runtime != gpus[0].runtime);
    std::iter::once((None, tr("ai-gpu-automatic").to_owned()))
        .chain(gpus.iter().map(|gpu| {
            let name = tr!("ai-gpu-choice", "name" => gpu.name.clone(), "memory" => gigabytes(gpu.memory_mib));
            let name = if several {
                format!("{name} · {}", runtime_title(&gpu.runtime))
            } else {
                name
            };
            (Some(gpu.id.clone()), name)
        }))
        .collect()
}

impl State {
    /// The runtime a benchmark started now runs on.
    pub(super) fn benchmark_runtime(&self) -> String {
        self.inference().map_or_else(String::new, |inference| {
            match inference.preferences.backend.as_str() {
                "auto" => inference
                    .backend
                    .clone()
                    .unwrap_or_else(|| "auto".to_owned()),
                backend => backend.to_owned(),
            }
        })
    }
}

impl SettingsApp {
    // `None` until the Assistant is set up.
    fn assistant_provider(&self) -> Option<String> {
        match &self.assistant.config {
            Some(Ok(Some(config))) => Some(enzimos_shell::agent_harness::summary(config).provider),
            _ => None,
        }
    }

    fn assistant_local_model(&self) -> Option<String> {
        match &self.assistant.config {
            Some(Ok(Some(config))) => {
                let summary = enzimos_shell::agent_harness::summary(config);
                (summary.provider == "local" && !summary.model.is_empty()).then_some(summary.model)
            }
            _ => None,
        }
    }

    pub(super) fn ai_services(&self) -> Vec<AiService> {
        let state = &self.local_ai;
        let assistant_model = self.assistant_local_model();
        let mut services = ai_services::from_http(&HttpInputs {
            inference: state.inference(),
            enabled: state.enabled,
            offers: &state.offers,
            downloads: &state.downloads,
            writing_model: state.writing.model.as_deref(),
            assistant_model: assistant_model.as_deref(),
        });
        if let Some(snapshot) = &state.control {
            for (legacy, control) in services.iter_mut().zip(&snapshot.services) {
                if matches!(
                    control.id,
                    ServiceId::Chat | ServiceId::Transcription | ServiceId::Writing
                ) {
                    if control.availability != Availability::NeedsUpdate {
                        legacy.runtime.clone_from(&control.runtime);
                        legacy.runtimes.clone_from(&control.runtimes);
                    }
                    if control.id == ServiceId::Writing
                        && snapshot.app_writing_service
                        && !snapshot.independent_writing
                    {
                        legacy.model.clone_from(&control.model);
                        legacy.availability = if state.enabled {
                            ai_services::shared_writing_availability(
                                &control.availability,
                                &legacy.availability,
                            )
                        } else {
                            Availability::Off
                        };
                        continue;
                    }
                    if control.id != ServiceId::Writing || !snapshot.independent_writing {
                        for model in control
                            .models
                            .iter()
                            .filter(|model| model.installed || model.accelerator_bundle)
                        {
                            if let Some(known) =
                                legacy.models.iter_mut().find(|known| known.id == model.id)
                            {
                                known.title.clone_from(&model.title);
                            } else {
                                legacy.models.push(model.clone());
                            }
                        }
                        if state.enabled && legacy.model.is_none() && control.model.is_some() {
                            legacy.model.clone_from(&control.model);
                            legacy.availability = control.availability.clone();
                        }
                        continue;
                    }
                }
                *legacy = control.clone();
                if !state.enabled {
                    legacy.availability = Availability::Off;
                }
            }
        }
        services
    }

    fn sub_heading<'a>(&self, text: &'static str) -> Element<'a, ParentMessage> {
        iced::widget::container(
            enzui_widgets::text::enz_text(text)
                .size_px(self.text_px(13.0))
                .weight_rung(enzui_theme::WeightRung::Semibold)
                .into_element(),
        )
        .padding([10, 10])
        .into()
    }

    fn service_row<'a>(&self, service: &AiService) -> Element<'a, ParentMessage> {
        let id = service.id;
        let cloud = (id == ServiceId::Chat)
            .then(|| self.assistant_provider())
            .flatten()
            .filter(|provider| provider != "local");
        let (subtitle, status) = if let Some(provider) = &cloud {
            (
                tr!("ai-runs-in-the-cloud", "provider" => self.provider_title(provider).to_owned()),
                tr("ai-status-cloud").to_owned(),
            )
        } else if id == ServiceId::Transcription
            && self.local_ai.enabled
            && self.local_ai.streaming_enabled
            && local_ai::streaming_speech_installed()
            && local_ai::streaming_speech_ready()
        {
            let mut parts = vec![tr("shell-dictation-streaming-english").to_owned()];
            if !service.runtime.is_empty() {
                parts.push(runtime_title(&service.runtime));
            }
            (parts.join(" · "), availability_text(&Availability::Ready))
        } else if let Some(model) = &service.model {
            let title = service
                .models
                .iter()
                .find(|entry| entry.id == *model)
                .map_or_else(|| self.model_title(model), |entry| entry.title.as_str());
            let mut parts = vec![title.to_owned()];
            if !service.runtime.is_empty() {
                parts.push(runtime_title(&service.runtime));
            }
            (parts.join(" · "), availability_text(&service.availability))
        } else {
            (
                tr(id.summary_key()).to_owned(),
                availability_text(&service.availability),
            )
        };
        self.mark_setting(
            id.row_route(),
            settings_row(tr(id.title_key()))
                .subtitle(subtitle)
                .icon(id.icon())
                .action(status, ParentMessage::Section(id.section_route()))
                .id(format!("ai-service-{}", id.key()).into())
                .into_element(),
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Each Settings route supplies its label, available values, and selection callback."
    )]
    fn choice<'a>(
        &self,
        route: &'static str,
        title: &'static str,
        subtitle: String,
        id: &'static str,
        names: Vec<String>,
        selected: Option<usize>,
        enabled: bool,
        pick: impl Fn(usize) -> Option<Message> + 'a,
    ) -> Element<'a, ParentMessage> {
        let control = enz_combo_box("", names, None, |_| ParentMessage::Noop)
            .aria_label(title)
            .on_select_index(move |index| pick(index).map_or(ParentMessage::Noop, send))
            .selected_index(selected)
            .enabled(enabled)
            .width(220)
            .id(id.into())
            .into_element();
        let row = settings_row(title)
            .subtitle(subtitle)
            .subtitle_wrap(true)
            .control(control)
            .into_element();
        if route.is_empty() {
            row
        } else {
            self.mark_setting(route, row)
        }
    }

    fn control_runtime_rows<'a>(&self, mut rows: Rows<'a>, memory: &control::Memory) -> Rows<'a> {
        let live = !self.local_ai.model_busy() && self.controls_live();
        rows = rows.push(self.sub_heading(tr("ai-runtime-title")));
        let ram = gigabytes(memory.ram.into());
        let detail = match memory.vram {
            Some(mib) => {
                tr!("ai-hardware-with-graphics", "memory" => ram, "graphics" => gigabytes(mib.into()))
            }
            None => tr!("ai-hardware-shared-graphics", "memory" => ram),
        };
        rows = rows.push(
            settings_row(tr("ai-this-computer"))
                .subtitle(detail)
                .icon("memory-stick")
                .into_element(),
        );
        rows = self.acceleration_rows(rows);
        let range = ai_services::MemoryRange {
            min: memory.minimum,
            max: memory.safe_max,
            safe: memory.safe_max,
            service_max: memory.safe_max,
        };
        let choices = range.choices(memory.cap);
        rows = rows.push(
            self.choice(
                "ai/memory-limit",
                tr("ai-memory-limit"),
                tr!("ai-memory-limit-detail", "safe" => gigabytes(memory.safe_max.into())),
                "ai-memory-limit",
                choices
                    .iter()
                    .map(|mib| tr!("ai-gigabytes", "size" => gigabytes((*mib).into())))
                    .collect(),
                choices.iter().position(|mib| *mib == memory.cap),
                live,
                move |index| {
                    choices
                        .get(index)
                        .map(|mib| Message::Control(ControlChange::Memory("cap_mib", *mib)))
                },
            ),
        );
        if memory.vram_max > 0 {
            rows = rows.push(
                settings_row(tr("ai-vram-limit"))
                    .subtitle(
                        tr!("ai-vram-limit-detail", "safe" => gigabytes(memory.vram_max.into())),
                    )
                    .icon("gpu")
                    .into_element(),
            );
        }
        let idle = super::presets(memory.idle, &ai_services::IDLE_CHOICES);
        let idle = idle
            .into_iter()
            .filter(|seconds| (memory.idle_min..=memory.idle_max).contains(seconds))
            .collect::<Vec<_>>();
        rows.push(
            self.choice(
                "ai/idle-unload",
                tr("ai-idle-unload"),
                tr("ai-idle-unload-detail").into(),
                "ai-idle-unload",
                idle.iter()
                    .map(|seconds| super::seconds(*seconds))
                    .collect(),
                idle.iter().position(|seconds| *seconds == memory.idle),
                live,
                move |index| {
                    idle.get(index).map(|seconds| {
                        Message::Control(ControlChange::Memory("idle_unload_seconds", *seconds))
                    })
                },
            ),
        )
    }

    fn runtime_rows<'a>(&self, mut rows: Rows<'a>, inference: &Inference) -> Rows<'a> {
        let state = &self.local_ai;
        let p = &inference.preferences;
        let live = inference.persistent && !state.model_busy() && self.controls_live();
        let hardware = &state.hardware;
        rows = rows.push(self.sub_heading(tr("ai-runtime-title")));
        let memory = hardware
            .memory_mib
            .map_or_else(|| "?".to_owned(), gigabytes);
        let detail = match hardware.gpu_memory_mib() {
            Some(graphics) => {
                tr!("ai-hardware-with-graphics", "memory" => memory, "graphics" => gigabytes(graphics))
            }
            None => tr!("ai-hardware-shared-graphics", "memory" => memory),
        };
        rows = rows.push(
            settings_row(tr("ai-this-computer"))
                .subtitle(detail)
                .subtitle_wrap(true)
                .icon("memory-stick")
                .into_element(),
        );
        rows = self.acceleration_rows(rows);
        let range = ai_services::memory_range(
            hardware,
            p.memory_mib,
            ai_services::HTTP_MIN_MEMORY_MIB,
            ai_services::HTTP_MAX_MEMORY_MIB,
        );
        let memory = range.choices(p.memory_mib);
        let mut subtitle = tr!("ai-memory-limit-detail", "safe" => gigabytes(range.safe.into()));
        if range.service_max < range.safe {
            subtitle.push(' ');
            subtitle.push_str(
                &tr!("ai-memory-limit-service-max", "max" => gigabytes(range.service_max.into())),
            );
        }
        rows = rows.push(
            self.choice(
                "ai/memory-limit",
                tr("ai-memory-limit"),
                subtitle,
                "ai-memory-limit",
                memory
                    .iter()
                    .map(|mib| tr!("ai-gigabytes", "size" => gigabytes((*mib).into())))
                    .collect(),
                memory.iter().position(|mib| *mib == p.memory_mib),
                live,
                move |index| {
                    memory
                        .get(index)
                        .map(|mib| Message::Set(Change::MemoryMib(*mib)))
                },
            ),
        );
        let idle = super::presets(p.idle_seconds, &ai_services::IDLE_CHOICES);
        rows = rows.push(self.choice(
            "ai/idle-unload",
            tr("ai-idle-unload"),
            tr("ai-idle-unload-detail").to_owned(),
            "ai-idle-unload",
            idle.iter().map(|s| super::seconds(*s)).collect(),
            idle.iter().position(|s| *s == p.idle_seconds),
            live,
            move |index| {
                idle.get(index)
                    .map(|s| Message::Set(Change::IdleSeconds(*s)))
            },
        ));
        self.thread_row(rows, inference)
    }

    fn acceleration_rows<'a>(&self, mut rows: Rows<'a>) -> Rows<'a> {
        if let Some(inference) = self.local_ai.inference()
            && self.processing_unit_offered()
        {
            rows = rows.push(self.processing_unit_row(inference));
            if inference.calibration_available {
                rows = rows.push(self.calibration_row(inference));
            }
        }
        self.component_rows(rows)
    }

    fn calibration_row<'a>(&self, inference: &Inference) -> Element<'a, ParentMessage> {
        let subtitle = if inference.calibration_running {
            tr("shell-ai-calibration-activity")
        } else if inference.calibration_queued {
            tr("ai-speed-test-queued")
        } else if inference.calibration_stale {
            tr("ai-speed-test-recommended")
        } else {
            tr("ai-speed-test-detail")
        };
        let button_label = if inference.calibration_queued && !inference.calibration_running {
            tr("ai-speed-test-queued-button")
        } else {
            tr("ai-speed-test-button")
        };
        let can_run = !inference.calibration_running
            && !inference.calibration_queued
            && !self.local_ai.model_busy()
            && self.controls_live();
        let button = enz_button(button_label, send(Message::RunCalibration))
            .kind(ButtonKind::Secondary)
            .enabled(can_run);
        settings_row(tr("ai-speed-test"))
            .subtitle(subtitle)
            .subtitle_wrap(true)
            .control(button)
            .into_element()
    }

    /// The processing units the service accepts, with the GPU runtime the
    /// legacy backend preference uses when the service reports no units.
    fn processing_units(inference: &Inference) -> (Vec<String>, Option<String>) {
        let gpu = inference
            .gpus
            .first()
            .map(|gpu| gpu.runtime.clone())
            .or_else(|| {
                inference
                    .installed_runtimes
                    .iter()
                    .find(|runtime| ai_services::runtime_uses_gpu(runtime))
                    .cloned()
            });
        let units = if inference.preferences.processing_unit.is_some() {
            inference.processing_units.clone()
        } else {
            let mut units = vec!["auto".into(), "cpu".into()];
            if gpu.is_some() {
                units.push("gpu".into());
            }
            units
        };
        (units, gpu)
    }

    fn processing_unit_offered(&self) -> bool {
        self.local_ai.inference().is_some_and(|inference| {
            Self::processing_units(inference)
                .0
                .iter()
                .filter(|unit| *unit != "auto")
                .count()
                > 1
        })
    }

    fn processing_unit_row<'a>(&self, inference: &Inference) -> Element<'a, ParentMessage> {
        let reported = inference.preferences.processing_unit.is_some();
        let (units, gpu) = Self::processing_units(inference);
        let current = inference.preferences.processing_unit.as_deref().unwrap_or(
            match inference.preferences.backend.as_str() {
                "auto" => "auto",
                "cpu" => "cpu",
                _ => "gpu",
            },
        );
        let names = units
            .iter()
            .map(|unit| match unit.as_str() {
                "auto" => tr("ai-runtime-auto").to_owned(),
                "cpu" => tr("ai-unit-cpu").to_owned(),
                "gpu" => tr("ai-unit-gpu").to_owned(),
                "npu" => tr("ai-unit-npu").to_owned(),
                _ => unit.clone(),
            })
            .collect();
        let selected = units.iter().position(|unit| unit == current);
        self.choice(
            "ai/gpu",
            tr("ai-processing-unit"),
            tr("ai-processing-unit-detail").to_owned(),
            "ai-processing-unit",
            names,
            selected,
            inference.persistent && !self.local_ai.model_busy() && self.controls_live(),
            move |index| {
                let unit = units.get(index)?;
                let change = if reported {
                    Change::ProcessingUnit(unit.clone())
                } else if unit == "gpu" {
                    Change::Backend(gpu.clone()?)
                } else {
                    Change::Backend(unit.clone())
                };
                Some(Message::Set(change))
            },
        )
    }

    fn component_rows<'a>(&self, mut rows: Rows<'a>) -> Rows<'a> {
        let state = &self.local_ai;
        let Some(status) = &state.components else {
            return rows;
        };
        for component in &status.components {
            let installed = component.version.is_some();
            let busy = state
                .component_job
                .as_ref()
                .filter(|(package, _)| package == &component.package);
            let detail = match (busy, installed, component.detected) {
                (Some(_), _, _) if state.component_plan.is_some() => "ai-component-review-ready",
                (Some((_, true)), _, _) => "ai-component-installing",
                (Some((_, false)), _, _) => "ai-component-removing",
                (None, _, _) if state.components_stale || !status.available => {
                    "ai-component-unavailable"
                }
                (None, false, _)
                    if component.automatic
                        == Some(enzimos_shell::ai_components::Automatic::Pending) =>
                {
                    "ai-component-automatic-pending"
                }
                (None, false, _)
                    if component.automatic
                        == Some(enzimos_shell::ai_components::Automatic::Failed) =>
                {
                    "ai-component-automatic-failed"
                }
                (None, false, _) => "ai-component-available",
                (None, true, false) => "ai-component-no-hardware",
                (None, true, true) if component.driver_ready == Some(false) => {
                    "ai-component-driver-unavailable"
                }
                (None, true, true) if !component.removable => "ai-component-shared",
                (None, true, true) => match state
                    .inference()
                    .and_then(|inference| inference.acceleration_hardware.get(&component.unit))
                    .map(String::as_str)
                {
                    Some("compiler-unavailable") => "ai-component-compiler-unavailable",
                    Some("runtime-unavailable") => "ai-component-runtime-unavailable",
                    Some("undetected-by-runtime") => "ai-component-checking",
                    _ => "ai-component-installed",
                },
            };
            let detail = if detail == "ai-component-available" {
                component.available_detail()
            } else {
                tr(detail).to_owned()
            };
            let mut row = settings_row(component.title())
                .subtitle(detail)
                .subtitle_wrap(true);
            if !installed || component.removable {
                let label = if installed {
                    tr("shell-remove").to_owned()
                } else if component.automatic
                    == Some(enzimos_shell::ai_components::Automatic::Failed)
                {
                    tr("ai-component-retry").to_owned()
                } else {
                    tr("shell-install").to_owned()
                };
                row = row.control(
                    enz_button(
                        label,
                        send(Message::ComponentChange(
                            component.package.clone(),
                            !installed,
                        )),
                    )
                    .kind(ButtonKind::Secondary)
                    .enabled(
                        status.available
                            && !state.components_stale
                            && self.controls_live()
                            && state.component_job.is_none(),
                    ),
                );
            }
            rows = rows.push(row.into_element());
        }
        if let (Some((package, install)), Some(plan)) =
            (&state.component_job, &state.component_plan)
        {
            let field = if *install { "packages" } else { "removals" };
            if let Some(details) = enzimos_shell::ai_components::package_details(plan, field) {
                let count = enzimos_shell::ai_components::package_count(plan, field) as i64;
                let size = status
                    .components
                    .iter()
                    .find(|component| &component.package == package)
                    .map_or(0, |component| component.installed_mib);
                let summary = if *install {
                    tr!("ai-component-review-install", "count" => count, "size" => size.to_string())
                } else {
                    tr!("ai-component-review-uninstall", "count" => count, "size" => size.to_string())
                };
                let (confirm, kind) = if *install {
                    (tr("shell-install"), ButtonKind::Accent)
                } else {
                    (tr("shell-remove"), ButtonKind::Destructive)
                };
                rows = rows.push(
                    settings_row(summary)
                        .control(
                            iced::widget::row![
                                enz_button(tr("shell-cancel"), send(Message::ComponentCancel))
                                    .kind(ButtonKind::Secondary),
                                enz_button(confirm, send(Message::ComponentConfirm))
                                    .kind(kind)
                                    .enabled(!state.components_stale && self.controls_live()),
                            ]
                            .spacing(8),
                        )
                        .into_element(),
                );
                let tokens = crate::settings_app::settings_row_tokens();
                let mut details_column = iced::widget::column![
                    enzui_widgets::disclosure::enz_disclosure(
                        tr("shell-details"),
                        state.component_details,
                        |open| send(Message::ComponentDetails(open)),
                    )
                    .id_prefix("ai-component-details")
                    .into_element()
                ]
                .spacing(2);
                if state.component_details {
                    details_column = details_column.push(
                        iced::widget::container(
                            enzui_widgets::text::enz_text(details)
                                .size(enzui_widgets::text::TextSize::Footnote)
                                .muted_on(self.tokens().palette.surface)
                                .wrap(true)
                                .into_element(),
                        )
                        .padding(iced::Padding::ZERO.left(28.0).bottom(6.0)),
                    );
                }
                rows = rows.push(
                    iced::widget::container(details_column)
                        .padding(iced::Padding::ZERO.left(tokens.padding_x - 4.0).right(12.0)),
                );
            }
        }
        if let Some(error) = &state.component_error {
            rows = rows.push(
                settings_row(tr("ai-component-error-title"))
                    .subtitle(error.clone())
                    .subtitle_wrap(true)
                    .icon("triangle-alert")
                    .into_element(),
            );
        }
        rows
    }

    fn thread_row<'a>(&self, mut rows: Rows<'a>, inference: &Inference) -> Rows<'a> {
        let p = &inference.preferences;
        let live = inference.persistent && !self.local_ai.model_busy() && self.controls_live();
        let threads: [Option<u8>; 3] = [None, Some(1), Some(2)];
        rows = rows.push(self.choice(
            "ai/threads",
            tr("shell-processor-threads"),
            tr("shell-how-much-of-the-processor-a-request-may-use").to_owned(),
            "ai-threads",
            vec![
                tr("shell-automatic").to_owned(),
                enzimos_shell::i18n::count("processor-thread-count", 1),
                enzimos_shell::i18n::count("processor-thread-count", 2),
            ],
            threads.iter().position(|t| *t == p.cpu_threads),
            live,
            move |index| {
                threads
                    .get(index)
                    .map(|t| Message::Set(Change::CpuThreads(*t)))
            },
        ));
        if !inference.persistent {
            rows = rows.push(self.caption_row_text(Failure::ReadOnly.message(Service::Inference)));
        }
        rows
    }

    fn services_card<'a>(&'a self, services: &[AiService]) -> Element<'a, ParentMessage> {
        let state = &self.local_ai;
        let mut rows = column![].spacing(2);
        if self.model_import_offered() {
            rows = rows.push(
                self.mark_setting(
                    "ai/local-ai-enable",
                    settings_row(tr("shell-model-enable-local"))
                        .icon("cpu")
                        .subtitle(tr("ai-enable-local-detail"))
                        .subtitle_wrap(true)
                        .switch(state.enabled, |enabled| send(Message::SetEnabled(enabled)))
                        .enabled(!state.model_busy() && self.controls_live())
                        .into_element(),
                ),
            );
        }
        if let Some(row) = self.recommended_row() {
            rows = rows.push(row);
        }
        match &state.inference {
            None => {
                rows = rows.push(
                    settings_row(tr("shell-checking"))
                        .enabled(false)
                        .into_element(),
                );
            }
            Some(Err(failure)) if state.enabled && state.control.is_none() => {
                let (title, subtitle) = match failure {
                    Failure::Unavailable => (
                        tr("shell-not-running"),
                        tr("shell-the-on-device-ai-service-runs-for-this-login-once-enzimos-provides-a-model").to_owned(),
                    ),
                    other => (tr("shell-not-available"), other.message(Service::Inference)),
                };
                rows = rows.push(
                    settings_row(title)
                        .subtitle(subtitle)
                        .subtitle_wrap(true)
                        .icon("triangle-alert")
                        .into_element(),
                );
            }
            _ => {}
        }
        rows = rows.push(self.mark_setting("ai/services", column![].spacing(0)));
        for service in services {
            rows = rows.push(self.service_row(service));
        }
        if self.model_import_offered() {
            rows = rows.push(self.add_model_row());
        }
        if state.enabled
            && let Some(inference) = state.inference()
        {
            rows = self.loaded_row(rows, inference);
        }
        if !(state.enabled && (state.control.is_some() || state.inference().is_some())) {
            rows = self.component_rows(rows);
        }
        if state.enabled {
            if let Some(snapshot) = &state.control {
                rows = self.control_runtime_rows(rows, &snapshot.memory);
                if let Some(inference) = state.inference() {
                    rows = self.thread_row(rows, inference);
                }
            } else if let Some(inference) = state.inference() {
                rows = self.runtime_rows(rows, inference);
            }
        }
        if let Some(notice) = self.local_ai_notice(Service::Inference) {
            rows = rows.push(notice);
        }
        self.section_card_for("ai/services", rows)
            .title(tr("ai-services-title"))
            .description(tr("ai-services-description"))
            .into_element()
    }

    /// One download for every feature without a model. It appears when more
    /// than a few features need one, and stays while that download runs or
    /// after it stopped short.
    fn recommended_row<'a>(&self) -> Option<Element<'a, ParentMessage>> {
        use super::model_downloads::Phase;
        use enzimos_shell::ai_recommended::{self, BATCH};
        let state = &self.local_ai;
        if !state.enabled {
            return None;
        }
        let plan = &state.recommended;
        let batch = state
            .downloads
            .iter()
            .find(|reading| reading.model == BATCH);
        if let Some(reading) = batch.filter(|reading| reading.pending()) {
            let (done, total) = match reading.phase {
                Phase::Downloading { done, total } => (done, total),
                _ => (0, plan.bytes()),
            };
            let progress = iced::widget::row![
                iced::widget::container(
                    enzui_widgets::progress_bar::enz_progress_bar(reading.fraction())
                        .bar_height(4.0)
                        .into_element(),
                )
                .width(140),
                enz_button(
                    tr("shell-cancel"),
                    send(Message::CancelDownload(BATCH.to_owned())),
                )
                .id("ai-download-recommended".into())
                .kind(ButtonKind::Secondary)
                .enabled(self.controls_live())
                .into_element(),
            ]
            .spacing(12)
            .align_y(iced::Alignment::Center);
            return Some(
                settings_row(tr("ai-recommended-downloading"))
                    .icon("download")
                    .subtitle(tr!("ai-recommended-progress",
                        "done" => ai_recommended::size(done),
                        "total" => ai_recommended::size(total)))
                    .control(progress)
                    .into_element(),
            );
        }
        let stopped =
            batch.filter(|reading| matches!(reading.phase, Phase::Failed(_) | Phase::Cancelled));
        let retry = stopped.is_some() || (plan.retry_welcome && batch.is_none());
        if plan.items.is_empty() || (!plan.worth_offering() && !retry) {
            return None;
        }
        let detail = tr!("ai-recommended-detail",
            "count" => plan.features().len(),
            "size" => ai_recommended::size(plan.bytes()));
        let subtitle = match stopped.map(|reading| &reading.phase) {
            Some(Phase::Failed(reason)) => {
                tr!("ai-recommended-failed", "reason" => reason.clone()) + "\n" + &detail
            }
            _ => detail,
        };
        Some(
            settings_row(tr("ai-recommended-title"))
                .icon("download")
                .subtitle(subtitle)
                .subtitle_wrap(true)
                .control(
                    enz_button(
                        tr(if retry {
                            "shell-retry"
                        } else {
                            "ai-recommended-download"
                        }),
                        send(Message::FetchRecommended),
                    )
                    .id("ai-download-recommended".into())
                    .kind(ButtonKind::Accent)
                    .enabled(!state.model_busy() && self.controls_live())
                    .into_element(),
                )
                .into_element(),
        )
    }

    fn loaded_row<'a>(&self, rows: Rows<'a>, inference: &Inference) -> Rows<'a> {
        let (title, mut details) = match &inference.loaded_model {
            Some(model) => (
                tr!("shell-model-loaded", "arg0" => self.model_title(model).to_owned()),
                Vec::new(),
            ),
            None => (
                tr("shell-model-standby").to_owned(),
                vec![tr("shell-no-model-loaded-one-loads-when-something-asks").to_owned()],
            ),
        };
        if let Some(backend) = &inference.backend {
            details.push(tr!("shell-on-2", "arg0" => runtime_title(backend)));
        }
        if inference.jobs > 0 {
            details.push(enzimos_shell::i18n::count(
                "amount-requests-running",
                inference.jobs,
            ));
        }
        if let Some(peak) = inference.peak_rss_mib {
            details.push(tr!("shell-used-up-to-mb", "arg0" => peak.to_string()));
        }
        let mut rows = rows.push(
            settings_row(title)
                .subtitle(details.join(" · "))
                .subtitle_wrap(true)
                .icon("activity")
                .into_element(),
        );
        if let Some(failure) = &inference.failure {
            rows = rows.push(
                settings_row(tr("shell-the-last-request-failed"))
                    .subtitle(failure.clone())
                    .subtitle_wrap(true)
                    .icon("triangle-alert")
                    .into_element(),
            );
        }
        rows
    }

    fn add_model_row<'a>(&self) -> Element<'a, ParentMessage> {
        let state = &self.local_ai;
        let enabled = !state.model_busy() && self.controls_live();
        let buttons = iced::widget::row![
            enz_button(
                tr("ai-add-model-file-button"),
                ParentMessage::FileChooser(super::super::settings_file_chooser::Message::OpenModel),
            )
            .id("local-ai-model-import".into())
            .kind(ButtonKind::Secondary)
            .enabled(enabled)
            .into_element(),
            enz_button(
                tr("ai-add-model-folder-button"),
                ParentMessage::FileChooser(
                    super::super::settings_file_chooser::Message::OpenModelFolder,
                ),
            )
            .id("local-ai-speech-import".into())
            .kind(ButtonKind::Secondary)
            .enabled(enabled)
            .into_element(),
        ]
        .spacing(6);
        let target: Element<'_, ParentMessage> = settings_row(tr("ai-add-model-file"))
            .subtitle(tr("ai-add-model-file-detail"))
            .subtitle_wrap(true)
            .icon("package")
            .control(buttons)
            .into_element();
        self.mark_setting(
            "ai/add-model",
            enzui_widgets::file_drop::enz_file_drop_target_with_receipt(target, |drop| {
                send(Message::Dropped(drop))
            })
            .enabled(enabled && state.native_drop.is_none())
            .copy_only(true)
            .key("local-ai-model-import"),
        )
    }

    /// The graphics card GPU runtimes use, offered when there is more than one.
    fn gpu_row<'a>(&self, inference: &local_ai::Inference) -> Option<Element<'a, ParentMessage>> {
        let (choices, names): (Vec<_>, Vec<_>) = gpu_choices(&inference.gpus).into_iter().unzip();
        if choices.is_empty() {
            return None;
        }
        let selected = choices
            .iter()
            .position(|choice| *choice == inference.preferences.gpu_device);
        let live = inference.persistent && !self.local_ai.model_busy() && self.controls_live();
        Some(self.choice(
            "",
            tr("ai-gpu"),
            tr("ai-gpu-detail").to_owned(),
            "ai-gpu",
            names,
            selected,
            live,
            move |index| {
                choices
                    .get(index)
                    .map(|choice| Message::Set(Change::GpuDevice(choice.clone())))
            },
        ))
    }

    fn service_runtime_row<'a>(&self, service: &AiService) -> Option<Element<'a, ParentMessage>> {
        let id = service.id;
        let use_control = self
            .local_ai
            .control
            .as_ref()
            .is_some_and(|snapshot| id != ServiceId::Writing || snapshot.independent_writing);
        if service.runtimes.is_empty() {
            return None;
        }
        let follows = self.processing_unit_offered() && service.runtimes.len() > 1;
        let mut subtitle = String::new();
        if follows {
            subtitle.push_str(tr("ai-runtime-follows-detail"));
        } else if service.runtimes.len() == 1 {
            subtitle.push_str(
                &tr!("ai-runtime-only", "runtime" => runtime_title(&service.runtimes[0])),
            );
        } else if service.id == ServiceId::Writing {
            subtitle.push_str(tr(
                "shell-automatic-picks-the-qualified-one-for-this-computer",
            ));
            if !subtitle.ends_with('.') {
                subtitle.push('.');
            }
        } else {
            subtitle.push_str(tr("ai-runtime-detail"));
        }
        for other in &service.runtime_shared_with {
            subtitle.push(' ');
            subtitle
                .push_str(&tr!("ai-runtime-shared", "service" => tr(other.title_key()).to_owned()));
        }
        let runtimes = service.runtimes.clone();
        let live = (use_control
            || (id != ServiceId::Transcription
                && self
                    .local_ai
                    .inference()
                    .is_some_and(|inference| inference.persistent)))
            && !self.local_ai.model_busy()
            && self.controls_live()
            && runtimes.len() > 1;
        Some(
            self.choice(
                "",
                tr("ai-runtime"),
                subtitle,
                match service.id {
                    ServiceId::Writing => "ai-runtime-writing-tools",
                    ServiceId::Transcription => "ai-runtime-transcription",
                    ServiceId::Chat => "ai-runtime-chat",
                    _ => service.id.key(),
                },
                runtimes
                    .iter()
                    .map(|r| {
                        if follows && r == "auto" {
                            tr("ai-runtime-follows").to_owned()
                        } else {
                            runtime_title(r)
                        }
                    })
                    .collect(),
                runtimes.iter().position(|r| *r == service.runtime),
                live,
                move |index| {
                    runtimes.get(index).and_then(|runtime| {
                        if use_control {
                            Some(Message::Control(ControlChange::Runtime(
                                id,
                                runtime.clone(),
                            )))
                        } else if id != ServiceId::Transcription {
                            Some(Message::Set(Change::Backend(runtime.clone())))
                        } else {
                            None
                        }
                    })
                },
            ),
        )
    }

    fn service_unavailable_row<'a>(
        &self,
        service: &AiService,
    ) -> Option<Element<'a, ParentMessage>> {
        // An updated Settings is refused by the AI service until it restarts.
        if service.availability == Availability::NeedsUpdate
            && enzimos_shell::system_settings::live_updates::executable_replaced()
        {
            return Some(
                settings_row(tr("shell-settings-updated-title"))
                    .subtitle(tr("ai-restart-settings-detail"))
                    .subtitle_wrap(true)
                    .icon("refresh-cw")
                    .action(tr("shell-settings-restart"), send(Message::RestartSettings))
                    .into_element(),
            );
        }
        let (title, detail, icon) = match service.availability {
            Availability::NeedsUpdate => (
                "ai-needs-update-title",
                "ai-needs-update-detail",
                "download",
            ),
            Availability::Off => ("ai-local-off-title", "ai-local-off-detail", "power"),
            Availability::Unsupported => (
                "ai-status-unsupported",
                "ai-unsupported-detail",
                "triangle-alert",
            ),
            _ => return None,
        };
        Some(
            settings_row(tr(title))
                .subtitle(tr(detail))
                .subtitle_wrap(true)
                .icon(icon)
                .into_element(),
        )
    }

    fn local_only_row<'a>(&self) -> Element<'a, ParentMessage> {
        settings_row(tr("ai-where-it-runs"))
            .subtitle(tr("ai-local-only"))
            .subtitle_wrap(true)
            .icon("shield-check")
            .into_element()
    }

    fn chat_section<'a>(&'a self, service: &AiService) -> Element<'a, ParentMessage> {
        let state = &self.local_ai;
        let mut rows = self.assistant_provider_rows();
        match self.assistant_provider() {
            Some(provider) if provider != "local" => rows = rows.push(self.cloud_notice_row()),
            Some(_) => {}
            None => rows = rows.push(self.local_only_row()),
        }
        if let Some(row) = self.service_unavailable_row(service) {
            rows = rows.push(row);
        }
        if let Some(inference) = state.inference()
            && state.enabled
        {
            let p = &inference.preferences;
            let live = inference.persistent && !state.model_busy() && self.controls_live();
            if !inference.models.is_empty() {
                let models = inference.models.clone();
                let has_control = state.control.is_some();
                rows = rows.push(
                    self.choice(
                        "ai/default-text-model",
                        tr("shell-model-default-text"),
                        tr("shell-used-when-an-app-or-the-assistant-does-not-ask-for-one")
                            .to_owned(),
                        "local-ai-model",
                        models
                            .iter()
                            .map(|m| self.model_title(m).to_owned())
                            .collect(),
                        models.iter().position(|m| *m == p.default_model),
                        live,
                        move |index| {
                            models.get(index).cloned().map(|model| {
                                if has_control {
                                    Message::Control(ControlChange::Select(ServiceId::Chat, model))
                                } else {
                                    Message::Set(Change::DefaultModel(model))
                                }
                            })
                        },
                    ),
                );
            }
            let limits = inference.default_limits;
            // A service that does not report the model's limits accepts at
            // most 8192 tokens.
            let offered = local_ai::CONTEXT_CHOICES
                .into_iter()
                .filter(|tokens| match limits {
                    Some(limits) => {
                        u64::from(*tokens) <= limits.max_context
                            && limits.fits(*tokens, p.memory_mib)
                    }
                    None => *tokens <= 8192,
                })
                .collect::<Vec<_>>();
            let context = std::iter::once(None)
                .chain(
                    super::presets(p.context.unwrap_or(8192), &offered)
                        .into_iter()
                        .map(Some),
                )
                .collect::<Vec<_>>();
            rows = rows.push(self.choice(
                "ai/context",
                tr("shell-context-length"),
                tr("shell-how-much-text-a-request-can-carry-longer-uses-more-memory").to_owned(),
                "local-ai-context",
                context
                    .iter()
                    .map(|c| match (c, inference.default_context) {
                        (Some(tokens), _) => match limits {
                            Some(limits) => tr!(
                                "shell-tokens-memory",
                                "tokens" => tokens.to_string(),
                                "memory" => gigabytes(limits.cache_mib(*tokens))
                            ),
                            None => tr!("shell-tokens", "arg0" => tokens.to_string()),
                        },
                        (None, Some(tokens)) if p.context.is_none() => {
                            tr!("shell-assistant-automatic-context", "tokens" => tokens.to_string())
                        }
                        (None, _) => tr("shell-automatic").to_owned(),
                    })
                    .collect(),
                context.iter().position(|c| *c == p.context),
                live,
                move |index| context.get(index).copied().map(|c| Message::Set(Change::Context(c))),
            ));
            if let Some(row) = self.service_runtime_row(service) {
                rows = rows.push(row);
            }
            if let Some(row) = self.gpu_row(inference) {
                rows = rows.push(row);
            }
            rows = rows.push(self.sub_heading(tr("ai-models-title")));
            rows = self.benchmark_rows(rows, &inference.models, false);
        }
        if state.enabled {
            rows = self.available_model_rows(rows, false, "local-ai-model-fetch");
            rows = self.accelerator_rows(rows, service);
            rows = self.catalog_retry_row(rows);
        }
        self.section_card_for("ai/chat", rows)
            .title(tr("ai-service-chat"))
            .description(tr("ai-service-chat-summary"))
            .into_element()
    }

    fn catalog_retry_row<'a>(&self, rows: Rows<'a>) -> Rows<'a> {
        let state = &self.local_ai;
        if state.offers.iter().any(|offer| !offer.added) {
            return rows;
        }
        rows.push(
            settings_row(tr("shell-model-catalog"))
                .subtitle(tr("shell-model-catalog-network"))
                .subtitle_wrap(true)
                .control(
                    enz_button(tr("shell-retry"), send(Message::RefreshCatalog))
                        .id("local-ai-catalog-retry".into())
                        .kind(ButtonKind::Secondary)
                        .enabled(self.controls_live() && !state.model_busy())
                        .into_element(),
                )
                .into_element(),
        )
    }

    fn writing_section<'a>(&'a self, service: &AiService) -> Element<'a, ParentMessage> {
        let state = &self.local_ai;
        let mut rows = column![
            self.mark_setting(
                "ai/writing-tools",
                settings_row(tr("writing-enabled"))
                    .switch(state.writing.enabled, |enabled| send(
                        Message::WritingEnabled(enabled)
                    ))
                    .enabled(self.controls_live())
                    .into_element()
            ),
            self.mark_setting(
                "ai/writing-shortcut",
                settings_row(tr("writing-shortcut"))
                    .control(
                        enz_button(
                            tr("writing-shortcut-edit"),
                            ParentMessage::Reveal("keyboard/shortcut-writing-tools")
                        )
                        .kind(ButtonKind::Secondary)
                        .enabled(self.controls_live())
                        .id("writing-shortcut-edit".into())
                        .into_element()
                    )
                    .into_element(),
            ),
        ]
        .spacing(2);
        let independent = state
            .control
            .as_ref()
            .is_some_and(|snapshot| snapshot.independent_writing);
        if !independent {
            rows = rows.push(self.writing_model_row());
        }
        if let Some(row) = self.service_unavailable_row(service) {
            rows = rows.push(row);
        } else {
            rows = rows.push(self.local_only_row());
            if state.enabled {
                if independent {
                    rows = self.control_model_rows(rows, service);
                } else if matches!(
                    service.availability,
                    Availability::NotInstalled | Availability::Downloading(_)
                ) {
                    rows = rows.push(
                        settings_row(tr("ai-status-no-model"))
                            .subtitle(tr("writing-needs-model"))
                            .subtitle_wrap(true)
                            .icon("download")
                            .into_element(),
                    );
                    rows = self.available_model_rows(rows, false, "writing-model-fetch");
                } else if let Some(row) = self.service_runtime_row(service) {
                    rows = rows.push(row);
                }
            }
        }
        if let Some(error) = &state.writing_error {
            rows = rows.push(self.caption_row_text(error.clone()));
        }
        self.section_card_for("ai/writing-tools", rows)
            .title(tr("writing-tools"))
            .description(tr("writing-settings-description"))
            .into_element()
    }

    fn voice_section<'a>(&'a self, service: &AiService) -> Element<'a, ParentMessage> {
        let state = &self.local_ai;
        let live = state.enabled && !state.model_busy() && self.controls_live();
        let mut rows = column![
            self.mark_setting(
                "ai/voice-typing",
                settings_row(tr("shell-ai-dictation-shortcut"))
                    .subtitle(tr("shell-model-voice-description"))
                    .subtitle_wrap(true)
                    .control(
                        enz_button(
                            tr("shell-shortcuts"),
                            ParentMessage::Reveal("keyboard/shortcut-dictation"),
                        )
                        .id("dictation-shortcuts".into())
                        .kind(ButtonKind::Secondary)
                        .enabled(self.controls_live())
                        .into_element(),
                    )
                    .into_element(),
            )
        ]
        .spacing(2);
        if let Some(row) = self.service_unavailable_row(service) {
            rows = rows.push(row);
        } else {
            rows = rows.push(self.local_only_row());
        }
        let streaming_installed = local_ai::streaming_speech_installed();
        let streaming_ready = streaming_installed
            && (state
                .offers
                .iter()
                .filter(|offer| offer.streaming && offer.added)
                .count()
                == 2
                || (state.offers.iter().all(|offer| !offer.streaming)
                    && local_ai::streaming_speech_ready()));
        let streaming_active = streaming_ready && state.streaming_enabled;
        if let Some(inference) = state.inference()
            && state.enabled
        {
            let voice = inference.voice_model();
            let mut choices: Vec<(Option<String>, String)> = Vec::new();
            if streaming_ready {
                choices.push((
                    None,
                    format!(
                        "{} — {}",
                        tr("shell-dictation-kroko-title"),
                        tr("shell-dictation-mode-streaming")
                    ),
                ));
            }
            for id in &inference.speech_models {
                choices.push((
                    Some(id.clone()),
                    format!(
                        "{} — {}",
                        self.model_title(id),
                        tr("shell-dictation-mode-accurate")
                    ),
                ));
            }
            let selected = if streaming_active {
                Some(0)
            } else {
                voice.and_then(|active| {
                    choices
                        .iter()
                        .position(|(id, _)| id.as_deref() == Some(active))
                })
            };
            let subtitle = if streaming_active {
                tr("shell-dictation-active-streaming").to_owned()
            } else if voice.is_some() {
                tr("shell-dictation-active-accurate").to_owned()
            } else {
                tr("shell-model-voice-choose").to_owned()
            };
            let mut row = settings_row(tr("shell-speech-model"))
                .subtitle(subtitle)
                .subtitle_wrap(true)
                .icon("mic");
            if !choices.is_empty() {
                let ids: Vec<Option<String>> = choices.iter().map(|(id, _)| id.clone()).collect();
                let labels: Vec<String> = choices.into_iter().map(|(_, label)| label).collect();
                row = row.control(
                    enz_combo_box("", labels, None, |_| ParentMessage::Noop)
                        .id("local-ai-speech-model".into())
                        .aria_label(tr("shell-speech-model"))
                        .on_select_index(move |index| match ids.get(index) {
                            Some(None) => send(Message::StreamingSpeech(true)),
                            Some(Some(id)) => send(Message::SelectVoiceModel(id.clone())),
                            None => ParentMessage::Noop,
                        })
                        .selected_index(selected)
                        .enabled(live)
                        .width(260)
                        .into_element(),
                );
            }
            rows = rows.push(self.mark_setting("ai/speech-model", row.into_element()));
            if streaming_active {
                let cpu = runtime_title("cpu");
                rows = rows.push(self.choice(
                    "",
                    tr("ai-runtime"),
                    tr!("ai-runtime-only", "runtime" => cpu.clone()),
                    "ai-runtime-transcription",
                    vec![cpu],
                    Some(0),
                    false,
                    |_| None,
                ));
            } else if let Some(row) = self.service_runtime_row(service) {
                rows = rows.push(row);
            }
            rows = rows.push(self.sub_heading(tr("ai-models-title")));
            if streaming_installed {
                let kroko_offer = state
                    .offers
                    .iter()
                    .find(|offer| offer.id == local_ai::STREAMING_ASSETS[0]);
                let kroko_download = state.downloads.iter().find(|d| {
                    local_ai::STREAMING_ASSETS.contains(&d.model.as_str()) && d.pending()
                });
                let status = if let Some(reading) = kroko_download {
                    reading.label()
                } else if streaming_active {
                    format!(
                        "{} · {}",
                        tr("shell-dictation-streaming-detail"),
                        tr("shell-dictation-active-badge")
                    )
                } else if streaming_ready {
                    format!(
                        "{} · {}",
                        tr("shell-dictation-streaming-detail"),
                        tr("shell-model-installed")
                    )
                } else {
                    tr("shell-dictation-streaming-download-description").to_owned()
                };
                let mut kroko_row = settings_row(tr("shell-dictation-kroko-title"))
                    .subtitle(status)
                    .subtitle_wrap(true)
                    .icon("mic");
                if let Some(reading) = kroko_download {
                    kroko_row = kroko_row.control(
                        enz_button(
                            tr("shell-cancel"),
                            send(Message::CancelDownload(reading.model.clone())),
                        )
                        .id("streaming-speech-cancel".into())
                        .kind(ButtonKind::Secondary)
                        .enabled(self.controls_live())
                        .into_element(),
                    );
                } else if streaming_ready {
                    if kroko_offer.is_some_and(|offer| offer.removable) {
                        kroko_row = kroko_row.control(
                            enz_button(
                                tr("shell-remove"),
                                send(Message::RemoveModel(
                                    local_ai::STREAMING_ASSETS[0].to_owned(),
                                )),
                            )
                            .id("local-ai-model-remove-kroko-en-streaming".into())
                            .kind(ButtonKind::Secondary)
                            .enabled(live)
                            .into_element(),
                        );
                    }
                } else {
                    kroko_row = kroko_row.control(
                        enz_button(tr("shell-download"), send(Message::StreamingSpeech(true)))
                            .id("streaming-speech-download".into())
                            .kind(ButtonKind::Secondary)
                            .enabled(live)
                            .into_element(),
                    );
                }
                rows =
                    rows.push(self.mark_setting("ai/streaming-speech", kroko_row.into_element()));
            }
            rows = self.benchmark_rows(rows, &inference.speech_models, true);
        }
        if state.enabled {
            rows = self.available_model_rows(rows, true, "local-ai-model-fetch");
            rows = self.accelerator_rows(rows, service);
        }
        self.section_card_for("ai/voice-typing", rows)
            .title(tr("ai-service-transcription"))
            .description(tr("ai-service-transcription-summary"))
            .into_element()
    }

    fn accelerator_rows<'a>(&self, mut rows: Rows<'a>, service: &AiService) -> Rows<'a> {
        let live = self.controls_live() && !self.local_ai.model_busy();
        for model in service
            .models
            .iter()
            .filter(|model| model.accelerator_bundle)
        {
            let mut row = settings_row(model.title.clone()).icon("gpu");
            let action = if model.removable {
                Some((tr("shell-remove"), ControlChange::Remove(model.id.clone())))
            } else if model.needs_runtime {
                row = row.subtitle(tr("ai-openvino-runtime-required"));
                None
            } else {
                row = row.subtitle(model.size.clone().unwrap_or_default());
                Some((
                    tr("shell-download"),
                    ControlChange::Install(model.id.clone()),
                ))
            };
            if let Some((name, action)) = action {
                row = row.control(
                    enz_button(name, send(Message::Control(action)))
                        .kind(ButtonKind::Secondary)
                        .enabled(live)
                        .into_element(),
                );
            }
            rows = rows.push(row.into_element());
        }
        rows
    }

    fn control_model_rows<'a>(&self, mut rows: Rows<'a>, service: &AiService) -> Rows<'a> {
        let live = self.controls_live() && !self.local_ai.model_busy();
        if let Some(row) = self.service_runtime_row(service) {
            rows = rows.push(row);
        }
        let installed = service
            .installed()
            .map(|model| (model.id.clone(), model.title.clone()))
            .collect::<Vec<_>>();
        let id = service.id;
        if !installed.is_empty() {
            rows = rows.push(
                self.choice(
                    "",
                    tr("ai-current-model"),
                    String::new(),
                    service.id.section_route(),
                    installed.iter().map(|(_, title)| title.clone()).collect(),
                    installed
                        .iter()
                        .position(|(id, _)| Some(id) == service.model.as_ref()),
                    live,
                    move |index| {
                        installed.get(index).map(|(model, _)| {
                            Message::Control(ControlChange::Select(id, model.clone()))
                        })
                    },
                ),
            );
        }
        for model in &service.models {
            let mut row = settings_row(model.title.clone()).icon(service.id.icon());
            let mut details = model
                .description
                .iter()
                .chain(model.size.iter())
                .cloned()
                .collect::<Vec<_>>();
            let mut table = None;
            if model.installed {
                if model.removable {
                    row = row.control(
                        enz_button(
                            tr("shell-remove"),
                            send(Message::Control(ControlChange::Remove(model.id.clone()))),
                        )
                        .kind(ButtonKind::Secondary)
                        .enabled(live)
                        .into_element(),
                    );
                }
                let mut runtimes = service
                    .runtimes
                    .iter()
                    .filter(|runtime| runtime.as_str() != "auto")
                    .cloned()
                    .collect::<Vec<_>>();
                if runtimes.is_empty() {
                    runtimes.push(service.runtime.clone());
                }
                table = Some(self.benchmark_table(service.id, &model.id, &runtimes));
            } else if let Some((downloading, percent)) = &self.local_ai.control_download
                && model.id == *downloading
            {
                details.push(availability_text(&Availability::Downloading(*percent)));
            } else if !model.needs_runtime {
                row = row.control(
                    enz_button(
                        tr("shell-download"),
                        send(Message::Control(ControlChange::Install(model.id.clone()))),
                    )
                    .kind(ButtonKind::Secondary)
                    .enabled(live)
                    .into_element(),
                );
            }
            rows = rows.push(
                row.subtitle(details.join("\n"))
                    .subtitle_wrap(true)
                    .into_element(),
            );
            if let Some(table) = table {
                rows = rows.push(table);
            }
        }
        rows
    }

    fn other_service_section<'a>(&self, service: &AiService) -> Element<'a, ParentMessage> {
        let mut rows = column![].spacing(2);
        if let Some(row) = self.service_unavailable_row(service) {
            rows = rows.push(row);
        }
        if service.availability != Availability::NeedsUpdate {
            rows = rows.push(self.local_only_row());
        }
        if self.local_ai.enabled {
            rows = self.control_model_rows(rows, service);
            if service.id == ServiceId::Translation
                && let Some(test) = self.translation_test_rows()
            {
                rows = rows.push(test);
            }
        }
        self.section_card_for(service.id.section_route(), rows)
            .title(tr(service.id.title_key()))
            .description(tr(service.id.summary_key()))
            .into_element()
    }

    pub(super) fn cloud_notice_row<'a>(&self) -> Element<'a, ParentMessage> {
        settings_row(tr("ai-cloud-notice-title"))
            .subtitle(tr("ai-cloud-notice"))
            .subtitle_wrap(true)
            .icon("cloud-upload")
            .into_element()
    }

    fn cloud_card<'a>(&'a self) -> Element<'a, ParentMessage> {
        let state = &self.local_ai;
        let mut rows = column![self.cloud_notice_row()].spacing(2);
        match &state.gateway {
            None => {
                rows = rows.push(
                    settings_row(tr("shell-checking"))
                        .enabled(false)
                        .into_element(),
                );
            }
            Some(Err(failure)) => {
                let subtitle = match failure {
                    Failure::Unavailable => {
                        tr("shell-the-ai-provider-service-is-not-running-for-this-login").to_owned()
                    }
                    other => other.message(Service::Gateway),
                };
                rows = rows.push(
                    settings_row(tr("shell-not-running"))
                        .subtitle(subtitle)
                        .subtitle_wrap(true)
                        .icon("cloud")
                        .into_element(),
                );
            }
            Some(Ok(gateway)) => rows = rows.push(self.gateway_rows(gateway)),
        }
        if let Some(notice) = self.local_ai_notice(Service::Gateway) {
            rows = rows.push(notice);
        }
        self.section_card_for("ai/cloud", rows)
            .title(tr("ai-cloud-title"))
            .description(tr("ai-cloud-description"))
            .into_element()
    }

    /// Apps the person chose to always allow, each with a way to make it ask again.
    fn apps_card<'a>(&'a self) -> Element<'a, ParentMessage> {
        let grants = self
            .local_ai
            .control
            .as_ref()
            .map(|snapshot| snapshot.grants.as_slice())
            .unwrap_or_default();
        let mut rows = column![].spacing(2);
        if grants.is_empty() {
            rows = rows.push(
                settings_row(tr("ai-apps-none"))
                    .icon("shield-check")
                    .enabled(false)
                    .into_element(),
            );
        }
        for app in grants {
            let services = app
                .services
                .iter()
                .map(|service| tr(service.title_key()))
                .collect::<Vec<_>>()
                .join(", ");
            rows = rows.push(
                settings_row(app.name.clone().unwrap_or_else(|| app.app_id.clone()))
                    .subtitle(tr!("ai-apps-always-allowed", "arg0" => services))
                    .subtitle_wrap(true)
                    .icon("app-window")
                    .control(
                        enz_button(
                            tr("shell-remove"),
                            send(Message::RevokeApp(app.app_id.clone())),
                        )
                        .id(format!("ai-app-revoke-{}", app.app_id).into())
                        .kind(ButtonKind::Secondary)
                        .enabled(self.controls_live())
                        .into_element(),
                    )
                    .into_element(),
            );
        }
        self.section_card_for("ai/apps", rows)
            .title(tr("ai-apps-title"))
            .description(tr("ai-apps-description"))
            .into_element()
    }

    pub(crate) fn ai_page<'a>(&'a self, body: Rows<'a>) -> Rows<'a> {
        let services = self.ai_services();
        let mut body = body.push(self.services_card(&services));
        for service in &services {
            body = body.push(match service.id {
                ServiceId::Chat => self.chat_section(service),
                ServiceId::Writing => self.writing_section(service),
                ServiceId::Transcription => self.voice_section(service),
                _ => self.other_service_section(service),
            });
            if service.id == ServiceId::Chat {
                body = body.push(self.agent_accounts_card());
            }
        }
        body.push(self.apps_card()).push(self.cloud_card())
    }
}
