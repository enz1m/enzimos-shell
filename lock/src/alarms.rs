//! The alarm or timer that rings in the session, for the lock screen's card.

use enzimos_shell::alarms::{self, Ringing};

/// Reports what rings after every change until the session bus goes away for good. Blocking.
pub(crate) fn run(report: &dyn Fn(Option<Ringing>)) {
    use iced::futures::StreamExt;
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    runtime.block_on(async {
        let mut changes = std::pin::pin!(alarms::ringing());
        while let Some(ringing) = changes.next().await {
            report(ringing);
        }
    });
}
