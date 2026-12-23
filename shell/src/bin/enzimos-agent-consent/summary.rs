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
