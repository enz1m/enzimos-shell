use super::*;
use enzimos_shell::face_unlock::{self as face, Face, Failure, Frame, Progress, Use, Uses};
use enzimos_shell::hardware_drivers::{self as hw, Change};
use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use enzui_widgets::button::{ButtonKind, ButtonSize, enz_button};
use iced::Length;
use iced::widget::{column, row};

const ROUTE: &str = "users/face-unlock";

/// Adding a face: a camera check with a live preview, then the scan.
#[derive(Debug)]
pub(super) enum Adding {
    /// The preview runs so the person can frame themselves before the scan.
    Checking { frame: Option<Frame>, ended: bool },
    Scanning,
}

#[derive(Default)]
pub(super) struct FaceUnlock {
    loaded: bool,
    loading: bool,
    epoch: u64,
    checked_at: Option<std::time::Instant>,
    installed: bool,
    /// The infrared camera node; `None` when this computer has none.
    camera: Option<String>,
    uses: Uses,
    faces: Vec<Face>,
    adding: Option<Adding>,
    work: Option<iced::task::Handle>,
    saving: bool,
    error: Option<String>,
    added: bool,
}

#[derive(Clone, Debug)]
pub(in crate::settings_app) enum FaceMessage {
    Read(u64, bool, Option<String>, Uses, Vec<Face>),
    Enable(bool),
    Use(Use, bool),
    Saved(Result<(), String>),
    Add,
    Frame(u64, Option<Frame>),
    Scan,
    Cancel,
    Progress(u64, Progress),
    Remove(Option<String>),
    Removed(Result<(), String>),
    GetDriver,
}

fn wrap(message: FaceMessage) -> Parent {
    Parent::System(Message::Face(message))
}

/// Settings captures pick a state with `ENZUI_FACE_DEMO`.
fn demo(state: &mut FaceUnlock) {
    let scenario = std::env::var("ENZUI_FACE_DEMO").unwrap_or_default();
    state.loaded = true;
    state.installed = !scenario.starts_with("driver");
    state.camera = (scenario != "no-camera").then(|| "/dev/video2".to_owned());
    let enabled = !matches!(scenario.as_str(), "off" | "driver" | "driver-busy" | "no-camera");
    let has_faces = matches!(
        scenario.as_str(),
        "" | "faces" | "added" | "locked" | "greeter-unsupported"
    );
    state.uses = Uses {
        enabled,
        lock: enabled,
        greeter: scenario == "faces",
    };
    state.faces = if has_faces {
        let mut faces = face::demo_faces();
        if scenario == "faces" {
            faces.push(Face {
                id: "2".into(),
                label: "Face 2".into(),
                added: "2026-12-11 21:52:40".into(),
            });
        }
        faces
    } else {
        Vec::new()
    };
    match scenario.as_str() {
        "preview" => {
            state.adding = Some(Adding::Checking {
                frame: Some(face::demo_frame(false)),
                ended: false,
            });
        }
        "dark" => {
            state.adding = Some(Adding::Checking {
                frame: Some(face::demo_frame(true)),
                ended: false,
            });
        }
        "scanning" => state.adding = Some(Adding::Scanning),
        "added" => state.added = true,
        "failed-dark" => {
            state.error = Some(Failure::Dark.message().into());
        }
        "failed-no-face" => state.error = Some(Failure::NoFace.message().into()),
        _ => {}
    }
}

impl SettingsApp {
    pub(super) fn face_read(&mut self, force: bool) -> Task<Parent> {
        let state = &mut self.system.face;
        if self.system.backend.demo {
            if !state.loaded {
                demo(state);
            }
            return Task::none();
        }
        if state.loading
            || state.adding.is_some()
            || state.saving
            || (!force
                && state
                    .checked_at
                    .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(10)))
        {
            return Task::none();
        }
        let Some(epoch) = state.epoch.checked_add(1) else {
            return Task::none();
        };
        state.epoch = epoch;
        state.loading = true;
        state.checked_at = Some(std::time::Instant::now());
        let installed = face::engine_installed();
        // Without the engine, the Additional drivers status says whether it is offered here.
        let drivers = if installed {
            Task::none()
        } else {
            self.drivers_read(false)
        };
        let read = Task::perform(
            async move {
                if !installed {
                    return (false, None, Uses::default(), Vec::new());
                }
                let camera = face::camera().await;
                let (uses, faces) = tokio::task::spawn_blocking(|| (face::uses(), face::faces()))
                    .await
                    .unwrap_or_default();
                (true, camera, uses, faces)
            },
            move |(installed, camera, uses, faces)| {
                wrap(FaceMessage::Read(epoch, installed, camera, uses, faces))
            },
        );
        Task::batch([read, drivers])
    }

    fn face_busy(&self) -> bool {
        let state = &self.system.face;
        state.loading || state.saving || state.adding.is_some()
    }

    pub(super) fn face_message(&mut self, message: FaceMessage) -> Task<Parent> {
        let demo = self.system.backend.demo;
        if !self.system.backend.writes_allowed
            && matches!(
                message,
                FaceMessage::Enable(_)
                    | FaceMessage::Use(..)
                    | FaceMessage::Add
                    | FaceMessage::Scan
                    | FaceMessage::Remove(_)
                    | FaceMessage::GetDriver
            )
        {
            self.error = Some(tr("shell-system-changes-are-off-in-this-preview").into());
            return Task::none();
        }
        let busy = self.face_busy();
        let state = &mut self.system.face;
        match message {
            FaceMessage::Read(epoch, installed, camera, uses, faces) => {
                if epoch == state.epoch {
                    state.loading = false;
                    state.loaded = true;
                    state.installed = installed;
                    state.camera = camera;
                    state.uses = uses;
                    state.faces = faces;
                }
                Task::none()
            }
            FaceMessage::Enable(on) | FaceMessage::Use(_, on) if busy => {
                let _ = on;
                Task::none()
            }
            FaceMessage::Enable(on) => {
                state.error = None;
                state.added = false;
                if demo {
                    state.uses.enabled = on;
                    state.uses.lock = on;
                    state.uses.greeter = false;
                    return Task::none();
                }
                state.saving = true;
                Task::perform(face::set_enabled(on), |r| wrap(FaceMessage::Saved(r)))
            }
            FaceMessage::Use(place, on) => {
                state.error = None;
                if demo {
                    match place {
                        Use::Lock => state.uses.lock = on,
                        Use::Greeter => state.uses.greeter = on,
                    }
                    return Task::none();
                }
                state.saving = true;
                Task::perform(face::set_use(place, on), |r| wrap(FaceMessage::Saved(r)))
            }
            FaceMessage::Saved(result) => {
                state.saving = false;
                state.error = result.err();
                self.face_read(true)
            }
            FaceMessage::Add => {
                if busy || self.closing {
                    return Task::none();
                }
                let Some(device) = state.camera.clone() else {
                    return Task::none();
                };
                state.error = None;
                state.added = false;
                state.adding = Some(Adding::Checking {
                    frame: None,
                    ended: false,
                });
                state.epoch = state.epoch.wrapping_add(1);
                let epoch = state.epoch;
                if demo {
                    return Task::done(wrap(FaceMessage::Frame(
                        epoch,
                        Some(face::demo_frame(false)),
                    )));
                }
                let (task, handle) = Task::run(face::preview(device), move |frame| {
                    wrap(FaceMessage::Frame(epoch, frame))
                })
                .abortable();
                state.work = Some(handle);
                task
            }
            FaceMessage::Frame(epoch, frame) => {
                if epoch == state.epoch
                    && let Some(Adding::Checking {
                        frame: shown,
                        ended,
                    }) = state.adding.as_mut()
                {
                    match frame {
                        Some(frame) => *shown = Some(frame),
                        None => *ended = true,
                    }
                }
                Task::none()
            }
            FaceMessage::Scan => {
                if !matches!(state.adding, Some(Adding::Checking { .. })) {
                    return Task::none();
                }
                // The scan needs the camera to itself.
                if let Some(work) = state.work.take() {
                    work.abort();
                }
                state.adding = Some(Adding::Scanning);
                state.epoch = state.epoch.wrapping_add(1);
                let epoch = state.epoch;
                if demo {
                    return Task::done(wrap(FaceMessage::Progress(epoch, Progress::Done)));
                }
                let (task, handle) = Task::run(face::enroll(), move |progress| {
                    wrap(FaceMessage::Progress(epoch, progress))
                })
                .abortable();
                state.work = Some(handle);
                task
            }
            FaceMessage::Cancel => {
                if let Some(work) = state.work.take() {
                    work.abort();
                }
                state.adding = None;
                state.epoch = state.epoch.wrapping_add(1);
                self.face_read(true)
            }
            FaceMessage::Progress(epoch, progress) => {
                if epoch != state.epoch {
                    return Task::none();
                }
                match progress {
                    Progress::Scanning => Task::none(),
                    Progress::Done => {
                        state.adding = None;
                        state.work = None;
                        state.added = true;
                        if demo {
                            let next = (state.faces.len() + 1).to_string();
                            state.faces.push(Face {
                                id: next.clone(),
                                label: format!("Face {next}"),
                                added: String::new(),
                            });
                            return Task::none();
                        }
                        self.face_read(true)
                    }
                    Progress::Failed(failure) => {
                        state.adding = None;
                        state.work = None;
                        state.error = Some(failure.message().into());
                        self.face_read(true)
                    }
                }
            }
            FaceMessage::Remove(id) => {
                if busy {
                    return Task::none();
                }
                state.error = None;
                state.added = false;
                if demo {
                    match id {
                        Some(id) => state.faces.retain(|f| f.id != id),
                        None => state.faces.clear(),
                    }
                    return Task::none();
                }
                state.saving = true;
                Task::perform(face::remove(id), |r| wrap(FaceMessage::Removed(r)))
            }
            FaceMessage::Removed(result) => {
                state.saving = false;
                state.error = result.err();
                self.face_read(true)
            }
            FaceMessage::GetDriver => Task::done(Parent::Reveal(hw::SETTINGS_ROUTE)).chain(
                Task::done(Parent::System(Message::Drivers(
                    super::drivers::DriversMessage::Change(face::PACKAGE.to_owned(), Change::Install),
                ))),
            ),
        }
    }

    /// The face unlock driver row of Additional drivers, when it is offered here.
    fn face_driver(&self) -> Option<(&hw::Driver, bool)> {
        let status = self.system.drivers.status.as_ref()?.as_ref().ok()?;
        let driver = status
            .drivers
            .iter()
            .find(|driver| driver.id == face::DRIVER && driver.detected)?;
        Some((driver, status.available && !status.restart_first))
    }

    /// The Users page's face unlock card; hidden on computers without an infrared camera.
    pub(in crate::settings_app) fn face_card<'a>(&'a self) -> Option<Element<'a, Parent>> {
        let state = &self.system.face;
        if !state.loaded {
            return None;
        }
        let writable = self.system.backend.writes_allowed && !self.face_busy();
        let mut rows = column![].spacing(2);
        let mut card = column![].spacing(8);
        if !state.installed {
            // The driver package installs from Additional drivers, which offers it only on
            // computers with an infrared camera.
            let (installed, changes) = match self.face_driver() {
                Some((driver, changes)) => (driver.installed(), changes),
                None if self.system.backend.demo => (
                    false,
                    std::env::var("ENZUI_FACE_DEMO").as_deref() != Ok("driver-busy"),
                ),
                None => return None,
            };
            rows = rows.push(
                crate::settings_app::settings_row(tr("shell-face-driver-needed"))
                    .subtitle(if changes {
                        tr("shell-face-driver-needed-detail")
                    } else {
                        tr("shell-face-driver-unavailable")
                    })
                    .icon("scan-face")
                    .control(
                        enz_button(tr("shell-face-get-driver"), wrap(FaceMessage::GetDriver))
                            .kind(ButtonKind::Secondary)
                            .size(ButtonSize::Sm)
                            .id("face-get-driver".into())
                            .enabled(writable && changes && !installed)
                            .into_element(),
                    )
                    .into_element(),
            );
            card = card.push(rows);
            return Some(self.face_section(card));
        }
        if state.camera.is_none() {
            rows = rows.push(self.info_row(
                "camera-off",
                tr("shell-face-no-camera-title"),
                tr("shell-face-no-camera"),
            ));
            card = card.push(rows);
            return Some(self.face_section(card));
        }
        rows = rows.push(self.mark_setting(
            ROUTE,
            crate::settings_app::settings_row(tr("shell-face-unlock"))
                .subtitle(tr("shell-face-enable-detail"))
                .icon("scan-face")
                .switch(state.uses.enabled, |on| wrap(FaceMessage::Enable(on)))
                .enabled(writable)
                .into_element(),
        ));
        if state.uses.enabled {
            for (index, face) in state.faces.iter().enumerate() {
                let label = if face.label.is_empty() {
                    tr!("shell-face-numbered", "arg0" => (index + 1).to_string())
                } else {
                    face.label.clone()
                };
                let mut entry = crate::settings_app::settings_row(label.clone()).icon("smile");
                if let Some(date) = face.added.split_whitespace().next().filter(|d| !d.is_empty()) {
                    let date = date.parse().map_or_else(
                        |_| date.to_owned(),
                        |date| enzimos_shell::i18n::date(date, false),
                    );
                    entry = entry.subtitle(tr!("shell-face-added-on", "arg0" => date));
                }
                rows = rows.push(
                    entry
                        .control(
                            enz_button(
                                tr("shell-face-remove"),
                                crate::settings_app::removal::remove(
                                    &label,
                                    tr("shell-remove-face-loss"),
                                    format!("face-remove-{index}"),
                                    wrap(FaceMessage::Remove(Some(face.id.clone()))),
                                ),
                            )
                            .kind(ButtonKind::DestructiveOutlined)
                            .size(ButtonSize::Sm)
                            .id(format!("face-remove-{index}").into())
                            .enabled(writable)
                            .into_element(),
                        )
                        .into_element(),
                );
            }
            match &state.adding {
                Some(adding) => rows = rows.push(self.face_adding_block(adding)),
                None => {
                    rows = rows.push(
                        crate::settings_app::settings_row(tr("shell-face-add"))
                            .subtitle(tr("shell-face-add-detail"))
                            .icon("plus")
                            .control(
                                enz_button(tr("shell-face-add-start"), wrap(FaceMessage::Add))
                                    .kind(if state.faces.is_empty() {
                                        ButtonKind::Accent
                                    } else {
                                        ButtonKind::Secondary
                                    })
                                    .size(ButtonSize::Sm)
                                    .id("face-add".into())
                                    .enabled(writable)
                                    .into_element(),
                            )
                            .into_element(),
                    );
                }
            }
            if !state.faces.is_empty() {
                let greeter = self.system.backend.demo && std::env::var("ENZUI_FACE_DEMO").as_deref() != Ok("greeter-unsupported")
                    || face::greeter_supported();
                rows = rows
                    .push(
                        crate::settings_app::settings_row(tr("shell-face-use-lock"))
                            .subtitle(tr("shell-face-use-lock-detail"))
                            .icon("lock")
                            .id("face-use-lock".into())
                            .switch(state.uses.lock, |on| wrap(FaceMessage::Use(Use::Lock, on)))
                            .enabled(writable)
                            .into_element(),
                    )
                    .push(
                        crate::settings_app::settings_row(tr("shell-face-use-sign-in"))
                            .subtitle(if greeter {
                                tr("shell-face-use-sign-in-detail")
                            } else {
                                tr("shell-face-use-sign-in-unsupported")
                            })
                            .icon("log-in")
                            .id("face-use-sign-in".into())
                            .switch(state.uses.greeter, |on| {
                                wrap(FaceMessage::Use(Use::Greeter, on))
                            })
                            .enabled(writable && greeter)
                            .into_element(),
                    );
            }
            if state.faces.len() > 1 {
                rows = rows.push(
                    crate::settings_app::settings_row(tr("shell-face-remove-all-label"))
                        .icon("trash-2")
                        .control(
                            enz_button(
                                tr("shell-face-remove-all"),
                                crate::settings_app::removal::ask(
                                    tr("shell-remove-all-faces-question").to_owned(),
                                    tr("shell-remove-all-sign-in-loss"),
                                    tr("shell-face-remove-all"),
                                    "face-remove-all",
                                    wrap(FaceMessage::Remove(None)),
                                ),
                            )
                            .kind(ButtonKind::DestructiveOutlined)
                            .size(ButtonSize::Sm)
                            .id("face-remove-all".into())
                            .enabled(writable)
                            .into_element(),
                        )
                        .into_element(),
                );
            }
        }
        if let Some(error) = &state.error {
            card = card.push(
                enz_banner(error.clone())
                .tone(BannerTone::Danger)
                .into_element(),
            );
        } else if state.added && state.adding.is_none() {
            card = card.push(
                enz_banner(tr("shell-face-added"))
                    .tone(BannerTone::Success)
                    .into_element(),
            );
        }
        card = card.push(rows);
        Some(self.face_section(card))
    }

    fn face_section<'a>(&'a self, card: iced::widget::Column<'a, Parent>) -> Element<'a, Parent> {
        self.section_card_for(ROUTE, card)
            .title(tr("shell-face-unlock"))
            .description(tr("shell-face-unlock-description"))
            .into_element()
    }

    fn face_adding_block<'a>(&self, adding: &'a Adding) -> Element<'a, Parent> {
        let tokens = self.tokens();
        let (picture, instruction, detail, scanning): (Element<'a, Parent>, String, String, bool) =
            match adding {
                Adding::Checking { frame, ended } => {
                    let dark = frame.as_ref().is_some_and(|f| f.level() < face::DARK_LEVEL);
                    let picture = self.face_preview(frame.as_ref());
                    let (instruction, detail) = if *ended && frame.is_none() {
                        (tr("shell-face-preview-unavailable"), tr("shell-face-preview-unavailable-detail"))
                    } else if dark {
                        (tr("shell-face-open-shutter"), tr("shell-face-dark-detail"))
                    } else {
                        (tr("shell-face-look"), tr("shell-face-look-detail"))
                    };
                    (picture, instruction.to_owned(), detail.to_owned(), false)
                }
                Adding::Scanning => (
                    self.face_preview(None),
                    tr("shell-face-scanning").to_owned(),
                    tr("shell-face-scanning-detail").to_owned(),
                    true,
                ),
            };
        let mut block = column![
            picture,
            enz_text(instruction)
                .size(TextSize::Headline)
                .align(enzui_widgets::text::TextAlign::Center)
                .into_element(),
            enz_text(detail)
                .size(TextSize::Footnote)
                .muted_on(tokens.palette.surface)
                .align(enzui_widgets::text::TextAlign::Center)
                .into_element(),
        ]
        .spacing(10)
        .align_x(iced::Alignment::Center)
        .width(Length::Fill);
        if scanning {
            block = block.push(
                iced::widget::container(
                    enzui_widgets::progress_bar::enz_progress_bar_sampled(enzui_widgets::gauge::Sampled::Unsampled)
                        .busy(true)
                        .into_element(),
                )
                .width(240),
            );
        }
        let mut buttons = row![
            enz_button(tr("shell-cancel"), wrap(FaceMessage::Cancel))
                .kind(ButtonKind::Secondary)
                .size(ButtonSize::Sm)
                .id("face-cancel".into())
                .into_element()
        ]
        .spacing(8);
        if !scanning {
            buttons = buttons.push(
                enz_button(tr("shell-face-scan"), wrap(FaceMessage::Scan))
                    .kind(ButtonKind::Accent)
                    .size(ButtonSize::Sm)
                    .id("face-scan".into())
                    .into_element(),
            );
        }
        block = block.push(buttons);
        iced::widget::container(block)
            .padding([18, 12])
            .width(Length::Fill)
            .into()
    }

    /// The infrared preview, or a placeholder while the camera is busy or starting.
    fn face_preview<'a>(&self, frame: Option<&Frame>) -> Element<'a, Parent> {
        let tokens = self.tokens();
        let (width, height) = (self.text_px(256.0), self.text_px(144.0));
        let inner: Element<'a, Parent> = match frame {
            Some(frame) => iced::widget::image(iced::widget::image::Handle::from_rgba(
                frame.width,
                frame.height,
                frame.rgba(),
            ))
            .width(width)
            .height(height)
            .content_fit(iced::ContentFit::Cover)
            .into(),
            None => iced::widget::container(
                enzui_widgets::icon::enz_icon("scan-face")
                    .size(self.text_px(48.0))
                    .tint(tokens.palette.text_muted)
                    .into_element::<Parent>(),
            )
            .center_x(width)
            .center_y(height)
            .into(),
        };
        let radius = tokens.radius.md;
        let border = tokens.palette.border;
        iced::widget::container(inner)
            .width(width)
            .height(height)
            .clip(true)
            .style(move |_| iced::widget::container::Style {
                background: Some(iced::Color::BLACK.into()),
                border: iced::Border {
                    radius: radius.into(),
                    width: 1.0,
                    color: border,
                },
                ..Default::default()
            })
            .into()
    }
}
