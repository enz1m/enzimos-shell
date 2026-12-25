//! Finds the display of an app that runs on a phone's screen.
use std::{os::unix::net::UnixStream, path::Path, time::Duration};
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    globals::{GlobalListContents, registry_queue_init},
    protocol::wl_registry::{self, WlRegistry},
};
use wayland_protocols::xdg::foreign::zv2::client::{
    zxdg_imported_v2::{self, ZxdgImportedV2},
    zxdg_importer_v2::ZxdgImporterV2,
};

/// The display that exported this portal parent, when a phone shows it.
pub(super) async fn showing(parent: &str) -> Option<String> {
    let handle = parent
        .strip_prefix("wayland:")
        .filter(|handle| !handle.is_empty())?;
    let reply = crate::phone_link::command(crate::phone_link::Request::Sessions)
        .await
        .ok()?;
    for session in reply.0["sessions"].as_array()? {
        let Some(display) = session["display"].as_str() else {
            continue;
        };
        let (name, handle) = (display.to_owned(), handle.to_owned());
        let search = tokio::task::spawn_blocking(move || exports(&name, handle));
        if let Ok(Ok(Some(true))) = tokio::time::timeout(Duration::from_secs(1), search).await {
            return Some(display.to_owned());
        }
    }
    None
}

#[derive(Default)]
struct Import {
    unknown: bool,
}

// A handle means nothing outside the compositor that made it.
fn exports(display: &str, handle: String) -> Option<bool> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
    let socket = UnixStream::connect(Path::new(&runtime).join(display)).ok()?;
    let connection = Connection::from_socket(socket).ok()?;
    let (globals, mut queue) = registry_queue_init::<Import>(&connection).ok()?;
    let importer: ZxdgImporterV2 = globals.bind(&queue.handle(), 1..=1, ()).ok()?;
    let _imported = importer.import_toplevel(handle, &queue.handle(), ());
    let mut import = Import::default();
    queue.roundtrip(&mut import).ok()?;
    Some(!import.unknown)
}

impl Dispatch<ZxdgImportedV2, ()> for Import {
    fn event(
        state: &mut Self,
        _: &ZxdgImportedV2,
        event: zxdg_imported_v2::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(event, zxdg_imported_v2::Event::Destroyed) {
            state.unknown = true;
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Import {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

wayland_client::delegate_noop!(Import: ignore ZxdgImporterV2);
