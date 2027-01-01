//! Human labels for Assistant tool calls.

use crate::i18n::tr;
use serde_json::Value;

/// The label for `tool` without its arguments; unknown tools read as words.
#[must_use]
pub fn title(tool: &str) -> String {
    let known = match tool {
        "file_read" | "read_file" => "shell-agent-tool-read",
        "file_write" | "write_file" => "shell-agent-tool-write",
        "file_rename" => "shell-agent-tool-rename",
        "files_list" => "shell-agent-tool-list",
        "bash" => "shell-agent-tool-terminal",
        "command" | "run_command" => "shell-agent-tool-command",
        "screenshot" => "shell-agent-tool-screenshot",
        "zoom_picture" => "shell-agent-tool-zoom",
        "desktop_setting" => "shell-assistant-change-setting",
        "desktop_open" => "shell-assistant-open-app",
        "desktop_timer" => "shell-assistant-start-timer",
        "device_status" => "shell-assistant-device-status",
        "find_downloads" => "shell-assistant-find-downloads",
        "local_time" => "shell-assistant-local-time-tool",
        "web_fetch" => "shell-assistant-web-fetch-tool",
        "browser_open" => "shell-assistant-browser-open-tool",
        "browser_read" => "shell-assistant-browser-read-tool",
        "add_extension" => "shell-assistant-add-extension-tool",
        "set_setting" => "shell-assistant-change-setting",
        "open_app" => "shell-assistant-open-app",
        "start_timer" => "shell-assistant-start-timer",
        "computer_move" => "shell-assistant-move-pointer",
        "computer_click" => "shell-assistant-click",
        "computer_scroll" => "shell-assistant-scroll",
        "computer_key" => "shell-assistant-press-key",
        "computer_type" => "shell-assistant-type-text",
        _ => return words(tool),
    };
    tr(known).to_owned()
}

/// The label for one call: the harness title when it supplies one, otherwise
/// the tool's label with the file or folder it names.
#[must_use]
pub fn summary(tool: &str, harness_title: &str, arguments: &Value) -> String {
    if !harness_title.trim().is_empty() && harness_title.trim() != tool {
        return harness_title.to_owned();
    }
    let named = match tool {
        "file_read" | "read_file" => "shell-agent-tool-read-named",
        "file_write" | "write_file" => "shell-agent-tool-write-named",
        "files_list" => "shell-agent-tool-list-named",
        _ => return title(tool),
    };
    match arguments["path"]
        .as_str()
        .and_then(|path| std::path::Path::new(path.trim()).file_name())
        .and_then(|name| name.to_str())
    {
        Some(name) => crate::tr!(named, "name" => name.to_owned()),
        None => title(tool),
    }
}

/// The app a call works in, when its name or the harness says so.
///
/// Configured MCP servers reach the panel as `mcp_<server>_<tool>`; the server
/// reads as the app. A server name can itself hold underscores, so the harness's
/// own `app` field wins when it supplies one.
#[must_use]
pub fn app(tool: &str, harness_app: &str) -> Option<String> {
    if !harness_app.trim().is_empty() {
        return Some(words(harness_app.trim()));
    }
    match tool {
        "search_settings" | "get_setting" | "set_setting" | "desktop_setting" => {
            return Some(tr("shell-assistant-tools-app-settings").to_owned());
        }
        "browser_open" | "browser_read" => {
            return Some(tr("shell-assistant-tools-app-browser").to_owned());
        }
        _ => {}
    }
    let rest = tool.strip_prefix("mcp_")?;
    let (server, action) = rest.split_once('_')?;
    (!server.is_empty() && !action.is_empty()).then(|| words(server))
}

/// The action of one call without the app it works in, for a row under its app.
#[must_use]
pub fn action(tool: &str, harness_title: &str, harness_app: &str, arguments: &Value) -> String {
    if !harness_title.trim().is_empty() && harness_title.trim() != tool {
        return harness_title.to_owned();
    }
    if let Some(rest) = tool.strip_prefix("mcp_") {
        let server = harness_app.trim();
        let action = if server.is_empty() {
            rest.split_once('_').map(|(_, action)| action)
        } else {
            rest.strip_prefix(server)
                .and_then(|rest| rest.strip_prefix('_'))
        };
        if let Some(action) = action.filter(|action| !action.is_empty()) {
            return words(action);
        }
    }
    // A terminal call reads as its command line.
    if tool == "bash"
        && let Some(line) = arguments["command"]
            .as_str()
            .and_then(|command| command.lines().find(|line| !line.trim().is_empty()))
    {
        let line = line.trim();
        let multiline = arguments["command"]
            .as_str()
            .unwrap_or("")
            .trim()
            .contains('\n');
        return if line.chars().count() > 60 || multiline {
            format!("{}…", line.chars().take(60).collect::<String>())
        } else {
            line.to_owned()
        };
    }
    if matches!(tool, "open_app" | "desktop_open")
        && let Some(name) = ["app", "name", "app_id"]
            .iter()
            .find_map(|key| arguments[*key].as_str())
            .map(str::trim)
            .filter(|name| !name.is_empty() && name.chars().count() <= 40)
    {
        return crate::tr!("shell-assistant-tools-open-named", "name" => name.to_owned());
    }
    summary(tool, harness_title, arguments)
}

/// Joins app names for one sentence: "Mail", "Mail and Calendar", "Mail, Calendar and Files".
#[must_use]
pub fn join(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => crate::tr!(
            "shell-assistant-tools-and",
            "first" => rest.join(", "),
            "last" => last.clone()
        ),
    }
}

/// A setting's value the way a person would say it.
#[must_use]
pub fn setting_value(id: &str, value: &Value) -> String {
    let percent = matches!(
        id,
        "controls/volume" | "sound/output_volume" | "controls/brightness" | "volume" | "brightness"
    );
    match value {
        Value::Bool(on) => tr(if *on { "shell-on" } else { "shell-off" }).to_owned(),
        Value::Null => tr("shell-unknown").to_owned(),
        Value::Number(number) if percent => {
            crate::tr!("shell-value-percent", "value" => number.to_string())
        }
        Value::String(text) if percent => match text.as_str() {
            "mute" => tr("shell-value-muted").to_owned(),
            "unmute" => tr("shell-value-not-muted").to_owned(),
            "up" => tr("shell-value-up").to_owned(),
            "down" => tr("shell-value-down").to_owned(),
            text => crate::tr!("shell-value-percent", "value" => text.to_owned()),
        },
        Value::String(key) if matches!(id, "datetime/language" | "desktop.language") => {
            crate::i18n::Language::from_key(key)
                .map_or_else(|| key.clone(), |language| language.label().to_owned())
        }
        // Choices are named by plain tokens such as `power-saver`.
        Value::String(token)
            if !id.starts_with("keyboard")
                && token
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || matches!(b, b'-' | b'_')) =>
        {
            let mut words = token.replace(['-', '_'], " ");
            if let Some(first) = words.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            words
        }
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// The name of a setting, from its id or from the short name a tool gives it.
#[must_use]
pub fn setting_name(id: &str) -> String {
    let known = match id {
        "dark_mode" => "shell-dark-mode",
        "dnd" => "shell-do-not-disturb",
        "brightness" => "shell-brightness",
        "volume" => "shell-volume",
        "night_light" => "shell-night-light",
        "power_mode" => "shell-power-mode",
        _ => {
            return crate::settings_catalog::find(id)
                .map_or_else(|| words(id), |entry| entry.title().to_owned());
        }
    };
    tr(known).to_owned()
}

/// The length of a timer: "10 min", "1 h 30 min" or "45 s".
#[must_use]
pub fn timer_length(seconds: u64) -> String {
    [
        ("shell-battery-hours", seconds / 3600),
        ("shell-min-3", seconds / 60 % 60),
        ("shell-value-seconds", seconds % 60),
    ]
    .into_iter()
    .filter(|(_, amount)| *amount > 0)
    .map(|(key, amount)| {
        let amount = amount.to_string();
        crate::tr!(key, "hours" => amount.clone(), "arg0" => amount.clone(), "value" => amount)
    })
    .collect::<Vec<_>>()
    .join(" ")
}

fn words(tool: &str) -> String {
    let spaced = tool.replace(['_', '-'], " ");
    let mut characters = spaced.trim().chars();
    characters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(characters).collect()
    })
}
