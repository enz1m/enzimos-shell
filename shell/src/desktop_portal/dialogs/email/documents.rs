use super::Options;
use crate::desktop_portal::bytes_path;
use rustix::fs::{Mode, OFlags, open};
use std::ffi::OsString;
use std::fs::File;
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use zbus::zvariant::OwnedFd;

const DOCUMENTS: &str = "org.freedesktop.portal.Documents";

fn files(paths: Vec<PathBuf>) -> Option<(Vec<OwnedFd>, Vec<OsString>)> {
    let mut descriptors = Vec::with_capacity(paths.len());
    let mut names = Vec::with_capacity(paths.len());
    for path in paths {
        let file = File::from(open(&path, OFlags::PATH | OFlags::CLOEXEC, Mode::empty()).ok()?);
        if !file.metadata().ok()?.is_file() {
            return None;
        }
        let path = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()?;
        names.push(path.file_name()?.to_owned());
        descriptors.push(std::os::fd::OwnedFd::from(file).into());
    }
    Some((descriptors, names))
}

pub(super) struct Export {
    pub(super) paths: Vec<PathBuf>,
    commit: tokio::sync::oneshot::Sender<()>,
}
impl Export {
    pub(super) fn launched(self) {
        let _ = self.commit.send(());
    }
}

pub(super) async fn export(paths: Vec<PathBuf>, app_id: &str) -> Option<Export> {
    let app_id = app_id.to_owned();
    let (ready, answer) = tokio::sync::oneshot::channel();
    // The launcher can time out while the portal is replying. Keep ownership
    // of the request until the reply arrives or the transport fails.
    tokio::spawn(async move {
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(60),
            export_and_watch(paths, &app_id, ready),
        )
        .await;
    });
    answer.await.ok()
}

async fn export_and_watch(
    paths: Vec<PathBuf>,
    app_id: &str,
    ready: tokio::sync::oneshot::Sender<Export>,
) -> Option<()> {
    if paths.len() > 128 {
        return None;
    }
    let (descriptors, names) = tokio::task::spawn_blocking(move || files(paths))
        .await
        .ok()??;
    let connection = zbus::Connection::session().await.ok()?;
    grant(&connection, descriptors, names, app_id, ready).await
}

async fn grant(
    connection: &zbus::Connection,
    descriptors: Vec<OwnedFd>,
    names: Vec<OsString>,
    app_id: &str,
    ready: tokio::sync::oneshot::Sender<Export>,
) -> Option<()> {
    let portal = zbus::Proxy::new(
        connection,
        DOCUMENTS,
        "/org/freedesktop/portal/documents",
        DOCUMENTS,
    )
    .await
    .ok()?;
    let (ids, options): (Vec<String>, Options) = portal
        .call("AddFull", &(descriptors, 0u32, app_id, vec!["read"]))
        .await
        .ok()?;
    // Flags are zero, so AddFull creates fresh entries without REUSE_EXISTING.
    // Never revoke app-wide permissions or delete a reused document.
    let valid = |id: &String| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_alphanumeric());
    if let Some(mount) = options.get("mountpoint").and_then(bytes_path)
        && ids.len() == names.len()
        && ids.iter().all(valid)
    {
        let paths = ids
            .iter()
            .zip(names)
            .map(|(id, name)| mount.join(id).join(name))
            .collect();
        let (commit, launched) = tokio::sync::oneshot::channel();
        if ready.send(Export { paths, commit }).is_ok() && launched.await.is_ok() {
            return Some(());
        }
    }
    for id in ids.iter().filter(|id| valid(id)) {
        let _: zbus::Result<()> = portal.call("Delete", &(id,)).await;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Documents(tokio::sync::mpsc::UnboundedSender<String>);
    #[zbus::interface(name = "org.freedesktop.portal.Documents")]
    impl Documents {
        async fn add_full(
            &self,
            _files: Vec<OwnedFd>,
            flags: u32,
            _app: String,
            _permissions: Vec<String>,
        ) -> (Vec<String>, Options) {
            assert_eq!(flags, 0);
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            let mut options = Options::new();
            options.insert(
                "mountpoint".into(),
                zbus::zvariant::Value::from(b"/docs\0".to_vec())
                    .try_into()
                    .unwrap(),
            );
            (vec!["fresh".to_owned()], options)
        }
        fn delete(&self, id: String) {
            self.0.send(id).unwrap();
        }
    }
    #[tokio::test]
    async fn failed_and_late_mail_exports_are_removed() {
        let bus = crate::test_bus::Bus::start();
        let (deleted, mut replies) = tokio::sync::mpsc::unbounded_channel();
        let _server = bus
            .serve(
                DOCUMENTS,
                "/org/freedesktop/portal/documents",
                Documents(deleted),
            )
            .await;
        for late in [true, false] {
            let client = bus.client().await;
            let (ready, answer) = tokio::sync::oneshot::channel();
            let request = tokio::spawn(async move {
                grant(&client, vec![], vec!["file".into()], "test", ready).await
            });
            if late {
                drop(answer);
            } else {
                drop(answer.await.unwrap());
            }
            request.await.unwrap();
            assert_eq!(replies.try_recv().unwrap(), "fresh");
        }
    }
}
