//! Pages whose sections are split over tabs.
//!
//! The sidebar shows such a page as a single row, so its tabs are the only way
//! between its parts. The selected section decides which tab is shown.

use super::{Message, SettingsApp};
use enzimos_shell::i18n::tr;
use enzimos_shell::settings_catalog::Category;
use enzui_widgets::view_switcher::{SwitcherPage, enz_view_switcher};
use iced::{Element, Task};

pub(super) struct Tab {
    label: &'static str,
    /// The section at the top of the tab.
    route: &'static str,
}

const APPEARANCE: &[Tab] = &[
    Tab {
        label: "shell-tab-theme",
        route: "appearance/theme",
    },
    Tab {
        label: "shell-tab-shape",
        route: "appearance/corners",
    },
    Tab {
        label: "shell-tab-text",
        route: "sizing/text_size",
    },
    Tab {
        label: "shell-apps",
        route: "appearance/app_style",
    },
    Tab {
        label: "shell-tab-login",
        route: "datetime/lock_time",
    },
];

const BACKUPS: &[Tab] = &[
    Tab {
        label: "shell-tab-get-back",
        route: "backups/points",
    },
    Tab {
        label: "shell-tab-backups",
        route: "backups/schedule",
    },
    Tab {
        label: "shell-snapshots",
        route: "backups/history",
    },
    Tab {
        label: "shell-backup-space",
        route: "backups/space",
    },
];

const KEYBOARD: &[Tab] = &[
    Tab {
        label: "shell-typing",
        route: "keyboard/layouts",
    },
    Tab {
        label: "shell-shortcuts",
        route: "keyboard/shortcuts",
    },
];

pub(super) fn tabs(page: Category) -> &'static [Tab] {
    match page {
        Category::Appearance => APPEARANCE,
        Category::Backups => BACKUPS,
        Category::Keyboard => KEYBOARD,
        _ => &[],
    }
}

/// The tab of `page` that holds `route`, by its first section.
fn tab_of(page: Category, route: &str) -> Option<&'static str> {
    let (group, setting) = route.split_once('/')?;
    let top = match (page, group, setting) {
        (Category::Appearance, "wallpaper", _)
        | (Category::Appearance, "appearance", "theme" | "style" | "accent") => "appearance/theme",
        (Category::Appearance, "sizing" | "fonts", _)
        | (Category::Appearance, "appearance", "icon_theme") => "sizing/text_size",
        (Category::Appearance, "datetime", _) => "datetime/lock_time",
        (Category::Appearance, _, setting) if setting.starts_with("app_style") => {
            "appearance/app_style"
        }
        (Category::Appearance, "appearance", _) => "appearance/corners",
        (Category::Backups, _, "overview" | "now" | "points") => "backups/points",
        (Category::Backups, _, "history" | "snapshots") => "backups/history",
        (Category::Backups, _, "space") => "backups/space",
        (Category::Backups, "backups", _) => "backups/schedule",
        (Category::Keyboard, "windows", "super_key") => "keyboard/shortcuts",
        (Category::Keyboard, "keyboard", setting) if setting.starts_with("shortcut") => {
            "keyboard/shortcuts"
        }
        (Category::Keyboard, "windows" | "keyboard", _) => "keyboard/layouts",
        _ => return None,
    };
    tabs(page)
        .iter()
        .map(|tab| tab.route)
        .find(|route| *route == top)
}

impl SettingsApp {
    /// The tab `page` shows, by its first section.
    pub(super) fn tab(&self, page: Category) -> Option<&'static str> {
        self.navigation
            .selected
            .filter(|_| page == self.page)
            .and_then(|route| tab_of(page, route))
            .or_else(|| tabs(page).first().map(|tab| tab.route))
    }

    pub(super) fn tab_bar(&self, page: Category) -> Element<'_, Message> {
        let tabs = tabs(page);
        let shown = self.tab(page);
        enz_view_switcher(
            tabs.iter()
                .map(|tab| SwitcherPage::new(tab.route, tr(tab.label)))
                .collect(),
            tabs.iter()
                .position(|tab| Some(tab.route) == shown)
                .unwrap_or(0),
            |index| Message::Section(tabs[index].route),
        )
        .stretch(true)
        .enabled(!self.closing)
        .aria_label(page.title())
        .tab_id_prefix(format!("settings-tab-{}", page.page()))
        .into_element()
    }

    /// Selects the tab that holds `route` without moving the page.
    pub(super) fn select_tab(&mut self, route: &str) {
        self.navigation.selected = tab_of(self.page, route);
    }

    /// Shows `route`: the top of its tab for a tab's first section, so the tabs
    /// stay in view, else the section itself.
    pub(super) fn go_to_section(&mut self, route: &'static str, search: bool) -> Task<Message> {
        if tab_of(self.page, route) == Some(route) {
            self.navigation.cancel();
            self.navigation.selected = Some(route);
            return iced::widget::operation::scroll_to(
                "settings-scroll",
                iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: 0.0 },
                iced::widget::operation::Animation::Instant,
            );
        }
        if search {
            self.navigation.request_search_section(route);
        } else {
            self.navigation.request(route);
        }
        Task::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use enzimos_shell::settings_catalog::{ENTRIES, SECTIONS};

    #[test]
    fn every_setting_of_a_tabbed_page_is_on_a_tab() {
        let routes = SECTIONS
            .iter()
            .map(|section| (section.category, section.route))
            .chain(ENTRIES.iter().map(|entry| (entry.category(), entry.route)));
        for (page, route) in routes.filter(|(page, _)| !tabs(*page).is_empty()) {
            assert!(tab_of(page, route).is_some(), "{route}");
        }
    }
}
