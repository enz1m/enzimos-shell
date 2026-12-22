//! Only catalogue metadata crosses the session boundary. Never persist gateway
//! replies, account status objects, download offers or error messages.
use super::{Catalogue, ChatModel, Contents, Provider};
use enzimos_shell::agent_harness;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

const LIMIT: u64 = 4 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Snapshot {
    gateway: String,
    plan: Option<String>,
    default: Option<super::Choice>,
    providers: Vec<Rows>,
    #[serde(default)]
    pub(in super::super) effort_by_model: Vec<(super::Choice, String)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Rows {
    id: String,
    kind: String,
    models: Vec<ChatModel>,
    fallback: Option<String>,
}

fn path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join(".local/state"))
        })?;
    Some(base.join("enzui/assistant/model-catalogue-v1.json"))
}

fn private(meta: &fs::Metadata, mode: u32) -> bool {
    meta.uid() == rustix::process::geteuid().as_raw() && meta.mode() & 0o777 == mode
}

fn read(file: &Path) -> Option<Snapshot> {
    let dir = fs::symlink_metadata(file.parent()?).ok()?;
    if !dir.is_dir() || !private(&dir, 0o700) {
        return None;
    }
    let input = OpenOptions::new()
        .read(true)
        .custom_flags((rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32)
        .open(file)
        .ok()?;
    let meta = input.metadata().ok()?;
    if !meta.is_file() || !private(&meta, 0o600) || meta.len() > LIMIT {
        return None;
    }
    serde_json::from_reader(input.take(LIMIT)).ok()
}

fn write(file: &Path, snapshot: &Snapshot) -> io::Result<()> {
    let dir = file.parent().ok_or(io::ErrorKind::InvalidInput)?;
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let meta = fs::symlink_metadata(dir)?;
    if !meta.is_dir() || !private(&meta, 0o700) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let data = serde_json::to_vec(snapshot)?;
    if data.len() as u64 > LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    tmp.write_all(&data)?;
    tmp.persist(file)?;
    Ok(())
}

pub(super) fn load() -> Option<(Snapshot, super::Index)> {
    let mut saved = read(&path()?)?;
    let setup = agent_harness::summary(
        &agent_harness::load()
            .ok()?
            .unwrap_or_else(agent_harness::starter),
    );
    if setup.gateway != saved.gateway {
        return None;
    }
    saved.providers.retain(|v| setup.providers.contains(&v.id));
    let index = super::Index {
        gateway: setup.gateway,
        default: super::Choice {
            provider: setup.provider,
            model: setup.model,
        },
        providers: saved
            .providers
            .iter()
            .map(|v| (v.id.clone(), v.kind.clone()))
            .collect(),
        offline: None,
    };
    Some((saved, index))
}

impl Catalogue {
    pub(super) fn restore(&mut self, saved: Snapshot, index: super::Index) {
        self.gateway = index.gateway;
        self.configured = Some(index.default);
        self.plan = saved.plan;
        self.effort_by_model = saved.effort_by_model.into_iter().collect();
        self.providers = saved
            .providers
            .into_iter()
            .map(|r| Provider {
                id: r.id,
                kind: r.kind,
                data: Contents {
                    models: r.models,
                    fallback: r.fallback,
                    ..Default::default()
                },
                ..Default::default()
            })
            .collect();
    }
    fn snapshot(&self) -> Snapshot {
        let mut effort_by_model: Vec<_> = self
            .effort_by_model
            .iter()
            .map(|(choice, level)| (choice.clone(), level.clone()))
            .collect();
        effort_by_model.sort_by(|a, b| (&a.0.provider, &a.0.model).cmp(&(&b.0.provider, &b.0.model)));
        Snapshot {
            gateway: self.gateway.clone(),
            plan: self.plan.clone(),
            default: self.configured.clone(),
            providers: self
                .providers
                .iter()
                .filter(|v| v.confirmed || !v.data.models.is_empty())
                .map(|v| Rows {
                    id: v.id.clone(),
                    kind: v.kind.clone(),
                    models: v.data.models.clone(),
                    fallback: v.data.fallback.clone(),
                })
                .collect(),
            effort_by_model,
        }
    }

    pub(in super::super) fn persist(&self) -> iced::Task<crate::Message> {
        // Writes finish in publication order even if the worker pool reorders jobs.
        static VERSION: AtomicU64 = AtomicU64::new(0);
        static LOCK: Mutex<()> = Mutex::new(());
        let next = VERSION.fetch_add(1, Ordering::Relaxed) + 1;
        let saved = self.snapshot();
        iced::Task::future(async move {
            let _ = tokio::task::spawn_blocking(move || {
                let _guard = LOCK
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if VERSION.load(Ordering::Relaxed) == next
                    && let Some(file) = path()
                {
                    let _ = write(&file, &saved);
                }
            })
            .await;
        })
        .discard()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_snapshot_round_trip_omits_errors_and_refuses_public_files() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("private/models.json");
        let mut catalogue = Catalogue::default();
        catalogue.providers.push(Provider {
            id: "local".into(),
            kind: "local".into(),
            confirmed: true,
            error: Some("sensitive error".into()),
            data: Contents {
                models: vec![ChatModel {
                    id: "org/name".into(),
                    name: Some("Test model".into()),
                    description: Some("For tests".into()),
                    default: true,
                    levels: vec!["low".into()],
                    default_level: Some("low".into()),
                }],
                fallback: Some("org/name".into()),
                ..Default::default()
            },
            ..Default::default()
        });
        catalogue.effort_by_model.insert(
            super::super::Choice {
                provider: "local".into(),
                model: "org/name".into(),
            },
            "low".into(),
        );
        write(&file, &catalogue.snapshot()).unwrap();
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o600);
        assert!(!fs::read_to_string(&file).unwrap().contains("sensitive"));
        let saved = read(&file).unwrap();
        assert_eq!(saved.effort_by_model.len(), 1);
        assert_eq!(saved.effort_by_model[0].1, "low");
        assert_eq!(
            saved.providers[0].models,
            catalogue.providers[0].data.models
        );
        let mut restored = Catalogue::default();
        restored.restore(
            saved,
            super::super::Index {
                gateway: "socket".into(),
                default: super::super::Choice {
                    provider: "local".into(),
                    model: String::new(),
                },
                providers: vec![("local".into(), "local".into())],
                offline: None,
            },
        );
        assert_eq!(restored.default_choice().model, "org/name");
        assert!(!restored.provider("local").unwrap().confirmed);
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read(&file).is_none());
        fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink("/dev/null", &file).unwrap();
        assert!(read(&file).is_none());
    }
}
