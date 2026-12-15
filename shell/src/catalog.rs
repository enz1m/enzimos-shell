#[derive(Clone, Copy, Debug)]
pub struct App {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub icon: &'static str,
    /// The app's icon in the icon theme (its application ID), when it has one;
    /// `icon` and `color` draw the stand-in when the theme lacks it.
    pub theme_icon: Option<&'static str>,
    pub color: [u8; 3],
}

impl App {
    pub fn display_name(self) -> &'static str {
        crate::i18n::label(self.name)
    }
    pub fn display_description(self) -> &'static str {
        crate::i18n::label(self.description)
    }
    /// The app's own icon from the icon theme, if the theme has it.
    pub fn themed_icon(self, size: u32) -> Option<std::path::PathBuf> {
        crate::icon_theme::lookup(self.theme_icon?, size)
    }
}

/// The desktop entry id an installed catalog app is known by.
#[must_use]
pub fn desktop_id(id: &str) -> Option<&'static str> {
    Some(match id {
        "enzim-files" => "dev.enzim.Files",
        "enzim-text" => "dev.enzim.Text",
        "enzim-terminal" => "dev.enzim.Terminal",
        "enzim-task-manager" => "dev.enzim.TaskManager",
        _ => return None,
    })
}

pub const APPS: &[App] = &[
    App {
        id: "enzimos-settings",
        name: "Settings",
        description: "Desktop and appearance",
        icon: "settings",
        theme_icon: Some("dev.enzim.Settings"),
        color: [106, 114, 130],
    },
    App {
        id: "enzim-files",
        name: "Files",
        description: "Folders and documents",
        icon: "folder",
        theme_icon: Some("dev.enzim.Files"),
        color: [55, 130, 220],
    },
    App {
        id: "enzim-text",
        name: "Text",
        description: "Write and edit",
        icon: "file-text",
        theme_icon: Some("dev.enzim.Text"),
        color: [61, 151, 126],
    },
    App {
        id: "enzim-terminal",
        name: "Terminal",
        description: "Command line",
        icon: "terminal",
        theme_icon: Some("dev.enzim.Terminal"),
        color: [105, 104, 133],
    },
    App {
        id: "enzim-task-manager",
        name: "System Monitor",
        description: "Processes and resources",
        icon: "activity",
        theme_icon: Some("dev.enzim.TaskManager"),
        color: [147, 103, 199],
    },
];

fn shell_binary(id: &str) -> bool {
    id == "enzimos-settings"
}

pub fn executable(root: &std::path::Path, id: &str) -> std::path::PathBuf {
    if let Some(installed) = crate::installation::layout(root) {
        return if shell_binary(id) {
            installed.bin.join(id)
        } else {
            installed.apps.join(id)
        };
    }
    if shell_binary(id) {
        std::env::var_os("ENZUI_SHELL_BIN_DIR")
            .map(std::path::PathBuf::from)
            .filter(|path| path.is_absolute() && path.starts_with(root))
            .unwrap_or_else(|| root.join("target/debug"))
            .join(id)
    } else {
        root.join(".build/apps/bin").join(id)
    }
}

pub fn matches(app: &App, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    format!("{} {}", app.name, app.description)
        .to_lowercase()
        .contains(&query)
}
