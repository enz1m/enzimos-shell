//! Text mode of the capture overlay: recognizes the text in the chosen area
//! with the on-device OCR service and lets the user select and copy it.
use enzui_shell::capture::Rect;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, x: f32, line: usize, block: u32) -> Word {
        Word {
            text: text.into(),
            rect: Rect {
                x,
                y: line as f32 * 20.0,
                width: 30.0,
                height: 16.0,
            },
            line,
            block,
        }
    }

    fn sample() -> Selection {
        Selection {
            page: Page {
                words: vec![
                    word("Garden", 0.0, 0, 0),
                    word("Center", 40.0, 0, 0),
                    word("Sale", 80.0, 0, 0),
                    word("Open", 0.0, 1, 0),
                    word("daily", 40.0, 1, 0),
                    word("Footer", 0.0, 3, 1),
                ],
            },
            ..Default::default()
        }
    }

    #[test]
    fn copies_everything_with_lines_and_paragraphs() {
        assert_eq!(sample().text(), "Garden Center Sale\nOpen daily\n\nFooter");
    }

    #[test]
    fn selection_runs_in_reading_order_either_way() {
        let mut selection = sample();
        selection.anchor = Some(4);
        selection.focus = Some(1);
        assert_eq!(selection.text(), "Center Sale\nOpen daily");
        assert!(selection.selected(2) && !selection.selected(5));
        selection.select_all();
        assert_eq!(selection.range(), Some((0, 5)));
    }

    #[test]
    fn pointer_picks_the_word_on_its_row() {
        let page = sample().page;
        assert_eq!(word_at(&page, Point::new(45.0, 8.0)), Some(1));
        // Right of the last word on the second row stays on that row.
        assert_eq!(word_at(&page, Point::new(200.0, 28.0)), Some(4));
    }

    #[test]
    fn boxes_scale_from_crop_pixels_to_the_area() {
        let result = enzui_ai::OcrPage {
            text: "Hi".into(),
            width: 200,
            height: 100,
            lines: vec![enzui_ai::OcrLine {
                text: "Hi".into(),
                rect: enzui_ai::Rect {
                    x: 20,
                    y: 10,
                    width: 40,
                    height: 20,
                },
                confidence: 0.9,
                block: 0,
                words: Vec::new(),
            }],
            language: "en".into(),
            model: "m".into(),
        };
        let area = Rect {
            x: 100.0,
            y: 50.0,
            width: 100.0,
            height: 50.0,
        };
        let page = page(&result, area, area);
        assert_eq!(
            page.words[0].rect,
            Rect {
                x: 110.0,
                y: 55.0,
                width: 20.0,
                height: 10.0
            }
        );
    }

    fn ocr_line(words: &[(&str, i32, f64)], y: i32) -> enzui_ai::OcrLine {
        sized_line(words, y, 16)
    }

    fn sized_line(words: &[(&str, i32, f64)], y: i32, height: i32) -> enzui_ai::OcrLine {
        enzui_ai::OcrLine {
            text: words.iter().map(|w| w.0).collect::<Vec<_>>().join(" "),
            rect: enzui_ai::Rect {
                x: 0,
                y,
                width: 400,
                height,
            },
            confidence: 0.95,
            block: 0,
            words: words
                .iter()
                .map(|&(text, x, confidence)| enzui_ai::OcrWord {
                    text: text.into(),
                    rect: enzui_ai::Rect {
                        x,
                        y,
                        width: 40,
                        height,
                    },
                    confidence,
                })
                .collect(),
        }
    }

    fn result(lines: Vec<enzui_ai::OcrLine>) -> enzui_ai::OcrPage {
        enzui_ai::OcrPage {
            text: String::new(),
            width: 400,
            height: 200,
            lines,
            language: "en".into(),
            model: "m".into(),
        }
    }

    fn texts(page: &Page) -> Vec<&str> {
        page.words.iter().map(|word| word.text.as_str()).collect()
    }

    #[test]
    fn words_cut_by_the_selection_edge_follow_their_larger_part() {
        let read = Rect {
            x: 0.0,
            y: 0.0,
            width: 400.0,
            height: 200.0,
        };
        // The selection ends 30 px into "Speech" and 10 px into "edge".
        let area = Rect {
            x: 0.0,
            y: 0.0,
            width: 110.0,
            height: 200.0,
        };
        let page = page(
            &result(vec![
                ocr_line(&[("Voice", 0, 0.9), ("Speech", 80, 0.9)], 0),
                ocr_line(&[("cut", 40, 0.9), ("edge", 100, 0.9)], 40),
            ]),
            read,
            area,
        );
        assert_eq!(texts(&page), ["Voice", "Speech", "cut"]);
        assert_eq!(
            Selection {
                page,
                ..Default::default()
            }
            .text(),
            "Voice Speech\ncut"
        );
    }

    #[test]
    fn lone_icon_glyphs_are_not_words() {
        let area = Rect {
            x: 0.0,
            y: 0.0,
            width: 400.0,
            height: 200.0,
        };
        let page = page(
            &result(vec![
                ocr_line(&[(">", 300, 0.97)], 0),
                ocr_line(&[("v", 300, 0.9)], 20),
                ocr_line(&[("x", 300, 0.6)], 40),
                // A down chevron read as a capital, shorter than the text.
                sized_line(&[("V", 300, 0.92)], 50, 9),
                ocr_line(&[("C", 300, 0.62)], 60),
                ocr_line(&[("7", 300, 0.6)], 70),
                ocr_line(&[("a", 300, 0.9)], 80),
                ocr_line(&[("B", 300, 0.9)], 100),
                sized_line(&[("y", 300, 0.99)], 102, 10),
                ocr_line(&[("à", 300, 0.99)], 104),
                ocr_line(&[("в", 300, 0.99)], 106),
                ocr_line(&[("13.7", 0, 0.9), ("×", 50, 0.54), ("s", 100, 0.6)], 120),
                ocr_line(&[("Text", 0, 0.9), ("recognition", 50, 0.9)], 140),
                // A speaker icon beside its label, and on a line of its own.
                ocr_line(
                    &[("))", 0, 0.78), ("English", 30, 0.95), ("voice", 90, 0.95)],
                    160,
                ),
                ocr_line(&[("))", 300, 0.71)], 170),
                ocr_line(&[("...", 300, 0.83)], 175),
                // Punctuation read confidently stays text.
                ocr_line(&[("f(g(x", 0, 0.95), ("))", 60, 0.95)], 180),
                ocr_line(&[("))", 300, 0.96)], 185),
                ocr_line(&[("(see", 0, 0.8), ("below)", 60, 0.8)], 190),
            ]),
            area,
            area,
        );
        assert_eq!(
            texts(&page),
            [
                "7",
                "a",
                "B",
                "y",
                "à",
                "в",
                "13.7",
                "×",
                "s",
                "Text",
                "recognition",
                "English",
                "voice",
                "f(g(x",
                "))",
                "))",
                "(see",
                "below)"
            ]
        );
    }

    #[test]
    fn the_reading_area_reaches_past_the_selection_within_the_screen() {
        let area = Rect {
            x: 10.0,
            y: 100.0,
            width: 200.0,
            height: 50.0,
        };
        assert_eq!(
            reading_area(area, 220.0, 400.0),
            Rect {
                x: 0.0,
                y: 68.0,
                width: 220.0,
                height: 114.0
            }
        );
    }
}
