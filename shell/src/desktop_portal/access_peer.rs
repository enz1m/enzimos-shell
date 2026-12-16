use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use zbus::fdo::{ConnectionCredentials, DBusProxy, Error, Result};
use zbus::names::{BusName, OwnedUniqueName, UniqueName};

pub(super) const FRONTEND: &str = "org.freedesktop.portal.Desktop";
pub(super) const BROKER: &str = "dev.enzim.AI1";
/// The RemoteDesktop backend asks here before granting keyboard and pointer
/// control, including the Assistant's desktop control.
pub(super) const REMOTE: &str = "org.freedesktop.impl.portal.desktop.enzuiremote";

pub(super) struct Peers {
    pub(super) frontend: PathBuf,
    pub(super) broker: PathBuf,
    pub(super) remote: PathBuf,
}

impl Peers {
    pub(super) fn installed() -> Self {
        Self {
            frontend: "/usr/lib/xdg-desktop-portal".into(),
            broker: "/usr/lib/enzimos-ai/enzimos-ai-broker".into(),
            remote: "/usr/lib/enzimos-desktop/bin/xdg-desktop-portal-enzimos-remote".into(),
        }
    }

    pub(super) async fn authorize(
        &self,
        connection: &zbus::Connection,
        sender: Option<&UniqueName<'_>>,
    ) -> Result<OwnedUniqueName> {
        let sender = sender.ok_or_else(denied)?;
        let dbus = DBusProxy::new(connection).await?;
        for (name, executable) in [
            (BROKER, &self.broker),
            (FRONTEND, &self.frontend),
            (REMOTE, &self.remote),
        ] {
            let name = BusName::try_from(name).map_err(|_| denied())?;
            if !dbus
                .get_name_owner(name.clone())
                .await
                .is_ok_and(|owner| &*owner == sender)
            {
                continue;
            }

            let credentials = dbus
                .get_connection_credentials(sender.clone().into())
                .await?;
            if verified_process(&credentials, executable)
                && dbus
                    .get_name_owner(name)
                    .await
                    .is_ok_and(|owner| &*owner == sender)
            {
                return Ok(sender.to_owned().into());
            }
        }
        Err(denied())
    }
}

fn denied() -> Error {
    Error::AccessDenied(
        "Access dialogs require the desktop portal frontend, the remote desktop backend or the AI broker".into(),
    )
}

fn verified_process(credentials: &ConnectionCredentials, executable: &Path) -> bool {
    let Some(pidfd) = credentials.process_fd() else {
        return false;
    };
    if credentials.unix_user_id() != Some(rustix::process::geteuid().as_raw()) {
        return false;
    }

    let Ok(info) = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", pidfd.as_raw_fd()))
    else {
        return false;
    };
    let Some(pid) = info
        .lines()
        .find_map(|line| line.strip_prefix("Pid:"))
        .and_then(|value| value.trim().parse::<u32>().ok())
        .filter(|&pid| pid != 0)
    else {
        return false;
    };
    if credentials.process_id().is_some_and(|id| id != pid) {
        return false;
    }

    let proc = PathBuf::from(format!("/proc/{pid}"));
    let Ok(expected) = std::fs::metadata(executable) else {
        return false;
    };
    let Ok(actual) = std::fs::metadata(proc.join("exe")) else {
        return false;
    };
    if (expected.dev(), expected.ino()) != (actual.dev(), actual.ino()) {
        return false;
    }

    let untraced = std::fs::read_to_string(proc.join("status")).is_ok_and(|status| {
        status.lines().any(|line| {
            line.strip_prefix("TracerPid:")
                .is_some_and(|value| value.trim() == "0")
        })
    });
    let clean_loader = std::fs::read(proc.join("environ")).is_ok_and(|environment| {
        !environment.split(|byte| *byte == 0).any(|var| {
            var.starts_with(b"LD_PRELOAD=")
                || var.starts_with(b"LD_AUDIT=")
                || (cfg!(not(test)) && var.starts_with(b"LD_LIBRARY_PATH="))
        })
    });
    let mut watch = [rustix::event::PollFd::new(
        pidfd,
        rustix::event::PollFlags::IN,
    )];
    untraced && clean_loader && rustix::event::poll(&mut watch, Some(&Default::default())) == Ok(0)
}
