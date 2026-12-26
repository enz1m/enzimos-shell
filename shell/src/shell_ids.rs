//! Wayland app IDs of the Shell's own surfaces and dialogs.
//!
//! Project apps share the `dev.enzim.` prefix, so a prefix test cannot tell
//! them apart from the desktop. The compositor reserves the same names.

const NAMES: &[&str] = &[
    "AgentConsent",
    "AssistantPanel",
    "AssistantTrigger",
    "Authentication",
    "Capture",
    "ClipboardPicker",
    "ClipboardPreview",
    "ControlCenter",
    "Desktop",
    "DevTools",
    "Dictation",
    "DictationPermission",
    "Dock",
    "DriveUnlock",
    "EmojiPicker",
    "FileChooser",
    "GlassSample",
    "Keyboard",
    "KeyringPrompt",
    "Launcher",
    "NetworkSecrets",
    "NotificationCenter",
    "NotificationToasts",
    "Osd",
    "Pinentry",
    "PluginPanel",
    "PortalAccess",
    "PortalDialog",
    "PortalPrint",
    "QuickSearch",
    "RemoveApp",
    "RemotePlaceholder",
    "Settings",
    "SharePicker",
    "Shortcuts",
    "Sidebar",
    "SidebarBacking",
    "SidebarPane",
    "Switcher",
    "Welcome",
    "WindowSpread",
    "WorkspaceOverview",
    "WritingTools",
];

/// Whether `id` names one of the Shell's own windows.
#[must_use]
pub fn is_shell_component(id: &str) -> bool {
    let Some(name) = id.strip_prefix("dev.enzim.") else {
        return false;
    };
    let numbered = ["SecondaryBar-", "Capture-"].iter().any(|stem| {
        name.strip_prefix(stem)
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    });
    numbered || NAMES.contains(&name)
}

#[cfg(test)]
mod tests {
    use super::is_shell_component;

    #[test]
    fn apps_are_not_shell_components() {
        for id in ["dev.enzim.Desktop", "dev.enzim.Settings", "dev.enzim.Capture-2", "dev.enzim.SecondaryBar-1"] {
            assert!(is_shell_component(id), "{id}");
        }
        for id in ["dev.enzim.Files", "dev.enzim.Browser", "dev.enzim.Capture-", "dev.enzim.Capture-x", "org.example.Desktop"] {
            assert!(!is_shell_component(id), "{id}");
        }
    }
}
