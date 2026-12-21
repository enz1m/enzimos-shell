//! Welcome's pages: one topic each, centred in the window.

use super::*;
use enzui_widgets::responsive_grid::{CellFn, enz_responsive_grid};
use iced::widget::{Space, column, container, row, sensor};

/// Welcome's steps, in order. Disk unlock is added only when available.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Page {
    Screen,
    Layout,
    BarDock,
    Mode,
    Colours,
    Windows,
    Keyboard,
    Ai,
    DiskUnlock,
}

impl Page {
    pub(super) const ALL: [Self; 9] = [
        Self::Screen,
        Self::Layout,
        Self::BarDock,
        Self::Mode,
        Self::Colours,
        Self::Windows,
        Self::Keyboard,
        Self::Ai,
        Self::DiskUnlock,
    ];

    pub(super) fn at(index: usize) -> Self {
        Self::ALL[index.min(Self::ALL.len() - 1)]
    }

    fn heading(self) -> (&'static str, &'static str) {
        match self {
            Self::Screen => ("welcome-title", "welcome-screen-subtitle"),
            Self::Layout => ("welcome-layout-title", "welcome-layout-subtitle"),
            Self::BarDock => ("welcome-bar-title", "welcome-bar-subtitle"),
            Self::Mode => ("welcome-mode-title", "welcome-mode-subtitle"),
            Self::Colours => ("welcome-colours-title", "welcome-colours-subtitle"),
            Self::Windows => ("welcome-windows-title", "welcome-windows-subtitle"),
            Self::Keyboard => ("welcome-keyboard-title", "welcome-keyboard-subtitle"),
            Self::Ai => ("welcome-ai-title", "welcome-ai-subtitle"),
            Self::DiskUnlock => ("welcome-tpm-title", "welcome-tpm-subtitle"),
        }
    }
}

/// Text with keyboard shortcuts drawn as keycaps, wrapping like a sentence.
pub(super) fn sentence_with_keys<'a>(
    parts: Vec<Result<String, Vec<String>>>,
    centred: bool,
) -> Element<'a, Message> {
    let mut line = row![].spacing(4).align_y(Alignment::Center);
    let mut parts = parts.into_iter().peekable();
    while let Some(part) = parts.next() {
        match part {
            Ok(text) => {
                for word in text.split_whitespace() {
                    line = line.push(
                        enz_text(word.to_owned())
                            .tone(TextTone::Muted)
                            .into_element(),
                    );
                }
            }
            Err(caps) => {
                let badge = caps.join(" + ");
                let mut keys = row![
                    row(caps
                        .into_iter()
                        .map(|key| enz_key_badge(key).into_element()))
                    .spacing(3)
                    .align_y(Alignment::Center)
                ]
                .spacing(1)
                .align_y(Alignment::Center);
                // Punctuation right after the keys stays on their line, unspaced.
                if let Some(Ok(next)) = parts.peek_mut()
                    && next.starts_with(|c: char| !c.is_whitespace())
                {
                    let split = next.find(char::is_whitespace).unwrap_or(next.len());
                    let tail = next.split_off(split);
                    keys = keys.push(
                        enz_text(std::mem::replace(next, tail))
                            .tone(TextTone::Muted)
                            .into_element(),
                    );
                }
                line = line.push(SemanticsContainer::leaf(
                    keys,
                    Semantics::new(Role::Label).label(badge),
                ));
            }
        }
    }
    let wrapped = line.wrap().vertical_spacing(6);
    if centred {
        container(wrapped.align_x(Alignment::Center))
            .center_x(Length::Fill)
            .into()
    } else {
        wrapped.into()
    }
}

/// Splits a message around its `{ $shortcut }` placeholder.
fn around_shortcut(message: &str) -> (String, String) {
    const MARK: &str = "\u{1}";
    let text = message.replace("\u{2068}", "").replace("\u{2069}", "");
    match text.split_once(MARK) {
        Some((before, after)) => (before.to_owned(), after.to_owned()),
        None => (text, String::new()),
    }
}

impl Welcome {
    pub(super) fn pages(&self) -> usize {
        self.wizard.steps()
    }

    pub(super) fn page(&self) -> Page {
        Page::at(self.wizard.current())
    }

    /// Supported scale stops and the index of the current scale.
    pub(super) fn scale_options(&self) -> Option<(Vec<f64>, usize)> {
        let (mode, current) = self
            .displays
            .as_ref()
            .filter(|displays| displays.supported)
            .and_then(|displays| displays.outputs.iter().find(|output| output.enabled))
            .and_then(|output| Some((output.current_mode()?, output.scale)))?;
        let stops = welcome::scale_stops(mode, current);
        let index = welcome::nearest_stop(&stops, current);
        Some((stops, index))
    }

    /// Text with one shortcut: `key` must take a `shortcut` argument.
    pub(super) fn with_shortcut(
        &self,
        key: &'static str,
        chord: &str,
        centred: bool,
    ) -> Element<'_, Message> {
        let (before, after) = around_shortcut(&tr!(key, "shortcut" => "\u{1}".to_owned()));
        sentence_with_keys(
            vec![Ok(before), Err(self.key_labels.caps(chord)), Ok(after)],
            centred,
        )
    }

    pub(super) fn view(&self) -> Element<'_, Message> {
        enz_app_shell(move || {
            if let Some(card) = self.tutorial {
                self.tutorial_body(card)
            } else {
                self.body()
            }
        })
        .layout(ShellLayout::TitlebarContent)
        .titlebar(move || {
            let progress = match self.tutorial {
                Some(card) => self.dots(card, super::tutorial::CARDS),
                None => self.dots(self.wizard.current(), self.pages()),
            };
            enz_title_bar()
                .center(progress)
                .show_close(false)
                .id("welcome-titlebar")
                .into_element()
        })
        .into_element()
    }

    /// Progress as a row of dots, the current one stretched, and "3 of 9".
    fn dots(&self, current: usize, total: usize) -> Element<'_, Message> {
        let palette = self.themes.theme().palette.clone();
        let mut dots = row![].spacing(6).align_y(Alignment::Center);
        for index in 0..total {
            let color = if index <= current {
                palette.accent
            } else {
                palette.text_muted.scale_alpha(0.35)
            };
            dots = dots.push(
                container(
                    Space::new()
                        .width(if index == current { 18.0 } else { 6.0 })
                        .height(6.0),
                )
                .style(move |_| container::Style {
                    background: Some(color.into()),
                    border: iced::Border {
                        radius: 3.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
            );
        }
        let label = enzui_core::localized!(
            "enzui-wizard-step",
            "current" => (current + 1).to_string(),
            "total" => total.to_string()
        );
        SemanticsContainer::leaf(
            row![
                dots,
                enz_text(tr!("welcome-step-of",
                    "current" => (current + 1).to_string(),
                    "total" => total.to_string()))
                .size(TextSize::Footnote)
                .tone(TextTone::Muted)
                .into_element(),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
            Semantics::new(Role::Label).label(label),
        )
        .into()
    }

    /// Centres `content` when it fits and scrolls it when the window is too
    /// small; reports both heights so the choice follows the real layout.
    pub(super) fn fitted<'a>(
        &'a self,
        key: usize,
        content: Element<'a, Message>,
    ) -> Element<'a, Message> {
        let probe = sensor(content)
            .key(key)
            .on_show(Message::Fit)
            .on_resize(Message::Fit);
        let sized = container(
            container(probe).width(Length::Fill.max(enzui_theme::text_scale::ui_px(640.0))),
        )
        .center_x(Length::Fill);
        // Content squeezed to the window measures exactly as tall as it, so an
        // equal height counts as too tall.
        let fits = self.content_height + 0.5 < self.viewport || self.viewport <= 0.0;
        let body: Element<'a, Message> = if fits {
            sized.height(Length::Fill).align_y(Alignment::Center).into()
        } else {
            enz_scroll_view(sized).height(Length::Fill).into_element()
        };
        sensor(container(body).height(Length::Fill))
            .key(key)
            .on_show(Message::Viewport)
            .on_resize(Message::Viewport)
            .into()
    }

    fn body(&self) -> Element<'_, Message> {
        let spacing = self.themes.theme().spacing;
        let current = self.wizard.current();
        let page = match self.page() {
            Page::Screen => self.screen_page(),
            Page::Layout => self.layout_page(),
            Page::BarDock => self.bar_page(),
            Page::Mode => self.mode_page(),
            Page::Colours => self.colours_page(),
            Page::Windows => self.windows_page(),
            Page::Keyboard => self.keyboard_page(),
            Page::Ai => self.ai_page(),
            Page::DiskUnlock => self.disk_unlock.as_ref().map_or_else(
                || Space::new().into(),
                |setup| setup.view(self.live()).map(Message::DiskUnlock),
            ),
        };
        let content = column![self.heading(), page].spacing(28);
        let mut stack = column![self.fitted(current, content.into())].spacing(spacing.space4);
        if let Some(error) = &self.error {
            let mut banner = enz_banner(error.clone()).tone(BannerTone::Danger);
            if self.record_failed {
                banner = banner
                    .action_text(tr("welcome-close-anyway"))
                    .on_action(Message::CloseAnyway);
            }
            stack = stack.push(banner);
        }
        let wizard = column![
            fade_on_change(current, stack.height(Length::Fill)),
            self.footer(),
        ]
        .spacing(16);
        container(container(wizard).width(Length::Fill.max(enzui_theme::text_scale::ui_px(880.0))))
            .center_x(Length::Fill)
            .padding(spacing.space6)
            .height(Length::Fill)
            .into()
    }

    fn footer(&self) -> Element<'_, Message> {
        let (label, event) = if self.wizard.is_last() {
            (
                enzui_core::localized!("enzui-wizard-finish"),
                WizardEvent::Finish,
            )
        } else {
            (
                enzui_core::localized!("enzui-wizard-next"),
                WizardEvent::Next,
            )
        };
        row![
            enz_button(tr("welcome-skip"), Message::Wizard(WizardEvent::Cancel))
                .kind(ButtonKind::Quiet)
                .id("welcome-cancel".into()),
            Space::new().width(Length::Fill),
            enz_button(
                enzui_core::localized!("enzui-wizard-back"),
                Message::Wizard(WizardEvent::Back),
            )
            .kind(ButtonKind::Secondary)
            .id("welcome-back".into())
            .enabled(self.wizard.can_go_back()),
            enz_button(label, Message::Wizard(event))
                .kind(ButtonKind::Accent)
                .id("welcome-forward".into())
                .enabled(
                    self.live()
                        && self.scale.is_none()
                        && !self.adding
                        && !(self.wizard.is_last() && self.ai && self.plan_loading)
                        && !(self.wizard.is_last()
                            && self
                                .disk_unlock
                                .as_ref()
                                .is_some_and(|setup| !setup.ready()))
                ),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    }

    fn heading(&self) -> Element<'_, Message> {
        let (title, subtitle) = self.page().heading();
        let mut heading = column![].spacing(6).align_x(Alignment::Center);
        if self.page() == Page::Screen {
            heading = heading.push(enzimos_shell::brand::mark(56.0).into_element());
            heading = heading.push(Space::new().height(4.0));
        }
        heading = heading
            .push(
                enz_text(tr(title))
                    .size(TextSize::Title1)
                    .align(TextAlign::Center)
                    .into_element(),
            )
            .push(
                enz_text(tr(subtitle))
                    .tone(TextTone::Muted)
                    .wrap(true)
                    .align(TextAlign::Center)
                    .into_element(),
            );
        container(heading).center_x(Length::Fill).into()
    }

    fn label(key: &'static str) -> Element<'static, Message> {
        enz_text(tr(key)).size(TextSize::Headline).into_element()
    }

    fn group<'a>(rows: Vec<Element<'a, Message>>) -> Element<'a, Message> {
        enzui_widgets::preferences_group::enz_preferences_group(column(rows).spacing(0))
            .bordered(true)
            .into_element()
    }

    // ---------- Screen and text ----------

    fn screen_page(&self) -> Element<'_, Message> {
        column![
            column![Self::label("welcome-scale"), self.scale_slider()].spacing(10),
            column![Self::label("welcome-text-size"), self.text_size_setting()].spacing(10),
            Self::group(vec![
                enz_preferences_row(tr("shell-rounded-screen-corners"))
                    .subtitle(tr("shell-welcome-screen-corners"))
                    .icon("square-round-corner")
                    .switch(self.settings.compositor.rounded_screen_corners, |on| {
                        Message::Change(Change::Display(
                            enzimos_shell::desktop_preferences::DisplayChange::RoundedCorners(on),
                        ))
                    })
                    .enabled(self.live())
                    .id_prefix("welcome-rounded-corners")
                    .into_element(),
            ]),
        ]
        .spacing(24)
        .into()
    }

    /// The screen scale as a slider that stops only at supported scales. A
    /// drag applies its final stop; keys apply each stop.
    fn scale_slider(&self) -> Element<'_, Message> {
        let Some((stops, current)) = self.scale_options() else {
            return enz_text(tr("welcome-scale-unavailable"))
                .tone(TextTone::Muted)
                .wrap(true)
                .into_element();
        };
        if stops.len() < 2 {
            return enz_text(tr!("welcome-scale-only",
                "scale" => format!("{:.0}%", stops.first().copied().unwrap_or(1.0) * 100.0)))
            .tone(TextTone::Muted)
            .wrap(true)
            .into_element();
        }
        let shown = self.scale_drag.unwrap_or(current).min(stops.len() - 1);
        let percent = |index: usize| format!("{:.0}%", stops[index] * 100.0);
        let labels = stops.clone();
        let slider = enz_slider(
            0.0..=(stops.len() - 1) as f32,
            shown as f32,
            Message::ScaleSlide,
        )
        .step(1.0)
        .step_marks(true)
        .on_drag_start(Message::ScaleDragStart)
        .on_release(Message::ScaleRelease)
        .aria_label(tr("welcome-scale"))
        .value_format(move |value| {
            format!(
                "{:.0}%",
                labels[(value.round() as usize).min(labels.len() - 1)] * 100.0
            )
        })
        .id_prefix("welcome-scale")
        .enabled(self.live() && self.scale.is_none());
        let mut body = column![
            row![
                container(slider).width(Length::Fill),
                enz_text(percent(shown))
                    .weight_rung(enzui_theme::WeightRung::Semibold)
                    .width(52.0)
                    .align(TextAlign::End)
                    .into_element(),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
            row![
                enz_text(tr("welcome-scale-smaller"))
                    .size(TextSize::Footnote)
                    .tone(TextTone::Muted)
                    .into_element(),
                Space::new().width(Length::Fill),
                enz_text(tr("welcome-scale-larger"))
                    .size(TextSize::Footnote)
                    .tone(TextTone::Muted)
                    .into_element(),
                Space::new().width(64.0),
            ],
        ]
        .spacing(2);
        if let Some(pending) = &self.scale {
            body = body.push(Space::new().height(8.0));
            body = body.push(self.scale_confirmation(pending));
        }
        body.into()
    }

    // ---------- Layout ----------

    fn layout_page(&self) -> Element<'_, Message> {
        let palette = self.themes.theme().palette.clone();
        let current = self.settings.shell_style;
        let settings = &self.settings;
        let cards = [ShellStyle::Frame, ShellStyle::Islands].map(|style| {
            let description = match style {
                ShellStyle::Frame => tr("shell-a-continuous-edge-with-joined-panels"),
                ShellStyle::Islands => tr("shell-floating-pills-separate-or-connected"),
            };
            self.card(
                format!("welcome-style-{}", style.key()),
                style.label().to_owned(),
                style == current,
                column![
                    Self::picture(
                        scene::desktop(settings, &palette, style, false, false),
                        190.0
                    ),
                    Self::caption(style.label(), description),
                ]
                .spacing(8)
                .into(),
                Message::Change(Change::ShellStyle(style)),
            )
        });
        let option = match current {
            ShellStyle::Islands => enz_preferences_row(tr("welcome-connected-islands"))
                .subtitle(tr("welcome-connected-islands-description"))
                .icon("link")
                .switch(self.settings.islands.joined_bar, |joined| {
                    Message::Change(Change::IslandsJoinedBar(joined))
                })
                .enabled(self.live())
                .id_prefix("welcome-joined-bar")
                .into_element(),
            ShellStyle::Frame => self.frame_width_row(),
        };
        column![Self::level(cards), Self::group(vec![option])]
            .spacing(16)
            .into()
    }

    fn frame_width_row(&self) -> Element<'_, Message> {
        let (min, max) = Metric::Frame.bounds();
        let width = self.settings.metrics.get(Metric::Frame);
        let slider = enz_slider(
            f32::from(min)..=f32::from(max),
            f32::from(width),
            |position| {
                Message::Change(Change::Metric(
                    Metric::Frame,
                    welcome::frame_width(position),
                ))
            },
        )
        .step(f32::from(welcome::FRAME_WIDTH_STEP))
        .step_marks(false)
        .aria_label(tr("shell-frame-width"))
        .value_format(|value| format!("{value:.0} px"))
        .id_prefix("welcome-frame-width")
        .enabled(self.live());
        enz_preferences_row(tr("shell-frame-width"))
            .subtitle(tr("welcome-frame-width-description"))
            .icon("frame")
            .control(
                row![
                    container(slider).width(190.0),
                    enz_text(format!("{width} px"))
                        .tone(TextTone::Muted)
                        .width(44.0)
                        .align(TextAlign::End)
                        .into_element(),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .enabled(self.live())
            .into_element()
    }

    // ---------- Bar and Dock ----------

    fn bar_page(&self) -> Element<'_, Message> {
        let palette = self.themes.theme().palette.clone();
        let cards = BarEdge::ALL.map(|edge| {
            let mut settings = self.settings.clone();
            settings.bar = edge;
            let tiled = settings.tiling.unwrap_or(false);
            self.card(
                format!(
                    "welcome-bar-{}",
                    if edge == BarEdge::Top {
                        "top"
                    } else {
                        "bottom"
                    }
                ),
                edge.label().to_owned(),
                self.settings.bar == edge,
                column![
                    Self::picture(
                        scene::desktop(&settings, &palette, settings.shell_style, tiled, false),
                        190.0,
                    ),
                    enz_text(edge.label())
                        .weight_rung(enzui_theme::WeightRung::Semibold)
                        .full_width()
                        .align(TextAlign::Center)
                        .into_element(),
                ]
                .spacing(8)
                .into(),
                Message::Change(Change::Bar(edge)),
            )
        });
        let shown = self.dock.is_some_and(|dock| dock.shown);
        let dock = enz_preferences_row(tr("welcome-show-dock"))
            .subtitle(tr("welcome-dock-description"))
            .icon("panel-left")
            .switch(shown, Message::ShowDock)
            .enabled(
                self.live()
                    && self.dock.is_some()
                    && !self.dock_writing
                    && (shown || runtime_available() || self.capture_fixture),
            )
            .id_prefix("welcome-dock")
            .into_element();
        column![Self::level(cards), Self::group(vec![dock])]
            .spacing(16)
            .into()
    }

    // ---------- Light or dark ----------

    fn mode_page(&self) -> Element<'_, Message> {
        let choices = self.current_choices();
        let dark = self.mode() == EnzThemeMode::Dark;
        let modes = [false, true].map(|is_dark| {
            let mode = if is_dark {
                EnzThemeMode::Dark
            } else {
                EnzThemeMode::Light
            };
            let label = tr(if is_dark {
                "welcome-dark"
            } else {
                "welcome-light"
            });
            self.card(
                format!("welcome-mode-{}", if is_dark { "dark" } else { "light" }),
                label.to_owned(),
                dark == is_dark,
                column![
                    Self::picture(theme_preview::card(choices, mode, mode), 150.0),
                    enz_text(label)
                        .weight_rung(enzui_theme::WeightRung::Semibold)
                        .into_element(),
                ]
                .spacing(10)
                .align_x(Alignment::Center)
                .into(),
                Message::Dark(is_dark),
            )
        });
        row(modes).spacing(12).into()
    }

    // ---------- Colours ----------

    fn colours_page(&self) -> Element<'_, Message> {
        let choices = self.current_choices();
        let mut swatches = row![].spacing(11).align_y(Alignment::Center);
        for (name, hex) in PRESETS {
            let color = theme_palette::rgb(hex);
            let seed = if hex == 0x0a84ff {
                Seed::Default
            } else {
                Seed::Color(color)
            };
            let selected = choices.scheme.seed == seed
                || (hex == 0x0a84ff && choices.scheme.seed == Seed::Color(color));
            swatches = swatches.push(
                enz_color_swatch(
                    color,
                    Message::Choose(Choices {
                        scheme: Scheme {
                            seed,
                            ..choices.scheme
                        },
                        ..choices
                    }),
                )
                .size(32.0)
                .radius(16.0)
                .selected(selected)
                .aria_label(name)
                .id_prefix(format!("welcome-accent-{}", name.to_lowercase()))
                .enabled(self.live())
                .into_element(),
            );
        }
        let mode = self.mode();
        // Larger names need a wider card than four in a narrow window leave.
        let in_narrow = if enzui_theme::text_scale::effective().apply_px(1.0) > 1.15 {
            2
        } else {
            Style::ALL.len()
        };
        let styles = Style::ALL
            .map(|style| {
                Box::new(move || {
                    let scheme = Scheme {
                        style,
                        ..choices.scheme
                    };
                    self.card(
                        format!("welcome-tone-{}", style.id_str()),
                        tr!("shell-style-2", "arg0" => style.label().to_owned()),
                        choices.scheme.style == style,
                        column![
                            Self::picture(
                                theme_preview::tile(scheme, mode, choices.corners.rungs()[3]),
                                theme_preview::TILE_HEIGHT * 0.75,
                            ),
                            enz_text(style.label())
                                .weight_rung(enzui_theme::WeightRung::Semibold)
                                .into_element(),
                        ]
                        .spacing(6)
                        .align_x(Alignment::Center)
                        .into(),
                        Message::Choose(Choices { scheme, ..choices }),
                    )
                }) as CellFn<'_, Message>
            })
            .into();
        let styles = enz_responsive_grid(styles)
            .columns_wide(Style::ALL.len())
            .columns_medium(Style::ALL.len())
            .columns_narrow(Style::ALL.len())
            .columns_compact(in_narrow)
            .into_element();
        let description = match choices.scheme.style {
            Style::Neutral => {
                tr("shell-quiet-grey-surfaces-the-colour-marks-buttons-selection-and-focus")
            }
            Style::Tinted => tr("shell-surfaces-and-lines-take-a-soft-wash-of-the-colour"),
            Style::Vibrant => tr("shell-rich-colourful-surfaces-and-a-saturated-accent"),
            Style::Contrast => {
                tr("shell-deeper-surfaces-brighter-text-and-stronger-lines-in-the-colour")
            }
        };
        column![
            column![
                Self::label("welcome-accent"),
                container(swatches.wrap()).center_x(Length::Fill),
            ]
            .spacing(12),
            column![
                Self::label("welcome-tone"),
                styles,
                enz_text(description)
                    .tone(TextTone::Muted)
                    .wrap(true)
                    .into_element(),
            ]
            .spacing(10),
        ]
        .spacing(28)
        .into()
    }

    // ---------- Windows ----------

    fn windows_page(&self) -> Element<'_, Message> {
        let current = self.settings.tiling.unwrap_or(false);
        let palette = &self.themes.theme().palette;
        let settings = &self.settings;
        let cards = [false, true].map(|tiled| {
            let (id, title, detail) = if tiled {
                ("tiled", tr("welcome-tiled"), tr("welcome-tiled-detail"))
            } else {
                (
                    "floating",
                    tr("welcome-floating"),
                    tr("welcome-floating-detail"),
                )
            };
            self.card(
                format!("welcome-windows-{id}"),
                format!("{title}. {detail}"),
                tiled == current,
                column![
                    Self::picture(
                        scene::desktop(settings, palette, settings.shell_style, tiled, false),
                        210.0,
                    ),
                    Self::caption(title, detail),
                ]
                .spacing(8)
                .into(),
                Message::Change(Change::Tiling(tiled)),
            )
        });
        let help = match self.shortcut("desktop-layout") {
            Some(chord) => self.with_shortcut("welcome-windows-change-key", chord, true),
            None => enz_text(tr("welcome-windows-change"))
                .tone(TextTone::Muted)
                .wrap(true)
                .align(TextAlign::Center)
                .into_element(),
        };
        column![Self::level(cards), help].spacing(18).into()
    }

    // ---------- Keyboard ----------

    fn keyboard_page(&self) -> Element<'_, Message> {
        let picker = Self::group(vec![self.keyboard_picker()]);
        if self.keyboard_search.is_some() {
            return picker;
        }
        let note = match self.shortcut("shortcuts") {
            Some(chord) => self.with_shortcut("welcome-shortcuts-overlay", chord, false),
            None => enz_text(tr("welcome-shortcuts-settings"))
                .tone(TextTone::Muted)
                .wrap(true)
                .into_element(),
        };
        column![
            picker,
            column![
                Self::label("welcome-shortcuts-title"),
                self.shortcut_rows(6)
            ]
            .spacing(8),
            note,
        ]
        .spacing(18)
        .into()
    }

    fn shortcut_rows(&self, limit: usize) -> Element<'_, Message> {
        let bindings = shortcut_map::important(&self.settings.compositor);
        column(bindings.into_iter().take(limit).map(|binding| {
            let caps = self.key_labels.caps(&binding.chord);
            let badge = caps.join(" + ");
            let keys = row(caps
                .into_iter()
                .map(|key| enz_key_badge(key).into_element()))
            .spacing(4);
            row![
                enz_text(binding.name)
                    .wrap(true)
                    .full_width()
                    .into_element(),
                SemanticsContainer::leaf(keys, Semantics::new(Role::Label).label(badge)),
            ]
            .spacing(16)
            .align_y(Alignment::Center)
            .padding([3, 0])
            .into()
        }))
        .spacing(2)
        .into()
    }

    // ---------- AI ----------

    fn ai_page(&self) -> Element<'_, Message> {
        let enable = enz_preferences_row(tr("welcome-ai-enable"))
            .subtitle(tr("welcome-ai-enable-description"))
            .icon("ai.assistant")
            .switch(self.ai, Message::AiEnabled)
            .enabled(!self.finishing)
            .id_prefix("welcome-ai")
            .into_element();
        let mut rows = vec![enable];
        if self.ai {
            rows.push(self.downloads_summary(self.provider_open));
        }
        let mut provider = enz_preferences_row(tr("welcome-provider"))
            .subtitle(tr("welcome-provider-description"))
            .icon("cloud")
            .disclosure(self.provider_open, Message::ProviderOpen);
        let added = self
            .added
            .iter()
            .map(|name| {
                PROVIDERS
                    .iter()
                    .find(|(id, _)| id == name)
                    .map_or(name.as_str(), |(_, label)| label)
            })
            .collect::<Vec<_>>();
        if !added.is_empty() {
            provider = provider.subtitle(tr!("welcome-provider-added", "name" => added.join(", ")));
        }
        rows.push(provider.into_element());
        let mut page = column![Self::group(rows)].spacing(14);
        if self.provider_open {
            page = page.push(self.provider_setting());
        }
        page.into()
    }

    /// What enabling AI downloads: the total, and per group unless the
    /// provider form needs the room.
    fn downloads_summary(&self, collapsed: bool) -> Element<'_, Message> {
        let note = |key: &'static str| {
            enz_text(tr(key))
                .size(TextSize::Footnote)
                .tone(TextTone::Muted)
                .wrap(true)
                .into_element()
        };
        let body: Element<'_, Message> = match &self.plan {
            None => note("welcome-models-reading"),
            Some(None) => row![
                enz_text(tr("welcome-models-unavailable"))
                    .size(TextSize::Footnote)
                    .tone(TextTone::Muted)
                    .wrap(true)
                    .full_width()
                    .into_element(),
                enz_button(tr("shell-retry"), Message::AiEnabled(true))
                    .kind(ButtonKind::Secondary)
                    .enabled(!self.plan_loading)
                    .into_element(),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .into(),
            Some(Some(plan)) if plan.items.is_empty() => note("welcome-downloads-none"),
            Some(Some(plan)) => {
                let mb = plan.bytes().div_ceil(1_000_000);
                let total = tr!("welcome-downloads-total",
                    "size" => ai_recommended::size(plan.bytes()),
                    "minutes" => mb.saturating_mul(8).div_ceil(25 * 60).max(1).to_string());
                let mut body = column![
                    enz_text(total)
                        .weight_rung(enzui_theme::WeightRung::Semibold)
                        .wrap(true)
                        .into_element()
                ]
                .spacing(6);
                if !collapsed {
                    for group in download_groups(plan) {
                        body = body.push(
                            row![
                                enzui_widgets::enz_icon(group.icon)
                                    .size(14.0)
                                    .into_element(),
                                enz_text(tr(group.title)).full_width().into_element(),
                                enz_text(ai_recommended::size(group.bytes))
                                    .tone(TextTone::Muted)
                                    .into_element(),
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center),
                        );
                    }
                    body = body.push(note("welcome-downloads-note"));
                }
                body.into()
            }
        };
        container(body)
            .padding(iced::Padding {
                top: 4.0,
                right: 16.0,
                bottom: 12.0,
                left: 52.0,
            })
            .into()
    }
}
