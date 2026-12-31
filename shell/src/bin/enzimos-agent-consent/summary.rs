use chrono::{Datelike, NaiveDate, NaiveTime, Timelike};
use enzimos_shell::{agent_center::Pending, i18n::tr, tr};
use serde::Deserialize;

pub(super) struct Summary {
    pub action: String,
    pub target_label: &'static str,
    pub target: String,
    pub effect: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Launch {
    app: String,
    #[serde(default)]
    folder: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Folder {
    #[serde(default)]
    parent: Option<String>,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    query: Option<String>,
    #[serde(rename = "limit")]
    _limit: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Dates {
    from: String,
    to: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Event {
    title: String,
    date: String,
    start: Option<String>,
    end: Option<String>,
    duration_minutes: Option<u32>,
    start_minute: Option<u32>,
    location: Option<String>,
}

fn local_minute(value: &str) -> Option<u32> {
    let time = NaiveTime::parse_from_str(value, "%H:%M").ok()?;
    (time.format("%H:%M").to_string() == value).then(|| time.hour() * 60 + time.minute())
}

impl Event {
    fn interval(&self) -> Option<(u32, u32)> {
        match (
            self.start.as_deref(),
            self.start_minute,
            self.end.as_deref(),
            self.duration_minutes,
        ) {
            (Some(start), None, end, duration) => {
                let start = local_minute(start)?;
                let duration = match (end, duration) {
                    (Some(end), None) => local_minute(end)?.checked_sub(start)?,
                    (None, Some(minutes)) => minutes,
                    _ => return None,
                };
                (15..=1440).contains(&duration).then_some((start, duration))
            }
            // Older Calendar versions clamp short events to fifteen minutes.
            (None, Some(start @ 0..=1439), None, Some(minutes @ 5..=1440)) => {
                Some((start, minutes.max(15)))
            }
            _ => None,
        }
    }
}

// JSON has already doubled literal backslashes and uses newlines for indentation.
// Decoded names need their own escaping so a literal "\u202e" stays distinct.
fn escape(value: &str, json: bool) -> String {
    use std::fmt::Write;
    let mut result = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' if !json => result.push_str(r"\\"),
            '\n' if json => result.push(c),
            c if c.is_control()
                || matches!(c,
                    '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                    | '\u{2066}'..='\u{2069}' | '\u{feff}'
                ) =>
            {
                write!(result, "\\u{:04x}", u32::from(c)).expect("write to string");
            }
            _ => result.push(c),
        }
    }
    result
}

/// Text a person wrote, with its own lines.
fn prose(value: &str) -> String {
    value
        .replace("\r\n", "\n")
        .split('\n')
        .map(|line| escape(line, false))
        .collect::<Vec<_>>()
        .join("\n")
}

fn argument_label(key: &str) -> String {
    tr(match key {
        "text" => "shell-consent-new-text",
        "body" => "shell-consent-message",
        "to" => "shell-consent-to",
        "contact" => "shell-consent-to",
        "subject" => "shell-consent-subject",
        "query" => "shell-consent-search-for",
        "url" => "shell-consent-address",
        "date" => "shell-consent-when",
        "parent" => "shell-consent-folder",
        key if key == "uid" || key.ends_with("_id") => "shell-consent-id",
        key => {
            let mut words = escape(&key.replace('_', " "), false);
            if let Some(first) = words.get_mut(..1) {
                first.make_ascii_uppercase();
            }
            return words;
        }
    })
    .into()
}

/// The arguments as labelled text, or `None` when only the raw request can show them all.
pub(super) fn arguments(request: &Pending) -> Option<Vec<(String, String)>> {
    use serde_json::Value;
    fn value(value: &Value) -> Option<String> {
        Some(match value {
            Value::String(text) => prose(text),
            Value::Number(number) => number.to_string(),
            Value::Bool(true) => tr("shell-consent-yes").into(),
            Value::Bool(false) => tr("shell-consent-no").into(),
            Value::Null | Value::Array(_) | Value::Object(_) => return None,
        })
    }
    let args: serde_json::Map<String, Value> =
        serde_json::from_str(request.arguments.as_deref()?).ok()?;
    // The app has named these items in its own words.
    let named = !request.subject.is_empty() && request.app_id.starts_with("dev.enzim.");
    args.iter()
        .filter(|(key, value)| {
            !value.is_null()
                && value.as_array().is_none_or(|values| !values.is_empty())
                && !matches!(
                    key.as_str(),
                    "limit" | "offset" | "timeout_ms" | "max_chars" | "include_snapshot"
                )
                && !(named && (*key == "uid" || key.ends_with("_id")))
        })
        .map(|(key, argument)| {
            let text = match argument {
                Value::Array(values) => values
                    .iter()
                    .map(value)
                    .collect::<Option<Vec<_>>>()?
                    .join("\n"),
                argument => value(argument)?,
            };
            Some((argument_label(key), text))
        })
        .collect()
}

pub(super) fn details(preview: &str) -> String {
    escape(preview, true)
}

fn date(value: &str) -> Option<NaiveDate> {
    let date = value.parse::<NaiveDate>().ok()?;
    (date.to_string() == value).then_some(date)
}

fn day(date: NaiveDate) -> String {
    date.format("%-d %b %Y").to_string()
}

fn clock(minutes: u32) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

pub(super) fn subject_label(label: &str) -> &'static str {
    tr(match label {
        "mail" => "shell-consent-mail",
        "from" => "shell-consent-from",
        "event" => "shell-consent-event",
        "when" => "shell-consent-when",
        "scope" => "shell-consent-scope",
        "file" => "shell-consent-file",
        "folder" => "shell-consent-folder",
        "photo" => "shell-consent-photo",
        "album" => "shell-consent-album",
        "contents" => "shell-consent-contents",
        "timer" => "shell-consent-timer",
        "document" => "shell-consent-document",
        "track" => "shell-consent-track",
        "setting" => "shell-consent-setting",
        "now" => "shell-consent-now",
        "after" => "shell-consent-after",
        "move_to" => "shell-consent-move-to",
        "address" => "shell-consent-address",
        "calendar" => "shell-consent-calendar",
        "artist" => "shell-consent-artist",
        "device" => "shell-consent-device",
        "new_title" => "shell-consent-new-title",
        "time_now" => "shell-consent-time-now",
        "time_after" => "shell-consent-time-after",
        "place_now" => "shell-consent-place-now",
        "place_after" => "shell-consent-place-after",
        "replaces" => "shell-consent-replaces",
        _ => "shell-consent-item",
    })
}

// Only replace the raw preview when every field and the declared effect are understood.
pub(super) fn summarize(request: &Pending) -> Option<Summary> {
    // The app's own words replace a summary made from the agent's arguments.
    if !request.subject.is_empty() || request.subject_unknown {
        return None;
    }
    let args = request.arguments.as_deref()?;
    match (
        request.app_id.as_str(),
        request.function_id.as_str(),
        request.risk.as_str(),
    ) {
        ("dev.enzim.Settings", "desktop.open", "mutating") => {
            let Launch { app, folder } = serde_json::from_str(args).ok()?;
            if app.trim().is_empty() || (!folder.is_empty() && !app.eq_ignore_ascii_case("Files")) {
                return None;
            }
            let launch = folder.is_empty();
            Some(Summary {
                action: tr("shell-open").into(),
                target_label: tr(if launch {
                    "shell-application"
                } else {
                    "shell-consent-folder"
                }),
                target: escape(if launch { &app } else { &folder }, false),
                effect: tr("shell-consent-target-only").into(),
            })
        }
        ("dev.enzim.Settings", "desktop.timer", "mutating")
        | ("dev.enzim.Clock", "start_timer", "mutating") => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Timer {
                seconds: u64,
            }
            let Timer { seconds } = serde_json::from_str(args).ok()?;
            (seconds > 0).then(|| Summary {
                action: request.function_title.clone(),
                target_label: tr("shell-consent-timer"),
                target: enzimos_shell::assistant_tools::timer_length(seconds),
                effect: tr("shell-consent-timer-effect").into(),
            })
        }
        ("dev.enzim.Text", "read_document", "sensitive_read")
        | ("dev.enzim.Text", "switch_document", "mutating") => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Document {
                document_id: String,
            }
            let document: Document = serde_json::from_str(args).ok()?;
            (!document.document_id.trim().is_empty()).then(|| Summary {
                action: request.function_title.clone(),
                target_label: tr("shell-consent-document"),
                target: escape(&document.document_id, false),
                effect: tr("shell-consent-open-document-only").into(),
            })
        }
        ("dev.enzim.Music", "search_tracks", "sensitive_read")
        | ("dev.enzim.Photos", "search_photos", "sensitive_read") => {
            let Search { query, .. } = serde_json::from_str(args).ok()?;
            let music = request.app_id == "dev.enzim.Music";
            let query = query.filter(|query| !query.trim().is_empty());
            Some(Summary {
                action: tr(if music {
                    "shell-consent-music-search"
                } else {
                    "shell-consent-photos-search"
                })
                .into(),
                target_label: tr("shell-consent-search-for"),
                target: query.map_or_else(
                    || {
                        tr(if music {
                            "shell-consent-all-songs"
                        } else {
                            "shell-consent-all-photos"
                        })
                        .into()
                    },
                    |query| escape(&query, false),
                ),
                effect: tr(if music {
                    "shell-consent-music-search-effect"
                } else {
                    "shell-consent-photos-search-effect"
                })
                .into(),
            })
        }
        ("dev.enzim.Files", "open_folder", "mutating") => {
            let Folder { parent, name } = serde_json::from_str(args).ok()?;
            let name = match parent {
                Some(parent)
                    if !parent.trim().is_empty()
                        && !name.contains('/')
                        && !name.trim().is_empty() =>
                {
                    format!("{}/{}", parent.trim_end_matches('/'), name)
                }
                Some(_) => return None,
                None => name,
            };
            (!name.trim().is_empty()).then(|| Summary {
                action: tr("shell-consent-open").into(),
                target_label: tr("shell-consent-folder"),
                target: escape(&name, false),
                effect: tr("shell-consent-open-effect").into(),
            })
        }
        ("dev.enzim.Calendar", "list_events", "sensitive_read") => {
            let Dates { from, to } = serde_json::from_str(args).ok()?;
            let (from, to) = (date(&from)?, date(&to)?);
            let start = if (from.year(), from.month()) == (to.year(), to.month()) {
                from.day().to_string()
            } else {
                day(from)
            };
            (from <= to).then(|| Summary {
                action: tr("shell-consent-read").into(),
                target_label: tr("shell-consent-when"),
                target: if from == to {
                    day(to)
                } else {
                    format!("{start}–{}", day(to))
                },
                effect: tr("shell-consent-read-effect").into(),
            })
        }
        ("dev.enzim.Calendar", "create_event", "mutating") => {
            let event: Event = serde_json::from_str(args).ok()?;
            let (start, duration) = event.interval()?;
            let date = date(&event.date)?;
            let end = start + duration;
            if event.title.trim().is_empty() {
                return None;
            }
            let mut target = format!("{} · {}–", day(date), clock(start));
            if end >= 1440 {
                target.push_str(&day(date.succ_opt()?));
                target.push_str(" · ");
            }
            target.push_str(&clock(end % 1440));
            if let Some(location) = event.location.filter(|s| !s.is_empty()) {
                target.push_str(" · ");
                target.push_str(&escape(&location, false));
            }
            Some(Summary {
                action: tr!("shell-consent-add", "title" => escape(&event.title, false)),
                target_label: tr("shell-consent-when"),
                target,
                effect: tr!("shell-consent-add-effect", "minutes" => duration),
            })
        }
        _ => None,
    }
}
