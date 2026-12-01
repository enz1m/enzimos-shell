//! Online provider API keys in the user's keyring (Secret Service).
//!
//! The AI gateway reads a provider's key from the item with the attributes
//! `xdg:schema = org.enzimos.AIProvider` and `provider = <name>` when the
//! provider has `"credential_keyring": true`. Keys never go into a file.

use crate::i18n::tr;
use iced::futures::StreamExt;
use std::collections::HashMap;
use std::time::Duration;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value as Variant};

/// The Secret Service schema the gateway looks provider keys up by.
pub const SCHEMA: &str = "org.enzimos.AIProvider";

const SERVICE: &str = "org.freedesktop.secrets";

fn unavailable() -> String {
    tr("ai-keyring-unavailable").to_owned()
}

async fn proxy<'a>(
    connection: &zbus::Connection,
    path: impl TryInto<ObjectPath<'a>, Error = zbus::zvariant::Error>,
    interface: &'a str,
) -> Result<zbus::Proxy<'a>, String> {
    let path = path.try_into().map_err(|_| unavailable())?;
    zbus::Proxy::new(connection, SERVICE, path, interface)
        .await
        .map_err(|_| unavailable())
}

// The keyring shows its own unlock prompt; this waits for the answer.
async fn prompt(
    connection: &zbus::Connection,
    path: &OwnedObjectPath,
) -> Result<OwnedValue, String> {
    let prompt = proxy(connection, path.as_str(), "org.freedesktop.Secret.Prompt").await?;
    let mut completed = prompt
        .receive_signal("Completed")
        .await
        .map_err(|_| unavailable())?;
    prompt
        .call::<_, _, ()>("Prompt", &("",))
        .await
        .map_err(|_| unavailable())?;
    let message = tokio::time::timeout(Duration::from_secs(300), completed.next())
        .await
        .ok()
        .flatten()
        .ok_or_else(|| tr("ai-keyring-locked").to_owned())?;
    let (dismissed, result): (bool, OwnedValue) =
        message.body().deserialize().map_err(|_| unavailable())?;
    if dismissed {
        Err(tr("ai-keyring-locked").to_owned())
    } else {
        Ok(result)
    }
}

fn attributes(provider: &str) -> HashMap<&str, &str> {
    HashMap::from([("xdg:schema", SCHEMA), ("provider", provider)])
}

/// Saves `key` for `provider` in the default keyring, replacing an earlier
/// one. A locked keyring asks to be unlocked.
pub async fn store(provider: &str, key: &str) -> Result<(), String> {
    let connection = zbus::Connection::session()
        .await
        .map_err(|_| unavailable())?;
    let service = proxy(
        &connection,
        "/org/freedesktop/secrets",
        "org.freedesktop.Secret.Service",
    )
    .await?;
    let (_, session): (OwnedValue, OwnedObjectPath) = service
        .call("OpenSession", &("plain", Variant::from("")))
        .await
        .map_err(|_| unavailable())?;
    let collection: OwnedObjectPath = service
        .call("ReadAlias", &("default",))
        .await
        .map_err(|_| unavailable())?;
    if collection.as_str() == "/" {
        return Err(tr("ai-keyring-missing").to_owned());
    }
    let (_, locked): (Vec<OwnedObjectPath>, OwnedObjectPath) = service
        .call("Unlock", &(vec![collection.clone()],))
        .await
        .map_err(|_| unavailable())?;
    if locked.as_str() != "/" {
        prompt(&connection, &locked).await?;
    }
    let label = format!("enzimOS AI provider: {provider}");
    let properties: HashMap<&str, Variant<'_>> = HashMap::from([
        (
            "org.freedesktop.Secret.Item.Label",
            Variant::from(label.as_str()),
        ),
        (
            "org.freedesktop.Secret.Item.Attributes",
            Variant::from(attributes(provider)),
        ),
    ]);
    let secret = (
        session.clone(),
        Vec::<u8>::new(),
        key.as_bytes().to_vec(),
        "text/plain",
    );
    let collection_proxy = proxy(
        &connection,
        collection.as_str(),
        "org.freedesktop.Secret.Collection",
    )
    .await?;
    let (_, created_prompt): (OwnedObjectPath, OwnedObjectPath) = collection_proxy
        .call("CreateItem", &(properties, secret, true))
        .await
        .map_err(|_| unavailable())?;
    if created_prompt.as_str() != "/" {
        prompt(&connection, &created_prompt).await?;
    }
    if let Ok(session) = proxy(
        &connection,
        session.as_str(),
        "org.freedesktop.Secret.Session",
    )
    .await
    {
        let _ = session.call::<_, _, ()>("Close", &()).await;
    }
    Ok(())
}

/// Removes every key saved for `provider`. Missing keys are not an error.
pub async fn forget(provider: &str) -> Result<(), String> {
    let connection = zbus::Connection::session()
        .await
        .map_err(|_| unavailable())?;
    let service = proxy(
        &connection,
        "/org/freedesktop/secrets",
        "org.freedesktop.Secret.Service",
    )
    .await?;
    let (unlocked, locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) = service
        .call("SearchItems", &(attributes(provider),))
        .await
        .map_err(|_| unavailable())?;
    for item in unlocked.iter().chain(&locked) {
        let item = proxy(&connection, item.as_str(), "org.freedesktop.Secret.Item").await?;
        let deleted: OwnedObjectPath = item.call("Delete", &()).await.map_err(|_| unavailable())?;
        if deleted.as_str() != "/" {
            prompt(&connection, &deleted).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    /// Needs an unlocked Secret Service on the session bus; the keyring
    /// fixture runs it in a private test session with `--ignored`.
    #[test]
    #[ignore = "needs a private session with an unlocked keyring"]
    fn stores_replaces_and_forgets_a_provider_key() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime for the keyring calls");
        let lookup = || {
            let output = std::process::Command::new("secret-tool")
                .args(["lookup", "xdg:schema", super::SCHEMA, "provider", "fixture"])
                .output()
                .expect("secret-tool runs");
            String::from_utf8_lossy(&output.stdout).into_owned()
        };
        runtime
            .block_on(super::store("fixture", "sk-first"))
            .expect("the key is stored");
        runtime
            .block_on(super::store("fixture", "sk-second"))
            .expect("the key is replaced");
        assert_eq!(lookup(), "sk-second", "one item, holding the newest key");
        runtime
            .block_on(super::forget("fixture"))
            .expect("the key is removed");
        assert_eq!(lookup(), "", "nothing is left in the keyring");
    }
}
