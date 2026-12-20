//! Shared terminal preference for Settings and the Assistant composer.
use super::{Edit, apply, config_path, load, save, tr};
use enzui_core::file_tree_watch::{DirectoryWatchService, linux::LinuxInotifyBackend};
use rustix::fs::{Access, AtFlags, CWD, accessat};
use serde_json::Value;
use std::{os::unix::fs::MetadataExt, path::Path, sync::Arc, time::Duration};

#[derive(Debug, Clone, Copy)]
pub enum Action {
    Switch(bool),
    Arm(u64),
    Confirm(u64),
    Cancel,
}

#[derive(Default)]
pub struct Control {
    watch: Option<Arc<Watch>>,
    revision: u64,
    ready: bool,
    prompt: u64,
    armed: bool,
    on: bool,
    blocked: Option<String>,
    confirming: bool,
}

pub(super) fn writable(path: &Path) -> bool {
    let owned = |p: &Path| {
        p.symlink_metadata().is_ok_and(|m| {
            m.uid() == rustix::process::getuid().as_raw()
                && m.mode() & 0o200 != 0
                && !m.is_symlink()
                && accessat(CWD, p, Access::WRITE_OK, AtFlags::empty()).is_ok()
        })
    };
    owned(path) && path.parent().is_some_and(owned)
}

// A stale result or the last subscription can disappear on the UI thread.
// The inotify reader may need to join, even when its result was never shown.
#[derive(Debug)]
struct Watch {
    service: Option<DirectoryWatchService>,
    runtime: tokio::runtime::Handle,
}

impl Watch {
    fn open(path: &Path) -> Option<Arc<Self>> {
        let service = DirectoryWatchService::new(LinuxInotifyBackend::new().ok()?);
        service.watch(path.parent()?).ok()?;
        Some(Arc::new(Self {
            service: Some(service),
            runtime: tokio::runtime::Handle::current(),
        }))
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let service = self.service.take();
        self.runtime.spawn_blocking(move || drop(service));
    }
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    revision: u64,
    watch: Option<Arc<Watch>>,
    config: Result<Option<Value>, String>,
    writable: bool,
}

impl Snapshot {
    fn read(revision: u64, watch: Option<Arc<Watch>>) -> Self {
        let path = config_path();
        // Install before reading so a replacement during the read isn't lost.
        let watch = watch.or_else(|| path.as_deref().and_then(Watch::open));
        let config = load();
        let writable = path.as_deref().is_some_and(writable);
        let watch = if matches!(config, Ok(Some(_))) {
            watch
        } else {
            None
        };
        Self {
            revision,
            watch,
            config,
            writable,
        }
    }
}

impl Control {
    #[must_use]
    pub fn enabled(&self) -> bool {
        self.on
    }
    #[must_use]
    pub fn blocked(&self) -> Option<&str> {
        if !self.ready {
            return Some(tr("shell-reading"));
        }
        self.blocked.as_deref()
    }
    #[must_use]
    pub fn confirming(&self) -> bool {
        self.confirming
    }

    pub fn dismiss(&mut self) {
        self.confirming = false;
        self.watch = None;
        self.ready = false;
        self.on = false;
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn refresh(&mut self) -> impl Future<Output = Snapshot> + use<> {
        self.refresh_with(Snapshot::read)
    }

    fn refresh_with<F>(&mut self, read: F) -> impl Future<Output = Snapshot> + use<F>
    where
        F: FnOnce(u64, Option<Arc<Watch>>) -> Snapshot + Send + 'static,
    {
        self.revision = self.revision.wrapping_add(1);
        let revision = self.revision;
        let watch = self.watch.as_ref().map(Arc::clone);
        async move {
            tokio::task::spawn_blocking(move || read(revision, watch))
                .await
                .unwrap_or_else(|_| Snapshot {
                    revision,
                    watch: None,
                    config: Err(tr("shell-the-assistant-configuration-cannot-be-read").into()),
                    writable: false,
                })
        }
    }

    /// Ignore older reads, including results from a dismissed menu.
    pub fn accept(&mut self, snapshot: Snapshot) -> Option<Result<Option<Value>, String>> {
        if snapshot.revision != self.revision {
            return None;
        }
        self.watch = snapshot.watch;
        self.ready = true;
        self.update(&snapshot.config, snapshot.writable);
        Some(snapshot.config)
    }

    fn update(&mut self, config: &Result<Option<Value>, String>, writable: bool) {
        let on = matches!(config, Ok(Some(c)) if c["enzui"]["terminal_commands"] == true);
        self.blocked = match config {
            Err(reason) => Some(reason.clone()),
            Ok(None) => Some(tr("shell-agent-terminal-setup").into()),
            Ok(Some(_)) if !writable => Some(tr("shell-agent-terminal-locked").into()),
            Ok(Some(c)) if !c["enzui"].is_null() && !c["enzui"].is_object() => {
                Some(tr("shell-invalid-configuration").into())
            }
            _ => None,
        };
        if self.blocked.is_some() || self.on != on {
            self.confirming = false;
        }
        self.on = on;
    }

    pub fn changes(&self) -> iced::Subscription<()> {
        if !self.ready {
            return iced::Subscription::none();
        }
        self.watch
            .as_ref()
            .and_then(|watch| watch.service.as_ref())
            .map_or_else(
                || iced::time::every(Duration::from_secs(2)).map(|_| ()),
                |watch| watch.subscription().map(|_| ()),
            )
    }

    #[must_use]
    pub fn armed(&self) -> bool {
        self.confirming && self.armed
    }

    #[must_use]
    pub fn confirm_action(&self) -> Action {
        Action::Confirm(self.prompt)
    }

    // Do not let the second press of a double-click activate a newly mapped
    // button. The disabled widget ignores presses until this prompt is armed.
    pub fn arm_after_delay(&self) -> impl Future<Output = Action> + use<> {
        let prompt = self.prompt;
        async move {
            tokio::time::sleep(Duration::from_millis(650)).await;
            Action::Arm(prompt)
        }
    }

    pub fn request(&mut self, action: Action) -> Option<bool> {
        if self.blocked().is_some() {
            return None;
        }
        match action {
            Action::Switch(true) if !self.on && !self.confirming => {
                self.prompt = self.prompt.wrapping_add(1);
                self.confirming = true;
                self.armed = false;
            }
            Action::Arm(id) if self.confirming && id == self.prompt => self.armed = true,
            Action::Cancel => self.confirming = false,
            Action::Switch(false) if self.on => return Some(false),
            Action::Confirm(id) if self.armed() && id == self.prompt && !self.on => {
                self.confirming = false;
                return Some(true);
            }
            _ => {}
        }
        None
    }
}

/// Read the latest configuration in the worker, preserving unrelated edits.
pub async fn set(on: bool) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let old = load()?.ok_or_else(|| tr("shell-agent-terminal-setup"))?;
        let mut next = old.clone();
        apply(&mut next, &Edit::TerminalCommands(on))?;
        save(&next, Some(&old))
    })
    .await
    .unwrap_or_else(|_| Err(tr("shell-the-configuration-cannot-be-written").into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_harness::{config_path, starter, summary};
    use std::os::unix::fs::PermissionsExt;

    async fn refresh(control: &mut Control) -> Result<Option<Value>, String> {
        let snapshot = control.refresh().await;
        control.accept(snapshot).unwrap()
    }

    #[tokio::test]
    async fn double_click_and_stale_prompts_cannot_enable_commands() {
        let mut control = Control::default();
        assert!(control.blocked().is_some());
        control.request(Action::Switch(true));
        assert!(!control.confirming());
        control.ready = true;
        control.request(Action::Switch(true));
        let old = control.confirm_action();
        let timer = control.arm_after_delay();
        assert_eq!(control.request(old), None);
        assert!(control.confirming() && !control.armed());
        control.request(Action::Cancel);
        control.request(Action::Switch(true));
        control.request(timer.await);
        assert!(!control.armed());
        let confirm = control.confirm_action();
        assert_eq!(control.request(confirm), None);
        let arm = control.arm_after_delay().await;
        control.request(arm);
        assert_eq!(control.request(old), None);
        assert_eq!(control.request(confirm), Some(true));
        assert_eq!(control.request(confirm), None);
    }

    #[tokio::test]
    async fn stale_reads_cannot_reopen_or_overwrite_a_newer_control() {
        let mut control = Control::default();
        let ui = std::thread::current().id();
        let read = move |revision, watch| {
            assert_ne!(std::thread::current().id(), ui);
            Snapshot {
                revision,
                watch,
                config: Ok(Some(starter())),
                writable: true,
            }
        };
        let first = control.refresh_with(read);
        let second = control.refresh_with(read);
        control.accept(second.await).unwrap().unwrap();
        assert!(control.blocked().is_none());
        let mut old = first.await;
        old.config = Err("stale".into());
        assert!(control.accept(old).is_none());
        assert!(control.blocked().is_none());
        let pending = control.refresh_with(read);
        control.dismiss();
        assert!(control.accept(pending.await).is_none());
        assert!(control.blocked().is_some() && control.watch.is_none());
    }

    #[tokio::test]
    async fn terminal_confirmation_and_live_sync() {
        if std::env::var_os("ENZIM_TERMINAL_SYNC_TEST").is_none() {
            let home = tempfile::tempdir().unwrap();
            assert!(
                std::process::Command::new(std::env::current_exe().unwrap())
                    .env("ENZIM_TERMINAL_SYNC_TEST", "1")
                    .env("HOME", home.path())
                    .env("XDG_CONFIG_HOME", home.path().join(".config"))
                    .arg("terminal_confirmation_and_live_sync")
                    .status()
                    .unwrap()
                    .success()
            );
            return;
        }
        let home = std::env::var_os("HOME").unwrap();
        assert_eq!(
            config_path().unwrap(),
            Path::new(&home).join(".config/enzimos/agent-harness.json")
        );
        assert!(!config_path().unwrap().exists());
        let mut settings = Control::default();
        let mut panel = Control::default();
        refresh(&mut settings).await.unwrap();
        assert!(settings.blocked().is_some());
        let mut config = starter();
        config["future"] = serde_json::json!({"kept":true});
        save(&config, None).unwrap();
        refresh(&mut settings).await.unwrap();
        refresh(&mut panel).await.unwrap();
        assert!(!panel.enabled());
        assert_eq!(panel.request(panel.confirm_action()), None);
        assert_eq!(panel.request(Action::Switch(true)), None);
        assert!(panel.confirming());
        panel.request(Action::Cancel);
        assert_eq!(panel.request(panel.confirm_action()), None);
        panel.request(Action::Switch(true));
        panel.dismiss();
        assert_eq!(panel.request(panel.confirm_action()), None);
        assert_eq!(load().unwrap(), Some(config.clone()));
        refresh(&mut panel).await.unwrap();
        settings.request(Action::Switch(true));
        let arm = settings.arm_after_delay().await;
        settings.request(arm);
        set(settings.request(settings.confirm_action()).unwrap())
            .await
            .unwrap();
        wait_for_change(&panel).await;
        let old = refresh(&mut panel).await.unwrap().unwrap();
        assert!(panel.enabled() && summary(&old).terminal_commands);
        assert_eq!(old["future"], config["future"]);
        refresh(&mut settings).await.unwrap();
        let _ = settings
            .watch
            .as_ref()
            .unwrap()
            .service
            .as_ref()
            .unwrap()
            .take_deliveries();
        set(panel.request(Action::Switch(false)).unwrap())
            .await
            .unwrap();
        wait_for_change(&settings).await;
        let mut stale = old.clone();
        stale["default_provider"] = serde_json::json!("another");
        assert!(save(&stale, Some(&old)).is_err());
        refresh(&mut settings).await.unwrap();
        assert!(!settings.enabled());
        settings.request(Action::Switch(true));
        let path = config_path().unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o400)).unwrap();
        refresh(&mut settings).await.unwrap();
        assert!(settings.blocked().is_some());
        assert_eq!(settings.request(settings.confirm_action()), None);
        assert!(set(true).await.is_err());
        assert!(!summary(&load().unwrap().unwrap()).terminal_commands);
    }

    async fn wait_for_change(control: &Control) {
        let watch = control.watch.as_ref().unwrap().service.as_ref().unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !watch.has_pending() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("configuration replacement was not observed");
    }
}
