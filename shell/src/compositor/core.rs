use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Duration;

use tokio::process::Command;

use super::{
    policy::{parse_keyboard, parse_keyboard_layout, parse_workspace},
    types::{Compositor, Snapshot},
};

/// How long a request waits for the compositor's answer.
const REQUEST_LIMIT: Duration = Duration::from_millis(1500);
/// A one-time request while the desktop starts. A compositor still starting on a
/// slow, software-rendered machine can take far longer to answer than later.
pub(crate) const STARTUP_REQUEST_LIMIT: Duration = Duration::from_secs(60);

impl Compositor {
    pub fn dock_changes(&self) -> iced::Subscription<()> {
        let socket = std::env::var_os("XDG_RUNTIME_DIR")
            .map(std::path::PathBuf::from)
            .map(|p| p.join("hypr").join(&self.instance).join(".socket2.sock"));
        iced::Subscription::run_with(socket, |socket| {
            crate::workspaces::dock_events(socket.clone())
        })
    }

    /// Requires an explicit nested instance and control binary; never targets the host by default.
    pub fn from_environment() -> Result<Self, String> {
        Self::new(
            std::env::var_os("ENZUI_HYPR_CONTROL_BIN")
                .map(PathBuf::from)
                .ok_or_else(|| tr("shell-launch-the-shell-with-enzui-hypr-shell"))?,
            std::env::var("HYPRLAND_INSTANCE_SIGNATURE")
                .map_err(|_| tr("shell-missing-nested-compositor-instance"))?,
        )
    }

    pub fn new(executable: PathBuf, instance: String) -> Result<Self, String> {
        if !executable.is_absolute()
            || !executable.is_file()
            || instance.is_empty()
            || instance.len() > 180
            || !instance
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err(tr("shell-invalid-nested-compositor-control-endpoint").into());
        }
        Ok(Self {
            executable,
            instance,
            workspace_output: None,
        })
    }

    /// Pauses the desktop's shortcuts while Settings records a new one, so
    /// the keys reach Settings; they come back by themselves after a while.
    pub async fn shortcut_recording(&self, on: bool) -> Result<(), String> {
        let lua = format!(
            "if enzui_shortcut_recording then return enzui_shortcut_recording({on}) end return \"ok\""
        );
        match self.request(&["eval", &lua]).await?.trim() {
            "ok" => Ok(()),
            _ => Err(tr("shell-shortcuts-could-not-be-paused").into()),
        }
    }
    /// Captures the current appearance before the caller writes a new theme.
    ///
    /// Call with `ready` after writing to start the dissolve. Capture can time out.
    pub async fn appearance_transition(&self, ready: bool) {
        const CAPTURE_BOUND: Duration = Duration::from_millis(250);
        let phase = if ready { "ready" } else { "begin" };
        let transition = |phase: &str| {
            format!(
                "repl local p = hl.plugin.enzui_appearance if p then return tostring(p.transition('{phase}')) end return 'false'"
            )
        };
        let mut reply = self.request(&["--batch", &transition(phase)]).await;
        if ready {
            return;
        }
        let captured = transition("captured");
        let deadline = tokio::time::Instant::now() + CAPTURE_BOUND;
        while matches!(&reply, Ok(reply) if reply.trim() == "pending")
            && tokio::time::Instant::now() < deadline
        {
            tokio::time::sleep(Duration::from_millis(4)).await;
            reply = self.request(&["--batch", &captured]).await;
        }
    }

    pub async fn desktop_fullscreen(&self) -> bool {
        let query = "repl return enzui_desktop_fullscreen and enzui_desktop_fullscreen()";
        self.request(&["--batch", query])
            .await
            .is_ok_and(|response| response.trim() == "true")
    }

    pub(crate) async fn request(&self, arguments: &[&str]) -> Result<String, String> {
        self.request_within(arguments, REQUEST_LIMIT).await
    }

    pub(crate) async fn request_within(
        &self,
        arguments: &[&str],
        limit: Duration,
    ) -> Result<String, String> {
        // Use the socket directly to avoid spawning a process on each idle poll.
        if let Some(socket) = self.request_socket() {
            return tokio::time::timeout(limit, request_socket(&socket, arguments))
                .await
                .map_err(|_| tr("shell-compositor-did-not-respond").to_owned())?;
        }
        let mut command = Command::new(&self.executable);
        command
            .args(["-i", self.instance.as_str()])
            .args(arguments)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        let output = tokio::time::timeout(limit, command.output())
            .await
            .map_err(|_| tr("shell-compositor-did-not-respond").to_owned())?
            .map_err(|error| tr!("shell-compositor-control-4", "arg0" => format!("{:}", error)))?;
        if !output.status.success() {
            // The caller can display this error in notification history.
            return Err(tr("shell-compositor-rejected-the-request").into());
        }
        String::from_utf8(output.stdout).map_err(|_| tr("shell-invalid-compositor-response").into())
    }

    pub async fn writing_request(&self, command: &str) -> Result<String, String> {
        let socket = self
            .request_socket()
            .ok_or_else(|| tr("writing-selection-unavailable"))?;
        tokio::time::timeout(
            Duration::from_millis(600),
            request_socket(&socket, &["enzuiwriting", command]),
        )
        .await
        .map_err(|_| tr("writing-selection-unavailable").to_owned())?
    }

    fn request_socket(&self) -> Option<std::path::PathBuf> {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        let socket = std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?)
            .join("hypr")
            .join(&self.instance)
            .join(".socket.sock");
        let metadata = std::fs::symlink_metadata(&socket).ok()?;
        (socket.is_absolute()
            && metadata.file_type().is_socket()
            && metadata.uid() == rustix::process::getuid().as_raw())
        .then_some(socket)
    }

    pub async fn snapshot(&self) -> Result<Snapshot, String> {
        let response = self.request(&["-j", "activeworkspace"]).await?;
        let workspace = parse_workspace(&response)?;
        let mode = self
            .request(&["--batch", &desktop_mode_query(workspace)])
            .await?;
        let tiling = match mode.trim() {
            "true" => true,
            "false" => false,
            _ => {
                return Err(tr("shell-desktop-window-policy-is-unavailable").into());
            }
        };
        let devices = self.request(&["-j", "devices"]).await.ok();
        let keyboard_layout = devices.as_deref().and_then(parse_keyboard_layout);
        let keyboard = devices.as_deref().and_then(parse_keyboard);
        Ok(Snapshot {
            workspace,
            tiling,
            keyboard_layout,
            keyboard,
        })
    }

    /// Starts or stops the Orca screen reader, as Super+Alt+S does.
    pub async fn toggle_screen_reader(&self) -> Result<(), String> {
        let reply = self.request(&["eval", r#"return hl.dispatch(hl.dsp.exec_cmd('pkill -u "$(id -u)" -x orca || exec orca --replace'))"#]).await?;
        if reply.trim() == "ok" || reply.trim().is_empty() {
            Ok(())
        } else {
            Err(tr("shell-the-screen-reader-could-not-be-started").into())
        }
    }

    /// Makes layout `index` of every keyboard active, or the next one.
    pub async fn switch_layout(&self, index: Option<usize>) -> Result<(), String> {
        let target = index.map_or_else(|| "next".to_owned(), |index| index.to_string());
        let reply = self.request(&["switchxkblayout", "all", &target]).await?;
        if reply.trim() == "ok" {
            Ok(())
        } else {
            Err(tr("shell-the-keyboard-layout-could-not-be-switched").into())
        }
    }

    pub async fn switch_workspace(&self, workspace: u32) -> Result<Snapshot, String> {
        if !(1..=9).contains(&workspace) {
            return Err(tr("shell-workspace-must-be-1-9").into());
        }
        let response = self
            .request(&[
                "eval",
                &format!("return hl.dispatch(hl.dsp.focus({{workspace={workspace}}}))"),
            ])
            .await?;
        if response.trim() != "ok" {
            return Err(tr("shell-workspace-change-was-rejected").into());
        }
        self.snapshot().await
    }

    /// Sets the default window mode and the desktops that keep their own,
    /// converting the windows of every desktop whose mode changes.
    pub async fn set_desktop_modes(
        &self,
        default: bool,
        modes: &std::collections::BTreeMap<u32, bool>,
    ) -> Result<Snapshot, String> {
        let response = self
            .request(&["eval", &desktop_modes_call(default, modes)])
            .await?;
        if response.trim() != "ok" {
            return Err(tr("shell-window-layout-change-was-rejected").into());
        }
        self.snapshot().await
    }

    pub async fn launch_app(&self, root: &std::path::Path, id: &str) -> Result<(), String> {
        if !crate::catalog::APPS.iter().any(|app| app.id == id) {
            return Err(tr("shell-unknown-application").into());
        }
        if !root.is_absolute() || !crate::catalog::executable(root, id).is_file() {
            return Err(tr("shell-application-is-not-installed").into());
        }
        if id == "enzimos-settings" {
            return self.launch_settings(root).await;
        }
        let quote =
            |path: &std::path::Path| format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"));
        let scope = crate::app_scope::shell_prefix(crate::catalog::desktop_id(id).unwrap_or(id));
        let command = format!(
            "{scope}{} {id}",
            quote(&root.join("scripts/launch-desktop-app"))
        );
        let lua = format!(
            "return hl.dispatch(hl.dsp.exec_cmd({}))",
            serde_json::to_string(&command).map_err(|error| error.to_string())?
        );
        let response = self.request(&["eval", &lua]).await?;
        if response.trim() == "ok" {
            Ok(())
        } else {
            Err(tr("shell-application-launch-was-rejected").into())
        }
    }

    /// Mirrors the desktop output; mirrored outputs are discovered through `monitors all`.
    pub async fn set_mirroring(&self, on: bool) -> Result<(), String> {
        let primary = self.desktop_output().await?;
        let (Some(name), Some(id)) = (primary["name"].as_str(), primary["id"].as_i64()) else {
            return Err(tr("shell-no-desktop-output").into());
        };
        let monitors: serde_json::Value =
            serde_json::from_str(&self.request(&["-j", "monitors", "all"]).await?)
                .map_err(|_| tr("shell-invalid-output-list"))?;
        let plain = |text: &str| {
            !text.is_empty()
                && text.len() <= 64
                && text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        };
        if !plain(name) {
            return Err(tr("shell-unexpected-output-name").into());
        }
        let mut lua = String::new();
        for monitor in monitors.as_array().into_iter().flatten() {
            let Some(other) = monitor["name"]
                .as_str()
                .filter(|other| *other != name && plain(other) && !other.starts_with("ENZREMOTE-"))
            else {
                continue;
            };
            let mirroring = monitor["mirrorOf"].as_str().unwrap_or("none");
            if on && mirroring != id.to_string() {
                let _ = writeln!(
                    lua,
                    "hl.monitor({{output = \"{other}\", mirror = \"{name}\"}})"
                );
            } else if !on && mirroring != "none" {
                let _ = writeln!(lua, "hl.monitor({{output = \"{other}\", mirror = \"\"}})");
            }
        }
        if lua.is_empty() {
            return Ok(());
        }
        lua.push_str("return \"ok\"");
        if self.request(&["eval", &lua]).await?.trim() == "ok" {
            Ok(())
        } else {
            Err(tr("shell-mirroring-was-rejected").into())
        }
    }

    /// The focused window's class, if a window has the focus.
    pub async fn active_class(&self) -> Option<String> {
        let active: serde_json::Value =
            serde_json::from_str(&self.request(&["-j", "activewindow"]).await.ok()?).ok()?;
        active["class"]
            .as_str()
            .filter(|class| !class.is_empty())
            .map(|class| class.chars().take(128).collect())
    }

    /// Remembers the apps that have windows now, for reopening after login.
    pub async fn remember_session_apps(&self) -> Result<(), String> {
        let clients: serde_json::Value =
            serde_json::from_str(&self.request(&["-j", "clients"]).await?)
                .map_err(|_| tr("shell-invalid-window-list"))?;
        let monitors: serde_json::Value =
            serde_json::from_str(&self.request(&["-j", "monitors"]).await?)
                .map_err(|_| tr("shell-invalid-display-list"))?;
        let path = crate::session_restore::path().ok_or_else(|| tr("shell-no-state-folder"))?;
        tokio::task::spawn_blocking(move || {
            let chosen = crate::session_restore::choose(
                &clients,
                &monitors,
                &crate::default_apps::by_window_class(),
            );
            crate::session_restore::save(&path, &chosen)
                .map_err(|_| tr("shell-open-apps-could-not-be-remembered").to_owned())
        })
        .await
        .map_err(|_| tr("shell-open-apps-could-not-be-remembered").to_owned())?
    }

    /// Restores remembered apps once per login, returning the number started.
    pub async fn restore_session_apps(&self) -> Result<usize, String> {
        let path = crate::session_restore::path().ok_or_else(|| tr("shell-no-state-folder"))?;
        if !crate::session_restore::first_restore_of_login() {
            return Ok(0);
        }
        let monitors: serde_json::Value =
            serde_json::from_str(&self.request(&["-j", "monitors"]).await?)
                .map_err(|_| tr("shell-invalid-display-list"))?;
        let connected: Vec<String> = monitors
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|monitor| monitor.get("name")?.as_str().map(str::to_owned))
            .collect();
        let launches = tokio::task::spawn_blocking(move || {
            let entries: std::collections::HashMap<String, (String, std::path::PathBuf)> =
                crate::default_apps::by_window_class()
                    .into_values()
                    .map(|(id, path, class)| (id, (class, path)))
                    .collect();
            crate::session_restore::load(&path)
                .into_iter()
                .enumerate()
                .filter_map(|(index, saved)| {
                    let (class, entry) = entries.get(&saved.id)?;
                    let activatable = crate::search::catalogue::dbus_activatable(entry);
                    Some((
                        crate::session_restore::launch_lua(
                            entry,
                            class,
                            &saved,
                            &connected,
                            index,
                            activatable.is_none(),
                        )?,
                        activatable,
                    ))
                })
                .collect::<Vec<_>>()
        })
        .await
        .map_err(|_| tr("shell-remembered-apps-could-not-be-read").to_owned())?;
        let mut started = 0;
        for (lua, activatable) in launches {
            if self.request(&["eval", &lua]).await?.trim() != "ok" {
                continue;
            }
            // `gio launch` would not wait for a service that is still starting.
            match activatable {
                Some(name) => {
                    started += usize::from(
                        crate::search::compositor::activate_application(&name)
                            .await
                            .is_ok(),
                    );
                }
                None => started += 1,
            }
        }
        if started > 0 {
            tokio::time::sleep(crate::session_restore::PLACEMENT).await;
        }
        self.request(&["eval", crate::session_restore::END_LUA])
            .await?;
        Ok(started)
    }

    /// Opens a mounted removable drive in the default file manager.
    pub async fn open_folder(&self, folder: &std::path::Path) -> Result<(), String> {
        if !crate::drives::openable(folder) {
            return Err(tr("shell-only-removable-drives-are-opened").into());
        }
        let locale = crate::app_scope::shell_locale_prefix();
        let command = format!(
            "{locale}xdg-open '{}'",
            folder.to_string_lossy().replace('\'', "'\\''")
        );
        let lua = format!(
            "return hl.dispatch(hl.dsp.exec_cmd({}))",
            serde_json::to_string(&command).map_err(|error| error.to_string())?
        );
        if self.request(&["eval", &lua]).await?.trim() == "ok" {
            Ok(())
        } else {
            Err(tr("shell-opening-the-drive-was-rejected").into())
        }
    }

    pub async fn launch_notification_settings(&self, root: &std::path::Path) -> Result<(), String> {
        self.launch_settings_page(root, "notifications").await
    }
    /// Opens Settings where it was last closed.
    pub async fn launch_settings(&self, root: &std::path::Path) -> Result<(), String> {
        self.launch_settings_target(root, None, None).await
    }
    pub async fn launch_settings_page(
        &self,
        root: &std::path::Path,
        page: &str,
    ) -> Result<(), String> {
        self.launch_settings_target(root, Some(page), None).await
    }
    pub async fn launch_settings_plugin(
        &self,
        root: &std::path::Path,
        id: &str,
    ) -> Result<(), String> {
        crate::bar_layout::Item::new(format!("plugin:{id}/entry"), true)?;
        self.launch_settings_target(root, Some("plugins/installed"), Some(id))
            .await
    }
    async fn launch_settings_target(
        &self,
        root: &std::path::Path,
        page: Option<&str>,
        plugin: Option<&str>,
    ) -> Result<(), String> {
        if page.is_some_and(|page| !crate::settings_catalog::valid_route(page)) {
            return Err(tr("shell-unknown-settings-page").into());
        }
        static START: tokio::sync::Mutex<Option<tokio::time::Instant>> =
            tokio::sync::Mutex::const_new(None);
        let rejected = || tr("shell-settings-launch-was-rejected").to_owned();
        let mut retry = START.try_lock().map_err(|_| rejected())?;
        if retry.is_some_and(|at| tokio::time::Instant::now() < at) {
            return Err(rejected());
        }
        *retry = Some(tokio::time::Instant::now() + Duration::from_secs(3));
        let executable = crate::catalog::executable(root, "enzimos-settings");
        if !root.is_absolute() || !crate::native_helper::available(&executable) {
            return Err(tr("shell-settings-executable-is-unavailable").into());
        }
        let store = crate::settings::Store::from_environment()
            .ok_or_else(|| tr("shell-settings-store-is-unavailable"))?;
        let running = self.running_settings_window(&executable, None).await;
        let output = self.desktop_output().await.map_err(|_| rejected())?;
        let name = output["name"]
            .as_str()
            .filter(|name| crate::desktop_frame::valid_output(name))
            .ok_or_else(|| tr("shell-missing-settings-output"))?;
        let lua = format!(
            "repl {}\n{}\nreturn string.format('%d %d %d %d',enzui_settings_size({}))",
            include_str!("../../../config/output-size.lua"),
            include_str!("../../../config/settings-launch.lua"),
            serde_json::to_string(name)
                .map_err(|_| rejected())?
                .replace(';', "\\059")
        );
        let sizes = self
            .request(&["--batch", &lua])
            .await
            .map_err(|_| rejected())?;
        let sizes = sizes
            .split_whitespace()
            .map(str::parse::<u16>)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| rejected())?;
        let [width, height, max_width, max_height] = sizes.as_slice() else {
            return Err(rejected());
        };
        let mut command = Command::new(&executable);
        if let Some(page) = page {
            command.env("ENZUI_SETTINGS_PAGE", page);
        } else {
            command.env_remove("ENZUI_SETTINGS_PAGE");
        }
        let mut child = command
            .process_group(0)
            .env(crate::native_helper::CHILD_ROLE, "settings")
            .env("ENZUI_SETTINGS_WIDTH", width.to_string())
            .env("ENZUI_SETTINGS_HEIGHT", height.to_string())
            .env("ENZUI_SETTINGS_MAX_WIDTH", max_width.to_string())
            .env("ENZUI_SETTINGS_MAX_HEIGHT", max_height.to_string())
            .env("ENZUI_SETTINGS_PLUGIN", plugin.unwrap_or(""))
            .env("ENZUI_HYPR_CONTROL_BIN", &self.executable)
            .env("ENZUI_DESKTOP_ROOT", root)
            .env("ENZUI_SHELL_SETTINGS", store.path())
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| rejected())?;
        let mut group = crate::native_helper::StartupGroup::new(child.id());
        let pid = child.id().ok_or_else(rejected)?;
        let started = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                tokio::select! {
                    status = child.wait() => {
                        if !status.ok()?.success() { return None; }
                        if let Some(recipient) = &running {
                            let live = self.running_settings_window(&executable, Some(recipient.pid)).await?;
                            return (live.start == recipient.start).then_some(Some(live));
                        }
                        // A cold D-Bus activation can acknowledge the intent before
                        // its background process has mapped the first window.
                        let bus = crate::bus::session().await?;
                        let (owner, start) = Self::settings_owner(&bus).await?;
                        loop {
                            if let Some(live) = self.running_settings_window(&executable, Some(owner)).await {
                                return (live.start == start).then_some(Some(live));
                            }
                            if crate::clipboard::session::start(owner).ok() != Some(start) {
                                return None;
                            }
                            tokio::time::sleep(Duration::from_millis(150)).await;
                        }
                    }
                    () = tokio::time::sleep(Duration::from_millis(150)) => {}
                }
                if self.running_settings_window(&executable,Some(pid)).await.is_some() {
                    return Some(None);
                }
            }
        }).await;
        let recipient = match started {
            Ok(Some(window)) => window,
            failure => {
                *retry = Some(tokio::time::Instant::now() + Duration::from_secs(3));
                return Err(if failure.is_err() {
                    tr("shell-settings-open-timeout").to_owned()
                } else {
                    rejected()
                });
            }
        };
        *retry = None;
        if let Some(window) = recipient {
            self.dock_window_action(window, "focus")
                .await
                .map_err(|_| rejected())?;
        } else {
            group.detach();
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
        }
        Ok(())
    }

    async fn settings_owner(bus: &zbus::Connection) -> Option<(u32, u64)> {
        let proxy = zbus::fdo::DBusProxy::new(bus).await.ok()?;
        let name = zbus::names::BusName::try_from(crate::settings_agent::APP_ID).ok()?;
        let pid = proxy.get_connection_unix_process_id(name).await.ok()?;
        Some((pid, crate::clipboard::session::start(pid).ok()?))
    }

    async fn running_settings_window(
        &self,
        executable: &std::path::Path,
        expected_pid: Option<u32>,
    ) -> Option<crate::search::WindowTarget> {
        let windows = self.windows().await.ok()?;
        Self::verified_settings_window(executable, expected_pid, &windows)
    }

    fn verified_settings_window(
        executable: &std::path::Path,
        expected_pid: Option<u32>,
        windows: &[serde_json::Value],
    ) -> Option<crate::search::WindowTarget> {
        use std::os::unix::fs::MetadataExt as _;
        let executable = std::fs::metadata(executable).ok()?;
        windows
            .iter()
            .filter(|window| {
                crate::search::compositor::local_client(window)
                    && window["mapped"] == true
                    && window["class"] == "dev.enzim.Settings"
            })
            .filter_map(|window| {
                let target = crate::search::compositor::target(window)?;
                if expected_pid.is_some_and(|pid| pid != target.pid) {
                    return None;
                }
                let running = std::fs::metadata(format!("/proc/{}/exe", target.pid)).ok()?;
                (running.dev() == executable.dev() && running.ino() == executable.ino()).then_some(
                    (
                        window["focusHistoryID"].as_i64().unwrap_or(i64::MAX),
                        target,
                    ),
                )
            })
            .min_by_key(|(history, _)| *history)
            .map(|(_, target)| target)
    }

    pub async fn install_drag_maximize(&self, accent: [u8; 3], radius: u16) -> Result<(), String> {
        let executable = std::env::current_exe()
            .map_err(|_| tr("shell-cannot-locate-the-maximize-preview-helper"))?
            .with_file_name("enzimos-maximize-preview");
        if !executable.is_file() {
            return Err(tr("shell-maximize-preview-helper-is-unavailable").into());
        }
        let output = self.desktop_output().await?;
        let name = output["name"]
            .as_str()
            .filter(|name| crate::desktop_frame::valid_output(name))
            .ok_or_else(|| tr("shell-missing-maximize-preview-output"))?;
        let lua = self.drag_maximize_payload(name, &executable, accent, radius);
        if self.request(&["eval", &lua]).await?.trim() != "ok" {
            return Err(tr("shell-drag-to-maximize-was-rejected").into());
        }
        Ok(())
    }
    pub(super) fn drag_maximize_payload(
        &self,
        output: &str,
        executable: &std::path::Path,
        accent: [u8; 3],
        radius: u16,
    ) -> String {
        // io.popen runs this through a shell, so both arguments are quoted.
        let quote = |value: &str| format!("'{}'", value.replace('\'', "'\\''"));
        let command = format!(
            "exec {} {}",
            quote(&executable.to_string_lossy()),
            quote(output)
        );
        let encode = |value: &str| {
            // Lua long-bracket quoting is avoided: these are plain shell and hex
            // strings, so escaping quotes and backslashes is sufficient.
            format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
        };
        // The leading newline matters: the file opens with a `--` comment, and
        // hyprctl would otherwise read the payload as a command-line flag.
        format!(
            "\n{}\nassert(enzui_drag_maximize_install({}), \"install failed\") assert(enzui_drag_maximize_theme({}, {}), \"theme failed\") {}",
            concat!(
                "\n",
                include_str!("../../../config/output-size.lua"),
                "\n",
                include_str!("../../../config/drag-maximize.lua")
            ),
            encode(&command),
            encode(&format!(
                "{:02x}{:02x}{:02x}",
                accent[0], accent[1], accent[2]
            )),
            radius.min(512),
            sidebar_chrome_accent(accent)
        )
    }
    pub async fn apply_titlebar_theme(
        &self,
        theme: &crate::titlebar_theme::TitleBarTheme,
    ) -> Result<(), String> {
        if self.request(&["eval", &theme.lua()]).await?.trim() != "ok" {
            return Err(tr("shell-title-bar-theme-was-rejected").into());
        }
        Ok(())
    }
    pub async fn update_drag_maximize_theme(
        &self,
        accent: [u8; 3],
        radius: u16,
    ) -> Result<(), String> {
        let lua = format!(
            "assert(enzui_drag_maximize_theme, \"drag-maximize is not installed\") assert(enzui_drag_maximize_theme({}, {}), \"theme failed\") {}",
            serde_json::to_string(&format!(
                "{:02x}{:02x}{:02x}",
                accent[0], accent[1], accent[2]
            ))
            .map_err(|_| tr("shell-cannot-encode-the-preview-accent"))?,
            radius.min(512),
            sidebar_chrome_accent(accent)
        );
        if self.request(&["eval", &lua]).await?.trim() != "ok" {
            return Err(tr("shell-drag-to-maximize-accent-was-rejected").into());
        }
        Ok(())
    }
    pub async fn focus_notification_center(&self) -> Result<(), String> {
        self.focus_owned_popup(
            "dev.enzim.NotificationCenter",
            tr("shell-notification-center"),
        )
        .await
    }
    pub async fn focus_dock(&self) -> Result<(), String> {
        self.focus_owned_popup("dev.enzim.Dock", "dock").await
    }
    pub async fn focus_control_center(&self) -> Result<(), String> {
        self.cache_control_center("true").await
    }
    pub async fn park_control_center(&self) -> Result<(), String> {
        self.cache_control_center("false").await
    }
    pub async fn prepare_control_center_frame(&self) -> Result<(), String> {
        self.cache_control_center(r#""prepare""#).await
    }
    /// Prepares Control Center, retrying while the compositor has yet to map its surface.
    pub async fn prepare_new_control_center_frame(&self) -> Result<(), String> {
        let mut result = self.prepare_control_center_frame().await;
        for _ in 0..20 {
            if result.is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
            result = self.prepare_control_center_frame().await;
        }
        result
    }
    async fn cache_control_center(&self, visible: &str) -> Result<(), String> {
        let lua = format!(
            "assert(enzui_control_center_cache({}, {visible}));return true",
            std::process::id()
        );
        if self.request(&["eval", &lua]).await?.trim() != "ok" {
            return Err(tr("shell-control-center-placement-was-rejected").into());
        }
        Ok(())
    }
    pub async fn focus_overview(&self) -> Result<(), String> {
        self.focus_owned_popup("dev.enzim.WorkspaceOverview", "overview")
            .await
    }
    /// Lifts the desktop switcher's scrim as the switcher starts hiding, or
    /// restores it when a hiding switcher is shown again.
    pub async fn overview_backdrop(&self, shown: bool) -> Result<(), String> {
        let lua = format!(
            "local scene=hl.plugin and hl.plugin.enzui_sidebar_scene\nif scene and type(scene.overview_backdrop)==\"function\" then assert(scene.overview_backdrop({}, {shown}),\"Desktop switcher backdrop rejected\") end\nreturn {{ok=true}}",
            std::process::id()
        );
        self.request(&["eval", &lua]).await.map(drop)
    }
    pub async fn focus_plugin_panel(&self) -> Result<(), String> {
        self.focus_owned_popup("dev.enzim.PluginPanel", tr("shell-plugin-panel"))
            .await
    }
    pub async fn focus_desktop_bar(&self) -> Result<(), String> {
        self.focus_owned_popup("dev.enzim.Desktop", "bar").await
    }
    pub async fn restore_bar_from_dock(&self) -> Result<(), String> {
        self.focus_owned_popup_if("dev.enzim.Desktop", "bar", Some("dev.enzim.Dock"))
            .await
    }
    async fn focus_owned_popup(&self, class: &str, name: &str) -> Result<(), String> {
        self.focus_owned_popup_if(class, name, None).await
    }
    /// Moves this process's `dialog` window over the newest mapped window of
    /// `app` on the same workspace. `Ok(false)` means the dialog has not
    /// mapped yet; with no such app window it stays where its rule put it.
    pub async fn center_dialog_over(&self, dialog: &str, app: &str) -> Result<bool, String> {
        let script = format!(
            "repl {}",
            center_dialog_lua(dialog, app, std::process::id())
        );
        let reply = self.request(&["--batch", &script]).await?;
        match reply.trim() {
            "waiting" => Ok(false),
            "kept" | "moved" => Ok(true),
            _ => Err(tr("shell-compositor-rejected-the-request").into()),
        }
    }
    async fn focus_owned_popup_if(
        &self,
        class: &str,
        name: &str,
        from: Option<&str>,
    ) -> Result<(), String> {
        let guard = from.map(|from| format!("local current=hl.get_active_window();if not current or current.pid~={} or current.class~={} then return true end;",std::process::id(),serde_json::to_string(from).expect("serializing a string cannot fail"))).unwrap_or_default();
        let class =
            serde_json::to_string(class).map_err(|_| tr("shell-cannot-encode-popup-class"))?;
        let ambiguous = serde_json::to_string(&tr!("shell-ambiguous", "arg0" => name.to_owned()))
            .map_err(|_| tr("shell-cannot-encode-popup-error"))?;
        let unavailable =
            serde_json::to_string(&tr!("shell-is-unavailable", "arg0" => name.to_owned()))
                .map_err(|_| tr("shell-cannot-encode-popup-error"))?;
        let lua = format!(
            "{guard}local target=nil;for _,w in ipairs(hl.get_windows()) do if w.mapped and w.pid=={} and w.class=={class} then if target then error({ambiguous}) end;target=w end end;if not target then error({unavailable}) end;local previous=hl.get_config(\"cursor.no_warps\");assert(type(previous)==\"boolean\",\"Missing cursor warp policy\");if not previous then hl.config({{cursor={{no_warps=true}}}}) end;local ok,result=pcall(function() hl.dispatch(hl.dsp.focus({{window=target}}));return hl.dispatch(hl.dsp.window.alter_zorder({{mode=\"top\",window=target}})) end);if not previous then hl.config({{cursor={{no_warps=false}}}}) end;if not ok then error(result) end;return result",
            std::process::id()
        );
        if self.request(&["eval", &lua]).await?.trim() != "ok" {
            return Err(tr!("shell-focus-was-rejected", "arg0" => name.to_owned()));
        }
        Ok(())
    }
    pub async fn install_notification_shortcut(
        &self,
        receiver: crate::shortcuts::Receiver,
    ) -> Result<(), String> {
        let executable = std::env::current_exe()
            .map_err(|_| tr("shell-cannot-locate-shortcut-helper"))?
            .with_file_name("enzimos-shell-command");
        if !executable.is_file() {
            return Err(tr("shell-notification-shortcut-helper-is-unavailable").into());
        }
        let command = format!(
            "'{}' notifications {}",
            executable.to_string_lossy().replace('\'', "'\\''"),
            receiver.arguments()
        );
        let lua = format!(
            "hl.unbind(\"SUPER + N\"); enzui_notification_binding=hl.bind(\"SUPER + N\",hl.dsp.exec_cmd({}));if not enzui_notification_binding then error(\"Notification binding was rejected\") end",
            serde_json::to_string(&command)
                .map_err(|_| tr("shell-cannot-encode-notification-shortcut"))?
        );
        if self.request(&["eval", &lua]).await?.trim() != "ok" {
            return Err(tr("shell-notification-shortcut-was-rejected").into());
        }
        Ok(())
    }
    pub async fn install_settings_shortcut(&self, root: &std::path::Path) -> Result<bool, String> {
        let executable = crate::catalog::executable(root, "enzimos-settings");
        let lua = format!(
            "if enzui_settings_binding then enzui_settings_binding:remove() end; enzui_settings_binding=hl.bind(\"SUPER + code:59\",function() for _,w in ipairs(hl.get_windows()) do if w.pid=={} and (w.class==\"dev.enzim.PluginPanel\" or w.class==\"dev.enzim.ControlCenter\" or w.class==\"dev.enzim.WorkspaceOverview\" or w.class==\"dev.enzim.Launcher\" or w.class==\"dev.enzim.QuickSearch\" or w.class==\"dev.enzim.NotificationCenter\") then hl.dispatch(hl.dsp.window.close({{window=w}})) end end; return hl.dispatch(hl.dsp.event(\"enzui-command:settings\")) end)",
            std::process::id()
        );
        if self.request(&["eval", &lua]).await?.trim() != "ok" {
            return Err(tr("shell-settings-recovery-shortcut-was-rejected").into());
        }
        Ok(crate::native_helper::available(&executable))
    }

    pub async fn desktop_output(&self) -> Result<serde_json::Value, String> {
        self.select_desktop_output(None, false, REQUEST_LIMIT).await
    }

    /// The desktop output while the desktop starts, with the startup request limit.
    pub(crate) async fn starting_desktop_output(&self) -> Result<serde_json::Value, String> {
        self.select_desktop_output(None, false, STARTUP_REQUEST_LIMIT)
            .await
    }

    /// The active local output, with the primary display as a fallback.
    pub async fn focused_output(&self) -> Result<serde_json::Value, String> {
        self.select_desktop_output(None, true, REQUEST_LIMIT).await
    }

    pub(super) async fn named_desktop_output(
        &self,
        name: &str,
    ) -> Result<serde_json::Value, String> {
        self.select_desktop_output(Some(name), false, REQUEST_LIMIT)
            .await
    }

    async fn select_desktop_output(
        &self,
        required: Option<&str>,
        focused: bool,
        limit: Duration,
    ) -> Result<serde_json::Value, String> {
        let outputs = self.monitor_values(limit).await?;
        let preferred =
            crate::settings::Store::from_environment().and_then(|store| store.primary_display());
        select_output(&outputs, required.or(preferred.as_deref()), focused)
            .filter(|output| required.is_none_or(|name| output["name"] == name))
            .ok_or_else(|| tr("shell-no-desktop-output-is-available").into())
    }

    async fn monitor_values(&self, limit: Duration) -> Result<Vec<serde_json::Value>, String> {
        serde_json::from_str(&self.request_within(&["-j", "monitors"], limit).await?)
            .map_err(|_| tr("shell-invalid-desktop-output-list").into())
    }

    /// Enabled local outputs in their visible orientation, with keyboard focus first.
    pub async fn desktop_outputs(&self) -> Result<Vec<serde_json::Value>, String> {
        let mut outputs = self.monitor_values(REQUEST_LIMIT).await?;
        outputs.retain(eligible_output);
        outputs.sort_by_key(|output| output["focused"] != true);
        Ok(outputs.into_iter().map(oriented_output).collect())
    }

    /// How the primary output differs from the one the shell's frame was made
    /// for: another output, size or rotation needs a new shell; a scale or
    /// origin change on the same output needs only the bar placed again.
    pub async fn primary_change(&self) -> OutputChange {
        let Ok(output) = self.desktop_output().await else {
            return OutputChange::Same;
        };
        let current = OutputKey::of(&output);
        PRIMARY
            .lock()
            .ok()
            .map_or(OutputChange::Same, |mut recorded| {
                recorded
                    .get_or_insert_with(|| current.clone())
                    .change_to(&current)
            })
    }

    /// Fits and centres this process's Welcome window in its output's work
    /// area. Ahead of a change to an output's scale, it places the window in
    /// the work area that output will have.
    pub async fn place_welcome(&self, rescale: Option<(&str, f64)>) {
        let rescale = rescale
            .filter(|(_, scale)| scale.is_finite())
            .and_then(|(output, scale)| {
                Some(format!("{}, {scale}", serde_json::to_string(output).ok()?))
            })
            .unwrap_or_else(|| "nil, nil".to_owned());
        let lua = format!(
            "{}\n{}\nreturn enzui_place_welcome({}, {rescale})",
            include_str!("../../../config/output-size.lua"),
            include_str!("../../../config/welcome-placement.lua"),
            std::process::id(),
        );
        let _ = self.request(&["eval", &lua]).await;
    }

    /// Resizes this process's mapped `class` window to `height` logical pixels,
    /// keeping its width and top edge.
    pub async fn shrink_prompt(&self, class: &str, height: f32) {
        if !height.is_finite() || height <= 0.0 {
            return;
        }
        let lua = format!(
            "for _,w in ipairs(hl.get_windows()) do if w.mapped and w.pid=={} and w.class=={} then return hl.dispatch(hl.dsp.window.resize({{window=w,x=w.size.x,y={}}})) end end",
            std::process::id(),
            serde_json::to_string(class).expect("serializing a string cannot fail"),
            height.ceil(),
        );
        let _ = self.request(&["eval", &lua]).await;
    }

    /// Tells the shell that a display's scale is about to change and waits
    /// until it has hidden its chrome, so the bar is not seen at the old
    /// output's size, or moved by the compositor while the change settles.
    /// Returns whether the shell answered: without a shell, or with one that
    /// does not know the request, the change goes ahead after a short wait.
    pub async fn hide_chrome_for_rescale(&self) -> bool {
        use tokio::io::AsyncBufReadExt;
        let Some(socket) = self.event_socket() else {
            return false;
        };
        let answer = async {
            // Listening before asking, so the answer cannot be missed.
            let stream = tokio::net::UnixStream::connect(&socket).await.ok()?;
            if stream.peer_cred().ok().map(|peer| peer.uid())
                != Some(rustix::process::getuid().as_raw())
            {
                return None;
            }
            self.request(&["dispatch", &event_call("enzui-command:output-rescaling")])
                .await
                .ok()?;
            let mut lines = tokio::io::BufReader::new(stream).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if line == format!("custom>>{RESCALE_HIDDEN}") {
                    return Some(());
                }
            }
            None
        };
        matches!(
            tokio::time::timeout(RESCALE_ANSWER, answer).await,
            Ok(Some(()))
        )
    }

    /// Tells the shell the scale change requested after
    /// [`Self::hide_chrome_for_rescale`] was applied or failed.
    pub async fn rescale_finished(&self) {
        let _ = self
            .request(&["dispatch", &event_call("enzui-command:output-rescaled")])
            .await;
    }

    /// Hands the shell what follows a login sharing choice: publishing the appearance, or an
    /// opt-out that Settings could not wait for.
    pub async fn login_sharing_changed(&self, shared: bool) {
        let command = if shared {
            "enzui-command:publish-login-appearance"
        } else {
            "enzui-command:stop-login-sharing"
        };
        let _ = self.request(&["dispatch", &event_call(command)]).await;
    }

    /// Places the clipboard preview window over `room` on this process's bar, given in bar
    /// coordinates, before the window maps.
    pub async fn prepare_private_preview(&self, room: iced::Rectangle) -> Result<(), String> {
        let lua = prepare_private_preview_lua(std::process::id(), room);
        let reply = self.request(&["--batch", &format!("repl {lua}")]).await?;
        if reply.trim() == "ok" {
            Ok(())
        } else {
            Err(reply.trim().to_owned())
        }
    }

    /// Moves the clipboard preview window over `room` on this process's bar and keeps its
    /// first-map placement rule aligned without dynamic size limits.
    pub async fn move_private_preview(&self, room: iced::Rectangle) {
        let lua = move_private_preview_lua(std::process::id(), room);
        let _ = self.request(&["eval", &lua]).await;
    }

    /// Raises the clipboard preview window above this process's bar again.
    pub async fn raise_private_preview(&self) {
        let lua = format!(
            "for _,w in ipairs(hl.get_windows()) do if w.mapped and w.pid=={pid} and w.class=='dev.enzim.ClipboardPreview' then \
             hl.dispatch(hl.dsp.window.alter_zorder({{window=w,mode='top'}})) end end",
            pid = std::process::id(),
        );
        let _ = self.request(&["eval", &lua]).await;
    }

    /// Answers [`Self::hide_chrome_for_rescale`]: the chrome is hidden.
    pub async fn chrome_hidden_for_rescale(&self) {
        let _ = self
            .request(&["dispatch", &event_call(RESCALE_HIDDEN)])
            .await;
    }

    /// Whether the compositor has finished with its outputs: it pins an
    /// output-management change as monitor rules a moment later, and that
    /// moves windows on the output again. A compositor without pinning is
    /// settled, and so is one that cannot be asked.
    pub async fn outputs_settled(&self) -> bool {
        // `eval` answers only "ok"; a value comes back from `repl`, and a
        // batch splits at semicolons, so the query has none.
        let query = "repl return tostring(enzui_outputs_settled == nil or enzui_outputs_settled())";
        !matches!(
            self.request(&["--batch", query])
                .await
                .as_deref()
                .map(str::trim),
            Ok("false")
        )
    }
}

fn select_output(
    outputs: &[serde_json::Value],
    preferred: Option<&str>,
    focused: bool,
) -> Option<serde_json::Value> {
    let position = |output: &serde_json::Value, key: &str| output[key].as_i64().unwrap_or(0);
    outputs
        .iter()
        .filter(|output| eligible_output(output))
        .min_by_key(|output| {
            (
                !(focused && output["focused"] == true),
                preferred.is_none_or(|name| output["name"] != name),
                position(output, "y"),
                position(output, "x"),
                position(output, "id"),
            )
        })
        .cloned()
        .map(oriented_output)
}

fn eligible_output(output: &serde_json::Value) -> bool {
    output["name"]
        .as_str()
        .is_some_and(crate::desktop_frame::valid_output)
        && output["disabled"] != true
        && output["mirrorOf"]
            .as_str()
            .is_none_or(|name| name == "none")
}

fn oriented_output(mut output: serde_json::Value) -> serde_json::Value {
    if output["transform"].as_i64().is_some_and(|t| t % 2 == 1) {
        let (width, height) = (output["width"].take(), output["height"].take());
        output["width"] = height;
        output["height"] = width;
    }
    output
}

/// The shell's answer to a rescale announcement, on the event socket.
const RESCALE_HIDDEN: &str = "enzui-output-rescale-hidden";

/// How long Settings waits for the shell to hide its chrome before changing
/// a display's scale anyway: the shell answers once its fade, at most the
/// theme's normal motion, has reached the screen.
const RESCALE_ANSWER: Duration = Duration::from_millis(600);

fn event_call(name: &str) -> String {
    format!("hl.dsp.event(\"{name}\")")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputChange {
    Same,
    /// Same output, size and rotation at another scale or desktop position.
    Reflow,
    Moved,
}

#[derive(Clone, PartialEq)]
pub(crate) struct OutputKey {
    name: String,
    width: u64,
    height: u64,
    scale: String,
    position: (i64, i64),
    transform: i64,
}

impl OutputKey {
    pub(crate) fn of(output: &serde_json::Value) -> Self {
        Self {
            name: output["name"].as_str().unwrap_or_default().into(),
            width: output["width"].as_u64().unwrap_or(0),
            height: output["height"].as_u64().unwrap_or(0),
            scale: output["scale"].to_string(),
            position: (
                output["x"].as_i64().unwrap_or(0),
                output["y"].as_i64().unwrap_or(0),
            ),
            transform: output["transform"].as_i64().unwrap_or(0),
        }
    }

    pub(crate) fn change_to(&self, current: &Self) -> OutputChange {
        let reflowed = Self {
            scale: current.scale.clone(),
            position: current.position,
            ..self.clone()
        };
        if reflowed != *current {
            OutputChange::Moved
        } else if self != current {
            OutputChange::Reflow
        } else {
            OutputChange::Same
        }
    }
}

/// Records the geometry once the bar has been laid out for the same output.
pub(crate) fn record_reflow(output: &serde_json::Value) {
    let current = OutputKey::of(output);
    if let Ok(mut recorded) = PRIMARY.lock()
        && recorded
            .as_ref()
            .is_none_or(|primary| primary.change_to(&current) == OutputChange::Reflow)
    {
        *recorded = Some(current);
    }
}

pub(crate) static PRIMARY: std::sync::Mutex<Option<OutputKey>> = std::sync::Mutex::new(None);

/// Leaves the planned-restart marker for the installed supervisor and ends
/// the shell.
pub fn restart_for_new_output() -> ! {
    if let Some(runtime) = std::env::var_os("ENZUI_HYPR_RUNROOT")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        let _ = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(runtime.join("outputs-changed"));
    }
    eprintln!("enzimos-shell: the primary output changed; restarting on the new one");
    crate::idle::restore_outputs();
    std::process::exit(0)
}

// Retain the global tiling fallback for compositors without per-desktop policy.
fn desktop_mode_query(workspace: u32) -> String {
    format!(
        "repl return tostring(enzui_desktop_tiling_at and enzui_desktop_tiling_at({workspace}) or (enzui_desktop_tiling_at == nil and enzui_desktop.tiling == true))"
    )
}

fn desktop_modes_call(default: bool, modes: &std::collections::BTreeMap<u32, bool>) -> String {
    let modes: Vec<String> = modes
        .iter()
        .map(|(desktop, mode)| format!("[{desktop}]={mode}"))
        .collect();
    format!(
        "return enzui_set_desktop_modes({default}, {{{}}})",
        modes.join(",")
    )
}

fn request_line(arguments: &[&str]) -> String {
    let mut flags = String::new();
    let mut batch = false;
    let mut words = Vec::new();
    for argument in arguments {
        match *argument {
            "-j" if !flags.contains('j') => flags.push('j'),
            "--batch" => batch = true,
            word => words.push(word),
        }
    }
    let body = words.join(" ");
    if batch {
        format!("[[BATCH]]{body}")
    } else {
        format!("{flags}/{body}")
    }
}

// A workspace change fans out to multiple independent Shell subscriptions.
// Leave room in the compositor's ten-connection queue for other clients.
static CONTROL_REQUESTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

async fn connect_control(socket: &std::path::Path) -> std::io::Result<tokio::net::UnixStream> {
    let mut delay = Duration::from_millis(2);
    loop {
        match tokio::net::UnixStream::connect(socket).await {
            // Linux returns EAGAIN for a full nonblocking Unix listener. Both
            // callers enforce a deadline covering the permit, connect and I/O.
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(Duration::from_millis(32));
            }
            result => return result,
        }
    }
}

async fn request_socket(socket: &std::path::Path, arguments: &[&str]) -> Result<String, String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let _permit = CONTROL_REQUESTS.acquire().await.expect("static semaphore");
    // Never replay a command after the connection has been established.
    let mut stream = connect_control(socket)
        .await
        .map_err(|error| tr!("shell-compositor-control-4", "arg0" => format!("{:}", error)))?;
    if stream.peer_cred().ok().map(|peer| peer.uid()) != Some(rustix::process::getuid().as_raw()) {
        return Err(tr("shell-compositor-control-socket-belongs-to-another-user").into());
    }
    stream
        .write_all(request_line(arguments).as_bytes())
        .await
        .map_err(|error| tr!("shell-compositor-control-4", "arg0" => format!("{:}", error)))?;
    let mut reply = Vec::new();
    stream
        .take(16 << 20)
        .read_to_end(&mut reply)
        .await
        .map_err(|error| tr!("shell-compositor-control-4", "arg0" => format!("{:}", error)))?;
    let reply = String::from_utf8(reply).map_err(|_| tr("shell-invalid-compositor-response"))?;
    if reply.starts_with("error:") {
        return Err(tr("shell-compositor-rejected-the-request").into());
    }
    Ok(reply)
}

/// Authorizes this process's next capture child; unsupported compositors may reject the
/// announcement.
/// Blocks for at most one second.
pub fn announce_capture(executable: &std::path::Path) -> Result<(), String> {
    use std::io::{Read, Write};
    let path = executable
        .to_str()
        .filter(|p| p.starts_with('/') && !p.contains(char::is_whitespace))
        .ok_or_else(|| tr("shell-unsupported-capture-helper-path"))?;
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| tr("shell-no-runtime-directory"))?;
    let instance = std::env::var("HYPRLAND_INSTANCE_SIGNATURE")
        .ok()
        .filter(|i| !i.is_empty() && !i.contains('/'))
        .ok_or_else(|| tr("shell-no-compositor-instance"))?;
    let mut stream = std::os::unix::net::UnixStream::connect(
        runtime.join("hypr").join(instance).join(".socket.sock"),
    )
    .map_err(|_| tr("shell-compositor-control-is-unavailable"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
    stream
        .write_all(format!("/enzuiadmit intent capture {path} 3000").as_bytes())
        .map_err(|_| tr("shell-compositor-control-is-unavailable"))?;
    let mut reply = String::new();
    let _ = stream.take(4096).read_to_string(&mut reply);
    match reply.trim() {
        "ok" | "unknown request" => Ok(()),
        other => Err(format!(
            "{} ({})",
            tr("shell-the-compositor-did-not-allow-this-capture"),
            other
                .trim_start_matches("error: ")
                .chars()
                .take(80)
                .collect::<String>()
        )),
    }
}

/// Whether Orca is installed (`None` when not), and whether it is running
/// for this account: the state [`Compositor::toggle_screen_reader`] flips.
pub fn screen_reader_state() -> Option<bool> {
    let installed = std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute())
        .any(|dir| dir.join("orca").is_file());
    if !installed {
        return None;
    }
    let uid = rustix::process::getuid().as_raw();
    let running = std::fs::read_dir("/proc").ok()?.flatten().any(|entry| {
        use std::os::unix::fs::MetadataExt;
        entry.metadata().is_ok_and(|meta| meta.uid() == uid)
            && std::fs::read_to_string(entry.path().join("comm"))
                .is_ok_and(|comm| comm.trim() == "orca")
    });
    Some(running)
}

fn center_dialog_lua(dialog: &str, app: &str, pid: u32) -> String {
    let quote = |text: &str| serde_json::to_string(text).expect("serializing a string cannot fail");
    let (dialog, app) = (quote(dialog), quote(app));
    // The IPC batch parser splits commands at semicolons.
    format!(
        "local dialog, app \
         for _, w in ipairs(hl.get_windows()) do \
           if w.mapped and w.pid == {pid} and w.class == {dialog} then dialog = w break end \
         end \
         if not dialog then return 'waiting' end \
         for _, w in ipairs(hl.get_windows()) do \
           if w.mapped and w ~= dialog and w.class == {app} and w.workspace and dialog.workspace \
             and w.workspace.id == dialog.workspace.id then app = w break end \
         end \
         if not app then return 'kept' end \
         local x = math.floor(app.at.x + (app.size.x - dialog.size.x) / 2) \
         local y = math.floor(app.at.y + (app.size.y - dialog.size.y) / 2) \
         hl.dispatch(hl.dsp.window.move({{window = dialog, x = x, y = y}})) \
         return 'moved'"
    )
}

#[cfg(test)]
mod center_tests {
    #[test]
    fn the_dialog_script_quotes_both_classes() {
        let lua = super::center_dialog_lua("dev.enzim.KeyringPrompt", "io.github.\"x\\", 42);
        assert!(lua.contains("w.pid == 42 and w.class == \"dev.enzim.KeyringPrompt\""));
        assert!(lua.contains("w.class == \"io.github.\\\"x\\\\\""));
    }
}

// Scene plugins without this call retain their own accent.
fn sidebar_chrome_accent(accent: [u8; 3]) -> String {
    format!(
        "local scene=hl.plugin and hl.plugin.enzui_sidebar_scene if scene and type(scene.chrome_accent)==\"function\" then scene.chrome_accent({}, {}, {}) end",
        accent[0], accent[1], accent[2]
    )
}

#[cfg(test)]
#[test]
fn settings_matches_the_child_before_focus_order() {
    let mut clients: Vec<_> = (0..2)
        .map(|_| {
            std::process::Command::new("/usr/bin/sleep")
                .arg("8")
                .spawn()
                .unwrap()
        })
        .collect();
    let windows: Vec<_> = clients
        .iter()
        .enumerate()
        .map(|(i, c)| {
            serde_json::json!({
                "address":"0x12","stableId":"fa","pid":c.id(),"class":"dev.enzim.Settings",
                "monitor":0,"mapped":true,"focusHistoryID":i
            })
        })
        .collect();
    let pid = clients[1].id();
    let path = std::path::Path::new("/usr/bin/sleep");
    let found = Compositor::verified_settings_window(path, Some(pid), &windows);
    for child in &mut clients {
        let _ = child.kill();
        let _ = child.wait();
    }
    assert_eq!(found.unwrap().pid, pid);
    assert!(Compositor::verified_settings_window(path, Some(pid), &windows).is_none());
}

// Use only static first-map geometry (`move` and `size`), never dynamic `min_size`/`max_size`:
// named window rules append effects rather than replacing them, and dynamic size limits re-run
// `clampWindowSize` on every compositor config update (such as a light/dark theme switch),
// snapping a resized preview back to an earlier width and shifting its position.
fn private_preview_place_rule(bar: &str, room: iced::Rectangle) -> String {
    format!(
        "local m={bar}.monitor local s='{w} {h}' \
         hl.window_rule({{name='desktop-clipboard-preview-place',enabled=false}}) \
         hl.window_rule({{name='desktop-clipboard-preview-bounds',match={{class='^dev[.]enzim[.]ClipboardPreview$'}},monitor=m.name,\
         move=string.format('%d %d',{bar}.at.x-m.x+{x},{bar}.at.y-m.y+{y}),size=s}})",
        x = room.x.round(),
        y = room.y.round(),
        w = room.width.round(),
        h = room.height.round(),
    )
}

fn prepare_private_preview_lua(pid: u32, room: iced::Rectangle) -> String {
    let rule = private_preview_place_rule("b", room);
    format!(
        "for _,b in ipairs(hl.get_windows()) do if b.mapped and b.pid=={pid} and b.class=='dev.enzim.Desktop' then \
         {rule} return 'ok' end end return 'no bar'",
    )
}

fn move_private_preview_lua(pid: u32, room: iced::Rectangle) -> String {
    let rule = private_preview_place_rule("bar", room);
    format!(
        "local bar,preview for _,w in ipairs(hl.get_windows()) do if w.mapped and w.pid=={pid} then \
         if w.class=='dev.enzim.Desktop' then bar=w elseif w.class=='dev.enzim.ClipboardPreview' then preview=w end end end \
         if bar then {rule} if preview then \
         hl.dispatch(hl.dsp.window.resize({{window=preview,x={w},y={h}}})) \
         hl.dispatch(hl.dsp.window.move({{window=preview,x=bar.at.x+{x},y=bar.at.y+{y}}})) \
         hl.dispatch(hl.dsp.window.alter_zorder({{window=preview,mode='top'}})) end end",
        x = room.x.round(),
        y = room.y.round(),
        w = room.width.round(),
        h = room.height.round(),
    )
}

#[cfg(test)]
#[test]
fn private_preview_placement_uses_static_geometry_without_size_limits() {
    let room = iced::Rectangle {
        x: 1329.0,
        y: 3.0,
        width: 123.0,
        height: 26.0,
    };
    let prepare = prepare_private_preview_lua(42, room);
    let moved = move_private_preview_lua(42, room);
    for lua in [&prepare, &moved] {
        assert!(lua.contains("name='desktop-clipboard-preview-bounds'"));
        assert!(lua.contains("local s='123 26'"));
        assert!(lua.contains("size=s"));
        assert!(!lua.contains("min_size"));
        assert!(!lua.contains("max_size"));
    }
    assert!(moved.contains("bar.at.x-m.x+1329,bar.at.y-m.y+3"));
    assert!(moved.contains("hl.dsp.window.resize({window=preview,x=123,y=26})"));
    assert!(moved.contains("hl.dsp.window.move({window=preview,x=bar.at.x+1329,y=bar.at.y+3})"));
}

#[cfg(test)]
#[tokio::test]
async fn settings_matches_activated_owner_only_while_registered() {
    let bus = crate::test_bus::Bus::start();
    let client = bus.client().await;
    assert!(Compositor::settings_owner(&client).await.is_none());
    let owner = bus.client().await;
    let name = crate::settings_agent::APP_ID;
    owner.request_name(name).await.unwrap();
    let pid = std::process::id();
    assert_eq!(
        Compositor::settings_owner(&client).await,
        Some((pid, crate::clipboard::session::start(pid).unwrap()))
    );
    owner.release_name(name).await.unwrap();
    assert!(Compositor::settings_owner(&client).await.is_none());
}

#[cfg(test)]
#[tokio::test]
async fn control_waits_for_a_full_listener_and_sends_the_command_once() {
    use tokio::io::AsyncReadExt;
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("control");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    rustix::net::listen(&listener, 0).unwrap();
    let queued = tokio::net::UnixStream::connect(&socket).await.unwrap();
    let request = request_socket(&socket, &["dispatch", "workspace", "+1"]);
    tokio::pin!(request);
    assert!(
        tokio::time::timeout(Duration::from_millis(15), &mut request)
            .await
            .is_err()
    );
    drop(listener.accept().await.unwrap());
    drop(queued);
    let server = async {
        let (mut client, _) = listener.accept().await.unwrap();
        let mut bytes = vec![0; "/dispatch workspace +1".len()];
        client.read_exact(&mut bytes).await.unwrap();
        assert_eq!(bytes, b"/dispatch workspace +1");
    };
    let (reply, ()) = tokio::time::timeout(Duration::from_secs(1), async {
        tokio::join!(request, server)
    })
    .await
    .unwrap();
    assert_eq!(reply.unwrap(), "");
    assert!(
        tokio::time::timeout(Duration::from_millis(10), listener.accept())
            .await
            .is_err()
    );
    let missing = dir.path().join("missing");
    assert_eq!(
        connect_control(&missing).await.unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
}
