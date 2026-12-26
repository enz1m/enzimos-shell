use super::launcher::{self, Event, Layout, Spot, event};
use super::{Message, message};
use crate::{Message as ShellMessage, Shell};
use enzimos_shell::i18n::tr;
use enzimos_shell::search::Item;
use enzui_widgets::{
    icon::enz_icon,
    listbox_shape::{listbox, listbox_option},
    pressable::{PressableStyle, enz_pressable},
    scroll_view::enz_scroll_view,
    semantics_container::SemanticsContainer,
    text::{TextAlign, enz_text},
    toolbar_icon::enz_toolbar_icon,
};
use iced::{
    Element, Length,
    widget::{Space, column, container, row},
};

/// How far the apps fade out where the grid is cut.
const FADE: f32 = 20.0;

fn scaled(px: f32) -> f32 {
    enzui_theme::text_scale::effective().apply_px(px)
}

fn picture<'a>(
    item: &'a Item,
    size: f32,
    palette: &enzui_theme::Palette,
) -> Element<'a, ShellMessage> {
    let base: Element<'a, ShellMessage> = match &item.image {
        Some(path) => enzimos_shell::app_icons::icon(path, size).into_element(size),
        None => enz_icon(&item.icon)
            .size(size * 0.62)
            .tint(palette.text_muted)
            .into_element(),
    };
    match item.app_kind.web_app() {
        Some(info) => enzimos_shell::app_icons::web_app_badged(base, info.badge.as_deref(), size, palette),
        None => base,
    }
}

pub(super) fn spot_id(spot: Spot, item: Option<&Item>) -> iced::advanced::widget::Id {
    let zone = match spot {
        Spot::Everything => "quick-search-everything",
        Spot::Top(_) => "quick-search-top",
        Spot::All(_) => "quick-search-app",
        Spot::Recent(_) => "quick-search-recent",
        Spot::Place(_) => "quick-search-place",
    };
    enzui_core::identity::derive_id(zone, item.map_or("", |item| &item.id))
}

impl Shell {
    fn launcher_heading(&self, text: &'static str) -> Element<'_, ShellMessage> {
        container(
            enz_text(text)
                .size_px(scaled(12.0))
                .weight_rung(enzui_theme::WeightRung::Medium)
                .muted_on(
                    self.window_tokens(self.search.window)
                        .palette
                        .surface_elevated,
                )
                .no_wrap()
                .into_element(),
        )
        .padding(iced::Padding::ZERO.left(10.0).bottom(4.0))
        .height(launcher::heading_height())
        .align_y(iced::Alignment::End)
        .into()
    }

    /// What is above the apps: the way to all of them, or back.
    fn launcher_title(&self, layout: &Layout) -> Element<'_, ShellMessage> {
        let title = if layout.all {
            row![
                enz_toolbar_icon("chevron-left", event(Event::Everything(false)))
                    .aria_label(tr("shell-back"))
                    .tooltip("")
                    .id("quick-search-back".into())
                    .into_element(),
                self.launcher_heading(tr("shell-all-apps")),
            ]
        } else {
            let mut title = row![
                self.launcher_heading(tr("shell-apps")),
                Space::new().width(Length::Fill)
            ];
            if layout.more {
                title = title.push(self.launcher_everything());
            }
            title
        };
        title
            .height(launcher::heading_height())
            .align_y(iced::Alignment::Center)
            .into()
    }

    /// The button that shows all apps.
    fn launcher_everything(&self) -> Element<'_, ShellMessage> {
        let palette = self.window_tokens(self.search.window).palette;
        let chosen = self.search.launcher.at == Some(Spot::Everything);
        let fill = super::results::selection_fill(&palette);
        let words = row![
            enz_text(tr("shell-all-apps"))
                .size_px(scaled(12.0))
                .weight_rung(enzui_theme::WeightRung::Medium)
                .no_wrap()
                .announce(false)
                .into_element(),
            enz_icon("chevron-right")
                .size(scaled(12.0))
                .tint(palette.text_muted)
                .into_element(),
        ]
        .spacing(4)
        .align_y(iced::Alignment::Center);
        enz_pressable(
            container(words)
                .padding([0, 10])
                .center_y(launcher::heading_height() - 4.0)
                .style(move |_| container::Style {
                    background: chosen.then_some(fill.into()),
                    border: iced::border::rounded(8.0),
                    ..Default::default()
                })
                .into(),
            event(Event::Everything(true)),
        )
        .style(PressableStyle::Row)
        .embedded(true)
        .aria_label(tr("shell-all-apps"))
        .id(spot_id(Spot::Everything, None))
        .radius(8.0)
        .padding(0)
        .width(Length::Shrink)
        .into_element()
    }

    /// One thing to open: `content` with the shared press, selection and menu.
    fn launcher_entry<'a>(
        &'a self,
        spot: Spot,
        item: &Item,
        (index, count): (usize, usize),
        height: f32,
        content: Element<'a, ShellMessage>,
    ) -> Element<'a, ShellMessage> {
        let state = &self.search;
        let chosen = state.launcher.at == Some(spot);
        let fill = super::results::selection_fill(&self.window_tokens(state.window).palette);
        let id = spot_id(spot, Some(item));
        let body = container(content)
            .width(Length::Fill)
            .height(height)
            .align_y(iced::Alignment::Center)
            .style(move |_| container::Style {
                background: chosen.then_some(fill.into()),
                border: iced::border::rounded(12.0),
                ..Default::default()
            });
        let action = enz_pressable(
            body.into(),
            message(Message::Activate(state.model.ticket(item))),
        )
        .style(PressableStyle::Plain)
        .enabled(!state.action_busy)
        .embedded(true)
        .semantics(listbox_option(item.title.clone(), chosen, index + 1, count))
        .id(id.clone())
        .radius(12.0)
        .padding(0)
        .width(Length::Fill)
        .into_element();
        self.dock_search_host(item, id, action)
    }

    fn launcher_tile<'a>(&'a self, item: &'a Item) -> Element<'a, ShellMessage> {
        let palette = self.window_tokens(self.search.window).palette;
        column![
            container(picture(item, launcher::ICON, &palette))
                .center_x(Length::Fill)
                .center_y(launcher::ICON + 4.0),
            container(
                enz_text(&item.title)
                    .size_px(scaled(12.0))
                    .single_line_elided()
                    .full_width()
                    .align(TextAlign::Center)
                    .announce(false)
                    .into_element()
            )
            .height(launcher::label_height())
            .center_y(launcher::label_height()),
        ]
        .spacing(4)
        .padding([0, 4])
        .into()
    }

    fn launcher_grid<'a>(
        &'a self,
        layout: &Layout,
        items: Vec<&'a Item>,
        label: &'static str,
        spot: fn(usize) -> Spot,
    ) -> Element<'a, ShellMessage> {
        let dragged = self.search.launcher.drag.as_ref().map(|drag| &drag.item.id);
        let count = items.len();
        // Rows far from the viewport are only as tall as their apps.
        let seen = self.search.launcher.offset - layout.viewport
            ..self.search.launcher.offset + 2.0 * layout.viewport;
        let rows = items
            .chunks(layout.columns)
            .enumerate()
            .map(|(line, apps)| {
                let y = line as f32 * Layout::pitch();
                if !seen.contains(&y) {
                    return Space::new()
                        .width(Length::Fill)
                        .height(launcher::tile_height())
                        .into();
                }
                row(apps.iter().enumerate().map(|(column, item)| {
                    let index = line * layout.columns + column;
                    let lifted = dragged == Some(&item.id) && matches!(spot(0), Spot::Top(_));
                    let tile = if lifted {
                        Space::new().into()
                    } else {
                        self.launcher_tile(item)
                    };
                    container(self.launcher_entry(
                        spot(index),
                        item,
                        (index, count),
                        launcher::tile_height(),
                        tile,
                    ))
                    .width(layout.tile)
                    .into()
                }))
                .spacing(launcher::GAP)
                .into()
            });
        SemanticsContainer::new(
            container(column(rows).spacing(launcher::GAP)).width(Length::Fill),
            listbox(label),
        )
        .into()
    }

    fn launcher_letters(&self, layout: &Layout) -> Element<'_, ShellMessage> {
        let palette = self.window_tokens(self.search.window).palette;
        let here = self.launcher_letter(layout);
        let letters = self.search.launcher.letters();
        let height = (layout.viewport / letters.len().max(1) as f32).min(scaled(18.0));
        let size = (height * 0.72).min(scaled(11.0));
        container(column(letters.into_iter().map(|(letter, used)| {
            let on = here == Some(letter);
            let mark = container(
                enz_text(letter.to_string())
                    .size_px(size)
                    .weight_rung(if on {
                        enzui_theme::WeightRung::Bold
                    } else {
                        enzui_theme::WeightRung::Medium
                    })
                    .color(if on {
                        palette.text
                    } else if used {
                        palette.text_muted
                    } else {
                        palette.text_muted.scale_alpha(0.35)
                    })
                    .announce(used)
                    .into_element(),
            )
            .center_x(launcher::LETTERS_WIDTH)
            .center_y(height);
            if !used {
                return mark.into();
            }
            enz_pressable(mark.into(), event(Event::Letter(letter)))
                .style(PressableStyle::Plain)
                .embedded(true)
                .aria_label(letter.to_string())
                .min_hit(0.0)
                .radius(6.0)
                .padding(0)
                .width(launcher::LETTERS_WIDTH)
                .into_element()
        })))
        .center_y(layout.viewport)
        .into()
    }

    fn launcher_recent(&self, layout: &Layout) -> Element<'_, ShellMessage> {
        let palette = self.window_tokens(self.search.window).palette;
        let files = &self.search.launcher.places.recent[..layout.recent];
        let rows = files.chunks(2).enumerate().map(|(line, pair)| {
            let mut cells = row![].spacing(launcher::GAP);
            for column in 0..2 {
                let Some(item) = pair.get(column) else {
                    cells = cells.push(Space::new().width(Length::Fill));
                    continue;
                };
                let index = line * 2 + column;
                let content = row![
                    container(picture(item, 28.0, &palette)).center_x(30),
                    column![
                        enz_text(&item.title)
                            .size_px(scaled(13.0))
                            .single_line_elided()
                            .full_width()
                            .announce(false)
                            .into_element(),
                        enz_text(&item.subtitle)
                            .size_px(scaled(11.5))
                            .muted_on(palette.surface_elevated)
                            .single_line_elided()
                            .full_width()
                            .announce(false)
                            .into_element(),
                    ]
                    .width(Length::Fill),
                ]
                .spacing(10)
                .padding([0, 10])
                .align_y(iced::Alignment::Center);
                cells = cells.push(
                    container(self.launcher_entry(
                        Spot::Recent(index),
                        item,
                        (index, files.len()),
                        launcher::recent_height(),
                        content.into(),
                    ))
                    .width(Length::FillPortion(1)),
                );
            }
            cells.into()
        });
        SemanticsContainer::new(column(rows), listbox(tr("shell-recent-files"))).into()
    }

    fn launcher_places(&self, layout: &Layout) -> Element<'_, ShellMessage> {
        let palette = self.window_tokens(self.search.window).palette;
        let folders = &self.search.launcher.places.folders[..layout.places];
        let places = row(folders.iter().enumerate().map(|(index, item)| {
            let content = column![
                container(picture(item, 26.0, &palette)).center_x(Length::Fill),
                enz_text(&item.title)
                    .size_px(scaled(12.0))
                    .single_line_elided()
                    .full_width()
                    .align(TextAlign::Center)
                    .announce(false)
                    .into_element(),
            ]
            .spacing(3)
            .padding([0, 4]);
            self.launcher_entry(
                Spot::Place(index),
                item,
                (index, folders.len()),
                launcher::place_height(),
                content.into(),
            )
        }));
        SemanticsContainer::new(places, listbox(tr("shell-places"))).into()
    }

    /// The launcher under the search field.
    pub(super) fn search_launcher_view(&self) -> Element<'_, ShellMessage> {
        let state = &self.search;
        let tokens = self.window_tokens(state.window);
        let palette = &tokens.palette;
        let layout = self.launcher_layout();
        let apps: Element<'_, ShellMessage> = if layout.apps == 0 {
            container(
                enz_text(if state.apps_busy || !state.apps_ready {
                    tr("shell-finding-installed-applications")
                } else {
                    tr("shell-no-installed-applications-yet")
                })
                .size_px(scaled(13.0))
                .muted_on(palette.surface_elevated)
                .into_element(),
            )
            .center_x(Length::Fill)
            .center_y(layout.viewport)
            .into()
        } else {
            let grid = if layout.all {
                self.launcher_grid(
                    &layout,
                    state.launcher.apps.iter().collect(),
                    tr("shell-all-apps"),
                    Spot::All,
                )
            } else {
                self.launcher_grid(
                    &layout,
                    state.launcher.top(layout.apps),
                    tr("shell-pinned-and-most-used-apps"),
                    Spot::Top,
                )
            };
            let grid = column![grid, Space::new().height(launcher::GAP)].width(Length::Fill);
            let mut layers = iced::widget::stack![grid];
            if let Some(drag) = &state.launcher.drag {
                layers = layers.push(
                    iced::widget::pin(
                        container(self.launcher_tile(&drag.item))
                            .width(layout.tile)
                            .height(launcher::tile_height())
                            .align_y(iced::Alignment::Center),
                    )
                    .x(drag.at.x - layout.tile / 2.0)
                    .y(drag.at.y - launcher::tile_height() / 2.0),
                );
            }
            let area = enzimos_shell::tile_drag::tile_drag_area(
                layers,
                |point| self.launcher_grabs(point),
                |drag| event(Event::Drag(drag)),
            );
            let scroll = enz_scroll_view(area)
                .id(launcher::SCROLL_ID.into())
                .height(layout.viewport)
                .width(Length::Fill)
                .hide_scrollbar(layout.letters)
                .backdrop(palette.solid_backdrop(palette.surface))
                .keyboard_scroll(false)
                .on_scroll(|viewport| event(Event::Scrolled(viewport.absolute_offset().y)))
                .into_element();
            let below = layout.clipped_below(state.launcher.offset);
            let ground = match state.window.filter(|_| state.island.is_some()) {
                Some(window) => self.glass_tint(window, self.tokens().palette.surface),
                None => palette.surface_elevated,
            };
            // Rows that are not cut keep a fade too faint to see: the first one
            // drawn has to be compiled, which would hold up the first letter.
            let (fade, color) = if layout.all || below {
                (FADE, ground)
            } else {
                (launcher::GAP, ground.scale_alpha(0.004))
            };
            let scroll = enzui_widgets::scroll_fade_edge::scroll_fade_edges(
                scroll,
                super::view::list_fade(&tokens, state.launcher.offset > 0.5, below || !layout.all),
            )
            .width(fade)
            .color(color);
            if layout.letters {
                row![scroll, self.launcher_letters(&layout)].into()
            } else {
                scroll.into()
            }
        };
        let mut body = column![column![self.launcher_title(&layout), apps]]
            .spacing(launcher::SPACING)
            .width(Length::Fill);
        if layout.recent > 0 {
            body = body.push(column![
                self.launcher_heading(tr("shell-recent-files")),
                self.launcher_recent(&layout)
            ]);
        }
        if layout.places > 0 {
            body = body.push(column![
                row![
                    self.launcher_heading(tr("shell-places")),
                    Space::new().width(Length::Fill),
                    enz_toolbar_icon("plus", event(Event::AddPlace))
                        .aria_label(tr("shell-add-a-folder"))
                        .tooltip("")
                        .id("quick-search-add-place".into())
                        .into_element(),
                    // Not "Settings": the Settings app is among the apps.
                    enz_toolbar_icon("settings", message(Message::Settings))
                        .aria_label(tr("shell-quick-search-settings"))
                        .tooltip("")
                        .enabled(state.preedit.is_none())
                        .id("quick-search-settings".into())
                        .into_element(),
                ]
                .height(launcher::heading_height())
                .align_y(iced::Alignment::Center),
                self.launcher_places(&layout)
            ]);
        }
        body.into()
    }
}
