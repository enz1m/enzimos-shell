//! An app that a phone has open runs only there, so starting it here would
//! show nothing.

use crate::compositor::Compositor;
use crate::i18n::tr;
use crate::phone_link::{Request, command, report, shown_phone};
use crate::search::AppTarget;
use crate::tr;
use iced::futures::StreamExt as _;
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";
const CONTINUE: &str = "continue";
const OFFER: Duration = Duration::from_secs(120);

pub(crate) struct PhoneApp {
    session_id: String,
    name: String,
    phone: String,
}

/// The app with this desktop ID, if it runs once at a time and a phone has it.
pub(crate) async fn find(desktop_id: &str) -> Option<PhoneApp> {
    let sessions = tokio::time::timeout(Duration::from_secs(1), command(Request::Sessions));
    let found = session(&sessions.await.ok()?.ok()?.0, desktop_id)?;
    let bus = zbus::Connection::session().await.ok()?;
    let names = zbus::fdo::DBusProxy::new(&bus).await.ok()?;
    let running = names.name_has_owner(desktop_id.try_into().ok()?).await;
    running.is_ok_and(|running| running).then_some(found)
}

fn session(reply: &Value, desktop_id: &str) -> Option<PhoneApp> {
    let session = reply["sessions"]
        .as_array()?
        .iter()
        .find(|session| session["desktop_id"] == desktop_id)?;
    Some(PhoneApp {
        session_id: session["session_id"].as_str()?.to_owned(),
        name: session["app_name"].as_str()?.to_owned(),
        phone: shown_phone(session["device_name"].as_str().unwrap_or_default()),
    })
}

impl PhoneApp {
    /// Says where the app is, with a way to continue here instead.
    pub(crate) fn offer(self, compositor: Compositor, root: PathBuf, app: AppTarget) {
        tokio::spawn(async move {
            if !self.wants_it_here().await.unwrap_or_default() {
                return;
            }
            let session_id = self.session_id;
            let moved = match command(Request::SessionStop { session_id }).await {
                Ok(_) => compositor.launch_dock_app(&root, app).await,
                Err(error) => Err(error),
            };
            if let Err(error) = moved {
                report(error).await;
            }
        });
    }

    async fn wants_it_here(&self) -> zbus::Result<bool> {
        let bus = zbus::Connection::session().await?;
        // One stream keeps a click ahead of the closing that follows it.
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface(NOTIFICATIONS)?
            .build();
        let mut signals = zbus::MessageStream::for_match_rule(rule, &bus, None).await?;
        let title = tr("shell-phone-link");
        let reply = bus
            .call_method(
                Some(NOTIFICATIONS),
                NOTIFICATIONS_PATH,
                Some(NOTIFICATIONS),
                "Notify",
                &(
                    title,
                    0u32,
                    "dev.enzim.PhoneLink",
                    tr!("shell-app-open-on-phone", "app" => self.name.clone(), "phone" => self.phone.clone()),
                    tr("shell-app-open-on-phone-continue"),
                    vec![CONTINUE, tr("shell-continue-here")],
                    HashMap::from([("category", zbus::zvariant::Value::from("device"))]),
                    -1i32,
                ),
            )
            .await?;
        let posted: u32 = reply.body().deserialize()?;
        let answer = async {
            while let Some(Ok(message)) = signals.next().await {
                let (header, body) = (message.header(), message.body());
                let Some(signal) = header.member() else {
                    continue;
                };
                if signal.as_str() == "ActionInvoked"
                    && let Ok((id, key)) = body.deserialize::<(u32, String)>()
                    && id == posted
                {
                    return key == CONTINUE;
                }
                if signal.as_str() == "NotificationClosed"
                    && let Ok((id, _)) = body.deserialize::<(u32, u32)>()
                    && id == posted
                {
                    return false;
                }
            }
            false
        };
        Ok(tokio::time::timeout(OFFER, answer)
            .await
            .unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_app_is_found_by_its_desktop_id() {
        let reply = json!({"ok": true, "sessions": [
            {"session_id": "a", "app_name": null, "desktop_id": null, "device_name": "Phone"},
            {"session_id": "b", "app_name": "Text", "desktop_id": "dev.enzim.Text", "device_name": "Phone"},
        ]});
        assert_eq!(session(&reply, "dev.enzim.Text").unwrap().session_id, "b");
        assert!(session(&reply, "dev.enzim.Files").is_none());
    }
}
