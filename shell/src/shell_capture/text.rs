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

/// Converts the service's result, whose boxes are in pixels of the
/// `area` crop, to overlay coordinates.
pub(crate) fn page(result: &enzui_ai::OcrPage, area: Rect) -> Page {
    let scale_x = area.width / result.width.max(1) as f32;
    let scale_y = area.height / result.height.max(1) as f32;
    let rect = |r: &enzui_ai::Rect| Rect {
        x: area.x + r.x as f32 * scale_x,
        y: area.y + r.y as f32 * scale_y,
        width: r.width as f32 * scale_x,
        height: r.height as f32 * scale_y,
    };
    let mut words = Vec::new();
    for (index, line) in result.lines.iter().enumerate() {
        if line.words.is_empty() {
            words.push(Word {
                text: line.text.clone(),
                rect: rect(&line.rect),
                line: index,
                block: line.block,
            });
        }
        for word in &line.words {
            words.push(Word {
                text: word.text.clone(),
                rect: rect(&word.rect),
                line: index,
                block: line.block,
            });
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
        let page = page(&result, area);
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
}
