//! The corner button and what it says about a running chat.

use super::{Message, Notice, message};
use crate::{Message as ShellMessage, Shell, region};
use enzimos_shell::compositor::{BUTTON_WIDTH, FRAME_BUTTON, ISLAND_BUTTON, button_radius};
use enzimos_shell::{i18n::tr, morph::Morph, tr};
use enzui_widgets::{
    icon::enz_icon,
    pressable::{PressableStyle, PressableTokens, enz_pressable},
    spinner::enz_spinner,
    text::enz_text,
};
use iced::{
    Alignment, Color, Element, Length, Padding, Size,
    alignment::Horizontal,
    font::Weight,
    widget::{column, container, mouse_area, row, space},
};

const BUTTON: &str = "assistant-button";
const MARK: f32 = 22.0;

/// "SUPER + SHIFT + SPACE" as it reads on the button.
fn chord_words(chord: &str) -> String {
    chord
        .split('+')
        .map(|key| {
            let key = key.trim();
            let mut letters = key.chars();
            letters.next().map_or_else(String::new, |first| {
                first
                    .to_uppercase()
                    .chain(letters.as_str().to_lowercase().chars())
                    .collect::<String>()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl Shell {
    pub(super) fn assistant_trigger(&self, id: iced::window::Id) -> Element<'_, ShellMessage> {
        let Some(trigger) = &self.assistant.trigger else {
            return space().into();
        };
        if !trigger.placed {
            if let Some(input) = self.surface_inputs.get(&id) {
                let _commit = input.commit_together();
                input.empty();
                input.clear_glass();
            }
            return space().into();
        }
        let layout = &trigger.layout;
        let palette = self.tokens().palette;
        let shown = self.assistant_notice();
        let visible = shown.is_some();
        let (title, detail, mark): (_, _, Element<'_, ShellMessage>) =
            match shown.unwrap_or(Notice::Rest) {
                Notice::Rest => (String::new(), String::new(), self.assistant_mark(&palette)),
                Notice::Hover { title } => (
                    title.map_or_else(
                        || tr("shell-open-the-assistant").to_owned(),
                        |title| tr!("shell-assistant-go-on", "title" => title),
                    ),
                    enzimos_shell::shortcut_map::action("assistant").map_or_else(
                        String::new,
                        |action| {
                            chord_words(enzimos_shell::shortcut_map::chord(
                                action,
                                &self.desired_settings.compositor.shortcuts,
                            ))
                        },
                    ),
                    self.assistant_mark(&palette),
                ),
                Notice::Working { step, seconds } => (
                    step,
                    format!("{}:{:02}", seconds / 60, seconds % 60),
                    enz_spinner().size(MARK).into_element(),
                ),
                Notice::Waiting { request } => (
                    request,
                    tr("shell-assistant-waiting-for-you").to_owned(),
                    enz_icon("shield-alert")
                        .size(MARK)
                        .tint(palette.tone_warning_fg)
                        .into_element(),
                ),
            };
        let right = layout.corner.right();
        let button = if layout.joined {
            FRAME_BUTTON
        } else {
            Size::new(ISLAND_BUTTON, ISLAND_BUTTON)
        };
        let end = (button.width - MARK) / 2.0;
        let label = if title.is_empty() {
            tr("shell-open-the-assistant").to_owned()
        } else {
            format!("{title}, {detail}")
        };
        let mut line = row![].align_y(Alignment::Center).spacing(14);
        let words = (!title.is_empty()).then(|| {
            column![
                enz_text(title)
                    .size_px(13.0)
                    .weight(Weight::Semibold)
                    .color(palette.text)
                    .single_line_elided()
                    .text_max_width(BUTTON_WIDTH - 90.0)
                    .into_element(),
                enz_text(detail)
                    .size_px(12.0)
                    .color(palette.text_muted)
                    .single_line_elided()
                    .text_max_width(BUTTON_WIDTH - 90.0)
                    .into_element(),
            ]
            .spacing(2)
        });
        let far = if words.is_some() { 22.0 } else { end };
        if right {
            line = line.push(words).push(mark);
        } else {
            line = line.push(mark).push(words);
        }
        // Only the text's end changes with the words, so the mark stays put.
        let line = container(
            container(line)
                .padding(Padding {
                    left: if right { far } else { end },
                    right: if right { end } else { far },
                    ..Padding::ZERO
                })
                .center_y(button.height)
                .id(BUTTON),
        );
        let line = if right {
            line.align_right(Length::Fill)
        } else {
            line.align_left(Length::Fill)
        };
        let pressable = enz_pressable(line.into(), message(Message::Toggle))
            .style(PressableStyle::Plain)
            // The button's own shape is its hover; a tint would square it off.
            .tokens(PressableTokens {
                hover_overlay: Color::TRANSPARENT,
                pressed_overlay: Color::TRANSPARENT,
                ..PressableTokens::from_palette(&palette)
            })
            .padding(0)
            .radius(button_radius(self.metrics))
            .id("assistant-open".into())
            .aria_label(label)
            .width(Length::Fill)
            .into_element();
        let radius = button_radius(self.metrics);
        let bottom = layout.corner.bottom();
        let (left_join, right_join) = layout.attachment.insets(radius);
        let far_join = layout.attachment.join(radius);
        let body = container(pressable)
            .padding(Padding {
                left: left_join,
                right: right_join,
                top: if bottom { far_join } else { 0.0 },
                bottom: if bottom { 0.0 } else { far_join },
            })
            .width(Length::Fill)
            .height(Length::Fill);
        let body = mouse_area(body)
            .on_right_press(message(Message::Quick))
            .on_enter(message(Message::Hover(true)))
            .on_exit(message(Message::Hover(false)));
        let mut popup = self.popup(id, visible, layout.attachment, ShellMessage::RegionInterior);
        popup.bottom = bottom;
        popup.radius = radius;
        popup.color = self.glass_tint(id, palette.surface);
        popup.glass = self
            .chrome_glass()
            .filter(|_| self.metrics.islands.is_some());
        let shadow = enzimos_shell::reveal::margins(bottom, layout.attachment);
        let sides = shadow.left + shadow.right + left_join + right_join;
        Morph::new(
            region::popup_in_slot(body.into(), popup, None, true),
            Size::new(sides, layout.body.height + shadow.top + shadow.bottom),
            if right {
                Horizontal::Right
            } else {
                Horizontal::Left
            },
            bottom,
            &self.tokens().iced_theme(),
        )
        .fit_width(BUTTON.into(), layout.window.width)
        .into()
    }

    fn assistant_mark(&self, palette: &enzui_theme::Palette) -> Element<'static, ShellMessage> {
        enz_icon("ai.assistant")
            .size(MARK)
            .tint(palette.text)
            .into_element()
    }
}
