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
                60,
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
        let preview = container(preview)
            .width(232)
            .padding(8)
            .style(|_| {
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
        let mut content = column![preview, mode].spacing(10);
        if preferences.mode != Mode::Off {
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
                if preferences.mode != Mode::Firmware || preferences.charging {
                    content = content.push(self.mark_setting("googlebook/color", self.color_rows()));
                }
            }
        }
        self.section_card_for(route, content)
            .title(title)
            .description(tr("shell-light-bar-description"))
            .into()
    }

    fn color_rows(&self) -> Element<'_, Message> {
        let current = self.settings.light_bar.color;
        let preset = PRESETS.iter().any(|(_, color)| *color == current);
        let custom = self.light_bar_custom || !preset;
        let live = self.controls_live();
        let mut swatches = row![].spacing(10).align_y(Alignment::Center);
        for (name, [r, g, b]) in PRESETS {
            swatches = swatches.push(
                enz_color_swatch(Color::from_rgb8(r, g, b), Message::LightBarPreset([r, g, b]))
                    .size(30.0)
                    .radius(15.0)
                    .selected(!custom && current == [r, g, b])
                    .aria_label(tr(name))
                    .id_prefix(format!("googlebook-light-bar-{name}"))
                    .enabled(live)
                    .into_element(),
            );
        }
        let swatches = swatches.push(
            enz_button(tr("shell-custom-2"), Message::LightBarCustom(!custom || !preset))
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
                    change(Change::Color([r, g, b]))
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
