//! Local screenshot and screen recording completion notices.

use super::payload::{Action, Draft, Image, Urgency};
use crate::{capture::Saved, recording::Ending, search::catalogue::FileIdentity};
use enzui_shell::i18n::tr;
use std::{
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

/// A completion notice sent by the shell after a screen capture.
#[derive(Clone)]
pub struct CaptureNotice {
    summary: &'static str,
    body: String,
    icon: &'static str,
    transient: bool,
    image: Option<Image>,
    file: Option<SavedFile>,
    // A screenshot already on the clipboard needs no Copy action.
    copied: bool,
}

impl std::fmt::Debug for CaptureNotice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CaptureNotification")
    }
}

impl CaptureNotice {
    /// Builds a notice with a bounded preview of the screenshot when requested.
    pub fn screenshot(saved: Saved, picture: &raster::DynamicImage, preview: bool) -> Self {
        let image = if preview {
            let pixels = picture.thumbnail(256, 256).into_rgba8();
            Image::from_rgba(pixels.width(), pixels.height(), pixels.into_raw())
                .ok()
                .map(|image| image.with_preview(true))
        } else {
            None
        };
        let retained = saved.path.is_some();
        let copied = saved.copied;
        let file = saved.path.zip(saved.identity).map(|(path, identity)| {
            SavedFile::new(path, identity, tr("shell-screenshot-could-not-be-opened"))
        });
        Self {
            summary: tr(if retained {
                "shell-screenshot-saved"
            } else {
                "shell-screenshot-copied"
            }),
            body: match (retained, saved.copied) {
                (true, true) => tr("shell-screenshot-also-on-your-clipboard"),
                (false, true) => tr("shell-screenshot-paste-it-with-ctrl-v"),
                _ => "",
            }
            .into(),
            icon: "camera",
            transient: !retained,
            image,
            file,
            copied,
        }
    }

    /// Builds a notice for a finished recording. Failed recordings keep the error detail.
    pub fn recording(ending: Ending) -> Self {
        let (summary, body, file) = match ending {
            Ending::Saved(file) => ("shell-recording-saved", String::new(), Some(file)),
            Ending::Incomplete(file) => (
                "shell-recording-may-be-incomplete",
                String::new(),
                Some(file),
            ),
            Ending::Failed(error) => ("shell-recording-failed", error, None),
        };
        Self {
            summary: tr(summary),
            body,
            icon: "video",
            transient: file.is_none(),
            image: None,
            file,
            copied: false,
        }
    }

    /// Text to use when the notification service is not ready.
    pub fn fallback(&self) -> &str {
        if self.body.is_empty() || self.file.is_some() {
            self.summary
        } else {
            &self.body
        }
    }

    pub(super) fn icon(&self) -> &'static str {
        self.icon
    }

    /// The notice that replaces `original` once its file is in the Trash.
    /// Undo brings `original` back.
    pub(super) fn trashed(mut file: SavedFile, original: &Draft, replaces: u32) -> Draft {
        if let Some(trash) = &mut file.trash {
            trash.original = Some(Box::new(original.clone()));
        }
        let mut draft = Self {
            summary: tr("shell-capture-moved-to-trash"),
            body: file
                .path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            icon: "trash-2",
            transient: false,
            image: None,
            file: Some(file),
            copied: false,
        }
        .into_draft();
        draft.replaces = replaces;
        draft
    }

    pub(super) fn into_draft(self) -> Draft {
        let actions: &[(&str, &str)] = match &self.file {
            None => &[],
            Some(file) if file.trash.is_some() => &[(UNDO, "shell-undo")],
            Some(_) => &[
                ("default", "shell-open"),
                (SHOW, "shell-show-in-files"),
                (COPY, "shell-copy"),
                (DELETE, "shell-capture-delete"),
            ],
        };
        let actions = actions
            .iter()
            .filter(|(key, _)| !(self.copied && *key == COPY))
            .map(|(key, label)| Action {
                key: (*key).into(),
                label: tr(label).into(),
            })
            .collect();
        Draft {
            app_name: "enzimOS".into(),
            desktop_entry: None,
            replaces: 0,
            summary: self.summary.into(),
            body: self.body,
            actions,
            reply: None,
            image: self.image,
            urgency: Urgency::Normal,
            resident: false,
            transient: self.transient,
            suppress_sound: false,
            timeout_ms: -1,
            value: None,
            saved_file: self.file,
        }
    }
}

pub(super) const SHOW: &str = "show-in-files";
/// Copies a saved capture to the clipboard.
pub(super) const COPY: &str = "copy";
/// Moves a saved capture to the Trash.
pub(super) const DELETE: &str = "delete";
/// Restores a capture moved to the Trash.
pub(super) const UNDO: &str = "undo";

// Bounds what Copy reads into memory; recordings are copied as a file reference.
const MAX_COPIED_IMAGE: u64 = 256 << 20;

/// A file retained by a capture worker and verified again before a user opens it.
#[derive(Clone, PartialEq, Eq)]
pub struct SavedFile {
    path: PathBuf,
    identity: FileIdentity,
    open_error: &'static str,
    trash: Option<Trashed>,
}

// Where a capture went in the Trash (freedesktop.org Trash specification),
// and the notice it had before.
#[derive(Clone)]
struct Trashed {
    file: PathBuf,
    info: PathBuf,
    original: Option<Box<Draft>>,
}

// The earlier notice is not part of where the file went.
impl PartialEq for Trashed {
    fn eq(&self, other: &Self) -> bool {
        self.file == other.file && self.info == other.info
    }
}

impl Eq for Trashed {}

impl std::fmt::Debug for SavedFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SavedCaptureFile")
    }
}

impl SavedFile {
    pub(crate) fn new(path: PathBuf, identity: FileIdentity, open_error: &'static str) -> Self {
        Self {
            path,
            identity,
            open_error,
            trash: None,
        }
    }

    fn verify(&self) -> Result<(), String> {
        self.verified(&self.path, rustix::fs::OFlags::PATH)
            .map(drop)
    }

    // Opens `path` without following links and checks it is still this capture.
    fn verified(&self, path: &Path, flags: rustix::fs::OFlags) -> Result<std::fs::File, String> {
        let changed = || tr("shell-file-changed-or-is-no-longer-available").to_owned();
        if !path.is_absolute() {
            return Err(changed());
        }
        let file = rustix::fs::openat2(
            rustix::fs::CWD,
            path,
            flags | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
            rustix::fs::ResolveFlags::NO_SYMLINKS | rustix::fs::ResolveFlags::NO_MAGICLINKS,
        )
        .map(std::fs::File::from)
        .map_err(|_| changed())?;
        let metadata = file.metadata().map_err(|_| changed())?;
        if !metadata.is_file()
            || metadata.mode() & 0o111 != 0
            || FileIdentity::from_metadata(&metadata) != self.identity
        {
            return Err(changed());
        }
        Ok(file)
    }

    /// Puts the capture on the clipboard: a picture as its image, anything
    /// else as a file reference that file managers paste as a copy.
    pub(super) async fn copy(&self, wl_copy: Option<PathBuf>) -> Result<(), String> {
        let file = self.clone();
        tokio::task::spawn_blocking(move || file.copy_blocking(wl_copy.as_deref()))
            .await
            .map_err(|_| tr("shell-capture-could-not-be-copied").to_owned())?
    }

    fn copy_blocking(&self, wl_copy: Option<&Path>) -> Result<(), String> {
        use std::io::Read;
        let failed = || tr("shell-capture-could-not-be-copied").to_owned();
        let tool = wl_copy.ok_or_else(failed)?;
        let image = match self.path.extension().and_then(|e| e.to_str()) {
            Some("png") => Some("image/png"),
            Some("jpg") => Some("image/jpeg"),
            Some("webp") => Some("image/webp"),
            _ => None,
        };
        let (kind, bytes) = match image {
            Some(kind) => {
                let mut bytes = Vec::new();
                self.verified(&self.path, rustix::fs::OFlags::RDONLY)?
                    .take(MAX_COPIED_IMAGE + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|_| failed())?;
                if bytes.len() as u64 > MAX_COPIED_IMAGE {
                    return Err(failed());
                }
                (kind, bytes)
            }
            None => {
                self.verify()?;
                (
                    "text/uri-list",
                    format!("{}\r\n", file_uri(&self.path)).into_bytes(),
                )
            }
        };
        crate::capture::copy_bytes(tool, kind, &bytes).map_err(|_| failed())
    }

    /// Moves the capture to the Trash and returns it as trashed, for Undo.
    pub(super) async fn trash(&self) -> Result<Self, String> {
        let file = self.clone();
        tokio::task::spawn_blocking(move || file.trash_blocking(&trash_directory()?))
            .await
            .map_err(|_| tr("shell-capture-could-not-be-moved-to-the-trash").to_owned())?
    }

    fn trash_blocking(&self, trash: &Path) -> Result<Self, String> {
        use std::io::Write;
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        let failed = || tr("shell-capture-could-not-be-moved-to-the-trash").to_owned();
        if self.trash.is_some() {
            return Err(failed());
        }
        self.verify()?;
        let (files, infos) = (trash.join("files"), trash.join("info"));
        for directory in [trash, &files, &infos] {
            match std::fs::DirBuilder::new().mode(0o700).create(directory) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(_) => return Err(failed()),
            }
        }
        let name = self.path.file_name().ok_or_else(failed)?.to_string_lossy();
        let (stem, extension) = name.rsplit_once('.').unwrap_or((&name, ""));
        let deleted = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S");
        for attempt in 1..=64 {
            let candidate = match (attempt, extension) {
                (1, _) => name.to_string(),
                (_, "") => format!("{stem} {attempt}"),
                _ => format!("{stem} {attempt}.{extension}"),
            };
            let info = infos.join(format!("{candidate}.trashinfo"));
            // The info file reserves the name (Trash specification).
            let Ok(mut record) = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&info)
            else {
                continue;
            };
            let target = files.join(&candidate);
            let moved = record
                .write_all(
                    format!(
                        "[Trash Info]\nPath={}\nDeletionDate={deleted}\n",
                        percent_encode(&self.path)
                    )
                    .as_bytes(),
                )
                .and_then(|()| record.sync_all())
                .is_ok()
                && rustix::fs::renameat_with(
                    rustix::fs::CWD,
                    &self.path,
                    rustix::fs::CWD,
                    &target,
                    rustix::fs::RenameFlags::NOREPLACE,
                )
                .is_ok();
            if !moved {
                let _ = std::fs::remove_file(&info);
                if target.exists() {
                    continue;
                }
                // A capture on another file system than the home Trash stays put.
                return Err(failed());
            }
            return Ok(Self {
                trash: Some(Trashed {
                    file: target,
                    info,
                    original: None,
                }),
                ..self.clone()
            });
        }
        Err(failed())
    }

    /// Moves a trashed capture back to where it was saved and returns the
    /// notice it had before, to replace the notice numbered `replaces`.
    pub(super) async fn restore(&self, replaces: u32) -> Result<Option<Draft>, String> {
        let file = self.clone();
        tokio::task::spawn_blocking(move || file.restore_blocking(replaces))
            .await
            .map_err(|_| tr("shell-capture-could-not-be-restored").to_owned())?
    }

    fn restore_blocking(&self, replaces: u32) -> Result<Option<Draft>, String> {
        let failed = || tr("shell-capture-could-not-be-restored").to_owned();
        let trashed = self.trash.as_ref().ok_or_else(failed)?;
        self.verified(&trashed.file, rustix::fs::OFlags::PATH)?;
        rustix::fs::renameat_with(
            rustix::fs::CWD,
            &trashed.file,
            rustix::fs::CWD,
            &self.path,
            rustix::fs::RenameFlags::NOREPLACE,
        )
        .map_err(|_| failed())?;
        let _ = std::fs::remove_file(&trashed.info);
        Ok(trashed.original.as_deref().map(|original| Draft {
            replaces,
            ..original.clone()
        }))
    }

    pub(super) async fn open(&self, token: Option<&str>, folder: bool) -> Result<(), String> {
        let file = self.clone();
        let failed = || self.open_error.to_owned();
        tokio::task::spawn_blocking(move || file.verify())
            .await
            .map_err(|_| failed())??;
        let destination = if folder {
            self.path.parent().ok_or_else(failed)?
        } else {
            &self.path
        };
        let mut command = tokio::process::Command::new("/usr/bin/gio");
        command
            .args(["open", "--"])
            .arg(destination)
            .env_remove("XDG_ACTIVATION_TOKEN")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if let Some(token) = token.filter(|token| !token.is_empty() && token.len() <= 4096) {
            command.env("XDG_ACTIVATION_TOKEN", token);
        }
        let mut child = command.spawn().map_err(|_| failed())?;
        let mut exited = tokio::spawn(async move {
            tokio::time::timeout(Duration::from_secs(15), child.wait()).await
        });
        match tokio::time::timeout(Duration::from_millis(300), &mut exited).await {
            Ok(Ok(Ok(Ok(status)))) if status.success() => Ok(()),
            Err(_) => Ok(()),
            _ => Err(failed()),
        }
    }
}

// The home Trash: `$XDG_DATA_HOME/Trash`.
fn trash_directory() -> Result<PathBuf, String> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|home| home.join(".local/share"))
        })
        .map(|data| data.join("Trash"))
        .ok_or_else(|| tr("shell-capture-could-not-be-moved-to-the-trash").to_owned())
}

// An absolute path with every byte outside RFC 3986's unreserved set and `/` escaped.
fn percent_encode(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str()
        .as_bytes()
        .iter()
        .map(|&byte| {
            if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
                char::from(byte).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

fn file_uri(path: &Path) -> String {
    format!("file://{}", percent_encode(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        capture::{Preferences, keep},
        notifications::{
            archive::Storage,
            model::{Action as Invoke, Model, Policy},
            origin::Origin,
            server::Snapshot,
        },
    };
    use std::{os::unix::fs::PermissionsExt, time::Instant};

    #[test]
    fn saved_screenshot_keeps_its_action_only_while_active() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let picture = raster::DynamicImage::new_rgba8(512, 128);
        let saved = keep(
            &picture,
            &Preferences {
                screenshot_folder: temp.path().to_str().unwrap().into(),
                copy_to_clipboard: false,
                ..Preferences::default()
            },
            None,
        )
        .unwrap();
        let path = saved.path.clone().unwrap();
        let draft = CaptureNotice::screenshot(saved.clone(), &picture, true).into_draft();
        let preview = draft.image.as_ref().unwrap();
        assert!(preview.preview());
        let (_, width, height) = preview.pixels();
        assert_eq!((width, height), (256, 64));
        assert!(draft.body.is_empty());
        assert!(draft.permits_action("default"));
        assert!(draft.permits_action(SHOW));
        assert!(draft.permits_action(COPY));
        let copied = Saved {
            copied: true,
            ..saved
        };
        assert!(
            !CaptureNotice::screenshot(copied, &picture, false)
                .into_draft()
                .permits_action(COPY)
        );
        let action = draft.saved_file.clone().unwrap();
        action.verify().unwrap();

        let policy = Policy {
            dnd: true,
            history: true,
            ..Policy::default()
        };
        let mut model = Model::new(1, policy.clone()).unwrap();
        let posted = model
            .post(
                Origin::internal("camera").unwrap(),
                draft,
                Instant::now(),
                1,
                false,
            )
            .unwrap();
        assert!(!posted.toast);
        let key = posted.notification.unwrap().key;
        assert!(
            model
                .close_from_app(&Origin::fixture("Other", 42), key.id, 1)
                .is_err()
        );
        assert!(
            model
                .authorize(key, Invoke::Invoke("default".into()))
                .is_ok()
        );
        model.dismiss(key, 2);
        assert!(
            model
                .authorize(key, Invoke::Invoke("default".into()))
                .is_err()
        );

        let mut snapshot = Snapshot::empty(1, policy.clone());
        snapshot.history.extend(model.history().iter().cloned());
        let store = Storage::for_settings(&temp.path().join("settings.json")).unwrap();
        store.save(&policy, &snapshot, 3).unwrap();
        let text =
            std::fs::read_to_string(temp.path().join("settings.json.notifications")).unwrap();
        assert!(!text.contains(path.to_str().unwrap()));
        let history = store.load(&policy, 3).unwrap();
        assert!(history[0].image.as_ref().unwrap().preview());

        let moved = temp.path().join("moved.png");
        std::fs::rename(&path, &moved).unwrap();
        std::os::unix::fs::symlink(&moved, &path).unwrap();
        assert!(action.verify().is_err());
    }

    fn saved(directory: &Path, name: &str, bytes: &[u8]) -> SavedFile {
        let path = directory.join(name);
        std::fs::write(&path, bytes).unwrap();
        let identity = FileIdentity::from_metadata(&std::fs::metadata(&path).unwrap());
        SavedFile::new(path, identity, "")
    }

    #[test]
    fn saved_captures_offer_copy_and_delete_with_undo() {
        let temp = tempfile::tempdir().unwrap();
        let tools = temp.path().join("tools");
        std::fs::create_dir(&tools).unwrap();
        let wl_copy = tools.join("wl-copy");
        let clipboard = temp.path().join("clipboard");
        std::fs::write(
            &wl_copy,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$2\" > '{0}.type'\ncat > '{0}'\n",
                clipboard.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&wl_copy, std::fs::Permissions::from_mode(0o700)).unwrap();
        let pictures = temp.path().join("Screenshot folder");
        std::fs::create_dir(&pictures).unwrap();

        let picture = saved(&pictures, "Screenshot 1.png", b"png bytes");
        let draft = CaptureNotice::recording(Ending::Saved(picture.clone())).into_draft();
        let keys: Vec<_> = draft
            .actions
            .iter()
            .map(|action| action.key.as_str())
            .collect();
        assert_eq!(keys, ["default", SHOW, COPY, DELETE]);
        assert!(
            CaptureNotice::recording(Ending::Failed("no".into()))
                .into_draft()
                .actions
                .is_empty()
        );

        picture.copy_blocking(Some(&wl_copy)).unwrap();
        assert_eq!(std::fs::read(&clipboard).unwrap(), b"png bytes");
        assert_eq!(
            std::fs::read_to_string(clipboard.with_extension("type")).unwrap(),
            "image/png\n"
        );
        let movie = saved(&pictures, "Screencast #1.mp4", b"video");
        movie.copy_blocking(Some(&wl_copy)).unwrap();
        let expected = format!(
            "file://{}/Screenshot%20folder/Screencast%20%231.mp4\r\n",
            percent_encode(temp.path())
        );
        assert_eq!(std::fs::read_to_string(&clipboard).unwrap(), expected);
        assert_eq!(
            std::fs::read_to_string(clipboard.with_extension("type")).unwrap(),
            "text/uri-list\n"
        );
        assert!(picture.copy_blocking(None).is_err());

        let trash = temp.path().join("Trash");
        // A same-named file already in the Trash keeps its place.
        std::fs::create_dir_all(trash.join("info")).unwrap();
        std::fs::write(trash.join("info/Screenshot 1.png.trashinfo"), "").unwrap();
        let trashed = picture.trash_blocking(&trash).unwrap();
        assert!(!picture.path.exists());
        let moved = trash.join("files/Screenshot 1 2.png");
        assert_eq!(std::fs::read(&moved).unwrap(), b"png bytes");
        let info =
            std::fs::read_to_string(trash.join("info/Screenshot 1 2.png.trashinfo")).unwrap();
        assert!(info.starts_with(&format!(
            "[Trash Info]\nPath={}/Screenshot%20folder/Screenshot%201.png\nDeletionDate=",
            percent_encode(temp.path())
        )));
        assert!(trashed.trash_blocking(&trash).is_err());
        let original = CaptureNotice::recording(Ending::Saved(picture.clone())).into_draft();
        let undo = CaptureNotice::trashed(trashed.clone(), &original, 7);
        assert_eq!(undo.replaces, 7);
        assert_eq!(undo.body, "Screenshot 1.png");
        let keys: Vec<_> = undo
            .actions
            .iter()
            .map(|action| action.key.as_str())
            .collect();
        assert_eq!(keys, [UNDO]);

        // Undo brings back the notice with its Open, Copy and Delete actions.
        let restored = undo
            .saved_file
            .as_ref()
            .unwrap()
            .restore_blocking(7)
            .unwrap()
            .unwrap();
        assert_eq!(std::fs::read(&picture.path).unwrap(), b"png bytes");
        assert!(!moved.exists());
        assert!(!trash.join("info/Screenshot 1 2.png.trashinfo").exists());
        assert_eq!(restored.replaces, 7);
        assert_eq!(restored.summary, original.summary);
        let keys: Vec<_> = restored
            .actions
            .iter()
            .map(|action| action.key.as_str())
            .collect();
        assert_eq!(keys, ["default", SHOW, COPY, DELETE]);
        restored.saved_file.as_ref().unwrap().verify().unwrap();
        assert!(trashed.restore_blocking(7).is_err());

        // A file replaced since the capture is neither trashed nor copied.
        std::fs::remove_file(&movie.path).unwrap();
        std::fs::write(&movie.path, b"other").unwrap();
        assert!(movie.trash_blocking(&trash).is_err());
        assert!(movie.copy_blocking(Some(&wl_copy)).is_err());
        assert!(movie.path.exists());
    }
}
