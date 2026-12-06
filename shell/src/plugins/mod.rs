pub mod budget;
pub mod catalog;
pub mod discovery;
mod layout;
pub mod manifest;
pub mod notifications;
pub mod protocol;
pub mod service;
pub mod store;
pub mod theme;
pub mod view;
pub mod worker;

pub mod applications;

/// The notice for a plugin that stopped and was turned off: summary and body.
fn stopped_notice(name: &str) -> (String, String) {
    use crate::i18n::tr;
    // No-break spaces keep the path on one line when the notice body wraps.
    let page = format!(
        "{}\u{a0}›\u{a0}{}\u{a0}›\u{a0}{}",
        tr("shell-settings"),
        tr("shell-shell"),
        tr("shell-plugins")
    );
    (
        crate::tr!("shell-plugin-stopped-notice-title", "name" => name),
        crate::tr!("shell-plugin-stopped-notice-body", "page" => page),
    )
}

/// Tells the user that a stopped plugin was turned off and where to turn it back on.
pub async fn notify_stopped(name: String) -> Result<(), String> {
    let (summary, body) = stopped_notice(&name);
    crate::bus::bounded(crate::battery_warnings::post_notification(
        crate::i18n::tr("shell-plugins"),
        "puzzle",
        "x-enzui.plugin",
        summary,
        body,
        false,
    ))
    .await
    .unwrap_or_else(|| Err(crate::i18n::tr("shell-the-notification-was-not-accepted").into()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_stopped_plugin_notice_says_where_to_turn_it_back_on() {
        let (summary, body) = super::stopped_notice("Clipboard");
        assert!(summary.contains("Clipboard"), "{summary}");
        assert!(
            body.contains("Settings\u{a0}›\u{a0}Shell\u{a0}›\u{a0}Plugins"),
            "{body}"
        );
    }
}
