use super::support::{CARD_OUTER_PADDING, CARD_PADDING, FIELD_SIZE};
use super::{Message, message, source_chord};
use crate::{Message as ShellMessage, Shell};
use enzimos_shell::i18n::tr;
use enzimos_shell::search::Ticket;
use enzimos_shell::tr;
use enzui_widgets::{
    icon::enz_icon,
    motion::{MotionEffect, motion},
    search_field::enz_search_field,
    text::{TextSize, enz_text},
    text_field::enz_text_field,
    toolbar_icon::enz_toolbar_icon,
};
use iced::{
    Element, Length,
    widget::{column, container, row},
};

impl Shell {
    pub(crate) fn quick_search_view(&self) -> Element<'_, ShellMessage> {
        let state = &self.search;
        let composing = state.preedit.is_some();
        let expanded = self.search_expanded();
        let palette = self.window_tokens(state.window).palette;
        let mut input_palette = palette.clone();
        // The launcher is one search surface; its always-focused input needs no inner ring.
        input_palette.focus_ring = iced::Color::TRANSPARENT;
        input_palette.field_border = iced::Color::TRANSPARENT;
        input_palette.field_border_strong = iced::Color::TRANSPARENT;
        input_palette.field = over(palette.surface, palette.overlay_hover());
        let theme = self.tokens();
        let button_radius = theme.radius.step(theme.shape.button);
        let input_radius = (f32::from(self.metrics.radius) - 6.0).max(8.0);
        if composing && state.alias.is_none() {
            // SearchField shares a role between its preedit-unaware placeholder and icon;
            // restore only the decorative icon without replacing or renaming the input.
            input_palette.text_muted.a = 0.0;
        }
        let size = state
            .surface_size
            .unwrap_or_else(|| self.search_window_extent());
        let paint_height = self.search_paint_height();
        let maximum = state.geometry.as_ref().map_or(size, |g| g.0);
        let compact = state.preferences.compact;
        let capacity = if state.alias.is_some() {
            usize::from(maximum.height >= 320.0)
        } else {
            self.search_capacity()
        };
        let visible = enzui_core::palette::window_from(
            state.model.results.len(),
            capacity.max(1),
            state.model.selected_index(),
            state.model.window_start,
        );
        let launcher = state.launcher_shown();
        let active = if launcher {
            state.launcher.at.and_then(|spot| {
                let item = state.launcher.item(spot)?;
                Some(super::launcher_view::spot_id(spot, item))
            })
        } else {
            state
                .model
                .selected_index()
                .filter(|index| !composing && visible.contains(*index))
                .and_then(|index| state.model.results.get(index))
                .map(|item| enzui_core::identity::derive_id("quick-search-result", &item.id))
        };
        let input = enz_search_field(&state.model.query, |query| message(Message::Query(query)))
            .placeholder(tr("shell-search-apps-files-and-settings"))
            .palette(input_palette)
            .id("quick-search-input")
            .radius(input_radius)
            .size(FIELD_SIZE)
            .active_descendant(active)
            .width(Length::Fill)
            .enabled(state.alias.is_none() && !state.action_busy)
            .into_element();
        let input_size = FIELD_SIZE.tokens();
        let composing_icon = container(
            enz_icon("action.search")
                .size(18.0)
                .tint(palette.text_muted)
                .opacity(if composing && state.alias.is_none() {
                    1.0
                } else {
                    0.0
                })
                .into_element(),
        )
        .padding(iced::Padding::default().left(input_size.padding_x))
        .align_y(iced::Alignment::Center)
        .height(input_size.height)
        .width(Length::Fill);
        let heading = iced::widget::stack![input, composing_icon].width(Length::Fill);
        let failure = self.search_failure();
        let feedback = failure.or(state.feedback.as_deref());
        let presentation_key = if launcher {
            // One tree while it shows, so it keeps its scroll position.
            format!("launcher:{}", state.launcher.opening)
        } else {
            format!(
                "{}:{}:{}:{}:{}:{:?}:{feedback:?}",
                state.model.generation,
                visible.start,
                visible.len,
                size.width.to_bits(),
                size.height.to_bits(),
                state.alias.as_ref().map(|a| &a.0)
            )
        };
        let feedback_view = feedback.map(|text| {
            enz_text(text)
                .size(TextSize::Caption)
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
                .lines(2)
                .ellipsis(iced::widget::text::Ellipsis::End)
                .full_width()
                .color(if failure.is_some() {
                    palette.tone_error_fg
                } else {
                    palette.text_muted
                })
                .into_element()
        });
        let mut body = column![]
            .spacing(6)
            .width(Length::Fill)
            .height(Length::Fill);
        if launcher {
            body = column![self.search_launcher_view()].width(Length::Fill);
            if let Some(text) = feedback {
                body = body.push(
                    container(
                        enz_text(text)
                            .size(TextSize::Caption)
                            .lines(2)
                            .ellipsis(iced::widget::text::Ellipsis::End)
                            .full_width()
                            .color(if failure.is_some() {
                                palette.tone_error_fg
                            } else {
                                palette.text_muted
                            })
                            .into_element(),
                    )
                    .padding([0, 8])
                    .center_y(self.launcher_layout().notice),
                );
            }
        } else if capacity > 0 {
            let list = self.search_results(visible.start, visible.len, compact);
            body = body.push(iced::widget::mouse_area(list).on_scroll(|delta| {
                let amount = match delta {
                    iced::mouse::ScrollDelta::Lines { y, .. } => y,
                    iced::mouse::ScrollDelta::Pixels { y, .. } => y / 32.0,
                };
                message(Message::Navigate(if amount > 0.0 {
                    -3
                } else if amount < 0.0 {
                    3
                } else {
                    0
                }))
            }));
        }
        let mut alias_footer: Option<Element<'_, ShellMessage>> = None;
        if let Some((id, title)) = &state.alias {
            let identity = format!("{}:{id}", state.epoch);
            let mut footer = Vec::new();
            if let Some(feedback) = feedback_view.filter(|_| !launcher) {
                footer.push((format!("{identity}:feedback"), feedback));
            }
            footer.push((
                format!("{identity}:label"),
                enz_text(if composing {
                    tr("shell-finish-composing-the-quick-key").to_owned()
                } else {
                    tr!("shell-quick-key-for", "arg0" => title.clone())
                })
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
                .lines(2)
                .ellipsis(iced::widget::text::Ellipsis::End)
                .full_width()
                .into_element(),
            ));
            footer.push((
                format!("{identity}:editor"),
                row![
                    container(
                        enz_text_field(
                            "",
                            enzimos_shell::i18n::current().text("shell-2-16-letters-or-digits"),
                            &state.alias_draft,
                            |value| message(Message::AliasDraft(value))
                        )
                        .id("quick-search-alias".into())
                        .into_element()
                    )
                    .width(Length::Fill),
                    enzui_widgets::keyed_column::keyed_column(vec![(
                        format!("{presentation_key}:{composing}"),
                        row![
                            enzui_widgets::button::enz_button(
                                enzimos_shell::i18n::tr("shell-save"),
                                message(Message::AliasSave)
                            )
                            .enabled(!composing)
                            .into_element(),
                            enzui_widgets::button::enz_button(
                                tr("shell-cancel"),
                                message(Message::AliasCancel)
                            )
                            .into_element(),
                        ]
                        .spacing(8)
                        .into()
                    )]),
                ]
                .spacing(8)
                .into(),
            ));
            alias_footer = Some(
                enzui_widgets::keyed_column::keyed_column(footer)
                    .spacing(8.0)
                    .width(Length::Fill)
                    .into(),
            );
        } else {
            if let Some(feedback) = feedback_view.filter(|_| !launcher) {
                body = body.push(feedback);
            }
            let selected = state.model.selected_item();
            let ticket = selected.map_or_else(
                || Ticket {
                    generation: state.model.generation,
                    id: String::new(),
                },
                |item| state.model.ticket(item),
            );
            let persistent = selected.is_some_and(|item| {
                item.target.is_some()
                    && ["app:", "setting:", "action:"]
                        .iter()
                        .any(|prefix| item.id.starts_with(prefix))
            });
            let favorite =
                selected.is_some_and(|item| state.preferences.favorites.contains(&item.id));
            // Keep the active filter visible even when disabled; offer other categories only if
            // they can return results.
            let offered = state.preferences.offered_categories(state.model.category);
            let options = std::iter::once(tr("shell-all").to_owned())
                .chain(offered.iter().map(|category| {
                    if state.preferences.shows(*category) {
                        category.label().to_owned()
                    } else {
                        tr!("shell-off-2", "arg0" => category.label().to_owned())
                    }
                }))
                .collect();
            let selected_source = Some(
                state
                    .model
                    .category
                    .and_then(|category| {
                        offered
                            .iter()
                            .position(|value| *value == category)
                            .map(|index| index + 1)
                    })
                    .unwrap_or(0),
            );
            let routes = offered;
            let source = enzui_widgets::combo_box::enz_combo_box("", options, None, |_| {
                message(Message::Tick)
            })
            .variant(enzui_widgets::tokens::FieldVariant::Inline)
            .size(enzui_widgets::text_field::TextFieldSize::Sm)
            .radius(button_radius)
            .palette(theme.palette)
            .selected_index(selected_source)
            .aria_label(enzimos_shell::i18n::tr("shell-search-in"))
            .on_select_index(move |index| {
                message(Message::Category(
                    index
                        .checked_sub(1)
                        .and_then(|index| routes.get(index))
                        .copied(),
                ))
            })
            .id("quick-search-source".into())
            .enabled(!state.action_busy && !composing)
            .into_element();
            let source = enzui_widgets::keyed_column::keyed_column(vec![(
                format!(
                    "{}:{}:{:?}",
                    state.epoch, state.source_revision, state.model.category
                ),
                source,
            )]);
            if !launcher {
                body = body.push(
                    row![
                        container(source).width(Length::Fixed(if size.width < 400.0 {
                            100.0
                        } else {
                            130.0
                        })),
                        iced::widget::space().width(Length::Fill),
                        enz_toolbar_icon(
                            if favorite { "star-off" } else { "star" },
                            message(Message::Favorite(ticket.clone()))
                        )
                        .aria_label(if favorite {
                            tr("shell-remove-favorite")
                        } else {
                            tr("shell-add-favorite")
                        })
                        .tooltip(if favorite {
                            tr("shell-remove-favorite")
                        } else {
                            tr("shell-add-favorite")
                        })
                        .enabled(persistent && !state.action_busy)
                        .id("quick-search-favorite".into())
                        .into_element(),
                        enz_toolbar_icon("keyboard", message(Message::Alias(ticket)))
                            .aria_label(tr("shell-assign-quick-key"))
                            .tooltip(tr("shell-assign-quick-key"))
                            .enabled(persistent && !state.action_busy)
                            .id("quick-search-quick-key".into())
                            .into_element(),
                        enz_toolbar_icon("refresh-cw", message(Message::Refresh))
                            .aria_label(tr("shell-refresh-search-sources"))
                            .tooltip(tr("shell-refresh-search-sources"))
                            .id("quick-search-refresh".into())
                            .into_element(),
                        enz_toolbar_icon("settings", message(Message::Settings))
                            .aria_label(tr("shell-quick-search-settings"))
                            .tooltip(tr("shell-quick-search-settings"))
                            .enabled(!composing)
                            .id("quick-search-settings".into())
                            .into_element(),
                    ]
                    .spacing(6)
                    .align_y(iced::Alignment::Center),
                );
            }
        }
        if composing && state.alias.is_none() && !launcher {
            body = column![
                enz_text(enzimos_shell::i18n::tr("shell-composing"))
                    .size(TextSize::Caption)
                    .muted_on(palette.surface_elevated)
                    .into_element(),
            ];
        }
        let show_results = expanded || launcher;
        let result_body: Element<'_, ShellMessage> = if show_results {
            body.into()
        } else {
            iced::widget::space().height(0).into()
        };
        let results =
            enzui_widgets::keyed_column::keyed_column(vec![(presentation_key, result_body)])
                .width(Length::Fill)
                .height(if show_results {
                    Length::Fill
                } else {
                    Length::Fixed(0.0)
                });
        let mut content = column![heading, results].spacing(if launcher {
            super::launcher::TOP
        } else if show_results {
            6.0
        } else {
            0.0
        });
        if let Some(footer) = alias_footer {
            content = content.push(footer);
        }
        let island = state.island;
        let join = island.map_or(0.0, |island| {
            island.attachment.join(f32::from(self.metrics.radius))
        });
        // The centred card's window keeps 8 px around it: room for a minimal
        // shadow, which it has unless panel shadows are off.
        let lifted = self.desired_settings.panel_shadow > 0;
        let lit = 0.2126 * palette.surface_elevated.r
            + 0.7152 * palette.surface_elevated.g
            + 0.0722 * palette.surface_elevated.b
            > 0.5;
        let card_radius = f32::from(self.metrics.radius);
        // Keep the content at its final layout while the card's height moves.
        let settled =
            self.search_surface_size().height - join - 2.0 * CARD_OUTER_PADDING - CARD_PADDING.y();
        let content: Element<'_, ShellMessage> =
            enzimos_shell::natural_height::natural_height(content, settled).into();
        let card = container(content)
            .id("quick-search-visible-card")
            .padding(CARD_PADDING)
            .width(Length::Fill)
            .height(Length::Fixed(
                (paint_height - join - 2.0 * CARD_OUTER_PADDING).max(0.0),
            ))
            .clip(true)
            .style(move |_| {
                if island.is_some() {
                    container::Style::default()
                } else {
                    container::Style {
                        background: Some(palette.surface_elevated.into()),
                        border: iced::Border {
                            radius: card_radius.into(),
                            ..Default::default()
                        },
                        shadow: if lifted {
                            iced::Shadow {
                                color: iced::Color::from_rgba(
                                    0.0,
                                    0.0,
                                    0.0,
                                    if lit { 0.16 } else { 0.42 },
                                ),
                                offset: iced::Vector::new(0.0, 1.0),
                                blur_radius: 6.0,
                            }
                        } else {
                            iced::Shadow::default()
                        },
                        ..Default::default()
                    }
                }
            });
        let id = state.window.unwrap_or(self.panel);
        let epoch = state.epoch;
        let card = iced::widget::mouse_area(card).on_press(message(Message::FocusInput));
        let content: Element<'_, ShellMessage> = if let Some(island) = island {
            let body = container(
                container(card)
                    .padding(CARD_OUTER_PADDING)
                    .width(Length::Fill)
                    .height(Length::Fill),
            )
            .padding({
                let (left, right) = island.attachment.insets(f32::from(self.metrics.radius));
                iced::Padding {
                    top: if island.bottom { join } else { 0.0 },
                    bottom: if island.bottom { 0.0 } else { join },
                    left,
                    right,
                }
            })
            .width(Length::Fill)
            .height(Length::Fill);
            crate::region::popup_fitted(
                body.into(),
                crate::region::Popup {
                    visible: state.visible,
                    bottom: island.bottom,
                    hidden: message(Message::Hidden(id, epoch)),
                    theme: self.theme(id),
                    attachment: island.attachment,
                    radius: f32::from(self.metrics.radius),
                    color: self.glass_tint(id, self.tokens().palette.surface),
                    expressive: self
                        .search
                        .preferences
                        .animations
                        .then(|| {
                            enzimos_shell::motion::expressive(
                                self.desired_settings.compositor.animation_style,
                            )
                        })
                        .flatten(),
                    input: self.surface_inputs.get(&id).cloned(),
                    shadow: self.panel_shadow(),
                    glass: self.panel_glass(),
                },
                Some(enzimos_shell::presentation::FitHeight {
                    targets: vec![(
                        "quick-search-visible-card".into(),
                        2.0 * CARD_OUTER_PADDING + join,
                    )],
                    minimum: if state.overview { 0.0 } else { 180.0 },
                }),
            )
        } else {
            if let Some(input) = self.surface_inputs.get(&id) {
                input.rectangle(size.width.round() as i32, paint_height.round() as i32);
            }
            // The fade's layer is clipped to its bounds, so it spans the
            // padding the card's shadow falls into.
            let animated: Element<'_, ShellMessage> = motion(
                container(card)
                    .padding(CARD_OUTER_PADDING)
                    .width(Length::Fill)
                    .height(Length::Fill),
                state.visible,
                MotionEffect::Fade,
            )
            .on_hidden_with(move || message(Message::Hidden(id, epoch)))
            .into();
            iced::widget::mouse_area(animated)
                .on_press(message(Message::Dismiss))
                .into()
        };
        enzui_widgets::keyboard_capture::keyboard_precapture(content, |key, modifiers| {
            source_chord(key, modifiers).is_some()
                || self.launcher_takes_tab(key, modifiers)
                || self.activities_window_key(key, modifiers).is_some()
        })
    }
}

fn over(base: iced::Color, top: iced::Color) -> iced::Color {
    let mix = |b: f32, t: f32| b + (t - b) * top.a;
    iced::Color::from_rgb(mix(base.r, top.r), mix(base.g, top.g), mix(base.b, top.b))
}
