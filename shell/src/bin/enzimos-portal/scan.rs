use super::*;
use enzimos_shell::i18n::tr;
use enzimos_shell::scanner::{self, Caps, Device, Format, Page, Plan};
use enzui_widgets::combo_box::enz_combo_box;
use iced::widget::column;
use iced::widget::image;
type Reply = (String, oneshot::Sender<desktop_portal::scan::Answer>);
#[derive(Clone, Debug)]
pub(super) enum Action {
    Search,
    AddScanner,
    Found(Result<Vec<Device>, String>),
    Select(usize),
    Source(usize),
    Ready(Result<Caps, String>),
    Mode(usize),
    Dpi(usize),
    Duplex(usize),
    Area(usize, String),
    Reset,
    Acquire(bool),
    Acquired(bool, Result<Vec<Page>, String>),
    Remove,
    Show(usize),
    Format(usize),
    Save,
    Saved(Result<Vec<PathBuf>, String>),
    Share,
    Open(bool),
    Opened(bool),
}
pub(super) struct Dialog {
    pub(super) _lifetime: Option<tokio::sync::oneshot::Sender<()>>,
    pub gate: ArmGate,
    reply: Option<Reply>,
    preferred: String,
    devices: Vec<Device>,
    selected: usize,
    caps: Option<Caps>,
    source: usize,
    mode: usize,
    dpi: usize,
    duplex: usize,
    area: [String; 4],
    pages: Vec<Page>,
    preview: Option<Page>,
    current: usize,
    format: usize,
    paths: Vec<PathBuf>,
    status: String,
    job: Option<iced::task::Handle>,
}
impl Dialog {
    pub(super) fn new(preferred: String, reply: Option<Reply>) -> Self {
        Self {
            _lifetime: None,
            gate: ArmGate::default(),
            reply,
            preferred,
            devices: vec![],
            selected: 0,
            caps: None,
            source: 0,
            mode: 0,
            dpi: 0,
            duplex: 0,
            area: Default::default(),
            pages: vec![],
            preview: None,
            current: 0,
            format: 0,
            paths: vec![],
            status: String::new(),
            job: None,
        }
    }
    fn start(
        &mut self,
        window: window::Id,
        status: &'static str,
        future: impl std::future::Future<Output = Action> + Send + 'static,
    ) -> Task<Message> {
        let (task, handle) = Task::perform(future, move |a| Message::Scan(window, a)).abortable();
        self.job = Some(handle.abort_on_drop());
        self.status = status.into();
        task
    }
    fn reset(&mut self) {
        if let Some(c) = &self.caps {
            self.area = [
                "0".into(),
                "0".into(),
                c.size[0].to_string(),
                c.size[1].to_string(),
            ];
        }
    }
    fn plan(&self, preview: bool) -> Option<Plan> {
        let c = self.caps.as_ref()?;
        let dpi = if preview {
            c.dpi.iter().copied().min()
        } else {
            c.dpi.get(self.dpi).copied()
        };
        let area = if c.size.iter().all(|v| *v > 0.) {
            let mut values = [0.; 4];
            for (slot, value) in values.iter_mut().zip(&self.area) {
                *slot = value.parse().ok()?;
            }
            if !scanner::validate_area(values, c.size, dpi.unwrap_or(300)) {
                return None;
            }
            Some(values)
        } else {
            None
        };
        Some(Plan {
            device: self.devices.get(self.selected)?.clone(),
            source: c.sources.get(self.source).cloned(),
            mode: c.modes.get(self.mode).cloned(),
            dpi,
            area,
            duplex: c.duplex.then_some(self.duplex == 1),
            preview,
            remaining: scanner::MAX_PAGES - self.pages.len(),
        })
    }
    fn format(&self) -> Format {
        [Format::Pdf, Format::Png, Format::Jpeg][self.format]
    }
    pub(super) fn update(&mut self, window: window::Id, a: Action) -> Task<Message> {
        use Action::*;
        let completion = matches!(
            &a,
            Found(_) | Ready(_) | Acquired(..) | Saved(_) | Opened(_)
        );
        if self.job.is_some() && !completion {
            return Task::none();
        }
        self.job = None;
        self.status.clear();
        match a {
            Search => {
                let saved = scanner::saved();
                if let Some(i) = saved.iter().position(|v| v.id == self.preferred) {
                    self.devices = saved;
                    self.preferred.clear();
                    return self.update(window, Select(i));
                }
                return self.start(window, tr("shell-scan-looking"), async move {
                    let mut all = saved;
                    match scanner::discover().await {
                        Ok(list) => {
                            for d in list {
                                if !all.iter().any(|v| v.id == d.id) {
                                    all.push(d);
                                }
                            }
                        }
                        Err(e) if all.is_empty() => return Found(Err(e)),
                        _ => {}
                    }
                    Found(Ok(all))
                });
            }
            Found(Ok(list)) => {
                self.devices = list;
                self.caps = None;
                if !self.devices.is_empty() {
                    return self.update(window, Select(0));
                }
            }
            AddScanner => {
                return Task::perform(
                    tokio::task::spawn_blocking(|| {
                        use enzui_core::activation::{ApplicationIntent, dbus::ApplicationService};
                        ApplicationService::activate_installed(
                            enzimos_shell::settings_agent::APP_ID,
                            &ApplicationIntent::Open(vec![
                                "enzimos-settings:printers/scanners".into(),
                            ]),
                            None,
                        )
                    }),
                    move |result| match result {
                        Ok(Ok(())) => Message::Cancel(window),
                        _ => Message::Scan(window, Opened(false)),
                    },
                );
            }
            Select(i) | Source(i) => {
                let source = if matches!(a, Source(_)) {
                    self.caps.as_ref().and_then(|c| c.sources.get(i)).cloned()
                } else {
                    self.selected = i;
                    None
                };
                let Some(device) = self.devices.get(self.selected).cloned() else {
                    return Task::none();
                };
                self.source = if source.is_some() { i } else { 0 };
                self.caps = None;
                self.duplex = 0;
                self.preview = None;
                return self.start(window, tr("shell-scan-checking"), async move {
                    Ready(scanner::capabilities(&device, source.as_deref()).await)
                });
            }
            Ready(Ok(c)) => {
                self.mode = c.modes.iter().position(|m| m == "Color").unwrap_or(0);
                self.dpi = c.dpi.iter().position(|v| *v == 300).unwrap_or(0);
                self.caps = Some(c);
                self.reset();
            }
            Found(Err(e)) | Ready(Err(e)) | Acquired(_, Err(e)) | Saved(Err(e)) => self.status = e,
            Mode(i) => self.mode = i,
            Dpi(i) => self.dpi = i,
            Duplex(i) => self.duplex = i,
            Area(i, v) => {
                if v.len() <= 8 {
                    self.area[i] = v;
                }
            }
            Reset => self.reset(),
            Acquire(preview) => {
                let Some(plan) = self.plan(preview) else {
                    return Task::none();
                };
                return self.start(
                    window,
                    if preview {
                        tr("shell-scan-preparing-preview")
                    } else {
                        tr("shell-scan-scanning")
                    },
                    async move { Acquired(preview, scanner::acquire(plan).await) },
                );
            }
            Acquired(true, Ok(mut pages)) => {
                self.preview = pages.pop();
                self.status = tr("shell-scan-preview-only").into();
            }
            Acquired(false, Ok(pages)) => {
                self.preview = None;
                self.pages.extend(pages);
                self.current = self.pages.len().saturating_sub(1);
            }
            Show(i) => {
                self.preview = None;
                self.current = i;
            }
            Remove => {
                if self.preview.take().is_none() && self.current < self.pages.len() {
                    self.pages.remove(self.current);
                    self.current = self.current.min(self.pages.len().saturating_sub(1));
                }
            }
            Format(i) => self.format = i,
            Save => {
                if self.pages.is_empty() || !self.paths.is_empty() {
                    return Task::none();
                }
                let pages = self.pages.clone();
                let format = self.format();
                return self.start(window, tr("shell-scan-saving"), async move {
                    Saved(
                        tokio::task::spawn_blocking(move || scanner::save(&pages, format))
                            .await
                            .unwrap_or_else(|_| Err(tr("shell-scan-save-failed").into())),
                    )
                });
            }
            Saved(Ok(paths)) => {
                self.preview = None;
                self.paths = paths;
            }
            Share => {
                let files = self
                    .paths
                    .iter()
                    .map(|p| {
                        std::fs::File::open(p)
                            .map(|f| zbus::zvariant::OwnedFd::from(std::os::fd::OwnedFd::from(f)))
                    })
                    .collect::<std::io::Result<Vec<_>>>();
                match files {
                    Ok(fds) if !fds.is_empty() => {
                        if let Some((_, tx)) = self.reply.take() {
                            let _ = tx.send((self.format().mime().into(), fds));
                            return Task::done(Message::Cancel(window));
                        }
                    }
                    _ => self.status = tr("shell-scan-share-failed").into(),
                }
            }
            Open(folder) => {
                let Some(path) = self.paths.get(self.current).or_else(|| self.paths.first()) else {
                    return Task::none();
                };
                let target = if folder {
                    path.parent().unwrap_or(path)
                } else {
                    path
                }
                .to_owned();
                return self.start(window, tr("shell-scan-opening"), async move {
                    let mut cmd = if folder {
                        tokio::process::Command::new("xdg-open")
                    } else {
                        let mut cmd = tokio::process::Command::new("flatpak");
                        cmd.args(["run", "--file-forwarding", "dev.enzim.Photos", "@@"]);
                        cmd
                    };
                    cmd.arg(target);
                    if !folder {
                        cmd.arg("@@");
                    }
                    Opened(match cmd.spawn() {
                        Ok(mut child) => {
                            match tokio::time::timeout(
                                std::time::Duration::from_secs(2),
                                child.wait(),
                            )
                            .await
                            {
                                Ok(status) => status.is_ok_and(|s| s.success()),
                                Err(_) => {
                                    tokio::spawn(async move {
                                        let _ = child.wait().await;
                                    });
                                    true
                                }
                            }
                        }
                        Err(_) => false,
                    })
                });
            }
            Opened(ok) => {
                if !ok {
                    self.status = tr("shell-scan-open-failed").into();
                }
            }
        }
        Task::none()
    }
    pub(super) fn view(&self, w: window::Id) -> Element<'_, Message> {
        use Action::*;
        let ready = self.job.is_none() && self.gate.armed();
        let styled = |label: &'static str, action, enabled, kind| {
            enz_button(label, Message::Scan(w, action))
                .enabled(ready && enabled)
                .kind(kind)
                .into_element()
        };
        let button = |label: &'static str, action, enabled| {
            styled(label, action, enabled, ButtonKind::Secondary)
        };
        let empty = self.devices.is_empty() && self.pages.is_empty() && self.job.is_none();
        let mut controls = column![].spacing(12);
        if self.paths.is_empty() {
            if !self.devices.is_empty() {
                controls = controls.push(combo(
                    w,
                    tr("shell-scan-scanner"),
                    self.devices.iter().map(|d| d.name.clone()).collect(),
                    self.selected,
                    Select,
                ));
            }
            if let Some(c) = &self.caps {
                if !c.sources.is_empty() {
                    controls = controls.push(combo(
                        w,
                        tr("shell-scan-source"),
                        labels(&c.sources),
                        self.source,
                        Source,
                    ));
                }
                if c.duplex {
                    controls = controls.push(combo(
                        w,
                        tr("shell-scan-sides"),
                        vec![
                            tr("shell-scan-one-side").into(),
                            tr("shell-scan-both-sides").into(),
                        ],
                        self.duplex,
                        Duplex,
                    ));
                }
                let mut options = row![].spacing(8);
                if !c.modes.is_empty() {
                    options = options.push(combo(
                        w,
                        tr("shell-scan-mode"),
                        labels(&c.modes),
                        self.mode,
                        Mode,
                    ));
                }
                if !c.dpi.is_empty() {
                    options = options.push(combo(
                        w,
                        tr("shell-scan-resolution"),
                        c.dpi
                            .iter()
                            .map(|v| enzimos_shell::tr!("shell-scan-dpi", "dpi" => i64::from(*v)))
                            .collect(),
                        self.dpi,
                        Dpi,
                    ));
                }
                controls = controls.push(options);
                if c.size.iter().all(|v| *v > 0.) {
                    controls = controls.push(
                        row![
                            enz_text(tr("shell-scan-area"))
                                .size(TextSize::Headline)
                                .into_element(),
                            Space::new().width(Length::Fill),
                            enz_button(tr("shell-scan-reset"), Message::Scan(w, Reset))
                                .kind(ButtonKind::Plain)
                                .into_element()
                        ]
                        .align_y(Alignment::Center),
                    );
                    for i in [0, 2] {
                        let field = |j: usize| {
                            enz_text_field(
                                [
                                    tr("shell-scan-left"),
                                    tr("shell-scan-top"),
                                    tr("shell-scan-width"),
                                    tr("shell-scan-height"),
                                ][j],
                                "",
                                &self.area[j],
                                move |v| Message::Scan(w, Area(j, v)),
                            )
                            .into_element()
                        };
                        controls = controls.push(row![field(i), field(i + 1)].spacing(8));
                    }
                }
                if self.plan(false).is_none() {
                    controls = controls.push(
                        enz_text(tr("shell-scan-area-hint"))
                            .size(TextSize::Footnote)
                            .into_element(),
                    );
                }
            }
            controls = controls.push(combo(
                w,
                tr("shell-scan-save-as"),
                vec!["PDF".into(), "PNG".into(), "JPEG".into()],
                self.format,
                Format,
            ));
            controls = controls.push(
                enz_button(tr("shell-scan-search-again"), Message::Scan(w, Search))
                    .enabled(ready)
                    .kind(ButtonKind::Plain)
                    .icon("refresh-cw")
                    .into_element(),
            );
            if empty {
                controls = controls.push(button(tr("shell-scan-add-scanner"), AddScanner, true));
            }
            if self.pages.len() >= scanner::MAX_PAGES {
                controls = controls.push(enz_text(tr("shell-scan-page-limit")).into_element());
            }
        } else {
            let path = self.paths.get(self.current).unwrap_or(&self.paths[0]);
            let file = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let folder = path.parent().map(|dir| {
                std::env::var_os("HOME")
                    .and_then(|home| dir.strip_prefix(home).ok())
                    .map_or_else(
                        || dir.display().to_string(),
                        |rel| rel.display().to_string(),
                    )
            });
            controls = controls
                .push(
                    enz_text(tr("shell-scan-saved"))
                        .size(TextSize::Title3)
                        .into_element(),
                )
                .push(enz_text(file).into_element());
            if let Some(folder) = folder {
                controls = controls.push(
                    enz_text(enzimos_shell::tr!("shell-scan-saved-in", "folder" => folder))
                        .size(TextSize::Footnote)
                        .into_element(),
                );
            }
            controls = controls.push(button(tr("shell-scan-show-in-files"), Open(true), true));
            if self.format != 0 {
                controls =
                    controls.push(button(tr("shell-scan-open-in-photos"), Open(false), true));
            }
            if let Some((caller, _)) = &self.reply {
                controls = controls
                    .push(
                        enz_text(
                            enzimos_shell::tr!("shell-scan-share-question", "app" => caller.clone()),
                        )
                        .into_element(),
                    )
                    .push(styled(
                        tr("shell-scan-share"),
                        Share,
                        true,
                        ButtonKind::Accent,
                    ));
            }
        }
        let visible = self
            .preview
            .as_ref()
            .or_else(|| self.pages.get(self.current));
        let content: Element<'_, Message> = match visible {
            Some(p) => image(p.thumbnail.clone())
                .width(Length::Fill)
                .height(Length::Fill)
                .content_fit(iced::ContentFit::Contain)
                .into(),
            None if empty => column![
                enz_text(tr("shell-scan-empty-title"))
                    .size(TextSize::Headline)
                    .into_element(),
                enz_text(if self.status.is_empty() {
                    tr("shell-scan-empty-detail")
                } else {
                    self.status.as_str()
                })
                .size(TextSize::Footnote)
                .wrap(true)
                .into_element()
            ]
            .align_x(Alignment::Center)
            .spacing(6)
            .into(),
            None => column![
                enz_text(tr("shell-scan-no-preview"))
                    .size(TextSize::Headline)
                    .into_element(),
                enz_text(tr("shell-scan-place-page"))
                    .size(TextSize::Footnote)
                    .into_element()
            ]
            .align_x(Alignment::Center)
            .spacing(6)
            .into(),
        };
        let mut preview = column![
            container(content)
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .padding(10)
        ]
        .spacing(8)
        .width(Length::Fill);
        if !self.pages.is_empty() {
            preview = preview.push(
                row![
                    button(
                        tr("shell-scan-previous"),
                        Show(self.current.saturating_sub(1)),
                        self.current > 0
                    ),
                    enz_text(format!("{} / {}", self.current + 1, self.pages.len())).into_element(),
                    button(
                        tr("shell-scan-next"),
                        Show(self.current + 1),
                        self.current + 1 < self.pages.len()
                    ),
                    button(tr("shell-scan-remove"), Remove, self.paths.is_empty())
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }
        let mut footer = row![
            enz_button(
                if self.paths.is_empty() {
                    tr("shell-cancel")
                } else {
                    tr("shell-done")
                },
                Message::Cancel(w)
            )
            .kind(if self.paths.is_empty() || self.reply.is_some() {
                ButtonKind::Secondary
            } else {
                ButtonKind::Accent
            })
            .into_element(),
            Space::new().width(Length::Fill)
        ]
        .spacing(8);
        if self.paths.is_empty() {
            let valid = self.pages.len() < scanner::MAX_PAGES;
            footer = footer
                .push(button(
                    tr("shell-scan-preview"),
                    Acquire(true),
                    self.plan(true).is_some(),
                ))
                .push(styled(
                    if self.pages.is_empty() {
                        tr("shell-scan-scan")
                    } else {
                        tr("shell-scan-add-page")
                    },
                    Acquire(false),
                    valid && self.plan(false).is_some(),
                    if self.pages.is_empty() {
                        ButtonKind::Accent
                    } else {
                        ButtonKind::Secondary
                    },
                ))
                .push(
                    enz_button(tr("shell-scan-save"), Message::Scan(w, Save))
                        .enabled(ready && !self.pages.is_empty())
                        .kind(if self.pages.is_empty() {
                            ButtonKind::Secondary
                        } else {
                            ButtonKind::Accent
                        })
                        .into_element(),
                );
        }
        column![
            row![preview, container(enzui_widgets::scrollable(controls)).width(300)]
                .spacing(22)
                .height(Length::Fill),
            enz_text(if empty { "" } else { self.status.as_str() })
                .size(TextSize::Callout)
                .into_element(),
            footer
        ]
        .padding(18)
        .spacing(12)
        .into()
    }
}
/// Common SANE option values in the desktop language. Others stay as the
/// backend names them.
fn labels(values: &[String]) -> Vec<String> {
    values
        .iter()
        .map(|value| {
            let key = match value.to_ascii_lowercase().as_str() {
                "color" | "colour" => "shell-scan-color",
                "gray" | "grey" | "grayscale" => "shell-scan-gray",
                "lineart" | "binary" => "shell-scan-black-and-white",
                "flatbed" | "platen" => "shell-scan-flatbed",
                "adf" | "automatic document feeder" | "adf front" | "feeder" => "shell-scan-feeder",
                "adf duplex" => "shell-scan-feeder-duplex",
                _ => return value.clone(),
            };
            tr(key).to_owned()
        })
        .collect()
}
fn combo<'a>(
    w: window::Id,
    label: &'static str,
    options: Vec<String>,
    index: usize,
    action: fn(usize) -> Action,
) -> Element<'a, Message> {
    column![
        enz_text(label).size(TextSize::Footnote).into_element(),
        enz_combo_box("", options, None, |_| Message::Armed)
            .on_select_index(move |index| Message::Scan(w, action(index)))
            .selected_index(Some(index))
            .aria_label(label)
            .id(label.into())
            .width(Length::Fill)
            .into_element()
    ]
    .spacing(4)
    .width(Length::Fill)
    .into()
}
