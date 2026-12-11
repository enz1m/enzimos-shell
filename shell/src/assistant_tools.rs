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

fn words(tool: &str) -> String {
    let spaced = tool.replace(['_', '-'], " ");
    let mut characters = spaced.trim().chars();
    characters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(characters).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tool_calls_read_as_actions_on_the_named_file() {
        assert_eq!(
            summary(
                "file_read",
                "file_read",
                &json!({"path": "Documents/notes.txt"})
            ),
            "Read \u{2068}notes.txt\u{2069}"
        );
        assert_eq!(
            summary("files_list", "", &json!({"path": "Documents/"})),
            "List \u{2068}Documents\u{2069}"
        );
        assert_eq!(summary("file_read", "", &json!({})), "Read a file");
        assert_eq!(
            summary("file_read", "Open the plan", &json!({})),
            "Open the plan"
        );
        assert_eq!(
            summary("web_fetch", "", &json!({"url": "x"})),
            "Fetch a web page"
        );
        assert_eq!(
            summary("calendar_lookup", "", &json!({})),
            "Calendar lookup"
        );
    }

    #[test]
    fn server_tools_read_as_an_action_in_their_app() {
        assert_eq!(app("mcp_mail_search_messages", "").as_deref(), Some("Mail"));
        assert_eq!(
            action("mcp_mail_search_messages", "", "", &json!({})),
            "Search messages"
        );
        assert_eq!(
            app("mcp_work_mail_send", "work_mail").as_deref(),
            Some("Work mail")
        );
        assert_eq!(
            action("mcp_work_mail_send", "", "work_mail", &json!({})),
            "Send"
        );
        assert_eq!(app("set_setting", "").as_deref(), Some("Settings"));
        assert_eq!(app("file_read", ""), None);
        assert_eq!(app("mcp_", ""), None);
        assert_eq!(
            action("open_app", "", "", &json!({"app": "Calendar"})),
            "Open \u{2068}Calendar\u{2069}"
        );
        assert_eq!(
            action("bash", "", "", &json!({"command": "cargo test -p shell"})),
            "cargo test -p shell"
        );
        assert_eq!(
            action("bash", "", "", &json!({"command": "cd x\nmake"})),
            "cd x…"
        );
        assert_eq!(
            join(&["Mail".into(), "Calendar".into(), "Files".into()]),
            "\u{2068}Mail, Calendar\u{2069} and \u{2068}Files\u{2069}"
        );
    }
}
