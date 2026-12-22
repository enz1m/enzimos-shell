//! A short tour after Welcome: only what the desktop doesn't show by itself.

use super::*;
use enzimos_shell::settings::{AssistantCorner, AssistantEntry};
use iced::widget::{Space, column, container, row};
use std::fmt::Write as _;

/// The number of tour cards.
pub(super) const CARDS: usize = 3;

const W: f32 = 560.0;
const H: f32 = 210.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tour {
    Next,
    Close,
}

/// Fills a message's placeables with keycap markers, in order of `chords`.
fn with_keys(
    labels: &shortcut_map::KeyLabels,
    key: &str,
    chords: &[(&'static str, &str)],
) -> Vec<Result<String, Vec<String>>> {
    let mut arguments = enzui_core::localization::Arguments::new();
    for (index, (name, _)) in chords.iter().enumerate() {
        arguments.set(*name, format!("\u{1}{index}\u{1}"));
    }
    let text = enzimos_shell::i18n::message(key, &arguments).replace(['\u{2068}', '\u{2069}'], "");
    let mut parts = Vec::new();
    let mut pieces = text.split('\u{1}');
    if let Some(first) = pieces.next() {
        parts.push(Ok(first.to_owned()));
    }
    while let (Some(index), Some(after)) = (pieces.next(), pieces.next()) {
        let chord = index
            .parse::<usize>()
            .ok()
            .and_then(|index| chords.get(index))
            .map_or("", |(_, chord)| chord);
        parts.push(Err(labels.caps(chord)));
        parts.push(Ok(after.to_owned()));
    }
    parts
}

struct Svg<'a> {
    palette: &'a enzui_theme::Palette,
    body: String,
}

/// SVG paint for a colour: its RGB, with the alpha as a separate opacity.
fn paint(color: iced::Color, attribute: &str) -> String {
    format!(
        r#"{attribute}="{}" {attribute}-opacity="{:.3}""#,
        css(iced::Color { a: 1.0, ..color }),
        color.a
    )
}

/// One loop of every tour animation. Each loop starts on its end state, so
/// reduced motion, which shows the first frame, shows the result.
const LOOP: &str = "7s";

fn timing(times: impl Iterator<Item = f32>) -> (String, String) {
    let times: Vec<String> = times.map(|time| format!("{time}")).collect();
    let splines = vec!["0.4 0 0.2 1"; times.len().saturating_sub(1)].join(";");
    (times.join(";"), splines)
}

/// Animates `attribute` through `frames` of (time in the loop, value).
fn animate(attribute: &str, frames: &[(f32, f32)]) -> String {
    let (times, splines) = timing(frames.iter().map(|frame| frame.0));
    let values: Vec<String> = frames.iter().map(|(_, value)| format!("{value}")).collect();
    format!(
        r#"<animate attributeName="{attribute}" dur="{LOOP}" repeatCount="indefinite" calcMode="spline" keyTimes="{times}" keySplines="{splines}" values="{}"/>"#,
        values.join(";")
    )
}

/// Moves a group through `frames` of (time in the loop, offset).
fn travel(frames: &[(f32, (f32, f32))]) -> String {
    let (times, splines) = timing(frames.iter().map(|frame| frame.0));
    let values: Vec<String> = frames
        .iter()
        .map(|(_, (x, y))| format!("{x} {y}"))
        .collect();
    format!(
        r#"<animateTransform attributeName="transform" type="translate" dur="{LOOP}" repeatCount="indefinite" calcMode="spline" keyTimes="{times}" keySplines="{splines}" values="{}"/>"#,
        values.join(";")
    )
}

impl Svg<'_> {
    #[expect(
        clippy::too_many_arguments,
        reason = "a rectangle is its box, radius and paint"
    )]
    fn rect(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        fill: iced::Color,
        stroke: Option<iced::Color>,
    ) {
        let stroke = stroke.map_or(String::new(), |stroke| {
            format!(r#" {} stroke-width="1.5""#, paint(stroke, "stroke"))
        });
        let _ = write!(
            self.body,
            r#"<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="{r}" {}{stroke}/>"#,
            paint(fill, "fill")
        );
    }

    fn line(&mut self, x: f32, y: f32, w: f32, fill: iced::Color) {
        self.rect(x, y, w, 5.0, 2.5, fill, None);
    }

    /// Opens a group that starts at `opacity` and `offset`, animated by `motion`.
    fn group(&mut self, opacity: f32, offset: (f32, f32), motion: &str) {
        let _ = write!(
            self.body,
            r#"<g opacity="{opacity}" transform="translate({} {})">{motion}"#,
            offset.0, offset.1
        );
    }

    fn end(&mut self) {
        self.body.push_str("</g>");
    }

    /// A screen with a soft wallpaper and, optionally, a bar.
    fn screen(&mut self, x: f32, y: f32, w: f32, h: f32, bar: bool) {
        let p = self.palette;
        self.rect(x, y, w, h, 10.0, p.surface_alt, Some(p.border));
        self.wallpaper(x + 6.0, y + 6.0, w - 12.0, h - 12.0);
        if bar {
            self.rect(x + 10.0, y + 10.0, w - 20.0, 12.0, 6.0, p.surface, None);
        }
    }

    fn wallpaper(&mut self, x: f32, y: f32, w: f32, h: f32) {
        let id = format!("w{}", self.body.len());
        let _ = write!(
            self.body,
            r#"<defs><linearGradient id="{id}" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="{a}" stop-opacity="0.42"/><stop offset="1" stop-color="{a}" stop-opacity="0.12"/></linearGradient></defs><rect x="{x}" y="{y}" width="{w}" height="{h}" rx="6" fill="url(#{id})"/>"#,
            a = css(iced::Color {
                a: 1.0,
                ..self.palette.accent
            }),
        );
    }

    fn window(&mut self, x: f32, y: f32, w: f32, h: f32) {
        let p = self.palette;
        self.rect(x, y, w, h, 6.0, p.surface, Some(p.border));
        self.line(x + 10.0, y + 10.0, w * 0.4, p.text_muted.scale_alpha(0.6));
        self.line(x + 10.0, y + 22.0, w * 0.7, p.text_muted.scale_alpha(0.35));
        self.line(x + 10.0, y + 32.0, w * 0.55, p.text_muted.scale_alpha(0.35));
    }

    /// A pointer whose tip is at the group's origin.
    fn pointer(&mut self) {
        let p = self.palette;
        let _ = write!(
            self.body,
            r#"<path d="M0 0 l0 18 l5 -5 l4 9 l3 -1.5 l-4 -9 l7 0 z" {} {} stroke-width="1.2" stroke-linejoin="round"/>"#,
            paint(p.text, "fill"),
            paint(p.surface, "stroke"),
        );
    }

    fn finish(self) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {H}" width="{W}" height="{H}">{}</svg>"#,
            self.body
        )
    }
}

/// The pointer moves into the Assistant's corner, its button appears and is
/// clicked, and the panel opens.
fn assistant_picture(palette: &enzui_theme::Palette, corner: AssistantCorner, bar: bool) -> String {
    let mut svg = Svg {
        palette,
        body: String::new(),
    };
    let (x, y, w, h) = (110.0, 8.0, 340.0, 194.0);
    svg.screen(x, y, w, h, true);
    svg.window(x + 34.0, y + 44.0, 170.0, 104.0);
    let accent = css(iced::Color {
        a: 1.0,
        ..palette.accent
    });
    let (cx, cy) = if bar {
        (x + w - 30.0, y + 16.0)
    } else {
        match corner {
            AssistantCorner::BottomRight => (x + w - 28.0, y + h - 28.0),
            AssistantCorner::BottomLeft => (x + 28.0, y + h - 28.0),
            AssistantCorner::TopRight => (x + w - 28.0, y + 40.0),
            AssistantCorner::TopLeft => (x + 28.0, y + 40.0),
        }
    };
    let below = cy > y + h / 2.0;
    let shown = [
        (0.0, 1.0),
        (0.15, 1.0),
        (0.2, 0.0),
        (0.52, 0.0),
        (0.58, 1.0),
        (1.0, 1.0),
    ];
    let r = if bar { 9.0 } else { 15.0 };
    // The corner glow and the button appear when the pointer arrives.
    svg.group(1.0, (0.0, 0.0), &animate("opacity", &shown));
    let _ = write!(
        svg.body,
        r#"<defs><radialGradient id="g"><stop offset="0" stop-color="{accent}" stop-opacity="0.55"/><stop offset="1" stop-color="{accent}" stop-opacity="0"/></radialGradient></defs><circle cx="{cx}" cy="{cy}" r="46" fill="url(#g)"/><circle cx="{cx}" cy="{cy}" r="{r}" fill="{accent}">{}</circle>"#,
        animate(
            "r",
            &[(0.0, r), (0.6, r), (0.63, r * 0.8), (0.66, r), (1.0, r)]
        ),
    );
    let a = r * 0.62;
    let _ = write!(
        svg.body,
        r#"<path d="M{cx} {t} Q{cx} {cy} {rr} {cy} Q{cx} {cy} {cx} {b} Q{cx} {cy} {l} {cy} Q{cx} {cy} {cx} {t} Z" fill="white"/>"#,
        t = cy - a,
        b = cy + a,
        l = cx - a,
        rr = cx + a,
    );
    svg.end();
    // The panel slides open from the corner after the click.
    let panel_x = if cx > x + w / 2.0 {
        cx - 150.0
    } else {
        cx + 6.0
    };
    let panel_y = if below { cy - 104.0 } else { cy + 18.0 };
    let slide = if below { 14.0 } else { -14.0 };
    let opened = [
        (0.0, 1.0),
        (0.15, 1.0),
        (0.2, 0.0),
        (0.66, 0.0),
        (0.8, 1.0),
        (1.0, 1.0),
    ];
    let motion = animate("opacity", &opened)
        + &travel(&[
            (0.0, (0.0, 0.0)),
            (0.15, (0.0, 0.0)),
            (0.2, (0.0, slide)),
            (0.66, (0.0, slide)),
            (0.8, (0.0, 0.0)),
            (1.0, (0.0, 0.0)),
        ]);
    svg.group(1.0, (0.0, 0.0), &motion);
    svg.rect(
        panel_x,
        panel_y,
        144.0,
        78.0,
        10.0,
        palette.surface,
        Some(palette.border),
    );
    svg.rect(
        panel_x + 10.0,
        panel_y + 10.0,
        84.0,
        16.0,
        8.0,
        palette.accent.scale_alpha(0.25),
        None,
    );
    svg.rect(
        panel_x + 50.0,
        panel_y + 32.0,
        84.0,
        16.0,
        8.0,
        palette.surface_alt,
        None,
    );
    svg.rect(
        panel_x + 10.0,
        panel_y + 56.0,
        124.0,
        12.0,
        6.0,
        palette.surface_alt,
        Some(palette.border),
    );
    svg.end();
    let end = (cx + r * 0.4, cy + r * 0.3);
    let start = (x + w * 0.45, y + h * 0.55);
    let motion = travel(&[
        (0.0, end),
        (0.17, end),
        (0.18, start),
        (0.24, start),
        (0.52, end),
        (1.0, end),
    ]) + &animate(
        "opacity",
        &[
            (0.0, 1.0),
            (0.15, 1.0),
            (0.17, 0.0),
            (0.2, 0.0),
            (0.24, 1.0),
            (1.0, 1.0),
        ],
    );
    svg.group(1.0, end, &motion);
    svg.pointer();
    svg.end();
    svg.finish()
}

/// An app window is dragged to the screen edge and pinned to the sidebar,
/// its icon appears there, and a click opens it beside the rail.
fn sidebar_picture(palette: &enzui_theme::Palette, right: bool) -> String {
    let mut svg = Svg {
        palette,
        body: String::new(),
    };
    let (x, y, w, h) = (110.0, 8.0, 340.0, 194.0);
    svg.screen(x, y, w, h, true);
    // Drawn for a left sidebar and mirrored for a right one; the pointer is
    // placed separately so it never points backwards.
    if right {
        let _ = write!(svg.body, r#"<g transform="translate({W} 0) scale(-1 1)">"#);
    } else {
        svg.body.push_str("<g>");
    }
    let rail = (x + 10.0, y + 30.0);
    svg.rect(rail.0, rail.1, 26.0, 150.0, 13.0, palette.surface, None);
    svg.group(
        0.0,
        (0.0, 0.0),
        &animate(
            "opacity",
            &[
                (0.0, 0.0),
                (0.36, 0.0),
                (0.42, 0.6),
                (0.5, 0.6),
                (0.54, 0.0),
                (1.0, 0.0),
            ],
        ),
    );
    svg.rect(
        rail.0,
        rail.1,
        26.0,
        150.0,
        13.0,
        palette.accent.scale_alpha(0.45),
        None,
    );
    svg.end();
    for (index, color) in [0x3b82f6, 0x22c55e].into_iter().enumerate() {
        svg.rect(
            rail.0 + 5.0,
            rail.1 + 10.0 + index as f32 * 26.0,
            16.0,
            16.0,
            5.0,
            theme_palette::rgb(color),
            None,
        );
    }
    // The newly pinned app, with the accent ring of an open sidebar app.
    let icon = (rail.0 + 5.0, rail.1 + 62.0);
    let pinned = [
        (0.0, 1.0),
        (0.14, 1.0),
        (0.2, 0.0),
        (0.5, 0.0),
        (0.54, 1.0),
        (1.0, 1.0),
    ];
    svg.group(1.0, (0.0, 0.0), &animate("opacity", &pinned));
    svg.rect(
        icon.0,
        icon.1,
        16.0,
        16.0,
        5.0,
        theme_palette::rgb(0xf59e0b),
        None,
    );
    let _ = write!(
        svg.body,
        r#"<rect x="{}" y="{}" width="22" height="22" rx="7" fill="none" {} stroke-width="2">{}</rect>"#,
        icon.0 - 3.0,
        icon.1 - 3.0,
        paint(palette.accent, "stroke"),
        animate(
            "stroke-width",
            &[
                (0.0, 2.0),
                (0.62, 2.0),
                (0.64, 3.5),
                (0.67, 2.0),
                (1.0, 2.0)
            ]
        ),
    );
    svg.end();
    // The app opens beside the rail.
    let opened = [
        (0.0, 1.0),
        (0.14, 1.0),
        (0.2, 0.0),
        (0.66, 0.0),
        (0.8, 1.0),
        (1.0, 1.0),
    ];
    let motion = animate("opacity", &opened)
        + &travel(&[
            (0.0, (0.0, 0.0)),
            (0.14, (0.0, 0.0)),
            (0.2, (-14.0, 0.0)),
            (0.66, (-14.0, 0.0)),
            (0.8, (0.0, 0.0)),
            (1.0, (0.0, 0.0)),
        ]);
    svg.group(1.0, (0.0, 0.0), &motion);
    svg.window(rail.0 + 34.0, rail.1 + 4.0, 136.0, 140.0);
    svg.end();
    // The window being dragged to the edge, gone once it is pinned.
    let window = (x + 190.0, y + 60.0);
    let dragged = (rail.0 + 20.0 - window.0, 10.0);
    let motion = animate(
        "opacity",
        &[
            (0.0, 0.0),
            (0.14, 0.0),
            (0.2, 1.0),
            (0.46, 1.0),
            (0.52, 0.0),
            (1.0, 0.0),
        ],
    ) + &travel(&[
        (0.0, dragged),
        (0.14, dragged),
        (0.15, (0.0, 0.0)),
        (0.2, (0.0, 0.0)),
        (0.46, dragged),
        (1.0, dragged),
    ]);
    svg.group(0.0, dragged, &motion);
    svg.window(window.0, window.1, 120.0, 84.0);
    svg.end();
    svg.body.push_str("</g>");
    let mirror = |(px, py): (f32, f32)| if right { (W - px, py) } else { (px, py) };
    let grab = mirror((window.0 + 60.0, window.1 + 8.0));
    let drop = mirror((window.0 + 60.0 + dragged.0, window.1 + 8.0 + dragged.1));
    let click = mirror((icon.0 + 10.0, icon.1 + 10.0));
    let motion = travel(&[
        (0.0, click),
        (0.17, click),
        (0.18, grab),
        (0.2, grab),
        (0.46, drop),
        (0.54, drop),
        (0.62, click),
        (1.0, click),
    ]) + &animate(
        "opacity",
        &[
            (0.0, 1.0),
            (0.15, 1.0),
            (0.17, 0.0),
            (0.19, 0.0),
            (0.21, 1.0),
            (1.0, 1.0),
        ],
    );
    svg.group(1.0, click, &motion);
    svg.pointer();
    svg.end();
    svg.finish()
}

/// A swipe or the keys move the screen to the next desktop.
fn desktops_picture(palette: &enzui_theme::Palette, gestures: bool) -> String {
    let mut svg = Svg {
        palette,
        body: String::new(),
    };
    let (x, y, w, h) = (150.0, 8.0, 260.0, 150.0);
    svg.rect(x, y, w, h, 10.0, palette.surface_alt, Some(palette.border));
    let (vx, vy, vw, vh) = (x + 6.0, y + 6.0, w - 12.0, h - 12.0);
    let _ = write!(
        svg.body,
        r#"<defs><clipPath id="view"><rect x="{vx}" y="{vy}" width="{vw}" height="{vh}" rx="6"/></clipPath></defs><g clip-path="url(#view)">"#
    );
    let next = (-vw, 0.0);
    let motion = travel(&[
        (0.0, next),
        (0.17, next),
        (0.171, (0.0, 0.0)),
        (0.42, (0.0, 0.0)),
        (0.72, next),
        (1.0, next),
    ]) + &animate(
        "opacity",
        &[
            (0.0, 1.0),
            (0.14, 1.0),
            (0.165, 0.15),
            (0.19, 1.0),
            (1.0, 1.0),
        ],
    );
    svg.group(1.0, next, &motion);
    svg.wallpaper(vx, vy, vw, vh);
    svg.window(vx + 30.0, vy + 30.0, 130.0, 80.0);
    svg.wallpaper(vx + vw, vy, vw, vh);
    svg.window(vx + vw + 16.0, vy + 24.0, 104.0, 94.0);
    svg.window(vx + vw + 128.0, vy + 24.0, 104.0, 94.0);
    svg.end();
    svg.body.push_str("</g>");
    svg.rect(
        x + 10.0,
        y + 10.0,
        w - 20.0,
        12.0,
        6.0,
        palette.surface,
        None,
    );
    // The bar's desktop indicator follows.
    let muted = palette.text_muted.scale_alpha(0.45);
    for (index, frames) in [
        [
            (0.0, 0.0),
            (0.17, 0.0),
            (0.171, 1.0),
            (0.57, 1.0),
            (0.6, 0.0),
            (1.0, 0.0),
        ],
        [
            (0.0, 1.0),
            (0.17, 1.0),
            (0.171, 0.0),
            (0.57, 0.0),
            (0.6, 1.0),
            (1.0, 1.0),
        ],
    ]
    .iter()
    .enumerate()
    {
        let cx = x + 24.0 + index as f32 * 12.0;
        let _ = write!(
            svg.body,
            r#"<circle cx="{cx}" cy="{}" r="3" {}/><circle cx="{cx}" cy="{}" r="3" {} opacity="{}">{}</circle>"#,
            y + 16.0,
            paint(muted, "fill"),
            y + 16.0,
            paint(palette.accent, "fill"),
            frames[0].1,
            animate("opacity", frames),
        );
    }
    let accent = css(iced::Color {
        a: 1.0,
        ..palette.accent
    });
    if gestures {
        svg.rect(
            220.0,
            164.0,
            120.0,
            42.0,
            10.0,
            palette.surface_alt,
            Some(palette.border),
        );
        let swipe = (-22.0, 0.0);
        let motion = travel(&[
            (0.0, swipe),
            (0.17, swipe),
            (0.171, (0.0, 0.0)),
            (0.42, (0.0, 0.0)),
            (0.72, swipe),
            (1.0, swipe),
        ]);
        svg.group(1.0, swipe, &motion);
        for index in 0..3 {
            let cx = 272.0 + index as f32 * 16.0;
            let _ = write!(
                svg.body,
                r#"<circle cx="{cx}" cy="185" r="6" fill="{accent}" fill-opacity="0.85"/>"#
            );
        }
        svg.end();
    } else {
        // Two keycaps, the second with an arrow, pressed together.
        for (index, kx) in [238.0, 284.0].into_iter().enumerate() {
            svg.rect(
                kx,
                168.0,
                38.0,
                32.0,
                6.0,
                palette.surface,
                Some(palette.border),
            );
            let _ = write!(
                svg.body,
                r#"<rect x="{kx}" y="168" width="38" height="32" rx="6" fill="{accent}" opacity="0">{}</rect>"#,
                animate(
                    "opacity",
                    &[
                        (0.0, 0.0),
                        (0.4, 0.0),
                        (0.44, 0.35),
                        (0.52, 0.0),
                        (1.0, 0.0)
                    ]
                ),
            );
            if index == 1 {
                let _ = write!(
                    svg.body,
                    r#"<path d="M{} 184 h16 m-5 -5 l5 5 l-5 5" fill="none" stroke="{accent}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
                    kx + 11.0
                );
            } else {
                svg.line(kx + 9.0, 181.5, 20.0, palette.text_muted.scale_alpha(0.6));
            }
        }
    }
    svg.finish()
}

/// The saved choices a tour card's text depends on. A shortcut is `None`
/// when it is unassigned.
pub(super) struct Facts<'a> {
    pub entry: AssistantEntry,
    pub corner: AssistantCorner,
    pub assistant: Option<&'a str>,
    pub sidebar_shown: bool,
    pub sidebar_right: bool,
    pub gestures: bool,
    pub before: Option<&'a str>,
    pub after: Option<&'a str>,
    pub overview: Option<&'a str>,
}

/// A card's message and the shortcuts it names, by placeholder. Only
/// actions that work with the saved choices are offered.
pub(super) fn copy<'a>(
    card: usize,
    facts: &Facts<'a>,
) -> (&'static str, Vec<(&'static str, &'a str)>) {
    match card {
        0 => {
            let (with_key, without_key) = match (facts.entry, facts.corner) {
                (AssistantEntry::Bar, _) => (
                    "welcome-tour-assistant-bar",
                    "welcome-tour-assistant-bar-only",
                ),
                (_, AssistantCorner::BottomRight) => (
                    "welcome-tour-assistant-bottom-right",
                    "welcome-tour-assistant-bottom-right-only",
                ),
                (_, AssistantCorner::BottomLeft) => (
                    "welcome-tour-assistant-bottom-left",
                    "welcome-tour-assistant-bottom-left-only",
                ),
                (_, AssistantCorner::TopRight) => (
                    "welcome-tour-assistant-top-right",
                    "welcome-tour-assistant-top-right-only",
                ),
                (_, AssistantCorner::TopLeft) => (
                    "welcome-tour-assistant-top-left",
                    "welcome-tour-assistant-top-left-only",
                ),
            };
            match facts.assistant {
                Some(chord) => (with_key, vec![("shortcut", chord)]),
                None => (without_key, Vec::new()),
            }
        }
        1 => match (facts.sidebar_shown, facts.sidebar_right) {
            (false, _) => ("welcome-tour-sidebar-off", Vec::new()),
            (true, false) => ("welcome-tour-sidebar-left", Vec::new()),
            (true, true) => ("welcome-tour-sidebar-right", Vec::new()),
        },
        _ => match (
            facts.gestures,
            facts.before.zip(facts.after),
            facts.overview,
        ) {
            (true, Some((before, after)), _) => (
                "welcome-tour-desktops",
                vec![("before", before), ("after", after)],
            ),
            (true, None, _) => ("welcome-tour-desktops-swipe", Vec::new()),
            (false, Some((before, after)), _) => (
                "welcome-tour-desktops-keys",
                vec![("before", before), ("after", after)],
            ),
            (false, None, Some(overview)) => (
                "welcome-tour-desktops-overview",
                vec![("shortcut", overview)],
            ),
            (false, None, None) => ("welcome-tour-desktops-bar", Vec::new()),
        },
    }
}

impl Welcome {
    pub(super) fn tour(&mut self, event: Tour) -> Task<Message> {
        match (event, self.tutorial) {
            (Tour::Next, Some(card)) if card + 1 < CARDS => {
                self.tutorial = Some(card + 1);
                self.reload_for_tour()
            }
            _ => iced::exit(),
        }
    }

    /// Reads the saved settings again: the tour describes the desktop as it
    /// is, and Settings or the Shell can change it while Welcome is open.
    pub(super) fn reload_for_tour(&self) -> Task<Message> {
        if self.capture_fixture {
            return Task::none();
        }
        let store = self.store.clone();
        Task::perform(
            blocking(
                move || store.load(),
                Err(tr("welcome-could-not-read-settings").to_owned()),
            ),
            Message::TourSettings,
        )
    }

    pub(super) fn tutorial_body(&self, card: usize) -> Element<'_, Message> {
        let spacing = self.themes.theme().spacing;
        let palette = &self.themes.theme().palette;
        let compositor = &self.settings.compositor;
        let facts = Facts {
            entry: self.settings.assistant_entry(),
            corner: self.settings.assistant_corner,
            assistant: self.shortcut("assistant"),
            sidebar_shown: self.settings.sidebar_enabled,
            sidebar_right: self.settings.sidebar == enzimos_shell::settings::SidebarEdge::Right,
            gestures: compositor.gestures,
            before: self.shortcut("desktop-before"),
            after: self.shortcut("desktop-after"),
            overview: self.shortcut("overview"),
        };
        let (key, chords) = copy(card, &facts);
        let text = with_keys(&self.key_labels, key, &chords);
        let (picture, title) = match card {
            0 => (
                assistant_picture(palette, facts.corner, facts.entry == AssistantEntry::Bar),
                "welcome-tour-assistant-title",
            ),
            1 => (
                sidebar_picture(palette, facts.sidebar_right),
                "welcome-tour-sidebar-title",
            ),
            _ => (
                desktops_picture(palette, facts.gestures),
                "welcome-tour-desktops-title",
            ),
        };
        let surface = palette.surface_alt;
        let radius = enzui_theme::text_defaults::shape_radius(|shape| shape.card);
        let art = {
            let mut cache = self.tour_art.borrow_mut();
            if cache.as_ref().is_none_or(|(source, _)| *source != picture) {
                *cache = enzui_widgets::animated_svg::AnimatedSvg::from_text(&picture)
                    .ok()
                    .map(|art| (picture, art));
            }
            match cache.as_ref() {
                Some((_, art)) => enzui_widgets::animated_svg::enz_animated_svg(art)
                    .width(Length::Fill)
                    .height(H)
                    .into_element(),
                None => Space::new().height(H).into(),
            }
        };
        let illustration = container(art)
            .padding([12, 0])
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(surface.scale_alpha(0.6).into()),
                border: iced::Border {
                    radius: radius.into(),
                    ..Default::default()
                },
                ..Default::default()
            });
        let content = column![
            illustration,
            column![
                enz_text(tr(title))
                    .size(TextSize::Title2)
                    .align(TextAlign::Center)
                    .into_element(),
                container(super::pages::sentence_with_keys(text, true))
                    .width(Length::Fill.max(520.0)),
            ]
            .spacing(10)
            .align_x(Alignment::Center),
        ]
        .spacing(24)
        .align_x(Alignment::Center);
        let last = card + 1 == CARDS;
        let skip = (!last).then(|| {
            enz_button(tr("welcome-tour-skip"), Message::Tour(Tour::Close))
                .kind(ButtonKind::Quiet)
                .id("welcome-tour-skip".into())
                .into_element()
        });
        let footer = row![
            skip,
            Space::new().width(Length::Fill),
            enz_button(
                tr(if last {
                    "welcome-tour-done"
                } else {
                    "welcome-tour-next"
                }),
                Message::Tour(if last { Tour::Close } else { Tour::Next }),
            )
            .kind(ButtonKind::Accent)
            .id("welcome-tour-forward".into()),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        let page = column![
            fade_on_change(card, self.fitted(100 + card, content.into())),
            footer,
        ]
        .spacing(16);
        container(container(page).width(Length::Fill.max(enzui_theme::text_scale::ui_px(880.0))))
            .center_x(Length::Fill)
            .padding(spacing.space6)
            .height(Length::Fill)
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts<'static> {
        Facts {
            entry: AssistantEntry::Corner,
            corner: AssistantCorner::BottomRight,
            assistant: Some("SUPER + SHIFT + SPACE"),
            sidebar_shown: true,
            sidebar_right: false,
            gestures: true,
            before: Some("SUPER + A"),
            after: Some("SUPER + D"),
            overview: None,
        }
    }

    #[test]
    fn the_assistant_card_follows_the_entry_and_its_shortcut() {
        assert_eq!(
            copy(0, &facts()),
            (
                "welcome-tour-assistant-bottom-right",
                vec![("shortcut", "SUPER + SHIFT + SPACE")]
            )
        );
        let bar = Facts {
            entry: AssistantEntry::Bar,
            assistant: None,
            ..facts()
        };
        assert_eq!(copy(0, &bar), ("welcome-tour-assistant-bar-only", vec![]));
    }

    #[test]
    fn the_sidebar_card_follows_its_edge_and_whether_it_is_on() {
        assert_eq!(copy(1, &facts()), ("welcome-tour-sidebar-left", vec![]));
        let right = Facts {
            sidebar_right: true,
            ..facts()
        };
        assert_eq!(copy(1, &right), ("welcome-tour-sidebar-right", vec![]));
        let off = Facts {
            sidebar_shown: false,
            ..facts()
        };
        assert_eq!(copy(1, &off), ("welcome-tour-sidebar-off", vec![]));
    }

    #[test]
    fn every_illustration_animates_and_parses() {
        for palette in [enzui_theme::Palette::light(), enzui_theme::Palette::dark()] {
            for svg in [
                assistant_picture(&palette, AssistantCorner::BottomRight, false),
                assistant_picture(&palette, AssistantCorner::TopLeft, true),
                sidebar_picture(&palette, false),
                sidebar_picture(&palette, true),
                desktops_picture(&palette, true),
                desktops_picture(&palette, false),
            ] {
                let art = enzui_widgets::animated_svg::AnimatedSvg::from_text(&svg).unwrap();
                assert!(art.is_animated());
            }
        }
    }

    #[test]
    fn desktops_are_reached_by_what_still_works() {
        assert_eq!(copy(2, &facts()).0, "welcome-tour-desktops");
        let no_keys = Facts {
            after: None,
            ..facts()
        };
        assert_eq!(copy(2, &no_keys), ("welcome-tour-desktops-swipe", vec![]));
        let no_gestures = Facts {
            gestures: false,
            ..facts()
        };
        assert_eq!(copy(2, &no_gestures).0, "welcome-tour-desktops-keys");
        let overview_only = Facts {
            overview: Some("SUPER + O"),
            gestures: false,
            before: None,
            ..facts()
        };
        assert_eq!(
            copy(2, &overview_only),
            (
                "welcome-tour-desktops-overview",
                vec![("shortcut", "SUPER + O")]
            )
        );
        let nothing = Facts {
            overview: None,
            ..overview_only
        };
        assert_eq!(copy(2, &nothing), ("welcome-tour-desktops-bar", vec![]));
    }

    #[test]
    fn every_tour_message_exists_with_its_placeholders() {
        let english = include_str!("locales/welcome/en-US.ftl");
        let all = [true, false];
        for gestures in all {
            for sidebar_shown in all {
                for keys in all {
                    let assigned = |chord: &'static str| keys.then_some(chord);
                    let state = Facts {
                        gestures,
                        sidebar_shown,
                        assistant: assigned("A"),
                        before: assigned("B"),
                        after: assigned("N"),
                        overview: assigned("O"),
                        ..facts()
                    };
                    for card in 0..CARDS {
                        let (key, chords) = copy(card, &state);
                        let line = english
                            .lines()
                            .find(|line| line.starts_with(&format!("{key} = ")))
                            .unwrap_or_else(|| panic!("{key} is missing"));
                        for (name, _) in chords {
                            assert!(line.contains(&format!("{{ ${name} }}")), "{key}");
                        }
                    }
                }
            }
        }
    }
}
