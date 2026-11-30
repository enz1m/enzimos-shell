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
}
