//! Searching inside one app: its name becomes a tag in the field, and what is
//! typed after it is for that app alone.

use super::{
    Message, State, message,
    providers::{SETTINGS_PROVIDER, native_desktop_id},
    results::{footer_height, key_hint, scaled},
    support::perform,
};
use crate::{Message as ShellMessage, Shell};
use enzimos_shell::i18n::{self, tr};
use enzimos_shell::search::{
    self, Category, Item, Purpose, Target,
    files::{Dated, Filter, Kind as FileKind},
};
use enzimos_shell::{settings_catalog, tr};
use enzui_widgets::{
    button::{ButtonKind, ButtonSize, enz_button, enz_filter_chip},
    icon::enz_icon,
    pressable::{PressableStyle, enz_pressable},
    text::{TextSize, enz_text},
};
use iced::{
    Element, Length, Task,
    widget::{Space, column, container, row},
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

const FILES: &str = "dev.enzim.Files";
/// Lines of the text shown at once; more scroll.
const BUBBLE_LINES: f32 = 10.0;
const BUBBLE_PADDING: iced::Padding = iced::Padding {
    top: 8.0,
    right: 14.0,
    bottom: 8.0,
    left: 14.0,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Files,
    Settings,
    /// The app with this desktop entry, asked through its search provider.
    Provider(String),
}

/// How an app that was asked is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Answer {
    #[default]
    None,
    Waiting,
    Came,
    /// It is closed and cannot be started for this.
    Closed,
    Failed,
}

/// Who or what in the app the text is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Recipient {
    pub(super) title: String,
    id: String,
    query: String,
}

#[derive(Clone, Debug)]
pub(super) struct Tag {
    pub(super) kind: Kind,
    pub(super) label: Arc<str>,
    pub(super) icon: String,
    pub(super) image: Option<std::path::PathBuf>,
    pub(super) takes_text: bool,
    pub(super) to: Option<Recipient>,
    pub(super) answer: Answer,
    month: bool,
    file_kind: Option<FileKind>,
    dated: Option<Arc<Dated>>,
    total: usize,
}

impl State {
    pub(super) fn clear_tag(&mut self) {
        if self.tag.take().is_some() {
            self.model.purpose = Purpose::Find;
            if let Some(cancel) = self.dating.take() {
                cancel.store(true, Ordering::Release);
            }
        }
    }
    pub(super) fn within(&self, kind: &Kind) -> bool {
        self.tag.as_ref().is_some_and(|tag| tag.kind == *kind)
    }
    /// The app in the tag that answers through its provider.
    pub(super) fn tagged_provider(&self) -> Option<&str> {
        match &self.tag.as_ref()?.kind {
            Kind::Provider(desktop_id) => Some(desktop_id),
            _ => None,
        }
    }
    /// Whether text is being written for someone in the app.
    pub(super) fn writing(&self) -> bool {
        self.tag.as_ref().is_some_and(|tag| tag.to.is_some())
    }
    fn tag_for(&self, item: &Item) -> Option<Tag> {
        if !item.is_installed_app() {
            return None;
        }
        let known = item.id.strip_prefix("app:")?;
        let desktop_id = known
            .strip_prefix("desktop/")
            .or_else(|| known.strip_prefix("flatpak/"))
            .map(|entry| entry.strip_suffix(".desktop").unwrap_or(entry))
            .or_else(|| native_desktop_id(known))?;
        let shows = |category| self.preferences.shows(category);
        let (kind, takes_text) = if desktop_id == FILES {
            shows(Category::Files).then_some((Kind::Files, false))?
        } else if desktop_id == SETTINGS_PROVIDER {
            shows(Category::Actions).then_some((Kind::Settings, false))?
        } else {
            let entry = format!("{desktop_id}.desktop");
            let provider = self
                .providers
                .iter()
                .find(|provider| provider.declaration.desktop_id == entry)
                .filter(|provider| shows(Category::InApps) && self.provider_enabled(provider))?;
            (Kind::Provider(entry), provider.declaration.takes_text)
        };
        Some(Tag {
            kind,
            label: item.title.as_str().into(),
            icon: item.icon.clone(),
            image: item.image.clone(),
            takes_text,
            to: None,
            answer: Answer::None,
            month: false,
            file_kind: None,
            dated: None,
            total: 0,
        })
    }
    /// Whether Tab puts the selected app in the field.
    pub(super) fn can_tag(&self) -> bool {
        self.showing
            && !self.model.query.trim().is_empty()
            && self.model.category.is_none()
            && self.preedit.is_none()
            && self.alias.is_none()
            && !self.action_busy
            && self
                .model
                .selected_item()
                .is_some_and(|item| self.offers_tag(item))
    }
    pub(super) fn offers_tag(&self, item: &Item) -> bool {
        self.tag.is_none() && self.tag_for(item).is_some()
    }
}

pub(super) fn is_tab(key: &iced::keyboard::Key, modifiers: iced::keyboard::Modifiers) -> bool {
    *key == iced::keyboard::Key::Named(iced::keyboard::key::Named::Tab) && modifiers.is_empty()
}

fn month_start() -> i64 {
    use chrono::{Datelike, TimeZone};
    let first = chrono::Local::now().date_naive().with_day(1);
    first
        .and_then(|day| day.and_hms_opt(0, 0, 0))
        .and_then(|start| chrono::Local.from_local_datetime(&start).earliest())
        .map_or(0, |start| start.timestamp())
}

/// When a file was changed: the time today, the date before that.
pub(super) fn changed(seconds: i64) -> Option<String> {
    use chrono::TimeZone;
    let time = chrono::Local.timestamp_opt(seconds, 0).single()?;
    Some(if time.date_naive() == chrono::Local::now().date_naive() {
        i18n::time(&time, true)
    } else {
        i18n::date(time.date_naive(), false)
    })
}

impl Shell {
    /// Puts the app `id` in the field as a tag.
    pub(super) fn search_add_tag(&mut self, id: &str) -> Task<ShellMessage> {
        let tag = self
            .search
            .model
            .results
            .iter()
            .find(|item| item.id == id)
            .filter(|_| self.search.tag.is_none())
            .and_then(|item| self.search.tag_for(item));
        let Some(tag) = tag else {
            return Task::none();
        };
        self.search_used(id);
        let category = match tag.kind {
            Kind::Files => Category::Files,
            Kind::Settings => Category::Actions,
            Kind::Provider(_) => Category::InApps,
        };
        self.search.tag = Some(tag);
        self.search_step(Purpose::Within, Some(category))
    }

    fn search_step(&mut self, purpose: Purpose, category: Option<Category>) -> Task<ShellMessage> {
        let from = self.search_paint_height();
        self.search.feedback = None;
        self.search.model.purpose = purpose;
        self.search.model.set_query(String::new());
        self.search.model.set_category(category);
        self.search.provider_results.clear();
        if category.is_none() {
            self.launcher_reset();
        }
        let providers = self.search_ask_providers();
        self.search_recompute();
        self.animate_search_height(from, self.search_surface_size().height);
        Task::batch([
            iced::widget::operation::focus("quick-search-input"),
            self.search_results_top(),
            providers,
            self.search_read_dates(),
            self.refresh_overview_search(),
        ])
    }

    /// Takes the last tag away. Nothing happens without one.
    pub(super) fn search_step_back(&mut self) -> Task<ShellMessage> {
        if self.search.action_busy {
            return Task::none();
        }
        let Some(tag) = &mut self.search.tag else {
            return Task::none();
        };
        if tag.to.take().is_some() {
            return self.search_step(Purpose::Within, Some(Category::InApps));
        }
        self.search.clear_tag();
        self.search_step(Purpose::Find, None)
    }

    /// Goes on to the text when `target` was chosen in an app that takes some.
    pub(super) fn search_write_to(
        &mut self,
        id: &str,
        target: &Target,
    ) -> Option<Task<ShellMessage>> {
        let Target::Provider {
            id: known, query, ..
        } = target
        else {
            return None;
        };
        let results = &self.search.model.results;
        let title = results.iter().find(|item| item.id == id)?.title.clone();
        let tag = self
            .search
            .tag
            .as_mut()
            .filter(|tag| tag.takes_text && tag.to.is_none())?;
        tag.to = Some(Recipient {
            title,
            id: known.clone(),
            query: query.clone(),
        });
        Some(self.search_step(Purpose::Text, Some(Category::InApps)))
    }

    /// Reads when the files were changed, for as long as Files is the tag.
    pub(super) fn search_read_dates(&mut self) -> Task<ShellMessage> {
        let state = &mut self.search;
        let Some((tag, index)) = state
            .tag
            .as_ref()
            .filter(|tag| tag.kind == Kind::Files)
            .zip(state.file_index.clone())
        else {
            return Task::none();
        };
        let read = tag
            .dated
            .as_ref()
            .is_some_and(|dated| Arc::ptr_eq(&dated.index, &index));
        if read || state.dating.is_some() {
            return Task::none();
        }
        let cancel = Arc::new(AtomicBool::new(false));
        state.dating = Some(Arc::clone(&cancel));
        perform(
            async move {
                let stop = Arc::clone(&cancel);
                tokio::task::spawn_blocking(move || Arc::new(Dated::read(index, &stop)))
                    .await
                    .ok()
                    .filter(|_| !cancel.load(Ordering::Acquire))
            },
            Message::Dated,
        )
    }
    pub(super) fn search_dated(&mut self, dated: Option<Arc<Dated>>) -> Task<ShellMessage> {
        let Some(dated) = dated else {
            return Task::none();
        };
        self.search.dating = None;
        if let Some(tag) = &mut self.search.tag {
            tag.dated = Some(dated);
        }
        self.search_recompute();
        self.search_read_dates()
    }

    pub(super) fn search_filter(
        &mut self,
        change: impl FnOnce(&mut bool, &mut Option<FileKind>),
    ) -> Task<ShellMessage> {
        let Some(tag) = &mut self.search.tag else {
            return Task::none();
        };
        change(&mut tag.month, &mut tag.file_kind);
        self.search.model.set_category(self.search.model.category);
        self.search_recompute();
        Task::batch([
            iced::widget::operation::focus("quick-search-input"),
            self.search_results_top(),
        ])
    }

    /// What the app in the tag has, instead of the results of a search.
    pub(super) fn search_tagged(&mut self) -> Option<Vec<Item>> {
        let query = self.search.model.query.trim().to_owned();
        let tag = self.search.tag.as_ref()?;
        Some(match &tag.kind {
            Kind::Files => {
                let filter = Filter {
                    since: tag.month.then(month_start),
                    kind: tag.file_kind,
                };
                let (total, items) = match (&tag.dated, &self.search.file_index) {
                    (Some(dated), _) => dated.list(&query, filter, search::MAX_RESULTS),
                    (None, Some(index)) if filter == Filter::default() => {
                        index.list(&query, search::MAX_RESULTS)
                    }
                    _ => (0, Vec::new()),
                };
                if let Some(tag) = &mut self.search.tag {
                    tag.total = total;
                }
                items
            }
            Kind::Settings if query.is_empty() => {
                let platform = self.system.platform.as_ref();
                settings_catalog::Category::ALL
                    .into_iter()
                    .filter(|page| enzimos_shell::platform::shows(platform, page.page()))
                    .map(|page| {
                        Item::new(
                            format!("setting:{}", page.page()),
                            Category::Actions,
                            page.title(),
                            "",
                            tr("shell-open"),
                            page.icon(),
                            Some(Target::Settings(page.page())),
                        )
                    })
                    .collect()
            }
            Kind::Settings => {
                let mut commands = self.search_commands();
                commands.retain(|item| item.id.starts_with("setting:"));
                search::rank(
                    &commands,
                    &query,
                    Some(Category::Actions),
                    &self.search.preferences,
                )
                .into_iter()
                .map(|(_, item)| item)
                .collect()
            }
            Kind::Provider(desktop_id) => match &tag.to {
                None => self.search.provider_results.clone(),
                Some(to) => self
                    .search
                    .providers
                    .iter()
                    .find(|provider| provider.declaration.desktop_id == *desktop_id)
                    .map(|provider| {
                        Item::new(
                            "write",
                            Category::InApps,
                            tr!("shell-open-in-app", "arg0" => tag.label.to_string()),
                            to.title.clone(),
                            tr("shell-open"),
                            tag.icon.clone(),
                            Some(Target::Provider {
                                provider: Box::new(provider.declaration.clone()),
                                id: to.id.clone(),
                                query: to.query.clone(),
                                text: (!query.is_empty()).then_some(query),
                            }),
                        )
                    })
                    .into_iter()
                    .collect(),
            },
        })
    }

    /// What to say when the app in the tag has nothing to show.
    pub(super) fn search_tag_notice(&self) -> Option<String> {
        let state = &self.search;
        let tag = state.tag.as_ref()?;
        let app = || tag.label.to_string();
        let typed = state.model.query.trim().chars().count();
        let narrowed = tag.month || tag.file_kind.is_some();
        Some(match (&tag.kind, tag.answer) {
            (Kind::Files, _) if typed != 1 && tag.dated.is_none() => {
                tr("shell-looking-through-your-folders").into()
            }
            (Kind::Files, _) if narrowed && typed != 1 => {
                tr("shell-nothing-with-these-filters").into()
            }
            (Kind::Provider(_), Answer::Waiting) => tr!("shell-asking-app", "arg0" => app()),
            (Kind::Provider(_), Answer::Closed) => {
                tr!("shell-open-app-to-search-it", "arg0" => app())
            }
            (Kind::Provider(_), Answer::Failed) => tr!("shell-app-did-not-answer", "arg0" => app()),
            (Kind::Provider(_), Answer::None) => tr!("shell-type-to-search-app", "arg0" => app()),
            _ => return None,
        })
    }

    /// The height of the count and filters above the files.
    pub(super) fn search_filters_height(&self) -> f32 {
        if self.search.within(&Kind::Files) {
            ButtonSize::Sm
                .tokens()
                .height
                .max(scaled(12.0) * 1.4)
                .ceil()
                + 8.0
        } else {
            0.0
        }
    }
    /// The height of the line that says how to go back.
    pub(super) fn search_back_height(&self) -> f32 {
        if self.search.tag.is_some() && !self.search.writing() {
            footer_height()
        } else {
            0.0
        }
    }

    pub(super) fn search_filters(&self) -> Option<Element<'_, ShellMessage>> {
        let tag = self
            .search
            .tag
            .as_ref()
            .filter(|tag| tag.kind == Kind::Files)?;
        let searching = !self.search.model.query.trim().is_empty();
        let count = if searching {
            i18n::count("shell-files-found", tag.total as i64)
        } else {
            tr("shell-newest-files").into()
        };
        let chip = |label, icon: &str, on, change| {
            enz_filter_chip(label, on, message(change))
                .icon(icon)
                .into_element()
        };
        Some(
            container(
                row![
                    self.search_quiet(count),
                    chip(
                        tr("shell-this-month"),
                        "calendar",
                        tag.month,
                        Message::ThisMonth
                    ),
                    chip(
                        tr("shell-pdf"),
                        "file-text",
                        tag.file_kind == Some(FileKind::Pdf),
                        Message::FileKind(FileKind::Pdf)
                    ),
                    chip(
                        tr("shell-pictures"),
                        "image",
                        tag.file_kind == Some(FileKind::Pictures),
                        Message::FileKind(FileKind::Pictures)
                    ),
                ]
                .spacing(6)
                .align_y(iced::Alignment::Center),
            )
            .padding(iced::Padding::ZERO.left(10.0).right(4.0).bottom(8.0))
            .center_y(self.search_filters_height())
            .into(),
        )
    }

    fn search_quiet(&self, text: impl Into<String>) -> Element<'_, ShellMessage> {
        enz_text(text.into())
            .size_px(scaled(12.0))
            .color(self.window_tokens(self.search.window).palette.text_muted)
            .single_line_elided()
            .full_width()
            .into_element()
    }

    pub(super) fn search_back_line(&self) -> Option<Element<'_, ShellMessage>> {
        let tag = self.search.tag.as_ref()?;
        let mut line = row![
            key_hint(&["Esc"]),
            self.search_quiet(tr("shell-goes-back-a-step"))
        ]
        .spacing(8)
        .align_y(iced::Alignment::Center);
        let more = tag.total.saturating_sub(self.search.model.results.len());
        if tag.kind == Kind::Files && more > 0 {
            line = line.push(
                enz_text(i18n::count("shell-more-files", more as i64))
                    .size_px(scaled(12.0))
                    .color(self.window_tokens(self.search.window).palette.text_muted)
                    .no_wrap()
                    .into_element(),
            );
        }
        Some(
            container(line)
                .padding([0, 10])
                .center_y(footer_height())
                .into(),
        )
    }

    fn bubble_lines(&self) -> f32 {
        let width = self.launcher_width() * 0.8 - BUBBLE_PADDING.x();
        let letters = self.search.model.query.trim().chars().count() as f32;
        (letters * scaled(13.0) * 0.56 / width.max(1.0))
            .ceil()
            .clamp(1.0, BUBBLE_LINES)
    }
    fn bubble_height(&self) -> f32 {
        self.bubble_lines() * (scaled(13.0) * 1.4).ceil() + BUBBLE_PADDING.y()
    }
    pub(super) fn search_writing_height(&self) -> f32 {
        self.bubble_height() + 16.0 + ButtonSize::Md.tokens().height + 8.0
    }

    /// The text for someone, and what happens with it.
    pub(super) fn search_writing(&self) -> Element<'_, ShellMessage> {
        let state = &self.search;
        let palette = self.window_tokens(state.window).palette;
        let text = state.model.query.trim();
        let fill = palette.overlay_hover();
        let words = enz_text(if text.is_empty() {
            tr("shell-write-something-or-just-open-the-chat")
        } else {
            text
        })
        .size_px(scaled(13.0))
        .wrapping(iced::widget::text::Wrapping::WordOrGlyph);
        let bubble: Element<'_, ShellMessage> = if text.is_empty() {
            container(words.color(palette.text_muted).into_element())
                .padding(BUBBLE_PADDING.left(10.0))
                .into()
        } else {
            row![
                Space::new().width(Length::Fill),
                container(words.into_element())
                    .width(Length::Fit.max(self.launcher_width() * 0.8))
                    .padding(BUBBLE_PADDING)
                    .style(move |_| container::Style {
                        background: Some(fill.into()),
                        border: iced::border::rounded(16.0),
                        ..Default::default()
                    })
            ]
            .into()
        };
        let mut foot = row![
            key_hint(&["Esc"]),
            self.search_quiet(tr("shell-goes-back-a-step"))
        ]
        .spacing(8)
        .align_y(iced::Alignment::Center);
        if let Some(item) = state.model.results.first() {
            foot = foot
                .push(
                    enz_button(
                        item.title.clone(),
                        message(Message::Activate(state.model.ticket(item))),
                    )
                    .kind(ButtonKind::Accent)
                    .enabled(state.preedit.is_none() && !state.action_busy)
                    .id("quick-search-open".into())
                    .into_element(),
                )
                .push(key_hint(&["Enter"]));
        }
        column![
            iced::widget::scrollable(bubble)
                .anchor_bottom()
                .width(Length::Fill)
                .height(Length::Fit.max(self.bubble_height())),
            Space::new().height(Length::Fill),
            container(foot).padding(iced::Padding::ZERO.left(10.0).right(4.0).bottom(8.0)),
        ]
        .width(Length::Fill)
        .height(self.search_writing_height())
        .into()
    }

    /// The tags in the field, in front of the words.
    pub(super) fn search_tokens(&self, fill: iced::Color) -> Vec<Element<'_, ShellMessage>> {
        let state = &self.search;
        if state.alias.is_some() {
            return Vec::new();
        }
        let label = |text: String| {
            enz_text(text)
                .size(TextSize::Footnote)
                .weight_rung(enzui_theme::WeightRung::Medium)
                .no_wrap()
                .into_element()
        };
        let token = |content: Element<'static, ShellMessage>| {
            container(content)
                .padding([4, 10])
                .style(move |_| container::Style {
                    background: Some(fill.into()),
                    border: iced::border::rounded(9.0),
                    ..Default::default()
                })
        };
        let Some(tag) = &state.tag else {
            return state
                .model
                .category
                .map(|category| token(label(category.label().into())).into())
                .into_iter()
                .collect();
        };
        let size = scaled(16.0);
        let picture = match &tag.image {
            Some(path) => enzimos_shell::app_icons::icon(path, size).into_element(size),
            None => enz_icon(&tag.icon).size(size).into_element(),
        };
        let back = |content, name: String| {
            enz_pressable(token(content).into(), message(Message::StepBack))
                .style(PressableStyle::Row)
                .embedded(true)
                .radius(9.0)
                .padding(0)
                .width(Length::Shrink)
                .aria_label(tr!("shell-remove-tag", "arg0" => name))
                .into_element()
        };
        let app = row![picture, label(tag.label.to_string())]
            .spacing(6)
            .align_y(iced::Alignment::Center);
        let mut tokens = vec![back(app.into(), tag.label.to_string())];
        if let Some(to) = &tag.to {
            let short: String = to.title.chars().take(24).collect();
            tokens.push(back(label(short), to.title.clone()));
        }
        tokens
    }
    pub(super) fn search_placeholder(&self) -> String {
        match (&self.search.tag, self.search.model.category) {
            (Some(tag), _) if tag.to.is_some() => tr("shell-your-text").into(),
            (Some(tag), _) if tag.takes_text => tr("shell-name").into(),
            (Some(tag), _) if tag.kind == Kind::Files => tr("shell-file-name").into(),
            (Some(tag), _) => tr!("shell-search-in-2", "arg0" => tag.label.to_string()),
            (None, Some(category)) => category.label().into(),
            (None, None) => tr("shell-search-apps-files-and-settings").into(),
        }
    }
}
