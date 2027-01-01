//! Settings › AI: what AI does for the person, one line each, and what those
//! features share. Every line opens a page of its own.

use super::{Message, send};
use crate::settings_app::{Message as ParentMessage, SettingsApp, settings_row};
use enzimos_shell::{
    ai_recommended::{self, BATCH},
    ai_services::{Availability, Service as AiService, ServiceId},
    i18n::tr,
    local_ai::{Failure, Service},
    tr,
};
use enzui_widgets::{
    button::{ButtonKind, enz_button},
    card::enz_card,
    icon::enz_icon,
    text::enz_text,
};
use iced::{
    Center, Element, Fill,
    widget::{Column, column, container, row},
};

/// One line of the main page and the services behind it.
struct Line {
    route: &'static str,
    title: &'static str,
    summary: &'static str,
    icon: &'static str,
    services: &'static [ServiceId],
}

const LINES: [Line; 7] = [
    Line {
        route: "ai/chat",
        title: "ai-chat-title",
        summary: "ai-service-chat-summary",
        icon: "message-circle",
        services: &[ServiceId::Chat],
    },
    Line {
        route: "ai/writing-tools",
        title: "ai-writing-title",
        summary: "ai-writing-summary",
        icon: "pencil-line",
        services: &[ServiceId::Writing],
    },
    Line {
        route: "ai/voice-typing",
        title: "ai-dictation-title",
        summary: "ai-dictation-summary",
        icon: "mic",
        services: &[ServiceId::Transcription],
    },
    Line {
        route: "ai/translation",
        title: "ai-service-translation",
        summary: "ai-translation-short",
        icon: "languages",
        services: &[ServiceId::Translation],
    },
    Line {
        route: "ai/photos",
        title: "ai-photos-title",
        summary: "ai-photos-summary",
        icon: "image",
        services: &PHOTOS,
    },
    Line {
        route: "ai/ocr",
        title: "ai-text-in-pictures-title",
        summary: "ai-text-in-pictures-summary",
        icon: "scan-text",
        services: &[ServiceId::Ocr],
    },
    Line {
        route: "ai/text-to-speech",
        title: "ai-read-aloud-title",
        summary: "ai-read-aloud-summary",
        icon: "volume-2",
        services: &[ServiceId::Speech],
    },
];

pub(super) const PHOTOS: [ServiceId; 4] = [
    ServiceId::Detection,
    ServiceId::ObjectSelection,
    ServiceId::Labels,
    ServiceId::BackgroundRemoval,
];

impl Line {
    /// The services whose download gives this line a model.
    fn downloads(&self) -> &'static [ServiceId] {
        match self.services {
            // Writing uses the model Chat runs on this computer.
            [ServiceId::Writing] => &[ServiceId::Chat],
            services => services,
        }
    }
}

impl SettingsApp {
    fn line_ready(&self, line: &Line, services: &[AiService]) -> bool {
        if line.services == [ServiceId::Transcription] && !self.local_ai.dictation {
            return false;
        }
        services.iter().any(|service| {
            line.services.contains(&service.id) && service.availability == Availability::Ready
        }) || line.services == [ServiceId::Transcription] && self.streaming_dictation()
    }

    /// Whether nothing here works yet, so each line offers its set-up.
    fn ai_is_new(&self, services: &[AiService]) -> bool {
        self.local_ai.enabled
            && !self.local_ai.recommended.items.is_empty()
            && !self.any_account()
            && !LINES.iter().any(|line| self.line_ready(line, services))
    }

    /// Which AI does it, or why it doesn't work.
    fn line_value(&self, line: &Line, services: &[AiService]) -> String {
        if line.services == [ServiceId::Chat]
            && let Some(provider) = self.assistant_provider().filter(|id| id != "local")
        {
            let title = self.provider_title(&provider);
            return self
                .chat_problem(&provider)
                .map_or_else(|| title.to_owned(), |state| format!("{title} · {state}"));
        }
        if line.services == [ServiceId::Writing] && !self.local_ai.writing.enabled {
            return tr("shell-off").to_owned();
        }
        if line.services == [ServiceId::Transcription] && !self.local_ai.dictation {
            return tr("shell-off").to_owned();
        }
        let mine = || {
            services
                .iter()
                .filter(|service| line.services.contains(&service.id))
                .map(|service| &service.availability)
        };
        let downloading =
            mine().find(|availability| matches!(availability, Availability::Downloading(_)));
        if self.line_ready(line, services) {
            // Several parts can stand behind one line, each with its own model.
            let whole = line.services.len() == 1
                || mine().all(|it| matches!(it, Availability::Ready | Availability::Unsupported));
            if whole {
                return tr("ai-this-computer").to_owned();
            }
            if downloading.is_none() {
                return tr("ai-partly-set-up").to_owned();
            }
        }
        let shown = downloading.or_else(|| mine().next());
        match shown {
            None | Some(Availability::NotInstalled) => tr("shell-not-set-up").to_owned(),
            Some(availability) => super::page::availability_text(availability),
        }
    }

    fn line_row(
        &self,
        line: &Line,
        services: &[AiService],
        new: bool,
    ) -> Element<'_, ParentMessage> {
        let open = ParentMessage::Section(line.route);
        let row = settings_row(tr(line.title)).icon(line.icon);
        if !new {
            return row
                .action(self.line_value(line, services), open)
                .id(format!("ai-line-{}", line.services[0].key()).into())
                .into_element();
        }
        let plan = &self.local_ai.recommended;
        let bytes: u64 = plan
            .items
            .iter()
            .filter(|item| line.downloads().contains(&item.service))
            .map(|item| item.bytes)
            .sum();
        let summary = tr(line.summary);
        let (label, message, subtitle) = match line.services {
            [ServiceId::Chat] => ("ai-choose", open, summary.to_owned()),
            _ if bytes == 0 => ("ai-line-open", open, summary.to_owned()),
            _ => (
                "shell-download",
                send(Message::FetchRecommended(line.downloads().to_vec())),
                format!("{summary} · {}", ai_recommended::size(bytes)),
            ),
        };
        row.subtitle(subtitle)
            .subtitle_wrap(true)
            .control(
                enz_button(tr(label), message)
                    .id(format!("ai-line-{}", line.services[0].key()).into())
                    .aria_label(format!("{}, {}", tr(label), tr(line.title)))
                    .kind(ButtonKind::Secondary)
                    .enabled(!self.local_ai.model_busy() && self.controls_live())
                    .into_element(),
            )
            .into_element()
    }

    /// One download for every feature without a model. It appears when more
    /// than a few features need one, and stays while that download runs or
    /// until a stopped one is retried.
    fn set_up_card(&self) -> Option<Element<'_, ParentMessage>> {
        use crate::settings_app::model_downloads::Phase;
        let state = &self.local_ai;
        if !state.enabled {
            return None;
        }
        let plan = &state.recommended;
        let batch = state.downloads.iter().find(|it| it.model == BATCH);
        let (title, detail, control) = if let Some(reading) = batch.filter(|it| it.pending()) {
            let (done, total) = match reading.phase {
                Phase::Downloading { done, total } => (done, total),
                _ => (0, plan.bytes()),
            };
            let progress = row![
                container(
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
            .align_y(Center);
            (
                tr("ai-set-up-downloading"),
                tr!("ai-recommended-progress",
                    "done" => ai_recommended::size(done),
                    "total" => ai_recommended::size(total)),
                progress.into(),
            )
        } else {
            // One job records its batch and each model in it.
            let parts: Vec<_> = batch
                .filter(|it| it.stopped())
                .into_iter()
                .flat_map(|batch| {
                    state.downloads.iter().filter(move |it| {
                        it.model != BATCH && (it.worker, it.start) == (batch.worker, batch.start)
                    })
                })
                .collect();
            let left: Vec<_> = plan
                .items
                .iter()
                .filter(|item| parts.iter().any(|it| it.stopped() && it.model == item.id))
                .collect();
            // It can also stop before it knows its models.
            let stopped = batch.filter(|it| it.stopped() && (parts.is_empty() || !left.is_empty()));
            let retry = !left.is_empty() || (plan.retry_welcome && batch.is_none());
            if plan.items.is_empty() || (!plan.worth_offering() && !retry && stopped.is_none()) {
                return None;
            }
            let mut features = plan.features();
            let mut bytes = plan.bytes();
            if !left.is_empty() {
                features.retain(|id| left.iter().any(|item| item.service == *id));
                bytes = plan
                    .items
                    .iter()
                    .filter(|item| features.contains(&item.service))
                    .map(|item| item.bytes)
                    .sum();
            }
            let names = LINES
                .iter()
                .filter(|line| line.downloads().iter().any(|id| features.contains(id)))
                .map(|line| tr(line.title))
                .collect::<Vec<_>>()
                .join(", ");
            let mut detail = tr!("ai-set-up-detail",
                "features" => names,
                "size" => ai_recommended::size(bytes));
            if let Some(Phase::Failed(reason)) = stopped.map(|it| &it.phase) {
                let failed = tr!("ai-recommended-failed", "reason" => reason.clone());
                detail = format!("{failed}\n{detail}");
            }
            (
                tr("ai-set-up-title"),
                detail,
                enz_button(
                    tr(if retry {
                        "shell-retry"
                    } else {
                        "shell-download"
                    }),
                    send(Message::FetchRecommended(if left.is_empty() {
                        Vec::new()
                    } else {
                        features
                    })),
                )
                .id("ai-download-recommended".into())
                .kind(ButtonKind::Accent)
                .enabled(!state.model_busy() && self.controls_live())
                .into_element(),
            )
        };
        let palette = self.tokens().palette;
        let tile = container(
            enz_icon("download")
                .size(24.0)
                .tint(palette.accent)
                .into_element(),
        )
        .center(48)
        .style(move |_| container::Style {
            background: Some(palette.accent_soft.into()),
            border: iced::Border {
                radius: 12.0.into(),
                ..Default::default()
            },
            ..Default::default()
        });
        Some(
            enz_card(
                row![
                    tile,
                    column![
                        enz_text(title)
                            .size_px(self.text_px(18.0))
                            .weight_rung(enzui_theme::WeightRung::Semibold)
                            .wrap(true)
                            .into_element(),
                        enz_text(detail)
                            .size_px(self.text_px(12.0))
                            .muted_on(palette.surface)
                            .wrap(true)
                            .into_element(),
                    ]
                    .spacing(4)
                    .width(Fill),
                    control,
                ]
                .spacing(16)
                .align_y(Center),
            )
            .padding(20)
            .into_element(),
        )
    }

    /// The main switch while it is off, and what keeps on-device AI from working.
    fn problem_card(&self) -> Option<Element<'_, ParentMessage>> {
        let state = &self.local_ai;
        let mut rows = column![].spacing(2);
        let mut any = false;
        if !state.enabled && self.model_import_offered() {
            rows = rows.push(self.local_ai_switch());
            any = true;
        }
        if let Some(Err(failure)) = &state.inference
            && state.enabled
            && state.control.is_none()
            && (*failure != Failure::Unavailable || state.offers.iter().any(|offer| offer.added))
        {
            rows = rows.push(self.inference_problem_row(failure));
            any = true;
        }
        if let Some(notice) = self.local_ai_notice(Service::Inference) {
            rows = rows.push(notice);
            any = true;
        }
        any.then(|| self.section_card(rows).into_element())
    }

    fn shared_card(&self, services: &[AiService]) -> Element<'_, ParentMessage> {
        let grants = self
            .local_ai
            .control
            .as_ref()
            .map(|snapshot| snapshot.grants.as_slice())
            .unwrap_or_default();
        let apps = if grants.is_empty() {
            tr("shell-none").to_owned()
        } else {
            grants
                .iter()
                .map(|app| app.name.as_deref().unwrap_or(&app.app_id))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let line = |icon, title, value: String, route| {
            settings_row(tr(title))
                .icon(icon)
                .action(value, ParentMessage::Section(route))
                .id(format!("{route}-open").into())
                .into_element()
        };
        self.section_card(
            column![
                line(
                    "user-round",
                    "ai-accounts-title",
                    self.accounts_summary(),
                    "ai/accounts"
                ),
                line(
                    "hard-drive",
                    "ai-space-title",
                    self.space_used(services),
                    "ai/space"
                ),
                line("app-window", "ai-apps-here-title", apps, "ai/apps"),
                line(
                    "sliders-horizontal",
                    "ai-advanced-title",
                    String::new(),
                    "ai/advanced"
                ),
            ]
            .spacing(2),
        )
        .title(tr("ai-shared-title"))
        .into_element()
    }

    pub(super) fn ai_main_page<'a>(
        &'a self,
        mut body: Column<'a, ParentMessage>,
        services: &[AiService],
    ) -> Column<'a, ParentMessage> {
        let new = self.ai_is_new(services);
        body = body.push(self.problem_card()).push(self.set_up_card());
        let mut rows = column![].spacing(2);
        if self.local_ai.inference.is_none() {
            rows = rows.push(
                settings_row(tr("shell-checking"))
                    .enabled(false)
                    .into_element(),
            );
        } else {
            if self.local_ai.enabled && self.local_ai.offers.is_empty() {
                rows = self.catalog_retry_row(rows);
            }
            for line in &LINES {
                rows = rows.push(self.line_row(line, services, new));
            }
        }
        body.push(
            self.section_card_for("ai/services", rows)
                .title(tr("ai-does-title"))
                .into_element(),
        )
        .push(self.shared_card(services))
    }
}
