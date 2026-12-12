use super::*;
use enzui_shell::scanner::{self, Caps, Device, Format, Page, Plan};
use enzui_widgets::combo_box::enz_combo_box;
use iced::widget::column;
use iced::widget::image;
type Reply = (String, oneshot::Sender<desktop_portal::scan::Answer>);
#[derive(Clone, Debug)]
pub(super) enum Action {
    Search,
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
        status: &str,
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
                return self.start(window, "Looking for scanners…", async move {
                    let mut all = saved;
                    match scanner::discover().await {
                        Ok(list) => {
                            for d in list {
                                if !all.iter().any(|v| v.id == d.id) {
                                    all.push(d)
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
                self.status =
                    "No scanners found. Check the connection or add a scanner in Settings.".into()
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
                return self.start(window, "Checking scanner options…", async move {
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
                    self.area[i] = v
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
                        "Preparing preview…"
                    } else {
                        "Scanning…"
                    },
                    async move { Acquired(preview, scanner::acquire(plan).await) },
                );
            }
            Acquired(true, Ok(mut pages)) => {
                self.preview = pages.pop();
                self.status = "Preview only. Scan to add this page.".into();
            }
            Acquired(false, Ok(pages)) => {
                self.preview = None;
                self.pages.extend(pages);
                self.current = self.pages.len().saturating_sub(1);
            }
            Show(i) => {
                self.preview = None;
                self.current = i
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
                return self.start(window, "Saving…", async move {
                    Saved(
                        tokio::task::spawn_blocking(move || scanner::save(&pages, format))
                            .await
                            .unwrap_or_else(|_| Err("Could not save the scan".into())),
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
                    _ => self.status = "Could not share the saved scan".into(),
                }
            }
            Open(folder) => {
                let Some(path) = self.paths.get(self.current).or_else(|| self.paths.first()) else {
                    return Task::none();
                };
                let target = if folder { path.parent().unwrap() } else { path }.to_owned();
                return self.start(window, "Opening…", async move {
                    let mut cmd = if folder {
                        tokio::process::Command::new("xdg-open")
                    } else {
                        let mut cmd = tokio::process::Command::new("flatpak");
                        cmd.args(["run", "--file-forwarding", "org.enzimos.Photos", "@@"]);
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
                    self.status = "Could not open the saved scan".into()
                }
            }
        }
        Task::none()
    }
    pub(super) fn view(&self, w: window::Id) -> Element<'_, Message> {
        use Action::*;
        let ready = self.job.is_none() && self.gate.armed();
        let button = |label: &'static str, action, enabled| {
            enz_button(label, Message::Scan(w, action))
                .enabled(ready && enabled)
                .kind(ButtonKind::Secondary)
                .into_element()
        };
        let mut controls = column![].spacing(12);
        if self.paths.is_empty() {
            if !self.devices.is_empty() {
                controls = controls.push(combo(
                    w,
                    "Scanner",
                    self.devices.iter().map(|d| d.name.clone()).collect(),
                    self.selected,
                    Select,
                ));
            }
            if let Some(c) = &self.caps {
                if !c.sources.is_empty() {
                    controls =
                        controls.push(combo(w, "Source", c.sources.clone(), self.source, Source))
                }
                if c.duplex {
                    controls = controls.push(combo(
                        w,
                        "Sides",
                        vec!["One side".into(), "Both sides".into()],
                        self.duplex,
                        Duplex,
                    ))
                }
                let mut options = row![].spacing(8);
                if !c.modes.is_empty() {
                    options = options.push(combo(w, "Mode", c.modes.clone(), self.mode, Mode))
                }
                if !c.dpi.is_empty() {
                    options = options.push(combo(
                        w,
                        "Resolution",
                        c.dpi.iter().map(|v| format!("{v} dpi")).collect(),
                        self.dpi,
                        Dpi,
                    ))
                }
                controls = controls.push(options);
                if c.size.iter().all(|v| *v > 0.) {
                    controls = controls.push(
                        row![
                            enz_text("Scan area (mm)")
                                .size(TextSize::Headline)
                                .into_element(),
                            Space::new().width(Length::Fill),
                            enz_button("Reset", Message::Scan(w, Reset))
                                .kind(ButtonKind::Plain)
                                .into_element()
                        ]
                        .align_y(Alignment::Center),
                    );
                    for i in [0, 2] {
                        let field = |j: usize| {
                            enz_text_field(
                                ["Left", "Top", "Width", "Height"][j],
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
                        enz_text("Choose an area inside the page, up to 50 megapixels.")
                            .size(TextSize::Footnote)
                            .into_element(),
                    )
                }
            }
            controls = controls.push(combo(
                w,
                "Save as",
                vec!["PDF".into(), "PNG".into(), "JPEG".into()],
                self.format,
                Format,
            ));
            controls = controls.push(button("Search again", Search, true));
            if self.pages.len() >= scanner::MAX_PAGES {
                controls = controls.push(
                    enz_text("Page limit reached. Save before scanning more.").into_element(),
                );
            }
        } else {
            controls = controls
                .push(enz_text("Scan saved").size(TextSize::Title3).into_element())
                .push(
                    enz_text(
                        self.paths
                            .get(self.current)
                            .unwrap_or(&self.paths[0])
                            .display()
                            .to_string(),
                    )
                    .into_element(),
                )
                .push(button("Show in Files", Open(true), true));
            if self.format != 0 {
                controls = controls.push(button("Open in Photos", Open(false), true))
            }
            if let Some((caller, _)) = &self.reply {
                controls = controls
                    .push(
                        enz_text(format!(
                            "Share the saved scan with the requesting app ({caller})?"
                        ))
                        .into_element(),
                    )
                    .push(button("Share scan", Share, true))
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
            None => column![
                enz_text("No preview")
                    .size(TextSize::Headline)
                    .into_element(),
                enz_text("Place a page in the scanner to begin.")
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
                        "Previous",
                        Show(self.current.saturating_sub(1)),
                        self.current > 0
                    ),
                    enz_text(format!("{} / {}", self.current + 1, self.pages.len())).into_element(),
                    button(
                        "Next",
                        Show(self.current + 1),
                        self.current + 1 < self.pages.len()
                    ),
                    button("Remove", Remove, self.paths.is_empty())
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
        }
        let mut footer = row![
            enz_button(
                if self.paths.is_empty() {
                    "Cancel"
                } else {
                    "Done"
                },
                Message::Cancel(w)
            )
            .kind(ButtonKind::Secondary)
            .into_element(),
            Space::new().width(Length::Fill)
        ]
        .spacing(8);
        if self.paths.is_empty() {
            let valid = self.pages.len() < scanner::MAX_PAGES;
            footer = footer
                .push(button("Preview", Acquire(true), self.plan(true).is_some()))
                .push(button(
                    if self.pages.is_empty() {
                        "Scan"
                    } else {
                        "Add page"
                    },
                    Acquire(false),
                    valid && self.plan(false).is_some(),
                ))
                .push(
                    enz_button("Save", Message::Scan(w, Save))
                        .enabled(ready && !self.pages.is_empty())
                        .into_element(),
                );
        }
        column![
            row![preview, container(scrollable(controls)).width(300)]
                .spacing(22)
                .height(Length::Fill),
            enz_text(&self.status)
                .size(TextSize::Callout)
                .into_element(),
            footer
        ]
        .padding(18)
        .spacing(12)
        .into()
    }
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
