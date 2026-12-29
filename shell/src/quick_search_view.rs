use super::support::{CARD_OUTER_PADDING, CARD_PADDING, FIELD_SIZE, elsewhere_chord};
use super::{Message, message, source_chord};
use crate::{Message as ShellMessage, Shell};
use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use enzui_widgets::{
    icon::enz_icon,
    motion::{MotionEffect, motion},
    search_field::enz_search_field,
    text::{TextSize, enz_text},
    text_field::enz_text_field,
};
use iced::{
    Element, Length,
    widget::{column, container, row},
};

/// The search icon's size at the default text size, as the field draws it.
const FIELD_ICON: f32 = 18.0;

impl Shell {
    pub(crate) fn quick_search_view(&self) -> Element<'_, ShellMessage> {
        let state = &self.search;
        let composing = state.preedit.is_some();
        let expanded = self.search_expanded();
        let tokens = self.window_tokens(state.window);
        let glass = tokens.backdrop();
        let palette = tokens.palette;
        let mut input_palette = palette.clone();
        // The launcher is one search surface; its always-focused input needs no inner ring.
        input_palette.focus_ring = iced::Color::TRANSPARENT;
        input_palette.field_border = iced::Color::TRANSPARENT;
        input_palette.field_border_strong = iced::Color::TRANSPARENT;
        // On glass the surface is a see-through wash, which mixing would turn solid.
        if glass.is_none() {
            input_palette.field = over(palette.surface, palette.overlay_hover());
        } else if glass == Some(enzui_theme::MaterialStyle::FlatFrosted) && !palette.is_dark() {
            // White on white frost would not show.
            input_palette.field = palette.overlay_hover();
        }
        let input_radius = (f32::from(self.metrics.radius) - 6.0).max(8.0);
        let size = state
            .surface_size
            .unwrap_or_else(|| self.search_window_extent());
        let paint_height = self.search_paint_height();
        let launcher = state.launcher_shown();
        let layout_height = if state.blank_apps() && !launcher && !state.writing() {
            paint_height
        } else {
            self.search_surface_size().height
        };
        let active = if launcher {
            state
                .launcher
                .at
                .map(|spot| super::launcher_view::spot_id(spot, state.launcher.item(spot)))
        } else {
            state
                .model
                .selected_item()
                .filter(|_| !composing && state.alias.is_none() && !state.writing())
                .map(|item| match state.act(item) {
                    enzimos_shell::search::Act::Open => super::results::result_id(item),
                    act => super::results::act_id(item, &act),
                })
        };
        let heading = self.search_field_view(input_palette, input_radius, active);
        let failure = self.search_failure();
        let feedback = failure.or(state.feedback.as_deref());
        let presentation_key = if launcher {
            // One tree while it shows, so it keeps its scroll position.
            format!("launcher:{}", state.launcher.opening)
        } else {
            format!("results:{}", state.epoch)
        };
        let mut feedback_view = feedback.map(|text| {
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
        } else if state.alias.is_none() {
            body = if state.writing() {
                column![self.search_writing()].width(Length::Fill)
            } else {
                column![
                    self.search_filters(),
                    self.search_results(self.results_room(layout_height))
                ]
                .width(Length::Fill)
            };
            if let Some(feedback) = feedback_view.take() {
                body = body.push(
                    container(feedback)
                        .padding([0, 10])
                        .center_y(super::launcher::NOTICE),
                );
            }
            if let Some(elsewhere) = self.search_elsewhere() {
                body = body.push(elsewhere);
            }
            if !state.writing()
                && let Some(back) = self.search_back_line()
            {
                body = body.push(back);
            }
        }
        let mut alias_footer: Option<Element<'_, ShellMessage>> = None;
        if let Some((id, title)) = &state.alias {
            let identity = format!("{}:{id}", state.epoch);
            let mut footer = Vec::new();
            if let Some(feedback) = feedback_view.take() {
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
        let mut content = column![heading, results].spacing(if show_results {
            super::launcher::TOP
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
        let settled = layout_height - join - 2.0 * CARD_OUTER_PADDING - CARD_PADDING.y();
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
        // An app's menu can reach past the card, into the rest of the window.
        let menu = self.dock.search_state.is_open();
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
                menu.then(|| message(Message::Dismiss)),
            )
        } else {
            if let Some(input) = self.surface_inputs.get(&id) {
                if menu {
                    input.reset();
                } else {
                    input.rectangle(size.width.round() as i32, paint_height.round() as i32);
                }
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
                || self.search.can_step_back()
                    && *key == iced::keyboard::Key::Named(iced::keyboard::key::Named::Backspace)
                || self.launcher_takes_tab(key, modifiers)
                || self.search.can_go_elsewhere() && elsewhere_chord(key, modifiers).is_some()
                || self.activities_window_key(key, modifiers).is_some()
        })
    }

    /// The field, with what the search is limited to in front of the words.
    fn search_field_view(
        &self,
        mut palette: enzui_theme::Palette,
        radius: f32,
        active: Option<iced::advanced::widget::Id>,
    ) -> Element<'_, ShellMessage> {
        let state = &self.search;
        let size = FIELD_SIZE.tokens();
        let icon_size = enzui_theme::text_scale::ui_px(FIELD_ICON);
        let mut ink = palette.text_muted;
        let (fill, lit) = (palette.field, palette.overlay_hover());
        // The container around it is the field's body and holds the icon.
        palette.field = iced::Color::TRANSPARENT;
        let tokens = self.search_tokens(lit);
        let tagged = !tokens.is_empty();
        let hint = palette.clone();
        if tagged || state.preedit.is_some() && state.alias.is_none() {
            // The field has one colour for its icon and its placeholder, and
            // does not hide the placeholder while words are being composed.
            palette.text_muted.a = 0.0;
        } else {
            ink.a = 0.0;
        }
        let input = enz_search_field(&state.model.query, |query| message(Message::Query(query)))
            .placeholder(self.search_placeholder())
            .palette(palette)
            .id("quick-search-input")
            .radius(radius)
            .size(FIELD_SIZE)
            .active_descendant(active)
            .width(Length::Fill)
            .enabled(state.alias.is_none() && !state.action_busy)
            .into_element();
        let input = super::arrows::arrow_guard(input, &state.model.query, |step| {
            state.can_step(step).then(|| message(Message::Step(step)))
        });
        let icon = container(
            enz_icon("action.search")
                .size(icon_size)
                .tint(ink)
                .into_element(),
        )
        .padding(iced::Padding::ZERO.left(size.padding_x))
        .center_y(size.height);
        let mut lead = row![icon].spacing(8).align_y(iced::Alignment::Center);
        for token in tokens {
            lead = lead.push(token);
        }
        // The field leaves room for its own icon, where `lead` starts.
        let own = size.padding_x + icon_size;
        // The field's own placeholder shares the hidden icon's colour.
        let input: Element<'_, ShellMessage> =
            if tagged && state.model.query.is_empty() && state.preedit.is_none() {
                iced::widget::stack![
                    input,
                    container(enzui_widgets::search_field::placeholder_overlay(
                        self.search_placeholder(),
                        size.text_size,
                        Some(hint),
                        true,
                    ))
                    .padding(iced::Padding::ZERO.left(own + 6.0))
                    .height(size.height)
                ]
                .into()
            } else {
                input
            };
        container(row![lead, input].spacing(-own))
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(fill.into()),
                border: iced::border::rounded(radius),
                ..Default::default()
            })
            .into()
    }
}

/// The ends where a cut list fades out: none on glass, which has no colour to
/// fade into and would show a band.
pub(super) fn list_fade(
    tokens: &enzui_theme::EnzTheme,
    top: bool,
    bottom: bool,
) -> enzui_widgets::scroll_fade_edge::ScrollFadeEdges {
    let glass = tokens.backdrop().is_some();
    enzui_widgets::scroll_fade_edge::ScrollFadeEdges {
        top: top && !glass,
        bottom: bottom && !glass,
        ..Default::default()
    }
}

fn over(base: iced::Color, top: iced::Color) -> iced::Color {
    let mix = |b: f32, t: f32| b + (t - b) * top.a;
    iced::Color::from_rgb(mix(base.r, top.r), mix(base.g, top.g), mix(base.b, top.b))
}
