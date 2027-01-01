use super::*;
use enzimos_shell::hardware_drivers::{
    self as hw, Background, Change, Driver, KernelState, Licence, Policy, State, Status,
};
use enzimos_shell::i18n::tr;
use enzimos_shell::system_settings::enzimos::Planned;
use enzimos_shell::tr;
use enzui_widgets::button::{ButtonKind, ButtonSize, enz_button};
use iced::widget::{column, row};

/// Additional drivers shown on the Updates page.
#[derive(Default)]
pub(super) struct Drivers {
    pub(super) status: Option<Result<Status, String>>,
    loading: bool,
    epoch: u64,
    /// The driver being changed and how.
    job: Option<(String, Change)>,
    /// The reviewed plan waiting for confirmation.
    plan: Option<Planned>,
    /// The approved change is running.
    running: bool,
    details: bool,
    /// The driver being built again, and its kernel.
    rebuilding: Option<(String, String)>,
    /// The last change: driver title and outcome.
    outcome: Option<(String, Result<Change, String>)>,
}

#[derive(Clone, Debug)]
pub(in crate::settings_app) enum DriversMessage {
    Read(u64, Result<Status, String>),
    Change(String, Change),
    Planned(Result<Planned, String>),
    Details(bool),
    Confirm,
    Cancel,
    Changed(Result<(), String>),
    Rebuild(String, String),
    Rebuilt(Result<(), String>),
    OpenLog(String),
}

fn wrap(message: DriversMessage) -> Parent {
    Parent::System(Message::Drivers(message))
}

fn licence_badge(licence: Licence) -> (&'static str, BadgeTone) {
    match licence {
        Licence::Free => (tr("shell-driver-free"), BadgeTone::Success),
        Licence::Community => (tr("shell-driver-community"), BadgeTone::Default),
        Licence::Proprietary => (tr("shell-driver-proprietary"), BadgeTone::Warning),
    }
}

/// The download a driver needs, with the shared build tools named once.
fn size_line(driver: &Driver, status: &Status) -> Option<String> {
    let own = driver.download_bytes?;
    let tools = status
        .build_tools
        .as_ref()
        .filter(|_| driver.uses_build_tools)
        .map(|tools| tools.download_bytes)
        .filter(|bytes| *bytes > 0);
    Some(match tools {
        Some(tools) => tr!(
            "shell-driver-download-with-tools",
            "size" => hw::size_text(own),
            "tools" => hw::size_text(tools)
        ),
        None => tr!("shell-driver-download", "size" => hw::size_text(own)),
    })
}

fn state_line(driver: &Driver, status: &Status) -> String {
    let kernel = || {
        driver
            .attention()
            .map(|kernel| kernel.pkgbase.clone())
            .unwrap_or_default()
    };
    match driver.state {
        State::InUse => tr("shell-driver-in-use").to_owned(),
        State::RestartNeeded => tr("shell-driver-restart-needed").to_owned(),
        State::NotNeeded => tr("shell-driver-not-needed").to_owned(),
        State::Building => tr!("shell-driver-building", "kernel" => kernel()),
        State::BuildFailed => tr!("shell-driver-build-failed", "kernel" => kernel()),
        State::HeadersMissing => tr!("shell-driver-headers-missing", "kernel" => kernel()),
        State::NotBuilt => tr!("shell-driver-not-built", "kernel" => kernel()),
        State::Available => {
            // Offered drivers never install by themselves, removed or not.
            let lead = if driver.policy != Policy::Automatic {
                None
            } else if driver.dismissed {
                Some(tr("shell-driver-removed-by-you"))
            } else {
                match driver.background {
                    Some(Background::Pending) => Some(tr("shell-driver-installs-automatically")),
                    Some(Background::DeferredMetered) => Some(tr("shell-driver-waits-unmetered")),
                    _ => None,
                }
            };
            let size = size_line(driver, status);
            match (lead, size) {
                (Some(lead), Some(size)) => format!("{lead} · {size}"),
                (Some(lead), None) => lead.to_owned(),
                (None, Some(size)) => size,
                (None, None) => tr("shell-driver-available").to_owned(),
            }
        }
    }
}

/// Kernels this DKMS driver is built for, when it is built for more than none.
fn kernels_line(driver: &Driver) -> Option<String> {
    let built = driver
        .kernels
        .iter()
        .filter(|kernel| kernel.state == KernelState::Built)
        .map(|kernel| kernel.pkgbase.as_str())
        .collect::<Vec<_>>();
    (!built.is_empty()).then(|| tr!("shell-driver-built-for", "kernels" => built.join(", ")))
}

impl SettingsApp {
    pub(super) fn drivers_available(&self) -> bool {
        enzimos_shell::platform::shows(self.system.platform.as_ref(), hw::SETTINGS_ROUTE)
    }

    pub(super) fn drivers_loaded(&self) -> bool {
        !self.drivers_available() || self.system.drivers.status.is_some()
    }

    pub(super) fn drivers_read(&mut self, force: bool) -> Task<Parent> {
        if !self.drivers_available() {
            return Task::none();
        }
        let state = &mut self.system.drivers;
        if self.system.backend.demo {
            if state.status.is_some() {
                return Task::none();
            }
            state.status = Some(Ok(hw::demo()));
            // Screenshots open a review or outcome directly: `CHANGE:PACKAGE[:confirm]`.
            let action = std::env::var("ENZUI_DRIVERS_DEMO_ACTION").unwrap_or_default();
            let mut parts = action.split(':');
            let change = match parts.next() {
                Some("install") => Change::Install,
                Some("remove") => Change::Remove,
                Some("headers") => Change::Headers,
                _ => return Task::none(),
            };
            let package = parts.next().unwrap_or_default().to_owned();
            let open = Task::done(wrap(DriversMessage::Change(package, change)));
            return if parts.next() == Some("confirm") {
                open.chain(Task::done(wrap(DriversMessage::Confirm)))
            } else {
                open
            };
        }
        if state.loading
            || state.job.is_some()
            || state.rebuilding.is_some()
            || !(force || state.status.is_none())
        {
            return Task::none();
        }
        let Some(epoch) = state.epoch.checked_add(1) else {
            return Task::none();
        };
        state.epoch = epoch;
        state.loading = true;
        Task::perform(hw::read(), move |status| {
            wrap(DriversMessage::Read(epoch, status))
        })
    }

    pub(super) fn drivers_message(&mut self, message: DriversMessage) -> Task<Parent> {
        let demo = self.system.backend.demo;
        let writes = self.system_writes();
        if !writes
            && matches!(
                message,
                DriversMessage::Change(..) | DriversMessage::Confirm | DriversMessage::Rebuild(..)
            )
        {
            self.error = Some(tr("shell-system-changes-are-off-in-this-preview").into());
            return Task::none();
        }
        let state = &mut self.system.drivers;
        match message {
            DriversMessage::Read(epoch, status) => {
                if epoch == state.epoch {
                    state.loading = false;
                    state.status = Some(status);
                }
                Task::none()
            }
            DriversMessage::Change(package, change) => {
                if state.job.is_some() || state.rebuilding.is_some() || self.closing {
                    return Task::none();
                }
                state.outcome = None;
                state.details = false;
                state.job = Some((package.clone(), change));
                if demo {
                    state.plan = Some(hw::demo_plan(&package, change));
                    return Task::none();
                }
                Task::perform(hw::plan(package, change), |result| {
                    wrap(DriversMessage::Planned(result))
                })
            }
            DriversMessage::Planned(result) => {
                match result {
                    Ok(plan) => state.plan = Some(plan),
                    Err(error) => {
                        let package = state.job.take().map(|(package, _)| package);
                        let title = self.driver_title(package.as_deref());
                        self.system.drivers.outcome = Some((title, Err(error)));
                    }
                }
                Task::none()
            }
            DriversMessage::Details(open) => {
                state.details = open;
                Task::none()
            }
            DriversMessage::Cancel => {
                state.plan = None;
                state.job = None;
                Task::none()
            }
            DriversMessage::Confirm => {
                let (Some((_, change)), Some(plan)) = (state.job.clone(), state.plan.take()) else {
                    return Task::none();
                };
                state.running = true;
                if demo {
                    return Task::done(wrap(DriversMessage::Changed(Ok(()))));
                }
                Task::perform(hw::change(plan, change), |result| {
                    wrap(DriversMessage::Changed(result))
                })
            }
            DriversMessage::Changed(result) => {
                state.running = false;
                let job = state.job.take();
                let title = self.driver_title(job.as_ref().map(|(package, _)| package.as_str()));
                let package = job.as_ref().map(|(package, _)| package.clone());
                let change = job.map_or(Change::Install, |(_, change)| change);
                if demo
                    && result.is_ok()
                    && let (Some(package), Some(Ok(status))) =
                        (package, self.system.drivers.status.as_mut())
                {
                    hw::demo_apply(status, &package, change);
                }
                self.system.drivers.outcome = Some((title, result.map(|()| change)));
                if demo {
                    Task::none()
                } else {
                    self.drivers_read(true)
                }
            }
            DriversMessage::Rebuild(package, kernel) => {
                if state.job.is_some() || state.rebuilding.is_some() || self.closing {
                    return Task::none();
                }
                state.outcome = None;
                state.rebuilding = Some((package.clone(), kernel.clone()));
                Task::perform(hw::rebuild(package, kernel), |result| {
                    wrap(DriversMessage::Rebuilt(result))
                })
            }
            DriversMessage::Rebuilt(result) => {
                let job = state.rebuilding.take();
                let title = self.driver_title(job.as_ref().map(|(package, _)| package.as_str()));
                self.system.drivers.outcome = Some((title, result.map(|()| Change::Headers)));
                self.drivers_read(true)
            }
            DriversMessage::OpenLog(path) => {
                // Only build logs that the status named are opened.
                if !path.starts_with("/var/lib/dkms/") || !path.ends_with("/make.log") {
                    return Task::none();
                }
                Task::perform(
                    async move {
                        let _ = tokio::process::Command::new("xdg-open")
                            .arg(path)
                            .stdin(std::process::Stdio::null())
                            .stdout(std::process::Stdio::null())
                            .stderr(std::process::Stdio::null())
                            .status()
                            .await;
                    },
                    |()| Parent::Noop,
                )
            }
        }
    }

    fn driver_title(&self, package: Option<&str>) -> String {
        self.system
            .drivers
            .status
            .as_ref()
            .and_then(|status| status.as_ref().ok())
            .and_then(|status| {
                status
                    .drivers
                    .iter()
                    .find(|driver| Some(driver.package.as_str()) == package)
            })
            .map(|driver| driver.title().to_owned())
            .unwrap_or_default()
    }

    fn driver_control<'a>(&self, driver: &'a Driver, enabled: bool) -> Element<'a, Parent> {
        let state = &self.system.drivers;
        let (label, tone) = licence_badge(driver.licence);
        let mut controls = row![self.status_badge(label, tone)]
            .spacing(8)
            .align_y(iced::Alignment::Center);
        let button = |label: &str, message: DriversMessage, kind: ButtonKind, id: String| {
            enz_button(label.to_owned(), wrap(message))
                .kind(kind)
                .size(ButtonSize::Sm)
                .id(id.into())
                .enabled(enabled)
                .into_element()
        };
        let package = driver.package.clone();
        let attention = driver.attention().map(|kernel| kernel.release.clone());
        let busy = state
            .job
            .as_ref()
            .is_some_and(|(p, _)| *p == driver.package)
            || state
                .rebuilding
                .as_ref()
                .is_some_and(|(p, _)| *p == driver.package);
        if busy {
            return controls.into();
        }
        match driver.state {
            State::Available => {
                controls = controls.push(button(
                    tr("shell-install"),
                    DriversMessage::Change(package, Change::Install),
                    ButtonKind::Primary,
                    format!("driver-install-{}", driver.id),
                ));
            }
            State::HeadersMissing if !driver.headers_needed.is_empty() => {
                controls = controls.push(button(
                    tr("shell-driver-fix"),
                    DriversMessage::Change(package, Change::Headers),
                    ButtonKind::Primary,
                    format!("driver-fix-{}", driver.id),
                ));
            }
            State::BuildFailed | State::NotBuilt if attention.is_some() => {
                controls = controls.push(button(
                    tr("shell-driver-retry"),
                    DriversMessage::Rebuild(package, attention.unwrap_or_default()),
                    ButtonKind::Primary,
                    format!("driver-retry-{}", driver.id),
                ));
            }
            _ if driver.removable => {
                controls = controls.push(button(
                    tr("shell-remove"),
                    DriversMessage::Change(package, Change::Remove),
                    ButtonKind::Secondary,
                    format!("driver-remove-{}", driver.id),
                ));
            }
            _ => {}
        }
        controls.into()
    }

    fn driver_review<'a>(&'a self, driver: &'a Driver) -> Option<Element<'a, Parent>> {
        let state = &self.system.drivers;
        let (package, change) = state.job.as_ref()?;
        if *package != driver.package {
            return None;
        }
        if state.running {
            return None;
        }
        let Some(plan) = &state.plan else {
            let busy = match change {
                Change::Remove => tr("shell-driver-removing"),
                _ => tr("shell-driver-preparing"),
            };
            return Some(
                crate::settings_app::settings_row(busy.to_owned())
                    .icon("loader")
                    .enabled(false)
                    .into_element(),
            );
        };
        let count = hw::package_count(plan, *change) as i64;
        let summary = match change {
            Change::Remove => tr!("shell-driver-review-remove", "count" => count),
            _ => tr!("shell-driver-review-install", "count" => count),
        };
        let note = match (change, driver.licence) {
            (Change::Install, Licence::Proprietary) => Some(tr("shell-driver-note-proprietary")),
            (Change::Install, Licence::Community) => Some(tr("shell-driver-note-community")),
            (Change::Remove, _) if driver.detected => Some(tr("shell-driver-note-remove")),
            _ => None,
        };
        let (confirm, kind) = match change {
            Change::Remove => (tr("shell-remove"), ButtonKind::Destructive),
            Change::Headers => (tr("shell-driver-fix"), ButtonKind::Accent),
            Change::Install => (tr("shell-install"), ButtonKind::Accent),
        };
        let mut review = crate::settings_app::settings_row(summary)
            .icon("package")
            .control(
                row![
                    enz_button(tr("shell-cancel"), wrap(DriversMessage::Cancel))
                        .kind(ButtonKind::Secondary)
                        .size(ButtonSize::Sm)
                        .id("driver-review-cancel".into()),
                    enz_button(confirm, wrap(DriversMessage::Confirm))
                        .kind(kind)
                        .size(ButtonSize::Sm)
                        .id("driver-review-confirm".into())
                        .enabled(self.system_writes()),
                ]
                .spacing(8),
            )
            .subtitle_wrap(true);
        if let Some(note) = note {
            review = review.subtitle(note);
        }
        let mut details = column![
            review.into_element(),
            enzui_widgets::disclosure::enz_disclosure(tr("shell-details"), state.details, |open| {
                wrap(DriversMessage::Details(open))
            })
            .id_prefix("driver-details")
            .into_element()
        ]
        .spacing(2);
        if state.details
            && let Some(packages) = hw::package_details(plan, *change)
        {
            details = details.push(
                iced::widget::container(
                    enzui_widgets::text::enz_text(packages)
                        .size(enzui_widgets::text::TextSize::Footnote)
                        .muted_on(self.tokens().palette.surface)
                        .wrap(true)
                        .into_element(),
                )
                .padding(iced::Padding::ZERO.left(28.0).bottom(6.0)),
            );
        }
        Some(details.into())
    }

    pub(super) fn drivers_card<'a>(&'a self) -> Element<'a, Parent> {
        let route = hw::SETTINGS_ROUTE;
        let state = &self.system.drivers;
        if matches!(&state.status, Some(Ok(status)) if !status.available)
            && enzimos_shell::platform::shows(None, "googlebook")
        {
            let row = self.info_row(
                "cpu",
                tr("shell-additional-drivers"),
                tr("shell-drivers-unsupported"),
            );
            return self
                .section_card_for(route, self.mark_setting(route, row))
                .into_element();
        }
        let mut rows = column![].spacing(2);
        // The rows are marked as a whole below; a second mark with the same
        // id makes a section link ambiguous, so it would not scroll.
        match &state.status {
            None => rows = rows.push(self.loading_row()),
            Some(Err(error)) => {
                rows = rows.push(self.info_row("cpu", tr("shell-drivers-did-not-answer"), error));
            }
            Some(Ok(status)) if status.drivers.is_empty() => {
                rows = rows.push(self.info_row(
                    "circle-check",
                    tr("shell-drivers-none"),
                    tr("shell-drivers-none-detail"),
                ));
            }
            Some(Ok(status)) => {
                let idle = state.job.is_none() && state.rebuilding.is_none();
                let enabled =
                    status.available && !status.restart_first && idle && self.system_writes();
                if status.available && status.restart_first {
                    rows = rows.push(
                        crate::settings_app::settings_row(tr("shell-live-restart-title"))
                            .icon("rotate-ccw")
                            .subtitle(self.live_restart_detail())
                            .subtitle_wrap(true)
                            .control(
                                enz_button(tr("shell-restart-now"), Parent::System(Message::Reboot))
                                    .kind(ButtonKind::Primary)
                                    .size(ButtonSize::Sm)
                                    .id("drivers-restart".into())
                                    .enabled(idle && self.system_writes())
                                    .into_element(),
                            )
                            .into_element(),
                    );
                }
                if !status.available {
                    rows = rows.push(self.info_row(
                        "circle-alert",
                        tr("shell-drivers-unavailable"),
                        tr("shell-drivers-unavailable-detail"),
                    ));
                }
                for driver in &status.drivers {
                    let rebuilding = state
                        .rebuilding
                        .as_ref()
                        .filter(|(package, _)| *package == driver.package);
                    let installing = state
                        .job
                        .as_ref()
                        .filter(|(package, _)| *package == driver.package)
                        .filter(|_| state.running);
                    let mut lines = vec![driver.description().to_owned()];
                    let line = if let Some((_, kernel)) = rebuilding {
                        let base = driver
                            .kernels
                            .iter()
                            .find(|k| &k.release == kernel)
                            .map_or(kernel.as_str(), |k| k.pkgbase.as_str());
                        tr!("shell-driver-building", "kernel" => base.to_owned())
                    } else if let Some((_, change)) = installing {
                        match change {
                            Change::Remove => tr("shell-driver-removing").to_owned(),
                            _ => tr("shell-driver-installing").to_owned(),
                        }
                    } else {
                        state_line(driver, status)
                    };
                    lines.push(line);
                    if driver.installed()
                        && !matches!(driver.state, State::NotNeeded)
                        && let Some(kernels) = kernels_line(driver)
                    {
                        lines.push(kernels);
                    }
                    let icon = if matches!(driver.state, State::BuildFailed | State::HeadersMissing)
                    {
                        "triangle-alert"
                    } else {
                        driver.icon()
                    };
                    let entry = crate::settings_app::settings_row(driver.title())
                        .icon(icon)
                        .subtitle(lines.join("\n"))
                        .subtitle_wrap(true)
                        .control(self.driver_control(driver, enabled));
                    rows = rows.push(entry.into_element());
                    if driver.state == State::BuildFailed
                        && let Some(log) = driver.attention().and_then(|k| k.log.clone())
                    {
                        rows = rows.push(
                            crate::settings_app::settings_row(tr("shell-driver-build-log"))
                                .icon("file-text")
                                .action(
                                    tr("shell-driver-view-log"),
                                    wrap(DriversMessage::OpenLog(log)),
                                )
                                .into_element(),
                        );
                    }
                    if let Some(review) = self.driver_review(driver) {
                        rows = rows.push(review);
                    }
                }
            }
        }
        let mut card = column![].spacing(8);
        if let Some((name, outcome)) = &state.outcome {
            let (tone, text) = match outcome {
                Ok(Change::Remove) => (
                    BannerTone::Success,
                    tr!("shell-driver-removed", "name" => name.clone()),
                ),
                Ok(_) => (
                    BannerTone::Info,
                    tr!("shell-driver-installed-restart", "name" => name.clone()),
                ),
                Err(error) => (BannerTone::Danger, error.clone()),
            };
            card = card.push(enz_banner(text).tone(tone).into_element());
        }
        card = card.push(self.mark_setting(route, rows));
        self.section_card_for(route, card)
            .title(tr("shell-additional-drivers"))
            .description(tr("shell-additional-drivers-description"))
            .into_element()
    }
}
