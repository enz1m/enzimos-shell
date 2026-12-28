use super::super::{
    applications,
    manifest::{Manifest, Permission},
};
use super::{
    records::{MAX_INSTALLED, Record, Registry, Store},
    support::*,
};
use enzimos_shell::i18n::tr;
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs};

impl Record {
    pub(in crate::plugins) fn is_bundled_dock(&self) -> bool {
        static DIGEST: std::sync::OnceLock<Option<[u8; 32]>> = std::sync::OnceLock::new();
        self.id == applications::DOCK_PLUGIN
            && *DIGEST.get_or_init(|| applications::package().ok().map(|package| package.digest()))
                == Some(self.digest)
    }

    pub(crate) fn dock_can_enable_from_search(&self) -> bool {
        self.is_bundled_dock()
            && !(self.enabled && self.config["visible"] != false)
            && self.grants.contains(&Permission::Applications)
            && self.grants.contains(&Permission::Bar)
    }
}

impl Store {
    /// Returns the installed Dock when it matches the bundled package.
    pub fn bundled_dock(&self) -> Result<Option<Record>, String> {
        Ok(self
            .registry()?
            .entries
            .into_iter()
            .find(Record::is_bundled_dock))
    }

    pub fn enable_dock_and_pin(&self, offer: &Record, id: String) -> Result<Record, String> {
        self.transaction(|state| {
            let active = state.entries.iter().filter(|record| record.enabled).count();
            let record = state
                .entries
                .iter_mut()
                .find(|record| {
                    record.dock_can_enable_from_search()
                        && record.digest == offer.digest
                        && record.activation == offer.activation
                })
                .ok_or_else(|| tr("shell-plugin-changed-reload-settings"))?;
            if !record.enabled && active >= super::super::budget::MAX_WORKERS {
                return Err(tr("shell-active-plugin-limit-reached").into());
            }
            let package = self.package(record)?;
            record.config = applications::edit(
                package.manifest(),
                &record.config,
                &crate::dock::Change::EnableAndPin(id),
            )?;
            record.config_revision = state.serial;
            if !record.enabled {
                record.enabled = true;
                record.activation = state.serial;
            }
            record.fault = None;
            Ok(record.clone())
        })
    }

    pub(super) fn initialize_applications_locked(&self) -> Result<bool, String> {
        let marker = self.root.join("defaults-app-dock-v1.json");
        match fs::symlink_metadata(&marker) {
            Ok(_) => {
                let value: Value =
                    serde_json::from_slice(&bytes(open_regular(&marker, true)?, 128)?)
                        .map_err(|_| tr("shell-invalid-app-dock-default-marker"))?;
                if value != json!({"version":1}) {
                    return Err(tr("shell-invalid-app-dock-default-marker").into());
                }
                return Ok(false);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(failure) => return Err(error(failure)),
        }
        let mut registry = self.registry()?;
        let exists = registry
            .entries
            .iter()
            .any(|record| record.id == applications::DOCK_PLUGIN);
        if !exists {
            if registry.entries.len() >= MAX_INSTALLED {
                return Ok(false);
            }
            let package = applications::package()?;
            let mut config = package.manifest().defaults();
            let mut enabled = false;
            if let Some(legacy) = self
                .settings
                .as_ref()
                .and_then(|settings| settings.legacy_dock().ok().flatten())
                && let Ok(preferences) = crate::dock::Preferences::from_json(Some(&legacy))
            {
                for spec in &package.manifest().settings {
                    if let Some(value) = legacy.get(&spec.key).filter(|v| spec.accepts(v)) {
                        config[&spec.key] = value.clone();
                    }
                }
                if legacy.get("icon_size").is_some() {
                    config[crate::dock::FOLLOW_DESKTOP_ICON_SIZE] = false.into();
                }
                if legacy.get("highlight_radius").is_some() {
                    config[crate::dock::FOLLOW_DOCK_HIGHLIGHT] = false.into();
                }
                if preferences.enabled && legacy.get("pins").is_none() {
                    config["pins"] = json!([]);
                }
                enabled = preferences.enabled
                    && registry.entries.iter().filter(|r| r.enabled).count()
                        < super::super::budget::MAX_WORKERS;
            }
            package.manifest().validate_config(&config)?;
            registry.serial = registry
                .serial
                .checked_add(1)
                .ok_or_else(|| tr("shell-plugin-state-revision-exhausted"))?;
            let record = Record {
                id: applications::DOCK_PLUGIN.into(),
                digest: package.digest(),
                enabled,
                activation: registry.serial,
                config_revision: registry.serial,
                grants: BTreeSet::from([Permission::Bar, Permission::Applications]),
                config,
                fault: None,
            };
            registry.entries.push(record);
            let encoded = encode(&registry);
            parse(&encoded)?;
            let data = serde_json::to_vec(&encoded).map_err(error)?;
            if data.len() > super::records::MAX_STATE_BYTES {
                return Ok(false);
            }
            let path = self.package_path(applications::DOCK_PLUGIN, package.digest());
            private_directory(
                path.parent()
                    .ok_or_else(|| tr("shell-package-destination-has-no-parent"))?,
            )?;
            self.persist(&path, package.bytes())?;
            self.persist(&self.root.join("state.json"), &data)?;
        }
        self.persist(&marker, br#"{"version":1}"#)?;
        Ok(!exists)
    }
    pub(super) fn upgrade_applications_locked(&self) -> Result<bool, String> {
        const BUNDLED_V1: &str = "2e25a35e0f3048e5a6c8f10ee841f6b66b197f07df6b93d0d704b86346bae4d7";

        const BUNDLED_V1_1: &str =
            "eea15915617416f8a4f72e7895fe1cdffcf2d7b718cf93412a6630b912b96a09";
        const BUNDLED_V1_2: &str =
            "8175fc78dea540023ed37f4551f71833e4f772fdd0c6da15b969d767e0613b8e";
        const BUNDLED_V1_3: &str =
            "b4c04699d769a00df69301f6bb3d682e03dabdcb65f73c9df5746b9fb99e0f4f";
        const BUNDLED_V1_4: &str =
            "4a8943ee94b01a8f55e8d264f4cf900e756c860ba24d4ee26da777b55456d359";

        const BUNDLED_V1_5: &str =
            "2333dbe811f218699249db6376bef1304eb3355cfb88bdff8145dbbbd1f58a03";

        let mut registry = self.registry()?;
        let Some(record) = registry.entries.iter_mut().find(|record| {
            record.id == applications::DOCK_PLUGIN
                && matches!(
                    fingerprint(record.digest).as_str(),
                    BUNDLED_V1 | BUNDLED_V1_1 | BUNDLED_V1_2 | BUNDLED_V1_3 | BUNDLED_V1_4 | BUNDLED_V1_5
                )
        }) else {
            return Ok(false);
        };
        let package = applications::package()?;
        let mut config = package.manifest().defaults();
        let previous = fingerprint(record.digest);
        let unused = previous != BUNDLED_V1_5
            && !record.enabled
            && record.fault.is_none()
            && record.activation == record.config_revision
            && record.config["pins"] == json!([]);
        for spec in &package.manifest().settings {
            if unused && spec.key == "pins" {
                continue;
            }
            if let Some(previous) = record.config.get(&spec.key).filter(|v| spec.accepts(v)) {
                config[&spec.key] = previous.clone();
            }
        }

        // Version 1.4 already stores both follow settings as the person left them.
        let current = matches!(previous.as_str(), BUNDLED_V1_4 | BUNDLED_V1_5);
        if !current && previous != BUNDLED_V1_3 {
            config[crate::dock::FOLLOW_DESKTOP_ICON_SIZE] = false.into();
        }
        let legacy = previous == BUNDLED_V1;
        if legacy
            && config["style"] == "island"
            && config["spacing"] == 4
            && config["radius"] == 12
            && config["margin"] == 8
        {
            config["style"] = "desktop".into();
        }
        if legacy {
            config["hover_previews"] = true.into();
        }
        if previous != BUNDLED_V1_5 && config["style"] == "desktop" && config["radius"] == 12 {
            config["radius"] = crate::dock::Preferences::default().radius.into();
        }
        if !current {
            config[crate::dock::FOLLOW_DOCK_HIGHLIGHT] = (config["highlight_radius"]
                == crate::dock::Preferences::default().highlight_radius)
                .into();
        }
        package.manifest().validate_config(&config)?;
        registry.serial = registry
            .serial
            .checked_add(1)
            .ok_or_else(|| tr("shell-plugin-state-revision-exhausted"))?;
        record.digest = package.digest();
        record.activation = registry.serial;
        record.config_revision = registry.serial;
        record.config = config;
        record.fault = None;
        let path = self.package_path(applications::DOCK_PLUGIN, package.digest());
        private_directory(
            path.parent()
                .ok_or_else(|| tr("shell-package-destination-has-no-parent"))?,
        )?;
        self.persist(&path, package.bytes())?;
        self.persist_application_registry(&registry)?;
        Ok(true)
    }

    pub(super) fn retire_assistant_pins_locked(&self) -> Result<bool, String> {
        let mut registry = self.registry()?;
        let Some(record) = registry.entries.iter_mut().find(|r| r.is_bundled_dock()) else {
            return Ok(false);
        };
        let Some(pins) = record.config["pins"].as_array_mut() else {
            return Ok(false);
        };
        let before = pins.len();
        pins.retain(|pin| !pin.as_str().is_some_and(crate::dock::retired_assistant_pin));
        if pins.len() == before {
            return Ok(false);
        }
        registry.serial = registry
            .serial
            .checked_add(1)
            .ok_or_else(|| tr("shell-plugin-state-revision-exhausted"))?;
        record.config_revision = registry.serial;
        self.persist_application_registry(&registry)?;
        Ok(true)
    }

    pub(super) fn persist_application_registry(&self, registry: &Registry) -> Result<(), String> {
        let encoded = encode(registry);
        parse(&encoded)?;
        let data = serde_json::to_vec(&encoded).map_err(error)?;
        if data.len() > super::records::MAX_STATE_BYTES {
            return Err(tr("shell-plugin-state-exceeds-its-size-limit").into());
        }
        self.persist(&self.root.join("state.json"), &data)
    }

    // Broker edits bind to the active installation, so a revoked or replaced
    // worker cannot write late configuration over the next activation.
    pub fn configure_active(
        &self,
        id: &str,
        digest: [u8; 32],
        activation: u64,
        permission: Permission,
        edit: impl FnOnce(&Manifest, &Value) -> Result<Value, String>,
    ) -> Result<Record, String> {
        self.transaction(|registry| {
            let serial = registry.serial;
            let record = registry
                .entries
                .iter_mut()
                .find(|record| {
                    record.id == id
                        && record.digest == digest
                        && record.activation == activation
                        && record.enabled
                        && record.grants.contains(&permission)
                })
                .ok_or_else(|| tr("shell-plugin-authority-changed"))?;
            let package = self.package(record)?;
            let config = edit(package.manifest(), &record.config)?;
            package.manifest().validate_config(&config)?;
            record.config = config;
            record.config_revision = serial;
            Ok(record.clone())
        })
    }
}
