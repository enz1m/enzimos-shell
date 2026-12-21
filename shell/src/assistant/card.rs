//! Cards an answer can show: a fenced `card` block with a few plain fields.
//!
//! The model fills in text only. The Shell names and draws the buttons, so a
//! card cannot label one as something it is not, and a button only ever opens
//! an app or a web address. A block that doesn't parse stays text.

use enzimos_shell::tr;
use enzui_theme::{Palette, text_scale::ui_px};
use enzui_widgets::{
    button::{ButtonKind, ButtonSize, enz_button},
    icon::enz_icon,
    text::enz_text,
};
use iced::{
    Alignment, Element, Length,
    font::Weight,
    widget::{column, container, row, space},
};

const BYTES: usize = 6000;
const FIELD: usize = 240;
const ROWS: usize = 12;
const ITEMS: usize = 20;
const COLUMNS: usize = 4;
const BUTTONS: usize = 2;
const ADDRESS: usize = 34;

/// The apps a card can open, by the name the model uses.
const APPS: [&str; 10] = [
    "Calendar", "Clock", "Files", "Mail", "Maps", "Music", "Photos", "Reader", "Text", "Weather",
];

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Card {
    icon: Option<&'static str>,
    title: String,
    subtitle: String,
    rows: Vec<(String, String)>,
    items: Vec<Item>,
    /// The first row holds the column names.
    table: Vec<Vec<String>>,
    /// How many rows and items didn't fit.
    more: usize,
    opens: Vec<Open>,
}

#[derive(Clone, Debug, PartialEq)]
struct Item {
    icon: Option<&'static str>,
    text: String,
    detail: String,
}

/// What a card's button opens.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Open {
    App(&'static str),
    /// An event in Calendar, or the whole day without one.
    Day {
        date: String,
        event: u64,
    },
    Link(String),
}

impl Open {
    fn parse(text: &str) -> Option<Self> {
        if text.starts_with("https://") {
            return web_address(text).then(|| Self::Link(text.to_owned()));
        }
        let mut words = text.split_whitespace();
        let name = words.next()?;
        let app = APPS.iter().find(|app| app.eq_ignore_ascii_case(name))?;
        match (words.next(), words.next(), words.next()) {
            (Some(date), event, None) if *app == "Calendar" => {
                chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
                Some(Self::Day {
                    date: date.to_owned(),
                    event: event.map_or(Some(0), |id| id.trim_start_matches('#').parse().ok())?,
                })
            }
            _ => Some(Self::App(app)),
        }
    }

    /// Opens an app through the interfaces the desktop's search uses, which only
    /// show something. Links go through the panel's own link handling.
    pub(crate) async fn launch(self, token: Option<&str>) -> Result<(), String> {
        use enzimos_shell::search::{compositor::activate_application_on, providers};
        let bus = providers::session().await.ok_or_else(String::new)?;
        match self {
            Self::App(name) => {
                activate_application_on(&bus, &format!("dev.enzim.{name}"), token).await
            }
            Self::Day { date, event } => {
                let calendar = tokio::task::spawn_blocking(providers::installed)
                    .await
                    .map_err(|error| error.to_string())?
                    .into_iter()
                    .find(|app| app.desktop_id == "dev.enzim.Calendar.desktop")
                    .ok_or_else(String::new)?;
                let result = format!("{event}@{date}");
                providers::activate_with_token(&bus, &calendar, &result, "", None, token).await
            }
            Self::Link(_) => Err(String::new()),
        }
    }

    pub(super) fn label(&self) -> String {
        match self {
            Self::App(name) => tr!("shell-open-3", "arg0" => *name),
            Self::Day { .. } => tr!("shell-open-3", "arg0" => "Calendar"),
            Self::Link(url) => {
                let shown = url.trim_start_matches("https://").trim_end_matches('/');
                let host = shown.split(['/', '?', '#']).next().unwrap_or_default();
                // The end of a host says whose it is, so a long one loses its start.
                if host.len() > ADDRESS {
                    let end: String = host.chars().skip(host.len() - ADDRESS).collect();
                    let rest = if shown.len() > host.len() { "…" } else { "" };
                    format!("…{end}{rest}")
                } else if shown.len() > ADDRESS {
                    shown.chars().take(ADDRESS).chain(['…']).collect()
                } else {
                    shown.to_owned()
                }
            }
        }
    }
}

// Plain ASCII without a user name, so the shown host is the one that opens.
fn web_address(url: &str) -> bool {
    let rest = url.strip_prefix("https://").unwrap_or_default();
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let (host, port) = host.split_once(':').unwrap_or((host, "443"));
    url.len() <= 2048
        && url.bytes().all(|b| b.is_ascii_graphic() && b != b'\\')
        && host.contains('.')
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        && port.bytes().all(|b| b.is_ascii_digit())
        && !port.starts_with('0')
        && port.parse::<u16>().is_ok()
}

fn icon(name: &str) -> Option<&'static str> {
    // These belong to the desktop's own questions.
    const RESERVED: [&str; 7] = [
        "shield",
        "lock",
        "key",
        "alert",
        "octagon",
        "fingerprint",
        "ban",
    ];
    let name = enzui_icons::canonical_icon_name(name.trim())?;
    (!name.split('-').any(|part| RESERVED.contains(&part))).then_some(name)
}

fn clean(text: &str) -> String {
    let text: String = text
        .trim()
        .replace("**", "")
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
        })
        .take(FIELD + 1)
        .collect();
    if text.chars().count() > FIELD {
        text.chars().take(FIELD - 1).chain(['…']).collect()
    } else {
        text
    }
}

/// Whether a line opens a card.
pub(super) fn opens(line: &str) -> bool {
    line.trim()
        .strip_prefix("```")
        .is_some_and(|kind| kind.trim() == "card")
}

/// Reads the rest of a card up to its closing fence, or gives back its text.
pub(super) fn read<'a>(lines: &mut impl Iterator<Item = &'a str>) -> Result<Card, String> {
    let inner: Vec<_> = lines.take_while(|line| line.trim() != "```").collect();
    let inner = inner.join("\n");
    Card::parse(&inner).ok_or(inner)
}

impl Card {
    pub(crate) fn parse(source: &str) -> Option<Self> {
        let mut card = Self::default();
        let mut read = 0;
        for line in source.lines().map(str::trim).filter(|l| !l.is_empty()) {
            read += line.len();
            let button = line
                .split_once(':')
                .is_some_and(|(name, _)| name.trim().eq_ignore_ascii_case("open"));
            if read > BYTES && !button {
                card.more += 1;
                continue;
            }
            if let Some(cells) = line.strip_prefix('|') {
                let cells: Vec<_> = cells
                    .strip_suffix('|')
                    .unwrap_or(cells)
                    .split('|')
                    .take(COLUMNS)
                    .map(clean)
                    .collect();
                let rule = cells
                    .iter()
                    .all(|cell| !cell.is_empty() && cell.chars().all(|c| matches!(c, '-' | ':')));
                if !rule {
                    card.table.push(cells);
                }
            } else if let Some(item) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
                let parts: Vec<_> = item.split(" | ").collect();
                let (icon, parts) = match parts.as_slice() {
                    [name, rest @ ..] if !rest.is_empty() && icon(name).is_some() => {
                        (icon(name), rest)
                    }
                    all => (None, all),
                };
                card.items.push(Item {
                    icon,
                    text: clean(parts.first()?),
                    detail: clean(&parts[1..].join(" · ")),
                });
            } else {
                let (name, value) = line.split_once(':')?;
                match name.trim().to_ascii_lowercase().as_str() {
                    "icon" => card.icon = icon(value),
                    "title" => card.title = clean(value),
                    "subtitle" => card.subtitle = clean(value),
                    "open" => card.opens.extend(Open::parse(value.trim())),
                    _ if value.trim().is_empty() => {}
                    _ => card.rows.push((clean(name), clean(value))),
                }
            }
        }
        card.opens.truncate(BUTTONS);
        card.more += card.rows.len().saturating_sub(ROWS)
            + card.items.len().saturating_sub(ITEMS)
            + card.table.len().saturating_sub(ITEMS);
        card.rows.truncate(ROWS);
        card.items.truncate(ITEMS);
        card.table.truncate(ITEMS);
        (!card.title.is_empty()).then_some(card)
    }

    /// The card as text, for copying and previews.
    pub(super) fn text(&self) -> String {
        let mut lines = vec![self.title.clone()];
        lines.extend((!self.subtitle.is_empty()).then(|| self.subtitle.clone()));
        lines.extend(
            self.rows
                .iter()
                .map(|(name, value)| format!("{name}: {value}")),
        );
        lines.extend(self.items.iter().map(|item| {
            if item.detail.is_empty() {
                format!("- {}", item.text)
            } else {
                format!("- {} · {}", item.text, item.detail)
            }
        }));
        lines.extend(self.table.iter().map(|cells| cells.join(" · ")));
        lines.extend(self.rest());
        lines.extend(self.opens.iter().filter_map(|open| match open {
            Open::Link(url) => Some(url.clone()),
            _ => None,
        }));
        lines.join("\n")
    }

    /// Says how much of a long card is left out.
    fn rest(&self) -> Option<String> {
        (self.more > 0).then(|| tr!("shell-assistant-changes-more", "count" => self.more))
    }

    pub(super) fn estimate(&self) -> f32 {
        let lines = self.rows.len() + self.table.len() + usize::from(self.more > 0);
        30.0 + if self.subtitle.is_empty() { 22.0 } else { 40.0 }
            + 25.0 * lines as f32
            + 30.0 * self.items.len() as f32
            + if self.opens.is_empty() { 0.0 } else { 40.0 }
    }
}

pub(crate) fn view<'a, M: Clone + 'static>(
    card: &Card,
    key: &str,
    palette: &Palette,
    open: impl Fn(Open) -> M,
) -> Element<'a, M> {
    let muted = palette.text_muted;
    let line = mix(palette.surface, palette.text, 0.12);
    let words = |text: &str, size: f32| {
        enz_text(text.to_owned())
            .size_px(ui_px(size))
            .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
    };
    let mut heading = column![
        words(&card.title, 14.0)
            .weight(Weight::Semibold)
            .width(Length::Fill)
            .into_element()
    ]
    .spacing(2);
    if !card.subtitle.is_empty() {
        heading = heading.push(
            words(&card.subtitle, 12.5)
                .color(muted)
                .width(Length::Fill)
                .into_element(),
        );
    }
    let accent = palette.accent;
    let tile = mix(palette.surface, accent, 0.18);
    let symbol = card.icon.map(|name| -> Element<'a, M> {
        container(enz_icon(name).size(ui_px(18.0)).tint(accent).into_element())
            .center(ui_px(34.0))
            .style(move |_| container::Style {
                background: Some(tile.into()),
                border: iced::Border::default().rounded(9.0),
                ..Default::default()
            })
            .into()
    });
    let mut body = column![
        row![]
            .push(symbol)
            .push(heading)
            .spacing(10)
            .align_y(Alignment::Center)
    ]
    .spacing(10);
    if !card.rows.is_empty() {
        let mut rows = column![].spacing(6);
        for (name, value) in &card.rows {
            rows = rows.push(
                row![
                    words(name, 12.5)
                        .color(muted)
                        .width(Length::FillPortion(2))
                        .into_element(),
                    words(value, 13.0)
                        .width(Length::FillPortion(5))
                        .into_element(),
                ]
                .spacing(10),
            );
        }
        body = body.push(rows);
    }
    if !card.items.is_empty() {
        let icons = card.items.iter().any(|item| item.icon.is_some());
        let mut items = column![].spacing(8);
        for item in &card.items {
            let mark: Option<Element<'a, M>> = icons.then(|| match item.icon {
                Some(name) => enz_icon(name).size(ui_px(15.0)).tint(muted).into_element(),
                None => space().width(ui_px(15.0)).into(),
            });
            let detail = (!item.detail.is_empty()).then(|| {
                container(words(&item.detail, 12.5).color(muted).into_element())
                    .width(Length::Shrink.max(ui_px(150.0)))
            });
            items = items.push(
                row![]
                    .push(mark)
                    .push(words(&item.text, 13.0).width(Length::Fill).into_element())
                    .push(detail)
                    .spacing(9)
                    .align_y(Alignment::Center),
            );
        }
        body = body.push(items);
    }
    if let Some(columns) = card.table.iter().map(Vec::len).max() {
        let mut table = column![].spacing(6);
        for (index, cells) in card.table.iter().enumerate() {
            let head = index == 0;
            let mut cells_row = row![].spacing(10);
            for column in 0..columns {
                let cell = words(
                    cells.get(column).map_or("", String::as_str),
                    if head { 12.0 } else { 13.0 },
                )
                .color(if head { muted } else { palette.text })
                .width(Length::FillPortion(if column == 0 { 3 } else { 2 }));
                cells_row = cells_row.push(cell.into_element());
            }
            table = table.push(cells_row);
            if head {
                table = table.push(container(space().width(Length::Fill).height(1)).style(
                    move |_| container::Style {
                        background: Some(line.into()),
                        ..Default::default()
                    },
                ));
            }
        }
        body = body.push(table);
    }
    if let Some(rest) = card.rest() {
        body = body.push(words(&rest, 12.5).color(muted).into_element());
    }
    if !card.opens.is_empty() {
        let mut buttons = row![].spacing(8);
        for (index, target) in card.opens.iter().enumerate() {
            let mut button = enz_button(target.label(), open(target.clone()))
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .id(format!("{key}-open-{index}").into());
            if let Open::Link(url) = target {
                button = button.icon("external-link").tooltip(url.clone());
            }
            buttons = buttons.push(button.into_element());
        }
        body = body.push(buttons.wrap().vertical_spacing(8));
    }
    let fill = mix(palette.surface, palette.text, 0.05);
    let card = container(body)
        .padding([12, 14])
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(fill.into()),
            border: iced::Border::default().rounded(12.0),
            ..Default::default()
        });
    container(card)
        .padding(iced::Padding {
            top: 2.0,
            bottom: 10.0,
            ..iced::Padding::ZERO
        })
        .width(Length::Fill)
        .into()
}

fn mix(a: iced::Color, b: iced::Color, t: f32) -> iced::Color {
    iced::Color::from_rgba(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    )
}
