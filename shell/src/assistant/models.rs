use enzimos_shell::{agent_harness, i18n::tr, local_ai, welcome};
use enzui_widgets::{
    icon::enz_icon,
    popover::enz_popover,
    pressable::{PressableStyle, enz_pressable},
    text::enz_text,
    text_field::enz_text_field,
    toolbar_icon::enz_toolbar_icon,
};
use iced::{
    Alignment, Element, Length, Task,
    widget::{column, container, row, space},
};

use super::{COMPOSER, Message as Assistant, message, perform};
use crate::{Message as ShellMessage, Shell};

const SEARCH: &str = "assistant-model-search";
const LIST: &str = "assistant-model-list";
const TRIGGER: &str = "assistant-model-selector";

#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub(crate) struct Choice {
    pub provider: String,
    pub model: String,
}

mod catalogue;
use catalogue::Catalogue;
const EFFORT: &str = "assistant-effort";
const FIRST_LEVEL: &str = "assistant-effort-current";

#[derive(Debug, Clone)]
pub(crate) enum Message {
    Open,
    Close,
    Effort,
    Level(String),
    Saved(String, Result<String, String>),
    Restored(Option<(catalogue::cache::Snapshot, catalogue::Index)>),
    Account(u64, bool, Result<Option<String>, String>),
    Index(Result<catalogue::Index, String>),
    Loaded(u64, Result<catalogue::Contents, String>),
    Search(String),
    Provider(Option<String>),
    Choose(Choice),
    SwitchToDefault,
    Download(String),
    Queued(Result<(), String>),
}

#[derive(Default)]
pub(super) struct State {
    pub selected: Option<Choice>,
    blocked: Option<String>,
    pub open: bool,
    pub effort_open: bool,
    provider: Option<String>,
    query: String,
    catalogue: Catalogue,
    draft_levels: std::collections::HashMap<Choice, String>,
    pub session_level: Option<String>,
    pub download: Option<String>,
    pub progress: Option<local_ai::download::Reading>,
}

impl State {
    pub(super) fn needs_choice(&self) -> bool {
        self.blocked.is_some()
    }

    pub(super) fn can_switch_to_default(&self, current: &Choice) -> bool {
        let default = Choice {
            provider: "local".into(),
            model: "lfm3-vl-2b".into(),
        };
        current != &default && self.model(&default).is_some()
    }

    fn draft(&self) -> Choice {
        if let Some(provider) = &self.blocked {
            return Choice {
                provider: provider.clone(),
                model: String::new(),
            };
        }
        self.selected
            .clone()
            .unwrap_or_else(|| self.catalogue.default_choice())
    }

    pub(super) fn send_choice(&self) -> Option<Choice> {
        if self.needs_choice() {
            return None;
        }
        // Keep automatic local routing, but bind it to the displayed provider.
        if self.selected.is_none()
            && self.draft_effort().is_none()
            && let Some(c) = self.catalogue.configured()
            && c.provider == "local"
            && c.model.is_empty()
        {
            return Some(c.clone());
        }
        Some(self.draft())
    }

    fn reconcile(&mut self) {
        let catalogue = &self.catalogue;
        if self
            .provider
            .as_ref()
            .is_some_and(|id| catalogue.provider(id).is_none())
        {
            self.provider = None;
        }
        self.draft_levels.retain(|c, level| {
            !catalogue.removed(&c.provider)
                && catalogue.provider(&c.provider).is_none_or(|v| {
                    !v.confirmed
                        || v.data
                            .models
                            .iter()
                            .any(|m| m.id == c.model && m.levels.contains(level))
                })
        });
        if let Some(v) = self.blocked.as_ref().and_then(|id| catalogue.provider(id))
            && v.kind == "local"
            && v.confirmed
            && let [only] = v.data.models.as_slice()
        {
            self.selected = Some(Choice {
                provider: v.id.clone(),
                model: only.id.clone(),
            });
            self.blocked = None;
        }
        let c = self.draft();
        if self.needs_choice() {
            return;
        }
        if catalogue.removed(&c.provider) {
            self.blocked = Some(c.provider);
            self.selected = None;
        } else if let Some(v) = catalogue.provider(&c.provider)
            && v.confirmed
            && !v.data.models.iter().any(|m| m.id == c.model)
        {
            self.selected = v
                .data
                .fallback
                .as_ref()
                .and_then(|id| v.data.models.iter().find(|m| &m.id == id))
                .or_else(|| v.data.models.first())
                .map(|m| Choice {
                    provider: c.provider.clone(),
                    model: m.id.clone(),
                });
            if self.selected.is_none() {
                self.blocked = Some(c.provider);
            }
        }
    }

    pub(super) fn close(&mut self) {
        self.open = false;
        self.effort_open = false;
    }
    pub(super) fn refresh(&mut self) -> Task<ShellMessage> {
        self.catalogue.refresh()
    }
    fn model(&self, c: &Choice) -> Option<&agent_harness::ChatModel> {
        self.catalogue
            .provider(&c.provider)?
            .data
            .models
            .iter()
            .find(|m| m.id == c.model)
    }
    /// Agent programs name their models for people; the other providers' IDs are the names.
    fn shown<'a>(&'a self, c: &'a Choice) -> &'a str {
        enzimos_shell::agent_accounts::name(&c.provider)
            .and_then(|_| self.model(c)?.name.as_deref())
            .unwrap_or_else(|| short_name(&c.model))
    }
    fn effort<'a>(&'a self, c: &Choice, active: bool) -> Option<(&'a [String], Option<&'a str>)> {
        let m = self.model(c)?;
        if m.levels.is_empty() {
            return None;
        }
        let saved = if active {
            self.session_level.as_ref()
        } else {
            self.draft_levels.get(c)
        };
        let effective = saved
            .filter(|v| m.levels.contains(v))
            .or(m.default_level.as_ref());
        Some((&m.levels, effective.map(String::as_str)))
    }
    pub(super) fn draft_effort(&self) -> Option<String> {
        let c = self
            .selected
            .clone()
            .unwrap_or_else(|| self.catalogue.default_choice());
        self.draft_levels
            .get(&c)
            .filter(|level| self.model(&c).is_some_and(|m| m.levels.contains(level)))
            .cloned()
    }
}

impl super::State {
    pub(super) fn current_choice(&self) -> Choice {
        let picker = &self.model_picker;
        if self.session.is_some()
            && let Some(provider) = &self.session_provider
        {
            let model = if self.model.is_empty() || self.model == "local" {
                picker
                    .catalogue
                    .provider(provider)
                    .and_then(|v| v.data.fallback.clone())
                    .unwrap_or_default()
            } else {
                self.model.clone()
            };
            return Choice {
                provider: provider.clone(),
                model,
            };
        }
        picker.draft()
    }
}
fn short_name(name: &str) -> &str {
    name.rsplit('/').find(|s| !s.is_empty()).unwrap_or(name)
}
fn level_name(level: &str) -> &str {
    match level {
        "instant" => tr("shell-assistant-effort-instant"),
        "low" => tr("shell-assistant-effort-low"),
        "medium" => tr("shell-medium"),
        "high" => tr("shell-assistant-effort-high"),
        "xhigh" => tr("shell-assistant-effort-xhigh"),
        "max" => tr("shell-assistant-effort-max"),
        _ => level,
    }
}
fn event(event: Message) -> ShellMessage {
    message(Assistant::Models(event))
}

fn reset_scroll() -> Task<ShellMessage> {
    iced::widget::operation::snap_to(
        LIST,
        iced::widget::scrollable::RelativeOffset::START,
        iced::widget::operation::Animation::Instant,
    )
}

impl Shell {
    pub(super) fn assistant_models(&mut self, event: Message) -> Task<ShellMessage> {
        let current = self.assistant.current_choice();
        let state = &mut self.assistant.model_picker;
        match event {
            Message::Open
                if !state.open
                    && self.assistant.running.is_none()
                    && !self.assistant.approval_busy =>
            {
                state.open = true;
                state.effort_open = false;
                state.query.clear();
                state.provider = None;
                Task::batch([state.refresh(), iced::widget::operation::focus(SEARCH)])
            }
            Message::Close if state.open || state.effort_open => {
                let trigger = if state.effort_open { EFFORT } else { TRIGGER };
                state.close();
                super::focus_unless_composing(trigger)
            }
            Message::Restored(saved) => {
                if let Some((snapshot, _)) = &saved {
                    for (choice, level) in &snapshot.effort_by_model {
                        state
                            .draft_levels
                            .entry(choice.clone())
                            .or_insert_with(|| level.clone());
                    }
                }
                state.catalogue.restored(saved)
            }
            Message::Index(_) | Message::Loaded(..) | Message::Account(..) => {
                let task = match event {
                    Message::Index(result) => {
                        // A settings change must not redirect an existing draft.
                        if let Ok(index) = &result
                            && state.selected.is_none()
                            && !state.needs_choice()
                            && state
                                .catalogue
                                .configured()
                                .is_some_and(|c| c.provider != index.default.provider)
                        {
                            state.selected = Some(state.draft());
                        }
                        state.catalogue.update(result)
                    }
                    Message::Account(serial, refresh, result) => {
                        let draft = state.draft();
                        if state.catalogue.replacing_plan(serial, &result) {
                            state
                                .draft_levels
                                .retain(|c, _| !state.catalogue.is_plan(&c.provider));
                            if state.catalogue.is_plan(&draft.provider) {
                                state.selected = None;
                                state.blocked = Some(draft.provider);
                            }
                        }
                        state.catalogue.account(
                            serial,
                            refresh,
                            result,
                            state.open || state.effort_open,
                        )
                    }
                    Message::Loaded(serial, result) => {
                        state.catalogue.merge(serial, result);
                        state.catalogue.persist()
                    }
                    _ => unreachable!(),
                };
                state.reconcile();
                if state.effort_open
                    && state
                        .effort(&current, self.assistant.session.is_some())
                        .is_none()
                {
                    state.close();
                    return Task::batch([task, iced::widget::operation::focus(TRIGGER)]);
                }
                task
            }
            Message::Effort
                if self.assistant.running.is_none() && !self.assistant.approval_busy =>
            {
                state.open = false;
                state.effort_open = !state.effort_open;
                iced::widget::operation::focus(if state.effort_open {
                    FIRST_LEVEL
                } else {
                    EFFORT
                })
            }
            Message::Level(level)
                if state.effort_open
                    && self.assistant.running.is_none()
                    && !self.assistant.approval_busy
                    && state
                        .model(&current)
                        .is_some_and(|m| m.levels.contains(&level)) =>
            {
                state.close();
                state.draft_levels.insert(current.clone(), level.clone());
                state
                    .catalogue
                    .effort_by_model
                    .insert(current.clone(), level.clone());
                let persist = state.catalogue.persist();
                let focus = iced::widget::operation::focus(EFFORT);
                if let Some(id) = self.assistant.session.clone() {
                    self.assistant.approval_busy = true;
                    let save = perform(async move {
                        let fields = serde_json::json!({
                            "session_id":id,
                            "provider":current.provider,
                            "model":current.model,
                            "reasoning_effort":level
                        });
                        let result = super::client::request("session.set_reasoning_effort", fields)
                            .await
                            .map(|_| level);
                        Assistant::Models(Message::Saved(id, result))
                    });
                    Task::batch([focus, save, persist])
                } else {
                    Task::batch([focus, persist])
                }
            }
            Message::Saved(id, result) if self.assistant.session.as_ref() == Some(&id) => {
                self.assistant.approval_busy = false;
                match result {
                    Ok(level) => state.session_level = Some(level),
                    Err(e) => self.assistant.error = Some(e),
                }
                Task::none()
            }
            Message::Search(query) if state.open => {
                state.query = query;
                reset_scroll()
            }
            Message::Provider(provider) if state.open => {
                state.provider = provider;
                Task::batch([reset_scroll(), iced::widget::operation::focus(SEARCH)])
            }
            Message::Download(id) if state.open && state.download.is_none() => {
                state.close();
                state.download = Some(id.clone());
                state.progress = None;
                self.assistant.error = None;
                perform(async move {
                    let result = tokio::task::spawn_blocking(move || {
                        welcome::queue_models_with_default(
                            &welcome::settings_program(),
                            &[id],
                            false,
                        )
                    })
                    .await
                    .unwrap_or_else(|_| Err(tr("shell-model-download-interrupted").into()));
                    Assistant::Models(Message::Queued(result))
                })
            }
            Message::Queued(result) => {
                if let Err(error) = result {
                    state.download = None;
                    self.assistant.error = Some(error);
                } else if let Some(id) = &state.download {
                    state.progress = local_ai::download::reading(id);
                }
                Task::none()
            }
            Message::Choose(choice)
                if state.open
                    && state.model(&choice).is_some()
                    && self.assistant.running.is_none()
                    && !self.assistant.approval_busy =>
            {
                if choice == current && self.assistant.session.is_some() {
                    state.close();
                    return iced::widget::operation::focus(COMPOSER);
                }
                state.blocked = None;
                state.selected = Some(choice);
                state.close();
                if self.assistant.session.is_some() {
                    self.assistant_message(Assistant::NewChat)
                } else {
                    iced::widget::operation::focus(COMPOSER)
                }
            }
            Message::SwitchToDefault
                if self.assistant.running.is_none() && !self.assistant.approval_busy =>
            {
                let default = Choice {
                    provider: "local".into(),
                    model: "lfm3-vl-2b".into(),
                };
                if state.model(&default).is_none() {
                    return Task::none();
                }
                state.blocked = None;
                state.selected = Some(default);
                state.close();
                self.assistant.error = None;
                self.assistant_message(Assistant::NewChat)
            }
            _ => Task::none(),
        }
    }

    pub(super) fn assistant_model_picker(&self) -> Element<'_, ShellMessage> {
        let p = self.tokens().palette;
        let s = &self.assistant.model_picker;
        let c = self.assistant.current_choice();
        let short = if s.needs_choice() && self.assistant.session.is_none() {
            tr("shell-assistant-choose-model")
        } else if c.model.is_empty() {
            tr("shell-default")
        } else {
            s.shown(&c)
        };
        let effort = s.effort(&c, self.assistant.session.is_some());
        let has = effort.is_some();
        let enabled = self.assistant.running.is_none() && !self.assistant.approval_busy;
        let provider = s
            .catalogue
            .provider(&c.provider)
            .map_or(c.provider.as_str(), catalogue::Provider::label);
        let description = format!(
            "{} · {provider} · {}",
            tr("shell-assistant-choose-model"),
            c.model
        );
        let line = row![
            s.mark(&c.provider, 15., p.text),
            enz_text(short)
                .size_px(12.)
                .single_line_elided()
                .text_max_width(if has { 84. } else { 118. })
                .into_element(),
            enz_icon(if s.open { "chevron-up" } else { "chevron-down" })
                .size(10.)
                .tint(p.text_muted)
                .into_element()
        ]
        .align_y(Alignment::Center)
        .spacing(6);
        let bg = if s.open {
            p.accent_soft
        } else {
            iced::Color::TRANSPARENT
        };

        let main = enz_pressable(
            container(line)
                .padding([0, 9])
                .center_y(28)
                .style(move |_| paint(bg, 14.))
                .into(),
            event(if s.open {
                Message::Close
            } else {
                Message::Open
            }),
        )
        .id(TRIGGER.into())
        .aria_label(description)
        .enabled(enabled)
        .style(PressableStyle::Plain)
        .radius(14.)
        .width(Length::Shrink)
        .into_element();
        let main = if s.open || s.effort_open {
            main
        } else {
            enzui_widgets::tooltip::enz_tooltip(
                main,
                c.model.clone(),
                iced::widget::tooltip::Position::Top,
            )
        };
        let mut group = row![main].align_y(Alignment::Center).spacing(0);
        if let Some((_, level)) = effort {
            let title = level.map_or_else(|| tr("shell-default"), level_name);
            let arrow = enz_icon(if s.effort_open {
                "chevron-up"
            } else {
                "chevron-down"
            })
            .size(10.)
            .tint(p.text_muted)
            .into_element();
            let line = row![
                enz_text(title)
                    .size_px(12.)
                    .single_line_elided()
                    .text_max_width(62.)
                    .into_element(),
                arrow
            ]
            .align_y(Alignment::Center)
            .spacing(5);
            let fill = if s.effort_open {
                p.accent_soft
            } else {
                p.surface_elevated
            };
            let button = enz_pressable(
                container(line)
                    .center_y(22)
                    .padding([0, 8])
                    .style(move |_| paint(fill, 14.))
                    .into(),
                event(Message::Effort),
            )
            .id(EFFORT.into())
            .enabled(enabled)
            .aria_label(format!("{}, {title}", tr("shell-assistant-effort")))
            .width(Length::Shrink)
            .min_hit(22.)
            .radius(14.)
            .style(PressableStyle::Plain)
            .into_element();
            group = group.push(button);
        }
        let shell = container(group)
            .padding(if has { [0, 3] } else { [0, 0] })
            .center_y(28)
            .style(move |_| paint(if has { bg } else { iced::Color::TRANSPARENT }, 14.));
        let trigger = container(shell);
        let panel = if s.effort_open {
            Some(self.assistant_effort_menu())
        } else if s.open {
            Some(self.assistant_model_menu())
        } else {
            None
        };
        enz_popover(trigger, panel, || event(Message::Close))
            .side(enzui_core::placement::Side::Top)
            .alignment(enzui_core::placement::Alignment::End)
            .scope("assistant-model-menu".into())
            .label(tr("shell-assistant-choose-model"))
            .width(if s.effort_open {
                178.
            } else {
                (self.assistant_body_width() - 32.).clamp(150., 300.)
            })
            .padding(10.)
            .into_element()
    }
    fn assistant_effort_menu(&self) -> Element<'_, ShellMessage> {
        let p = self.tokens().palette;
        let s = &self.assistant.model_picker;
        let mut list = column![
            container(
                enz_text(tr("shell-assistant-effort"))
                    .size_px(12.)
                    .weight(iced::font::Weight::Semibold)
                    .color(p.text_muted)
                    .into_element()
            )
            .padding([2, 8])
        ]
        .spacing(3);
        let current = self.assistant.current_choice();
        let Some((levels, level)) = s.effort(&current, self.assistant.session.is_some()) else {
            return list.into();
        };
        for (i, value) in levels.iter().enumerate() {
            let chosen = level == Some(value.as_str());
            let label = level_name(value);
            let mut cell = row![
                enz_text(label).size_px(13.).into_element(),
                space().width(Length::Fill)
            ]
            .align_y(Alignment::Center);
            if chosen {
                cell = cell.push(enz_icon("check").size(14.).tint(p.accent).into_element());
            }
            let body = container(cell)
                .padding([0, 8])
                .center_y(34)
                .style(move |_| {
                    paint(
                        if chosen {
                            p.accent_soft
                        } else {
                            iced::Color::TRANSPARENT
                        },
                        7.,
                    )
                });
            list = list.push(
                enz_pressable(body.into(), event(Message::Level(value.clone())))
                    .id(if chosen || (level.is_none() && i == 0) {
                        FIRST_LEVEL.into()
                    } else {
                        format!("effort-{value}").into()
                    })
                    .aria_label(if chosen {
                        format!("{label}, {}", tr("shell-selected"))
                    } else {
                        label.to_owned()
                    })
                    .style(PressableStyle::Plain)
                    .into_element(),
            );
        }
        list.into()
    }
    fn assistant_model_menu(&self) -> Element<'_, ShellMessage> {
        use iced::font::Weight;
        let p = self.tokens().palette;
        let s = &self.assistant.model_picker;

        let current = self.assistant.current_choice();
        let default = s.catalogue.default_choice();
        let query = s.query.trim().to_lowercase();
        let mut search = enz_text_field("", tr("shell-assistant-search-models"), &s.query, |v| {
            event(Message::Search(v))
        })
        .id(SEARCH.into())
        .aria_label(tr("shell-assistant-search-models"));
        let providers = &s.catalogue.providers;
        let mixed = providers.len() > 1;
        let mut single = None;
        let mut menu = column![].spacing(7);
        let mut list = Vec::new();

        let browse = query.is_empty() && mixed && s.provider.is_none();
        let divider = || {
            container(space())
                .width(Length::Fill)
                .height(1)
                .style(move |_| paint(p.border, 0.))
        };
        let model_row = |c: Choice, detail: Option<String>| {
            let chosen = c == current;
            let primary = c == default;
            let name = if enzimos_shell::agent_accounts::name(&c.provider).is_some() {
                s.shown(&c).to_owned()
            } else {
                c.model.clone()
            };
            let mut line = row![s.mark(&c.provider, 16., p.text)]
                .align_y(Alignment::Center)
                .spacing(8);
            let text = enz_text(name.clone())
                .size_px(13.)
                .weight(if chosen {
                    Weight::Semibold
                } else {
                    Weight::Normal
                })
                .wrap(true)
                .into_element();
            let mut label = column![text].spacing(1);
            if let Some(detail) = detail {
                label = label.push(
                    enz_text(detail)
                        .size_px(11.)
                        .color(p.text_muted)
                        .into_element(),
                );
            }
            line = line.push(container(label).width(Length::Fill));
            if primary {
                let badge = container(
                    enz_text(tr("shell-default"))
                        .weight(Weight::Semibold)
                        .size_px(11.)
                        .color(p.text)
                        .into_element(),
                )
                .padding([2, 6])
                .style(move |_| {
                    paint(
                        if chosen {
                            p.surface_elevated
                        } else {
                            p.surface_alt
                        },
                        10.,
                    )
                });
                line = line.push(badge);
            }
            if chosen {
                line = line.push(enz_icon("check").size(14.).tint(p.accent).into_element());
            }
            let h = if !query.is_empty() && mixed || name.len() > 34 {
                48
            } else {
                38
            };
            let body = container(line)
                .padding([0, 9])
                .width(Length::Fill)
                .center_y(h)
                .style(move |_| {
                    paint(
                        if chosen {
                            p.accent_soft
                        } else {
                            iced::Color::TRANSPARENT
                        },
                        8.,
                    )
                });
            enz_pressable(body.into(), event(Message::Choose(c.clone())))
                .id(format!("model-{}:{}", c.provider, c.model).into())
                .aria_label(format!(
                    "{} · {name}{}{}",
                    c.provider,
                    if primary {
                        format!(", {}", tr("shell-default"))
                    } else {
                        String::new()
                    },
                    if chosen {
                        format!(", {}", tr("shell-selected"))
                    } else {
                        String::new()
                    }
                ))
                .style(PressableStyle::Plain)
                .radius(8.)
                .into_element()
        };
        if let Some(v) = providers
            .iter()
            .find(|v| Some(&v.id) == s.provider.as_ref())
            .filter(|_| query.is_empty())
        {
            menu = menu.push(
                row![
                    enz_toolbar_icon("arrow-left", event(Message::Provider(None)))
                        .aria_label(tr("shell-assistant-model-providers"))
                        .tooltip("")
                        .id("assistant-model-providers".into())
                        .into_element(),
                    s.mark(&v.id, 16., p.text),
                    enz_text(v.label().to_owned())
                        .weight(Weight::Semibold)
                        .size_px(13.)
                        .into_element()
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        if browse {
            for choice in [Some(&default), (current != default).then_some(&current)]
                .into_iter()
                .flatten()
            {
                if s.model(choice).is_some() {
                    menu = menu.push(model_row(choice.clone(), None));
                }
            }
            if s.model(&default).is_some() || s.model(&current).is_some() {
                menu = menu.push(divider());
            }
        }
        for v in providers {
            if browse {
                let mut line = row![
                    s.mark(&v.id, 16., p.text),
                    enz_text(v.label().to_owned()).size_px(13.).into_element(),
                    space().width(Length::Fill)
                ]
                .align_y(Alignment::Center)
                .spacing(8);
                let count_text = v.data.models.len().to_string();
                line = line
                    .push(
                        enz_text(count_text)
                            .size_px(12.)
                            .color(p.text_muted)
                            .into_element(),
                    )
                    .push(
                        enz_icon("chevron-right")
                            .size(13.)
                            .tint(p.text_muted)
                            .into_element(),
                    );
                let content = container(line).padding([0, 9]).center_y(36);
                list.push((
                    format!("provider:{}", v.id),
                    enz_pressable(content.into(), event(Message::Provider(Some(v.id.clone()))))
                        .id(format!("provider-{}", v.id).into())
                        .aria_label(format!("{}, {}", v.label(), v.data.models.len()))
                        .style(PressableStyle::Plain)
                        .into_element(),
                ));
                continue;
            }
            if query.is_empty() && s.provider.as_ref().is_some_and(|id| id != &v.id) {
                continue;
            }
            for m in &v.data.models {
                let name = &m.id;
                if !query.is_empty()
                    && !name.to_lowercase().contains(&query)
                    && !m
                        .name
                        .as_ref()
                        .is_some_and(|s| s.to_lowercase().contains(&query))
                    && !v.label().to_lowercase().contains(&query)
                {
                    continue;
                }
                let c = Choice {
                    model: name.clone(),
                    provider: v.id.clone(),
                };
                single = Some(Message::Choose(c.clone()));
                list.push((
                    format!("model:{}:{}", v.id, name),
                    model_row(
                        c,
                        (!query.is_empty() && mixed).then(|| v.label().to_owned()),
                    ),
                ));
            }
            if s.download.is_none() {
                for offer in &v.data.downloads {
                    if !query.is_empty()
                        && !offer.title.to_lowercase().contains(&query)
                        && !offer.id.to_lowercase().contains(&query)
                    {
                        continue;
                    }
                    let label = format!("{} · {}", offer.title, offer.size);
                    let action = Message::Download(offer.id.clone());
                    let line = row![
                        enz_icon("download").size(16.).into_element(),
                        enz_text(label.clone())
                            .size_px(13.)
                            .wrap(true)
                            .into_element()
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center);
                    list.push((
                        format!("download:{}", offer.id),
                        enz_pressable(
                            container(line).padding([0, 9]).center_y(38).into(),
                            event(action.clone()),
                        )
                        .id(format!("download-{}", offer.id).into())
                        .aria_label(format!("{} {label}", tr("shell-download")))
                        .style(PressableStyle::Plain)
                        .into_element(),
                    ));
                    single = Some(action);
                }
            }
        }
        if list.len() == 1
            && let Some(action) = single
        {
            search = search.on_submit(event(action));
        }
        if list.is_empty() {
            list.push((
                "empty".into(),
                container(
                    enz_text(s.catalogue.empty_message(s.provider.as_deref()))
                        .size_px(13.)
                        .color(p.text_muted)
                        .into_element(),
                )
                .center_x(Length::Fill)
                .center_y(54)
                .into(),
            ));
        }
        // Provider completions may insert earlier results while a row owns focus.
        let list = enzui_widgets::keyed_column::keyed_column(list)
            .spacing(2.)
            .width(Length::Fill);
        let results = enzui_widgets::max_height::MaxHeight::new(
            enzui_widgets::scrollable(list)
                .id(LIST)
                .height(Length::Shrink),
            278.,
        );
        let results = enzui_widgets::keyed_column::keyed_column(vec![
            ("header".into(), menu.into()),
            ("scroll".into(), results.into()),
        ])
        .spacing(if browse || (s.provider.is_some() && query.is_empty()) {
            7.
        } else {
            0.
        });
        column![results, divider(), search.into_element()]
            .spacing(7)
            .into()
    }
}
fn paint(color: iced::Color, r: f32) -> iced::widget::container::Style {
    iced::widget::container::Style {
        background: Some(color.into()),
        border: iced::Border::default().rounded(r),
        ..Default::default()
    }
}
impl State {
    fn mark(&self, id: &str, size: f32, ink: iced::Color) -> Element<'static, ShellMessage> {
        let brand = match self.catalogue.provider(id).map(|p| p.kind.as_str()) {
            Some("chatgpt-login") => "chatgpt",
            Some("local") => "local",
            _ => id,
        };
        let glyph = match brand {
            "local" => enz_icon("cpu"),
            _ if enzimos_shell::agent_accounts::name(brand).is_some() => enz_icon("bot"),
            "openai" | "chatgpt" => {
                static LOGO: std::sync::LazyLock<iced::widget::svg::Handle> =
                    std::sync::LazyLock::new(|| {
                        let svg = include_str!("../../../assets/brand/openai-blossom.svg")
                            .replace("0 0 716 716", "179 179 358 358");
                        iced::widget::svg::Handle::from_memory(svg.into_bytes())
                    });
                enzui_widgets::icon::enz_icon_from_handle(LOGO.clone())
            }
            "openrouter" => {
                static LOGO: std::sync::LazyLock<iced::widget::svg::Handle> =
                    std::sync::LazyLock::new(|| {
                        iced::widget::svg::Handle::from_memory(include_bytes!(
                            "../../../assets/brand/openrouter.svg"
                        ))
                    });
                enzui_widgets::icon::enz_icon_from_handle(LOGO.clone())
            }
            "groq" => {
                static LOGO: std::sync::LazyLock<iced::widget::svg::Handle> =
                    std::sync::LazyLock::new(|| {
                        iced::widget::svg::Handle::from_memory(include_bytes!(
                            "../../../assets/brand/groq.svg"
                        ))
                    });
                enzui_widgets::icon::enz_icon_from_handle(LOGO.clone())
            }
            _ => enz_icon("cloud"),
        };
        glyph.size(size).tint(ink).into_element()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_display_names_preserve_the_last_nonempty_component() {
        assert_eq!(short_name("moonshotai/Kimi-3.1"), "Kimi-3.1");
        assert_eq!(short_name("vendor/llm/超级模型/"), "超级模型");
        assert_eq!(short_name("Gemma"), "Gemma");
    }
}
