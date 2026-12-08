//! The picture shown for an account that has none: a soft colour field seeded
//! from the login name with the first letter of the name in a deep ink of the
//! same hue, or a person when the name has no letter.
//!
//! The result is an SVG so every caller rasterises it at its own device scale.

use iced::advanced::graphics::text::{cosmic_text::fontdb, font_system};
use std::{collections::HashMap, fmt::Write, sync::Mutex};

use crate::lock_fonts::Outline;

/// The letter face; the lock clock's rounded family.
const FACE: &str = "Fredoka";
const WEIGHT: u16 = 700;
/// Faces tried, in order, for letters the rounded family lacks.
const FALLBACK: [&str; 6] = [
    "Noto Sans",
    "Noto Sans Arabic",
    "Noto Sans CJK SC",
    "Noto Sans CJK JP",
    "Noto Sans CJK KR",
    "Noto Sans CJK TC",
];
/// At this size and below the letter is drawn larger so it stays legible.
const SMALL: f32 = 32.0;
const HUES: [f32; 9] = [20.0, 45.0, 160.0, 195.0, 230.0, 255.0, 285.0, 315.0, 340.0];

/// A round avatar: the account's own picture when it has one, else the default picture.
pub fn element<'a, Message: 'a>(
    login: &str,
    display: &str,
    picture: Option<iced::widget::image::Handle>,
    dark: bool,
    size: f32,
    opacity: f32,
) -> iced::Element<'a, Message> {
    match picture {
        Some(picture) => iced::widget::image(picture)
            .width(size)
            .height(size)
            .content_fit(iced::ContentFit::Cover)
            .border_radius(size * 0.5)
            .opacity(opacity)
            .into(),
        None => iced::widget::svg(handle(login, display, dark, size))
            .width(size)
            .height(size)
            .opacity(opacity)
            .into(),
    }
}

/// The picture AccountsService keeps for a login name, if any.
pub fn account_picture(login: &str) -> Option<iced::widget::image::Handle> {
    let valid = !login.is_empty()
        && !matches!(login, "." | "..")
        && login
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    valid
        .then(|| {
            crate::profile_image::avatar(
                &std::path::Path::new("/var/lib/AccountsService/icons").join(login),
            )
        })
        .flatten()
}

/// Login, display name, dark theme, small size tier.
type Key = (String, String, bool, bool);

/// An SVG handle for the default picture, cached per account, theme and size tier.
pub fn handle(login: &str, display: &str, dark: bool, size: f32) -> iced::widget::svg::Handle {
    static CACHE: Mutex<Option<HashMap<Key, iced::widget::svg::Handle>>> = Mutex::new(None);
    let small = size <= SMALL;
    let key = (login.to_owned(), display.to_owned(), dark, small);
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some(handle) = cache.get(&key) {
        return handle.clone();
    }
    let handle =
        iced::widget::svg::Handle::from_memory(svg(login, display, dark, size).into_bytes());
    if cache.len() >= 64 {
        cache.clear();
    }
    cache.insert(key, handle.clone());
    handle
}

/// A 96-unit SVG of the default picture for an avatar `size` logical pixels wide.
pub fn svg(login: &str, display: &str, dark: bool, size: f32) -> String {
    let seed = fnv1a(if login.is_empty() { display } else { login });
    let hue = HUES[seed as usize % HUES.len()] + ((seed >> 12) % 17) as f32 - 8.0;
    let (l, c) = if dark { (0.42, 0.075) } else { (0.90, 0.055) };
    let colours = [
        oklch(l, c, hue),
        oklch(l + 0.03, c, hue + 48.0),
        oklch(l + 0.04, c * 0.9, hue - 40.0),
        oklch(l - 0.06, c, hue + 20.0),
    ];
    let ink = if dark {
        oklch(0.93, 0.05, hue)
    } else {
        oklch(0.40, 0.10, hue)
    };
    let mut rng = seed ^ 0xA5A5_A5A5;
    let mut out = String::from(
        "<svg xmlns='http://www.w3.org/2000/svg' width='96' height='96' viewBox='0 0 96 96'><defs>",
    );
    let _ = write!(
        out,
        "<linearGradient id='b' x2='1' y2='1'><stop stop-color='{}'/><stop offset='1' stop-color='{}'/></linearGradient>",
        colours[0], colours[3]
    );
    for (i, colour) in [&colours[1], &colours[2], &colours[0]]
        .into_iter()
        .enumerate()
    {
        let angle = std::f32::consts::TAU * (next(&mut rng) + i as f32 / 3.0);
        let reach = 18.0 + 14.0 * next(&mut rng);
        let _ = write!(
            out,
            "<radialGradient id='g{i}' gradientUnits='userSpaceOnUse' cx='{:.1}' cy='{:.1}' r='46'><stop stop-color='{colour}' stop-opacity='.95'/><stop offset='1' stop-color='{colour}' stop-opacity='0'/></radialGradient>",
            48.0 + reach * angle.cos(),
            48.0 + reach * angle.sin(),
        );
    }
    out.push_str("<clipPath id='c'><circle cx='48' cy='48' r='48'/></clipPath></defs>");
    out.push_str("<circle cx='48' cy='48' r='48' fill='url(#b)'/>");
    for i in 0..3 {
        let _ = write!(out, "<circle cx='48' cy='48' r='48' fill='url(#g{i})'/>");
    }
    match initial(display, login).and_then(|letter| glyph(letter, size <= SMALL)) {
        Some(path) => {
            let _ = write!(out, "<g fill='{ink}'>{path}</g>");
        }
        None => {
            let _ = write!(
                out,
                "<g clip-path='url(#c)' fill='{ink}' fill-opacity='.85'><circle cx='48' cy='38' r='17'/><path d='M12 100c0-22 16-37 36-37s36 15 36 37z'/></g>"
            );
        }
    }
    let _ = write!(
        out,
        "<circle cx='48' cy='48' r='47.5' fill='none' stroke='{}' stroke-opacity='.12'/></svg>",
        if dark { "#fff" } else { "#000" }
    );
    out
}

/// The first letter of the display name, else of the login name.
/// Emoji, digits and punctuation are skipped.
fn initial(display: &str, login: &str) -> Option<char> {
    [display, login]
        .into_iter()
        .flat_map(str::chars)
        .find(|c| c.is_alphabetic())
        .map(|c| {
            let mut upper = c.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(u), None) => u,
                _ => c,
            }
        })
}

/// The letter as a centred SVG path, from the rounded face or a fallback face.
fn glyph(letter: char, small: bool) -> Option<String> {
    crate::lock_fonts::load();
    let mut system = font_system().write().ok()?;
    let db = system.raw().db();
    let query = |family: &str| {
        db.query(&fontdb::Query {
            families: &[fontdb::Family::Name(family)],
            weight: fontdb::Weight(WEIGHT),
            ..Default::default()
        })
    };
    let named = std::iter::once(FACE)
        .chain(FALLBACK)
        .filter_map(query)
        .collect::<Vec<_>>();
    let any = db.faces().map(|face| face.id).collect::<Vec<_>>();
    named.into_iter().chain(any).find_map(|id| {
        db.with_face_data(id, |bytes, index| place(bytes, index, letter, small))
            .flatten()
    })
}

fn place(bytes: &[u8], index: u32, letter: char, small: bool) -> Option<String> {
    let mut face = ttf_parser::Face::parse(bytes, index).ok()?;
    face.set_variation(ttf_parser::Tag::from_bytes(b"wght"), f32::from(WEIGHT));
    let id = face.glyph_index(letter)?;
    let mut outline = Outline(String::new());
    let bounds = face.outline_glyph(id, &mut outline)?;
    let (x0, y0) = (f32::from(bounds.x_min), f32::from(bounds.y_min));
    let (x1, y1) = (f32::from(bounds.x_max), f32::from(bounds.y_max));
    let cased = letter.to_lowercase().ne(std::iter::once(letter));
    let cap = face
        .capital_height()
        .filter(|h| *h > 0)
        .map_or_else(|| f32::from(face.units_per_em()) * 0.7, f32::from);
    // Capitals share one cap height, centred on the baseline-to-cap box so accents
    // hang above. Uncased scripts are fitted to their drawn box.
    let (scale, middle) = if cased {
        (if small { 0.44 } else { 0.40 } * 96.0 / cap, cap * 0.5)
    } else {
        (
            if small { 0.50 } else { 0.46 } * 96.0 / (y1 - y0).max((x1 - x0) * 0.82),
            (y0 + y1) * 0.5,
        )
    };
    let tx = 48.0 - (x0 + x1) * 0.5 * scale;
    let ty = 48.0 + middle * scale;
    Some(format!(
        "<path transform='translate({tx:.2} {ty:.2}) scale({scale:.5} -{scale:.5})' d='{}'/>",
        outline.0
    ))
}

fn fnv1a(text: &str) -> u32 {
    text.bytes().fold(0x811C_9DC5, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

/// xorshift32 in [0, 1).
fn next(state: &mut u32) -> f32 {
    if *state == 0 {
        *state = 0x9E37_79B9;
    }
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *state = x;
    (f64::from(x) / 4_294_967_296.0) as f32
}

fn oklch(l: f32, c: f32, hue: f32) -> String {
    let (a, b) = (c * hue.to_radians().cos(), c * hue.to_radians().sin());
    let l_ = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m_ = (l - 0.105_561_35 * a - 0.063_854_17 * b).powi(3);
    let s_ = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    let linear = [
        4.076_741_7 * l_ - 3.307_711_6 * m_ + 0.230_969_94 * s_,
        -1.268_438 * l_ + 2.609_757_4 * m_ - 0.341_319_4 * s_,
        -0.004_196_086 * l_ - 0.703_418_6 * m_ + 1.707_614_7 * s_,
    ];
    let [r, g, b] = linear.map(|v| {
        let v = v.clamp(0.0, 1.0);
        let e = if v <= 0.003_130_8 {
            12.92 * v
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        };
        (e * 255.0).round() as u8
    });
    format!("#{r:02x}{g:02x}{b:02x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_skips_symbols_and_falls_back_to_the_login() {
        assert_eq!(initial("Øyvind Ødegård", "oyvind"), Some('Ø'));
        assert_eq!(initial("😀 Sam", "sam"), Some('S'));
        assert_eq!(initial("😀", "kid"), Some('K'));
        assert_eq!(initial("", "guest"), Some('G'));
        assert_eq!(initial("李", "li"), Some('李'));
        assert_eq!(initial("😀", "_42"), None);
    }

    #[test]
    fn colour_follows_the_login_name_not_the_display_name() {
        let field = |svg: String| svg.split("<g").next().map(str::to_owned);
        assert_eq!(
            field(svg("bernadett", "Bernadett", false, 64.0)),
            field(svg("bernadett", "Bernadett K.", false, 64.0))
        );
        assert_ne!(
            field(svg("bernadett", "Bernadett", false, 64.0)),
            field(svg("oyvind", "Bernadett", false, 64.0))
        );
    }

    #[test]
    fn output_is_deterministic_per_theme() {
        assert_eq!(svg("x", "x", true, 76.0), svg("x", "x", true, 76.0));
        assert_ne!(svg("x", "x", true, 76.0), svg("x", "x", false, 76.0));
    }

    #[test]
    fn letters_render_and_letterless_names_show_a_person() {
        let tree = |s: &str| resvg::usvg::Tree::from_str(s, &resvg::usvg::Options::default());
        let letter = svg("bernadett", "Bernadett", false, 64.0);
        assert!(letter.contains("transform='translate("));
        assert!(tree(&letter).is_ok());
        let person = svg("_42", "😀", true, 24.0);
        assert!(person.contains("r='17'"));
        assert!(tree(&person).is_ok());
    }

    #[test]
    fn oklch_matches_reference_values() {
        assert_eq!(oklch(1.0, 0.0, 0.0), "#ffffff");
        assert_eq!(oklch(0.0, 0.0, 0.0), "#000000");
    }
}
