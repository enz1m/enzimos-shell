//! Reuses D-Bus connections so periodic reads share authentication and bus registration.

use std::time::Duration;
use tokio::sync::Mutex;
use tokio::time::Instant;

pub const READ: Duration = Duration::from_secs(3);

pub async fn bounded<T>(work: impl std::future::Future<Output = T>) -> Option<T> {
    tokio::time::timeout(READ, work).await.ok()
}

type Cache = Mutex<Option<Result<zbus::Connection, Instant>>>;

async fn connect(cache: &Cache, system: bool) -> Option<zbus::Connection> {
    let mut entry = bounded(cache.lock()).await?;
    match entry.as_ref() {
        // Only the handle currently held under this lock can be evicted.
        Some(Ok(connection)) if !connection.is_closed() => return Some(connection.clone()),
        Some(Err(retry)) if Instant::now() < *retry => return None,
        _ => {}
    }
    let connection = bounded(async {
        let builder = if system {
            zbus::connection::Builder::system()
        } else {
            zbus::connection::Builder::session()
        };
        builder
            .ok()?
            .method_timeout(Duration::from_secs(25))
            .build()
            .await
            .ok()
    })
    .await
    .flatten();
    *entry = Some(connection.clone().ok_or_else(|| Instant::now() + READ));
    connection
}

#[cfg(test)]
#[tokio::test]
async fn reconnect_after_daemon_exit() {
    let bus = crate::test_bus::Bus::start();
    let first = bus.client().await;
    let cache = Mutex::new(Some(Ok(first.clone())));
    drop(bus);
    bounded(first.closed()).await.unwrap();
    let next = connect(&cache, false).await.unwrap();
    assert!(!next.is_closed());
    assert!(
        zbus::fdo::DBusProxy::new(&next)
            .await
            .unwrap()
            .list_names()
            .await
            .is_ok()
    );
}

pub async fn system() -> Option<zbus::Connection> {
    static SYSTEM: Cache = Mutex::const_new(None);
    connect(&SYSTEM, true).await
}

pub async fn session() -> Option<zbus::Connection> {
    static SESSION: Cache = Mutex::const_new(None);
    connect(&SESSION, false).await
}
