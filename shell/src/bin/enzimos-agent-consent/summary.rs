use chrono::{Datelike, NaiveDate};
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
struct Dates {
    from: String,
    to: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Event {
    title: String,
    date: String,
    start_minute: u32,
    duration_minutes: u32,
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

// Only replace the raw preview when every field and the declared effect are understood.
pub(super) fn summarize(request: &Pending) -> Option<Summary> {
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
                target: format!("{start}–{}", day(to)),
                effect: tr("shell-consent-read-effect").into(),
            })
        }
        ("dev.enzim.Calendar", "create_event", "mutating") => {
            let event: Event = serde_json::from_str(args).ok()?;
            // Calendar's QuickAddDuration reducer clamps short events before saving.
            let duration = event.duration_minutes.max(15);
            let end = event.start_minute.checked_add(duration)?;
            if event.title.trim().is_empty() || event.duration_minutes == 0 || end >= 1440 {
                return None;
            }
            Some(Summary {
                action: tr!("shell-consent-add", "title" => escape(&event.title, false)),
                target_label: tr("shell-consent-when"),
                target: format!(
                    "{} · {}–{}",
                    day(date(&event.date)?),
                    clock(event.start_minute),
                    clock(end)
                ),
                effect: tr!("shell-consent-add-effect", "minutes" => duration),
            })
        }
        _ => None,
    }
}
