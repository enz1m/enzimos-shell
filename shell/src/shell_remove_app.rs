//! Confirmation dialog and execution for removing Flatpak apps and Browser web apps from Search.

use crate::{Message as ShellMessage, Shell};
use enzimos_shell::{
    app_icons,
    arm_delay::ArmGate,
    search::Item,
    system_dialog,
    web_apps::{self, AppKind, WebAppInfo},
};
use enzui_widgets::{
    button::{ButtonKind, enz_button},
    icon::enz_icon,
    radio_group::{Orientation, RadioChoice, enz_radio_group_keyed},
    spinner::enz_spinner,
    text::{TextSize, TextTone, enz_text},
};
use iced::{
    Alignment, Element, Length, Task,
    widget::{Space, column, container, row},
    window,
};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const APP_ID: &str = "dev.enzim.RemoveApp";
const INSPECT_TIMEOUT: Duration = Duration::from_secs(5);
const WEB_APP_REMOVE_TIMEOUT: Duration = Duration::from_secs(45);
const CLOSE_WAIT_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Clone, Debug)]
pub(crate) enum TargetKind {
    Flatpak {
        app_id: String,
        browser_web_apps: usize,
    },
    WebApp(Box<WebAppInfo>),
}

#[derive(Clone, Debug)]
pub(crate) struct InspectResult {
    pub(crate) can_delete_data: bool,
    pub(crate) system_copy_remains: bool,
    pub(crate) running: bool,
    pub(crate) delete_sentence: Option<String>,
    flatpak_ref: String,
    scope: String,
}

#[derive(Clone, Debug)]
enum Phase {
    Checking,
    Ready {
        can_delete_data: bool,
        system_copy_remains: bool,
        running: bool,
        delete_sentence: Option<String>,
        flatpak_ref: String,
        scope: String,
        delete_data: bool,
    },
    Removing {
        status: String,
    },
    Error {
        message: String,
    },
}

#[derive(Clone, Debug)]
pub(crate) enum Message {
    Shown(window::Id),
    Armed,
    Inspected(u64, Result<InspectResult, String>),
    SelectDelete(bool),
    Cancel,
    Confirm,
    Finished(u64, Result<(), String>),
}

#[derive(Default)]
pub(crate) struct State {
    pub(crate) window: Option<window::Id>,
    serial: u64,
    name: String,
    icon: Option<PathBuf>,
    fallback_icon: String,
    target: Option<TargetKind>,
    phase: Option<Phase>,
    height: f32,
    gate: ArmGate,
}

impl State {
    pub(crate) fn owns(&self, id: window::Id) -> bool {
        self.window == Some(id)
    }

    fn is_busy(&self) -> bool {
        matches!(self.phase, Some(Phase::Removing { .. }))
    }
}

fn msg(event: Message) -> ShellMessage {
    ShellMessage::RemoveApp(event)
}

fn resolve_store_binary() -> PathBuf {
    if let Some(path) = std::env::var_os("ENZIM_STORE_BIN").filter(|v| !v.is_empty()) {
        return PathBuf::from(path);
    }
    if let Ok(exe) = std::env::current_exe() {
        let sibling = exe.with_file_name("enzim-store");
        if sibling.is_file() {
            return sibling;
        }
    }
    let system = PathBuf::from("/usr/bin/enzim-store");
    if system.is_file() {
        return system;
    }
    PathBuf::from("enzim-store")
}

async fn inspect_flatpak(app_id: String) -> Result<InspectResult, String> {
    if !web_apps::validate_flatpak_app_id(&app_id) {
        return Err("Invalid Flatpak application ID.".into());
    }
    let store = resolve_store_binary();
    let child = tokio::process::Command::new(&store)
        .args(["--inspect-flatpak", "--", &app_id])
        // Prevent an older Store binary that ignores this flag from opening a GUI window.
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                "Store is not installed, so this app cannot be removed from Search.".to_owned()
            } else {
                format!("Could not start Store: {error}")
            }
        })?;
    let output = tokio::time::timeout(INSPECT_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| {
            "Store needs to be updated before apps can be removed from Search.".to_owned()
        })?
        .map_err(|error| format!("Could not read Store response: {error}"))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let first_line = stdout.lines().find(|line| !line.trim().is_empty());
    let Some(line) = first_line else {
        return Err("Store needs to be updated before apps can be removed from Search.".into());
    };
    let parsed: serde_json::Value = serde_json::from_str(line).map_err(|_| {
        "Store needs to be updated before apps can be removed from Search.".to_owned()
    })?;
    if parsed.get("protocol").and_then(serde_json::Value::as_u64) != Some(1) {
        return Err("Store needs to be updated before apps can be removed from Search.".into());
    }
    if parsed.get("installed").and_then(serde_json::Value::as_bool) != Some(true) {
        let message = parsed
            .get("error")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("This app is no longer installed.");
        return Err(message.to_owned());
    }
    if parsed
        .get("can_remove")
        .and_then(serde_json::Value::as_bool)
        != Some(true)
    {
        let message = parsed
            .get("refusal")
            .filter(|v| v.is_string())
            .or_else(|| parsed.get("error"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("This app cannot be removed.");
        return Err(message.to_owned());
    }
    Ok(InspectResult {
        can_delete_data: parsed
            .get("can_delete_data")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        system_copy_remains: parsed
            .get("system_copy_remains")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        running: parsed
            .get("running")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        delete_sentence: None,
        flatpak_ref: parsed["ref"]
            .as_str()
            .ok_or("Update Store to remove this app.")?
            .to_owned(),
        scope: match parsed["scope"].as_str() {
            Some(scope @ ("user" | "system")) => scope.to_owned(),
            _ => {
                return Err(
                    "Store needs to be updated before apps can be removed from Search.".into(),
                );
            }
        },
    })
}

async fn inspect_web_app(info: WebAppInfo, has_windows: bool) -> Result<InspectResult, String> {
    let args = web_apps::parse_exec_for_removal(&info, "--remove=ask")?;
    let (program, rest) = (&args[0], &args[1..]);
    let fetched = async {
        let child = tokio::process::Command::new(program)
            .args(rest)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .ok()?;
        let output = tokio::time::timeout(INSPECT_TIMEOUT, child.wait_with_output())
            .await
            .ok()?
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let line = text.lines().find(|l| !l.trim().is_empty())?;
        let parsed: serde_json::Value = serde_json::from_str(line).ok()?;
        if parsed["name"].as_str()? != info.name
            || parsed["id"].as_str()? != info.web_app_id
            || parsed["version"] != 1
        {
            return None;
        }
        let scope = parsed["scope"].as_str()?;
        let sentence = parsed["sentence"].as_str()?.trim();
        if scope.is_empty()
            || scope.len() > 256
            || !scope
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._:-".contains(&c))
            || sentence.is_empty()
        {
            return None;
        }
        Some((scope.to_owned(), sentence.to_owned()))
    }
    .await;
    let (scope, sentence) = fetched.ok_or("Browser could not verify this web app. Try again.")?;
    Ok(InspectResult {
        can_delete_data: true,
        system_copy_remains: false,
        running: has_windows,
        flatpak_ref: String::new(),
        scope,
        delete_sentence: Some(sentence),
    })
}

async fn web_windows(
    compositor: &enzimos_shell::compositor::Compositor,
    info: &WebAppInfo,
) -> Result<Vec<enzimos_shell::search::WindowTarget>, String> {
    let unknown = "Could not verify the window owner. Close the app and try again.";
    let mut targets = Vec::new();
    for w in compositor.windows().await? {
        if !["class", "initialClass"]
            .iter()
            .any(|k| w[*k].as_str() == Some(&info.launcher_id))
        {
            continue;
        }
        let target = enzimos_shell::search::compositor::target(&w).ok_or(unknown)?;
        let metadata = std::fs::read_to_string(format!("/proc/{}/root/.flatpak-info", target.pid))
            .map_err(|_| unknown)?;
        if !metadata.starts_with("[Application]\nname=dev.enzim.Browser\n")
            || w["class"].as_str() != Some(&info.launcher_id)
        {
            return Err(unknown.into());
        }
        targets.push(target);
    }
    Ok(targets)
}

async fn close_web_windows(
    compositor: enzimos_shell::compositor::Compositor,
    info: &WebAppInfo,
    agreed: bool,
) -> Result<(), String> {
    web_apps::parse_exec_for_removal(info, "--remove=keep")?;
    if agreed {
        for target in web_windows(&compositor, info).await? {
            compositor.dock_window_action(target, "close").await?;
        }
    }
    let deadline = Instant::now() + CLOSE_WAIT_TIMEOUT;
    loop {
        if web_windows(&compositor, info).await?.is_empty() {
            return Ok(());
        }
        if !agreed || Instant::now() >= deadline {
            return Err(format!(
                "{} is still running. Close it and try again.",
                info.name
            ));
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

async fn remove_flatpak(
    app_id: String,
    delete_data: bool,
    scope: String,
    flatpak_ref: String,
    running: bool,
) -> Result<(), String> {
    if !web_apps::validate_flatpak_app_id(&app_id) {
        return Err("Invalid Flatpak application ID.".into());
    }
    let store = resolve_store_binary();
    let mut args = vec![
        "--remove-flatpak".to_owned(),
        format!("--scope={scope}"),
        format!("--ref={flatpak_ref}"),
    ];
    if running {
        args.push("--close-running".into());
    }
    if delete_data {
        args.push("--delete-data".to_owned());
    }
    args.push("--".to_owned());
    args.push(app_id);

    let child = tokio::process::Command::new(&store)
        .args(&args)
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                "Store is not installed, so this app cannot be removed from Search.".to_owned()
            } else {
                format!("Could not start Store: {error}")
            }
        })?;
    let output = child
        .wait_with_output()
        .await
        .map_err(|error| format!("Could not complete removal: {error}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut saw_done = false;
    let mut last_error: Option<String> = None;
    for line in stdout.lines() {
        let Ok(parsed) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if parsed.get("protocol").and_then(serde_json::Value::as_u64) == Some(1)
            && parsed.get("type").and_then(serde_json::Value::as_str) == Some("done")
        {
            if let Some(note) = parsed["note"].as_str() {
                return Err(note.to_owned());
            }
            saw_done = true;
        }
        if parsed.get("type").and_then(serde_json::Value::as_str) == Some("error")
            && let Some(msg) = parsed.get("message").and_then(serde_json::Value::as_str)
        {
            last_error = Some(msg.to_owned());
        }
    }
    if output.status.success() && saw_done {
        Ok(())
    } else if let Some(message) = last_error {
        Err(message)
    } else {
        Err("Store needs to be updated before apps can be removed from Search.".into())
    }
}

// The public symlink can vanish before the portal finishes uninstalling.
fn portal_entry_present(path: &Path) -> std::io::Result<bool> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
        Ok(meta) if meta.is_file() => std::fs::File::open(path).map(|_| true),
        Ok(_) => Err(std::io::Error::other("Unexpected launcher entry")),
    }
}

async fn remove_web_app(info: WebAppInfo, delete_data: bool, scope: String) -> Result<(), String> {
    let entry = web_apps::portal_applications_dir()
        .ok_or("Could not locate the web app.")?
        .join(format!("{}.desktop", info.launcher_id));
    let result = run_web_removal(&info, delete_data, scope, &entry).await;
    if result.is_err() && delete_data {
        let status = match portal_entry_present(&entry) {
            Ok(true) => "The app is still installed.",
            Ok(false) => "The app entry is gone.",
            Err(_) => "Could not check whether the app was removed.",
        };
        return Err(format!("{status} Its data may already have been deleted."));
    }
    result
}

async fn run_web_removal(
    info: &WebAppInfo,
    delete_data: bool,
    scope: String,
    entry: &Path,
) -> Result<(), String> {
    let flag = if delete_data {
        "--remove=delete"
    } else {
        "--remove=keep"
    };
    let mut args = web_apps::parse_exec_for_removal(info, flag)?;
    if delete_data {
        args.push(format!("--scope={scope}"));
    }
    let (program, rest) = (&args[0], &args[1..]);
    let child = tokio::process::Command::new(program)
        .args(rest)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "Browser could not be started to remove this web app.".to_owned())?;
    let output = tokio::time::timeout(WEB_APP_REMOVE_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| format!("{} could not be removed.", info.name))?
        .map_err(|_| format!("{} could not be removed.", info.name))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map_or_else(
                || format!("{} could not be removed.", info.name),
                str::to_owned,
            );
        return Err(detail);
    }
    let deadline = Instant::now() + WEB_APP_REMOVE_TIMEOUT;
    while portal_entry_present(entry).map_err(|_| "Could not check whether the app was removed.")?
        || info
            .desktop_path
            .try_exists()
            .map_err(|_| "Could not check the app shortcut.")?
    {
        if Instant::now() >= deadline {
            return Err(format!("{} could not be removed.", info.name));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    Ok(())
}

impl Shell {
    pub(crate) fn open_remove_app_dialog(&mut self, item: Item) -> Task<ShellMessage> {
        if self.remove_app.is_busy() {
            return Task::none();
        }
        let target = match &item.app_kind {
            AppKind::Flatpak { app_id } => {
                let browser_web_apps = if app_id == web_apps::BROWSER_APP_ID {
                    web_apps::count_web_apps_for_owner(&self.search.apps, app_id)
                } else {
                    0
                };
                TargetKind::Flatpak {
                    app_id: app_id.clone(),
                    browser_web_apps,
                }
            }
            AppKind::WebApp(info) => TargetKind::WebApp(info.clone()),
            AppKind::Native => return Task::none(),
        };

        let compositor = self.compositor.clone();
        self.remove_app.serial = self.remove_app.serial.saturating_add(1);
        let serial = self.remove_app.serial;
        self.remove_app.name = match &target {
            TargetKind::WebApp(info) => info.name.clone(),
            _ => item.title,
        };
        self.remove_app.icon = item.image;
        self.remove_app.fallback_icon = item.icon;
        self.remove_app.target = Some(target.clone());
        self.remove_app.phase = Some(Phase::Checking);

        let height = self.measure_remove_app_height();
        self.remove_app.height = height;

        let open_task = if let Some(existing) = self.remove_app.window {
            crate::resize_chrome(existing, iced::Size::new(system_dialog::WIDTH, height))
        } else {
            let (id, open) = window::open(system_dialog::window_settings(APP_ID, height));
            self.remove_app.window = Some(id);
            self.remove_app.gate = ArmGate::default();
            open.map(|id| msg(Message::Shown(id)))
        };

        let inspect_task = Task::perform(
            async move {
                match target {
                    TargetKind::Flatpak { app_id, .. } => inspect_flatpak(app_id).await,
                    TargetKind::WebApp(info) => {
                        let running = !web_windows(&compositor, &info).await?.is_empty();
                        inspect_web_app(*info, running).await
                    }
                }
            },
            move |result| msg(Message::Inspected(serial, result)),
        );

        Task::batch([open_task, inspect_task])
    }

    pub(crate) fn close_remove_app_dialog(&mut self) -> Task<ShellMessage> {
        if self.remove_app.is_busy() {
            return Task::none();
        }
        self.remove_app.serial = self.remove_app.serial.saturating_add(1);
        self.remove_app.phase = None;
        self.remove_app.target = None;
        self.remove_app
            .window
            .take()
            .map_or_else(Task::none, window::close)
    }

    pub(crate) fn remove_app_window_event(&mut self, event: &window::Event) -> Task<ShellMessage> {
        match event {
            window::Event::CloseRequested => self.close_remove_app_dialog(),
            window::Event::Closed => {
                self.remove_app.window = None;
                self.remove_app.phase = None;
                self.remove_app.target = None;
                Task::none()
            }
            window::Event::Rescaled(_) => {
                // The app check can finish before the window knows its scale.
                self.remove_app.window.map_or_else(Task::none, |id| {
                    let size = iced::Size::new(system_dialog::WIDTH, self.remove_app.height);
                    crate::resize_chrome(id, size)
                })
            }
            window::Event::Focused => {
                // An administrator prompt can go ahead of this one and hand the focus back.
                self.remove_app.gate = ArmGate::default();
                self.remove_app.gate.focused(Instant::now());
                ArmGate::wake(msg(Message::Armed))
            }
            _ => Task::none(),
        }
    }

    pub(crate) fn remove_app_message(&mut self, event: Message) -> Task<ShellMessage> {
        match event {
            Message::Shown(id) if self.remove_app.owns(id) => {
                self.remove_app.gate.shown(Instant::now());
                ArmGate::wake(msg(Message::Armed))
            }
            Message::Inspected(serial, result) if serial == self.remove_app.serial => {
                match result {
                    Ok(info) => {
                        self.remove_app.phase = Some(Phase::Ready {
                            can_delete_data: info.can_delete_data,
                            system_copy_remains: info.system_copy_remains,
                            running: info.running,
                            delete_sentence: info.delete_sentence,
                            flatpak_ref: info.flatpak_ref,
                            scope: info.scope,
                            delete_data: false,
                        });
                    }
                    Err(message) => {
                        self.remove_app.phase = Some(Phase::Error { message });
                    }
                }
                // The Remove button only appears now.
                self.remove_app.gate = ArmGate::default();
                self.remove_app.gate.shown(Instant::now());
                Task::batch([
                    self.refit_remove_app_dialog(),
                    ArmGate::wake(msg(Message::Armed)),
                ])
            }
            Message::SelectDelete(delete) => {
                if let Some(Phase::Ready {
                    can_delete_data: true,
                    delete_data,
                    ..
                }) = &mut self.remove_app.phase
                {
                    *delete_data = delete;
                    return self.refit_remove_app_dialog();
                }
                Task::none()
            }
            Message::Cancel => self.close_remove_app_dialog(),
            Message::Confirm => {
                let Some(Phase::Ready {
                    can_delete_data,
                    running,
                    scope,
                    flatpak_ref,
                    delete_data,
                    ..
                }) = self.remove_app.phase.clone()
                else {
                    return Task::none();
                };
                let Some(target) = self.remove_app.target.clone() else {
                    return Task::none();
                };
                let serial = self.remove_app.serial;
                let name = self.remove_app.name.clone();
                let compositor = self.compositor.clone();
                let effective_delete = delete_data && can_delete_data;
                self.remove_app.phase = Some(Phase::Removing {
                    status: if running {
                        format!("Closing {name}…")
                    } else {
                        format!("Removing {name}…")
                    },
                });
                let refit = self.refit_remove_app_dialog();
                let work = Task::perform(
                    async move {
                        match target {
                            TargetKind::Flatpak { app_id, .. } => {
                                remove_flatpak(
                                    app_id,
                                    effective_delete,
                                    scope,
                                    flatpak_ref,
                                    running,
                                )
                                .await
                            }
                            TargetKind::WebApp(info) => {
                                close_web_windows(compositor, &info, running).await?;
                                remove_web_app(*info, effective_delete, scope).await
                            }
                        }
                    },
                    move |result| msg(Message::Finished(serial, result)),
                );
                Task::batch([refit, work])
            }
            Message::Finished(serial, result) if serial == self.remove_app.serial => match result {
                Ok(()) => {
                    self.remove_app.phase = None;
                    self.remove_app.target = None;
                    let close = self
                        .remove_app
                        .window
                        .take()
                        .map_or_else(Task::none, window::close);
                    Task::batch([close, self.search_icons_changed(), self.dock_refresh()])
                }
                Err(message) => {
                    self.remove_app.phase = Some(Phase::Error { message });
                    Task::batch([
                        self.refit_remove_app_dialog(),
                        self.search_icons_changed(),
                        self.dock_refresh(),
                    ])
                }
            },
            _ => Task::none(),
        }
    }

    fn measure_remove_app_height(&self) -> f32 {
        let palette = &self.tokens().palette;
        let body = self.remove_app_body(palette);
        system_dialog::height(body, 260.0)
    }

    fn refit_remove_app_dialog(&mut self) -> Task<ShellMessage> {
        let height = self.measure_remove_app_height();
        if (height - self.remove_app.height).abs() < 1.0 {
            return Task::none();
        }
        self.remove_app.height = height;
        if let Some(id) = self.remove_app.window {
            crate::resize_chrome(id, iced::Size::new(system_dialog::WIDTH, height))
        } else {
            Task::none()
        }
    }

    fn remove_app_icon<'a>(&'a self, palette: &enzui_theme::Palette) -> Element<'a, ShellMessage> {
        let size = 36.0;
        let base: Element<'a, ShellMessage> = match &self.remove_app.icon {
            Some(path) => app_icons::icon(path, size).into_element(size),
            None => enz_icon(&self.remove_app.fallback_icon)
                .size(size * 0.72)
                .tint(palette.text_muted)
                .into_element(),
        };
        match &self.remove_app.target {
            Some(TargetKind::WebApp(info)) => {
                app_icons::web_app_badged(base, info.badge.as_deref(), size, palette)
            }
            _ => container(base).center(size).into(),
        }
    }

    fn remove_app_body<'a>(&'a self, palette: &enzui_theme::Palette) -> Element<'a, ShellMessage> {
        let title = format!("Remove {}?", self.remove_app.name);
        let header = system_dialog::header_with(self.remove_app_icon(palette), title, None);

        let Some(phase) = &self.remove_app.phase else {
            return system_dialog::body(vec![header], Space::new().height(0).into());
        };

        match phase {
            Phase::Checking => {
                let status = row![
                    enz_spinner().size(18.0).into_element(),
                    enz_text("Checking app…")
                        .muted_on(palette.surface)
                        .into_element(),
                ]
                .spacing(10)
                .align_y(Alignment::Center)
                .into();
                let actions = system_dialog::actions(
                    None,
                    [enz_button("Cancel", msg(Message::Cancel))
                        .kind(ButtonKind::Quiet)
                        .into_element()],
                );
                system_dialog::body(vec![header, status], actions)
            }
            Phase::Ready {
                can_delete_data,
                system_copy_remains,
                running,
                delete_sentence,
                scope,
                delete_data,
                ..
            } => {
                let mut sections = vec![header];
                let summary = match &self.remove_app.target {
                    Some(TargetKind::WebApp(_)) => {
                        if *delete_data {
                            "This removes the launcher and its app settings.".to_owned()
                        } else {
                            "This removes the launcher and its app settings. Site data stays in Browser.".to_owned()
                        }
                    }
                    Some(TargetKind::Flatpak {
                        browser_web_apps, ..
                    }) => {
                        let mut base = if scope == "system" {
                            "This removes the app for everyone on this computer. ".to_owned()
                        } else {
                            String::new()
                        };
                        if *system_copy_remains {
                            base.push_str("The copy for all users stays installed.");
                        } else {
                            base.push_str(if *delete_data {
                                "Flatpak also deletes your app data and resets permissions."
                            } else {
                                "Your app data stays on this computer."
                            });
                            if let Some(extra) =
                                web_apps::browser_web_apps_notice(*browser_web_apps)
                            {
                                base.push(' ');
                                base.push_str(&extra);
                            }
                        }
                        base
                    }
                    None => String::new(),
                };
                if !summary.is_empty() {
                    sections.push(system_dialog::message(summary, palette));
                }
                if *running {
                    sections.push(
                        enz_text(format!(
                            "{} is running. Closing it may lose unsaved work.",
                            self.remove_app.name
                        ))
                        .size(TextSize::Footnote)
                        .tone_on(TextTone::Warning, palette.surface)
                        .width(Length::Fill)
                        .into_element(),
                    );
                }
                if *can_delete_data {
                    static CHOICES: [RadioChoice<'static, bool>; 2] = [
                        RadioChoice::new("keep", false, "Keep app data"),
                        RadioChoice::new("delete", true, "Delete app data"),
                    ];
                    let group = enz_radio_group_keyed("", &CHOICES, Some(delete_data), |delete| {
                        msg(Message::SelectDelete(*delete))
                    })
                    .id("remove-app-data-choice".into())
                    .aria_label("App data")
                    .orientation(Orientation::Vertical)
                    .spacing(10.0)
                    .into_element();
                    if *delete_data && let Some(sentence) = delete_sentence {
                        sections.push(
                            column![
                                group,
                                container(
                                    enz_text(sentence.clone())
                                        .size(TextSize::Footnote)
                                        .muted_on(palette.surface)
                                        .width(Length::Fill)
                                        .into_element()
                                )
                                .padding(iced::Padding::ZERO.left(26.0)),
                            ]
                            .spacing(6)
                            .width(Length::Fill)
                            .into(),
                        );
                    } else {
                        sections.push(group);
                    }
                }
                let confirm_label = if *running {
                    "Close and remove"
                } else {
                    "Remove"
                };
                let actions = system_dialog::actions(
                    None,
                    [
                        enz_button("Cancel", msg(Message::Cancel))
                            .kind(ButtonKind::Quiet)
                            .id("remove-app-cancel".into())
                            .into_element(),
                        enzui_widgets::keyboard_capture::keyboard_precapture(
                            enz_button(confirm_label, msg(Message::Confirm))
                                .kind(ButtonKind::Destructive)
                                .enabled(self.remove_app.gate.armed())
                                .id("remove-app-confirm".into())
                                .into_element(),
                            |key, _| {
                                *key == iced::keyboard::Key::Named(
                                    iced::keyboard::key::Named::Enter,
                                )
                            },
                        ),
                    ],
                );
                system_dialog::body(sections, actions)
            }
            Phase::Removing { status } => {
                let progress = row![
                    enz_spinner().size(18.0).into_element(),
                    enz_text(status.clone())
                        .muted_on(palette.surface)
                        .width(Length::Fill)
                        .into_element(),
                ]
                .spacing(10)
                .align_y(Alignment::Center)
                .into();
                let actions = system_dialog::actions(
                    None,
                    [enz_button("Cancel", msg(Message::Cancel))
                        .kind(ButtonKind::Quiet)
                        .enabled(false)
                        .into_element()],
                );
                system_dialog::body(vec![header, progress], actions)
            }
            Phase::Error { message } => {
                let error = enz_text(message.clone())
                    .tone_on(TextTone::Danger, palette.surface)
                    .width(Length::Fill)
                    .into_element();
                let actions = system_dialog::actions(
                    None,
                    [enz_button("Close", msg(Message::Cancel))
                        .kind(ButtonKind::Secondary)
                        .id("remove-app-close".into())
                        .into_element()],
                );
                system_dialog::body(vec![header, error], actions)
            }
        }
    }

    pub(crate) fn remove_app_view(&self, id: window::Id) -> Option<Element<'_, ShellMessage>> {
        if self.remove_app.window != Some(id) {
            return None;
        }
        let palette = &self.window_tokens(Some(id)).palette;
        let body = self.remove_app_body(palette);
        Some(system_dialog::surface(body, palette))
    }
}
