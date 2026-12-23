//! Reports actionable backup failures, missing drives, overdue backups, and insufficient space.
//!
//! Notification history persists across restarts. An overdue backup can trigger one reminder per
//! week.
use crate::i18n::tr;
use crate::tr;
use serde_json::{Value, json};

const WEEK: i64 = 7 * 86_400;

/// One notification to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub summary: String,
    pub body: String,
}

/// What was already said (the persisted document).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Said {
    /// `since` of the waiting-for-drive episode already announced.
    pub waiting: Option<i64>,
    /// `since` of the failure episode already announced.
    pub failed: Option<i64>,
    /// When the last "no recent backup" reminder was shown.
    pub reminded: Option<i64>,
    /// The space limit problem was announced (cleared when it goes away).
    pub budget: bool,
    /// Since when copies to the paired server fail.
    pub server_failing: Option<i64>,
    /// The server whose stopped backups were announced.
    pub server: Option<String>,
}
impl Said {
    fn from_json(v: &Value) -> Self {
        Self {
            waiting: v["waiting"].as_i64(),
            failed: v["failed"].as_i64(),
            reminded: v["reminded"].as_i64(),
            budget: v["budget"].as_bool().unwrap_or(false),
            server_failing: v["server_failing"].as_i64(),
            server: v["server"].as_str().map(str::to_owned),
        }
    }
    fn to_json(&self) -> Value {
        json!({"waiting": self.waiting, "failed": self.failed, "reminded": self.reminded, "budget": self.budget,
            "server_failing": self.server_failing, "server": self.server})
    }
}

fn days(seconds: i64) -> i64 {
    (seconds / 86_400).max(1)
}

/// Decide what to say for the `backups` status, given what was said.
pub fn decide(status: &Value, said: &mut Said, now: i64) -> Option<Notice> {
    if status["local_configured"] != true || status["schedule_enabled"] != true {
        return None;
    }
    let drive = status["destination_label"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map_or_else(
            || tr("shell-backup-notice-the-backup-drive").to_owned(),
            |s| format!("“{s}”"),
        );
    let run = &status["run"];
    let state = run["state"].as_str().unwrap_or_default();
    let since = run["since"].as_i64();
    let last_success = run["last_success"].as_i64();
    let over = status["budget"]["over"] == true;
    if !over {
        said.budget = false;
    } else if !said.budget {
        said.budget = true;
        return Some(Notice {
            summary: tr("shell-backup-notice-limit-title").to_owned(),
            body: tr("shell-backup-notice-limit-body").to_owned(),
        });
    }
    match state {
        "waiting-for-drive" if since.is_some() && said.waiting != since => {
            said.waiting = since;
            said.reminded = Some(now);
            return Some(Notice {
                summary: tr!("shell-backup-notice-connect-title", "arg0" => drive),
                body: tr("shell-backup-notice-connect-body").to_owned(),
            });
        }
        "failed" if since.is_some() && said.failed != since => {
            said.failed = since;
            said.reminded = Some(now);
            return Some(Notice {
                summary: tr("shell-backup-notice-failed-title").to_owned(),
                body: tr("shell-backup-notice-failed-body").to_owned(),
            });
        }
        _ => {}
    }
    let stale = last_success.is_none_or(|t| now - t >= WEEK);
    let quiet = said.reminded.is_none_or(|t| now - t >= WEEK);
    if stale && quiet && state != "ok" && !state.is_empty() {
        said.reminded = Some(now);
        let summary = match last_success {
            Some(t) => tr!("shell-backup-notice-stale-title", "arg0" => days(now - t).to_string()),
            None => tr("shell-backup-notice-never-title").to_owned(),
        };
        let body = if state == "waiting-for-drive" {
            tr!("shell-backup-notice-stale-connect", "arg0" => drive)
        } else {
            tr("shell-backup-notice-stale-body").to_owned()
        };
        return Some(Notice { summary, body });
    }
    None
}

/// Whether backups to the paired server stopped: it was renamed or removed this
/// computer, so System1's certificate for it no longer works, or copies have
/// failed for a week. The server being away for a while is normal. Returns
/// what to show, and `false` when an earlier notice no longer applies.
fn decide_server(
    status: &Value,
    paired: &[crate::server_link::Server],
    said: &mut Said,
    now: i64,
) -> (Option<Notice>, bool) {
    let remote = crate::system_settings::backup_remote::RemoteShare::from_json(&status["remote"]);
    if !remote.to_server() {
        (said.server_failing, said.server) = (None, None);
        return (None, false);
    }
    said.server_failing =
        (status["remote_copy"]["state"] == "failed").then(|| said.server_failing.unwrap_or(now));
    let gone = paired
        .iter()
        .any(|s| remote.is_device(&s.device_id) && (s.removed || s.id != remote.server_id));
    if !gone && said.server_failing.is_none_or(|since| now - since < WEEK) {
        said.server = None;
        return (None, false);
    }
    let server = Some(format!("{}/{}", remote.server_id, remote.repository));
    if said.server == server {
        return (None, true);
    }
    said.server = server;
    let notice = Notice {
        summary: tr("shell-backup-notice-server-title").to_owned(),
        body: tr("shell-backup-notice-server-body").to_owned(),
    };
    (Some(notice), true)
}

fn state_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".local/state"))
        })?;
    Some(base.join("enzimos/backup-notices.json"))
}

/// Check once: query the status, decide, remember and notify.
pub async fn check(
    channel: Option<tokio::sync::mpsc::Sender<crate::notifications::server::Command>>,
) -> Result<(), String> {
    let Some(backend) = crate::system_settings::enzimos::Backend::connect().await else {
        return Ok(());
    };
    let status = backend
        .query("backups")
        .await
        .map_err(|e| format!("{e:?}"))?;
    let path = state_path().ok_or("no state directory")?;
    let mut said = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .map(|v| Said::from_json(&v))
        .unwrap_or_default();
    let before = said.clone();
    let now = chrono::Utc::now().timestamp();
    let notice = decide(&status, &mut said, now);
    let resolved = status["schedule_enabled"] == false
        || status["local_configured"] == false
        || (status["run"]["state"] == "ok" && status["budget"]["over"] != true);
    // While Server Link doesn't answer, an earlier notice stays as it is.
    let paired = if status["remote"]["transport"] == "enzimos-server" {
        crate::server_link::list().await.ok()
    } else {
        Some(Vec::new())
    };
    let (server, stopped) = paired.map_or((None, true), |paired| {
        decide_server(&status, &paired, &mut said, now)
    });
    use crate::notifications::server::Command;
    if notice.is_some() || resolved {
        send(channel.as_ref(), |ack| Command::Backup(notice, ack)).await?;
    }
    if server.is_some() || !stopped {
        send(channel.as_ref(), |ack| Command::ServerBackup(server, ack)).await?;
    }
    if said != before {
        enzui_core::atomic_state::save_atomic_raw(&path, said.to_json().to_string().as_bytes())
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

async fn send(
    channel: Option<&tokio::sync::mpsc::Sender<crate::notifications::server::Command>>,
    command: impl FnOnce(
        tokio::sync::mpsc::Sender<Result<(), String>>,
    ) -> crate::notifications::server::Command,
) -> Result<(), String> {
    let (ack, mut result) = tokio::sync::mpsc::channel(1);
    let unavailable = || tr("shell-notification-service-is-unavailable").to_owned();
    channel
        .ok_or_else(unavailable)?
        .try_send(command(ack))
        .map_err(|_| unavailable())?;
    result.recv().await.ok_or_else(unavailable)?
}

/// Shows a desktop notification when a user-requested Shell action fails.
pub async fn post_shell_notice(text: String) -> Result<(), String> {
    crate::bus::bounded(deliver(text))
        .await
        .ok_or_else(|| tr("shell-no-notification-service").to_owned())?
}

async fn deliver(text: String) -> Result<(), String> {
    let connection = zbus::Connection::session()
        .await
        .map_err(|_| tr("shell-no-session-bus").to_owned())?;
    let proxy = zbus::Proxy::new(
        &connection,
        "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
    )
    .await
    .map_err(|_| tr("shell-no-notification-service").to_owned())?;
    let mut hints = std::collections::HashMap::<&str, zbus::zvariant::Value<'_>>::new();
    hints.insert("urgency", zbus::zvariant::Value::U8(1));
    hints.insert("category", zbus::zvariant::Value::from("x-enzui.desktop"));
    hints.insert("transient", zbus::zvariant::Value::Bool(true));
    let actions: Vec<&str> = Vec::new();
    let _: u32 = proxy
        .call(
            "Notify",
            &(
                "enzimOS",
                0u32,
                "triangle-alert",
                text.as_str(),
                "",
                actions,
                hints,
                6000i32,
            ),
        )
        .await
        .map_err(|_| tr("shell-the-notification-was-not-accepted").to_owned())?;
    Ok(())
}

/// Ticks two minutes after start and then every half hour.
pub fn subscription() -> iced::Subscription<()> {
    iced::Subscription::run(|| {
        iced::futures::stream::unfold(true, |first| async move {
            let wait = if first { 120 } else { 30 * 60 };
            tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
            Some(((), false))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_failure_is_retried_until_its_delivery_is_recorded() {
        let mut status = json!({"local_configured":true, "schedule_enabled":true,
            "run":{"state":"failed","since":1}});
        let mut said = Said::default();
        let notice = decide(&status, &mut said.clone(), 2).unwrap();
        assert_eq!(decide(&status, &mut said, 3), Some(notice));
        let mut saved = Said::from_json(&said.to_json());
        assert_eq!(decide(&status, &mut saved, 4), None);
        status["run"]["since"] = json!(5);
        assert!(decide(&status, &mut saved, 6).is_some());
    }

    #[test]
    fn stopped_backups_to_the_server_are_announced_once() {
        let mut status = json!({"remote":{"state":"configured","transport":"enzimos-server",
            "host":"tower.local","repository":"dev1","server_id":"aa"},
            "remote_copy":{"state":"ok"}});
        let mut paired = vec![crate::server_link::Server {
            id: "aa".into(),
            device_id: "dev1".into(),
            ..Default::default()
        }];
        let mut said = Said::default();
        assert_eq!(decide_server(&status, &paired, &mut said, 1), (None, false));
        // A rename says so at once, and once.
        paired[0].id = "bb".into();
        assert!(decide_server(&status, &paired, &mut said, 2).0.is_some());
        let mut said = Said::from_json(&said.to_json());
        assert_eq!(decide_server(&status, &paired, &mut said, 3), (None, true));
        // Turned on again, a server that is away for a while says nothing.
        status["remote"]["server_id"] = json!("bb");
        status["remote_copy"]["state"] = json!("failed");
        assert_eq!(decide_server(&status, &paired, &mut said, 4), (None, false));
        assert!(
            decide_server(&status, &paired, &mut said, 4 + WEEK)
                .0
                .is_some()
        );
    }
}
