//! The corner button and what it says about a running chat.

use super::{
    Message, Notice, Part, message,
    motion::{Line, Star, Words},
};
use crate::{Message as ShellMessage, Shell, region};
use enzimos_shell::compositor::BUTTON_WIDTH;
use enzimos_shell::{i18n::tr, morph::Morph};
use enzui_widgets::{
    icon::enz_icon,
    motion::fade_on_change,
    pressable::{PressableStyle, PressableTokens, enz_pressable},
};
use iced::{
    Color, Element, Length, Padding, Size,
    alignment::Horizontal,
    font::Weight,
    widget::{container, mouse_area, row, space, stack},
};

const BUTTON: &str = "assistant-button";
/// The round highlight of the icon the pointer is on.
const SPOT: f32 = 26.0;

/// Where the button's parts sit, from the screen's side inwards.
struct Parts {
    mark: f32,
    /// The middle of the star.
    star: f32,
    /// Where the star's part ends and the microphone's begins.
    split: f32,
    /// The middle of the microphone.
    talk: f32,
    /// Where the words of a running chat begin.
    words: f32,
    /// The room beyond the words.
    end: f32,
}

const ISLAND: Parts = Parts {
    mark: 16.0,
    star: 20.0,
    split: 36.0,
    talk: 51.0,
    words: 37.0,
    end: 15.0,
};
const FRAME: Parts = Parts {
    mark: 18.0,
    star: 24.0,
    split: 42.0,
    talk: 58.0,
    words: 43.0,
    end: 18.0,
};

impl Shell {
    /// The star on the bar's button.
    pub(crate) fn assistant_star(&self, size: f32) -> Element<'static, ShellMessage> {
        let state = &self.assistant;
        if state.running.is_none() || state.transcript.waiting().is_some() {
            return enz_icon("ai.assistant").size(size).into_element();
        }
        let theme = self.window_tokens(Some(self.panel));
        Star::new(size, theme.palette.accent)
            .turning(!theme.motion.reduced_motion)
            .into()
    }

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
        let theme = self.window_tokens(Some(id));
        let palette = theme.palette.clone();
        let still = theme.motion.reduced_motion;
        let visible = self.assistant_notice().is_some();
        // A hiding button keeps what it said.
        let notice = &self.assistant.said;
        let parts = if layout.joined { FRAME } else { ISLAND };
        let height = layout.rest.height;
        let right = layout.corner.right();
        let side = if right {
            Horizontal::Right
        } else {
            Horizontal::Left
        };
        // `outer` is the side of the icons.
        let pad = |outer: f32, inner: f32| Padding {
            left: if right { inner } else { outer },
            right: if right { outer } else { inner },
            ..Padding::ZERO
        };
        let aligned = |content: Element<'static, ShellMessage>| {
            let content = container(content).height(Length::Fill);
            if right {
                content.align_right(Length::Fill)
            } else {
                content.align_left(Length::Fill)
            }
        };
        // The button's own shape is its hover; a tint would square it off.
        let tokens = PressableTokens {
            hover_overlay: Color::TRANSPARENT,
            pressed_overlay: Color::TRANSPARENT,
            ..PressableTokens::from_palette(&palette)
        };
        let pressable = |content: Element<'static, ShellMessage>,
                         action: Message,
                         id: &'static str,
                         label: String| {
            enz_pressable(content, message(action))
                .style(PressableStyle::Plain)
                .tokens(tokens)
                .padding(0)
                .radius(layout.radius)
                .id(id.into())
                .aria_label(label)
        };
        let title = |text: String| Line {
            text,
            size: 13.0,
            weight: Weight::Semibold,
            color: palette.text,
        };
        let detail = |text: String| Line {
            text,
            size: 12.0,
            weight: Weight::Normal,
            color: palette.text_muted,
        };
        let body: Element<'static, ShellMessage> = if let Notice::Rest(pointed) = notice {
            let talk = self.assistant_hears();
            let pointed = pointed.filter(|part| talk || *part == Part::Ask);
            let word = |part| {
                title(
                    match part {
                        Part::Ask => tr("shell-assistant-ask"),
                        Part::Talk => tr("shell-assistant-talk"),
                    }
                    .to_owned(),
                )
            };
            let icons = layout
                .rest
                .width
                .min(if talk { f32::MAX } else { 2.0 * parts.star });
            let mut words = Words::new(
                pointed.into_iter().map(word).collect(),
                side,
                height,
                BUTTON_WIDTH - icons - parts.end,
            )
            .still(still);
            if pointed.is_some() && talk {
                words = words.room_for(&[word(Part::Ask), word(Part::Talk)]);
            }
            let words = container(words)
                .padding(pad(icons, if pointed.is_some() { parts.end } else { 0.0 }))
                .id(BUTTON);
            let action = match pointed {
                Some(Part::Talk) => Message::Talk,
                _ => Message::Toggle,
            };
            // `middle` counts from the part's outer end.
            let icon = |part: Part, width: f32, middle: f32| {
                let mark: Element<'static, ShellMessage> = match part {
                    Part::Ask => Star::new(parts.mark, palette.text).into(),
                    Part::Talk => enz_icon("mic")
                        .size(parts.mark)
                        .tint(palette.text)
                        .into_element(),
                };
                let on = pointed == Some(part);
                let spot = palette.overlay_hover();
                let mark = container(mark)
                    .center(SPOT)
                    .style(move |_| container::Style {
                        background: on.then_some(spot.into()),
                        border: iced::border::rounded(SPOT / 2.0),
                        ..container::Style::default()
                    });
                let before = middle - SPOT / 2.0;
                let content = container(mark)
                    .width(width)
                    .center_y(height)
                    .padding(pad(before, (width - before - SPOT).max(0.0)));
                let (action, id, label) = match part {
                    Part::Ask => (
                        Message::Toggle,
                        "assistant-open",
                        tr("shell-open-the-assistant"),
                    ),
                    Part::Talk => (Message::Talk, "assistant-talk", tr("shell-assistant-speak")),
                };
                Element::from(
                    mouse_area(
                        pressable(content.into(), action, id, label.to_owned())
                            .width(Length::Fixed(width))
                            .into_element(),
                    )
                    .on_enter(message(Message::Point(part))),
                )
            };
            let split = if talk { parts.split } else { icons };
            let star = icon(Part::Ask, split, parts.star);
            let mic = talk.then(|| icon(Part::Talk, icons - split, parts.talk - split));
            let icons = if right {
                row![mic, star]
            } else {
                row![star, mic]
            };
            stack![
                mouse_area(aligned(words.into())).on_press(message(action)),
                aligned(icons.height(Length::Fill).into()),
            ]
            .into()
        } else {
            let icon = |name, color| enz_icon(name).size(parts.mark).tint(color).into_element();
            let (kind, first, second, mark): (_, _, _, Element<'static, ShellMessage>) =
                match notice {
                    Notice::Rest(_) => unreachable!("the resting button is drawn above"),
                    Notice::Working { step } => (
                        0,
                        step.clone(),
                        None,
                        Star::new(parts.mark, palette.accent).turning(!still).into(),
                    ),
                    Notice::Waiting { request } => (
                        1,
                        request.clone(),
                        Some(tr("shell-assistant-waiting-for-you").to_owned()),
                        icon("shield-alert", palette.tone_warning_fg),
                    ),
                    Notice::Done { title } => (
                        2,
                        tr("shell-done").to_owned(),
                        title.clone(),
                        icon("check", palette.tone_success_fg),
                    ),
                    Notice::Failed => (
                        3,
                        tr("shell-assistant-failed").to_owned(),
                        Some(tr("shell-assistant-see-why").to_owned()),
                        icon("triangle-alert", palette.tone_error_fg),
                    ),
                };
            let label = std::iter::once(tr("shell-open-the-assistant"))
                .chain([first.as_str()])
                .chain(second.as_deref())
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(", ");
            // An island is one line high.
            let second = second.filter(|_| layout.joined);
            let words = Words::new(
                std::iter::once(title(first))
                    .chain(second.map(detail))
                    .collect(),
                side,
                height,
                BUTTON_WIDTH - parts.words - parts.end,
            )
            .still(still);
            let words = container(words)
                .padding(pad(parts.words, parts.end))
                .id(BUTTON);
            let mark = container(fade_on_change(kind, mark))
                .center_y(height)
                .padding(pad(parts.star - parts.mark / 2.0, 0.0));
            pressable(
                stack![aligned(words.into()), aligned(mark.into())]
                    .height(height)
                    .into(),
                Message::Toggle,
                "assistant-open",
                label,
            )
            .width(Length::Fill)
            .into_element()
        };
        let radius = layout.radius;
        let bottom = layout.corner.bottom();
        let (left_join, right_join) = layout.attachment.insets(radius);
        let far_join = layout.attachment.join(radius);
        let body = container(body)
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
        popup.glass = self
            .chrome_glass()
            .filter(|_| self.metrics.islands.is_some());
        let shadow = enzimos_shell::reveal::margins(bottom, layout.attachment);
        let sides = shadow.left + shadow.right + left_join + right_join;
        Morph::new(
            region::popup_in_slot(body.into(), popup, None, true),
            Size::new(sides, layout.body.height + shadow.top + shadow.bottom),
            side,
            bottom,
            &theme.iced_theme(),
        )
        .fit_width(BUTTON.into(), layout.window.width)
        .moving(visible)
        .into()
    }
}
