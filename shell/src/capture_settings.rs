use super::{Message, SettingsApp};
use enzimos_shell::capture::{Audio, Change as Capture, Codec, Container, ImageFormat, Quality};
use enzimos_shell::i18n::tr;
use enzimos_shell::settings::Change;
use iced::widget::{Column, column};

fn change(change: Capture) -> Message {
    Message::Change(Change::Capture(change))
}

impl SettingsApp {
    pub(super) fn capture_image_rows(&self) -> Column<'_, Message> {
        let capture = &self.settings.capture;
        let format = capture.image_format;
        let mut screenshots = column![
            self.choice_setting(
                "capture/format",
                format.label(),
                ImageFormat::ALL
                    .iter()
                    .map(|format| (
                        format.label().to_owned(),
                        change(Capture::ImageFormat(*format))
                    ))
                    .collect()
            )
        ]
        .spacing(2);
        // Only the chosen format's own setting (lossless WebP has none), or
        // another's while a search reveals it, inert.
        let shown =
            |route: &str, own: ImageFormat| format == own || self.highlighted == Some(route);
        if shown("capture/jpeg_quality", ImageFormat::Jpeg) {
            screenshots = screenshots.push(self.dependent(format == ImageFormat::Jpeg, || {
                self.number_setting(
                    "capture/jpeg_quality",
                    capture.jpeg_quality.into(),
                    1,
                    100,
                    "",
                    |value| change(Capture::JpegQuality(value as u8)),
                )
            }));
        }
        if shown("capture/png_compression", ImageFormat::Png) {
            // Keep legacy numeric levels selectable alongside the named presets.
            let mut levels = vec![1u8, 6, 9];
            if !levels.contains(&capture.png_compression) {
                levels.push(capture.png_compression);
                levels.sort_unstable();
            }
            screenshots = screenshots.push(self.dependent(format == ImageFormat::Png, || {
                self.choice_setting(
                    "capture/png_compression",
                    png_level_label(capture.png_compression),
                    levels
                        .into_iter()
                        .map(|level| {
                            (
                                png_level_label(level),
                                change(Capture::PngCompression(level)),
                            )
                        })
                        .collect(),
                )
            }));
        }
        screenshots
            // A screenshot must go somewhere, so the last way cannot be turned off.
            .push(self.dependent(capture.save_screenshots, || {
                self.switch_setting("capture/copy", capture.copy_to_clipboard, |on| {
                    change(Capture::CopyToClipboard(on))
                })
            }))
            .push(self.dependent(capture.copy_to_clipboard, || {
                self.switch_setting("capture/save", capture.save_screenshots, |on| {
                    change(Capture::SaveScreenshots(on))
                })
            }))
            .push(
                self.switch_setting("capture/pointer", capture.show_pointer, |on| {
                    change(Capture::ShowPointer(on))
                }),
            )
    }
    pub(super) fn capture_recording_rows(&self) -> Column<'_, Message> {
        let capture = &self.settings.capture;
        let codecs = capture.container.codecs();
        column![
            self.choice_setting_with_note(
                "capture/container",
                capture.container.label(),
                Container::ALL
                    .iter()
                    .map(|container| (
                        container.label().to_owned(),
                        change(Capture::Container(*container))
                    ))
                    .collect(),
                match capture.container {
                    Container::Mp4 => tr("shell-record-mp4"),
                    Container::Mkv => tr("shell-record-mkv"),
                    Container::Webm => tr("shell-record-webm"),
                }
            ),
            self.choice_setting_with_note(
                "capture/codec",
                capture.codec.label(),
                Codec::ALL
                    .iter()
                    .filter(|codec| codecs.contains(codec))
                    .map(|codec| (codec.label().to_owned(), change(Capture::Codec(*codec))))
                    .collect(),
                match capture.codec {
                    Codec::H264 => tr("shell-record-h264"),
                    Codec::Hevc => tr("shell-record-hevc"),
                    Codec::Vp9 => tr("shell-record-vp9"),
                    Codec::Av1 => tr("shell-record-av1"),
                }
            ),
            self.choice_setting(
                "capture/framerate",
                enzimos_shell::tr!("shell-frames-a-second", "arg0" => enzimos_shell::i18n::argument(&(capture.framerate))),
                [24u8, 30, 60]
                    .into_iter()
                    .map(|rate| (
                        enzimos_shell::tr!("shell-frames-a-second", "arg0" => enzimos_shell::i18n::argument(&(rate))),
                        change(Capture::Framerate(rate))
                    ))
                    .collect()
            ),
            self.choice_setting_with_note(
                "capture/quality",
                capture.quality.label(),
                Quality::ALL
                    .iter()
                    .map(|quality| (
                        quality.label().to_owned(),
                        change(Capture::Quality(*quality))
                    ))
                    .collect(),
                match capture.quality {
                    Quality::Low => tr("shell-record-low"),
                    Quality::Standard => tr("shell-record-standard"),
                    Quality::High => tr("shell-record-high"),
                }
            ),
            self.choice_setting(
                "capture/audio",
                capture.audio.label(),
                Audio::ALL
                    .iter()
                    .map(|audio| (audio.label().to_owned(), change(Capture::Audio(*audio))))
                    .collect()
            ),
        ]
        .spacing(2)
    }
    pub(super) fn capture_page<'a>(&'a self, body: Column<'a, Message>) -> Column<'a, Message> {
        body.push(
            self.section_card_for("capture/format", self.capture_image_rows())
                .title(tr("shell-images"))
                .description(tr(if self.settings.capture.save_screenshots {
                    "shell-screenshot-save-description"
                } else {
                    "shell-screenshot-clipboard-description"
                }))
                .into_element(),
        )
        .push(
            self.section_card_for("capture/container", self.capture_recording_rows())
                .title(tr("shell-screen-recording"))
                .description(tr("shell-start-from-the-print-menu-or-press-ctrl-shift-alt-r-to-record-the-whole-scre"))
                .into_element(),
        )
    }
}

fn png_level_label(level: u8) -> String {
    match level {
        0..=3 => tr("shell-faster-saving").to_owned(),
        4..=7 => tr("shell-balanced").to_owned(),
        _ => tr("shell-smaller-files").to_owned(),
    }
}
