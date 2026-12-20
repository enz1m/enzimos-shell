use enzimos_shell::{
    i18n::{self, tr},
    system_dialog,
    system_settings::{
        SystemSettings,
        live_updates::{Activation, Installed, Overview, Package, Provider, Review, RuntimeDamage},
    },
};
use enzui_core::file_tree_watch::DirectoryWatchService;
use enzui_theme::{EnzTheme, WeightRung};
use enzui_widgets::{
    button::{ButtonKind, enz_button},
    divider::enz_divider,
    icon::enz_icon,
    scroll_view::enz_scroll_view,
    spinner::enz_spinner,
    text::{TextSize, enz_text},
};
use iced::{
    Alignment, Border, Element, Length, Subscription, Task,
    widget::{Space, column, container, operation, row},
    window,
};
use std::path::Path;
use std::time::Duration;

const APP_ID: &str = "dev.enzim.SystemRepair";
const PACKAGE_LIST_HEIGHT: f32 = 200.0;

#[derive(Clone, Debug)]
struct MeteredPlan {
    damage: RuntimeDamage,
    count: u64,
    download_bytes: Option<u64>,
}

#[derive(Clone, Debug)]
struct Plan {
    digest: String,
    damage: RuntimeDamage,
    count: u64,
    removals: u64,
    download_bytes: Option<u64>,
    predicted: Option<Activation>,
    packages: Vec<Package>,
    removed: Vec<Package>,
    action: &'static str,
}

#[derive(Clone, Debug)]
enum Step {
    Download(MeteredPlan),
    Install(Plan),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    RestartRequired,
    SignOutRequired,
    Repaired,
    Verified,
    ReviewChanged,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ErrorState {
    title: String,
    detail: String,
    retryable: bool,
}

#[derive(Clone, Debug)]
enum PlanOutcome {
    Step(Step),
    Complete(Outcome),
    Error(ErrorState),
}

#[derive(Clone, Debug)]
enum ApplyStop {
    Complete(Outcome),
    Error(ErrorState),
    Stale,
}

#[derive(Clone, Debug)]
enum Phase {
    Checking,
    Ready(Step),
    Installing(Plan),
    Complete(Outcome),
    Error(ErrorState),
}

fn size_text(bytes: Option<u64>) -> String {
    match bytes {
        Some(0) => tr("shell-runtime-cached").into(),
        Some(n) => format!(
            "{} · {}",
            tr("shell-runtime-download"),
            enzimos_shell::disks::size_text(n)
        ),
        None => String::new(),
    }
}

fn activation_text(predicted: Option<&Activation>) -> &'static str {
    tr(match predicted {
        Some(Activation::Restart(_)) => "shell-live-predict-restart",
        Some(Activation::SignOut(_)) => "shell-live-predict-sign-out",
        None => "shell-live-predict-none",
    })
}

fn plan_explanation(action: &'static str) -> &'static str {
    tr(match action {
        "shell-live-repair" => "shell-runtime-explain-repair",
        "shell-runtime-update" => "shell-runtime-explain-update",
        _ => "shell-runtime-explain-install",
    })
}

fn repairing_title(damage: RuntimeDamage) -> &'static str {
    tr(match damage {
        RuntimeDamage::Desktop => "shell-runtime-repairing-desktop",
        RuntimeDamage::Services => "shell-runtime-repairing-services",
        RuntimeDamage::Both => "shell-runtime-repairing-both",
    })
}

fn plan(view: Overview) -> PlanOutcome {
    if view.restart_required() {
        return PlanOutcome::Complete(Outcome::RestartRequired);
    }
    if view.recovery_required
        || view.interrupted
        || view.preview
        || view.provider != Provider::Managed
    {
        return PlanOutcome::Error(ErrorState {
            title: tr("shell-runtime-incomplete").into(),
            detail: tr("shell-runtime-recovery").into(),
            retryable: false,
        });
    }
    if view.incomplete {
        let detail = match view.damage {
            Some(damage) => format!("{} {}", damage.detail(), tr("shell-runtime-retry")),
            None => tr("shell-runtime-retry").into(),
        };
        return PlanOutcome::Error(ErrorState {
            title: tr("shell-runtime-incomplete").into(),
            detail,
            retryable: true,
        });
    }
    let Some(damage) = view.damage else {
        return PlanOutcome::Complete(Outcome::Verified);
    };
    if view.running {
        return PlanOutcome::Error(ErrorState {
            title: tr("shell-runtime-review").into(),
            detail: tr("shell-runtime-retry").into(),
            retryable: true,
        });
    }
    if let Review::Metered {
        count,
        download_bytes,
    } = view.review
    {
        return PlanOutcome::Step(Step::Download(MeteredPlan {
            damage,
            count,
            download_bytes,
        }));
    }
    let Some(action) = view.runtime_action else {
        return PlanOutcome::Error(ErrorState {
            title: tr("shell-runtime-review").into(),
            detail: tr("shell-runtime-retry").into(),
            retryable: true,
        });
    };
    let Review::Available {
        count,
        removals,
        download_bytes,
        packages,
        removed,
        review_sha256,
        predicted,
    } = view.review
    else {
        return PlanOutcome::Error(ErrorState {
            title: tr("shell-runtime-review").into(),
            detail: tr("shell-runtime-retry").into(),
            retryable: true,
        });
    };
    if count == 0 || count != packages.len() as u64 || removals != removed.len() as u64 {
        return PlanOutcome::Error(ErrorState {
            title: tr("shell-runtime-review").into(),
            detail: tr("shell-runtime-retry").into(),
            retryable: true,
        });
    }
    let action = if count == 1 && removals == 0 && action == "shell-runtime-install" {
        "shell-live-repair"
    } else {
        action
    };
    PlanOutcome::Step(Step::Install(Plan {
        digest: review_sha256,
        damage,
        count,
        removals,
        download_bytes,
        predicted,
        packages,
        removed,
        action,
    }))
}

fn reread_for_apply(view: Overview, expected: &str) -> Result<Plan, ApplyStop> {
    match plan(view) {
        PlanOutcome::Step(Step::Install(current)) if current.digest == expected => Ok(current),
        PlanOutcome::Complete(done) => Err(ApplyStop::Complete(done)),
        PlanOutcome::Error(err) => Err(ApplyStop::Error(err)),
        PlanOutcome::Step(_) => Err(ApplyStop::Stale),
    }
}

fn installed_outcome(installed: Installed, sign_out: bool) -> Outcome {
    match installed {
        Installed::AppliedRestart => Outcome::RestartRequired,
        Installed::Applied if sign_out => Outcome::SignOutRequired,
        Installed::Applied => Outcome::Repaired,
        Installed::NothingToDo | Installed::ReviewChanged => Outcome::ReviewChanged,
    }
}

async fn read(settings: &SystemSettings) -> Result<Overview, ErrorState> {
    settings
        .live_updates()
        .await
        .ok_or_else(|| ErrorState {
            title: tr("shell-runtime-incomplete").into(),
            detail: tr("shell-runtime-recovery").into(),
            retryable: false,
        })?
        .map_err(|detail| ErrorState {
            title: tr("shell-live-check-failed-title").into(),
            detail,
            retryable: true,
        })
}

async fn check(allow_metered: bool) -> PlanOutcome {
    let settings = SystemSettings::from_environment();
    let view = match read(&settings).await {
        Ok(view) => view,
        Err(error) => return PlanOutcome::Error(error),
    };
    if view.recovery_required
        || view.restart_required()
        || view.preview
        || view.interrupted
        || view.provider != Provider::Managed
    {
        return plan(view);
    }
    if let Err(detail) = settings.live_check(Provider::Managed, allow_metered).await {
        return PlanOutcome::Error(ErrorState {
            title: tr("shell-live-check-failed-title").into(),
            detail,
            retryable: true,
        });
    }
    match read(&settings).await {
        Ok(view) => plan(view),
        Err(error) => PlanOutcome::Error(error),
    }
}

async fn apply(expected: String) -> Result<Outcome, ApplyStop> {
    let settings = SystemSettings::from_environment();
    let view = read(&settings).await.map_err(ApplyStop::Error)?;
    let current = reread_for_apply(view, &expected)?;
    let sign_out = matches!(current.predicted, Some(Activation::SignOut(_)));
    let mut pending = None;
    let result = settings
        .live_install(Provider::Managed, &expected, |_| {}, &mut pending)
        .await;
    let installed = if let Some(request) = pending {
        read(&settings)
            .await
            .ok()
            .and_then(|view| view.receipt_result(&request))
            .unwrap_or(result)
    } else {
        result
    }
    .map_err(|detail| {
        ApplyStop::Error(ErrorState {
            title: tr("shell-live-failed-title").into(),
            detail,
            retryable: true,
        })
    })?;
    Ok(installed_outcome(installed, sign_out))
}

fn appearance_from(
    settings_store: Option<&enzimos_shell::settings::Store>,
    theme_paths: &enzui_core::theme_file::ThemePaths,
) -> EnzTheme {
    use enzui_theme::EnzThemeMode;

    let light = settings_store
        .and_then(|s| s.load().ok())
        .is_some_and(|s| s.light);
    let (mut theme, mode) = if light {
        (EnzTheme::light(), EnzThemeMode::Light)
    } else {
        (EnzTheme::dark(), EnzThemeMode::Dark)
    };
    enzimos_shell::theme_store::Store::read(theme_paths)
        .document()
        .apply(&mut theme, mode);
    theme
}

fn appearance() -> EnzTheme {
    let store = enzimos_shell::settings::Store::from_environment();
    let paths = enzui_core::theme_file::ThemePaths::from_env();
    appearance_from(store.as_ref(), &paths)
}

fn watch_appearance() -> Option<DirectoryWatchService> {
    use enzui_core::file_tree_watch::linux::LinuxInotifyBackend;

    let service = DirectoryWatchService::new(LinuxInotifyBackend::new().ok()?);
    let mut watching = false;
    if let Some(dir) = enzimos_shell::settings::Store::from_environment()
        .and_then(|store| store.path().parent().map(Path::to_path_buf))
        && dir.is_dir()
        && service.watch(dir).is_ok()
    {
        watching = true;
    }
    if let Some(dir) = enzui_core::theme_file::ThemePaths::from_env()
        .candidates()
        .into_iter()
        .next()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        && dir.is_dir()
        && !service.watched_paths().contains(&dir)
        && service.watch(dir).is_ok()
    {
        watching = true;
    }
    watching.then_some(service)
}

fn watch_missing_theme_dir(service: Option<&DirectoryWatchService>) {
    let Some(service) = service else {
        return;
    };
    if let Some(dir) = enzui_core::theme_file::ThemePaths::from_env()
        .candidates()
        .into_iter()
        .next()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        && dir.is_dir()
        && !service.watched_paths().contains(&dir)
    {
        let _ = service.watch(dir);
    }
}

#[derive(Clone, Debug)]
enum Message {
    Checked(PlanOutcome),
    Approve,
    Download,
    Retry,
    Toggle,
    Scroll(f32),
    Done(Result<Outcome, ApplyStop>),
    Appearance,
    Shown,
    Closed(window::Id),
    Close,
}

struct Prompt {
    window: window::Id,
    height: f32,
    phase: Phase,
    expanded: bool,
    theme: EnzTheme,
    watch: Option<DirectoryWatchService>,
}

fn keyboard(
    event: iced::Event,
    _status: iced::event::Status,
    _window: iced::window::Id,
) -> Option<Message> {
    use iced::keyboard::{Event, Key, key::Named};
    if let iced::Event::Keyboard(Event::KeyPressed {
        key: Key::Named(key),
        ..
    }) = &event
    {
        match key {
            Named::Escape => return Some(Message::Close),
            Named::PageUp => return Some(Message::Scroll(-120.0)),
            Named::PageDown => return Some(Message::Scroll(120.0)),
            _ => {}
        }
    }
    None
}

fn focus_target_for_phase(phase: &Phase) -> Option<&'static str> {
    match phase {
        Phase::Ready(_) => Some("repair-cancel"),
        Phase::Complete(Outcome::ReviewChanged) => Some("repair-retry"),
        Phase::Complete(_) => Some("repair-close"),
        Phase::Error(err) if err.retryable => Some("repair-retry"),
        Phase::Error(_) => Some("repair-close"),
        Phase::Checking | Phase::Installing(_) => None,
    }
}

impl Prompt {
    fn boot() -> (Self, Task<Message>) {
        let mut prompt = Self {
            window: window::Id::unique(),
            height: 0.0,
            phase: Phase::Checking,
            expanded: false,
            theme: appearance(),
            watch: watch_appearance(),
        };
        prompt.height = system_dialog::height(prompt.measured_body(), 200.0);
        let (id, open) = window::open(system_dialog::window_settings(APP_ID, prompt.height));
        prompt.window = id;
        (
            prompt,
            Task::batch([
                open.map(|_| Message::Shown),
                Task::perform(check(false), Message::Checked),
            ]),
        )
    }

    #[cfg(test)]
    fn new() -> (Self, Task<Message>) {
        (
            Self {
                window: window::Id::unique(),
                height: 200.0,
                phase: Phase::Checking,
                expanded: false,
                theme: appearance(),
                watch: None,
            },
            Task::none(),
        )
    }

    fn refit(&mut self, focus_id: Option<&'static str>) -> Task<Message> {
        let needed = system_dialog::height(self.measured_body(), self.height);
        let focus = focus_id.map_or_else(Task::none, operation::focus);
        match system_dialog::refit(needed, self.height) {
            system_dialog::Refit::Keep => focus,
            system_dialog::Refit::Shrink(height) => {
                self.height = height;
                Task::batch([
                    window::resize(self.window, iced::Size::new(system_dialog::WIDTH, height)),
                    system_dialog::shrink(APP_ID, height),
                    focus,
                ])
            }
            system_dialog::Refit::Reopen(height) => {
                let (next, open) = window::open(system_dialog::window_settings(APP_ID, height));
                let previous = std::mem::replace(&mut self.window, next);
                self.height = height;
                window::close(previous)
                    .chain(open.map(|_| Message::Shown))
                    .chain(focus)
            }
        }
    }

    fn apply_appearance(&mut self, theme: EnzTheme) {
        self.theme = theme;
        watch_missing_theme_dir(self.watch.as_ref());
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Shown => {}
            Message::Closed(id) if id == self.window => return iced::exit(),
            Message::Closed(_) => {}
            Message::Appearance => {
                self.apply_appearance(appearance());
            }
            Message::Checked(outcome) => {
                self.expanded = false;
                self.phase = match outcome {
                    PlanOutcome::Step(step) => Phase::Ready(step),
                    PlanOutcome::Complete(done) => Phase::Complete(done),
                    PlanOutcome::Error(error) => Phase::Error(error),
                };
                return self.refit(focus_target_for_phase(&self.phase));
            }
            Message::Scroll(y) => {
                return operation::scroll_by(
                    "repair-details",
                    operation::AbsoluteOffset { x: 0.0, y },
                    operation::Animation::Instant,
                );
            }
            Message::Toggle => {
                self.expanded = !self.expanded;
                return self.refit(Some("repair-toggle"));
            }
            Message::Download if matches!(self.phase, Phase::Ready(Step::Download(_))) => {
                self.phase = Phase::Checking;
                self.expanded = false;
                return Task::batch([
                    self.refit(None),
                    Task::perform(check(true), Message::Checked),
                ]);
            }
            Message::Approve if matches!(self.phase, Phase::Ready(Step::Install(_))) => {
                let previous = std::mem::replace(&mut self.phase, Phase::Checking);
                if let Phase::Ready(Step::Install(plan)) = previous {
                    let digest = plan.digest.clone();
                    self.phase = Phase::Installing(plan);
                    self.expanded = false;
                    return Task::batch([
                        self.refit(None),
                        Task::perform(apply(digest), Message::Done),
                    ]);
                }
            }
            Message::Retry
                if matches!(
                    self.phase,
                    Phase::Error(ErrorState {
                        retryable: true,
                        ..
                    }) | Phase::Complete(Outcome::ReviewChanged)
                ) =>
            {
                self.phase = Phase::Checking;
                self.expanded = false;
                return Task::batch([
                    self.refit(None),
                    Task::perform(check(false), Message::Checked),
                ]);
            }
            Message::Approve | Message::Download | Message::Retry => {}
            Message::Done(result) => {
                self.expanded = false;
                self.phase = match result {
                    Ok(done) => Phase::Complete(done),
                    Err(ApplyStop::Complete(done)) => Phase::Complete(done),
                    Err(ApplyStop::Stale) => Phase::Complete(Outcome::ReviewChanged),
                    Err(ApplyStop::Error(error)) => Phase::Error(error),
                };
                return self.refit(focus_target_for_phase(&self.phase));
            }
            Message::Close => {
                self.phase = Phase::Checking;
                return iced::exit();
            }
        }
        Task::none()
    }

    fn subscription(&self) -> Subscription<Message> {
        let appearance_sub = match &self.watch {
            Some(watch) => watch.subscription().map(|_| Message::Appearance),
            None => iced::time::every(Duration::from_secs(5)).map(|_| Message::Appearance),
        };
        Subscription::batch([
            appearance_sub,
            window::close_requests().map(Message::Closed),
            iced::event::listen_with_interest(iced::event::Interest::KEYBOARD, keyboard),
        ])
    }

    fn summary_card<'a>(&'a self, content: Element<'a, Message>) -> Element<'a, Message> {
        let background = self.theme.palette.surface_elevated;
        let border_color = self.theme.palette.border;
        let radius = self.theme.radius.md;
        container(content)
            .padding(self.theme.spacing.space7)
            .width(Length::Fill)
            .height(Length::Shrink)
            .style(move |_| container::Style {
                background: Some(background.into()),
                border: Border {
                    color: border_color,
                    width: 1.0,
                    radius: radius.into(),
                },
                ..Default::default()
            })
            .into()
    }

    fn tinted_card<'a>(
        &'a self,
        background: iced::Color,
        border_color: iced::Color,
        content: Element<'a, Message>,
    ) -> Element<'a, Message> {
        let radius = self.theme.radius.md;
        container(content)
            .padding(self.theme.spacing.space7)
            .width(Length::Fill)
            .height(Length::Shrink)
            .style(move |_| container::Style {
                background: Some(background.into()),
                border: Border {
                    color: border_color,
                    width: 1.0,
                    radius: radius.into(),
                },
                ..Default::default()
            })
            .into()
    }

    fn detail_row<'a>(
        &'a self,
        icon: &'static str,
        icon_color: iced::Color,
        primary: String,
        secondary: Option<String>,
    ) -> Element<'a, Message> {
        let palette = &self.theme.palette;
        let mut labels = column![
            enz_text(primary)
                .weight_rung(WeightRung::Medium)
                .width(Length::Fill)
                .into_element()
        ]
        .spacing(self.theme.spacing.space1)
        .width(Length::Fill);
        if let Some(sub) = secondary
            && !sub.is_empty()
        {
            labels = labels.push(
                enz_text(sub)
                    .size(TextSize::Footnote)
                    .muted_on(palette.surface_elevated)
                    .width(Length::Fill)
                    .into_element(),
            );
        }
        row![
            enz_icon(icon).size(16.0).tint(icon_color).into_element(),
            labels,
        ]
        .spacing(self.theme.spacing.space5)
        .align_y(Alignment::Start)
        .width(Length::Fill)
        .into()
    }

    fn package_list<'a>(&'a self, plan: &'a Plan) -> Element<'a, Message> {
        let surface_alt = self.theme.palette.surface_alt;
        let border_color = self.theme.palette.border;
        let radius = self.theme.radius.sm;
        let mut list = column![].spacing(self.theme.spacing.space2).width(Length::Fill);
        for pkg in &plan.packages {
            list = list.push(
                row![
                    enz_text(pkg.name.clone())
                        .size(TextSize::Footnote)
                        .width(Length::Fill)
                        .into_element(),
                    enz_text(pkg.version.clone())
                        .size(TextSize::Footnote)
                        .muted_on(surface_alt)
                        .into_element(),
                ]
                .spacing(self.theme.spacing.space6)
                .align_y(Alignment::Center)
                .width(Length::Fill),
            );
        }
        if !plan.removed.is_empty() {
            list = list.push(Space::new().height(self.theme.spacing.space3));
            list = list.push(
                enz_text(enzimos_shell::tr!(
                    "shell-live-removals",
                    "count" => plan.removals
                ))
                .size(TextSize::Footnote)
                .weight_rung(WeightRung::Semibold)
                .muted_on(surface_alt)
                .into_element(),
            );
            for pkg in &plan.removed {
                list = list.push(
                    row![
                        enz_text(pkg.name.clone())
                            .size(TextSize::Footnote)
                            .width(Length::Fill)
                            .into_element(),
                        enz_text(pkg.version.clone())
                            .size(TextSize::Footnote)
                            .muted_on(surface_alt)
                            .into_element(),
                    ]
                    .spacing(self.theme.spacing.space6)
                    .align_y(Alignment::Center)
                    .width(Length::Fill),
                );
            }
        }
        container(list)
            .padding(self.theme.spacing.space6)
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(surface_alt.into()),
                border: Border {
                    color: border_color,
                    width: 1.0,
                    radius: radius.into(),
                },
                ..Default::default()
            })
            .into()
    }

    fn header(&self) -> Element<'_, Message> {
        let palette = &self.theme.palette;
        let (icon, tint, title): (&'static str, iced::Color, String) = match &self.phase {
            Phase::Checking => (
                "shield-alert",
                palette.accent,
                tr("shell-runtime-checking").into(),
            ),
            Phase::Installing(plan) => (
                "shield-alert",
                palette.accent,
                repairing_title(plan.damage).into(),
            ),
            Phase::Ready(_) => (
                "shield-alert",
                palette.tone_warning_fg,
                tr("shell-runtime-review").into(),
            ),
            Phase::Complete(Outcome::RestartRequired) => (
                "refresh-cw",
                palette.accent,
                tr("shell-runtime-restart").into(),
            ),
            Phase::Complete(Outcome::SignOutRequired | Outcome::Repaired) => (
                "shield-check",
                palette.tone_success_fg,
                tr("shell-runtime-repaired").into(),
            ),
            Phase::Complete(Outcome::Verified) => (
                "shield-check",
                palette.tone_success_fg,
                tr("shell-runtime-complete").into(),
            ),
            Phase::Complete(Outcome::ReviewChanged) => (
                "circle-alert",
                palette.tone_warning_fg,
                tr("shell-live-changed-title").into(),
            ),
            Phase::Error(err) => (
                "circle-alert",
                palette.tone_error_fg,
                err.title.clone(),
            ),
        };
        system_dialog::header_with(
            enz_icon(icon).size(20.0).tint(tint).into_element(),
            title,
            None,
        )
    }

    fn sections(&self, scrollable_packages: bool) -> Vec<Element<'_, Message>> {
        let palette = &self.theme.palette;
        let spacing = self.theme.spacing;
        let mut sections = vec![self.header()];
        match &self.phase {
            Phase::Checking => {
                sections.push(self.summary_card(
                    row![
                        enz_spinner()
                            .size(18.0)
                            .label(tr("shell-updates-checking"))
                            .into_element(),
                        enz_text(tr("shell-updates-checking"))
                            .weight_rung(WeightRung::Medium)
                            .width(Length::Fill)
                            .into_element(),
                    ]
                    .spacing(spacing.space5)
                    .align_y(Alignment::Center)
                    .width(Length::Fill)
                    .into(),
                ));
            }

            Phase::Ready(Step::Download(metered)) => {
                let count_sub = (metered.count > 0).then(|| {
                    enzimos_shell::tr!("shell-live-available-title", "count" => metered.count)
                });
                let dl = size_text(metered.download_bytes);
                let dl_primary = if dl.is_empty() {
                    tr("shell-runtime-download").into()
                } else {
                    dl
                };
                let rows = column![
                    self.detail_row(
                        "package",
                        palette.tone_warning_fg,
                        metered.damage.detail().into(),
                        count_sub,
                    ),
                    enz_divider().into_element(),
                    self.detail_row(
                        "download",
                        palette.accent,
                        dl_primary,
                        Some(tr("shell-live-metered-detail").into()),
                    ),
                ]
                .spacing(spacing.space5)
                .width(Length::Fill);

                sections.push(system_dialog::message(
                    tr("shell-runtime-explain-metered"),
                    palette,
                ));
                sections.push(self.summary_card(rows.into()));
            }

            Phase::Ready(Step::Install(plan)) => {
                let mut count_parts = vec![enzimos_shell::tr!(
                    "shell-live-available-title",
                    "count" => plan.count
                )];
                if plan.removals > 0 {
                    count_parts.push(enzimos_shell::tr!(
                        "shell-live-removals",
                        "count" => plan.removals
                    ));
                }
                let mut rows = column![self.detail_row(
                    "package",
                    palette.tone_warning_fg,
                    plan.damage.detail().into(),
                    Some(count_parts.join(" · ")),
                )]
                .spacing(spacing.space5)
                .width(Length::Fill);

                let dl = size_text(plan.download_bytes);
                if !dl.is_empty() {
                    rows = rows.push(enz_divider().into_element());
                    rows = rows.push(self.detail_row("download", palette.accent, dl, None));
                }

                let (act_icon, act_tint) = match plan.predicted {
                    Some(Activation::Restart(_) | Activation::SignOut(_)) => {
                        ("refresh-cw", palette.accent)
                    }
                    None => ("check", palette.tone_success_fg),
                };
                rows = rows.push(enz_divider().into_element());
                rows = rows.push(self.detail_row(
                    act_icon,
                    act_tint,
                    activation_text(plan.predicted.as_ref()).into(),
                    None,
                ));

                sections.push(system_dialog::message(
                    plan_explanation(plan.action),
                    palette,
                ));
                sections.push(self.summary_card(rows.into()));
                sections.push(
                    enz_button(
                        tr(if self.expanded {
                            "shell-update-hide-packages"
                        } else {
                            "shell-update-show-packages"
                        }),
                        Message::Toggle,
                    )
                    .kind(ButtonKind::Secondary)
                    .id("repair-toggle".into())
                    .into_element(),
                );
                if self.expanded {
                    let list = self.package_list(plan);
                    if scrollable_packages {
                        sections.push(
                            enz_scroll_view(list)
                                .id("repair-details".into())
                                .height(Length::Fixed(PACKAGE_LIST_HEIGHT))
                                .into_element(),
                        );
                    } else {
                        sections.push(
                            container(Space::new().height(PACKAGE_LIST_HEIGHT))
                                .width(Length::Fill)
                                .into(),
                        );
                    }
                }
            }

            Phase::Installing(_) => {
                sections.push(system_dialog::message(
                    tr("shell-live-keep-working"),
                    palette,
                ));
                sections.push(self.summary_card(
                    row![
                        enz_spinner()
                            .size(18.0)
                            .label(tr("shell-live-install-title"))
                            .into_element(),
                        enz_text(tr("shell-live-install-title"))
                            .weight_rung(WeightRung::Medium)
                            .width(Length::Fill)
                            .into_element(),
                    ]
                    .spacing(spacing.space5)
                    .align_y(Alignment::Center)
                    .width(Length::Fill)
                    .into(),
                ));
            }

            Phase::Complete(outcome) => {
                let (bg, icon, tint, detail) = match outcome {
                    Outcome::RestartRequired => (
                        palette.accent_soft,
                        "refresh-cw",
                        palette.accent,
                        tr("shell-live-restart-detail"),
                    ),
                    Outcome::SignOutRequired => (
                        palette.success_soft,
                        "shield-check",
                        palette.tone_success_fg,
                        tr("shell-live-sign-out-detail"),
                    ),
                    Outcome::Repaired => (
                        palette.success_soft,
                        "shield-check",
                        palette.tone_success_fg,
                        tr("shell-live-applied-detail"),
                    ),
                    Outcome::Verified => (
                        palette.success_soft,
                        "shield-check",
                        palette.tone_success_fg,
                        tr("shell-runtime-verified-detail"),
                    ),
                    Outcome::ReviewChanged => (
                        palette.warning_soft,
                        "circle-alert",
                        palette.tone_warning_fg,
                        tr("shell-live-changed-detail"),
                    ),
                };
                sections.push(self.tinted_card(
                    bg,
                    palette.border,
                    row![
                        enz_icon(icon).size(18.0).tint(tint).into_element(),
                        enz_text(detail).width(Length::Fill).into_element(),
                    ]
                    .spacing(spacing.space5)
                    .align_y(Alignment::Start)
                    .width(Length::Fill)
                    .into(),
                ));
            }

            Phase::Error(err) => {
                sections.push(self.tinted_card(
                    palette.danger_soft,
                    palette.border,
                    row![
                        enz_icon("circle-alert")
                            .size(18.0)
                            .tint(palette.tone_error_fg)
                            .into_element(),
                        enz_text(err.detail.clone())
                            .width(Length::Fill)
                            .into_element(),
                    ]
                    .spacing(spacing.space5)
                    .align_y(Alignment::Start)
                    .width(Length::Fill)
                    .into(),
                ));
            }
        }
        sections
    }

    fn actions(&self) -> Element<'_, Message> {
        match &self.phase {
            Phase::Checking | Phase::Installing(_) => system_dialog::actions(
                None,
                [enz_button(tr("shell-close"), Message::Close)
                    .kind(ButtonKind::Secondary)
                    .id("repair-cancel".into())
                    .into_element()],
            ),
            Phase::Ready(step) => {
                let (label, message) = match step {
                    Step::Download(_) => ("shell-runtime-once", Message::Download),
                    Step::Install(plan) => (plan.action, Message::Approve),
                };
                system_dialog::actions(
                    None,
                    [
                        enz_button(tr("shell-cancel"), Message::Close)
                            .kind(ButtonKind::Secondary)
                            .id("repair-cancel".into())
                            .into_element(),
                        enz_button(tr(label), message)
                            .kind(ButtonKind::Accent)
                            .id("repair-confirm".into())
                            .into_element(),
                    ],
                )
            }
            Phase::Complete(Outcome::ReviewChanged) => system_dialog::actions(
                None,
                [
                    enz_button(tr("shell-close"), Message::Close)
                        .kind(ButtonKind::Secondary)
                        .id("repair-cancel".into())
                        .into_element(),
                    enz_button(tr("shell-live-review-again"), Message::Retry)
                        .kind(ButtonKind::Accent)
                        .id("repair-retry".into())
                        .into_element(),
                ],
            ),
            Phase::Complete(_) => system_dialog::actions(
                None,
                [enz_button(tr("shell-close"), Message::Close)
                    .kind(ButtonKind::Accent)
                    .id("repair-close".into())
                    .into_element()],
            ),
            Phase::Error(err) if err.retryable => system_dialog::actions(
                None,
                [
                    enz_button(tr("shell-close"), Message::Close)
                        .kind(ButtonKind::Secondary)
                        .id("repair-cancel".into())
                        .into_element(),
                    enz_button(tr("shell-try-again"), Message::Retry)
                        .kind(ButtonKind::Accent)
                        .id("repair-retry".into())
                        .into_element(),
                ],
            ),
            Phase::Error(_) => system_dialog::actions(
                None,
                [enz_button(tr("shell-close"), Message::Close)
                    .kind(ButtonKind::Accent)
                    .id("repair-close".into())
                    .into_element()],
            ),
        }
    }

    fn measured_body(&self) -> Element<'_, Message> {
        i18n::localizer().view(|| system_dialog::body(self.sections(false), self.actions()))
    }

    fn view_body(&self) -> Element<'_, Message> {
        system_dialog::surface(
            system_dialog::body(self.sections(true), self.actions()),
            &self.theme.palette,
        )
    }

    fn view(&self, id: window::Id) -> Element<'_, Message> {
        if id != self.window {
            return Space::new().into();
        }
        self.view_body()
    }
}

fn confirm(word: &str) -> Result<bool, String> {
    let mut answer = String::new();
    std::io::stdin()
        .read_line(&mut answer)
        .map_err(|e| e.to_string())?;
    Ok(answer.trim() == word)
}

fn format_cli_plan(plan: &Plan) -> (String, String) {
    let mut detail = vec![
        plan.damage.detail().to_owned(),
        activation_text(plan.predicted.as_ref()).to_owned(),
        size_text(plan.download_bytes),
        enzimos_shell::tr!("shell-live-available-title", "count" => plan.count),
    ];
    if plan.removals > 0 {
        detail.push(enzimos_shell::tr!("shell-live-removals", "count" => plan.removals));
    }
    let mut packages = Vec::new();
    for pkg in &plan.packages {
        packages.push(format!("{}  {}", pkg.name, pkg.version));
    }
    if !plan.removed.is_empty() {
        packages.push(String::new());
        packages.push(enzimos_shell::tr!("shell-live-removals", "count" => plan.removals));
        for pkg in &plan.removed {
            packages.push(format!("{}  {}", pkg.name, pkg.version));
        }
    }
    (detail.join("\n"), packages.join("\n"))
}

fn format_cli_outcome(outcome: Outcome) -> String {
    match outcome {
        Outcome::RestartRequired => tr("shell-runtime-restart").into(),
        Outcome::SignOutRequired => format!(
            "{}\n{}",
            tr("shell-runtime-repaired"),
            tr("shell-live-sign-out-detail")
        ),
        Outcome::Repaired => tr("shell-runtime-repaired").into(),
        Outcome::Verified => tr("shell-runtime-complete").into(),
        Outcome::ReviewChanged => tr("shell-live-changed-title").into(),
    }
}

fn format_cli_apply_result(result: Result<Outcome, ApplyStop>) -> Result<String, String> {
    match result {
        Ok(outcome) => Ok(format_cli_outcome(outcome)),
        Err(ApplyStop::Complete(done)) => Err(format_cli_outcome(done)),
        Err(ApplyStop::Stale) => Err(tr("shell-live-changed-title").into()),
        Err(ApplyStop::Error(err)) => Err(format!("{}\n{}", err.title, err.detail)),
    }
}

#[allow(clippy::print_stdout, reason = "The repair CLI prints its plan and result to stdout")]
async fn cli() -> Result<(), String> {
    let mut outcome = check(false).await;
    if let PlanOutcome::Step(Step::Download(metered)) = outcome {
        println!(
            "{}\n{}\n{}\n{} [download]",
            metered.damage.detail(),
            tr("shell-live-metered-detail"),
            size_text(metered.download_bytes),
            tr("shell-runtime-once")
        );
        if !confirm("download")? {
            return Ok(());
        }
        outcome = check(true).await;
    }
    let plan = match outcome {
        PlanOutcome::Step(Step::Install(plan)) => plan,
        PlanOutcome::Complete(done) => return Err(format_cli_outcome(done)),
        PlanOutcome::Error(err) => return Err(format!("{}\n{}", err.title, err.detail)),
        PlanOutcome::Step(Step::Download(_)) => return Err(tr("shell-runtime-retry").into()),
    };
    let (detail, packages) = format_cli_plan(&plan);
    println!("{detail}\n{packages}\n{} [repair]", tr(plan.action));
    if confirm("repair")? {
        println!("{}", format_cli_apply_result(apply(plan.digest).await)?);
    }
    Ok(())
}

pub(super) fn run() -> iced::Result {
    i18n::initialize();
    if std::env::args_os().nth(2).is_some_and(|arg| arg == "--cli") {
        let result = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())
            .and_then(|rt| rt.block_on(cli()));
        if let Err(message) = result {
            eprintln!("{message}");
            std::process::exit(1);
        }
        return Ok(());
    }
    enzui_widgets::app_setup::run_with_services(
        iced::daemon(Prompt::boot, Prompt::update, Prompt::view)
            .theme(|prompt: &Prompt, _| prompt.theme.iced_theme())
            .title(|_: &Prompt, _| tr("shell-runtime-review").to_owned())
            .subscription(Prompt::subscription),
        enzui_widgets::app_setup::AppServices::default()
            .localizer(enzimos_shell::i18n::localizer().clone()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn view(status: &str) -> Overview {
        Overview::managed(&json!({
            "schema": 1,
            "mode": "managed",
            "preview": false,
            "runtime": {"damaged": ["enzimos-desktop-runtime"], "unverified": []},
            "status": {"interrupted": false},
            "points": [],
            "review": {
                "status": status,
                "count": 1,
                "removal_count": 0,
                "download_bytes": 567_000_000,
                "runtime_repair": ["enzimos-desktop-runtime"],
                "runtime_action": "reinstall",
                "review_sha256": "a".repeat(64),
                "packages": [{"name": "enzimos-desktop-runtime", "version": "1-1"}],
                "removals": []
            }
        }))
        .unwrap()
    }

    fn clean_view() -> Overview {
        Overview::managed(&json!({
            "schema": 1,
            "mode": "managed",
            "preview": false,
            "runtime": {"damaged": [], "unverified": []},
            "status": {"interrupted": false},
            "points": [],
            "review": {"status": "available", "count": 2, "removal_count": 0, "packages": [], "removals": []}
        }))
        .unwrap()
    }

    fn restart_view() -> Overview {
        Overview::managed(&json!({
            "schema": 1,
            "mode": "managed",
            "preview": false,
            "runtime": {"damaged": ["enzimos-desktop-runtime"], "unverified": []},
            "status": {"interrupted": false},
            "activation": {"action": "restart", "reasons": ["kernel"]},
            "points": [],
            "review": null
        }))
        .unwrap()
    }

    fn recovery_view() -> Overview {
        Overview::managed(&json!({
            "schema": 1,
            "mode": "managed",
            "preview": false,
            "runtime": {"damaged": ["enzimos-desktop-runtime"], "unverified": [], "recovery": true},
            "status": {"interrupted": false},
            "points": [],
            "review": null
        }))
        .unwrap()
    }

    fn incomplete_view() -> Overview {
        Overview::managed(&json!({
            "schema": 1,
            "mode": "managed",
            "preview": false,
            "runtime": {"damaged": ["enzimos-desktop-runtime"], "unverified": ["enzimos-native-runtime"]},
            "status": {"interrupted": false},
            "points": [],
            "review": null
        }))
        .unwrap()
    }

    #[test]
    fn metered_repair_offers_a_download_decision() {
        assert!(matches!(
            plan(view("metered")),
            PlanOutcome::Step(Step::Download(ref metered))
                if metered.damage == RuntimeDamage::Desktop
                    && metered.download_bytes == Some(567_000_000)
        ));
        let (mut prompt, _) = Prompt::new();
        let _ = prompt.update(Message::Checked(plan(view("metered"))));
        let _ = prompt.update(Message::Approve);
        assert!(matches!(prompt.phase, Phase::Ready(Step::Download(_))));
        let _ = prompt.update(Message::Download);
        assert!(matches!(prompt.phase, Phase::Checking));
        let _ = prompt.update(Message::Checked(plan(view("available"))));
        assert!(matches!(prompt.phase, Phase::Ready(Step::Install(_))));
        let _ = prompt.update(Message::Close);
        assert!(matches!(prompt.phase, Phase::Checking));
    }

    #[test]
    fn install_outcomes_reread_and_cli_contract_stay_faithful() {
        assert_eq!(
            installed_outcome(Installed::NothingToDo, false),
            Outcome::ReviewChanged
        );
        assert_eq!(
            installed_outcome(Installed::ReviewChanged, false),
            Outcome::ReviewChanged
        );
        assert_eq!(
            installed_outcome(Installed::AppliedRestart, false),
            Outcome::RestartRequired
        );
        assert_eq!(
            installed_outcome(Installed::Applied, true),
            Outcome::SignOutRequired
        );
        assert_eq!(
            installed_outcome(Installed::Applied, false),
            Outcome::Repaired
        );

        // CLI preserves Ok exit for NothingToDo/ReviewChanged and Err for stale/restart/recovery.
        assert_eq!(
            format_cli_apply_result(Ok(Outcome::ReviewChanged)),
            Ok(tr("shell-live-changed-title").into())
        );
        assert_eq!(
            format_cli_apply_result(Err(ApplyStop::Stale)),
            Err(tr("shell-live-changed-title").into())
        );

        // Pre-install reread preserves RestartRequired and non-retryable recovery guidance.
        assert!(matches!(
            reread_for_apply(restart_view(), &"a".repeat(64)),
            Err(ApplyStop::Complete(Outcome::RestartRequired))
        ));
        assert!(matches!(
            reread_for_apply(recovery_view(), &"a".repeat(64)),
            Err(ApplyStop::Error(ref err)) if !err.retryable && err.detail == tr("shell-runtime-recovery")
        ));
        assert!(matches!(
            reread_for_apply(view("available"), &"b".repeat(64)),
            Err(ApplyStop::Stale)
        ));

        // Clean check reports Verified without overstating update currency.
        assert!(matches!(
            plan(clean_view()),
            PlanOutcome::Complete(Outcome::Verified)
        ));
        assert_ne!(
            tr("shell-runtime-verified-detail"),
            tr("shell-live-up-to-date-detail")
        );

        // Incomplete check with known damage includes both component and retry guidance.
        assert!(matches!(
            plan(incomplete_view()),
            PlanOutcome::Error(ref err)
                if err.retryable
                    && err.detail.contains(tr("shell-runtime-desktop"))
                    && err.detail.contains(tr("shell-runtime-retry"))
        ));
    }

    #[test]
    fn separate_install_failure_and_retry_transition() {
        let (mut prompt, _) = Prompt::new();
        let _ = prompt.update(Message::Checked(plan(view("available"))));
        assert!(matches!(prompt.phase, Phase::Ready(Step::Install(_))));

        let _ = prompt.update(Message::Approve);
        assert!(matches!(prompt.phase, Phase::Installing(_)));

        let _ = prompt.update(Message::Done(Err(ApplyStop::Error(ErrorState {
            title: tr("shell-live-failed-title").into(),
            detail: tr("shell-live-not-authorized").into(),
            retryable: true,
        }))));
        assert!(matches!(
            prompt.phase,
            Phase::Error(ref err) if err.retryable
        ));
        assert_eq!(focus_target_for_phase(&prompt.phase), Some("repair-retry"));

        let _ = prompt.update(Message::Retry);
        assert!(matches!(prompt.phase, Phase::Checking));

        let _ = prompt.update(Message::Checked(plan(view("available"))));
        assert!(matches!(prompt.phase, Phase::Ready(Step::Install(_))));
        assert_eq!(focus_target_for_phase(&prompt.phase), Some("repair-cancel"));
    }

    #[test]
    fn appearance_refresh_applies_new_palette_and_preserves_expansion() {
        let dir = tempfile::tempdir().unwrap();
        let settings_path = dir.path().join("settings.json");
        let theme_dir = dir.path().join("enzui");
        std::fs::create_dir_all(&theme_dir).unwrap();
        let theme_path = theme_dir.join("theme.toml");

        std::fs::write(&settings_path, r#"{"light":false}"#).unwrap();
        let store = enzimos_shell::settings::Store::at(settings_path.clone()).unwrap();
        let paths = enzui_core::theme_file::ThemePaths::new(
            Some(dir.path()),
            Vec::<&Path>::new(),
            None::<&Path>,
        );

        let (mut prompt, _) = Prompt::new();
        prompt.apply_appearance(appearance_from(Some(&store), &paths));
        let before_accent = prompt.theme.palette.accent;
        assert!(prompt.theme.palette.is_dark());

        let _ = prompt.update(Message::Checked(plan(view("available"))));
        let _ = prompt.update(Message::Toggle);
        assert!(prompt.expanded);

        std::fs::write(&settings_path, r#"{"light":true}"#).unwrap();
        std::fs::write(
            &theme_path,
            "mode = \"light\"\n\n[light.palette]\naccent = \"#0d9488\"\n",
        )
        .unwrap();
        prompt.apply_appearance(appearance_from(Some(&store), &paths));

        assert!(!prompt.theme.palette.is_dark());
        assert_ne!(prompt.theme.palette.accent, before_accent);
        assert!(prompt.expanded);
        assert!(matches!(prompt.phase, Phase::Ready(Step::Install(_))));
    }

    #[test]
    fn keyboard_focus_tracks_initial_targets_and_traversal() {
        use iced::advanced::{
            layout::{Limits, Measure as _},
            renderer,
            widget::{
                Id, Operation, Tree,
                operation::{Outcome as OpOutcome, focusable},
            },
        };
        use iced::{Rectangle, Size};

        let renderer =
            iced::futures::executor::block_on(<iced::Renderer as renderer::Headless>::new(
                renderer::Settings::default(),
                Some("tiny-skia"),
            ))
            .unwrap();

        let focused_id = |prompt: &Prompt, tree: &mut Tree| -> Option<Id> {
            let mut element = prompt.view_body();
            let widget = element.as_widget_mut();
            tree.diff(&mut *widget);
            let size = Size::new(system_dialog::WIDTH, 400.0);
            let node = widget.measure_snapshot(tree, &renderer, &Limits::new(Size::ZERO, size));
            let mut find = focusable::find_focused();
            widget.operate(
                tree,
                iced::advanced::Layout::of(&node),
                &Rectangle::with_size(size),
                &renderer,
                &mut iced::advanced::widget::operation::black_box(&mut find),
            );
            match find.finish() {
                OpOutcome::Some(id) => Some(id),
                _ => None,
            }
        };

        let apply_focus_op = |prompt: &Prompt, tree: &mut Tree, mut op: Box<dyn Operation>| {
            let mut element = prompt.view_body();
            let widget = element.as_widget_mut();
            tree.diff(&mut *widget);
            let size = Size::new(system_dialog::WIDTH, 400.0);
            let node = widget.measure_snapshot(tree, &renderer, &Limits::new(Size::ZERO, size));
            loop {
                widget.operate(
                    tree,
                    iced::advanced::Layout::of(&node),
                    &Rectangle::with_size(size),
                    &renderer,
                    &mut *op,
                );
                match op.finish() {
                    OpOutcome::Chain(next) => op = next,
                    _ => break,
                }
            }
        };

        // Review state: focus starts on Cancel, Tab -> Confirm, Shift+Tab -> Cancel -> Toggle.
        let (mut prompt, _) = Prompt::new();
        let _ = prompt.update(Message::Checked(plan(view("available"))));
        let mut tree = {
            let element = prompt.view_body();
            Tree::new(element.as_widget())
        };
        assert_eq!(focus_target_for_phase(&prompt.phase), Some("repair-cancel"));
        apply_focus_op(
            &prompt,
            &mut tree,
            Box::new(focusable::focus("repair-cancel".into())),
        );
        assert_eq!(
            focused_id(&prompt, &mut tree),
            Some(Id::new("repair-cancel"))
        );

        apply_focus_op(&prompt, &mut tree, Box::new(focusable::focus_next()));
        assert_eq!(
            focused_id(&prompt, &mut tree),
            Some(Id::new("repair-confirm"))
        );

        apply_focus_op(&prompt, &mut tree, Box::new(focusable::focus_previous()));
        assert_eq!(
            focused_id(&prompt, &mut tree),
            Some(Id::new("repair-cancel"))
        );

        apply_focus_op(&prompt, &mut tree, Box::new(focusable::focus_previous()));
        assert_eq!(
            focused_id(&prompt, &mut tree),
            Some(Id::new("repair-toggle"))
        );

        // Retryable error state focuses Try again.
        let _ = prompt.update(Message::Checked(plan(incomplete_view())));
        assert_eq!(focus_target_for_phase(&prompt.phase), Some("repair-retry"));
        apply_focus_op(&prompt, &mut tree, Box::new(focusable::focus("repair-retry".into())));
        assert_eq!(focused_id(&prompt, &mut tree), Some(Id::new("repair-retry")));

        // Result state focuses Close.
        let _ = prompt.update(Message::Checked(plan(restart_view())));
        assert_eq!(focus_target_for_phase(&prompt.phase), Some("repair-close"));
        apply_focus_op(&prompt, &mut tree, Box::new(focusable::focus("repair-close".into())));
        assert_eq!(focused_id(&prompt, &mut tree), Some(Id::new("repair-close")));
    }
}
