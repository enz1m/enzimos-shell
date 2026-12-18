//! Text mode of the capture overlay: recognizes the text in the chosen area
//! with the on-device OCR service and lets the user select and copy it.
use enzimos_shell::capture::Rect;
use iced::Point;

/// One recognized word, in overlay (logical) coordinates.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Word {
    pub(crate) text: String,
    pub(crate) rect: Rect,
    pub(crate) line: usize,
    pub(crate) block: u32,
}

/// Recognized text in reading order.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Page {
    pub(crate) words: Vec<Word>,
}

/// Why recognition could not run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Problem {
    /// No model; the catalog offers one of `bytes`.
    Missing { bytes: Option<u64> },
    /// On-device AI or the text recognition service is off.
    Off,
    /// The service is busy with other work.
    Busy,
    /// Anything else.
    Failed,
}

/// The text mode state of one capture screen.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum Reading {
    #[default]
    Idle,
    /// A request for the area is running.
    Working(u64),
    Ready(Selection),
    Problem(Problem),
}

/// A recognized page and the words the user selected.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Selection {
    pub(crate) page: Page,
    pub(crate) anchor: Option<usize>,
    pub(crate) focus: Option<usize>,
    pub(crate) copied: bool,
}

impl Selection {
    pub(crate) fn range(&self) -> Option<(usize, usize)> {
        let (a, b) = (self.anchor?, self.focus?);
        Some((a.min(b), a.max(b)))
    }

    pub(crate) fn selected(&self, index: usize) -> bool {
        self.range()
            .is_some_and(|(start, end)| (start..=end).contains(&index))
    }

    pub(crate) fn select_all(&mut self) {
        if !self.page.words.is_empty() {
            self.anchor = Some(0);
            self.focus = Some(self.page.words.len() - 1);
        }
    }

    /// The selection's text, or every word when nothing is selected.
    pub(crate) fn text(&self) -> String {
        let (start, end) = self
            .range()
            .unwrap_or_else(|| (0, self.page.words.len().saturating_sub(1)));
        joined(self.page.words.get(start..=end).unwrap_or_default())
    }
}

/// Joins words in reading order: spaces within a line, a line break between
/// lines and a blank line between paragraphs.
pub(crate) fn joined(words: &[Word]) -> String {
    let mut text = String::new();
    let mut previous: Option<&Word> = None;
    for word in words {
        if let Some(previous) = previous {
            text.push_str(if previous.block != word.block {
                "\n\n"
            } else if previous.line != word.line {
                "\n"
            } else {
                " "
            });
        }
        text.push_str(&word.text);
        previous = Some(word);
    }
    text
}

/// The word under `point`, or the nearest word on the same line, or the
/// nearest word overall; reading-order index.
pub(crate) fn word_at(page: &Page, point: Point) -> Option<usize> {
    let distance = |rect: &Rect| {
        let dx = (rect.x - point.x)
            .max(point.x - (rect.x + rect.width))
            .max(0.0);
        let dy = (rect.y - point.y)
            .max(point.y - (rect.y + rect.height))
            .max(0.0);
        // Prefer words on the pointer's row.
        dx + dy * 4.0
    };
    page.words
        .iter()
        .enumerate()
        .min_by(|a, b| distance(&a.1.rect).total_cmp(&distance(&b.1.rect)))
        .map(|(index, _)| index)
}

/// How far past the selection recognition looks, so a word cut by its edge
/// is read whole and kept or dropped by how much of it the selection holds.
const READING_MARGIN: f32 = 32.0;

/// The area recognition reads for `area`: the selection with a margin, kept
/// inside the `width`×`height` screen.
pub(crate) fn reading_area(area: Rect, width: f32, height: f32) -> Rect {
    let x = (area.x - READING_MARGIN).max(0.0);
    let y = (area.y - READING_MARGIN).max(0.0);
    let right = (area.x + area.width + READING_MARGIN).min(width);
    let bottom = (area.y + area.height + READING_MARGIN).min(height);
    Rect {
        x,
        y,
        width: (right - x).max(1.0),
        height: (bottom - y).max(1.0),
    }
}

/// The part of `a` inside `b`.
pub(crate) fn overlap(a: Rect, b: Rect) -> Option<Rect> {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right = (a.x + a.width).min(b.x + b.width);
    let bottom = (a.y + a.height).min(b.y + b.height);
    (right > x && bottom > y).then_some(Rect {
        x,
        y,
        width: right - x,
        height: bottom - y,
    })
}

/// Whether more than half of `rect` lies inside `area`.
fn mostly_inside(rect: Rect, area: Rect) -> bool {
    let size = rect.width * rect.height;
    overlap(rect, area).is_some_and(|inside| inside.width * inside.height * 2.0 > size)
}

/// Below this confidence a short run of symbols is more likely an icon (a
/// speaker's sound waves read as "))") than punctuation in rendered text.
const SYMBOL_RUN_CONFIDENCE: f64 = 0.9;

/// Filters isolated symbols and letter shapes commonly mistaken for icons.
fn icon_like(text: &str, confidence: f64, height: i32, typical: i32) -> bool {
    let text = text.trim();
    let mut chars = text.chars();
    let (Some(glyph), None) = (chars.next(), chars.next()) else {
        return confidence < SYMBOL_RUN_CONFIDENCE
            && (2..=3).contains(&text.chars().count())
            && text.chars().all(|c| !c.is_alphanumeric());
    };
    match glyph {
        'v' | 'x' => true,
        'C' | 'V' | 'X' => confidence < 0.8 || i64::from(height) * 10 < i64::from(typical) * 7,
        _ => !glyph.is_alphabetic() && !glyph.is_numeric(),
    }
}

/// A run of one repeated bracket at the edge of a line, such as "))" read from
/// a sound icon beside a label; real text keeps it when it is read confidently.
fn edge_icon(text: &str, confidence: f64) -> bool {
    let mut chars = text.trim().chars();
    let Some(first) = chars.next() else {
        return false;
    };
    confidence < SYMBOL_RUN_CONFIDENCE
        && matches!(first, '(' | ')' | '[' | ']' | '{' | '}')
        && text.trim().chars().count() >= 2
        && chars.all(|c| c == first)
}

/// The median height of the lines with more than one character.
fn typical_height(result: &enzui_ai::OcrPage) -> i32 {
    let mut heights: Vec<i32> = result
        .lines
        .iter()
        .filter(|line| line.text.trim().chars().nth(1).is_some())
        .map(|line| line.rect.height)
        .collect();
    heights.sort_unstable();
    heights.get(heights.len() / 2).copied().unwrap_or(0)
}

/// Converts the service's result, whose boxes are in pixels of the `read`
/// crop, to overlay coordinates, keeping the words mostly inside `area`.
pub(crate) fn page(result: &enzui_ai::OcrPage, read: Rect, area: Rect) -> Page {
    let scale_x = read.width / result.width.max(1) as f32;
    let scale_y = read.height / result.height.max(1) as f32;
    let rect = |r: &enzui_ai::Rect| Rect {
        x: read.x + r.x as f32 * scale_x,
        y: read.y + r.y as f32 * scale_y,
        width: r.width as f32 * scale_x,
        height: r.height as f32 * scale_y,
    };
    let typical = typical_height(result);
    let mut words = Vec::new();
    for (index, line) in result.lines.iter().enumerate() {
        let lone = match line.words.as_slice() {
            [] => Some((&line.text, line.confidence, line.rect.height)),
            [word] => Some((&word.text, word.confidence, word.rect.height)),
            _ => None,
        };
        if lone
            .is_some_and(|(text, confidence, height)| icon_like(text, confidence, height, typical))
        {
            continue;
        }
        let mut push = |text: &str, r: &enzui_ai::Rect| {
            let rect = rect(r);
            if mostly_inside(rect, area) {
                words.push(Word {
                    text: text.to_owned(),
                    rect,
                    line: index,
                    block: line.block,
                });
            }
        };
        if line.words.is_empty() {
            push(&line.text, &line.rect);
        }
        let last = line.words.len().saturating_sub(1);
        for (at, word) in line.words.iter().enumerate() {
            if (at == 0 || at == last) && edge_icon(&word.text, word.confidence) {
                continue;
            }
            push(&word.text, &word.rect);
        }
    }
    Page { words }
}

pub(crate) fn problem(error: &enzui_ai::Error) -> Problem {
    match error {
        enzui_ai::Error::NotInstalled { download_bytes, .. } => Problem::Missing {
            bytes: *download_bytes,
        },
        enzui_ai::Error::Disabled | enzui_ai::Error::Unavailable => Problem::Off,
        enzui_ai::Error::Busy { .. } => Problem::Busy,
        _ => Problem::Failed,
    }
}

/// Recognizes the text in an RGBA crop of the frozen screen.
pub(crate) async fn recognize(
    width: u32,
    height: u32,
    rgba: Vec<u8>,
) -> Result<enzui_ai::OcrPage, Problem> {
    let image = enzui_ai::Image::from_pixels(
        enzui_ai::PixelFormat::Rgba8,
        width,
        height,
        width * 4,
        &rgba,
    )
    .map_err(|_| Problem::Failed)?;
    drop(rgba);
    // The Shell's own channel; a session-bus caller is the fallback when the
    // broker does not recognize this executable.
    let client = match enzui_ai::Client::trusted().await {
        Ok(client) => client,
        Err(_) => enzui_ai::Client::session()
            .await
            .map_err(|error| problem(&error))?,
    };
    let options = enzui_ai::Options::new()
        .words()
        .timeout(std::time::Duration::from_secs(60));
    let pending = client
        .ocr(image, options)
        .await
        .map_err(|error| problem(&error))?;
    pending.result().await.map_err(|error| problem(&error))
}
