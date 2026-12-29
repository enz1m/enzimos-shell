use super::{Category, SearchDestination, SearchGroup, SearchRank, find_section};
use crate::i18n::tr;
use crate::search::{AppTarget, Target, catalogue};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shortcut {
    Files,
    Tasks,
    Settings,
    Overview,
    Launcher,
}

impl Shortcut {
    pub fn id(self) -> &'static str {
        match self {
            Self::Files => "dev.enzim.Files",
            Self::Tasks => "dev.enzim.TaskManager",
            Self::Settings => "dev.enzim.Settings",
            Self::Overview => "overview",
            Self::Launcher => "launcher",
        }
    }

    pub fn title(self) -> &'static str {
        tr(match self {
            Self::Files => "shell-files",
            Self::Tasks => "shell-task-manager",
            Self::Settings => "shell-settings",
            Self::Overview => "shell-dock-window-overview",
            Self::Launcher => "shell-apps",
        })
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Files => "folder",
            Self::Tasks => "activity",
            Self::Settings => "settings",
            Self::Overview => "layers",
            Self::Launcher => "layout-grid",
        }
    }

    pub async fn open(self) -> Result<(), String> {
        use crate::commands::Command;
        let compositor = crate::compositor::Compositor::from_environment()?;
        let command = match self {
            Self::Overview => Command::Overview,
            Self::Launcher => Command::Search,
            Self::Settings => return Ok(()),
            Self::Files | Self::Tasks => {
                let root = std::env::var_os("ENZUI_DESKTOP_ROOT")
                    .map(std::path::PathBuf::from)
                    .ok_or_else(|| tr("shell-application-is-not-installed"))?;
                let target = catalogue::installed_entry(self.id())
                    .and_then(|path| catalogue::read_dock_entry(&path))
                    .and_then(|item| item.target)
                    .unwrap_or_else(|| {
                        Target::App(AppTarget::Prepared(
                            if self == Self::Files {
                                "enzim-files"
                            } else {
                                "enzim-task-manager"
                            }
                            .into(),
                        ))
                    });
                return compositor.execute_search_target(&root, target).await;
            }
        };
        let request = format!(
            "return hl.dispatch(hl.dsp.event('enzui-command:{}'))",
            command.name()
        );
        if compositor.request(&["eval", &request]).await?.trim() == "ok" {
            Ok(())
        } else {
            Err(tr("shell-application-launch-was-rejected").into())
        }
    }
}

#[derive(Clone, Copy)]
pub struct Alias {
    name: &'static str,
    platform: &'static str,
    pub destination: SearchDestination,
}

use SearchDestination::{External, Page, Section};
use Shortcut::{Files, Launcher, Overview, Settings, Tasks};

const NAMES: &[(&str, &str, SearchDestination)] = &[
    ("Finder", "Mac", External(Files)),
    ("Mission Control", "Mac", External(Overview)),
    ("Exposé", "Mac", External(Overview)),
    ("Launchpad", "Mac", External(Launcher)),
    ("Spotlight", "Mac", External(Launcher)),
    ("Activity Monitor", "Mac", External(Tasks)),
    ("Force Quit", "Mac", External(Tasks)),
    ("System Preferences", "Mac", External(Settings)),
    ("Time Machine", "Mac", Page(Category::Backups)),
    ("File Explorer", "Windows", External(Files)),
    ("Windows Explorer", "Windows", External(Files)),
    ("My Computer", "Windows", External(Files)),
    ("Task Manager", "Windows", External(Tasks)),
    ("Start menu", "Windows", External(Launcher)),
    ("Task View", "Windows", External(Overview)),
    ("Programs and Features", "Windows", Page(Category::Apps)),
    ("Add or remove programs", "Windows", Page(Category::Apps)),
    ("Control Panel", "Windows", External(Settings)),
    ("Double click", "", Section("windows/pointer_speed")),
];

pub fn familiar(query: &str) -> Option<Alias> {
    let query = query
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .replace('-', " ")
        .replace('é', "e");
    if query.chars().count() < 4 {
        return None;
    }
    NAMES
        .iter()
        .find(|(name, _, _)| {
            let name = name.to_lowercase().replace('é', "e");
            // "time" or "window" alone means something else here.
            let first = name.find(' ').map_or(0, |end| end + 1);
            query.len() > first && name.starts_with(&query)
        })
        .map(|&(name, platform, destination)| Alias {
            name,
            platform,
            destination,
        })
}

impl Alias {
    pub fn origin(self) -> String {
        match self.platform {
            "Mac" => crate::tr!("shell-search-mac-name", "name" => self.name.to_owned()),
            "Windows" => crate::tr!("shell-search-windows-name", "name" => self.name.to_owned()),
            _ => tr("shell-mouse-touchpad").to_owned(),
        }
    }

    pub(super) fn group(self) -> Option<SearchGroup> {
        let (category, title) = match self.destination {
            External(app) => (Category::Apps, app.title()),
            Page(page) => (page, page.title()),
            Section(route) => {
                let section = find_section(route)?;
                (section.category, tr(section.label))
            }
        };
        Some(SearchGroup {
            destination: self.destination,
            category,
            title,
            controls: Vec::new(),
            rank: SearchRank::ExactPage,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_catalog::search_groups;

    #[test]
    fn familiar_names_lead_to_one_visible_destination() {
        for (query, expected) in [
            ("Finder", External(Files)),
            ("file explorer", External(Files)),
            ("control panel", External(Settings)),
            ("programs and features", Page(Category::Apps)),
            ("activity monitor", External(Tasks)),
            ("force quit", External(Tasks)),
            ("task manager", External(Tasks)),
            ("double-click", Section("windows/pointer_speed")),
            ("double click", Section("windows/pointer_speed")),
        ] {
            let groups = search_groups(query, |_, _| true);
            assert_eq!(groups[0].destination, expected, "{query}");
            assert_eq!(
                groups
                    .iter()
                    .filter(|group| group.destination == expected)
                    .count(),
                1
            );
        }
        assert!(search_groups("double click", |_, _| false).is_empty());
        assert!(familiar("time").is_none() && familiar("windows").is_none());
    }
}
