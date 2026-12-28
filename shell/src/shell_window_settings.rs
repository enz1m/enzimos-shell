//! Shared desktop window settings, sizing and clock text.
use super::{Message, i18n};
use iced::{Task, window};

pub(super) fn resize_chrome(id: window::Id, size: iced::Size) -> Task<Message> {
    window::set_max_size(id, None)
        .chain(window::set_min_size(id, Some(size)))
        .chain(window::set_max_size(id, Some(size)))
        .chain(window::size(id).then(move |current| {
            // A resize to the same size still rebuilds the swapchain, which some drivers
            // take tens of milliseconds to do.
            if (current.width - size.width).abs() < 0.5
                && (current.height - size.height).abs() < 0.5
            {
                Task::none()
            } else {
                window::resize(id, size)
            }
        }))
}

pub(super) fn clock(session: &enzimos_shell::session_preferences::SessionPreferences) -> String {
    {
        let now = chrono::Local::now();
        format!(
            "{}   {}",
            i18n::clock_date(now.date_naive(), true),
            i18n::time(&now, session.clock_24h)
        )
    }
}

pub(super) fn window_settings(app_id: &str, width: f32, height: f32) -> window::Settings {
    window::Settings {
        size: iced::Size::new(width, height),
        // The compositor changes the size of these; a fixed one would lock it.
        resizable: matches!(
            app_id,
            "dev.enzim.NotificationCenter" | "dev.enzim.NotificationToasts" | "dev.enzim.DictationPermission"
        ),
        decorations: false,
        transparent: app_id.starts_with("dev.enzim.Capture-")
            || matches!(
                app_id,
                "dev.enzim.Dock"
                    | "dev.enzim.Desktop"
                    | "dev.enzim.Launcher"
                    | "dev.enzim.ControlCenter"
                    | "dev.enzim.QuickSearch"
                    | "dev.enzim.NotificationCenter"
                    | "dev.enzim.NotificationToasts"
                    | "dev.enzim.Osd"
                    | "dev.enzim.ClipboardPicker"
                    | "dev.enzim.ClipboardPreview"
                    | "dev.enzim.Dictation"
                    | "dev.enzim.Switcher"
                    | "dev.enzim.WindowSpread"
                    | "dev.enzim.Shortcuts"
                    | "dev.enzim.WritingTools"
                    | "dev.enzim.EmojiPicker"
                    | "dev.enzim.Keyboard"
                    | "dev.enzim.PluginPanel"
                    | "dev.enzim.AssistantPanel"
                    | "dev.enzim.AssistantTrigger"
                    | "dev.enzim.WorkspaceOverview"
                    | "dev.enzim.Sidebar"
                    | "dev.enzim.SidebarPane"
                    | "dev.enzim.SidebarBacking"
            ),
        exit_on_close_request: false,
        platform_specific: window::settings::PlatformSpecific {
            application_id: app_id.into(),
            app_drawn_decorations: true,
            ..Default::default()
        },
        ..Default::default()
    }
}
