//! Print requests served by the Shell's desktop portal.

#[path = "portal_print/cups.rs"]
mod cups;
#[path = "portal_print/options.rs"]
mod options;

pub use options::{Duplex, Orientation, Pages, Paper, Printer, Route, Selection};

use super::{Chooser, Event, PortalRequest, owned, text};
use std::collections::HashMap;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, oneshot};
use zbus::names::OwnedUniqueName;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

type Dict = HashMap<String, OwnedValue>;
type Response = (u32, Dict);

const TOKEN_TTL: Duration = Duration::from_secs(600);
const MAX_TOKENS: usize = 256;

/// Name of a memory file whose text must not stay with the printing service.
pub const PRIVATE_DOCUMENT: &str = "enzimos-private-document";

/// Private jobs that are still to be deleted.
static PRIVATE_JOBS: AtomicUsize = AtomicUsize::new(0);

fn private(document: &OwnedFd) -> bool {
    std::fs::read_link(format!("/proc/self/fd/{}", document.as_raw_fd())).is_ok_and(|name| {
        name.to_string_lossy()
            .strip_prefix("/memfd:")
            .is_some_and(|name| name.starts_with(PRIVATE_DOCUMENT))
    })
}

/// A print dialog and its starting settings.
#[derive(serde::Serialize, serde::Deserialize, Debug)]
pub struct DialogRequest {
    /// Identifier shared with Request.Close.
    pub id: u64,
    /// XDG portal parent window identifier.
    pub parent_window: String,
    /// Whether the dialog blocks interaction with its parent.
    pub modal: bool,
    /// App-supplied title.
    pub title: String,
    /// Label for the primary action.
    pub accept_label: Option<String>,
    /// Available queues, or a discovery failure.
    pub printers: Result<Vec<Printer>, String>,
    /// Selection initialized from the app's hints and the printer's defaults.
    pub selection: Option<Selection>,
    /// Whether the requesting app can render its current page.
    pub has_current_page: bool,
    /// Whether the requesting app can render selected pages.
    pub has_selected_pages: bool,
    /// Whether the document holds a secret, so the dialog says where a printer takes it.
    pub private: bool,
    /// Whether the app can still render the selected pages.
    pub preparing: bool,
}

/// Outcome of a Shell print dialog.
#[derive(serde::Serialize, serde::Deserialize, Debug)]
pub enum DialogAnswer {
    /// The user chose a printer and confirmed the settings.
    Chosen(Box<Selection>),
    /// No usable destination was available.
    Unavailable,
}

#[derive(PartialEq, Eq)]
struct Caller {
    sender: Option<OwnedUniqueName>,
    app: String,
    request_scope: String,
}

impl Caller {
    fn new(header: &zbus::message::Header<'_>, handle: &ObjectPath<'_>, app: &str) -> Self {
        Self {
            sender: header.sender().map(|name| name.to_owned().into()),
            app: app.to_owned(),
            // The frontend multiplexes all apps over one connection, including host apps with no ID.
            request_scope: handle
                .as_str()
                .rsplit_once('/')
                .map_or("", |(scope, _)| scope)
                .into(),
        }
    }
}

struct Prepared {
    caller: Caller,
    expires: Instant,
    selection: Selection,
}

#[derive(Default)]
struct Tokens(HashMap<u32, Prepared>);

impl Tokens {
    fn issue(
        &mut self,
        caller: Caller,
        selection: Selection,
        now: Instant,
    ) -> std::io::Result<u32> {
        self.0.retain(|_, prepared| prepared.expires > now);
        if self.0.len() == MAX_TOKENS
            && let Some(oldest) = self
                .0
                .iter()
                .min_by_key(|(_, prepared)| prepared.expires)
                .map(|(id, _)| *id)
        {
            self.0.remove(&oldest);
        }
        let mut random = std::fs::File::open("/dev/urandom")?;
        loop {
            let mut bytes = [0; 4];
            std::io::Read::read_exact(&mut random, &mut bytes)?;
            let token = u32::from_ne_bytes(bytes);
            if token != 0 && !self.0.contains_key(&token) {
                self.0.insert(
                    token,
                    Prepared {
                        caller,
                        expires: now + TOKEN_TTL,
                        selection,
                    },
                );
                return Ok(token);
            }
        }
    }

    fn take(&mut self, token: u32, caller: &Caller, now: Instant) -> Option<Selection> {
        self.0.retain(|_, prepared| prepared.expires > now);
        if self.0.get(&token)?.caller != *caller {
            return None;
        }
        self.0.remove(&token).map(|prepared| prepared.selection)
    }
}

pub(super) struct Print {
    chooser: Arc<Chooser>,
    tokens: Mutex<Tokens>,
}

impl Print {
    pub(super) fn busy(&self) -> bool {
        if PRIVATE_JOBS.load(Ordering::Relaxed) > 0 {
            return true;
        }
        let now = Instant::now();
        self.tokens
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0
            .values()
            .any(|token| token.expires > now)
    }

    pub(super) fn new(chooser: Arc<Chooser>) -> Self {
        Self {
            chooser,
            tokens: Mutex::default(),
        }
    }

    async fn request<F, Fut>(
        &self,
        server: &zbus::ObjectServer,
        sender: Option<&zbus::names::UniqueName<'_>>,
        handle: ObjectPath<'_>,
        run: F,
    ) -> Response
    where
        F: FnOnce(u64, Arc<Notify>) -> Fut,
        Fut: Future<Output = Response>,
    {
        let Some(sender) = sender else {
            return failure("Missing request sender.");
        };
        let id = self.chooser.next_id();
        let cancel = Arc::new(Notify::new());
        let handle: OwnedObjectPath = handle.into();
        match server
            .at(
                &handle,
                PortalRequest {
                    id,
                    owner: sender.to_owned().into(),
                    events: self.chooser.events.clone(),
                    cancel: Some(Arc::clone(&cancel)),
                },
            )
            .await
        {
            Ok(true) => {}
            Ok(false) => return failure("The print request is already open."),
            Err(error) => return failure(error),
        }
        let response = run(id, cancel).await;
        let _ = server.remove::<PortalRequest, _>(&handle).await;
        response
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "one print dialog request, passed on as it came"
    )]
    async fn ask(
        &self,
        id: u64,
        parent_window: &str,
        title: &str,
        hints: Option<(&Dict, &Dict)>,
        options: &Dict,
        private: bool,
        cancel: &Notify,
    ) -> Result<Selection, Response> {
        let (printers, selection);
        tokio::select! {
            biased;
            () = cancel.notified() => return Err(cancelled()),
            result = tokio::task::spawn_blocking(|| {
                crate::i18n::initialize();
                cups::printers()
            }) => {
                let mut queues = result.ok().and_then(Result::ok).unwrap_or_default();
                queues.push(Printer::pdf());
                printers = Ok(queues);
            }
        }
        let empty = Dict::new();
        let (settings, page_setup) = hints.unwrap_or((&empty, &empty));
        let has_current_page = super::flag(options, "has_current_page");
        let has_selected_pages = super::flag(options, "has_selected_pages");
        selection = printers.as_ref().ok().and_then(|printers| {
            Selection::from_hints(
                printers,
                settings,
                page_setup,
                has_current_page,
                has_selected_pages,
            )
        });
        let request = DialogRequest {
            id,
            parent_window: parent_window.chars().take(512).collect(),
            modal: options
                .get("modal")
                .and_then(|value| bool::try_from(value).ok())
                .unwrap_or(true),
            title: title.chars().take(200).collect(),
            accept_label: text(options, "accept_label").map(|label| {
                label
                    .replace("__", "\0")
                    .replace('_', "")
                    .replace('\0', "_")
                    .chars()
                    .take(48)
                    .collect()
            }),
            printers,
            selection,
            has_current_page,
            has_selected_pages,
            private,
            preparing: hints.is_some(),
        };
        let (reply, answer) = oneshot::channel();
        if self
            .chooser
            .events
            .send(Event::Print(request, reply))
            .is_err()
        {
            return Err(failure("The print dialog could not be opened."));
        }
        tokio::select! {
            biased;
            () = cancel.notified() => Err(cancelled()),
            answer = answer => match answer {
                Ok(DialogAnswer::Chosen(selection)) => Ok(*selection),
                Ok(DialogAnswer::Unavailable) => Err(failure("No printer is available.")),
                Err(_) => Err(cancelled()),
            },
        }
    }
}

fn save_pdf(document: OwnedFd, path: &std::path::Path, replace: bool) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind, Write};
    use std::os::unix::fs::FileExt;
    let input = std::fs::File::from(document);
    let meta = input.metadata()?;
    let mut header = [0; 5];
    if !meta.is_file() || input.read_exact_at(&mut header, 0).is_err() || &header != b"%PDF-" {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "Expected a PDF document",
        ));
    }
    let mut output =
        tempfile::NamedTempFile::new_in(path.parent().ok_or(ErrorKind::InvalidInput)?)?;
    let mut offset = 0;
    let mut buffer = [0; 16384];
    while offset < meta.len() {
        let count = (meta.len() - offset).min(buffer.len() as u64) as usize;
        input.read_exact_at(&mut buffer[..count], offset)?;
        output.write_all(&buffer[..count])?;
        offset += count as u64;
    }
    output.as_file().sync_all()?;
    if replace {
        output.persist(path)?;
    } else {
        output.persist_noclobber(path)?;
    }
    Ok(())
}

fn cancelled() -> Response {
    (1, Dict::new())
}

fn failure(error: impl std::fmt::Display) -> Response {
    let error = error.to_string();
    eprintln!("enzimos-portal: Print: {error}");
    (2, Dict::from([("error".into(), owned(Value::from(error)))]))
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Print")]
impl Print {
    #[allow(
        clippy::too_many_arguments,
        reason = "The arguments are defined by the portal D-Bus interface."
    )]
    #[zbus(out_args("response", "results"))]
    async fn prepare_print(
        &self,
        #[zbus(object_server)] server: &zbus::ObjectServer,
        #[zbus(header)] header: zbus::message::Header<'_>,
        handle: ObjectPath<'_>,
        app_id: &str,
        parent_window: &str,
        title: &str,
        settings: Dict,
        page_setup: Dict,
        options: Dict,
    ) -> Response {
        let caller = Caller::new(&header, &handle, app_id);
        self.request(server, header.sender(), handle, |id, cancel| async move {
            let selection = match self
                .ask(
                    id,
                    parent_window,
                    title,
                    Some((&settings, &page_setup)),
                    &options,
                    false,
                    &cancel,
                )
                .await
            {
                Ok(selection) => selection,
                Err(response) => return response,
            };
            let (settings, page_setup) = selection.vardicts();
            let tokens = self
                .tokens
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .issue(caller, selection, Instant::now());
            match tokens {
                Ok(token) => (
                    0,
                    Dict::from([
                        ("settings".into(), owned(Value::from(settings))),
                        ("page-setup".into(), owned(Value::from(page_setup))),
                        ("token".into(), token.into()),
                    ]),
                ),
                Err(error) => failure(error),
            }
        })
        .await
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "The arguments are defined by the portal D-Bus interface."
    )]
    #[zbus(out_args("response", "results"))]
    async fn print(
        &self,
        #[zbus(object_server)] server: &zbus::ObjectServer,
        #[zbus(header)] header: zbus::message::Header<'_>,
        handle: ObjectPath<'_>,
        app_id: &str,
        parent_window: &str,
        title: &str,
        fd: zbus::zvariant::OwnedFd,
        options: Dict,
    ) -> Response {
        let caller = Caller::new(&header, &handle, app_id);
        self.request(server, header.sender(), handle, |id, cancel| async move {
            let prepared = options
                .get("token")
                .and_then(|token| u32::try_from(token).ok())
                .and_then(|token| {
                    self.tokens
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .take(token, &caller, Instant::now())
                });
            let document: OwnedFd = fd.into();
            let private = private(&document);
            let (selection, prepared) = match prepared {
                Some(selection) => (selection, true),
                None => match self
                    .ask(id, parent_window, title, None, &options, private, &cancel)
                    .await
                {
                    Ok(selection) => (selection, false),
                    Err(response) => return response,
                },
            };
            let title: String = title
                .chars()
                .filter(|c| !c.is_control())
                .take(200)
                .collect();
            tokio::select! {
                biased;
                () = cancel.notified() => return cancelled(),
                () = std::future::ready(()) => {}
            }
            if selection.saves_pdf() {
                let mut request = super::Request::parse(
                    id,
                    super::Kind::Save,
                    app_id,
                    crate::i18n::tr("shell-print-save-pdf"),
                    &Dict::new(),
                );
                request.parent = parent_window.chars().take(512).collect();
                let name = title.replace(['/', '\\'], "-");
                let name = name.trim().trim_start_matches('.');
                let name = if name.is_empty() { "Document" } else { name };
                let mut name = name.chars().take(60).collect::<String>();
                if !name.to_ascii_lowercase().ends_with(".pdf") {
                    name.push_str(".pdf");
                }
                request.current_name = Some(name);
                request.filters.push(super::Filter {
                    name: "PDF".into(),
                    patterns: vec![super::Pattern::Glob("*.pdf".into())],
                });
                request.current_filter = Some(0);
                let (reply, answer) = oneshot::channel();
                if self
                    .chooser
                    .events
                    .send(Event::Begin(request, reply))
                    .is_err()
                {
                    return failure("The Save dialog could not be opened.");
                }
                let outcome = tokio::select! {
                    biased;
                    () = cancel.notified() => return cancelled(),
                    answer = answer => answer,
                };
                let Ok(super::Outcome::Chosen {
                    mut paths, replace, ..
                }) = outcome
                else {
                    return cancelled();
                };
                let Some(path) = paths.pop() else {
                    return cancelled();
                };
                return match tokio::task::spawn_blocking(move || save_pdf(document, &path, replace))
                    .await
                {
                    Ok(Ok(())) => (0, Dict::new()),
                    Ok(Err(error)) => failure(error),
                    Err(error) => failure(error),
                };
            }
            match tokio::task::spawn_blocking(move || {
                let job = cups::submit(&selection, &title, document, prepared)?;
                if private {
                    PRIVATE_JOBS.fetch_add(1, Ordering::Relaxed);
                    let queue = selection.queue().to_owned();
                    std::thread::spawn(move || {
                        cups::forget_when_printed(&queue, job);
                        PRIVATE_JOBS.fetch_sub(1, Ordering::Relaxed);
                    });
                }
                Ok::<_, String>(job)
            })
            .await
            {
                Ok(Ok(job)) => (0, Dict::from([("job-id".into(), job.into())])),
                Ok(Err(error)) => failure(error),
                Err(error) => failure(error),
            }
        })
        .await
    }
}

#[cfg(test)]
#[path = "portal_print/tests.rs"]
mod tests;
