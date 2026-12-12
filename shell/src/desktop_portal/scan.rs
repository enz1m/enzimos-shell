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

#[zbus::interface(name = "dev.enzui.Scanner1")]
impl Scanner {
    /// Open a local save dialog. The caller never receives document data.
    async fn open(&self, preferred: String) -> zbus::fdo::Result<()> {
        self.0
            .send(Event::Scan(preferred, None))
            .map_err(|_| zbus::fdo::Error::Failed("Scan dialog unavailable".into()))
    }
    /// Only a separate, explicit Share action returns read-only descriptors.
    async fn scan(
        &self,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> zbus::fdo::Result<Answer> {
        let caller = header
            .sender()
            .ok_or_else(|| zbus::fdo::Error::AccessDenied("Missing caller".into()))?
            .to_string();
        let (tx, rx) = oneshot::channel();
        self.0
            .send(Event::Scan(String::new(), Some((caller, tx))))
            .map_err(|_| zbus::fdo::Error::Failed("Scan dialog unavailable".into()))?;
        Ok(rx.await.unwrap_or_default())
    }
}
