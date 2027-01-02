use super::super::{Message as AppMessage, SettingsApp};
use super::gallery::GalleryEntry;
use super::preview::{Message, PreviewVisual, message, parse_color, preview_element};
use enzimos_shell::desktop_preferences::{
    DEFAULT_SCENE, WallpaperFit, WallpaperKind, bundled_counterpart, bundled_light,
};
use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use enzui_widgets::{
    button::{ButtonKind, ButtonSize, enz_button},
    clickable::{ClickableTokens, enz_clickable},
    color_picker::enz_color_picker,
    image::{EnzImageFit, enz_image, enz_image_handle},
    motion::cross_fade,
    responsive_grid::{CellFn, enz_responsive_grid_keyed},
    text::{TextAlign, enz_text},
    view_switcher::{SwitcherPage, enz_view_switcher},
};
use iced::{
    Element, Length,
    widget::{Space, column, container, responsive, row},
};

impl SettingsApp {
    pub(crate) fn wallpaper_settings(&self) -> Element<'_, AppMessage> {
        if !self.wallpaper.supported {
            return enz_text(tr(
                "shell-start-a-new-managed-desktop-to-use-wallpaper-controls-existing-desktops-are",
            ))
            .into_element();
        }
        let p = &self.settings.wallpaper;
        let enabled = !self.closing && !self.wallpaper.busy && !self.file_chooser.pending();
        let palette = self.tokens().palette;
        let kind = self
            .wallpaper
            .view_kind
            .unwrap_or_else(|| p.resolved().kind);
        let incoming = self.wallpaper.displayed(p);
        let outgoing = self
            .wallpaper
            .preview_previous
            .clone()
            .unwrap_or_else(|| incoming.clone());
        let incoming_handle = match &incoming {
            PreviewVisual::Image(path) => self.wallpaper.handle(path),
            _ => None,
        };
        let outgoing_handle = match &outgoing {
            PreviewVisual::Image(path) => self.wallpaper.handle(path),
            _ => None,
        };
        let slot = self.wallpaper.preview_slot;
        let warming = self
            .wallpaper
            .preview_warming
            .as_ref()
            .and_then(|(_, path)| self.wallpaper.handle(path));
        let preview = responsive(move |size| -> Element<'_, AppMessage> {
            let width = size.width.min(520.0);
            let height = width * 9.0 / 16.0;
            // Keep the last preview visible until the replacement texture reaches the GPU.
            let current = preview_element(
                incoming.clone(),
                incoming_handle.clone(),
                width,
                height,
                iced::Color::TRANSPARENT,
            );
            let previous = preview_element(
                outgoing.clone(),
                outgoing_handle.clone(),
                width,
                height,
                palette.surface_alt,
            );
            let picture = if slot {
                cross_fade(previous, current, true)
            } else {
                cross_fade(current, previous, false)
            };
            let mut layers = vec![
                container(picture)
                    .width(Length::Fill)
                    .align_x(iced::Alignment::Center)
                    .into(),
            ];
            if let Some(handle) = warming.clone() {
                layers.push(
                    iced::widget::image(handle)
                        .width(1)
                        .height(1)
                        .opacity(0.01_f32)
                        .into(),
                );
            }
            iced::widget::stack(layers).into()
        })
        .height(Length::Shrink);
        let preview: Element<'_, AppMessage> =
            enzui_widgets::file_drop::enz_file_drop_target_with_receipt(preview, |drop| {
                message(Message::Dropped(drop))
            })
            .enabled(enabled && self.wallpaper.native_drop.is_none())
            .copy_only(true)
            .key(("wallpaper-picture", self.wallpaper.gallery_generation))
            .into();
        let kinds = [
            WallpaperKind::Live,
            WallpaperKind::Image,
            WallpaperKind::Color,
        ];
        let source = container(
            self.mark_compact_setting(
                "wallpaper/source",
                enz_view_switcher(
                    vec![
                        SwitcherPage::new("live", tr("shell-live")).with_icon("sparkles"),
                        SwitcherPage::new("still", tr("shell-wallpaper-still")).with_icon("image"),
                        SwitcherPage::new("color", tr("shell-color")).with_icon("palette"),
                    ],
                    kinds.iter().position(|k| *k == kind).unwrap_or(0),
                    move |index| message(Message::Kind(kinds[index.min(2)])),
                )
                .aria_label(tr("shell-wallpaper-type"))
                .tab_id_prefix("wallpaper-kind")
                .into_element(),
            ),
        )
        .width(Length::Fill)
        .align_x(iced::Alignment::Center);
        let (name, detail) = self.wallpaper_caption(kind);
        let caption = column![
            enz_text(name)
                .size_px(self.text_px(15.0))
                .weight(iced::font::Weight::Semibold)
                .align(TextAlign::Center)
                .single_line_elided()
                .into_element(),
            enz_text(detail)
                .size_px(self.text_px(12.0))
                .align(TextAlign::Center)
                .muted_on(palette.background)
                .into_element(),
        ]
        .spacing(2)
        .width(Length::Fill)
        .align_x(iced::Alignment::Center);
        let mut body = column![preview, caption, source].spacing(14);
        if kind == WallpaperKind::Color {
            let mut picker =
                enz_color_picker(self.wallpaper.hsva, |value| message(Message::Picked(value)))
                    .label(tr("shell-background-color"))
                    .id_prefix("wallpaper-color")
                    .hex_text(self.wallpaper.color.clone())
                    .on_hex_input(|text| message(Message::Color(text)))
                    .plane_height(200.0)
                    .enabled(enabled);
            if parse_color(&self.wallpaper.color).is_none() {
                picker = picker.hex_error(tr("shell-use-followed-by-six-hexadecimal-digits"));
            }
            body = body.push(
                self.mark_setting(
                    "wallpaper/color",
                    container(
                        container(
                            column![
                                picker.into_element(),
                                row![
                                    Space::new().width(Length::Fill),
                                    enz_button(
                                        enzimos_shell::i18n::tr("shell-cancel"),
                                        message(Message::CancelColor)
                                    )
                                    .id("wallpaper-color-cancel".into())
                                    .kind(ButtonKind::Quiet)
                                    .enabled(enabled)
                                    .into_element(),
                                    enz_button(tr("shell-use-color"), message(Message::ApplyColor))
                                        .id("wallpaper-color-apply".into())
                                        .icon("check")
                                        .enabled(
                                            enabled && parse_color(&self.wallpaper.color).is_some()
                                        )
                                        .into_element(),
                                ]
                                .spacing(8),
                            ]
                            .spacing(12),
                        )
                        .width(Length::Fill.max(520.0)),
                    )
                    .width(Length::Fill)
                    .align_x(iced::Alignment::Center),
                ),
            );
        } else if kind == WallpaperKind::Live {
            body = body.push(self.mark_setting("wallpaper/live", self.live_gallery()));
            body = body.push(
                self.choice_setting(
                    "wallpaper/motion",
                    p.motion.label(),
                    enzimos_shell::desktop_preferences::WallpaperMotion::ALL
                        .into_iter()
                        .map(|m| (m.label().into(), message(Message::Motion(m))))
                        .collect(),
                ),
            );
            body = body.push(
                self.switch_setting("wallpaper/pause_idle", p.pause_idle, |pause| {
                    message(Message::PauseIdle(pause))
                }),
            );
            body = body.push(
                self.switch_setting("wallpaper/hide_clock", p.hide_clock, |hide| {
                    message(Message::HideClock(hide))
                }),
            );
            body = body.push(
                self.switch_setting("wallpaper/hide_date", p.hide_date, |hide| {
                    message(Message::HideDate(hide))
                }),
            );
        } else {
            body = body.push(self.mark_setting("wallpaper/still", self.still_gallery()));
            if p.fit == WallpaperFit::Fill
                && p.image
                    .as_deref()
                    .map(std::path::Path::new)
                    .is_some_and(enzimos_shell::desktop_preferences::has_desktop_pictures)
            {
                let chosen = |name: &str| p.image.as_deref().is_some_and(|s| s.ends_with(name));
                let note = if chosen("enzimos-lemons.webp") {
                    tr("shell-fruit-repeat").to_owned()
                } else if chosen("enzimos-tiles.webp") {
                    tr("shell-pattern-repeat").to_owned()
                } else {
                    let title = self
                        .wallpaper
                        .selected_still(p)
                        .map_or_else(|| self.wallpaper_caption(kind).0, |e| e.title.clone());
                    tr!("shell-picture-repeat", "arg0" => title)
                };
                body = body.push(self.switch_setting_noted(
                    "wallpaper/desktops",
                    p.different_desktops,
                    note,
                    |on| message(Message::DifferentDesktops(on)),
                ));
            }
        }
        if kind != WallpaperKind::Color && kind != WallpaperKind::Live {
            body = body.push(
                self.choice_setting(
                    "wallpaper/fit",
                    p.fit.label(),
                    WallpaperFit::ALL
                        .into_iter()
                        .map(|fit| (fit.label().into(), message(Message::Fit(fit))))
                        .collect(),
                ),
            );
        }
        body = body.push(self.lock_wallpaper_row());
        if let Some(error) = &self.wallpaper.status {
            body = body.push(enz_text(error).into_element()).push(
                enz_button(tr("shell-retry-background"), message(Message::Retry))
                    .id("wallpaper-retry".into())
                    .kind(ButtonKind::Secondary)
                    .icon("refresh-cw")
                    .enabled(enabled)
                    .into_element(),
            );
        }
        body.into()
    }

    /// What the preview shows, named under it so the current choice is
    /// obvious even before the galleries load.
    fn wallpaper_caption(&self, kind: WallpaperKind) -> (String, &'static str) {
        let shown = self.settings.wallpaper.resolved();
        match kind {
            WallpaperKind::Live | WallpaperKind::Default => {
                let id = shown.scene.as_deref().unwrap_or(DEFAULT_SCENE);
                let name = self
                    .wallpaper
                    .live
                    .iter()
                    .find(|scene| scene.id == id)
                    .map_or_else(
                        || default_scene_name(id).unwrap_or(id).to_owned(),
                        |scene| scene_name(scene).to_owned(),
                    );
                (name, tr("shell-live-wallpaper"))
            }
            WallpaperKind::Image => {
                let chosen = self.wallpaper.selected_still(&shown);
                let name = match chosen {
                    Some(entry) => entry.title.clone(),
                    None if shown.kind == WallpaperKind::Image => {
                        tr("shell-custom-image").to_owned()
                    }
                    None => tr("shell-choose-a-picture-below").to_owned(),
                };
                (name, tr("shell-still-wallpaper"))
            }
            WallpaperKind::Color => (self.wallpaper.color.to_uppercase(), tr("shell-solid-color")),
        }
    }

    fn still_tile<'a>(
        &'a self,
        entry: &'a GalleryEntry,
        selected: bool,
    ) -> (String, CellFn<'a, AppMessage>) {
        let source = std::path::Path::new(&entry.source);
        let mut thumbnail = entry.thumbnail.clone();
        let mut note = None;
        if entry.included
            && enzimos_shell::desktop_preferences::has_desktop_pictures(source)
            && let Some(stem) = source.file_stem().and_then(|s| s.to_str())
        {
            let tile = source
                .with_file_name("desktops")
                .join(format!("{stem}-tile.webp"));
            if tile.is_file() {
                thumbnail = tile.to_string_lossy().into_owned();
                note = Some(tr(match stem {
                    "enzimos-lemons" => "shell-fruit-next",
                    "enzimos-tiles" => "shell-pattern-next",
                    _ => "shell-picture-next",
                }));
            }
        }
        self.picture_tile(
            &entry.id,
            &entry.title,
            selected,
            note,
            move || enz_image(thumbnail.clone()),
            Message::SelectGallery(self.wallpaper.gallery_generation, entry.id.clone()),
        )
    }

    fn picture_tile<'a>(
        &'a self,
        id: &'a str,
        title: &'a str,
        selected: bool,
        note: Option<&'static str>,
        image: impl Fn() -> enzui_widgets::image::EnzImage + 'a,
        action: Message,
    ) -> (String, CellFn<'a, AppMessage>) {
        let palette = self.tokens().palette;
        let tokens = ClickableTokens {
            border: if selected {
                palette.accent
            } else {
                iced::Color::TRANSPARENT
            },
            ..ClickableTokens::from_palette(&palette)
        };
        (
            id.to_owned(),
            Box::new(move || {
                let image = image()
                    .radius(10.0)
                    .alt_text("")
                    .height(Length::Fixed(100.0))
                    .fit(EnzImageFit::Cover)
                    .placeholder_background(iced::Color::TRANSPARENT)
                    .into_element();
                enz_clickable(
                    column![
                        image,
                        container(
                            column![
                                enz_text(title)
                                    .size_px(self.text_px(12.0))
                                    .single_line_elided()
                                    .into_element()
                            ]
                            .extend(note.map(|text| {
                                enz_text(text)
                                    .size_px(self.text_px(11.0))
                                    .muted_on(palette.surface)
                                    .single_line_elided()
                                    .into_element()
                            }))
                            .spacing(1)
                        )
                        .padding(iced::Padding::ZERO.left(4).right(4)),
                    ]
                    .spacing(5),
                    message(action.clone()),
                )
                .id(format!("wallpaper-gallery-{id}").into())
                .aria_label(tr!("shell-use-wallpaper", "arg0" => title.to_owned()))
                .tokens(tokens)
                // Keep border width constant so selection changes cannot reflow the grid.
                .padding(4)
                .radius(14.0)
                .border_width(2.0)
                .width(Length::Fill)
                // Keep tiles in Tab order during import; generation guards reject stale choices.
                .enabled(!self.closing && !self.file_chooser.pending())
                .into_element()
            }) as CellFn<'a, AppMessage>,
        )
    }

    /// A still with a light and a dark file shows only the one for the
    /// current appearance.
    fn shows_variant(&self, entry: &GalleryEntry) -> bool {
        let source = std::path::Path::new(&entry.source);
        bundled_light(source) == self.settings.light
            || bundled_counterpart(source).is_none_or(|other| {
                !self
                    .wallpaper
                    .gallery
                    .entries
                    .iter()
                    .any(|seen| seen.included && std::path::Path::new(&seen.source) == other)
            })
    }

    fn section_heading(&self, title: &'static str, note: &'static str) -> Element<'_, AppMessage> {
        let palette = self.tokens().palette;
        column![
            enz_text(title).size_px(self.text_px(16.0)).into_element(),
            enz_text(note)
                .size_px(self.text_px(12.0))
                .muted_on(palette.background)
                .into_element(),
        ]
        .spacing(2)
        .into()
    }

    fn still_grid<'a>(
        &self,
        cells: Vec<(String, CellFn<'a, AppMessage>)>,
    ) -> Element<'a, AppMessage> {
        enz_responsive_grid_keyed(cells)
            .columns_compact(2)
            .columns_narrow(2)
            .columns_medium(3)
            .columns_wide(3)
            .into_element()
    }

    /// Pictures that come with enzimOS, then the user's own from
    /// Pictures/Wallpapers or any file they choose.
    fn still_gallery(&self) -> Element<'_, AppMessage> {
        let palette = self.tokens().palette;
        let entries = &self.wallpaper.gallery.entries;
        let wallpaper = &self.settings.wallpaper;
        let selected = self.wallpaper.selected_still(wallpaper);
        let mut body = column![].spacing(10);
        let included: Vec<_> = entries
            .iter()
            .filter(|entry| entry.included && self.shows_variant(entry))
            .map(|entry| self.still_tile(entry, selected.is_some_and(|shown| shown.id == entry.id)))
            .collect();
        if !included.is_empty() {
            body = body
                .push(self.section_heading(
                    tr("shell-included-wallpapers"),
                    tr("shell-designed-for-enzimos"),
                ))
                .push(self.still_grid(included))
                .push(Space::new().height(6));
        }
        let choosable = self
            .wallpaper
            .can_choose_source(self.closing, self.file_chooser.pending());
        let header = row![
            container(
                self.section_heading(tr("shell-your-pictures"), tr("shell-pictures-wallpapers"),)
            )
            .width(Length::Fill),
            enz_button(
                if self.wallpaper.gallery_loading {
                    tr("shell-loading")
                } else {
                    tr("shell-refresh")
                },
                message(Message::RefreshGallery)
            )
            .id("wallpaper-gallery-refresh".into())
            .kind(ButtonKind::Quiet)
            .icon("refresh-cw")
            .size(ButtonSize::Sm)
            // Browsing remains enabled during import; handlers reject re-entry.
            .enabled(choosable && !self.wallpaper.gallery_loading)
            .into_element(),
            enz_button(tr("shell-choose-file"), message(Message::Browse))
                .id("wallpaper-choose-file".into())
                .kind(ButtonKind::Quiet)
                .icon("folder-open")
                .size(ButtonSize::Sm)
                .enabled(choosable)
                .into_element(),
        ]
        .spacing(6)
        .align_y(iced::Alignment::Center);
        body = body.push(header);
        let mut own: Vec<_> = entries
            .iter()
            .filter(|entry| !entry.included)
            .map(|entry| self.still_tile(entry, selected.is_some_and(|shown| shown.id == entry.id)))
            .collect();
        if wallpaper.kind == WallpaperKind::Image
            && selected.is_none()
            && let Some(path) = wallpaper.image.as_deref()
            && let Some(handle) = self.wallpaper.handle(path)
        {
            own.insert(
                0,
                self.picture_tile(
                    "current",
                    tr("shell-custom-image"),
                    true,
                    None,
                    move || enz_image_handle(handle.clone()),
                    Message::Kind(WallpaperKind::Image),
                ),
            );
        }
        if own.is_empty() {
            body = body.push(
                enz_text(if self.wallpaper.gallery_loading {
                    tr("shell-loading-local-wallpapers")
                } else {
                    tr("shell-add-png-jpeg-or-webp-images-to-pictures-wallpapers-then-refresh")
                })
                .muted_on(palette.background)
                .into_element(),
            );
        } else {
            body = body.push(self.still_grid(own));
        }
        if self.wallpaper.gallery.truncated || self.wallpaper.gallery.skipped > 0 {
            body = body.push(
                enz_text(tr!("shell-showing-up-to-48-wallpapers-unreadable-or-unsupported-images-skipped", "arg0" => format!("{:}", self.wallpaper.gallery.skipped)))
                .size_px(self.text_px(12.0))
                .muted_on(palette.background)
                .into_element(),
            );
        }
        if let Some(error) = &self.wallpaper.gallery_error {
            body = body.push(enz_text(error).into_element());
        }
        body.into()
    }

    /// The lock screen's picture, also offered under Date & Time, so the two
    /// backgrounds are chosen in one place.
    fn lock_wallpaper_row(&self) -> Element<'_, AppMessage> {
        let custom = self.settings.session.lock_clock.background.is_some();
        let live = self.controls_live();
        self.mark_setting(
            "wallpaper/lock",
            crate::settings_app::settings_row(tr("shell-lock-screen"))
                .subtitle(if custom {
                    tr("shell-custom-image")
                } else {
                    tr("shell-follow-desktop-wallpaper")
                })
                .icon("lock")
                .control(
                    row![
                        enz_button(
                            tr("shell-desktop"),
                            AppMessage::Change(enzimos_shell::settings::Change::Session(
                                enzimos_shell::session_preferences::SessionChange::LockBackground(
                                    None
                                ),
                            ))
                        )
                        .id("wallpaper-lock-desktop".into())
                        .kind(ButtonKind::Plain)
                        .size(ButtonSize::Sm)
                        .enabled(live && custom)
                        .into_element(),
                        enz_button(tr("shell-image-2"), AppMessage::LockBackgroundChoose)
                            .id("wallpaper-lock-image".into())
                            .kind(ButtonKind::Secondary)
                            .size(ButtonSize::Sm)
                            .enabled(live && !self.wallpaper.pending())
                            .into_element(),
                    ]
                    .spacing(6),
                )
                .into_element(),
        )
    }

    fn live_gallery(&self) -> Element<'_, AppMessage> {
        let palette = self.tokens().palette;
        let shown = self.settings.wallpaper.resolved();
        let chosen = shown.scene.as_deref();
        let header = column![
            enz_text(tr("shell-live-wallpapers"))
                .size_px(self.text_px(16.0))
                .into_element(),
            enz_text(tr("shell-moving-scenes-rendered-on-the-gpu"))
                .size_px(self.text_px(12.0))
                .muted_on(palette.background)
                .into_element(),
        ]
        .spacing(2);
        let cells: Vec<(String, CellFn<'_, AppMessage>)> = self
            .wallpaper
            .live
            .iter()
            .filter(|scene| scene.id == DEFAULT_SCENE)
            .chain(self.wallpaper.live.iter().filter(|scene| scene.id != DEFAULT_SCENE))
            .map(|scene| {
                let selected = shown.kind == WallpaperKind::Live && chosen == Some(scene.id.as_str());
                let tokens = ClickableTokens {
                    border: if selected { palette.accent } else { iced::Color::TRANSPARENT },
                    ..ClickableTokens::from_palette(&palette)
                };
                let traits = match (scene.animated, scene.parallax) {
                    (true, true) => enzimos_shell::i18n::tr("shell-animated-parallax"),
                    (true, false) => tr("shell-animated"),
                    (false, true) => tr("shell-no-motion-parallax"),
                    (false, false) => tr("shell-no-motion"),
                };
                (
                    scene.id.clone(),
                    Box::new(move || {
                        let picture: Element<'_, AppMessage> = match &scene.preview {
                            Some(path) => enz_image(path.clone())
                                .radius(10.0)
                                .alt_text("")
                                .height(Length::Fixed(100.0))
                                .fit(EnzImageFit::Cover)
                                .placeholder_background(iced::Color::TRANSPARENT)
                                .into_element(),
                            None => container(Space::new()).height(100.0).width(Length::Fill).into(),
                        };
                        enz_clickable(
                            column![
                                picture,
                                container(
                                    column![
                                        enz_text(scene_name(scene)).size_px(self.text_px(12.0)).single_line_elided().into_element(),
                                        enz_text(traits)
                                            .size_px(self.text_px(11.0))
                                            .muted_on(palette.surface)
                                            .single_line_elided()
                                            .into_element(),
                                    ]
                                    .spacing(1),
                                )
                                .padding(iced::Padding::ZERO.left(4).right(4)),
                            ]
                            .spacing(5),
                            message(Message::SelectLive(scene.id.clone())),
                        )
                        .id(format!("wallpaper-live-{}", scene.id).into())
                        .aria_label(tr!("shell-use-live-wallpaper", "arg0" => scene_name(scene).to_owned(), "arg1" => scene.description.clone()))
                        .tokens(tokens)
                        .padding(4)
                        .radius(14.0)
                        .border_width(2.0)
                        .width(Length::Fill)
                        .enabled(!self.closing && !self.wallpaper.busy)
                        .into_element()
                    }) as CellFn<'_, AppMessage>,
                )
            })
            .collect();
        let mut body = column![header].spacing(10);
        if cells.is_empty() {
            body = body.push(
                enz_text(
                    match (&self.wallpaper.live_error, self.wallpaper.live_loading) {
                        (Some(error), _) => error.as_str(),
                        (None, true) => tr("shell-loading-live-wallpapers"),
                        (None, false) => {
                            tr("shell-no-live-wallpapers-are-installed-with-this-desktop")
                        }
                    },
                )
                .muted_on(palette.background)
                .into_element(),
            );
        } else {
            body = body.push(
                enz_responsive_grid_keyed(cells)
                    .columns_compact(2)
                    .columns_narrow(2)
                    .columns_medium(3)
                    .columns_wide(3)
                    .into_element(),
            );
        }
        body.into()
    }
}

/// Display titles for scenes whose names overlap wallpaper categories.
fn default_scene_name(id: &str) -> Option<&'static str> {
    (id == DEFAULT_SCENE).then_some("Lumen")
}

fn scene_name(scene: &super::gallery::LiveScene) -> &str {
    default_scene_name(&scene.id).unwrap_or(&scene.name)
}
