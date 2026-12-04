use super::{Message, SettingsApp};
use enzui_shell::{
    googlebook_light_bar::{self, Change, Mode, WHITE},
    i18n::tr,
    settings,
};
use enzui_widgets::{
    color_picker::{Hsva, enz_color_picker},
    text::{TextTone, enz_text},
};
use iced::{
    Color, Element, Length,
    widget::{column, container, row, space},
};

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
        let preview = container(preview).width(256);
        let mut content = column![
            column![
                enz_text(tr("shell-light-bar-preview"))
                    .tone(TextTone::Muted)
                    .into_element(),
                preview
            ]
            .spacing(6),
            mode,
        ]
        .spacing(10);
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
                    let [r, g, b] = preferences.color;
                    content = content.push(
                        self.mark_setting(
                            "googlebook/color",
                            enz_color_picker(
                                Hsva::from_color(Color::from_rgb8(r, g, b)),
                                |color| {
                                    let [r, g, b, _] = color.to_color().into_rgba8();
                                    change(Change::Color([r, g, b]))
                                },
                            )
                            .label(tr("shell-color"))
                            .id_prefix("googlebook-light-bar-color")
                            .plane_height(112.0)
                            .enabled(self.controls_live())
                            .into_element(),
                        ),
                    );
                }
            }
        }
        self.section_card_for(route, content)
            .title(title)
            .description(tr("shell-light-bar-description"))
            .into()
    }
}
