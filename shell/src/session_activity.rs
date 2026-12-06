use iced::futures::{SinkExt, StreamExt, channel::mpsc};
use std::time::Duration;
use zbus::{
    Connection, MatchRule, MessageStream,
    zvariant::{OwnedObjectPath, OwnedValue},
};

const SERVICE: &str = "org.freedesktop.login1";
const INTERFACE: &str = "org.freedesktop.login1.Session";

/// Change a backlight through logind's active local-session authorization.
pub async fn set_brightness(device: &str, value: u32) -> Result<(), String> {
    let work = async {
        let connection = Connection::system().await.ok()?;
        let proxy = session(
            &connection,
            hint().as_deref(),
            rustix::process::getuid().as_raw(),
        )
        .await?;
        proxy
            .call::<_, _, ()>("SetBrightness", &("backlight", device, value))
            .await
            .ok()
    };
    tokio::time::timeout(Duration::from_secs(3), work)
        .await
        .ok()
        .flatten()
        .ok_or_else(|| enzui_shell::i18n::tr("shell-no-controllable-backlight-is-available").into())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    Active,
    Inactive,
    Locked,
    #[default]
    Unknown,
}

fn hint() -> Option<String> {
    std::env::var("XDG_SESSION_ID").ok().filter(|id| {
        !id.is_empty()
            && id.len() <= 32
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    })
}

async fn session(
    connection: &Connection,
    hint: Option<&str>,
    uid: u32,
) -> Option<zbus::Proxy<'static>> {
    let manager = zbus::Proxy::new(
        connection,
        SERVICE,
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .await
    .ok()?;
    // User services resolve to the manager session by PID. The imported hint
    // identifies the graphical login and is validated against its account below.
    let path = if let Some(hint) = hint {
        manager
            .call::<_, _, OwnedObjectPath>("GetSession", &(hint,))
            .await
            .ok()?
    } else {
        manager
            .call::<_, _, OwnedObjectPath>("GetSessionByPID", &(std::process::id(),))
            .await
            .ok()?
    };
    let proxy: zbus::Proxy<'static> = zbus::proxy::Builder::new(connection)
        .destination(SERVICE)
        .ok()?
        .path(path)
        .ok()?
        .interface(INTERFACE)
        .ok()?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await
        .ok()?;
    let user: (u32, OwnedObjectPath) = proxy.get_property("User").await.ok()?;
    let seat: (String, OwnedObjectPath) = proxy.get_property("Seat").await.ok()?;
    let kind: String = proxy.get_property("Type").await.ok()?;
    let remote: bool = proxy.get_property("Remote").await.ok()?;
    (user.0 == uid && !seat.0.is_empty() && matches!(kind.as_str(), "wayland" | "x11") && !remote)
        .then_some(proxy)
}

async fn read(proxy: &zbus::Proxy<'_>) -> State {
    let state = async {
        if !proxy.get_property::<bool>("Active").await.ok()? {
            return Some(State::Inactive);
        }
        let locked = proxy.get_property::<bool>("LockedHint").await.ok()?;
        Some(if locked { State::Locked } else { State::Active })
    };
    tokio::time::timeout(Duration::from_secs(3), state)
        .await
        .ok()
        .flatten()
        .unwrap_or(State::Unknown)
}

/// The state of this user's graphical login, or `Unknown` when logind cannot say.
pub async fn current() -> State {
    let Ok(connection) = Connection::system().await else {
        return State::Unknown;
    };
    let uid = rustix::process::geteuid().as_raw();
    match tokio::time::timeout(
        Duration::from_secs(3),
        session(&connection, hint().as_deref(), uid),
    )
    .await
    {
        Ok(Some(proxy)) => read(&proxy).await,
        _ => State::Unknown,
    }
}

pub(crate) async fn local_account(connection: &Connection, require_active: bool) -> Option<String> {
    let active_account = async {
        let uid = rustix::process::geteuid().as_raw();
        let session = session(connection, hint().as_deref(), uid).await?;
        if require_active && read(&session).await != State::Active {
            return None;
        }
        let (_, path) = session
            .get_property::<(u32, OwnedObjectPath)>("User")
            .await
            .ok()?;
        let user = zbus::Proxy::new(connection, SERVICE, path, "org.freedesktop.login1.User")
            .await
            .ok()?;
        let name = user.get_property::<String>("Name").await.ok()?;
        (!name.is_empty() && !name.contains(':')).then_some(name)
    };
    tokio::time::timeout(Duration::from_secs(3), active_account)
        .await
        .ok()?
}

/// Follows the resolved session until it changes; `Ok(false)` when none resolves.
async fn follow(
    connection: &Connection,
    hint: Option<&str>,
    uid: u32,
    output: &mut mpsc::Sender<State>,
) -> Result<bool, zbus::Error> {
    let Some(proxy) = tokio::time::timeout(Duration::from_secs(3), session(connection, hint, uid))
        .await
        .ok()
        .flatten()
    else {
        return Ok(false);
    };
    let signal = || MatchRule::builder().msg_type(zbus::message::Type::Signal);
    let properties = signal()
        .sender(SERVICE)?
        .path(proxy.path().clone())?
        .interface("org.freedesktop.DBus.Properties")?
        .member("PropertiesChanged")?
        .build();
    let owners = signal()
        .sender("org.freedesktop.DBus")?
        .interface("org.freedesktop.DBus")?
        .member("NameOwnerChanged")?
        .add_arg(SERVICE)?
        .build();
    let removed = signal()
        .sender(SERVICE)?
        .interface("org.freedesktop.login1.Manager")?
        .member("SessionRemoved")?
        .build();
    let properties = MessageStream::for_match_rule(properties, connection, Some(8)).await?;
    let owners = MessageStream::for_match_rule(owners, connection, Some(8)).await?;
    let removed = MessageStream::for_match_rule(removed, connection, Some(8)).await?;
    let mut events =
        iced::futures::stream::select(iced::futures::stream::select(properties, owners), removed);
    let mut last = read(&proxy).await;
    if output.send(last).await.is_err() {
        return Ok(true);
    }
    while let Some(event) = events.next().await {
        let event = event?;
        if event
            .header()
            .member()
            .is_some_and(|member| member.as_str() == "NameOwnerChanged")
        {
            let _ = output.send(State::Unknown).await;
            return Ok(true);
        }
        if event
            .header()
            .member()
            .is_some_and(|member| member.as_str() == "SessionRemoved")
        {
            if event
                .body()
                .deserialize::<(String, OwnedObjectPath)>()
                .is_ok_and(|(_, path)| path.as_str() == proxy.path().as_str())
            {
                let _ = output.send(State::Unknown).await;
                return Ok(true);
            }
            continue;
        }
        let Ok((interface, changes, invalidated)) = event.body().deserialize::<(
            String,
            std::collections::HashMap<String, OwnedValue>,
            Vec<String>,
        )>() else {
            continue;
        };
        if interface == INTERFACE
            && ["User", "Seat", "Type", "Remote"]
                .iter()
                .any(|key| changes.contains_key(*key) || invalidated.iter().any(|name| name == key))
        {
            let _ = output.send(State::Unknown).await;
            return Ok(true);
        }
        if interface != INTERFACE
            || (!["Active", "LockedHint"].iter().any(|key| {
                changes.contains_key(*key) || invalidated.iter().any(|property| property == key)
            }))
        {
            continue;
        }
        let now = read(&proxy).await;
        if now != last {
            last = now;
            if output.send(now).await.is_err() {
                return Ok(true);
            }
        }
    }
    Ok(true)
}

pub fn subscription() -> iced::Subscription<State> {
    iced::Subscription::run(stream)
}

/// Observe the current local login; loss of logind publishes `Unknown`.
pub fn stream() -> impl iced::futures::Stream<Item = State> {
    let hint = hint();
    changes(iced::stream::channel(
        4,
        async move |mut output: mpsc::Sender<State>| {
            let mut failures = 0;
            loop {
                let resolved = match Connection::system().await {
                    Ok(connection) => follow(
                        &connection,
                        hint.as_deref(),
                        rustix::process::geteuid().as_raw(),
                        &mut output,
                    )
                    .await
                    .unwrap_or(true),
                    Err(_) => false,
                };
                if output.send(State::Unknown).await.is_err() {
                    return;
                }
                failures = if resolved { 0 } else { failures + 1 };
                tokio::time::sleep(retry_delay(failures)).await;
            }
        },
    ))
}

// Sessions that never resolve, such as a nested preview, back off to 30 s.
fn retry_delay(failures: u32) -> Duration {
    Duration::from_secs(5 << failures.saturating_sub(1).min(3)).min(Duration::from_secs(30))
}

// Consumers redraw on every state, so retries that find nothing new are dropped.
fn changes(
    states: impl iced::futures::Stream<Item = State>,
) -> impl iced::futures::Stream<Item = State> {
    states
        .scan(None, |last, state| {
            let fresh = *last != Some(state);
            *last = Some(state);
            std::future::ready(Some(fresh.then_some(state)))
        })
        .filter_map(std::future::ready)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    };

    const ROOT: &str = "/org/freedesktop/login1";
    const SESSION: &str = "/org/freedesktop/login1/session/test";
    const USER: &str = "/org/freedesktop/login1/user/test";

    struct Manager;
    #[zbus::interface(name = "org.freedesktop.login1.Manager")]
    impl Manager {
        fn get_session(&self, _id: &str) -> OwnedObjectPath {
            OwnedObjectPath::try_from(SESSION).unwrap()
        }

        #[zbus(name = "GetSessionByPID")]
        fn get_session_by_pid(&self, _pid: u32) -> OwnedObjectPath {
            OwnedObjectPath::try_from(SESSION).unwrap()
        }
    }

    struct Session(Arc<AtomicU8>);
    #[zbus::interface(name = "org.freedesktop.login1.Session")]
    impl Session {
        #[zbus(property)]
        fn user(&self) -> (u32, OwnedObjectPath) {
            let uid = rustix::process::geteuid().as_raw();
            (
                if self.0.load(Ordering::Relaxed) == 3 {
                    uid ^ 1
                } else {
                    uid
                },
                OwnedObjectPath::try_from(USER).unwrap(),
            )
        }

        #[zbus(property)]
        fn seat(&self) -> (String, OwnedObjectPath) {
            ("seat0".into(), OwnedObjectPath::try_from("/seat").unwrap())
        }

        #[zbus(property, name = "Type")]
        fn kind(&self) -> &str {
            "wayland"
        }

        #[zbus(property)]
        fn remote(&self) -> bool {
            false
        }

        #[zbus(property)]
        fn active(&self) -> bool {
            self.0.load(Ordering::Relaxed) != 1
        }

        #[zbus(property)]
        fn locked_hint(&self) -> bool {
            self.0.load(Ordering::Relaxed) == 2
        }
    }

    struct User;
    #[zbus::interface(name = "org.freedesktop.login1.User")]
    impl User {
        #[zbus(property)]
        fn name(&self) -> &str {
            "current-user"
        }
    }

    #[tokio::test]
    async fn repeated_states_are_published_once() {
        use State::*;
        let states = changes(iced::futures::stream::iter([
            Unknown, Unknown, Active, Active, Locked, Unknown, Unknown, Active,
        ]))
        .collect::<Vec<_>>()
        .await;
        assert_eq!(states, [Unknown, Active, Locked, Unknown, Active]);
        let delays = (0..6).map(|n| retry_delay(n).as_secs()).collect::<Vec<_>>();
        assert_eq!(delays, [5, 5, 10, 20, 30, 30]);
    }

    #[tokio::test]
    async fn network_changes_require_the_accounts_active_unlocked_session() {
        let bus = crate::test_bus::Bus::start();
        let server = bus.serve(SERVICE, ROOT, Manager).await;
        let state = Arc::new(AtomicU8::new(0));
        server
            .object_server()
            .at(SESSION, Session(Arc::clone(&state)))
            .await
            .unwrap();
        server.object_server().at(USER, User).await.unwrap();
        let client = bus.client().await;
        assert_eq!(
            local_account(&client, true).await.as_deref(),
            Some("current-user")
        );
        for state_code in [1, 2, 3] {
            state.store(state_code, Ordering::Relaxed);
            assert_eq!(
                local_account(&client, true).await,
                None,
                "state {state_code}"
            );
        }
    }
}
