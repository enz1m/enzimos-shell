use super::{Message, SettingsApp};
use enzimos_shell::clipboard::preferences::{Change as Clipboard, Preferences};
use enzimos_shell::i18n::tr;
use enzimos_shell::settings::Change;
use iced::widget::{Column, column};

fn change(change: Clipboard) -> Message {
    Message::Change(Change::Clipboard(change))
}

impl SettingsApp {
    pub(super) fn clipboard_page<'a>(&'a self, body: Column<'a, Message>) -> Column<'a, Message> {
        let clipboard = self.settings.clipboard;
        let history = column![
            self.switch_setting("clipboard/history", clipboard.enabled, |on| {
                change(Clipboard::Enabled(on))
            }),
            self.dependent(clipboard.enabled, || {
                self.switch_setting("clipboard/preview", clipboard.show_in_bar, |on| {
                    change(Clipboard::ShowInBar(on))
                })
            }),
            self.dependent(clipboard.enabled, || {
                self.number_setting(
                    "clipboard/retention",
                    clipboard.minutes.into(),
                    (*Preferences::MINUTES.start()).into(),
                    (*Preferences::MINUTES.end()).into(),
                    " min",
                    |minutes| change(Clipboard::Minutes(minutes as u16)),
                )
            }),
            self.dependent(clipboard.enabled, || {
                self.switch_setting_noted(
                    "clipboard/middle-click",
                    clipboard.middle_click,
                    tr("shell-clipboard-middle-click-note"),
                    |on| change(Clipboard::MiddleClick(on)),
                )
            }),
        ]
        .spacing(2);
        body.push(
            self.section_card_for("clipboard/history", history)
                .title(tr("shell-clipboard-history"))
                .description(tr("shell-clipboard-history-note"))
                .into_element(),
        )
    }
}
