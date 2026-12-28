use super::*;
use crate::settings_app::row_form::{OpenForm, RowForm, form_row};
use crate::settings_app::storage::DriveSpace;
use enzimos_shell::disks::{Disk, FILESYSTEMS, size_text, valid_label};
use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use enzui_widgets::button::{ButtonKind, ButtonSize, enz_button};
use iced::widget::{column, container, row};
use iced::{Alignment, Length};

/// A change being prepared or confirmed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::settings_app) enum Form {
    Check {
        disk: String,
        path: String,
        name: String,
        repair: bool,
    },
    Format {
        disk: String,
        path: String,
        name: String,
        mounted: bool,
        size: u64,
    },
    Create {
        disk: String,
        table: String,
        offset: u64,
        max: u64,
    },
    Delete {
        disk: String,
        path: String,
        name: String,
        mounted: bool,
    },
    Erase {
        disk: String,
        name: String,
    },
}

impl Form {
    fn disk(&self) -> &str {
        match self {
            Self::Check { disk, .. }
            | Self::Format { disk, .. }
            | Self::Create { disk, .. }
            | Self::Delete { disk, .. }
            | Self::Erase { disk, .. } => disk,
        }
    }
}

#[derive(Default)]
pub(super) struct Disks {
    space: DriveSpace,
    checking: std::collections::HashSet<String>,
    disks: Option<Result<Vec<Disk>, String>>,
    loading: bool,
    epoch: u64,
    form: Option<Form>,
    target: Option<Disk>,
    fs: String,
    label: String,
    /// Size in GB as typed (create).
    size: String,
    /// Partition table for Erase.
    table: String,
    busy: bool,
    error: Option<String>,
    done: Option<String>,
}

#[derive(Clone, Debug)]
pub(in crate::settings_app) enum DisksMessage {
    Read(u64, Result<Vec<Disk>, String>),
    Space(u64, String, Option<(u64, u64)>),
    Open(Form),
    Fs(String),
    Label(String),
    Size(String),
    Table(String),
    Cancel,
    Confirm,
    Done(Result<String, String>),
}

fn wrap(message: DisksMessage) -> Parent {
    Parent::System(Message::Disks(message))
}

fn fs_name(fs: &str) -> &'static str {
    match fs {
        "ext4" => tr("shell-disks-fs-ext4"),
        "btrfs" => tr("shell-disks-fs-btrfs"),
        "exfat" => tr("shell-disks-fs-exfat"),
        "ntfs" => tr("shell-disks-fs-ntfs"),
        "vfat" => tr("shell-disks-fs-fat32"),
        "crypto_LUKS" => tr("shell-disks-fs-encrypted"),
        "swap" => tr("shell-disks-fs-swap"),
        "" => tr("shell-disks-fs-empty"),
        _ => tr("shell-disks-fs-other"),
    }
}

/// The button that opens a form.
fn opener_id(form: &Form) -> String {
    match form {
        Form::Check { path, repair, .. } => format!("disks-check-{path}-{repair}"),
        Form::Format { path, .. } => format!("disks-format-{path}"),
        Form::Create { disk, offset, .. } => format!("disks-create-{disk}-{offset}"),
        Form::Delete { path, .. } => format!("disks-delete-{path}"),
        Form::Erase { disk, .. } => format!("disks-erase-{disk}"),
    }
}

/// Typed gigabytes (decimal comma or point) to bytes, within `max`.
fn parse_size(text: &str, max: u64) -> Option<u64> {
    let value: f64 = text.trim().replace(',', ".").parse().ok()?;
    if !value.is_finite() || value <= 0.0 {
        return None;
    }
    let bytes = (value * 1_000_000_000.0) as u64;
    // Within 1 MB of the whole region means "all of it".
    if bytes.saturating_add(1_000_000) >= max {
        Some(0)
    } else {
        Some(bytes / (1024 * 1024) * (1024 * 1024)).filter(|b| *b >= 16 * 1024 * 1024)
    }
}

impl SettingsApp {
    pub(super) fn disks_read(&mut self, force: bool) -> Task<Parent> {
        let state = &mut self.system.disks;
        if self.system.backend.demo {
            if state.disks.is_none() {
                state.disks = Some(Ok(enzimos_shell::disks::demo()));
            }
            return Task::none();
        }
        // The list follows drives being plugged in and removed; an open form keeps
        // the list it was opened from.
        if state.loading || state.busy || !(force || state.disks.is_none() || state.form.is_none())
        {
            return Task::none();
        }
        let Some(epoch) = state.epoch.checked_add(1) else {
            return Task::none();
        };
        state.epoch = epoch;
        state.loading = true;
        Task::perform(enzimos_shell::disks::read(), move |result| {
            wrap(DisksMessage::Read(epoch, result))
        })
    }

    pub(super) fn disks_message(&mut self, message: DisksMessage) -> Task<Parent> {
        let demo = self.system.backend.demo;
        // A read-only preview shows this computer's hardware without changing it.
        if !self.system.backend.writes_allowed && matches!(message, DisksMessage::Confirm) {
            self.error = Some(tr("shell-system-changes-are-off-in-this-preview").into());
            return Task::none();
        }
        let state = &mut self.system.disks;
        match message {
            DisksMessage::Read(epoch, result) => {
                if epoch != state.epoch {
                    return Task::none();
                }
                state.loading = false;
                state.disks = Some(result);
                let mut tasks = Vec::new();
                for disk in state.disks.iter().flatten().flatten().filter(|d| !d.system) {
                    let [part] = disk.partitions.as_slice() else {
                        continue;
                    };
                    let Some(path) = part.mounts.first().cloned() else {
                        continue;
                    };
                    let id = disk.path.clone();
                    if !state.checking.insert(id.clone()) {
                        continue;
                    }
                    tasks.push(Task::perform(
                        async move {
                            tokio::task::spawn_blocking(move || {
                                let fs = rustix::fs::statvfs(path).ok()?;
                                (fs.f_blocks > 0).then_some((
                                    fs.f_blocks * fs.f_frsize,
                                    fs.f_bavail * fs.f_frsize,
                                ))
                            })
                            .await
                            .ok()
                            .flatten()
                        },
                        move |space| wrap(DisksMessage::Space(epoch, id, space)),
                    ));
                }
                Task::batch(tasks)
            }
            DisksMessage::Space(epoch, id, space) => {
                state.checking.remove(&id);
                if epoch == state.epoch {
                    if let Some(space) = space {
                        state.space.insert(id, space);
                    } else {
                        state.space.remove(&id);
                    }
                }
                Task::none()
            }
            DisksMessage::Open(form) => {
                if state.busy {
                    return Task::none();
                }
                let disk = state
                    .disks
                    .as_ref()
                    .and_then(|d| d.as_ref().ok())
                    .and_then(|d| d.iter().find(|disk| disk.path == form.disk()));
                let removable = disk.is_some_and(|disk| disk.removable);
                state.target = disk.cloned();
                state.fs = if removable {
                    "exfat".into()
                } else {
                    "ext4".into()
                };
                state.label.clear();
                state.size = match &form {
                    Form::Create { max, .. } => format!("{:.1}", *max as f64 / 1_000_000_000.0),
                    _ => String::new(),
                };
                state.table = if removable {
                    "dos".into()
                } else {
                    "gpt".into()
                };
                state.error = None;
                state.done = None;
                state.form = Some(form);
                Task::none()
            }
            DisksMessage::Fs(fs) => {
                self.menu = None;
                if FILESYSTEMS.iter().any(|(name, _)| *name == fs) {
                    self.system.disks.fs = fs;
                }
                Task::none()
            }
            DisksMessage::Label(label) => {
                state.label = label.chars().take(64).collect();
                Task::none()
            }
            DisksMessage::Size(size) => {
                state.size = size
                    .chars()
                    .filter(|c| c.is_ascii_digit() || *c == '.' || *c == ',')
                    .take(12)
                    .collect();
                Task::none()
            }
            DisksMessage::Table(table) => {
                self.menu = None;
                if table == "gpt" || table == "dos" {
                    self.system.disks.table = table;
                }
                Task::none()
            }
            DisksMessage::Cancel => {
                if !state.busy {
                    state.form = None;
                    state.error = None;
                }
                Task::none()
            }
            DisksMessage::Confirm => {
                let Some(form) = state.form.clone() else {
                    return Task::none();
                };
                if state.busy {
                    return Task::none();
                }
                let fs = state.fs.clone();
                let label = state.label.trim().to_owned();
                if matches!(form, Form::Format { .. } | Form::Create { .. })
                    && !valid_label(&fs, &label)
                {
                    state.error = Some(tr("shell-disks-label-invalid").into());
                    return Task::none();
                }
                // Btrfs cannot be made on less than about 115 MB.
                let room = match &form {
                    Form::Format { size, .. } => *size,
                    Form::Create { max, .. } => match parse_size(&state.size, *max) {
                        Some(0) => *max,
                        Some(size) => size,
                        None => *max,
                    },
                    _ => u64::MAX,
                };
                if fs == "btrfs" && room < 120_000_000 {
                    state.error = Some(tr("shell-disks-btrfs-too-small").into());
                    return Task::none();
                }
                let size = match &form {
                    Form::Create { max, .. } => match parse_size(&state.size, *max) {
                        Some(size) => size,
                        None => {
                            state.error = Some(tr("shell-disks-size-invalid").into());
                            return Task::none();
                        }
                    },
                    _ => 0,
                };
                state.busy = true;
                state.error = None;
                if demo {
                    return Task::done(wrap(DisksMessage::Done(Ok(tr("shell-disks-done").into()))));
                }
                let table = state.table.clone();
                let target = state.target.clone();
                Task::perform(
                    async move {
                        let target = target.ok_or_else(|| tr("shell-disks-changed").to_owned())?;
                        match form {
                            Form::Check { path, repair, .. } => {
                                return enzimos_shell::disks::check(&target, &path, repair).await;
                            }
                            Form::Format { path, .. } => {
                                enzimos_shell::disks::format(&target, &path, &fs, &label).await
                            }
                            Form::Create {
                                disk,
                                table,
                                offset,
                                ..
                            } => {
                                enzimos_shell::disks::create(
                                    &target, &disk, &table, offset, size, &fs, &label,
                                )
                                .await
                            }
                            Form::Delete { path, .. } => {
                                enzimos_shell::disks::delete(&target, &path).await
                            }
                            Form::Erase { disk, .. } => {
                                enzimos_shell::disks::erase(&target, &disk, &table).await
                            }
                        }
                        .map(|()| tr("shell-disks-done").to_owned())
                    },
                    |result| wrap(DisksMessage::Done(result)),
                )
            }
            DisksMessage::Done(result) => {
                state.busy = false;
                match result {
                    Ok(done) => {
                        state.form = None;
                        state.done = Some(done);
                    }
                    Err(error) => state.error = Some(error),
                }
                if demo {
                    Task::none()
                } else {
                    self.disks_read(true)
                }
            }
        }
    }

    fn disk_bar<'a>(&self, disk: &Disk) -> Element<'a, Parent> {
        let palette = self.tokens().palette;
        let mut pieces: Vec<(u64, u64, bool, String)> = disk
            .partitions
            .iter()
            .map(|p| {
                (
                    p.offset,
                    p.size,
                    true,
                    if p.label.is_empty() {
                        fs_name(&p.content).to_owned()
                    } else {
                        p.label.clone()
                    },
                )
            })
            .chain(
                disk.free
                    .iter()
                    .map(|f| (f.offset, f.size, false, String::new())),
            )
            .collect();
        pieces.sort_by_key(|(offset, ..)| *offset);
        if pieces.is_empty() {
            pieces.push((
                0,
                disk.size,
                !disk.content.is_empty(),
                fs_name(&disk.content).to_owned(),
            ));
        }
        let total = disk.size.max(1);
        let mut bar = row![].spacing(3).height(Length::Fixed(28.0));
        for (index, (_, size, used, name)) in pieces.into_iter().enumerate() {
            let portion =
                u16::try_from((size.saturating_mul(1000) / total).clamp(12, 1000)).unwrap_or(12);
            let fill = if !used {
                palette.surface_alt
            } else if disk.system {
                palette.surface_selected
            } else if index % 2 == 0 {
                palette.accent_soft
            } else {
                palette.surface_hover
            };
            let caption = if portion >= 90 && !name.is_empty() {
                format!("{name} · {}", size_text(size))
            } else {
                String::new()
            };
            bar = bar.push(
                container(enz_text(caption).size(TextSize::Caption).into_element())
                    .padding([4, 8])
                    .width(Length::FillPortion(portion))
                    .height(Length::Fill)
                    .align_y(Alignment::Center)
                    .clip(true)
                    .style(move |_| container::Style {
                        background: Some(fill.into()),
                        border: iced::Border {
                            radius: 6.0.into(),
                            width: if used { 0.0 } else { 1.0 },
                            color: palette.border_strong,
                        },
                        ..Default::default()
                    }),
            );
        }
        bar.into()
    }

    pub(super) fn disk_open_form(&self) -> Option<OpenForm> {
        let state = &self.system.disks;
        let form = state.form.as_ref()?;
        Some(OpenForm {
            name: format!("{form:?}"),
            opener: opener_id(form),
            busy: state.busy,
            close: wrap(DisksMessage::Cancel),
        })
    }

    /// The row under `opens`, with its form when one of those is open.
    fn disk_form_row<'a>(
        &'a self,
        row: impl Into<Element<'a, Parent>>,
        opens: &[Form],
    ) -> Element<'a, Parent> {
        match &self.system.disks.form {
            Some(form) if opens.contains(form) => self.disk_form(row.into(), form),
            _ => row.into(),
        }
    }

    fn disk_form<'a>(&'a self, opener: Element<'a, Parent>, form: &Form) -> Element<'a, Parent> {
        let state = &self.system.disks;
        let route_fs = "disks/form-fs";
        let route_table = "disks/form-table";
        let mut rows = column![];
        let (lead, confirm) = match form {
            Form::Check { repair, .. } => (
                tr(if *repair {
                    "shell-disks-repair-warning"
                } else {
                    "shell-disks-check-warning"
                })
                .to_owned(),
                tr(if *repair {
                    "shell-disks-repair"
                } else {
                    "shell-disks-check"
                }),
            ),
            Form::Format { name, mounted, .. } => (
                tr!(
                    if *mounted {
                        "shell-disks-format-lead-mounted"
                    } else {
                        "shell-disks-format-lead"
                    },
                    "arg0" => name.clone()
                ),
                tr("shell-disks-format"),
            ),
            Form::Create { .. } => (
                tr("shell-disks-create-detail").to_owned(),
                tr("shell-disks-create"),
            ),
            Form::Delete { name, mounted, .. } => (
                tr!(
                    if *mounted {
                        "shell-disks-delete-lead-mounted"
                    } else {
                        "shell-disks-delete-lead"
                    },
                    "arg0" => name.clone()
                ),
                tr("shell-disks-delete"),
            ),
            Form::Erase { name, .. } => (
                tr!("shell-disks-erase-lead", "arg0" => name.clone()),
                tr("shell-disks-erase"),
            ),
        };
        if matches!(form, Form::Format { .. } | Form::Create { .. }) {
            let choices: Vec<(String, Parent)> = FILESYSTEMS
                .iter()
                .map(|(fs, _)| {
                    (
                        fs_name(fs).to_owned(),
                        wrap(DisksMessage::Fs((*fs).to_owned())),
                    )
                })
                .collect();
            let mut name = enzui_widgets::text_field::enz_text_field(
                tr("shell-disks-name"),
                tr("shell-disks-name-placeholder"),
                &state.label,
                |text| wrap(DisksMessage::Label(text)),
            )
            .id("disks-label".into())
            .enabled(!state.busy);
            // Enter in this field must not erase anything.
            if matches!(form, Form::Create { .. }) {
                name = name.on_submit(wrap(DisksMessage::Confirm));
            }
            rows = rows.push(name.into_element());
            rows = rows.push(
                form_row(tr("shell-disks-file-system"))
                    .subtitle(match state.fs.as_str() {
                        "exfat" => tr("shell-disks-fs-exfat-detail"),
                        "vfat" => tr("shell-disks-fs-fat32-detail"),
                        "ntfs" => tr("shell-disks-fs-ntfs-detail"),
                        "btrfs" => tr("shell-disks-fs-btrfs-detail"),
                        _ => tr("shell-disks-fs-ext4-detail"),
                    })
                    .subtitle_wrap(true)
                    .value_menu(
                        fs_name(&state.fs).to_owned(),
                        self.menu.as_deref() == Some(route_fs),
                        Parent::Menu(route_fs.into(), true),
                        Parent::Menu(route_fs.into(), false),
                        choices,
                    )
                    .enabled(!state.busy)
                    .into_element(),
            );
        }
        if matches!(form, Form::Create { .. }) {
            rows = rows.push(
                enzui_widgets::text_field::enz_text_field(
                    tr("shell-disks-size-gb"),
                    "",
                    &state.size,
                    |text| wrap(DisksMessage::Size(text)),
                )
                .on_submit(wrap(DisksMessage::Confirm))
                .id("disks-size".into())
                .enabled(!state.busy)
                .into_element(),
            );
        }
        if matches!(form, Form::Erase { .. }) {
            let choices = vec![
                (
                    tr("shell-disks-table-gpt").to_owned(),
                    wrap(DisksMessage::Table("gpt".into())),
                ),
                (
                    tr("shell-disks-table-mbr").to_owned(),
                    wrap(DisksMessage::Table("dos".into())),
                ),
            ];
            rows = rows.push(
                form_row(tr("shell-disks-table"))
                    .subtitle(tr("shell-disks-table-detail"))
                    .subtitle_wrap(true)
                    .enabled(!state.busy)
                    .value_menu(
                        if state.table == "dos" {
                            tr("shell-disks-table-mbr")
                        } else {
                            tr("shell-disks-table-gpt")
                        },
                        self.menu.as_deref() == Some(route_table),
                        Parent::Menu(route_table.into(), true),
                        Parent::Menu(route_table.into(), false),
                        choices,
                    )
                    .into_element(),
            );
        }
        if matches!(form, Form::Check { .. }) {
            rows = rows.push(self.caption(tr("shell-disks-check-duration")));
        }
        if let Some(error) = &state.error {
            rows = rows.push(
                enz_banner(error.clone())
                    .tone(BannerTone::Danger)
                    .into_element(),
            );
        }
        let destructive = !matches!(
            form,
            Form::Create { .. } | Form::Check { repair: false, .. }
        );
        let confirm = enz_button(
            if state.busy {
                tr("shell-disks-working")
            } else {
                confirm
            },
            wrap(DisksMessage::Confirm),
        )
        .id("disks-confirm".into())
        .enabled(!state.busy);
        RowForm::new(opener, rows)
            .lead(lead)
            .destructive(destructive)
            .buttons(
                enz_button(tr("shell-cancel"), wrap(DisksMessage::Cancel))
                    .id("disks-cancel".into())
                    .enabled(!state.busy),
                confirm,
            )
            .view(self)
    }

    pub(super) fn disks_ready(&self) -> bool {
        !self.offers(enzimos_shell::platform::Feature::Disks) || self.system.disks.disks.is_some()
    }
    pub(super) fn storage_page<'a>(
        &'a self,
        body: iced::widget::Column<'a, Parent>,
    ) -> iced::widget::Column<'a, Parent> {
        if self.offers(enzimos_shell::platform::Feature::Disks) && self.storage.drive.is_some() {
            return self.disks_page(body);
        }
        let drives = self
            .system
            .disks
            .disks
            .as_ref()
            .and_then(|d| d.as_ref().ok());
        let body =
            body.push(self.storage_view(drives.map(Vec::as_slice), &self.system.disks.space));
        if self.storage.inside() {
            body
        } else {
            self.storage_cards(body)
        }
    }
    fn disks_page<'a>(
        &'a self,
        mut body: iced::widget::Column<'a, Parent>,
    ) -> iced::widget::Column<'a, Parent> {
        let route = "disks/list";
        let state = &self.system.disks;
        let disks = match &state.disks {
            None => {
                return body.push(
                    self.section_card_for(
                        route,
                        column![self.mark_setting(route, self.loading_row())],
                    )
                    .title(tr("shell-disks"))
                    .into_element(),
                );
            }
            Some(Err(error)) => {
                return body.push(
                    self.section_card_for(
                        route,
                        column![self.mark_setting(
                            route,
                            self.info_row(
                                "hard-drive",
                                tr("shell-disks-service-did-not-answer"),
                                error
                            )
                        )],
                    )
                    .title(tr("shell-disks"))
                    .into_element(),
                );
            }
            Some(Ok(disks)) => disks,
        };
        if let Some(done) = &state.done {
            body = body.push(
                enz_banner(done.clone())
                    .tone(BannerTone::Success)
                    .into_element(),
            );
        }
        let idle = |form: &Form| !state.busy && state.form.as_ref() != Some(form);
        // One button of a row, which opens a form under it.
        let button = |form: &Form, label: &'static str, kind: ButtonKind| {
            enz_button(tr(label), wrap(DisksMessage::Open(form.clone())))
                .kind(kind)
                .size(ButtonSize::Sm)
                .id(opener_id(form).into())
                .enabled(idle(form))
                .into_element()
        };
        for (disk_index, disk) in disks.iter().enumerate() {
            if self
                .storage
                .drive
                .as_ref()
                .is_some_and(|id| *id != disk.path && disks.iter().any(|d| d.path == *id))
            {
                continue;
            }
            let locked = disk.system || disk.read_only;
            let mut rows = column![self.disk_bar(disk)].spacing(6);
            let mut list = column![].spacing(2);
            if disk.system {
                list = list.push(self.info_row(
                    "lock",
                    tr("shell-disks-system-disk"),
                    tr("shell-disks-system-disk-detail"),
                ));
            }
            for (index, part) in disk.partitions.iter().enumerate() {
                let name = if !part.label.is_empty() {
                    part.label.clone()
                } else if !part.kind.is_empty() {
                    part.kind.clone()
                } else {
                    tr!("shell-disks-partition-n", "arg0" => format!("{}", part.number))
                };
                let mut subtitle = format!("{} · {}", fs_name(&part.content), size_text(part.size));
                if let Some(mount) = part.mounts.first() {
                    subtitle = format!(
                        "{subtitle} · {}",
                        tr!("shell-disks-mounted-at", "arg0" => mount.clone())
                    );
                }
                let mounted = !part.mounts.is_empty();
                let forms = [
                    Form::Format {
                        disk: disk.path.clone(),
                        path: part.path.clone(),
                        name: name.clone(),
                        mounted,
                        size: part.size,
                    },
                    Form::Delete {
                        disk: disk.path.clone(),
                        path: part.path.clone(),
                        name: name.clone(),
                        mounted,
                    },
                ];
                let control: Element<'a, Parent> = if locked || part.system {
                    self.status_badge(tr("shell-disks-in-use"), BadgeTone::Default)
                } else {
                    row![
                        button(&forms[0], "shell-disks-format", ButtonKind::Secondary),
                        button(
                            &forms[1],
                            "shell-disks-delete",
                            ButtonKind::DestructiveOutlined
                        ),
                    ]
                    .spacing(6)
                    .into()
                };
                let row = crate::settings_app::settings_row(name)
                    .accessory_width(if locked || part.system {
                        enzui_theme::text_scale::ui_px(140.0)
                    } else {
                        enzui_theme::text_scale::ui_px(200.0)
                    })
                    .subtitle(subtitle)
                    .icon("hard-drive")
                    .control(control)
                    .into_element();
                let row = self.disk_form_row(row, &forms);
                list = list.push(if disk_index == 0 && index == 0 {
                    self.mark_setting(route, row)
                } else {
                    row
                });
            }
            if !locked {
                let volumes = disk
                    .partitions
                    .iter()
                    .map(|p| (&p.path, &p.content, &p.label, p.size))
                    .chain(disk.table.is_empty().then_some((
                        &disk.path,
                        &disk.content,
                        &disk.label,
                        disk.size,
                    )));
                for (path, fs, label, size) in volumes {
                    if !matches!(fs.as_str(), "ext4" | "vfat" | "exfat" | "ntfs") {
                        continue;
                    }
                    let name = format!(
                        "{} · {} · {}",
                        if label.is_empty() {
                            path.rsplit('/').next().unwrap_or_default()
                        } else {
                            label
                        },
                        fs_name(fs),
                        size_text(size)
                    );
                    let forms = [false, true].map(|repair| Form::Check {
                        disk: disk.path.clone(),
                        path: path.clone(),
                        name: name.clone(),
                        repair,
                    });
                    let row = crate::settings_app::settings_row(tr("shell-disks-health"))
                        .subtitle(name.clone())
                        .icon("hard-drive")
                        .accessory_width(enzui_theme::text_scale::ui_px(200.0))
                        .control(
                            row![
                                button(&forms[0], "shell-disks-check", ButtonKind::Secondary),
                                button(&forms[1], "shell-disks-repair", ButtonKind::Secondary),
                            ]
                            .spacing(6),
                        )
                        .into_element();
                    list = list.push(self.disk_form_row(row, &forms));
                }
            }
            if disk.partitions.is_empty() && !disk.table.is_empty() && disk.free.is_empty() {
                list = list.push(self.info_row("hard-drive", tr("shell-disks-no-partitions"), ""));
            }
            if disk.table.is_empty() && !disk.content.is_empty() && !locked {
                let form = Form::Format {
                    disk: disk.path.clone(),
                    path: disk.path.clone(),
                    name: disk.name.clone(),
                    mounted: false,
                    size: disk.size,
                };
                let row = crate::settings_app::settings_row(if disk.label.is_empty() {
                    fs_name(&disk.content).to_owned()
                } else {
                    disk.label.clone()
                })
                .subtitle(format!(
                    "{} · {}",
                    fs_name(&disk.content),
                    tr("shell-disks-no-partition-table")
                ))
                .icon("hard-drive")
                .control(button(&form, "shell-disks-format", ButtonKind::Secondary))
                .into_element();
                list = list.push(self.disk_form_row(row, &[form]));
            }
            for free in &disk.free {
                let form = Form::Create {
                    disk: disk.path.clone(),
                    table: disk.table.clone(),
                    offset: free.offset,
                    max: free.size,
                };
                let mut row = crate::settings_app::settings_row(tr("shell-disks-unallocated"))
                    .subtitle(size_text(free.size))
                    .icon("square-dashed");
                if !locked {
                    row = row.control(button(&form, "shell-disks-create", ButtonKind::Secondary));
                }
                list = list.push(self.disk_form_row(row.into_element(), &[form]));
            }
            if !locked {
                let form = Form::Erase {
                    disk: disk.path.clone(),
                    name: disk.name.clone(),
                };
                let row = crate::settings_app::settings_row(tr("shell-disks-erase-disk"))
                    .subtitle(tr("shell-disks-erase-disk-detail"))
                    .icon("eraser")
                    .control(button(
                        &form,
                        "shell-disks-erase",
                        ButtonKind::DestructiveOutlined,
                    ))
                    .into_element();
                list = list.push(self.disk_form_row(row, &[form]));
            }
            rows = rows.push(list);
            let kind = if disk.removable {
                if disk.bus == "usb" {
                    tr("shell-disks-usb-drive")
                } else {
                    tr("shell-disks-removable")
                }
            } else {
                tr("shell-disks-internal")
            };
            let table = match disk.table.as_str() {
                "gpt" => " · GPT",
                "dos" => " · MBR",
                _ => "",
            };
            let description = format!("{} · {kind}{table}", size_text(disk.size));
            body = body.push(
                self.section_card_for(route, rows)
                    .title(&disk.name)
                    .description(&description)
                    .into_element(),
            );
        }
        body
    }
}
