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

const SHELL: &[Tab] = &[
    Tab {
        label: "shell-style",
        route: "appearance/shell_style",
    },
    Tab {
        label: "shell-tab-bar",
        route: "shell/bar",
    },
    Tab {
        label: "shell-dock",
        route: "dock/enabled",
    },
    Tab {
        label: "shell-tab-controls",
        route: "controls/network",
    },
    Tab {
        label: "shell-plugins",
        route: "plugins/installed",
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
        Category::Shell => SHELL,
        _ => &[],
    }
}

/// The tab of `page` that holds `route`, by its first section.
pub(super) fn tab_of(page: Category, route: &str) -> Option<&'static str> {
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
        (Category::Shell, "appearance", "islands_sidebar_behavior") => "shell/bar",
        (Category::Shell, "appearance" | "sizing", _) => "appearance/shell_style",
        (Category::Shell, "shell", "bar_shadow" | "panel_shadow" | "material") => {
            "appearance/shell_style"
        }
        (Category::Shell, "shell", setting)
            if setting.starts_with("chrome_") || setting.starts_with("glass_") =>
        {
            "appearance/shell_style"
        }
        (Category::Shell, "shell" | "bar-layout", _) => "shell/bar",
        (Category::Shell, "dock", _) => "dock/enabled",
        (Category::Shell, "controls", _) => "controls/network",
        (Category::Shell, "plugins", _) => "plugins/installed",
        _ => return None,
    };
    tabs(page)
        .iter()
        .map(|tab| tab.route)
        .find(|route| *route == top)
}

/// Sections that open as a page of their own, with a way back to the page they
/// belong to.
const SUBPAGES: &[&str] = &[
    "dock/position",
    "dock/material",
    "dock/visibility",
    "dock/show_running",
    "ai/accounts",
    "ai/chat",
    "ai/writing-tools",
    "ai/voice-typing",
    "ai/translation",
    "ai/photos",
    "ai/ocr",
    "ai/text-to-speech",
    "ai/models",
    "ai/space",
    "ai/apps",
    "ai/advanced",
    "ai/permissions",
    "ai/activity",
    "ai/assistant-window",
    "ai/tools",
    "ai/connected",
];

/// The subpage that `route` was opened from, for one below another.
fn parent_of(route: &str) -> Option<&'static str> {
    match route {
        route if route.starts_with("dock/") => Some("dock/enabled"),
        "ai/models" | "ai/permissions" | "ai/assistant-window" => Some("ai/chat"),
        "ai/activity" => Some("ai/permissions"),
        "ai/tools" | "ai/connected" => Some("ai/advanced"),
        _ => None,
    }
}

/// The subpage that holds `route`.
pub(super) fn subpage_of(route: &str) -> Option<&'static str> {
    enzimos_shell::settings_catalog::section_of(route)
        .map(|section| section.route)
        .filter(|route| SUBPAGES.contains(route))
}

impl SettingsApp {
    /// The subpage that is open.
    pub(super) fn subpage(&self) -> Option<&'static str> {
        self.navigation.selected.and_then(subpage_of)
    }

    /// The tab or subpage that is open.
    pub(super) fn shown_part(&self) -> Option<&'static str> {
        self.subpage().or_else(|| self.tab(self.page))
    }

    /// Returns to the page an open subpage belongs to, where it was left if
    /// that is where the subpage was opened from.
    pub(super) fn leave_subpage(&mut self) -> Task<Message> {
        let parent = self.subpage().and_then(parent_of);
        let opened_here = self.navigation.back.back().is_some_and(|entry| {
            let previous = entry.section.and_then(|route| match parent {
                Some("dock/enabled") => subpage_of(route).or_else(|| tab_of(entry.page, route)),
                _ => subpage_of(route),
            });
            entry.page == self.page && previous == parent
        });
        match parent {
            _ if opened_here => self.navigate_history(false),
            Some(parent) => self.update(Message::Section(parent)),
            None => self.update(Message::Page(self.page)),
        }
    }

    /// The tabs of `page` that this session can show.
    fn shown_tabs(&self, page: Category) -> Vec<&'static Tab> {
        tabs(page)
            .iter()
            .filter(|tab| match tab.route {
                // Its place is held while the plugins are read.
                "dock/enabled" => !self.dock_settings_ready() || self.dock_route_shown("enabled"),
                "plugins/installed" => self.layout_preview,
                _ => true,
            })
            .collect()
    }

    /// The tab `page` shows, by its first section.
    pub(super) fn tab(&self, page: Category) -> Option<&'static str> {
        let tabs = self.shown_tabs(page);
        self.navigation
            .selected
            .filter(|_| page == self.page)
            .and_then(|route| tab_of(page, route))
            .filter(|route| tabs.iter().any(|tab| tab.route == *route))
            .or_else(|| tabs.first().map(|tab| tab.route))
    }

    pub(super) fn tab_bar(&self, page: Category) -> Element<'_, Message> {
        let tabs = self.shown_tabs(page);
        let shown = self.tab(page);
        let routes: Vec<_> = tabs.iter().map(|tab| tab.route).collect();
        enz_view_switcher(
            tabs.iter()
                .map(|tab| SwitcherPage::new(tab.route, tr(tab.label)))
                .collect(),
            tabs.iter()
                .position(|tab| Some(tab.route) == shown)
                .unwrap_or(0),
            move |index| Message::Section(routes[index]),
        )
        .stretch(true)
        .enabled(!self.closing)
        .aria_label(page.title())
        .tab_id_prefix(format!("settings-tab-{}", page.page()))
        .into_element()
    }

    /// Selects the tab or subpage that holds `route` without moving the page.
    pub(super) fn select_tab(&mut self, route: &str) {
        self.navigation.selected = subpage_of(route).or_else(|| tab_of(self.page, route));
    }

    /// Shows `route`: the top of its tab for a tab's first section, so the tabs
    /// stay in view, the top of a subpage, else the section itself.
    pub(super) fn go_to_section(&mut self, route: &'static str, search: bool) -> Task<Message> {
        if tab_of(self.page, route) == Some(route) || subpage_of(route) == Some(route) {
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
    use enzimos_shell::settings_catalog::{ENTRIES, SECTIONS, search_groups};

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

    #[test]
    fn account_searches_and_old_links_lead_to_the_accounts_page() {
        for query in [
            "Codex",
            "Claude",
            "Claude Code",
            "Antigravity",
            "Gemini",
            "ChatGPT",
            "OpenAI",
            "harness",
            "agent",
            "account",
        ] {
            assert!(
                search_groups(query, |_, _| true)
                    .iter()
                    .flat_map(|group| &group.controls)
                    .any(|entry| subpage_of(entry.route) == Some("ai/accounts")),
                "{query}"
            );
        }
        for link in ["ai/cloud", "ai/agents", "agents/online-providers"] {
            assert_eq!(subpage_of(link), Some("ai/accounts"), "{link}");
        }
    }
}
