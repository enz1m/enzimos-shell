//! What Search found: the best match as a card with its actions, the rest in
//! rows below it, and where else to ask at the foot.

use super::{Message, State, launcher, message};
use crate::{Message as ShellMessage, Shell};
use enzimos_shell::i18n::tr;
use enzimos_shell::search::{Act, Category, Item, Target, Ticket, WEB_SEARCH};
use enzui_widgets::{
    button::{ButtonKind, ButtonSize, enz_button},
    icon::enz_icon,
    key_badge::enz_key_badge,
    listbox_shape::{listbox, listbox_notice, listbox_option},
    pressable::{PressableStyle, enz_pressable},
    scroll_view::enz_scroll_view,
    semantics_container::SemanticsContainer,
    text::enz_text,
};
use iced::{
    Element, Length,
    widget::{Space, column, container, row},
};

pub(super) const SCROLL_ID: &str = "quick-search-results";
pub(super) const CARD_ICON: f32 = 40.0;
const CARD_PADDING: f32 = 12.0;
pub(super) const ROW_ICON: f32 = 28.0;
const RADIUS: f32 = 12.0;
const FADE: f32 = 16.0;
// Actions of an app offered beside opening it; the rest are in its menu.
const MORE_ACTIONS: usize = 2;

pub(super) fn scaled(px: f32) -> f32 {
    enzui_theme::text_scale::effective().apply_px(px)
}
fn row_height(compact: bool) -> f32 {
    ((scaled(13.0) + scaled(11.5)) * 1.4).ceil() + if compact { 4.0 } else { 12.0 }
}
pub(super) fn footer_height() -> f32 {
    (scaled(13.0) * 1.4).ceil() + 14.0
}
fn rule() -> f32 {
    9.0
}

/// Uses an opaque accent tint to keep selection visible over glass.
pub(super) fn selection_fill(palette: &enzui_theme::Palette) -> iced::Color {
    let ground = iced::Color {
        a: 1.0,
        ..palette.background
    };
    let lit = 0.2126 * ground.r + 0.7152 * ground.g + 0.0722 * ground.b > 0.5;
    let f = if lit { 0.20 } else { 0.32 };
    iced::Color {
        r: ground.r + (palette.accent.r - ground.r) * f,
        g: ground.g + (palette.accent.g - ground.g) * f,
        b: ground.b + (palette.accent.b - ground.b) * f,
        a: 1.0,
    }
}

/// The keys that do something, as they look on the keyboard.
pub(crate) fn key_hint<'a>(keys: &[&'static str]) -> Element<'a, ShellMessage> {
    row(keys.iter().map(|key| enz_key_badge(*key).into_element()))
        .spacing(4)
        .align_y(iced::Alignment::Center)
        .into()
}

pub(super) fn result_id(item: &Item) -> iced::advanced::widget::Id {
    enzui_core::identity::derive_id("quick-search-result", &item.id)
}

pub(super) fn act_id(item: &Item, act: &Act) -> iced::advanced::widget::Id {
    let act = match act {
        Act::Open => "open",
        Act::ShowInFiles => "show-in-files",
        Act::Inside => "inside",
        Act::Entry(action) => action,
    };
    enzui_core::identity::derive_id("quick-search-act", &format!("{act}:{}", item.id))
}

pub(super) fn act_message(act: &Act, ticket: Ticket) -> Message {
    match act {
        Act::Open => Message::Activate(ticket),
        Act::ShowInFiles => Message::ShowInFiles(ticket.id),
        Act::Inside => Message::Tag(ticket.id),
        Act::Entry(action) => Message::Action(ticket.id, action.clone()),
    }
}

/// The actions shown in `room`, which always include the active one.
fn fitting(widths: &[f32], active: usize, room: f32) -> std::ops::Range<usize> {
    let mut used = 0.0;
    let mut fits = |width: &f32| {
        used += width;
        used <= room
    };
    let mut from = active;
    if active < widths.len() && fits(&widths[active]) {
        while from > 0 && fits(&widths[from - 1]) {
            from -= 1;
        }
    }
    let after = if from == 0 {
        widths[(active + 1).min(widths.len())..]
            .iter()
            .take_while(|width| fits(width))
            .count()
    } else {
        0
    };
    from..(active + 1 + after).min(widths.len())
}

impl State {
    /// What can be done with a result, and what it is called.
    fn acts<'a>(&self, item: &'a Item) -> Vec<(Act, &'a str)> {
        let mut acts = Vec::new();
        if item.target.is_some() {
            acts.push((Act::Open, item.verb));
        }
        if matches!(item.target, Some(Target::File { .. })) {
            acts.push((Act::ShowInFiles, tr("shell-show-in-files")));
        }
        let inside = self.offers_tag(item);
        if inside {
            acts.push((Act::Inside, tr("shell-search-inside")));
        }
        let more = item.actions.iter().take(MORE_ACTIONS - usize::from(inside));
        acts.extend(more.map(|action| (Act::Entry(action.id.clone()), action.name.as_str())));
        acts
    }
    /// What Enter does with the selected result `item`.
    pub(super) fn act(&self, item: &Item) -> Act {
        self.model
            .act
            .clone()
            .filter(|act| self.acts(item).iter().any(|(known, _)| known == act))
            .unwrap_or(Act::Open)
    }
    fn stepped(&self, delta: isize) -> Option<Act> {
        let item = self.model.selected_item()?;
        let acts = self.acts(item);
        let active = self.act(item);
        let at = acts.iter().position(|(act, _)| *act == active)?;
        let (next, _) = acts.get(at.checked_add_signed(delta)?)?;
        Some(next.clone())
    }
    pub(super) fn can_step(&self, delta: isize) -> bool {
        self.preedit.is_none()
            && self.alias.is_none()
            && !self.action_busy
            && !self.launcher_shown()
            && !self.writing()
            && self.stepped(delta).is_some()
    }
    pub(super) fn step(&mut self, delta: isize) {
        if self.can_step(delta) {
            self.model.act = self.stepped(delta);
        }
    }
    fn file_wait_notice(&self) -> Option<&'static str> {
        (self.file_busy
            && self.file_index.is_none()
            && self.model.category == Some(Category::Files))
        .then(|| tr("shell-indexing-chosen-folders"))
    }
    /// How many of the results are shown in the list, above the foot.
    pub(super) fn listed(&self) -> usize {
        self.model
            .results
            .iter()
            .position(Item::is_elsewhere)
            .unwrap_or(self.model.results.len())
    }
}

impl Shell {
    fn card_height(&self, item: &Item) -> f32 {
        let width = self.launcher_width() - 2.0 * CARD_PADDING - CARD_ICON - 12.0;
        let letters = item.title.chars().count() as f32;
        let lines = (letters * scaled(15.0) * 0.56 / width.max(1.0))
            .ceil()
            .clamp(1.0, 2.0);
        let text = lines * scaled(15.0) * 1.4 + scaled(12.0) * 1.4 + 3.0;
        let button = enzui_widgets::button::ButtonSize::Md.tokens().height;
        2.0 * CARD_PADDING + text.max(CARD_ICON) + 12.0 + button
    }
    /// The height of everything found, and of the foot below it.
    fn results_extent(&self) -> (f32, f32) {
        let model = &self.search.model;
        let listed = self.search.listed();
        let row = row_height(self.search.preferences.compact);
        let mut list = 0.0;
        for index in 0..listed {
            if model.heading(index).is_some() {
                list += launcher::heading_height();
            }
            list += if index == 0 && model.has_card() {
                self.card_height(&model.results[0])
            } else {
                row
            };
        }
        if listed == 0 {
            list = row;
        }
        let below = model.results.len() - listed;
        let foot = if below == 0 {
            0.0
        } else {
            rule() + below as f32 * footer_height()
        };
        (list, foot)
    }
    /// The height of the results when nothing needs to scroll.
    pub(super) fn results_height(&self) -> f32 {
        let (list, foot) = self.results_extent();
        list + foot
    }

    /// One result: `content` with the shared press, selection, menu and drag.
    fn search_entry<'a>(
        &'a self,
        index: usize,
        item: &Item,
        height: Option<f32>,
        padding: f32,
        rest: Option<iced::Color>,
        content: Element<'a, ShellMessage>,
    ) -> Element<'a, ShellMessage> {
        let state = &self.search;
        let selected = state.model.selected.as_ref() == Some(&item.id);
        let fill = selection_fill(&self.window_tokens(state.window).palette);
        let ready = state.alias.is_none() && state.preedit.is_none() && !state.action_busy;
        let mut body = container(content)
            .width(Length::Fill)
            .padding([if height.is_some() { 0.0 } else { padding }, padding])
            .style(move |_| container::Style {
                background: if selected { Some(fill) } else { rest }.map(Into::into),
                border: iced::border::rounded(RADIUS),
                ..Default::default()
            });
        if let Some(height) = height {
            body = body.center_y(height);
        }
        let id = result_id(item);
        let action = enz_pressable(
            body.into(),
            message(Message::Activate(state.model.ticket(item))),
        )
        .style(PressableStyle::Row)
        .enabled(ready)
        .embedded(true)
        .radius(RADIUS)
        .padding(0)
        .width(Length::Fill)
        .id(id.clone())
        .semantics(listbox_option(
            format!(
                "{}, {}, {}, {}",
                item.title,
                self.search
                    .acts(item)
                    .into_iter()
                    .find(|(act, _)| selected && *act == state.act(item))
                    .map_or(item.verb, |(_, name)| name),
                item.category.label(),
                item.subtitle
            ),
            selected,
            index + 1,
            state.model.results.len(),
        ))
        .into_element();
        let action = match item.target.as_ref() {
            Some(Target::File { path, .. }) if ready => {
                enzui_widgets::file_drag::enz_file_drag_source(action, [path.clone()])
                    .allows_captured_press(true)
                    .into()
            }
            _ => action,
        };
        self.dock_search_host(item, id, action)
    }

    fn search_picture<'a>(&self, item: &Item, size: f32) -> Element<'a, ShellMessage> {
        if let Some(tag) = &self.search.tag
            && tag.takes_text
            && tag.image == item.image
            && matches!(item.target, Some(Target::Provider { .. }))
        {
            return enzui_widgets::avatar::enz_avatar(&item.title)
                .avatar_size(size)
                .into_element();
        }
        let palette = &self.window_tokens(self.search.window).palette;
        let base: Element<'a, ShellMessage> = match &item.image {
            Some(path) => enzimos_shell::app_icons::icon(path, size).into_element(size),
            None => container(
                enz_icon(&item.icon)
                    .size(size * 0.64)
                    .tint(palette.text_muted)
                    .into_element(),
            )
            .center(size)
            .into(),
        };
        match item.app_kind.web_app() {
            Some(info) => enzimos_shell::app_icons::web_app_badged(base, info.badge.as_deref(), size, palette),
            None => base,
        }
    }

    /// The room a key and the gap before it take.
    fn enter_width(&self) -> f32 {
        scaled(12.0) * 5.0
    }

    /// The actions of a result as buttons, the one Enter runs in the accent
    /// colour. With `several`, a result that can only be opened has none.
    fn search_acts<'a>(
        &'a self,
        item: &'a Item,
        size: ButtonSize,
        room: f32,
        several: bool,
    ) -> Option<Element<'a, ShellMessage>> {
        let state = &self.search;
        let acts = state.acts(item);
        if several && acts.len() < 2 {
            return None;
        }
        let selected = state.model.selected.as_ref() == Some(&item.id);
        let ready = state.preedit.is_none() && !state.action_busy;
        let active = state.act(item);
        let at = acts.iter().position(|(act, _)| *act == active).unwrap_or(0);
        let tokens = size.tokens();
        let widths: Vec<f32> = acts
            .iter()
            .map(|(_, name)| {
                name.chars().count() as f32 * tokens.text_size * 0.56 + 2.0 * tokens.padding_x + 8.0
            })
            .collect();
        let shown = fitting(&widths, at, room);
        let buttons = acts
            .into_iter()
            .enumerate()
            .filter(|(index, _)| shown.contains(index))
            .map(|(index, (act, name))| {
                enz_button(name, message(act_message(&act, state.model.ticket(item))))
                    .kind(if selected && index == at {
                        ButtonKind::Accent
                    } else {
                        ButtonKind::Secondary
                    })
                    .size(size)
                    .enabled(ready)
                    .id(act_id(item, &act))
                    .into_element()
            });
        Some(
            row(buttons)
                .spacing(8)
                .align_y(iced::Alignment::Center)
                .into(),
        )
    }

    fn search_card<'a>(&'a self, item: &'a Item) -> Element<'a, ShellMessage> {
        let palette = self.window_tokens(self.search.window).palette;
        let selected = self.search.model.selected.as_ref() == Some(&item.id);
        let title = enz_text(&item.title)
            .size_px(scaled(15.0))
            .weight_rung(enzui_theme::WeightRung::Semibold)
            .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
            .lines(2)
            .ellipsis(iced::widget::text::Ellipsis::End)
            .full_width()
            .announce(false)
            .into_element();
        let kind = self.known_as(item).unwrap_or_else(|| {
            if item.is_installed_app() {
                tr("shell-app")
            } else {
                item.subtitle.as_str()
            }
            .to_owned()
        });
        let mut words = column![title].spacing(3).width(Length::Fill);
        if !kind.is_empty() {
            words = words.push(
                enz_text(kind)
                    .size_px(scaled(12.0))
                    .color(palette.text_muted)
                    .single_line_elided()
                    .full_width()
                    .announce(false)
                    .into_element(),
            );
        }
        let room = self.launcher_width() - 2.0 * CARD_PADDING - self.enter_width();
        let actions = container(self.search_acts(item, ButtonSize::Md, room, false))
            .width(Length::Fill)
            .clip(true);
        let foot = if selected && item.target.is_some() {
            row![actions, key_hint(&["Enter"])]
        } else {
            row![actions]
        };
        let content = column![
            row![self.search_picture(item, CARD_ICON), words]
                .spacing(12)
                .align_y(iced::Alignment::Center),
            foot.spacing(8).align_y(iced::Alignment::Center),
        ]
        .spacing(12);
        self.search_entry(
            0,
            item,
            None,
            CARD_PADDING,
            Some(palette.overlay_hover()),
            content.into(),
        )
    }

    fn known_as(&self, item: &Item) -> Option<String> {
        use enzimos_shell::settings_catalog::{SearchDestination, familiar};
        let alias = familiar(&self.search.model.query)?;
        let SearchDestination::External(app) = alias.destination else {
            return None;
        };
        let Target::App(target) = item.target.as_ref()? else {
            return None;
        };
        (app.id() == target.desktop_id()).then(|| alias.origin())
    }

    fn search_row<'a>(&'a self, index: usize, item: &'a Item) -> Element<'a, ShellMessage> {
        let palette = self.window_tokens(self.search.window).palette;
        let selected = self.search.model.selected.as_ref() == Some(&item.id);
        let title = enz_text(&item.title)
            .size_px(scaled(13.0))
            .weight_rung(enzui_theme::WeightRung::Medium)
            .single_line_elided()
            .full_width()
            .announce(false)
            .into_element();
        let mut words = column![title].width(Length::Fill);
        let why = self.known_as(item);
        if why.is_some() || (!item.is_installed_app() && !item.subtitle.is_empty()) {
            words = words.push(
                enz_text(why.unwrap_or_else(|| item.subtitle.clone()))
                    .size_px(scaled(11.5))
                    .color(palette.text_muted)
                    .single_line_elided()
                    .full_width()
                    .announce(false)
                    .into_element(),
            );
        }
        let mut content = row![self.search_picture(item, ROW_ICON), words]
            .spacing(12)
            .align_y(iced::Alignment::Center);
        if selected && item.target.is_some() {
            // The name keeps at least a third of the row.
            let room = self.launcher_width() * 0.66 - ROW_ICON - self.enter_width();
            if let Some(actions) = self.search_acts(item, ButtonSize::Sm, room, true) {
                content = content.push(actions);
            }
            content = content.push(key_hint(&["Enter"]));
        } else if let Some(when) = item.changed.and_then(super::tags::changed) {
            content = content.push(
                enz_text(when)
                    .size_px(scaled(11.5))
                    .color(palette.text_muted)
                    .no_wrap()
                    .announce(false)
                    .into_element(),
            );
        }
        self.search_entry(
            index,
            item,
            Some(row_height(self.search.preferences.compact)),
            10.0,
            None,
            content.into(),
        )
    }

    /// Where else to ask: always at the foot, in the same place.
    pub(super) fn search_elsewhere(&self) -> Option<Element<'_, ShellMessage>> {
        let state = &self.search;
        let from = state.listed();
        if from == state.model.results.len() {
            return None;
        }
        let palette = self.window_tokens(state.window).palette;
        let line = palette.border;
        let mut foot = column![
            container(
                container(Space::new().width(Length::Fill).height(1)).style(move |_| {
                    container::Style {
                        background: Some(line.into()),
                        ..Default::default()
                    }
                })
            )
            .padding([0, 8])
            .center_y(rule())
        ];
        for (index, item) in state.model.results.iter().enumerate().skip(from) {
            let selected = state.model.selected.as_ref() == Some(&item.id);
            let mut content = row![
                container(
                    enz_icon(&item.icon)
                        .size(16.0)
                        .tint(palette.text_muted)
                        .into_element()
                )
                .center_x(ROW_ICON),
                enz_text(&item.title)
                    .size_px(scaled(13.0))
                    .single_line_elided()
                    .full_width()
                    .announce(false)
                    .into_element(),
            ]
            .spacing(12)
            .align_y(iced::Alignment::Center);
            if selected {
                content = content.push(key_hint(&["Enter"]));
            } else if matches!(item.target, Some(Target::Ask(_))) {
                content = content.push(key_hint(&["Ctrl", "Enter"]));
            } else if item.id == WEB_SEARCH {
                content = content.push(key_hint(&["Shift", "Enter"]));
            }
            foot = foot.push(self.search_entry(
                index,
                item,
                Some(footer_height()),
                10.0,
                None,
                content.into(),
            ));
        }
        Some(foot.into())
    }

    fn search_notice(&self) -> String {
        let state = &self.search;
        let model = &state.model;
        if let Some(notice) = self.search_tag_notice() {
            notice
        } else if let Some(notice) = state.file_wait_notice() {
            notice.into()
        } else if state.apps_busy && !state.apps_ready {
            tr("shell-loading-applications").into()
        } else if model.category == Some(Category::Files)
            && model.query.chars().count() < 2
            && (state.tag.is_none() || !model.query.trim().is_empty())
        {
            tr("shell-type-at-least-two-characters-to-search-file-names").into()
        } else {
            tr("shell-no-matches").into()
        }
    }

    /// The results above the foot, in `height`.
    pub(super) fn search_results(&self, height: f32) -> Element<'_, ShellMessage> {
        let state = &self.search;
        let tokens = self.window_tokens(state.window);
        let palette = &tokens.palette;
        let model = &state.model;
        let listed = state.listed();
        let mut rows: Vec<(String, Element<'_, ShellMessage>)> = Vec::new();
        if listed == 0 {
            let notice = self.search_notice();
            rows.push((
                "notice".into(),
                SemanticsContainer::leaf(
                    container(
                        enz_text(notice.clone())
                            .size_px(scaled(13.0))
                            .color(palette.text_muted)
                            .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
                            .full_width()
                            .into_element(),
                    )
                    .padding([10, 10])
                    .width(Length::Fill),
                    listbox_notice(notice),
                )
                .into(),
            ));
        }
        for (index, item) in model.results.iter().enumerate().take(listed) {
            if let Some(heading) = model.heading(index) {
                // Decorative: each row already announces its own category, so a
                // heading node would make assistive technology say it twice.
                rows.push((
                    format!("heading:{}", item.id),
                    container(
                        enz_text(heading.to_owned())
                            .size_px(scaled(12.0))
                            .weight_rung(enzui_theme::WeightRung::Medium)
                            .color(palette.text_muted)
                            .single_line_elided()
                            .announce(false)
                            .into_element(),
                    )
                    .padding(iced::Padding::ZERO.left(10.0).bottom(4.0))
                    .height(launcher::heading_height())
                    .align_y(iced::Alignment::End)
                    .into(),
                ));
            }
            rows.push(if index == 0 && model.has_card() {
                (format!("card:{}", item.id), self.search_card(item))
            } else {
                (format!("result:{}", item.id), self.search_row(index, item))
            });
        }
        let list = SemanticsContainer::new(
            enzui_widgets::keyed_column::keyed_column(rows).width(Length::Fill),
            listbox(tr("shell-quick-search-results")),
        );
        let scroll = enz_scroll_view(list)
            .id(SCROLL_ID.into())
            .height(height)
            .width(Length::Fill)
            .backdrop(palette.solid_backdrop(palette.surface))
            .keyboard_scroll(false)
            .on_scroll(|viewport| message(Message::Scrolled(viewport.absolute_offset().y)))
            .into_element();
        let (content, _) = self.results_extent();
        enzui_widgets::scroll_fade_edge::scroll_fade_edges(
            scroll,
            super::view::list_fade(
                &tokens,
                state.results_offset > 0.5,
                state.results_offset + height + 1.0 < content,
            ),
        )
        .width(FADE)
        .color(match state.window.filter(|_| state.island.is_some()) {
            Some(window) => self.glass_tint(window, self.tokens().palette.surface),
            None => palette.surface_elevated,
        })
        .into()
    }
    /// The room the list has in the panel, above the foot and a message.
    pub(super) fn results_room(&self, height: f32) -> f32 {
        let join = self.search.island.map_or(0.0, |island| {
            island.attachment.join(f32::from(self.metrics.radius))
        });
        let (_, foot) = self.results_extent();
        let note = self
            .search_failure()
            .or(self.search.feedback.as_deref())
            .map_or(0.0, |_| launcher::NOTICE);
        let around = self.search_filters_height() + self.search_back_height();
        (height - join - super::geometry::chrome() - around - foot - note).max(0.0)
    }
    pub(super) fn search_reveal_selected(&mut self) -> iced::Task<ShellMessage> {
        let model = &self.search.model;
        let Some(index) = model.selected_index() else {
            return iced::Task::none();
        };
        if index == 0 {
            return self.search_results_top();
        }
        iced::advanced::widget::operate(enzui_core::focus::reveal_id(result_id(
            &model.results[index],
        )))
    }
    pub(super) fn search_results_top(&mut self) -> iced::Task<ShellMessage> {
        if self.search.results_offset < 0.5 {
            return iced::Task::none();
        }
        self.search.results_offset = 0.0;
        iced::widget::operation::scroll_to(
            SCROLL_ID,
            iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: 0.0 },
            iced::widget::operation::Animation::Instant,
        )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_active_action_always_fits() {
        let widths = [60.0, 100.0, 100.0];
        assert_eq!(super::fitting(&widths, 0, 170.0), 0..2);
        assert_eq!(super::fitting(&widths, 2, 170.0), 2..3);
        assert_eq!(super::fitting(&widths, 1, 20.0), 1..2);
        assert_eq!(super::fitting(&widths, 2, 300.0), 0..3);
    }
}
