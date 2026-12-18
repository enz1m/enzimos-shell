use super::{Dialogs, Options, PortalDialog, PortalDialogAnswer, PortalDialogKind};
use crate::desktop_portal::{flag, require_frontend, text};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use zbus::zvariant::ObjectPath;

/// Where an app asked to place its picture.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum WallpaperTarget {
    Desktop,
    LockScreen,
    Both,
}

impl WallpaperTarget {
    fn parse(value: Option<&str>) -> Option<Self> {
        match value.unwrap_or("both") {
            "background" => Some(Self::Desktop),
            "lockscreen" => Some(Self::LockScreen),
            "both" => Some(Self::Both),
            _ => None,
        }
    }

    fn desktop(self) -> bool {
        matches!(self, Self::Desktop | Self::Both)
    }

    fn lock_screen(self) -> bool {
        matches!(self, Self::LockScreen | Self::Both)
    }
}

pub(super) struct Wallpaper(Dialogs);

impl Wallpaper {
    pub(super) fn new(dialogs: Dialogs) -> Self {
        Self(dialogs)
    }
}

/// Decode and normalise the picture with the same bounded helper Settings
/// uses, so neither the portal nor the Shell parses the app's file directly.
async fn import(source: &Path, cache: &Path) -> Result<PathBuf, ()> {
    let root = std::env::var_os("ENZUI_DESKTOP_ROOT")
        .map(PathBuf::from)
        .filter(|root| root.is_absolute())
        .ok_or(())?;
    let request = serde_json::to_vec(&serde_json::json!({"source": source, "cache": cache}))
        .map_err(|_| ())?;
    let mut child = tokio::process::Command::new(root.join("scripts/import-wallpaper"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| ())?;
    let mut stdin = child.stdin.take().ok_or(())?;
    let mut stdout = child.stdout.take().ok_or(())?;
    let run = async move {
        use tokio::io::AsyncWriteExt;
        stdin.write_all(&request).await.map_err(|_| ())?;
        drop(stdin);
        let mut output = Vec::new();
        (&mut stdout)
            .take(8192)
            .read_to_end(&mut output)
            .await
            .map_err(|_| ())?;
        let status = child.wait().await.map_err(|_| ())?;
        Ok::<_, ()>((status.success(), output))
    };
    let (success, output) = tokio::time::timeout(Duration::from_secs(15), run)
        .await
        .map_err(|_| ())??;
    let result: serde_json::Value = serde_json::from_slice(&output).map_err(|_| ())?;
    let path = PathBuf::from(result.get("path").and_then(|v| v.as_str()).ok_or(())?);
    (success && path.parent() == Some(cache) && path.extension().is_some_and(|e| e == "png"))
        .then_some(path)
        .ok_or(())
}

/// A private folder for pictures that are only being previewed.
fn preview_cache() -> Option<PathBuf> {
    let runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    runtime
        .is_absolute()
        .then(|| runtime.join("enzimos-portal").join("wallpaper-preview"))
}

fn apply(store: &crate::settings::Store, target: WallpaperTarget, path: &Path) -> Result<(), ()> {
    use crate::desktop_preferences::WallpaperChange;
    use crate::session_preferences::SessionChange;
    use crate::settings::Change;
    let path = path.to_str().ok_or(())?.to_owned();
    if target.desktop() {
        store
            .update(Change::Wallpaper(WallpaperChange::Image(path.clone())))
            .map_err(|_| ())?;
    }
    if target.lock_screen() {
        store
            .update(Change::Session(SessionChange::LockBackground(Some(path))))
            .map_err(|_| ())?;
    }
    Ok(())
}

async fn save(store: crate::settings::Store, target: WallpaperTarget, path: PathBuf) -> u32 {
    match tokio::task::spawn_blocking(move || apply(&store, target, &path)).await {
        Ok(Ok(())) => 0,
        _ => 2,
    }
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Wallpaper")]
impl Wallpaper {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }

    // Without a preview the frontend has already recorded the user's consent,
    // so only it may ask for a silent change.
    #[zbus(name = "SetWallpaperURI")]
    #[allow(
        clippy::too_many_arguments,
        reason = "the portal method signature is fixed by the D-Bus interface"
    )]
    async fn set_wallpaper_uri(
        &self,
        #[zbus(connection)] connection: &zbus::Connection,
        #[zbus(object_server)] server: &zbus::ObjectServer,
        #[zbus(header)] header: zbus::message::Header<'_>,
        handle: ObjectPath<'_>,
        app_id: &str,
        window: &str,
        uri: &str,
        options: Options,
    ) -> u32 {
        if require_frontend(connection, &header).await.is_err() {
            return 2;
        }
        let Some(target) = WallpaperTarget::parse(text(&options, "set-on").as_deref()) else {
            return 2;
        };
        let Some(source) = enzui_core::portal::uri::file_uri_to_path(uri)
            .ok()
            .filter(|path| path.is_absolute())
        else {
            return 2;
        };
        let Some(store) = crate::settings::Store::from_environment() else {
            return 2;
        };
        let Some(cache) = store
            .path()
            .parent()
            .map(|parent| parent.join("wallpapers"))
        else {
            return 2;
        };
        if flag(&options, "show-preview") {
            let Some(previews) = preview_cache() else {
                return 2;
            };
            let Ok(preview) = import(&source, &previews).await else {
                return 2;
            };
            let prepare = {
                let preview = preview.clone();
                async move {
                    Ok(PortalDialog::new(
                        app_id,
                        window,
                        &options,
                        PortalDialogKind::SetWallpaper { preview, target },
                    ))
                }
            };
            let response = match self.0.ask(server, handle, header, None, prepare).await {
                Ok(PortalDialogAnswer::SetWallpaper) => match import(&preview, &cache).await {
                    Ok(path) => save(store, target, path).await,
                    Err(()) => 2,
                },
                Ok(_) => 1,
                Err(response) => response,
            };
            let _ = std::fs::remove_file(&preview);
            return response;
        }
        match import(&source, &cache).await {
            Ok(path) => save(store, target, path).await,
            Err(()) => 2,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::WallpaperTarget;

    #[test]
    fn set_on_defaults_to_both_and_rejects_unknown_places() {
        assert_eq!(WallpaperTarget::parse(None), Some(WallpaperTarget::Both));
        assert_eq!(
            WallpaperTarget::parse(Some("background")),
            Some(WallpaperTarget::Desktop)
        );
        assert_eq!(
            WallpaperTarget::parse(Some("lockscreen")),
            Some(WallpaperTarget::LockScreen)
        );
        assert_eq!(WallpaperTarget::parse(Some("everywhere")), None);
        assert!(WallpaperTarget::Both.desktop() && WallpaperTarget::Both.lock_screen());
        assert!(!WallpaperTarget::Desktop.lock_screen());
        assert!(!WallpaperTarget::LockScreen.desktop());
    }
}
