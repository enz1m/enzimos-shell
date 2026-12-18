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
        let frame = preferences
            .frame(
                Some(60),
                preferences.charging,
                preferences.notifications,
                (75, [80, 140, 255]),
                2,
            )
            .unwrap_or(WHITE);
        let preview = row(frame.segments.into_iter().map(|segment| {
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
        let preview = super::settings_row(tr("shell-light-bar-preview"))
            .icon("eye")
            .control(preview)
            .into_element();
        let mut content = column![mode].spacing(10);
        if preferences.mode == Mode::Custom {
            content = content.push(self.segment_strip());
        } else {
            content = content.push(preview);
        }
        if preferences.mode == Mode::Music {
            content = content.push(enz_text(tr("shell-light-bar-music-note")).into_element());
        }
        if preferences.mode != Mode::Off {
            if matches!(
                preferences.mode,
                Mode::Custom | Mode::Static | Mode::Battery
            ) || preferences.charging && preferences.mode != Mode::Custom
            {
                content = content.push(self.mark_setting("googlebook/color", self.color_rows()));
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
            content = content
                .push(self.switch_setting_noted(
                    "googlebook/charging",
                    preferences.charging,
                    tr("shell-light-bar-charging-note"),
                    |enabled| change(Change::Charging(enabled)),
                ))
                .push(self.switch_setting_noted(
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
        for (index, [r, g, b]) in self.settings.light_bar.segments.into_iter().enumerate() {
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
                enz_button(tr("shell-all"), Message::LightBarTarget(None))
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

    pub(super) fn light_bar_color_change(&self, color: [u8; 3]) -> Change {
        if self.settings.light_bar.mode == Mode::Custom {
            Change::Segment(self.light_bar_target, color)
        } else {
            Change::Color(color)
        }
    }

    fn color_rows(&self) -> Element<'_, Message> {
        let prefs = self.settings.light_bar;
        let segments = prefs.mode == Mode::Custom;
        let mixed = segments
            && self.light_bar_target.is_none()
            && prefs.segments.iter().any(|c| *c != prefs.segments[0]);
        let current = if segments {
            prefs.segments[self.light_bar_target.unwrap_or(0)]
        } else {
            prefs.color
        };
        let preset = PRESETS.iter().any(|(_, color)| *color == current);
        let custom = self.light_bar_custom || (!mixed && !preset);
        let live = self.controls_live();
        let mut swatches = row![].spacing(10).align_y(Alignment::Center);
        for (name, [r, g, b]) in PRESETS {
            swatches = swatches.push(
                enz_color_swatch(
                    Color::from_rgb8(r, g, b),
                    Message::LightBarPreset([r, g, b]),
                )
                .size(30.0)
                .radius(15.0)
                .selected(!mixed && !custom && current == [r, g, b])
                .aria_label(tr(name))
                .id_prefix(format!("googlebook-light-bar-{name}"))
                .enabled(live)
                .into_element(),
            );
        }
        let swatches = swatches.push(
            enz_button(
                tr("shell-custom-2"),
                Message::LightBarCustom(!custom || (!mixed && !preset)),
            )
            .kind(ButtonKind::Secondary)
            .id("googlebook-light-bar-custom".into())
            .enabled(live)
            .into_element(),
        );
        let tokens = super::settings_row_tokens();
        let mut rows = column![
            super::settings_row(tr("shell-color"))
                .icon("palette")
                .into_element(),
            container(swatches.wrap().vertical_spacing(10)).padding(
                iced::Padding::ZERO
                    .left(tokens.padding_x + tokens.icon_slot + tokens.gap)
                    .right(12.0)
                    .bottom(4.0),
            ),
        ]
        .spacing(6);
        if custom {
            let [r, g, b] = current;
            rows = rows.push(
                enz_color_picker(Hsva::from_color(Color::from_rgb8(r, g, b)), |color| {
                    let [r, g, b, _] = color.to_color().into_rgba8();
                    change(self.light_bar_color_change([r, g, b]))
                })
                .label(tr("shell-color"))
                .id_prefix("googlebook-light-bar-color")
                .plane_height(112.0)
                .enabled(live)
                .into_element(),
            );
        }
        rows.into()
    }
}
