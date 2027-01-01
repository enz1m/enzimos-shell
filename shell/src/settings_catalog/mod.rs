use enzimos_shell::i18n::tr;
mod category;
mod entries;
mod familiar;
pub use familiar::{Alias, Shortcut, familiar};
mod search;
mod sections;

pub use category::{Category, Folder, Group};
pub use entries::ENTRIES;
pub use search::{
    DESKTOP_GROUP_LIMIT, SearchDestination, SearchGroup, SearchRank, find_section, search_groups,
    section_of, prepare_search, section_entries, with_dictation_near,
};
pub use sections::{SECTIONS, Section};

#[derive(Clone, Copy, Debug)]
pub struct Entry {
    pub category: Category,
    pub route: &'static str,
    title_key: &'static str,
    section_key: &'static str,
    keywords_key: &'static str,
    shortcut: Option<&'static crate::shortcut_map::Action>,
}
impl Entry {
    pub fn title(self) -> &'static str {
        self.shortcut.map_or_else(
            || tr(self.title_key),
            |action| crate::i18n::label(action.name),
        )
    }
    fn title_at(self, index: usize) -> &'static str {
        self.shortcut.map_or_else(
            || crate::i18n::tr_at(index, self.title_key),
            |action| crate::i18n::label_at(index, action.name),
        )
    }
    pub fn section(self) -> &'static str {
        tr(self.section_key)
    }
    fn english_title(self) -> &'static str {
        self.shortcut.map_or_else(
            || crate::i18n::english(self.title_key),
            |action| action.name,
        )
    }
    fn english_search_text(self) -> String {
        format!(
            "{} {} {}",
            self.english_title(),
            crate::i18n::english(self.section_key),
            crate::i18n::english(self.keywords_key)
        )
    }
    pub fn keywords(self) -> &'static str {
        tr(self.keywords_key)
    }

    /// Persisted route prefixes remain stable when settings move between categories.
    pub fn page(self) -> &'static str {
        self.route
            .split_once('/')
            .expect("catalog routes contain a category separator")
            .0
    }
    pub fn category(self) -> Category {
        self.category
    }
    pub fn widget_id(self) -> String {
        format!("setting-{}", self.route)
    }
}
/// Maps legacy whole-page prefixes to categories; individual routes resolve independently.
pub fn category(page: &str) -> Option<Category> {
    Some(match page {
        "appearance" | "sizing" | "wallpaper" | "fonts" => Category::Appearance,
        "shell" | "bar-layout" | "controls" | "dock" => Category::Shell,
        "windows" => Category::Windows,
        "input" => Category::Input,
        "network" => Category::Network,
        "bluetooth" => Category::Bluetooth,
        "phone" => Category::Phone,
        "servers" => Category::Servers,
        "remote" => Category::Remote,
        "sound" => Category::Sound,
        "power" => Category::Power,
        "googlebook" => Category::Googlebook,
        "keyboard" => Category::Keyboard,
        "controllers" => Category::Controllers,
        "accessibility" => Category::Accessibility,
        "printers" => Category::Printers,
        "thunderbolt" => Category::Thunderbolt,
        "disks" => Category::Disks,
        "datetime" => Category::DateTime,
        "developer" => Category::Developer,
        "updates" => Category::Updates,
        "backups" => Category::Backups,
        "about" => Category::About,
        // The Assistant had a page of its own.
        "ai" | "agents" => Category::Ai,
        "apps" => Category::Apps,
        "users" => Category::Users,
        "privacy-security" => Category::PrivacySecurity,
        "quick-search" => Category::Search,
        "notifications" => Category::Notifications,
        "clipboard" => Category::Clipboard,
        "capture" => Category::Capture,
        "plugins" => Category::Shell,
        "display" => Category::Display,
        _ => return None,
    })
}
/// The leading icon of a setting's row. A section's rows carry icons all
/// together or not at all, so titles in one card stay aligned.
pub fn icon(route: &str) -> Option<&'static str> {
    Some(match route {
        "appearance/theme" => "moon",
        "appearance/window_buttons" => "app-window",
        "appearance/focus_ring" => "focus",
        "appearance/window_frame" => "blend",
        "appearance/button_shape" => "rectangle-horizontal",
        "appearance/app_style" => "app-window",
        "appearance/app_style_mode" => "moon",
        "appearance/app_style_corners" => "square-round-corner",
        "appearance/shadows" => "layers",
        "appearance/scrollbars" => "move-vertical",
        "appearance/corners"
        | "sizing/corner_radius"
        | "appearance/islands_radius"
        | "windows/rounding" => "square-round-corner",
        "appearance/density" => "rows-3",
        "appearance/theme_file" => "file-code",
        "sizing/text_size" => "a-large-small",
        "appearance/icon_theme" => "shapes",
        "sizing/icon_size" => "scaling",
        "fonts/weight" => "bold",
        "wallpaper/desktops" => "gallery-horizontal-end",
        "wallpaper/source" => "image",
        "wallpaper/motion" => "film",
        "wallpaper/pause_idle" => "moon",
        "wallpaper/hide_clock" | "datetime/lock_wallpaper_clock" | "datetime/lock_time" => "clock",
        "wallpaper/hide_date" | "datetime/lock_wallpaper_date" | "datetime/lock_date" => {
            "calendar-days"
        }
        "datetime/lock_media" => "music",
        "datetime/lock_style" => "layers",
        "datetime/lock_layout" => "panels-top-left",
        "datetime/lock_font" => "type",
        "datetime/lock_weight" => "bold",
        "datetime/public_appearance" | "datetime/lock_background" => "image",
        "datetime/lock_size" => "scaling",
        "wallpaper/fit" => "crop",
        "sizing/frame_width" => "square-dashed",
        "sizing/bar_height" | "shell/bar" => "panel-top",
        "sizing/sidebar_width" | "appearance/islands_rail" | "shell/sidebar_enabled" => {
            "panel-left"
        }
        "appearance/islands_joined_bar" => "link",
        "appearance/islands_height" => "rectangle-horizontal",
        "appearance/islands_gap" => "between-horizontal-start",
        "appearance/islands_edge_gap" => "move-vertical",
        "appearance/islands_side_gap" | "appearance/islands_padding" => "move-horizontal",
        "appearance/islands_fullscreen_padding" => "maximize",
        "shell/bar_shadow" => "layers",
        "shell/panel_shadow" => "copy",
        "shell/material" => "blend",
        "shell/chrome_color" => "palette",
        "shell/chrome_custom" => "pipette",
        "shell/chrome_opacity" => "layers",
        "shell/glass_tint" => "droplet",
        "shell/glass_blur" => "aperture",
        "shell/glass_bending" => "scan-eye",
        "shell/glass_highlight" => "sun",
        "shell/activity_status" => "activity",
        "shell/sidebar" => "arrow-left-right",
        "shell/sidebar_pin_scope" => "pin",
        "appearance/islands_sidebar_behavior" => "eye",
        "shell/assistant_enabled" => "ai.assistant",
        "ai/assistant-close" => "panel-top-close",
        "shell/assistant_autohide" => "eye-off",
        "shell/assistant_corner" => "corner-down-right",
        "shell/assistant_place" => "message-square",
        "shell/assistant_full_height" => "panel-right",
        "shell/assistant_entry" => "mouse-pointer",
        "ai/gpu" => "cpu",
        "ai/memory-limit" => "memory-stick",
        "ai/idle-unload" => "timer",
        "ai/threads" => "cpu",
        "ai/context" => "text-wrap",
        "ai/default-text-model" => "box",
        "windows/gaps_inner" => "columns-2",
        "windows/gaps_outer" => "square-dashed",
        "windows/border_size" | "windows/border_opacity" | "windows/border_inactive_opacity" => {
            "square"
        }
        "windows/border_color" => "palette",
        "windows/border_custom" => "pipette",
        "windows/animations" | "quick-search/animations" | "quick-search/background_fade" => {
            "wand-sparkles"
        }
        "windows/animation_rate" | "windows/pointer_speed" => "gauge",
        "windows/animation_style" => "film",
        "windows/focus_pointer" => "mouse-pointer",
        "windows/switcher_all_desktops" => "layers",
        "windows/restore_apps" => "history",
        "updates/metered" => "gauge",
        "windows/pointer_acceleration" => "trending-up",
        "windows/left_handed" => "mouse",
        "windows/natural_scroll" => "arrow-down-up",
        "windows/scroll_speed" => "chevrons-up-down",
        "windows/tap_to_click" => "pointer",
        "windows/touchpad_press" => "mouse-right",
        "windows/disable_while_typing" => "keyboard-off",
        "windows/gestures" => "hand",
        "windows/repeat_delay" => "timer",
        "windows/repeat_rate" => "repeat",
        "windows/caps_lock" => "arrow-big-up",
        "windows/compose_key" => "type",
        "windows/super_key" => "command",
        "windows/zoom" => "zoom-in",
        "windows/cursor_size" => "mouse-pointer-2",
        "notifications/dnd" | "notifications/hold_fullscreen" => "bell-off",
        "notifications/critical" => "triangle-alert",
        "notifications/position" => "layout-panel-top",
        "notifications/style" => "brush",
        "notifications/duration" => "timer",
        "notifications/width" => "move-horizontal",
        "notifications/count" => "layers",
        "notifications/images" => "image",
        "notifications/senders" => "users",
        "notifications/history" | "quick-search/recent" => "history",
        "notifications/retention" => "calendar-clock",
        "notifications/budget" => "hard-drive",
        "notifications/clear" => "trash-2",
        "quick-search/enabled" => "search",
        "quick-search/shortcut" => "keyboard",
        "quick-search/compact" => "rows-3",
        "quick-search/rows" => "list-ordered",
        "quick-search/apps" => "layout-grid",
        "quick-search/windows" => "app-window",
        "quick-search/actions" => "settings",
        "quick-search/calculator" => "calculator",
        "quick-search/files" => "file-search",
        "quick-search/in_apps" => "blocks",
        "capture/copy" => "clipboard",
        "quick-search/web" | "quick-search/web-provider" => "globe",
        "quick-search/clear-usage" => "eraser",
        "keyboard/backlight" => "keyboard",
        "keyboard/input_method" => "languages",
        "windows/layout_switch" => "arrow-right-left",
        "googlebook/mode" => "lightbulb",
        "googlebook/color" => "palette",
        "googlebook/brightness" => "sun",
        "googlebook/charging" => "battery-charging",
        "googlebook/notifications" => "bell",
        "power/blank" => "monitor-off",
        "power/lock" => "lock",
        "power/suspend" => "moon",
        "power/suspend_ac" => "plug",
        "power/lid" => "laptop",
        "power/critical" => "battery-warning",
        "power/memory" => "memory-stick",
        "power/temporary_storage" => "hard-drive",
        "power/game_priority" => "chevrons-up",
        "controllers/notify" => "bell",
        "datetime/clock_24h" => "clock-3",
        "datetime/language" => "languages",
        "datetime/formats" => "calendar-days",
        "display/primary" | "display/bar-all-displays" => "monitor",
        "display/brightness" | "display/sdr_white" => "sun",
        "display/hdr" => "monitor",
        "display/enabled" => "power",
        "display/color" => "palette",
        "display/resolution" => "maximize-2",
        "display/refresh" => "activity",
        "display/scale" => "zoom-in",
        "display/rotation" => "rotate-cw",
        "display/position" => "move",
        "display/mirror" => "copy",
        "display/night_light" => "sunset",
        "display/night_light_temperature" => "thermometer",
        "display/night_light_schedule" => "calendar-clock",
        "display/night_light_times" => "clock",
        "display/rounded_corners" | "display/external_corners" => "monitor",
        "display/x11_sharp" => "focus",
        "sound/alert_sound" => "bell",
        "sound/alert_mute" => "volume-x",
        "sound/output" => "speaker",
        "sound/input" | "sound/microphone_test" | "sound/microphone_cleanup" => "mic",
        "accessibility/color_filter" => "palette",
        "accessibility/reduce_motion" => "move",
        "accessibility/keyboard" => "keyboard",
        "accessibility/menu" => "accessibility",
        "accessibility/screen_reader" => "audio-lines",
        "accessibility/sticky_keys" => "arrow-big-up",
        "accessibility/slow_keys" => "timer",
        "accessibility/bounce_keys" => "repeat",
        "apps/screen_time" => "hourglass",
        "backups/history" => "history",
        "backups/schedule" => "calendar-clock",
        "clipboard/history" => "clipboard",
        "clipboard/preview" => "panel-top",
        "clipboard/retention" => "timer",
        "clipboard/middle-click" => "mouse-pointer-click",
        "capture/save" => "folder",
        "capture/format" => "image",
        "capture/jpeg_quality" => "sliders-horizontal",
        "capture/png_compression" => "shrink",
        "capture/container" => "clapperboard",
        "capture/codec" => "film",
        "capture/framerate" => "gauge",
        "capture/quality" => "sparkles",
        "capture/audio" => "volume-2",
        "capture/pointer" => "mouse-pointer-2",
        _ => return None,
    })
}
fn all_entries() -> impl Iterator<Item = Entry> {
    ENTRIES
        .iter()
        .copied()
        .chain(crate::shortcut_map::ACTIONS.iter().map(|action| Entry {
            category: Category::Keyboard,
            route: action.route,
            title_key: "",
            section_key: "shell-keyboard-shortcuts",
            keywords_key: "shell-shortcuts",
            shortcut: Some(action),
        }))
}

pub fn find(route: &str) -> Option<Entry> {
    let route = match route {
        "dock/visible" => "dock/enabled",
        route => moved_route(route).unwrap_or(route),
    };
    all_entries().find(|entry| entry.route == route)
}

/// Preserves links saved under former routes.
fn moved_route(route: &str) -> Option<&'static str> {
    Some(match route {
        "agents/ai-providers" | "agents/local-ai" => "ai/services",
        "agents/local-ai-enable" => "ai/local-ai-enable",
        "agents/local-ai-import" | "agents/speech-import" => "ai/add-model",
        "agents/default-text-model" => "ai/default-text-model",
        "agents/runtime-options" | "agents/runtime-memory" => "ai/memory-limit",
        "agents/runtime-threads" => "ai/threads",
        "agents/runtime-idle" => "ai/idle-unload",
        "agents/runtime-context" => "ai/context",
        "agents/runtime-engine" => "ai/gpu",
        "agents/streaming-speech" => "ai/streaming-speech",
        "agents/default-speech-model" | "agents/speech-models" => "ai/speech-model",
        "ai/service-chat" => "ai/chat",
        "ai/service-writing-tools" => "ai/writing-tools",
        "ai/service-transcription" => "ai/voice-typing",
        "ai/service-text-to-speech" => "ai/text-to-speech",
        "ai/service-ocr" => "ai/ocr",
        "ai/service-translation" => "ai/translation",
        "ai/service-object-detection" => "ai/object-detection",
        "ai/service-object-selection" => "ai/object-selection",
        "ai/service-image-labels" => "ai/image-labels",
        "ai/service-background-removal" => "ai/background-removal",
        "ai/service-embeddings" => "ai/embeddings",
        "agents/online-providers" | "ai/cloud" | "ai/agents" => "ai/accounts",
        "agents/default-ai-provider" => "ai/default-provider",
        "agents/add-ai-provider" => "ai/add-provider",
        "agents/assistant-provider" => "ai/chat-provider",
        "agents/assistant" => "ai/chat",
        "agents/assistant-close-on-blur" => "ai/assistant-close",
        "agents/skills" => "ai/tools",
        "agents/permissions" => "ai/permissions",
        "agents/identities" => "ai/connected",
        "agents/activity" => "ai/activity",
        "agents/voice-typing" => "ai/voice-typing",
        "agents/writing-tools" => "ai/writing-tools",
        "agents/writing-model" => "ai/writing-model",
        "agents/writing-shortcut" => "ai/writing-shortcut",
        _ => return None,
    })
}
pub fn valid_route(route: &str) -> bool {
    SearchDestination::from_id(route).is_some()
        || former_section(route).is_some()
        || find(route).is_some()
}
/// The setting behind a link to a section of its own that it no longer has.
pub fn former_section(id: &str) -> Option<Entry> {
    find(id.strip_prefix("section/")?)
}
pub fn search(query: &str) -> Vec<Entry> {
    let query = enzui_core::palette::normalize(query);
    if query.trim().is_empty() {
        return Vec::new();
    }
    let words: Vec<_> = query.split_whitespace().collect();
    let index = search::search_index();
    let mut found: Vec<_> = index
        .entries
        .iter()
        .filter(|indexed| words.iter().all(|word| indexed.search_text.contains(word)))
        .collect();
    found.sort_by_key(|indexed| {
        (
            !indexed.title_norm.starts_with(&query),
            indexed.entry.shortcut.is_some(),
            indexed.title,
        )
    });
    found.into_iter().map(|indexed| indexed.entry).collect()
}
