use super::Store;
use std::time::Duration;
use zbus::{Connection, Proxy, zvariant::OwnedObjectPath};

/// AccountsService interface holding the selected connector for a local account.
pub const LOGIN_DISPLAY_INTERFACE: &str = "dev.enzim.LoginDisplay";

/// Copies the persisted primary-display choice to the signed-in account's login metadata.
pub async fn publish_login_display(store: Store) -> Result<(), String> {
    static PUBLICATION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _publication = PUBLICATION.lock().await;
    let settings = tokio::task::spawn_blocking(move || store.load())
        .await
        .map_err(|error| error.to_string())??;
    let preferred = settings.primary_display.unwrap_or_default();
    let corners = u32::from(settings.compositor.rounded_screen_corners)
        | (u32::from(settings.compositor.external_screen_corners) << 1);
    const SERVICE: &str = "org.freedesktop.Accounts";
    tokio::time::timeout(Duration::from_secs(3), async {
        let connection = Connection::system().await?;
        let accounts =
            Proxy::new(&connection, SERVICE, "/org/freedesktop/Accounts", SERVICE).await?;
        let uid = i64::from(rustix::process::getuid().as_raw());
        let path: OwnedObjectPath = accounts.call("FindUserById", &(uid,)).await?;
        let profile = Proxy::new(&connection, SERVICE, path, LOGIN_DISPLAY_INTERFACE).await?;
        if profile
            .get_property::<String>("PrimaryDisplay")
            .await
            .as_ref()
            != Ok(&preferred)
        {
            profile
                .set_property("PrimaryDisplay", preferred.as_str())
                .await?;
        }
        if profile.get_property::<u32>("ScreenCorners").await.ok() != Some(corners) {
            profile.set_property("ScreenCorners", corners).await?;
        }
        Ok::<(), zbus::Error>(())
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())
}
