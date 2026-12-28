use super::super::{
    budget::MAX_WORKERS,
    manifest::{Package, Permission},
};
use super::{
    records::{MAX_INSTALLED, Record, Store},
    support::*,
};
use crate::{
    clipboard::preferences::{Change, Preferences},
    settings,
};
use enzimos_shell::i18n::tr;
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fs::{self},
};

impl Store {
    /// Seeds the optional application dock for new stores. Its marker preserves removal and
    /// existing configuration.
    pub fn initialize_defaults(&self) -> Result<bool, String> {
        self.locked(|| {
            let clipboard = self.retire_clipboard_locked()?;
            let dock = self.initialize_applications_locked()?;
            let dock_upgraded = self.upgrade_applications_locked()?;
            let dock_migrated = self.retire_assistant_pins_locked()?;
            Ok(clipboard || dock || dock_upgraded || dock_migrated)
        })
    }
    /// Stores with this marker once had the clipboard history as a bundled plugin. The Shell
    /// keeps the history now, with that plugin's settings, or off where it was removed.
    fn retire_clipboard_locked(&self) -> Result<bool, String> {
        let marker = self.root.join("defaults-v1.json");
        if !marker.try_exists().map_err(error)? {
            return Ok(false);
        }
        let mut registry = self.registry()?;
        let retired = registry
            .entries
            .iter()
            .position(|record| record.id == "clipboard")
            .map(|index| registry.entries.remove(index));
        // Without a record, saved preferences come from an earlier run that did not finish.
        if let Some(settings) = &self.settings
            && (retired.is_some() || !settings.has_clipboard()?)
        {
            let mut preferences = Preferences {
                enabled: false,
                ..Default::default()
            };
            if let Some(record) = &retired {
                let config = &record.config;
                preferences.enabled = record.enabled && config["collect"] != false;
                preferences.show_in_bar = config["show_preview"] != false;
                if let Some(minutes) = config["retention_minutes"]
                    .as_u64()
                    .and_then(|minutes| u16::try_from(minutes).ok())
                {
                    preferences.minutes = minutes;
                }
            }
            settings.update(settings::Change::Clipboard(Change::All(preferences)))?;
        }
        if retired.is_some() {
            registry.serial = registry
                .serial
                .checked_add(1)
                .ok_or_else(|| tr("shell-plugin-state-revision-exhausted"))?;
            self.persist_application_registry(&registry)?;
        }
        fs::remove_file(&marker).map_err(error)?;
        Ok(true)
    }

    pub fn install(
        &self,
        package: &Package,
        expected_previous: Option<[u8; 32]>,
        grants: BTreeSet<Permission>,
        enabled: bool,
    ) -> Result<Record, String> {
        if !grants.is_subset(&package.manifest().permissions) {
            return Err(tr("shell-unrequested-plugin-permission-cannot-be-granted").into());
        }
        self.transaction(|state| {
            let id = &package.manifest().id;
            let index = state.entries.iter().position(|r| r.id == *id);
            let old = index.map(|i| &state.entries[i]);
            if old.map(|r| r.digest) != expected_previous {
                return Err(tr("shell-installed-plugin-changed-review-the-package-again").into());
            }
            if index.is_none() && state.entries.len() >= MAX_INSTALLED {
                return Err(tr("shell-installed-plugin-limit-reached").into());
            }
            if enabled
                && state
                    .entries
                    .iter()
                    .filter(|r| r.enabled && r.id != *id)
                    .count()
                    >= MAX_WORKERS
            {
                return Err(tr("shell-active-plugin-limit-reached").into());
            }
            let mut config = package.manifest().defaults();
            if let Some(old) = old {
                for spec in &package.manifest().settings {
                    if let Some(value) = old.config.get(&spec.key).filter(|v| spec.accepts(v)) {
                        config[&spec.key] = value.clone();
                    }
                }
            }
            let record = Record {
                id: id.clone(),
                digest: package.digest(),
                enabled,
                activation: state.serial,
                config_revision: state.serial,
                grants,
                config,
                fault: None,
            };
            if let Some(i) = index {
                state.entries[i] = record.clone();
            } else {
                state.entries.push(record.clone());
            }
            if let Some(settings) = &self.settings {
                let catalog = self.catalog(state, Some(package));
                let current = settings.load()?.layout;
                catalog.reconcile(&current, false)?;
                catalog.reconcile(&current, true)?;
            }
            let path = self.package_path(id, package.digest());
            private_directory(
                path.parent()
                    .ok_or_else(|| tr("shell-package-destination-has-no-parent"))?,
            )?;
            self.persist(&path, package.bytes())?;
            Ok(record)
        })
    }
    pub fn enabled(&self, id: &str, hash: [u8; 32], enabled: bool) -> Result<Record, String> {
        self.set_enabled(id, hash, enabled, false)
    }

    /// Changes dock activation, clearing a saved hidden state when switched on.
    pub fn enable_dock(&self, hash: [u8; 32], enabled: bool) -> Result<Record, String> {
        self.set_enabled(super::super::applications::DOCK_PLUGIN, hash, enabled, true)
    }

    fn set_enabled(
        &self,
        id: &str,
        hash: [u8; 32],
        enabled: bool,
        show_dock: bool,
    ) -> Result<Record, String> {
        self.transaction(|state| {
            if enabled
                && state
                    .entries
                    .iter()
                    .filter(|r| r.id != id && r.enabled)
                    .count()
                    >= MAX_WORKERS
            {
                return Err(tr("shell-active-plugin-limit-reached").into());
            }
            let serial = state.serial;
            let record = state
                .entries
                .iter_mut()
                .find(|r| r.id == id && r.digest == hash)
                .ok_or_else(|| tr("shell-plugin-changed-reload-settings"))?;
            if enabled {
                let package = self.package(record)?;
                if show_dock && record.config["visible"] == false {
                    record.config["visible"] = true.into();
                    package.manifest().validate_config(&record.config)?;
                    record.config_revision = serial;
                }
            }
            record.enabled = enabled;
            record.activation = serial;
            record.fault = None;
            Ok(record.clone())
        })
    }
    pub fn configure(
        &self,
        id: &str,
        hash: [u8; 32],
        key: &str,
        value: Value,
    ) -> Result<Record, String> {
        self.transaction(|state| {
            let serial = state.serial;
            let record = state
                .entries
                .iter_mut()
                .find(|r| r.id == id && r.digest == hash)
                .ok_or_else(|| tr("shell-plugin-changed-reload-settings"))?;
            let package = self.package(record)?;
            let spec = package
                .manifest()
                .settings
                .iter()
                .find(|s| s.key == key)
                .ok_or_else(|| tr("shell-unknown-plugin-setting"))?;
            if !spec.accepts(&value) {
                return Err(tr("shell-plugin-setting-is-outside-its-schema").into());
            }
            record.config[key] = value;
            if id == super::super::applications::DOCK_PLUGIN {
                if key == "margin" && record.config["style"] == "desktop" && record.is_bundled_dock() {
                    record.config["style"] = "island".into();
                }
                let follow = match key {
                    "icon_size" => Some(crate::dock::FOLLOW_DESKTOP_ICON_SIZE),
                    "highlight_radius" => Some(crate::dock::FOLLOW_DOCK_HIGHLIGHT),
                    _ => None,
                };
                if let Some(follow) = follow
                    && record.config.get(follow).is_some()
                {
                    record.config[follow] = false.into();
                }
            }
            record.config_revision = serial;
            Ok(record.clone())
        })
    }
    pub fn quarantine(
        &self,
        id: &str,
        hash: [u8; 32],
        activation: u64,
        fault: &str,
    ) -> Result<bool, String> {
        if !matches!(
            fault,
            "unavailable" | "exited" | "unresponsive" | "invalid-data" | "resource-limit"
        ) {
            return Err(tr("shell-invalid-plugin-fault-classification").into());
        }
        self.transaction(|state| {
            let serial = state.serial;
            if let Some(record) = state
                .entries
                .iter_mut()
                .find(|r| r.id == id && r.digest == hash && r.activation == activation && r.enabled)
            {
                record.enabled = false;
                record.activation = serial;
                record.fault = Some(fault.to_owned());
                Ok(true)
            } else {
                Ok(false)
            }
        })
    }
    pub fn remove(&self, id: &str, hash: [u8; 32], activation: u64) -> Result<(), String> {
        self.transaction(|state| {
            let index = state
                .entries
                .iter()
                .position(|r| r.id == id && r.digest == hash && r.activation == activation)
                .ok_or_else(|| tr("shell-plugin-changed-reload-settings"))?;
            state.entries.remove(index);
            Ok(())
        })
    }
}
