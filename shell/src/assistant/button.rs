//! The Assistant's button and what it says about a running chat.

use super::{
    Message, Notice, Part, message,
    motion::{Line, Star, Words},
};
use crate::{Message as ShellMessage, Shell, region};
use enzimos_shell::bar_layout::Section;
use enzimos_shell::compositor::{BUTTON_WIDTH, ISLAND_BUTTON};
use enzimos_shell::{i18n::tr, morph::Morph};
use enzui_theme::EnzTheme;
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

/// How the button is held where it stands.
struct Look<'a> {
    theme: &'a EnzTheme,
    parts: &'static Parts,
    height: f32,
    /// The width of the resting button.
    rest: f32,
    /// The widest button.
    widest: f32,
    radius: f32,
    /// The icons keep to the right end.
    right: bool,
    /// A second line fits.
    lines: bool,
    /// The button takes its own width, as an item among others.
    item: bool,
    talk: bool,
    /// The star turns while a chat runs in the open panel.
    busy: bool,
}

/// The end of the bar that the other items take without a preview.
const BAR_ITEMS: f32 = 220.0;
/// The least room worth showing words in.
const WORDS: f32 = 40.0;

impl Shell {
    /// The button as an item of a bar `width` wide.
    pub(crate) fn assistant_item(
        &self,
        section: Section,
        width: f32,
        primary: bool,
    ) -> Element<'static, ShellMessage> {
        let theme = self.window_tokens(primary.then_some(self.panel));
        let height = f32::from(self.metrics.bar);
        let previews: f32 = self
            .desired_settings
            .layout
            .items(section)
            .iter()
            .filter(|item| primary && item.enabled())
            .filter_map(|item| self.plugin_bar_preview(item.id()))
            .map(|(_, _, budget)| budget + 7.0)
            .sum();
        let room = (self.bar_side_room(width) - BAR_ITEMS - previews).max(0.0);
        let talk = self.assistant_hears() && room >= ISLAND_BUTTON[1];
        let state = &self.assistant;
        let look = Look {
            theme: &theme,
            parts: &ISLAND,
            height,
            rest: ISLAND_BUTTON[usize::from(talk)],
            widest: room.min(BUTTON_WIDTH),
            radius: self.metrics.bar_item_radius(height / 2.0),
            right: section == Section::End,
            lines: false,
            item: true,
            talk,
            busy: state.running.is_some() && state.transcript.waiting().is_none(),
        };
        mouse_area(button(&look, &state.said))
            .on_right_press(message(Message::Quick))
            .on_enter(message(Message::Hover(true)))
            .on_exit(message(Message::Hover(false)))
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
        let visible =
            !self.desired_settings.assistant_in_bar() && self.assistant_notice().is_some();
        let right = layout.corner.right();
        let side = if right {
            Horizontal::Right
        } else {
            Horizontal::Left
        };
        // A hiding button keeps what it said.
        let body = button(
            &Look {
                theme: &theme,
                parts: if layout.joined { &FRAME } else { &ISLAND },
                height: layout.rest.height,
                rest: layout.rest.width,
                widest: BUTTON_WIDTH,
                radius: layout.radius,
                right,
                lines: layout.joined,
                item: false,
                talk: self.assistant_hears(),
                busy: false,
            },
            &self.assistant.said,
        );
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

/// The star and the microphone, or what a running chat has to say.
fn button(look: &Look<'_>, notice: &Notice) -> Element<'static, ShellMessage> {
    let Look {
        parts,
        height,
        right,
        talk,
        ..
    } = *look;
    let palette = look.theme.palette.clone();
    let still = look.theme.motion.reduced_motion;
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
    // The words decide how wide an item is.
    let behind = |words: iced::widget::Container<'static, ShellMessage>| {
        if look.item {
            words.height(height).into()
        } else {
            Element::from(aligned(words.into()))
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
            .radius(look.radius)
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
    if let Notice::Rest(pointed) = notice {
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
        let icons = look
            .rest
            .min(if talk { f32::MAX } else { 2.0 * parts.star });
        let room = (look.widest - icons - parts.end).max(0.0);
        let said = pointed.filter(|_| room >= WORDS);
        let mut words =
            Words::new(said.into_iter().map(word).collect(), side, height, room).still(still);
        if said.is_some() && talk {
            words = words.room_for(&[word(Part::Ask), word(Part::Talk)]);
        }
        let words = container(words)
            .padding(pad(icons, if said.is_some() { parts.end } else { 0.0 }))
            .id(BUTTON);
        let action = match pointed {
            Some(Part::Talk) => Message::Talk,
            _ => Message::Toggle,
        };
        // `middle` counts from the part's outer end.
        let icon = |part: Part, width: f32, middle: f32| {
            let mark: Element<'static, ShellMessage> = match part {
                Part::Ask if look.busy => {
                    Star::new(parts.mark, palette.accent).turning(!still).into()
                }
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
            mouse_area(behind(words)).on_press(message(action)),
            aligned(icons.height(Length::Fill).into()),
        ]
        .into()
    } else {
        let icon = |name, color| enz_icon(name).size(parts.mark).tint(color).into_element();
        let (kind, first, second, mark): (_, _, _, Element<'static, ShellMessage>) = match notice {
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
        let second = second.filter(|_| look.lines);
        let room = (look.widest - parts.words - parts.end).max(0.0);
        let fits = room >= WORDS;
        let lines = fits
            .then(|| title(first))
            .into_iter()
            .chain(second.map(detail))
            .collect();
        let words = Words::new(lines, side, height, room).still(still);
        let end = if fits {
            parts.end
        } else {
            2.0 * parts.star - parts.words
        };
        let words = container(words).padding(pad(parts.words, end)).id(BUTTON);
        let mark = container(fade_on_change(kind, mark))
            .center_y(height)
            .padding(pad(parts.star - parts.mark / 2.0, 0.0));
        pressable(
            stack![behind(words), aligned(mark.into())]
                .height(height)
                .into(),
            Message::Toggle,
            "assistant-open",
            label,
        )
        .width(if look.item {
            Length::Shrink
        } else {
            Length::Fill
        })
        .into_element()
    }
}
