//! The pages behind the features in Settings › AI: what each one needs on this
//! computer, the space all of them take, and how fast they run.

use super::{ControlChange, Message, page::availability_text, page::runtime_title, send};
use crate::settings_app::{Message as ParentMessage, SettingsApp, settings_row};
use enzimos_shell::{
    ai_recommended,
    ai_services::{Availability, Service as AiService, ServiceId},
    i18n::tr,
    local_ai, tr,
};
use enzui_widgets::button::{ButtonKind, enz_button};
use iced::{
    Element,
    widget::{Column, column},
};

type Rows<'a> = Column<'a, ParentMessage>;

/// A model that takes space on this computer.
struct Stored {
    id: String,
    title: String,
    used_by: Vec<ServiceId>,
    size: Option<String>,
    remove: Option<Message>,
}

/// The bytes in a size as the catalogs write it, such as `487 MB` or `1.1 GB`.
fn bytes(size: &str) -> Option<u64> {
    let (number, unit) = size.split_once(' ')?;
    let number: f64 = number.replace(',', ".").parse().ok()?;
    let unit = match unit {
        "MB" => 1e6,
        "GB" => 1e9,
        _ => return None,
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Model sizes are small positive numbers."
    )]
    Some((number * unit) as u64)
}

impl SettingsApp {
    fn stored_models(&self, services: &[AiService]) -> Vec<Stored> {
        let state = &self.local_ai;
        let mut stored: Vec<Stored> = Vec::new();
        for service in services {
            for model in service.installed() {
                if let Some(known) = stored.iter_mut().find(|it| it.id == model.id) {
                    known.used_by.push(service.id);
                    continue;
                }
                let offer = state.offers.iter().find(|offer| offer.id == model.id);
                let removable = model.removable || offer.is_some_and(|offer| offer.removable);
                stored.push(Stored {
                    id: model.id.clone(),
                    title: model.title.clone(),
                    used_by: vec![service.id],
                    size: model
                        .size
                        .clone()
                        .or_else(|| offer.map(|offer| offer.size.clone()))
                        .or_else(|| {
                            // A model file the person added is in no catalog.
                            let details = state.inference()?.model_details.get(&model.id)?;
                            details
                                .file_mib
                                .map(|mib| ai_recommended::size(mib.saturating_mul(1 << 20)))
                        }),
                    remove: removable.then(|| {
                        if offer.is_some() {
                            Message::RemoveModel(model.id.clone())
                        } else {
                            Message::Control(ControlChange::Remove(model.id.clone()))
                        }
                    }),
                });
            }
        }
        for offer in state.offers.iter().filter(|it| it.streaming && it.added) {
            stored.push(Stored {
                id: offer.id.clone(),
                title: offer.title.clone(),
                used_by: vec![ServiceId::Transcription],
                size: Some(offer.size.clone()),
                remove: offer
                    .removable
                    .then(|| Message::RemoveModel(offer.id.clone())),
            });
        }
        stored
    }

    /// The space the models take, as the main page shows it.
    pub(super) fn space_used(&self, services: &[AiService]) -> String {
        let used: u64 = self
            .stored_models(services)
            .iter()
            .filter_map(|model| bytes(model.size.as_deref()?))
            .sum();
        if used == 0 {
            tr("shell-none").to_owned()
        } else {
            ai_recommended::size(used)
        }
    }

    pub(super) fn space_page<'a>(&'a self, body: Rows<'a>, services: &[AiService]) -> Rows<'a> {
        let state = &self.local_ai;
        let live = !state.model_busy() && self.controls_live();
        let mut rows = column![].spacing(2);
        let stored = self.stored_models(services);
        if stored.is_empty() {
            rows = rows.push(
                settings_row(tr("ai-space-empty"))
                    .icon("hard-drive")
                    .enabled(false)
                    .into_element(),
            );
        }
        for model in stored {
            let mut detail = Self::used_by(model.used_by.iter().copied());
            if let Some(size) = &model.size {
                detail = format!("{detail} · {size}");
            }
            let mut row = settings_row(model.title)
                .subtitle(detail)
                .subtitle_wrap(true)
                .icon(model.used_by[0].icon());
            if let Some(remove) = model.remove {
                row = row.control(
                    enz_button(tr("shell-remove"), send(remove))
                        .id(format!("ai-space-remove-{}", model.id).into())
                        .kind(ButtonKind::Secondary)
                        .enabled(live)
                        .into_element(),
                );
            }
            rows = rows.push(row.into_element());
        }
        body.push(
            self.section_card_for("ai/space", rows)
                .title(tr("ai-space-models"))
                .into_element(),
        )
    }

    /// The features that stop without a model, as its row names them.
    pub(super) fn used_by(services: impl Iterator<Item = ServiceId>) -> String {
        let mut names: Vec<&str> = Vec::new();
        for title in services.map(Self::feature_title) {
            if !names.contains(&title) {
                names.push(title);
            }
        }
        names.join(", ")
    }

    /// The feature a service belongs to, as the AI pages name it.
    fn feature_title(id: ServiceId) -> &'static str {
        tr(match id {
            ServiceId::Writing => "ai-writing-title",
            ServiceId::Transcription => "ai-dictation-title",
            ServiceId::Ocr => "ai-text-in-pictures-title",
            ServiceId::Speech => "ai-read-aloud-title",
            ServiceId::Detection
            | ServiceId::ObjectSelection
            | ServiceId::Labels
            | ServiceId::BackgroundRemoval => "ai-photos-title",
            id => id.title_key(),
        })
    }

    /// The text models on this computer, and adding one.
    pub(super) fn models_page<'a>(&'a self, body: Rows<'a>, chat: &AiService) -> Rows<'a> {
        let state = &self.local_ai;
        let mut rows = column![].spacing(2);
        if let Some(row) = self.service_unavailable_row(chat) {
            rows = rows.push(row);
        }
        if !state.enabled {
            return body.push(self.section_card_for("ai/models", rows).into_element());
        }
        rows = rows.push(self.sub_heading(tr("ai-space-models")));
        let inference = state.inference();
        if let Some(inference) = inference {
            if inference.models.len() > 1 {
                rows = rows.push(self.default_model_row(inference));
            }
            rows = self.installed_model_rows(rows, &inference.models, false);
        }
        if inference.is_none_or(|inference| inference.models.is_empty())
            && !state.offers.iter().any(|offer| !offer.speech && offer.added)
        {
            rows = rows.push(self.caption_row_text(tr("ai-space-empty").to_owned()));
        }
        rows = self.available_model_rows(rows, false, "local-ai-model-fetch", Some(true));
        rows = rows.push(self.sub_heading(tr("shell-available")));
        rows = self.available_model_rows(rows, false, "local-ai-model-fetch", Some(false));
        rows = self.catalog_retry_row(rows);
        let body = body.push(
            self.section_card_for("ai/models", rows)
                .description(tr("ai-local-only"))
                .into_element(),
        );
        let mut more = column![].spacing(2);
        if let Some(inference) = inference {
            more = more.push(self.context_row(inference));
        }
        if self.model_import_offered() {
            more = more.push(self.add_model_row());
        }
        self.advanced_part(body, "ai/models", &[chat], more)
    }

    /// What keeps a whole page from working. One of several features that is
    /// not supported says so in its own row.
    fn page_unavailable_row<'a>(
        &self,
        features: &[&AiService],
    ) -> Option<Element<'a, ParentMessage>> {
        features
            .iter()
            .filter(|it| features.len() == 1 || it.availability != Availability::Unsupported)
            .find_map(|service| self.service_unavailable_row(service))
    }

    /// The features of one page, each with its model.
    pub(super) fn feature_page<'a>(&self, body: Rows<'a>, features: &[&AiService]) -> Rows<'a> {
        let mut rows = column![].spacing(2);
        if let Some(row) = self.page_unavailable_row(features) {
            rows = rows.push(row);
        } else {
            for service in features {
                rows = rows.push(
                    self.mark_setting(service.id.section_route(), self.feature_rows(service)),
                );
            }
        }
        body.push(
            self.section_card(rows)
                .description(tr("ai-local-only"))
                .into_element(),
        )
    }

    /// The model of `service` and a way to get or remove it. With more than
    /// one, the person chooses which is used.
    pub(super) fn feature_rows<'a>(&self, service: &AiService) -> Element<'a, ParentMessage> {
        let live = self.controls_live() && !self.local_ai.model_busy();
        let models: Vec<_> = service
            .models
            .iter()
            .filter(|model| !model.accelerator_bundle)
            .collect();
        let one = models.len() < 2;
        let title = Self::feature_name(service.id);
        let mut rows = column![].spacing(2);
        if models.is_empty() {
            return settings_row(title)
                .subtitle(availability_text(&service.availability))
                .icon(service.id.icon())
                .into_element();
        }
        if !one {
            // A page about this feature alone names it already.
            if title != Self::feature_title(service.id) || service.id == ServiceId::Embeddings {
                rows = rows.push(self.sub_heading(title));
            }
            rows = rows.push(self.model_choice_row(service, live));
        }
        for model in models {
            let mut details: Vec<String> = Vec::new();
            if one {
                details.push(tr(service.id.summary_key()).to_owned());
            }
            if service.availability == Availability::Unsupported {
                details.push(availability_text(&service.availability));
            }
            details.extend(model.description.clone());
            details.extend(model.size.clone());
            let button = |label, change| {
                enz_button(tr(label), send(Message::Control(change)))
                    .id(format!("ai-model-{}", model.id).into())
                    .kind(ButtonKind::Secondary)
                    .enabled(live)
                    .into_element()
            };
            let downloading = self
                .local_ai
                .control_download
                .as_ref()
                .filter(|(id, _)| *id == model.id);
            let control = if let Some((_, percent)) = downloading {
                details.push(availability_text(&Availability::Downloading(*percent)));
                None
            } else if model.installed {
                model
                    .removable
                    .then(|| button("shell-remove", ControlChange::Remove(model.id.clone())))
            } else if model.needs_runtime {
                details.push(tr("shell-model-runtime-required").to_owned());
                None
            } else {
                Some(button(
                    "shell-download",
                    ControlChange::Install(model.id.clone()),
                ))
            };
            let mut row = settings_row(if one {
                title.to_owned()
            } else {
                model.title.clone()
            })
            .subtitle(details.join(" · "))
            .subtitle_wrap(true)
            .icon(service.id.icon());
            if let Some(control) = control {
                row = row.control(control);
            }
            rows = rows.push(row.into_element());
        }
        rows.into()
    }

    /// A feature within its page, where the photo features go by their own names.
    pub(super) fn feature_name(id: ServiceId) -> &'static str {
        match Self::feature_title(id) {
            title if title == tr("ai-photos-title") => tr(id.title_key()),
            title => title,
        }
    }

    fn model_choice_row<'a>(&self, service: &AiService, live: bool) -> Element<'a, ParentMessage> {
        let installed: Vec<_> = service
            .installed()
            .filter(|model| !model.accelerator_bundle)
            .map(|model| (model.id.clone(), model.title.clone()))
            .collect();
        if installed.len() < 2 {
            return column![].into();
        }
        let id = service.id;
        self.choice(
            "",
            tr(if id == ServiceId::Speech {
                "ai-voice"
            } else {
                "ai-current-model"
            }),
            String::new(),
            id.section_route(),
            installed.iter().map(|(_, title)| title.clone()).collect(),
            installed
                .iter()
                .position(|(model, _)| Some(model) == service.model.as_ref()),
            live,
            move |index| {
                installed
                    .get(index)
                    .map(|(model, _)| Message::Control(ControlChange::Select(id, model.clone())))
            },
        )
    }

    pub(crate) fn advanced_open(&self, page: &'static str) -> bool {
        self.local_ai.advanced == Some(page)
    }

    /// The line that opens the Advanced part of `page`.
    pub(crate) fn advanced_line<'a>(&self, page: &'static str) -> Element<'a, ParentMessage> {
        enzui_widgets::disclosure::enz_disclosure(
            tr("ai-advanced-title"),
            self.advanced_open(page),
            move |open| send(Message::Advanced(open.then_some(page))),
        )
        .id_prefix("ai-advanced-part")
        .into_element()
    }

    /// What few people need on a page, closed until asked for: where each
    /// feature runs, `more`, and how fast its models are.
    pub(super) fn advanced_part<'a>(
        &self,
        body: Rows<'a>,
        page: &'static str,
        features: &[&AiService],
        more: Rows<'a>,
    ) -> Rows<'a> {
        if !self.local_ai.enabled || self.page_unavailable_row(features).is_some() {
            return body;
        }
        let alone = features.len() == 1;
        let features: Vec<&AiService> = features
            .iter()
            .copied()
            .filter(|it| it.availability != Availability::Unsupported)
            .collect();
        let runs = page == "ai/models"
            || features.iter().any(|service| {
                !service.runtimes.is_empty()
                    || service.models.iter().any(|model| model.accelerator_bundle)
            });
        if !runs && features.iter().all(|it| it.installed().next().is_none()) {
            return body;
        }
        let body = body.push(self.advanced_line(page));
        if !self.advanced_open(page) {
            return body;
        }
        let mut rows = column![].spacing(2);
        for service in &features {
            let title = if alone {
                tr("ai-processing-unit")
            } else {
                Self::feature_name(service.id)
            };
            rows = self.runs_on_rows(rows, service, title);
        }
        let card = self.section_card(rows.push(more));
        let card = if alone {
            card
        } else {
            card.title(tr("ai-processing-unit"))
        };
        features.iter().fold(
            body.push(runs.then(|| card.into_element())),
            |body, service| self.speed_cards(body, service),
        )
    }

    /// The processing unit of `service`, for people who don't want one for all.
    pub(super) fn runs_on_rows<'a>(
        &self,
        rows: Rows<'a>,
        service: &AiService,
        title: &'static str,
    ) -> Rows<'a> {
        let row = if service.id == ServiceId::Transcription && self.streaming_dictation() {
            let cpu = runtime_title("cpu");
            Some(self.choice(
                "",
                title,
                tr!("ai-runtime-only", "runtime" => cpu.clone()),
                "ai-runtime-transcription",
                vec![cpu],
                Some(0),
                false,
                |_| None,
            ))
        } else {
            self.service_runtime_row(service, title)
        };
        self.accelerator_rows(rows.push(row), service)
    }

    /// Measured speed of each model `service` has here, on each processing unit.
    pub(super) fn speed_cards<'a>(&self, mut body: Rows<'a>, service: &AiService) -> Rows<'a> {
        // Writing Tools use the text models, which are measured on their own page.
        if service.id == ServiceId::Writing {
            return body;
        }
        let mut runtimes: Vec<String> = service
            .runtimes
            .iter()
            .filter(|runtime| *runtime != "auto")
            .cloned()
            .collect();
        if runtimes.is_empty() {
            runtimes.push(match service.id {
                ServiceId::Transcription => "cpu".to_owned(),
                ServiceId::Chat => self.local_ai.benchmark_runtime(),
                _ => service.runtime.clone(),
            });
        }
        let models = service
            .installed()
            .filter(|model| !model.accelerator_bundle);
        for (index, model) in models.enumerate() {
            let card = self
                .section_card(self.benchmark_table(service.id, &model.id, &runtimes))
                .title(
                    if Self::feature_title(service.id) == tr("ai-photos-title") {
                        Self::feature_name(service.id)
                    } else {
                        &model.title
                    },
                )
                .into_element();
            body = body.push(if index == 0 && service.id == ServiceId::Chat {
                self.anchor_setting("ai/speed", card)
            } else {
                card
            });
        }
        body
    }

    /// The model that answers on this computer when nothing asks for another.
    fn default_model_row<'a>(&self, inference: &local_ai::Inference) -> Element<'a, ParentMessage> {
        let models = inference.models.clone();
        let has_control = self.local_ai.control.is_some();
        self.choice(
            "ai/default-text-model",
            tr("shell-model-default-text"),
            tr("shell-used-when-an-app-or-the-assistant-does-not-ask-for-one").to_owned(),
            "local-ai-model",
            models
                .iter()
                .map(|model| self.model_title(model).to_owned())
                .collect(),
            models
                .iter()
                .position(|model| *model == inference.preferences.default_model),
            inference.persistent && !self.local_ai.model_busy() && self.controls_live(),
            move |index| {
                let model = models.get(index).cloned()?;
                Some(if has_control {
                    Message::Control(ControlChange::Select(ServiceId::Chat, model))
                } else {
                    Message::Set(local_ai::Change::DefaultModel(model))
                })
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::bytes;

    #[test]
    fn model_sizes_add_up_from_either_unit() {
        assert_eq!(bytes("487 MB"), Some(487_000_000));
        assert_eq!(bytes("1.5 GB"), Some(1_500_000_000));
        assert_eq!(bytes("1,5 GB"), Some(1_500_000_000));
        assert_eq!(bytes("?"), None);
    }
}
