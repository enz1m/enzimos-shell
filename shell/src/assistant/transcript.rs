//! The chat transcript as virtual-list rows: what the service sent, split
//! into rows the panel draws and the list can measure.

use super::card::{self, Card};
use enzui_core::virtual_sequence::{ItemProvider, KeyedProvider, SequenceKey, VariableHeightModel};
use enzimos_shell::agent_mock::Item;
use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use enzui_widgets::{markdown::EnzMarkdownBlock, row_measure::RowMeasurement};
use serde_json::Value;
use std::cell::OnceCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToolStatus {
    Running,
    Done,
    Failed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    Pending,
    Sending(bool),
    Allowed,
    Denied,
    Closed,
    /// Nobody answered before the harness's deadline, so it refused.
    TimedOut,
}

#[derive(Clone, Debug)]
pub(crate) enum Body {
    User {
        text: String,
        steering: bool,
        attachments: Vec<String>,
    },
    Markdown {
        text: Rc<str>,
        blocks: Rc<OnceCell<Vec<EnzMarkdownBlock>>>,
        streaming: bool,
    },
    Image {
        path: String,
        alt: String,
        picture: Picture,
    },
    Card(Rc<Card>),
    Thought {
        text: String,
        millis: u64,
        live: bool,
    },
    /// Consecutive tool calls, drawn as one collapsible line. `Row::open`
    /// expands the group; each call opens its own details.
    Tools {
        calls: Vec<Call>,
    },
    Approval {
        request: String,
        binding: String,
        tool: String,
        /// The request as a question.
        title: String,
        changes: Vec<Change>,
        decision: Decision,
        once_only: bool,
        /// Leave for the session covers this request, not the whole tool.
        this_request: bool,
        reason: String,
        target: String,
        shown: Instant,
        /// When the harness refuses on its own.
        deadline: Option<Instant>,
    },
    Note {
        text: String,
        error: bool,
    },
    Meta {
        status: Option<ReplyStatus>,
        reply: String,
    },
    /// What the model offers to do next. Only a click sends one.
    Next {
        prompts: Vec<(String, String)>,
    },
}

#[derive(Clone, Debug)]
pub(crate) enum ReplyStatus {
    Cancelled,
    Stopped(f32),
    Completed { seconds: f32, tokens: u64 },
}

impl ReplyStatus {
    pub(crate) fn label(&self) -> String {
        match self {
            Self::Cancelled => tr("shell-cancelled").into(),
            Self::Stopped(seconds) => {
                tr!("shell-stopped-after-s", "arg0" => enzimos_shell::i18n::number(format!("{seconds:.1}")))
            }
            Self::Completed { seconds, tokens } if *tokens > 0 => {
                tr!("shell-s-tokens", "arg0" => enzimos_shell::i18n::number(format!("{seconds:.1}")), "arg1" => compact(*tokens))
            }
            Self::Completed { seconds, .. } => format!("{seconds:.1} s"),
        }
    }
}

/// A picture in an answer. Its size is known before its pixels, so the row
/// keeps its height once the picture shows.
#[derive(Clone, Debug, Default)]
pub(crate) struct Picture {
    pub size: Option<(u32, u32)>,
    pub pixels: Pixels,
}

#[derive(Clone, Debug, Default)]
pub(crate) enum Pixels {
    #[default]
    Waiting,
    Ready(iced::widget::image::Handle),
    Missing,
}

/// One line of what an approval would do, as the request states it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    Moved { from: String, to: String },
    Field { name: String, value: String },
}

/// The names tools give to the two ends of a change.
const ENDS: [(&str, &str); 7] = [
    ("path", "new_name"),
    ("from", "to"),
    ("old", "new"),
    ("old_name", "new_name"),
    ("old_path", "new_path"),
    ("old_text", "new_text"),
    ("source", "destination"),
];

/// Every argument of a request, with nothing left out.
fn changes(arguments: &Value) -> Vec<Change> {
    fn text(value: &Value) -> String {
        visible(&value.as_str().map_or_else(
            || serde_json::to_string_pretty(value).unwrap_or_default(),
            str::to_owned,
        ))
    }
    fn walk(name: &str, value: &Value, out: &mut Vec<Change>) {
        match value {
            Value::Null => {}
            Value::Object(map) => {
                let ends = ENDS.iter().find(|(from, to)| {
                    map.get(*from).is_some_and(Value::is_string)
                        && map.get(*to).is_some_and(Value::is_string)
                });
                if let Some((from, to)) = ends {
                    out.push(Change::Moved {
                        from: text(&map[*from]),
                        to: text(&map[*to]),
                    });
                }
                for (key, value) in map {
                    if ends.is_none_or(|(from, to)| key != from && key != to) {
                        walk(key, value, out);
                    }
                }
            }
            Value::Array(items) if items.iter().any(Value::is_object) => {
                for item in items {
                    walk(name, item, out);
                }
            }
            value => out.push(Change::Field {
                name: visible(name),
                value: text(value),
            }),
        }
    }
    let mut out = Vec::new();
    match arguments {
        // A single text, such as a command line, needs no name.
        Value::Object(map) if map.len() == 1 && map.values().all(Value::is_string) => {
            out.extend(map.values().map(|value| Change::Field {
                name: String::new(),
                value: text(value),
            }));
        }
        arguments => walk("", arguments, &mut out),
    }
    out
}

/// A request to one of the desktop's own tools in words. `None` when it does
/// not have exactly the arguments these words cover.
fn desktop_changes(tool: &str, arguments: &Value) -> Option<Vec<Change>> {
    use enzimos_shell::assistant_tools as tools;
    type Map = serde_json::Map<String, Value>;
    fn two<'a>(map: &'a Map, first: &str, second: &str) -> Option<(&'a Value, &'a Value)> {
        (map.len() == 2).then_some(())?;
        Some((map.get(first)?, map.get(second)?))
    }
    let map = arguments.as_object()?;
    let field = |label: &'static str, value: String| Change::Field {
        name: tr(label).to_owned(),
        value: visible(&value.replace(['\u{2068}', '\u{2069}'], "")),
    };
    match tool {
        "desktop_setting" | "set_setting" => {
            let (id, value) = two(map, "setting", "value").or_else(|| two(map, "id", "value"))?;
            let id = id.as_str()?;
            Some(vec![
                field("shell-consent-setting", tools::setting_name(id)),
                field("shell-consent-after", tools::setting_value(id, value)),
            ])
        }
        "desktop_timer" | "start_timer" if map.len() == 1 => {
            let seconds = map
                .get("seconds")?
                .as_u64()
                .filter(|seconds| *seconds > 0)?;
            Some(vec![field(
                "shell-consent-timer",
                tools::timer_length(seconds),
            )])
        }
        "computer_move" | "computer_click" => {
            let (x, y) = two(map, "x", "y")?;
            let percent = |value: &Value| Some(format!("{:.0}", value.as_f64()? * 100.));
            Some(vec![field(
                "shell-assistant-position",
                tr!("shell-assistant-position-value", "x" => percent(x)?, "y" => percent(y)?),
            )])
        }
        _ => None,
    }
}

/// Spells out characters that could hide or reorder part of a request.
fn visible(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if (ch.is_control() && ch != '\n')
            || matches!(ch, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            out.extend(ch.escape_unicode());
        } else {
            out.push(ch);
        }
    }
    out
}

#[derive(Clone, Debug)]
pub(crate) struct Call {
    pub call: String,
    pub tool: String,
    pub app: Option<String>,
    pub label: String,
    /// What the call worked on and where that is, when it names a file or page.
    pub subject: Option<(String, String)>,
    pub arguments: String,
    pub output: String,
    pub status: ToolStatus,
    pub millis: u64,
    pub open: bool,
}

impl Call {
    fn new(call: String, tool: String, title: &str, app: &str, arguments: &Value) -> Self {
        Self {
            app: enzimos_shell::assistant_tools::app(&tool, app),
            label: enzimos_shell::assistant_tools::action(&tool, title, app, arguments),
            subject: subject(arguments),
            call,
            tool,
            arguments: pretty(arguments),
            output: String::new(),
            status: ToolStatus::Running,
            millis: 0,
            open: false,
        }
    }
}

fn subject(arguments: &Value) -> Option<(String, String)> {
    if let Some(path) = arguments["path"].as_str().map(str::trim) {
        let path = std::path::Path::new(path);
        let name = path.file_name()?.to_str()?;
        let folder = path
            .parent()
            .and_then(|parent| parent.file_name())
            .and_then(|folder| folder.to_str())
            .unwrap_or("");
        return Some((name.to_owned(), folder.to_owned()));
    }
    let url = arguments["url"].as_str()?;
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let (host, page) = rest.split_once('/').unwrap_or((rest, ""));
    Some(if page.is_empty() {
        (host.to_owned(), String::new())
    } else {
        (page.to_owned(), host.to_owned())
    })
}

/// What a group says when collapsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Summary {
    pub text: String,
    pub icon: &'static str,
    pub status: ToolStatus,
    pub failed: usize,
}

/// What the finished calls did, in their order: "Read 2 files, used Calendar".
fn done(calls: &[Call]) -> String {
    let mut kinds: Vec<(&str, usize)> = Vec::new();
    let mut apps: Vec<String> = Vec::new();
    for call in calls {
        let kind = match call.tool.as_str() {
            "browser_open" | "browser_read" | "web_fetch" => "shell-assistant-did-pages",
            _ if call.app.is_some() => {
                let app = call.app.clone().unwrap_or_default();
                if !apps.contains(&app) {
                    apps.push(app);
                }
                "shell-assistant-did-apps"
            }
            "file_read" | "read_file" => "shell-assistant-did-read",
            "files_list" | "search_files" => "shell-assistant-did-list",
            "file_write" | "write_file" => "shell-assistant-did-write",
            "file_rename" => "shell-assistant-did-rename",
            "bash" | "command" | "run_command" => "shell-assistant-did-commands",
            "web_search" => "shell-assistant-did-search",
            "screenshot" => "shell-assistant-did-screenshots",
            "zoom_picture" => "shell-assistant-did-zoom",
            _ => "shell-assistant-did-tools",
        };
        match kinds.iter_mut().find(|(known, _)| *known == kind) {
            Some((_, count)) => *count += 1,
            None => kinds.push((kind, 1)),
        }
    }
    let text = kinds
        .into_iter()
        .map(|(kind, count)| {
            tr!(kind, "count" => count, "apps" => enzimos_shell::assistant_tools::join(&apps))
        })
        .collect::<Vec<_>>()
        .join(", ");
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

/// The collapsed line: the running step, or the apps used and how many calls.
pub(crate) fn summarize(calls: &[Call], running: bool) -> Summary {
    let failed = calls
        .iter()
        .filter(|call| call.status == ToolStatus::Failed)
        .count();
    let reading = calls.iter().all(|call| {
        matches!(
            call.tool.as_str(),
            "file_read"
                | "read_file"
                | "files_list"
                | "search_files"
                | "web_fetch"
                | "browser_read"
                | "web_search"
        )
    });
    let icon = if reading { "book-open" } else { "list-checks" };
    let current = calls
        .iter()
        .rev()
        .find(|call| call.status == ToolStatus::Running);
    if running && let Some(call) = current {
        let text = match &call.app {
            Some(app) => {
                tr!("shell-assistant-tools-step-in-app", "action" => call.label.clone(), "app" => app.clone())
            }
            None => tr!("shell-assistant-tools-step", "action" => call.label.clone()),
        };
        return Summary {
            text,
            icon,
            status: ToolStatus::Running,
            failed,
        };
    }
    let status = if failed > 0 {
        ToolStatus::Failed
    } else if calls.iter().all(|call| call.status == ToolStatus::Done) {
        ToolStatus::Done
    } else {
        ToolStatus::Cancelled
    };
    Summary {
        text: done(calls),
        icon,
        status,
        failed,
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Row {
    pub key: String,
    pub body: Body,
    pub open: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Segment {
    Text(String),
    Image { alt: String, path: String },
    Card(Card),
}

fn image(line: &str) -> Option<(String, String)> {
    let rest = line.trim().strip_prefix("![")?;
    let (alt, rest) = rest.split_once("](")?;
    let path = rest.strip_suffix(')')?;
    (!path.is_empty() && !path.contains(' ')).then(|| (alt.to_owned(), path.to_owned()))
}

/// The last question of a saved chat and the text of its answer. Reads back only
/// as far as that question and opens no pictures.
pub(super) fn last_exchange(items: &[Value]) -> (String, String) {
    let mut answers = Vec::new();
    let mut question = "";
    for item in items.iter().rev() {
        let text = item["text"].as_str().unwrap_or_default();
        match item["kind"].as_str() {
            Some("user") => {
                question = text;
                break;
            }
            Some("assistant") => answers.push(text),
            _ => {}
        }
    }
    let answer = answers
        .into_iter()
        .rev()
        .flat_map(segments)
        .filter_map(|segment| match segment {
            Segment::Text(text) => Some(text),
            Segment::Image { .. } => None,
            Segment::Card(card) => Some(card.text().replace('\n', "  \n")),
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    (question.to_owned(), answer)
}

/// How many lines of a request an approval card shows before its "more" button.
pub(super) const CHANGES: usize = 3;

// Split at paragraph boundaries outside code fences to bound virtual-list realization.
const PIECE: usize = 1400;

// Images occupy separate rows for decode caching and height estimation; tables remain markdown.
fn segments(source: &str) -> Vec<Segment> {
    let mut out = Vec::new();
    let mut text = String::new();
    let mut fence = false;
    let flush = |text: &mut String, out: &mut Vec<Segment>| {
        if !text.trim().is_empty() {
            out.push(Segment::Text(text.trim_matches('\n').to_owned()));
        }
        text.clear();
    };
    let mut lines = source.split('\n');
    while let Some(line) = lines.next() {
        if !fence && card::opens(line) {
            match card::read(&mut lines) {
                Ok(card) => {
                    flush(&mut text, &mut out);
                    out.push(Segment::Card(card));
                }
                Err(inner) => {
                    text.push_str(&inner);
                    text.push('\n');
                }
            }
            continue;
        }
        if line.trim_start().starts_with("```") {
            fence = !fence;
        }
        if !fence {
            if let Some((alt, path)) = image(line) {
                flush(&mut text, &mut out);
                out.push(Segment::Image { alt, path });
                continue;
            }
            if line.trim().is_empty() && text.len() > PIECE {
                flush(&mut text, &mut out);
                continue;
            }
        }
        // Use the panel's absolute heading scale for row height estimates.
        let heading = line.len() - line.trim_start_matches('#').len();
        if !fence
            && (1..=6).contains(&heading)
            && line
                .get(heading..)
                .is_some_and(|tail| tail.starts_with(' '))
        {
            text.push_str(&"#".repeat((heading + 3).min(6)));
            text.push_str(line.get(heading..).unwrap_or_default());
        } else {
            text.push_str(line);
        }
        text.push('\n');
    }
    flush(&mut text, &mut out);
    out
}

/// An answer as the reader sees it, with its cards as plain lines.
fn readable(text: &str) -> String {
    let mut out = Vec::new();
    let mut lines = text.split('\n');
    while let Some(line) = lines.next() {
        if card::opens(line) {
            out.push(match card::read(&mut lines) {
                Ok(card) => card.text(),
                Err(text) => text,
            });
        } else {
            out.push(line.to_owned());
        }
    }
    out.join("\n")
}

// Hold incomplete image, table and card syntax until it is complete.
fn settled(text: &str) -> &str {
    let mut card = None;
    let mut fence = false;
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        if card.is_some() {
            if line.trim() == "```" {
                card = None;
            }
        } else if !fence
            && (card::opens(line)
                || (!line.ends_with('\n') && line.trim_start().starts_with("```")))
        {
            card = Some(at);
        } else if line.trim_start().starts_with("```") {
            fence = !fence;
        }
        at += line.len();
    }
    if let Some(start) = card {
        return text.get(..start).unwrap_or_default();
    }
    let tail = text.rsplit('\n').next().unwrap_or("");
    if tail.trim_start().starts_with("![") || tail.trim_start().starts_with('|') {
        text.get(..text.len() - tail.len()).unwrap_or_default()
    } else {
        text
    }
}

fn reader(path: &str) -> Option<raster::ImageReader<std::io::BufReader<std::fs::File>>> {
    let path = std::path::Path::new(path.strip_prefix("file://").unwrap_or(path));
    use std::{io::BufReader, os::unix::fs::OpenOptionsExt};

    if !path.is_absolute() {
        return None;
    }
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > 16 << 20 {
        return None;
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
        .open(path)
        .ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > 16 << 20 {
        return None;
    }
    let mut reader = raster::ImageReader::new(BufReader::new(file))
        .with_guessed_format()
        .ok()?;
    let mut limits = raster::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    reader.limits(limits);
    Some(reader)
}

/// Reads a picture, no larger than the panel can show it. Blocks.
pub(super) fn decode(path: &str) -> Picture {
    // Sharp at three pixels per point, the densest screens in use.
    const WIDEST: u32 = 3 * CONTENT_WIDTH as u32;
    let read = || {
        let image = reader(path)?.decode().ok()?;
        let (width, height) = (image.width(), image.height());
        if width == 0 || height == 0 {
            return None;
        }
        let image = if width > WIDEST {
            let tall = (u64::from(height) * u64::from(WIDEST)).div_ceil(u64::from(width));
            image.thumbnail_exact(WIDEST, tall as u32)
        } else {
            image
        }
        .into_rgba8();
        let (w, h) = image.dimensions();
        let handle = iced::widget::image::Handle::from_rgba(w, h, image.into_raw());
        Some(Picture {
            size: Some((width, height)),
            pixels: Pixels::Ready(handle),
        })
    };
    read().unwrap_or(Picture {
        size: None,
        pixels: Pixels::Missing,
    })
}

pub(super) type Sizes = HashMap<String, (u32, u32)>;

/// The sizes of a saved chat's pictures, from their headers. Blocks, but gives
/// up on the rest after a moment so that slow storage cannot hold back the text.
pub(super) fn sizes(items: &[Value]) -> Sizes {
    let started = Instant::now();
    let mut sizes = Sizes::new();
    for item in items.iter().rev() {
        let text = item["text"].as_str().unwrap_or_default();
        if item["kind"] != "assistant" || !text.contains("![") {
            continue;
        }
        for segment in segments(text) {
            if started.elapsed().as_millis() > 150 {
                return sizes;
            }
            if let Segment::Image { path, .. } = segment
                && !sizes.contains_key(&path)
                && let Some(size) = reader(&path).and_then(|reader| reader.into_dimensions().ok())
                && size.0 > 0
                && size.1 > 0
            {
                sizes.insert(path, size);
            }
        }
    }
    sizes
}

/// How the panel's content column is laid out, for height estimates.
pub(super) const CONTENT_WIDTH: f32 = 368.0;

impl Picture {
    /// The room the picture takes in the panel.
    pub(crate) fn shown(&self) -> Option<iced::Size> {
        let (width, height) = self.size?;
        let shown = CONTENT_WIDTH.min(width as f32);
        Some(iced::Size::new(shown, shown * height as f32 / width as f32))
    }
}

fn wrapped_lines(text: &str, per_line: usize) -> usize {
    text.lines()
        .map(|line| line.chars().count().div_ceil(per_line).max(1))
        .sum::<usize>()
        .max(1)
}

fn estimate(row: &Row) -> f32 {
    match &row.body {
        Body::User { text, .. } => 40.0 + 18.0 * wrapped_lines(text, 50) as f32,
        Body::Markdown { text, .. } => {
            let (mut lines, mut code, mut table) = (0, 0, 0);
            for line in text.lines() {
                lines += line.chars().count().div_ceil(58).max(1);
                code += usize::from(line.starts_with("    ") || line.starts_with("```"));
                table += usize::from(line.trim_start().starts_with('|'));
            }
            12.0 + 19.5 * lines.max(1) as f32
                + 4.0 * text.matches("\n\n").count() as f32
                + 6.0 * code as f32
                + 10.0 * table as f32
        }
        Body::Image { picture, .. } => picture.shown().map_or(40.0, |size| size.height + 30.0),
        Body::Card(card) => card.estimate(),
        Body::Thought { text, .. } => {
            if row.open {
                44.0 + 17.0 * wrapped_lines(text, 58) as f32
            } else {
                30.0
            }
        }
        Body::Tools { calls } => {
            let failures: f32 = calls
                .iter()
                .filter(|call| call.status == ToolStatus::Failed && !call.output.trim().is_empty())
                .map(|call| 17.0 * wrapped_lines(call.output.trim(), 50).min(4) as f32)
                .sum();
            if row.open {
                34.0 + calls
                    .iter()
                    .map(|call| {
                        26.0 + if call.open {
                            90.0 + 15.0 * call.output.lines().count().min(12) as f32
                        } else {
                            0.0
                        }
                    })
                    .sum::<f32>()
                    + failures
            } else {
                30.0 + failures
            }
        }
        Body::Approval {
            changes,
            reason,
            target,
            ..
        } => {
            118.0
                + 22.0 * changes.len().min(CHANGES + 1) as f32
                + if reason.is_empty() { 0.0 } else { 34.0 }
                + if target.is_empty() {
                    0.0
                } else {
                    12.0 + 16.0 * wrapped_lines(target, 45) as f32
                }
        }
        Body::Note { .. } => 40.0,
        Body::Meta { .. } => 26.0,
        Body::Next { prompts } => 14.0 + 38.0 * prompts.len() as f32,
    }
}

#[derive(Clone, Debug)]
struct Live {
    reply: String,
    streamed_message: bool,
    // The reply's rows begin here; earlier rows of the turn are settled.
    start: usize,
    message: u64,
    thinking: Option<(usize, Instant)>,
}

#[derive(Clone, Default)]
pub(crate) struct Transcript {
    pub rows: Vec<Row>,
    heights: Vec<f32>,
    geometry: OnceCell<VariableHeightModel>,
    next: u64,
    live: Option<Live>,
    said: String,
    images: HashMap<String, Picture>,
    /// Counts the chats shown here, so a picture read for an earlier one is told apart.
    chat: u64,
}

impl Transcript {
    fn key(&mut self, kind: &str) -> String {
        self.next += 1;
        format!("{kind}-{}", self.next)
    }
    fn push(&mut self, kind: &str, body: Body) {
        self.drop_next();
        let key = self.key(kind);
        let row = Row {
            key,
            body,
            open: false,
        };
        self.heights.push(estimate(&row));
        self.geometry.take();
        self.rows.push(row);
    }
    fn drop_next(&mut self) {
        if matches!(
            self.rows.last(),
            Some(Row {
                body: Body::Next { .. },
                ..
            })
        ) {
            self.rows.pop();
            self.heights.pop();
            self.geometry.take();
        }
    }
    /// Offers next prompts under the last answer, or takes them away.
    pub(crate) fn suggest(&mut self, prompts: Vec<(String, String)>) {
        self.drop_next();
        if !prompts.is_empty() && !self.rows.is_empty() {
            self.push("next", Body::Next { prompts });
        }
    }
    /// How many rows belong to the conversation itself.
    pub(crate) fn said_rows(&self) -> usize {
        self.rows.len()
            - usize::from(matches!(
                self.rows.last(),
                Some(Row {
                    body: Body::Next { .. },
                    ..
                })
            ))
    }
    /// The last question and the start of its answer.
    pub(crate) fn ending(&self) -> (String, String) {
        let question = self.last_user().map_or("", |(text, _)| text).to_owned();
        let mut parts = Vec::new();
        for row in self.rows.iter().rev() {
            match &row.body {
                Body::Markdown { text, .. } => parts.push(text.to_string()),
                Body::Card(card) => parts.push(card.text().replace('\n', "  \n")),
                Body::User { .. } => break,
                _ => {}
            }
        }
        parts.reverse();
        (question, parts.join("\n\n"))
    }
    /// The request that waits for an answer.
    pub(crate) fn waiting(&self) -> Option<String> {
        self.rows.iter().rev().find_map(|row| match &row.body {
            Body::Approval {
                title,
                decision: Decision::Pending,
                ..
            } => Some(title.clone()),
            _ => None,
        })
    }
    /// The step under way, for the button while the panel is closed.
    pub(crate) fn step(&self) -> String {
        // An answered approval stands below the step it was for.
        let mut latest = self.rows.iter().rev().map(|row| &row.body);
        match latest.find(|body| !matches!(body, Body::Approval { .. })) {
            Some(Body::Tools { calls })
                if calls.iter().any(|call| call.status == ToolStatus::Running) =>
            {
                summarize(calls, true).text
            }
            _ => self.activity().to_owned(),
        }
    }
    pub(crate) fn clear(&mut self) {
        *self = Self {
            next: self.next,
            chat: self.chat + 1,
            ..Self::default()
        };
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
    fn image(&mut self, path: &str) -> Picture {
        self.images.entry(path.to_owned()).or_default().clone()
    }
    /// The next picture to read, nearest to what the panel shows, with the chat it is for.
    pub(crate) fn next_picture(&self, top: f32, bottom: f32) -> Option<(u64, String)> {
        let waiting = |picture: &Picture| matches!(picture.pixels, Pixels::Waiting);
        if !self.images.values().any(waiting) {
            return None;
        }
        let mut end = 0.0;
        let mut nearest: Option<(f32, &str)> = None;
        for (row, height) in self.rows.iter().zip(&self.heights) {
            let start = end;
            end += height;
            if let Body::Image { path, picture, .. } = &row.body
                && waiting(picture)
            {
                let away = (top - end).max(start - bottom).max(0.0);
                if nearest.is_none_or(|(least, _)| away < least) {
                    nearest = Some((away, path));
                }
            }
        }
        nearest.map(|(_, path)| (self.chat, path.to_owned()))
    }
    /// Shows a picture that was read, unless its chat is gone. Returns the
    /// scroll offset that keeps what is on screen in place.
    pub(crate) fn pictured(
        &mut self,
        chat: u64,
        path: &str,
        mut read: Picture,
        mut scroll: f32,
    ) -> f32 {
        if chat != self.chat {
            return scroll;
        }
        let Some(known) = self.images.get_mut(path) else {
            return scroll;
        };
        let grew = known.size.is_none() && read.size.is_some();
        read.size = known.size.or(read.size);
        *known = read.clone();
        for index in 0..self.rows.len() {
            let row = &mut self.rows[index];
            match &mut row.body {
                Body::Image {
                    path: shown,
                    picture,
                    ..
                } if shown == path => *picture = read.clone(),
                _ => continue,
            }
            if grew {
                let height = estimate(row);
                self.geometry();
                scroll = self.measure(RowMeasurement { index, height }, scroll);
            }
        }
        scroll
    }
    pub(crate) fn geometry(&self) -> &VariableHeightModel {
        self.geometry
            .get_or_init(|| VariableHeightModel::new(self.heights.iter().copied()))
    }

    pub(crate) fn measure(&mut self, measurement: RowMeasurement, scroll: f32) -> f32 {
        let Some(height) = self.heights.get_mut(measurement.index) else {
            return scroll;
        };
        *height = measurement.height;
        if let Some(model) = self.geometry.get_mut() {
            enzui_widgets::virtual_list::reconcile_measurements(model, scroll, [measurement.into()])
        } else {
            scroll
        }
    }

    fn reply(&mut self, start: usize, message: u64, text: &str, streaming: bool) {
        let pieces = segments(if streaming { settled(text) } else { text });
        let end = start + pieces.len();
        for (index, piece) in pieces.into_iter().enumerate() {
            let slot = start + index;
            let live = streaming && slot + 1 == end;
            let body = match piece {
                Segment::Text(text) => {
                    if let Some(Row {
                        body:
                            Body::Markdown {
                                text: previous,
                                streaming,
                                ..
                            },
                        ..
                    }) = self.rows.get_mut(slot)
                        && previous.as_ref() == text
                    {
                        *streaming = live;
                        continue;
                    }
                    Body::Markdown {
                        blocks: Rc::default(),
                        text: text.into(),
                        streaming: live,
                    }
                }
                Segment::Card(card) => {
                    if let Some(Row {
                        body: Body::Card(previous),
                        ..
                    }) = self.rows.get(slot)
                        && **previous == card
                    {
                        continue;
                    }
                    Body::Card(Rc::new(card))
                }
                Segment::Image { alt, path } => {
                    if let Some(Row {
                        body:
                            Body::Image {
                                alt: previous_alt,
                                path: previous_path,
                                ..
                            },
                        ..
                    }) = self.rows.get(slot)
                        && *previous_alt == alt
                        && *previous_path == path
                    {
                        continue;
                    }
                    Body::Image {
                        picture: self.image(&path),
                        alt,
                        path,
                    }
                }
            };
            let row = Row {
                key: format!("reply-{message}-{index}"),
                body,
                open: false,
            };
            if let Some(previous) = self.rows.get_mut(slot) {
                if std::mem::discriminant(&previous.body) != std::mem::discriminant(&row.body) {
                    self.heights[slot] = estimate(&row);
                    self.geometry.take();
                }
                *previous = row;
            } else {
                self.heights.push(estimate(&row));
                self.rows.push(row);
                self.geometry.take();
            }
        }
        if end < self.rows.len() {
            self.rows.truncate(end);
            self.heights.truncate(end);
            self.geometry.take();
        }
    }
    // A saved chat, as `session.export` lists it.
    pub(crate) fn load(&mut self, items: &[Value], sizes: Sizes) {
        self.clear();
        self.images.extend(sizes.into_iter().map(|(path, size)| {
            let picture = Picture {
                size: Some(size),
                pixels: Pixels::Waiting,
            };
            (path, picture)
        }));
        for value in items {
            let Some(item) = Item::from_json(value) else {
                continue;
            };
            match item {
                Item::User(text) => self.push(
                    "user",
                    Body::User {
                        text,
                        steering: false,
                        attachments: value["attachments"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect(),
                    },
                ),
                Item::Assistant(text) => {
                    self.next += 1;
                    let message = self.next;
                    let start = self.rows.len();
                    self.reply(start, message, &text, false);
                    if !text.trim().is_empty() {
                        self.push(
                            "meta",
                            Body::Meta {
                                status: None,
                                reply: readable(&text),
                            },
                        );
                    }
                }
                Item::Reasoning { text, millis } => self.push(
                    "thought",
                    Body::Thought {
                        text,
                        millis,
                        live: false,
                    },
                ),
                Item::Tool {
                    tool,
                    title,
                    arguments,
                    output,
                    status,
                    millis,
                } => {
                    let mut call = Call::new(String::new(), tool, &title, "", &arguments);
                    call.output = output;
                    call.status = match status.as_str() {
                        "failed" => ToolStatus::Failed,
                        "cancelled" => ToolStatus::Cancelled,
                        _ => ToolStatus::Done,
                    };
                    call.millis = millis;
                    self.add_call(call);
                }
                Item::Note(text) => self.push("note", Body::Note { text, error: false }),
            }
        }
    }
    pub(crate) fn begin(&mut self, prompt: &str, attachments: Vec<String>) {
        self.push(
            "user",
            Body::User {
                text: prompt.to_owned(),
                steering: false,
                attachments,
            },
        );
        self.said.clear();
        self.next += 1;
        self.live = Some(Live {
            reply: String::new(),
            streamed_message: false,
            start: self.rows.len(),
            message: self.next,
            thinking: None,
        });
    }
    pub(crate) fn activity(&self) -> &'static str {
        let Some(live) = &self.live else { return "" };
        if live.thinking.is_some() {
            return "Thinking";
        }
        match self.rows.last().map(|row| &row.body) {
            Some(Body::Tools { calls })
                if calls
                    .last()
                    .is_some_and(|call| call.status == ToolStatus::Running) =>
            {
                match calls.last().map_or("", |call| call.tool.as_str()) {
                    "bash" | "command" | "run_command" => tr("shell-running-a-command"),
                    "file_read" | "read_file" => tr("shell-reading-a-file"),
                    "file_write" | "write_file" => tr("shell-writing-a-file"),
                    "files_list" | "search_files" => tr("shell-searching-files"),
                    "render_chart" => tr("shell-rendering-a-chart"),
                    _ => tr("shell-using-a-tool"),
                }
            }
            Some(Body::Approval {
                decision: Decision::Pending,
                ..
            }) => tr("shell-waiting-for-your-approval"),
            Some(Body::Markdown {
                streaming: true, ..
            }) => tr("shell-writing"),
            _ => tr("shell-working"),
        }
    }
    fn settle_reply(&mut self) {
        if let Some(live) = self.live.as_mut()
            && !live.reply.is_empty()
        {
            let (start, message, reply) =
                (live.start, live.message, std::mem::take(&mut live.reply));
            self.reply(start, message, &reply, false);
            if !self.said.is_empty() {
                self.said.push_str("\n\n");
            }
            self.said.push_str(&reply);
        }
    }
    fn restart_reply(&mut self) {
        self.settle_reply();
        let start = self.rows.len();
        self.next += 1;
        let message = self.next;
        if let Some(live) = self.live.as_mut() {
            live.start = start;
            live.message = message;
        }
    }
    pub(crate) fn apply(&mut self, event: &Value) {
        let text = |key: &str| event[key].as_str().unwrap_or("").to_owned();
        match event["type"].as_str().unwrap_or("") {
            "reasoning.delta" => {
                let thinking = self.live.as_ref().and_then(|live| live.thinking);
                match thinking {
                    Some((index, _)) => {
                        if let Some(Row {
                            body: Body::Thought { text: current, .. },
                            ..
                        }) = self.rows.get_mut(index)
                        {
                            current.push_str(&text("text"));
                        }
                    }
                    None => {
                        self.restart_reply();
                        self.push(
                            "thought",
                            Body::Thought {
                                text: text("text"),
                                millis: 0,
                                live: true,
                            },
                        );
                        let index = self.rows.len() - 1;
                        if let Some(live) = self.live.as_mut() {
                            live.thinking = Some((index, Instant::now()));
                            live.start = self.rows.len();
                        }
                    }
                }
            }
            "reasoning.completed" => {
                if let Some((index, started)) =
                    self.live.as_mut().and_then(|live| live.thinking.take())
                    && let Some(Row {
                        body: Body::Thought { millis, live, .. },
                        ..
                    }) = self.rows.get_mut(index)
                {
                    *millis = event["duration_ms"]
                        .as_u64()
                        .unwrap_or_else(|| started.elapsed().as_millis() as u64);
                    *live = false;
                }
            }
            "message.delta" => {
                let Some(live) = self.live.as_mut() else {
                    return;
                };
                let delta = event["text"].as_str().unwrap_or_default();
                live.streamed_message |= !delta.is_empty();
                let mut reply = std::mem::take(&mut live.reply);
                reply.push_str(delta);
                let (start, message) = (live.start, live.message);
                self.reply(start, message, &reply, true);
                if let Some(live) = self.live.as_mut() {
                    live.reply = reply;
                }
            }
            "message.completed" if event["discarded"] == true => {
                let Some(live) = self.live.as_mut() else {
                    return;
                };
                live.streamed_message = false;
                live.reply.clear();
                let (start, message) = (live.start, live.message);
                self.reply(start, message, "", false);
            }
            "message.completed" => {
                if let Some(live) = self.live.as_mut()
                    && !std::mem::take(&mut live.streamed_message)
                {
                    live.reply = text("content");
                }
                self.restart_reply();
            }
            "tool.started" => {
                self.restart_reply();
                self.add_call(Call::new(
                    text("call_id"),
                    text("tool"),
                    &text("title"),
                    &text("app"),
                    &event["arguments"],
                ));
                self.restart_reply();
            }
            "tool.output.delta" => {
                let call = text("call_id");
                if let Some(Call { output, .. }) = self.tool(&call) {
                    output.push_str(&text("text"));
                }
            }
            "tool.completed" => {
                let call = text("call_id");
                let millis = event["duration_ms"].as_u64().unwrap_or(0);
                let final_output = text("output");
                // A terminal command the user refused is stopped, not failed; its
                // approval card already says so.
                let refused = final_output.starts_with("The user denied this command");
                let state = match event["status"].as_str() {
                    Some("failed") if refused => ToolStatus::Cancelled,
                    Some("failed") => ToolStatus::Failed,
                    Some("cancelled") => ToolStatus::Cancelled,
                    _ => ToolStatus::Done,
                };
                if let Some(Call {
                    status,
                    millis: time,
                    output,
                    ..
                }) = self.tool(&call)
                {
                    *status = state;
                    *time = millis;
                    if !final_output.is_empty() {
                        *output = final_output;
                    }
                }
                self.remeasure_calls(&call);
            }
            "approval.requested" => {
                self.restart_reply();
                self.push(
                    "approval",
                    Body::Approval {
                        request: text("request_id"),
                        binding: text("binding"),
                        tool: text("tool"),
                        title: question(&text("tool"), &text("title"), &event["arguments"]),
                        changes: if event["target"].is_string()
                            && matches!(
                                event["tool"].as_str(),
                                Some("web_fetch" | "file_read" | "files_list")
                            ) {
                            Vec::new()
                        } else {
                            desktop_changes(&text("tool"), &event["arguments"])
                                .unwrap_or_else(|| changes(&event["arguments"]))
                        },
                        decision: Decision::Pending,
                        once_only: event["once_only"] == true,
                        this_request: event["this_request"] == true,
                        reason: text("reason"),
                        target: event["target"].as_str().map_or_else(String::new, |target| {
                            visible(target).replace('\n', "\\u{a}")
                        }),
                        shown: Instant::now(),
                        deadline: event["timeout_ms"].as_u64().map(|millis| {
                            Instant::now() + std::time::Duration::from_millis(millis)
                        }),
                    },
                );
                self.restart_reply();
            }
            "approval.resolved" => {
                let request = text("request_id");
                let allow = event["allow"].as_bool();
                for row in &mut self.rows {
                    if let Body::Approval {
                        request: id,
                        decision,
                        deadline,
                        ..
                    } = &mut row.body
                        && *id == request
                    {
                        // A refusal nobody here sent is the request lapsing.
                        *decision = match (allow, *decision) {
                            (Some(true), _) => Decision::Allowed,
                            (Some(false), Decision::Sending(_)) => Decision::Denied,
                            (None | Some(false), Decision::Pending) if deadline.is_some() => {
                                Decision::TimedOut
                            }
                            _ => Decision::Closed,
                        };
                        row.open = false;
                    }
                }
            }
            "steer.accepted" => {
                self.restart_reply();
                self.push(
                    "user",
                    Body::User {
                        text: text("text"),
                        steering: true,
                        attachments: Vec::new(),
                    },
                );
                self.restart_reply();
            }
            "error" => {
                self.restart_reply();
                self.push(
                    "note",
                    Body::Note {
                        text: text("message"),
                        error: true,
                    },
                );
            }
            "turn.vision_fallback" => {
                self.restart_reply();
                self.push(
                    "notice",
                    Body::Note {
                        text: tr("shell-assistant-vision-fallback").into(),
                        error: false,
                    },
                );
            }
            "turn.local_limit" => {
                self.restart_reply();
                self.push(
                    "note",
                    Body::Note {
                        text: tr(if event["reason"] == "length" {
                            "shell-assistant-local-length"
                        } else {
                            "shell-assistant-local-limit"
                        })
                        .to_owned(),
                        error: false,
                    },
                );
            }
            "turn.completed" if event["status"] != "failed" => {
                let seconds = event["duration_ms"].as_u64().unwrap_or(0) as f32 / 1000.0;
                let tokens = event["usage"]["output_tokens"].as_u64().unwrap_or(0);
                self.finish(Some(if event["status"] == "cancelled" {
                    ReplyStatus::Stopped(seconds)
                } else {
                    ReplyStatus::Completed { seconds, tokens }
                }));
            }
            _ => {}
        }
    }
    fn tool(&mut self, call: &str) -> Option<&mut Call> {
        self.rows
            .iter_mut()
            .rev()
            .find_map(|row| match &mut row.body {
                Body::Tools { calls } => calls.iter_mut().find(|entry| entry.call == call),
                _ => None,
            })
    }
    // A failure adds its message under the collapsed line.
    fn remeasure_calls(&mut self, call: &str) {
        if let Some(index) = self.rows.iter().rposition(|row| {
            matches!(&row.body, Body::Tools { calls } if calls.iter().any(|entry| entry.call == call))
        }) {
            self.remeasure(index);
        }
    }
    fn remeasure(&mut self, index: usize) {
        self.heights[index] = estimate(&self.rows[index]);
        if let Some(model) = self.geometry.get_mut() {
            model.set_height(index, self.heights[index]);
        }
    }
    // Calls join the group directly above them; anything else in between starts
    // a new group, so an approval card always stays in view.
    fn add_call(&mut self, call: Call) {
        if let Some(index) = self.rows.len().checked_sub(1)
            && let Body::Tools { calls } = &mut self.rows[index].body
        {
            calls.push(call);
            self.remeasure(index);
            return;
        }
        self.push("tools", Body::Tools { calls: vec![call] });
    }
    pub(crate) fn finish(&mut self, status: Option<ReplyStatus>) {
        if self.live.is_none() {
            return;
        }
        self.settle_reply();
        for row in &mut self.rows {
            match &mut row.body {
                Body::Thought { live, .. } => *live = false,
                Body::Tools { calls } => {
                    for call in calls {
                        if call.status == ToolStatus::Running {
                            call.status = ToolStatus::Cancelled;
                        }
                    }
                }
                Body::Approval {
                    decision: decision @ (Decision::Pending | Decision::Sending(_)),
                    ..
                } => *decision = Decision::Closed,
                Body::Markdown { streaming, .. } => *streaming = false,
                _ => {}
            }
        }
        self.live = None;
        if status.is_some() {
            let reply = readable(&std::mem::take(&mut self.said));
            self.push("meta", Body::Meta { status, reply });
        }
    }
    pub(crate) fn interrupt(&mut self) {
        let text = tr("shell-assistant-interrupted");
        if self.live.is_some() {
            self.fail(text);
        } else {
            self.push(
                "note",
                Body::Note {
                    text: text.to_owned(),
                    error: true,
                },
            );
        }
    }

    pub(crate) fn discard_live(&mut self) {
        if let Some(index) = self
            .rows
            .iter()
            .rposition(|row| matches!(row.body, Body::User { .. }))
        {
            self.rows.truncate(index);
            self.heights.truncate(index);
            self.geometry.take();
        }
        self.live = None;
    }

    // The turn's connection ended without a final event.
    pub(crate) fn fail(&mut self, error: &str) {
        if self.live.is_some() {
            self.restart_reply();
            if !matches!(
                self.rows.last(),
                Some(Row {
                    body: Body::Note { error: true, .. },
                    ..
                })
            ) {
                self.push(
                    "note",
                    Body::Note {
                        text: error.to_owned(),
                        error: true,
                    },
                );
            }
            self.finish(None);
        }
    }
    pub(crate) fn toggle(&mut self, key: &str) {
        if let Some(index) = self.rows.iter().position(|row| row.key == key) {
            self.rows[index].open = !self.rows[index].open;
            self.remeasure(index);
        }
    }
    pub(crate) fn toggle_call(&mut self, key: &str, call: usize) {
        if let Some(index) = self.rows.iter().position(|row| row.key == key)
            && let Body::Tools { calls } = &mut self.rows[index].body
            && let Some(entry) = calls.get_mut(call)
        {
            entry.open = !entry.open;
            self.remeasure(index);
        }
    }
    pub(crate) fn decide(&mut self, key: &str, allow: bool) -> Option<(String, String)> {
        let row = self.rows.iter_mut().find(|row| row.key == key)?;
        if let Body::Approval {
            request,
            binding,
            decision: decision @ Decision::Pending,
            ..
        } = &mut row.body
        {
            *decision = Decision::Sending(allow);
            Some((request.clone(), binding.clone()))
        } else {
            None
        }
    }
    pub(crate) fn undecided(&mut self, key: &str) {
        if let Some(Row {
            body: Body::Approval { decision, .. },
            ..
        }) = self.rows.iter_mut().find(|row| row.key == key)
        {
            *decision = Decision::Pending;
        }
    }
    pub(crate) fn last_user(&self) -> Option<(&str, &[String])> {
        self.rows.iter().rev().find_map(|row| match &row.body {
            Body::User {
                text, attachments, ..
            } => Some((text.as_str(), attachments.as_slice())),
            _ => None,
        })
    }

    pub(crate) fn replace_last(&mut self, prompt: &str) {
        self.replace_user(prompt, true);
    }

    pub(crate) fn retry_interrupted(&mut self, prompt: &str) {
        self.replace_user(prompt, false);
    }

    fn replace_user(&mut self, prompt: &str, include_steers: bool) {
        if let Some(index) = self.rows.iter().rposition(
            |row| matches!(&row.body, Body::User { steering, .. } if include_steers || !steering),
        ) {
            let Body::User { attachments, .. } = &self.rows[index].body else {
                return;
            };
            let files = attachments.clone();
            self.rows.truncate(index);
            self.heights.truncate(index);
            self.geometry.take();
            self.begin(prompt, files);
        }
    }

    pub(crate) fn last_prompt(&self) -> Option<String> {
        self.rows.iter().rev().find_map(|row| match &row.body {
            Body::User {
                text,
                steering: false,
                ..
            } => Some(text.clone()),
            _ => None,
        })
    }
}

/// The request as a question.
fn question(tool: &str, title: &str, arguments: &Value) -> String {
    use enzimos_shell::assistant_tools as tools;
    let action = match (tool, tools::app(tool, "")) {
        ("file_rename", _) => match subject(arguments) {
            Some((name, _)) => tr!("shell-assistant-rename-named", "name" => visible(&name)),
            None => tools::title(tool),
        },
        ("bash", _) => tools::summary(tool, title, &Value::Null),
        (_, Some(app)) => tr!(
            "shell-assistant-action-in-app",
            "action" => tools::action(tool, title, "", arguments),
            "app" => app
        ),
        _ => tools::summary(tool, title, arguments),
    };
    // The catalogue isolates its arguments; those marks are not the request's own.
    let action = visible(&action.replace(['\u{2068}', '\u{2069}'], ""));
    let action = action.trim_end_matches(['.', '…']);
    if action.ends_with('?') {
        action.to_owned()
    } else {
        tr!("shell-assistant-approval-question", "action" => action.to_owned())
    }
}

fn compact(tokens: u64) -> String {
    if tokens >= 1000 {
        format!("{:.1}k", tokens as f32 / 1000.0)
    } else {
        tokens.to_string()
    }
}

pub(super) fn pretty(arguments: &Value) -> String {
    match arguments {
        Value::Null => String::new(),
        Value::Object(map) if map.len() == 1 && map.values().all(Value::is_string) => map
            .values()
            .next()
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        _ => serde_json::to_string_pretty(arguments).unwrap_or_default(),
    }
}

impl ItemProvider<Row> for Transcript {
    fn len(&self) -> u64 {
        self.rows.len() as u64
    }
    fn item(&self, index: u64) -> Option<Row> {
        self.rows.get(usize::try_from(index).ok()?).cloned()
    }
}

impl KeyedProvider<Row> for Transcript {
    fn key(&self, index: u64) -> Option<SequenceKey> {
        self.rows
            .get(usize::try_from(index).ok()?)
            .map(|row| SequenceKey::new(row.key.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cards_wait_for_their_end_and_fall_back_to_text() {
        let answer =
            "Done.\n\n```card\ntitle: Lunch\nTime: 12:30\nopen: Calendar 2026-12-30 5\n```\nBye";
        let pieces = segments(answer);
        assert!(matches!(
            pieces.as_slice(),
            [Segment::Text(_), Segment::Card(_), Segment::Text(_)]
        ));
        assert_eq!(settled("Done.\n```card\ntitle: Lu"), "Done.\n");
        assert_eq!(settled(answer), answer);
        assert_eq!(readable(answer), "Done.\n\nLunch\nTime: 12:30\nBye");

        let broken = segments("```card\njust words\n```");
        assert_eq!(broken, [Segment::Text("just words".into())]);
        for address in [
            "https://bank.com@evil.example",
            "https://a b.com",
            "javascript:x",
            "https://evil.example:0000443",
        ] {
            let card = Card::parse(&format!("title: Bank\nopen: {address}"));
            assert_eq!(card, Card::parse("title: Bank"), "{address}");
        }
        let long = "https://accounts.bank.com.a-very-long-name-here.evil.example/x";
        assert!(
            card::Open::Link(long.into())
                .label()
                .ends_with("evil.example…")
        );

        let files: String = (0..25).map(|n| format!("- File {n}\n")).collect();
        let shown = Card::parse(&format!("title: Files\n{files}"))
            .unwrap()
            .text();
        assert!(shown.contains("File 19\n") && !shown.contains("File 20"));
    }

    fn started(transcript: &mut Transcript, call: &str, tool: &str) {
        transcript.apply(
            &json!({"type": "tool.started", "call_id": call, "tool": tool, "arguments": {}}),
        );
    }

    fn completed(transcript: &mut Transcript, call: &str, status: &str) {
        transcript.apply(&json!({"type": "tool.completed", "call_id": call, "status": status, "output": if status == "failed" { "No such message" } else { "ok" }}));
    }

    fn groups(transcript: &Transcript) -> Vec<usize> {
        transcript
            .rows
            .iter()
            .filter_map(|row| match &row.body {
                Body::Tools { calls } => Some(calls.len()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_preview_reads_what_the_open_chat_ends_with() {
        let items = [
            json!({"kind": "user", "text": "An earlier question"}),
            json!({"kind": "assistant", "text": "An earlier answer"}),
            json!({"kind": "user", "text": "What is on the wall?"}),
            json!({"kind": "assistant", "text": "I will look."}),
            json!({"kind": "tool", "tool": "file_read", "text": "Not an answer"}),
            json!({"kind": "assistant", "text": "# Two things\n![Wall](/missing.png)\nA map.\n```card\ntitle: Map\nCity: Paris\n```"}),
        ];
        let mut opened = Transcript::default();
        opened.load(&items, Sizes::new());
        let (question, answer) = last_exchange(&items);
        assert_eq!(question, "What is on the wall?");
        assert!(answer.starts_with("I will look.") && answer.ends_with("City: Paris"));
        assert_eq!((question, answer), opened.ending());
    }

    #[test]
    fn pictures_fill_their_reserved_room_from_the_view_outwards() {
        let answer = |path: &str| json!({"kind": "assistant", "text": format!("![]({path})")});
        let items = [answer("/a.png"), answer("/b.png"), answer("/c.png")];
        let sizes = || ["/a.png", "/b.png", "/c.png"].map(|path| (path.to_owned(), (368, 400)));
        let read = |size| Picture {
            size: Some(size),
            pixels: Pixels::Missing,
        };
        let mut chat = Transcript::default();
        chat.load(&items, sizes().into());
        let tall = chat.geometry().total_height();
        let (first, path) = chat.next_picture(tall - 300.0, tall).unwrap();
        assert_eq!(path, "/c.png");
        assert_eq!(chat.pictured(first, &path, read((9, 9)), 700.0), 700.0);
        assert_eq!(chat.geometry().total_height(), tall);
        let next = chat.next_picture(tall - 300.0, tall).unwrap();
        assert_eq!(next, (first, "/b.png".to_owned()));

        chat.load(&items, sizes().into());
        chat.pictured(first, "/c.png", read((368, 400)), 0.0);
        let (second, path) = chat.next_picture(tall - 300.0, tall).unwrap();
        assert_ne!(first, second);
        assert_eq!(path, "/c.png", "a late result fills in the next chat");
    }

    #[test]
    fn an_approval_is_never_folded_into_a_group() {
        let mut transcript = Transcript::default();
        transcript.begin("Tidy my notes", vec![]);
        started(&mut transcript, "a", "file_read");
        completed(&mut transcript, "a", "completed");
        started(&mut transcript, "b", "file_write");
        transcript.apply(&json!({"type": "approval.requested", "request_id": "r", "binding": "s:r", "tool": "file_write", "arguments": {"path": "notes.md"}}));
        started(&mut transcript, "c", "file_read");

        assert_eq!(groups(&transcript), [2, 1]);
        assert!(matches!(
            transcript.rows[transcript.rows.len() - 2].body,
            Body::Approval {
                decision: Decision::Pending,
                ..
            }
        ));
        // The approval's own call completes inside the group above the card.
        completed(&mut transcript, "b", "completed");
        let Body::Tools { calls } = &transcript.rows[1].body else {
            panic!("expected the first group")
        };
        assert_eq!(calls[1].status, ToolStatus::Done);
    }

    #[test]
    fn an_approval_lists_every_change_it_asks_for() {
        let rows = changes(&json!({"folder": "Pictures", "files": [
            {"from": "a.jpg", "to": "b\u{202e}.jpg"},
            {"from": "c.jpg", "to": "d.jpg", "overwrite": true},
        ]}));
        let moved = |from: &str, to: &str| Change::Moved {
            from: from.into(),
            to: to.into(),
        };
        let field = |name: &str, value: &str| Change::Field {
            name: name.into(),
            value: value.into(),
        };
        assert_eq!(rows.len(), 4);
        for row in [
            field("folder", "Pictures"),
            moved("a.jpg", "b\\u{202e}.jpg"),
            moved("c.jpg", "d.jpg"),
            field("overwrite", "true"),
        ] {
            assert!(rows.contains(&row), "{row:?} is missing");
        }
        for (tool, arguments, rows) in [
            (
                "desktop_setting",
                json!({"setting": "volume", "value": "40"}),
                Some(vec![field("Setting", "Volume"), field("After", "40%")]),
            ),
            (
                "start_timer",
                json!({"seconds": 5400}),
                Some(vec![field("Timer", "1 h 30 min")]),
            ),
            ("start_timer", json!({"seconds": 5, "note": "x"}), None),
        ] {
            assert_eq!(desktop_changes(tool, &arguments), rows, "{tool}");
        }
    }

    #[test]
    fn a_discarded_reply_leaves_the_chat() {
        let mut transcript = Transcript::default();
        transcript.begin("Find my notes", vec![]);
        let rows = transcript.rows.len();
        transcript.apply(&json!({"type": "message.delta", "text": "I will look."}));
        assert!(transcript.rows.len() > rows);
        transcript.apply(
            &json!({"type": "message.completed", "content": "I will look.", "discarded": true}),
        );
        assert_eq!(transcript.rows.len(), rows);
        transcript.apply(&json!({"type": "message.completed", "content": "Try again."}));
        assert!(matches!(
            transcript.rows.last().map(|row| &row.body),
            Some(Body::Markdown { text, .. }) if text.as_ref() == "Try again."
        ));
    }

    #[test]
    fn failed_completion_keeps_partial_reply_and_recovery_message() {
        let mut transcript = Transcript::default();
        transcript.begin("Explain enums", vec![]);
        transcript.apply(&json!({"type": "message.delta", "text": "An enum can represent"}));
        transcript.apply(&json!({"type": "turn.completed", "status": "failed"}));
        transcript.fail("The AI gateway is offline");

        assert!(transcript.rows.iter().any(|row| matches!(
            &row.body,
            Body::Markdown { text, streaming: false, .. } if text.as_ref() == "An enum can represent"
        )));
        assert!(matches!(
            transcript.rows.last().map(|row| &row.body),
            Some(Body::Note { text, error: true }) if text == "The AI gateway is offline"
        ));
        assert_eq!(transcript.last_prompt().as_deref(), Some("Explain enums"));
    }
}
