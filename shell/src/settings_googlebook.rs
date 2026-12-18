use super::{Message, SettingsApp};
use enzimos_shell::{
    googlebook_light_bar::{self, Change, Mode, WHITE},
    i18n::tr,
    settings,
};
use enzui_widgets::{
    button::{ButtonKind, enz_button},
    color_picker::{Hsva, enz_color_picker},
    color_swatch::enz_color_swatch,
    text::enz_text,
};
use iced::{
    Alignment, Color, Element, Length,
    widget::{column, container, row, space},
};

const PRESETS: [(&str, [u8; 3]); 8] = [
    ("shell-light-bar-white", [255, 255, 255]),
    ("shell-light-bar-red", [255, 40, 40]),
    ("shell-light-bar-orange", [255, 120, 0]),
    ("shell-light-bar-yellow", [255, 210, 0]),
    ("shell-light-bar-green", [40, 220, 80]),
    ("shell-light-bar-teal", [0, 200, 220]),
    ("shell-light-bar-blue", [40, 110, 255]),
    ("shell-light-bar-purple", [170, 60, 255]),
];

fn change(value: Change) -> Message {
    Message::Change(settings::Change::LightBar(value))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Segment(Option<usize>),
    Base,
    Sweep,
}

impl Target {
    fn slot(self) -> usize {
        match self {
            Self::Segment(Some(index)) => index,
            Self::Segment(None) => 4,
            Self::Base => 5,
            Self::Sweep => 6,
        }
    }

    pub(super) fn rgb(self, prefs: googlebook_light_bar::Preferences) -> [u8; 3] {
        match self {
            Self::Segment(index) => prefs.segments[index.unwrap_or(0)],
            Self::Base => prefs.color,
            Self::Sweep => prefs.sweep.unwrap_or(prefs.color),
        }
    }

    pub(super) fn change(self, rgb: [u8; 3]) -> Change {
        match self {
            Self::Segment(index) => Change::Segment(index, rgb),
            Self::Base => Change::Color(rgb),
            Self::Sweep => Change::Sweep(rgb),
        }
    }
}

#[derive(Default)]
pub(super) struct Editor {
    pub(super) open: Option<Target>,
    colors: [Option<Hsva>; 7],
}

impl Editor {
    pub(super) fn toggle(&mut self, target: Target) {
        self.open = (self.open != Some(target)).then_some(target);
    }

    pub(super) fn reset(&mut self, target: Target) {
        self.open = None;
        self.colors[target.slot()] = None;
    }

    pub(super) fn pick(&mut self, target: Target, color: Hsva) -> [u8; 3] {
        self.colors[target.slot()] = Some(color);
        rgb(color)
    }

    fn color(&self, target: Target, current: [u8; 3]) -> Hsva {
        let [r, g, b] = current;
        self.colors[target.slot()]
            .filter(|value| rgb(*value) == current)
            .unwrap_or_else(|| Hsva::from_color(Color::from_rgb8(r, g, b)))
    }
}

fn rgb(color: Hsva) -> [u8; 3] {
    let [r, g, b, _] = color.to_color().into_rgba8();
    [r, g, b]
}

fn inset() -> iced::Padding {
    let tokens = super::settings_row_tokens();
    iced::Padding::ZERO
        .left(tokens.padding_x + tokens.icon_slot + tokens.gap)
        .right(12.0)
}

impl SettingsApp {
    pub(super) fn googlebook_page(&self) -> Element<'_, Message> {
        if !self.category_available(super::Page::Googlebook) {
            return space().into();
        }
        let title = tr("shell-light-bar");
        let route = "googlebook/mode";
        if !googlebook_light_bar::available() {
            return self
                .section_card_for(
                    route,
                    enz_text(tr("shell-light-bar-unavailable")).into_element(),
                )
                .title(title)
                .into();
        }
        let preferences = self.settings.light_bar;
        let mode = self.choice_setting(
            route,
            preferences.mode.label(),
            Mode::ALL
                .into_iter()
                .map(|mode| (mode.label().into(), change(Change::Mode(mode))))
                .collect(),
        );
        let mut frame = preferences
            .frame(Some(60), false, false, (75, [80, 140, 255]), 2)
            .unwrap_or(WHITE);
        // Looking at the outside of the lid, EC 0 is on the right.
        frame.segments.reverse();
        let music = preferences.mode == Mode::Music;
        let samples = if music {
            &[[255, 48, 16], [120, 45, 255], [10, 240, 235]][..]
        } else {
            &frame.segments[..]
        };
        let preview = row(samples.iter().copied().map(|segment| {
            let [r, g, b] = segment
                .map(|channel| f32::from(channel) * f32::from(frame.brightness) / (255.0 * 255.0));
            container(space().height(9).width(Length::Fill))
                .style(move |_| {
                    container::Style::default()
                        .background(Color::from_rgb(r.max(0.10), g.max(0.10), b.max(0.10)))
                        .border(iced::border::rounded(4))
                })
                .into()
        }))
        .width(Length::Fill)
        .spacing(4);
        // The plate stands in for the lid, so white and dark segments read in both themes.
        let preview = container(preview).width(232).padding(8).style(|_| {
            container::Style::default()
                .background(Color::from_rgb8(0x24, 0x25, 0x28))
                .border(
                    iced::border::rounded(8)
                        .width(1)
                        .color(Color::from_rgba8(0xff, 0xff, 0xff, 0.12)),
                )
        });
        let mut content = column![mode].spacing(10);
        if preferences.mode == Mode::Custom {
            content = content.push(container(self.segment_strip()).padding(inset()));
        } else {
            let example = super::settings_row(tr("shell-light-bar-preview")).icon("eye");
            if music {
                content = content
                    .push(
                        example
                            .subtitle(tr("shell-light-bar-music-note"))
                            .subtitle_wrap(true)
                            .into_element(),
                    )
                    .push(container(preview).padding(inset()));
            } else {
                content = content.push(example.control(preview).into_element());
            }
        }
        if preferences.mode != Mode::Off {
            if matches!(
                preferences.mode,
                Mode::Custom | Mode::Static | Mode::Battery
            ) {
                let target = if preferences.mode == Mode::Custom {
                    Target::Segment(self.light_bar_target)
                } else {
                    Target::Base
                };
                content =
                    content.push(self.mark_setting("googlebook/color", self.color_rows(target)));
            }
            if preferences.mode != Mode::Firmware
                || preferences.charging
                || preferences.notifications
            {
                content = content.push(self.number_setting(
                    "googlebook/brightness",
                    i32::from(preferences.brightness),
                    1,
                    100,
                    "%",
                    |percent| change(Change::Brightness(percent as u8)),
                ));
            }
            content = content.push(self.switch_setting_noted(
                "googlebook/charging",
                preferences.charging,
                tr("shell-light-bar-charging-note"),
                |enabled| change(Change::Charging(enabled)),
            ));
            if preferences.charging {
                content = content.push(self.color_rows(Target::Sweep));
            }
            content = content.push(self.switch_setting_noted(
                "googlebook/notifications",
                preferences.notifications,
                tr("shell-light-bar-unread-note"),
                |enabled| change(Change::Notifications(enabled)),
            ));
        }
        self.section_card_for(route, content)
            .title(title)
            .description(tr("shell-light-bar-description"))
            .into()
    }

    fn segment_strip(&self) -> Element<'_, Message> {
        use enzui_widgets::tokens::ButtonTokens;
        let mut strip = row![].spacing(4).align_y(Alignment::Center);
        // Preserve the saved EC indices and segment numbers when mirroring the strip.
        let segments = self.settings.light_bar.segments;
        for (index, [r, g, b]) in segments.into_iter().enumerate().rev() {
            let color = Color::from_rgb8(r, g, b);
            let selected = self.light_bar_target == Some(index);
            let linear = color.into_linear();
            let luminance = linear[0] * 0.2126 + linear[1] * 0.7152 + linear[2] * 0.0722;
            let ink = if luminance > 0.179 {
                Color::BLACK
            } else {
                Color::WHITE
            };
            let tint = |amount: f32| {
                Color::from_rgb(
                    color.r + (ink.r - color.r) * amount,
                    color.g + (ink.g - color.g) * amount,
                    color.b + (ink.b - color.b) * amount,
                )
            };
            let tokens = ButtonTokens {
                primary_bg: color,
                primary_fg: ink,
                primary_hover_bg: tint(0.08),
                primary_pressed_bg: tint(0.16),
                primary_border: if selected { ink } else { tint(0.22) },
                primary_border_width: if selected { 2.0 } else { 1.0 },
                ..ButtonTokens::dark()
            };
            let number = index + 1;
            let label = if selected {
                format!("✓  {number}")
            } else {
                number.to_string()
            };
            let segment = enz_button(label, Message::LightBarTarget(Some(index)))
                .aria_label(format!("{} {number}", tr("shell-light-bar-segment")))
                .id(format!("googlebook-segment-{number}").into())
                .selected(selected)
                .tokens(tokens)
                .elevation(0)
                .height(40)
                .width(Length::Fill)
                .enabled(self.controls_live());
            strip = strip.push(segment.into_element());
        }
        strip
            .push(
                enz_button(
                    if self.light_bar_target.is_none() {
                        format!("✓  {}", tr("shell-all"))
                    } else {
                        tr("shell-all").to_owned()
                    },
                    Message::LightBarTarget(None),
                )
                .kind(if self.light_bar_target.is_none() {
                    ButtonKind::Accent
                } else {
                    ButtonKind::Secondary
                })
                .id("googlebook-segment-all".into())
                .selected(self.light_bar_target.is_none())
                .height(40)
                .enabled(self.controls_live())
                .into_element(),
            )
            .into()
    }

    fn color_rows(&self, target: Target) -> Element<'_, Message> {
        let prefs = self.settings.light_bar;
        let mixed = target == Target::Segment(None)
            && prefs.segments.iter().any(|c| *c != prefs.segments[0]);
        let current = target.rgb(prefs);
        let custom = self.light_bar_editor.open == Some(target);
        let label = if target == Target::Sweep {
            tr("shell-light-bar-sweep")
        } else {
            tr("shell-color")
        };
        let prefix = if target == Target::Sweep {
            "googlebook-light-bar-sweep"
        } else {
            "googlebook-light-bar"
        };
        let live = self.controls_live();
        let mut swatches = row![].spacing(10).align_y(Alignment::Center);
        for (name, [r, g, b]) in PRESETS {
            swatches = swatches.push(
                enz_color_swatch(
                    Color::from_rgb8(r, g, b),
                    Message::LightBarPreset(target, [r, g, b]),
                )
                .size(30.0)
                .radius(15.0)
                .selected(!mixed && !custom && current == [r, g, b])
                .aria_label(tr(name))
                .id_prefix(format!("{prefix}-{name}"))
                .enabled(live)
                .into_element(),
            );
        }
        let swatches = swatches.push(
            enz_button(tr("shell-custom-2"), Message::LightBarCustom(target))
                .kind(ButtonKind::Secondary)
                .id(format!("{prefix}-custom").into())
                .selected(custom)
                .enabled(live)
                .into_element(),
        );
        let mut rows = column![
            super::settings_row(label).icon("palette").into_element(),
            container(swatches.wrap().vertical_spacing(10)).padding(inset().bottom(4.0)),
        ]
        .spacing(6);
        if custom {
            let picker_label = if mixed {
                tr("shell-light-bar-start")
            } else {
                label
            };
            let picker =
                enz_color_picker(self.light_bar_editor.color(target, current), move |color| {
                    Message::LightBarPick(target, color)
                })
                .label(picker_label)
                .id_prefix(format!("{prefix}-color-{}", target.slot()))
                .plane_height(112.0)
                .enabled(live)
                .into_element();
            rows = rows.push(container(picker).padding(inset()));
        }
        rows.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hue_survives_achromatic_edits_and_target_switches() {
        let mut editor = Editor::default();
        let a = Target::Segment(Some(0));
        let b = Target::Segment(None);
        editor.toggle(a);
        let white = editor.pick(a, Hsva::new(240., 0., 1.));
        editor.toggle(a);
        assert!(editor.open.is_none());
        let black = editor.pick(b, Hsva::new(120., 1., 0.));
        editor.toggle(a);
        assert_eq!(
            rgb(Hsva {
                saturation: 1.,
                ..editor.color(a, white)
            }),
            [0, 0, 255]
        );
        assert_eq!(
            rgb(Hsva {
                value: 1.,
                ..editor.color(b, black)
            }),
            [0, 255, 0]
        );
        editor.reset(a);
        assert_eq!(editor.color(a, white).hue, 0.);
    }
}
