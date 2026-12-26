use super::Event;
use tokio::sync::{mpsc, oneshot};
use zbus::zvariant::OwnedFd;
pub type Answer = (String, Vec<OwnedFd>);
struct Scanner(mpsc::UnboundedSender<Event>);

pub(super) async fn serve(events: mpsc::UnboundedSender<Event>) -> zbus::Result<zbus::Connection> {
    zbus::connection::Builder::session()?
        .serve_at(crate::scanner::PATH, Scanner(events))?
        .name(crate::scanner::BUS)?
        .build()
        .await
}

/// The installed app that owns `sender`, named from the systemd unit that
/// the desktop or Flatpak started it in. A sandboxed caller cannot choose it.
async fn caller_name(connection: &zbus::Connection, sender: &str) -> Option<String> {
    let dbus = zbus::fdo::DBusProxy::new(connection).await.ok()?;
    let name = zbus::names::BusName::try_from(sender).ok()?;
    let pid = dbus.get_connection_unix_process_id(name).await.ok()?;
    tokio::task::spawn_blocking(move || {
        let cgroup = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
        let unit = cgroup.lines().find_map(|line| line.strip_prefix("0::"))?;
        let unit = unit.rsplit('/').next()?;
        let id = crate::keyring_prompt::app_id_from_unit(unit, |id| {
            crate::default_apps::desktop_file(&format!("{id}.desktop")).is_some()
        })?;
        crate::default_apps::app_identity(&format!("{id}.desktop")).map(|(name, _)| name)
    })
    .await
    .ok()?
}

#[zbus::interface(name = "dev.enzim.Scanner1")]
impl Scanner {
    /// Open a local save dialog. The caller never receives document data.
    fn open(&self, preferred: String) -> zbus::fdo::Result<()> {
        self.0
            .send(Event::Scan(preferred, None, None))
            .map_err(|_| zbus::fdo::Error::Failed("Scan dialog unavailable".into()))
    }
    /// Only a separate, explicit Share action returns read-only descriptors.
    async fn scan(
        &self,
        #[zbus(header)] header: zbus::message::Header<'_>,
        #[zbus(connection)] connection: &zbus::Connection,
    ) -> zbus::fdo::Result<Answer> {
        let sender = header
            .sender()
            .ok_or_else(|| zbus::fdo::Error::AccessDenied("Missing caller".into()))?
            .to_string();
        let caller = caller_name(connection, &sender)
            .await
            .unwrap_or_else(|| crate::i18n::tr("shell-scan-unknown-app").to_owned());
        let (tx, rx) = oneshot::channel();
        self.0
            .send(Event::Scan(String::new(), Some((caller, tx)), None))
            .map_err(|_| zbus::fdo::Error::Failed("Scan dialog unavailable".into()))?;
        Ok(rx.await.unwrap_or_default())
    }
}
