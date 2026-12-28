//! Keep the session bus names, inhibition, scanner and print tokens in the
//! service. A private peer connection carries only live dialog requests and
//! their replies (including the scanner's file descriptors).
use super::*;
use serde::{Deserialize, Serialize};
use std::{
    os::{
        fd::OwnedFd,
        unix::{
            ffi::{OsStrExt, OsStringExt},
            net::UnixStream,
        },
    },
    process::Stdio,
    time::Duration,
};
use zbus::zvariant::OwnedFd as Descriptor;

static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub(super) fn busy() -> bool {
    BUSY.load(std::sync::atomic::Ordering::Acquire)
}

const IDLE: Duration = Duration::from_secs(30);
const ENDPOINT: &str = "/dev/enzim/PortalRenderer";
const INTERFACE: &str = "dev.enzim.PortalRenderer";

#[derive(Serialize, Deserialize)]
enum Display {
    Files(Request),
    Access(AccessRequest),
    Print(print_portal::DialogRequest),
    Dialog(PortalDialog),
    Scan(String, Option<String>),
    Choices(u64, Vec<ApplicationChoice>),
    Close(u64),
    Appearance(bool),
}

enum Pending {
    Files(oneshot::Sender<Outcome>),
    Access(oneshot::Sender<AccessAnswer>),
    Print(oneshot::Sender<print_portal::DialogAnswer>),
    Dialog(oneshot::Sender<PortalDialogAnswer>),
    Scan(Option<oneshot::Sender<scan::Answer>>),
}

impl Pending {
    fn resolve(self, bytes: &[u8], fds: Vec<Descriptor>) {
        macro_rules! complete {
            ($tx:expr) => {
                if let Ok(answer) = serde_json::from_slice(bytes) {
                    let _ = $tx.send(answer);
                }
            };
        }
        match self {
            Self::Files(tx) => complete!(tx),
            Self::Access(tx) => complete!(tx),
            Self::Print(tx) => complete!(tx),
            Self::Dialog(tx) => complete!(tx),
            Self::Scan(Some(tx)) => {
                if let Ok(name) = serde_json::from_slice(bytes) {
                    let _ = tx.send((name, fds));
                }
            }
            Self::Scan(None) => {}
        }
    }
}

fn split(event: Event) -> (Display, Option<Pending>) {
    match event {
        Event::Begin(req, tx) => (Display::Files(req), Some(Pending::Files(tx))),
        Event::Access(req, tx) => (Display::Access(req), Some(Pending::Access(tx))),
        Event::Print(req, tx) => (Display::Print(req), Some(Pending::Print(tx))),
        Event::Dialog(req, tx) => (Display::Dialog(req), Some(Pending::Dialog(tx))),
        Event::Scan(preferred, reply, _) => {
            let (caller, tx) = reply.unzip();
            (Display::Scan(preferred, caller), Some(Pending::Scan(tx)))
        }
        Event::AppChoicesChanged(id, choices) => (Display::Choices(id, choices), None),
        Event::Close(id) => (Display::Close(id), None),
        Event::Appearance { light } => (Display::Appearance(light), None),
    }
}

type Packet = (u64, Vec<u8>);
type Answer = (u64, Vec<u8>, Vec<Descriptor>);
struct Bridge {
    queue: tokio::sync::Mutex<mpsc::UnboundedReceiver<Packet>>,
    replies: mpsc::UnboundedSender<Answer>,
}

#[zbus::interface(name = "dev.enzim.PortalRenderer")]
impl Bridge {
    async fn next(&self) -> zbus::fdo::Result<Packet> {
        self.queue
            .lock()
            .await
            .recv()
            .await
            .ok_or_else(|| zbus::fdo::Error::Failed("Renderer stopped".into()))
    }
    fn answer(&self, serial: u64, bytes: Vec<u8>, fds: Vec<Descriptor>) {
        let _ = self.replies.send((serial, bytes, fds));
    }
}

struct Renderer {
    child: tokio::process::Child,
    _connection: zbus::Connection,
    queue: mpsc::UnboundedSender<Packet>,
    replies: mpsc::UnboundedReceiver<Answer>,
    pending: HashMap<u64, Pending>,
}

impl Renderer {
    fn obsolete(&self) -> bool {
        use std::os::unix::fs::MetadataExt;
        let Some(pid) = self.child.id() else {
            return true;
        };
        let Ok(current) =
            crate::dialog_process::installed("enzimos-portal").and_then(std::fs::metadata)
        else {
            return false;
        };
        std::fs::metadata(format!("/proc/{pid}/exe"))
            .is_ok_and(|running| (running.dev(), running.ino()) != (current.dev(), current.ino()))
    }

    async fn drain(mut self) {
        while !self.pending.is_empty() {
            tokio::select! {
                _=self.child.wait()=>return,
                reply=self.replies.recv()=>{
                    let Some((id,data,fds))=reply else {break};
                    if let Some(tx)=self.pending.remove(&id){tx.resolve(&data,fds);}
                }
            }
        }
        let _ = self.child.kill().await;
    }

    async fn start(display: Option<&str>) -> Result<Self, Box<dyn std::error::Error>> {
        let (parent, child) = UnixStream::pair()?;
        parent.set_nonblocking(true)?;
        let mut command =
            tokio::process::Command::new(crate::dialog_process::installed("enzimos-portal")?);
        if let Some(display) = display {
            command.env("WAYLAND_DISPLAY", display);
        }
        let child = command
            .arg("--dialog")
            .stdin(Stdio::from(OwnedFd::from(child)))
            .kill_on_drop(true)
            .spawn()?;
        let (queue, rx) = mpsc::unbounded_channel();
        let (tx, replies) = mpsc::unbounded_channel();
        let builder =
            zbus::connection::Builder::unix_stream(tokio::net::UnixStream::from_std(parent)?)
                .server(zbus::Guid::generate())?
                .p2p()
                .serve_at(
                    ENDPOINT,
                    Bridge {
                        queue: rx.into(),
                        replies: tx,
                    },
                )?;
        let connection = tokio::time::timeout(Duration::from_secs(10), builder.build()).await??;
        Ok(Self {
            child,
            _connection: connection,
            queue,
            replies,
            pending: HashMap::new(),
        })
    }
}

// A Request.Close may beat the first UI event after publication on the bus.
// Keep these IDs outside the renderer so cancellation survives an idle exit.
#[derive(Default)]
struct Withdrawn(std::collections::HashSet<u64>);

impl Withdrawn {
    fn discard(&mut self, display: &Display) -> bool {
        match display {
            Display::Close(id) => {
                if self.0.len() >= 256
                    && let Some(first) = self.0.iter().min().copied()
                {
                    self.0.remove(&first);
                }

                self.0.insert(*id);
                false
            }
            Display::Files(request) => self.0.remove(&request.id),
            Display::Access(request) => self.0.remove(&request.id),
            Display::Print(request) => self.0.remove(&request.id),
            Display::Dialog(request) => self.0.remove(&request.id),
            _ => false,
        }
    }
}

async fn render(mut incoming: mpsc::UnboundedReceiver<Event>) {
    let mut withdrawn = Withdrawn::default();
    let mut serial = 0u64;
    let mut renderer: Option<Renderer> = None;
    let mut draining = tokio::task::JoinSet::new();
    let mut old_queues = Vec::<mpsc::WeakUnboundedSender<Packet>>::new();
    let mut idle = tokio::time::Instant::now();
    loop {
        BUSY.store(
            renderer.is_some() || !draining.is_empty(),
            std::sync::atomic::Ordering::Release,
        );
        let event = if let Some(active) = renderer.as_mut() {
            tokio::select! {
                biased;
                _=draining.join_next(),if !draining.is_empty()=>continue,
                _=active.child.wait()=>{renderer=None;continue}
                reply=active.replies.recv()=>{
                    let Some((id,data,fds))=reply else {renderer=None;continue};
                    if let Some(tx)=active.pending.remove(&id){tx.resolve(&data,fds);}
                    idle=tokio::time::Instant::now()+IDLE;
                    continue
                }
                event=incoming.recv()=>event,
                ()=tokio::time::sleep_until(idle),if active.pending.is_empty()=>{
                    // Reap here, even when there will never be another spawn.
                    let _=active.child.kill().await;
                    renderer=None;
                    continue
                }
            }
        } else {
            tokio::select! {
                _=draining.join_next(),if !draining.is_empty()=>continue,
                event=incoming.recv()=>event,
            }
        };
        let Some(event) = event else { return };
        let (display, pending) = split(event);
        if withdrawn.discard(&display) {
            continue;
        }
        let Ok(data) = serde_json::to_vec(&display) else {
            continue;
        };
        BUSY.store(true, std::sync::atomic::Ordering::Release);
        if let Display::Files(request) = &display
            && let Some(phone) = phone_display::showing(&request.parent).await
        {
            match Renderer::start(Some(&phone)).await {
                Ok(mut child) => {
                    child.pending.extend(pending.map(|tx| (0, tx)));
                    if child.queue.send((0, data)).is_ok() {
                        old_queues.push(child.queue.downgrade());
                        draining.spawn(child.drain());
                    }
                }
                Err(error) => eprintln!("enzimos-portal: could not start renderer: {error}"),
            }
            continue;
        }
        if pending.is_none() {
            // Close, theme and choice updates must also reach existing windows.
            old_queues.retain(|queue| {
                queue
                    .upgrade()
                    .is_some_and(|tx| tx.send((0, data.clone())).is_ok())
            });
            if renderer.is_none() {
                continue;
            }
        } else if renderer.as_ref().is_some_and(Renderer::obsolete)
            && let Some(old) = renderer.take()
        {
            old_queues.push(old.queue.downgrade());
            draining.spawn(old.drain());
        }
        if renderer.is_none() {
            match Renderer::start(None).await {
                Ok(child) => renderer = Some(child),
                Err(error) => {
                    eprintln!("enzimos-portal: could not start renderer: {error}");
                    continue;
                }
            }
        }
        let Some(active) = renderer.as_mut() else {
            continue;
        };
        serial += 1;
        if let Some(tx) = pending {
            active.pending.insert(serial, tx);
        }
        if active.queue.send((serial, data)).is_err() {
            renderer = None;
        }
    }
}

pub fn serve() -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async {
        let (events, rx) = mpsc::unbounded_channel();
        tokio::select! {
            result=super::run(events)=>result,
            ()=render(rx)=>Err("Portal event stream closed".into()),
        }
    })
}

fn receive(display: Display, id: u64, answers: mpsc::UnboundedSender<Answer>) -> Event {
    macro_rules! channel {
        () => {{
            let (tx, rx) = oneshot::channel();
            tokio::spawn(async move {
                let data = rx
                    .await
                    .ok()
                    .and_then(|value| serde_json::to_vec(&value).ok())
                    .unwrap_or_default();
                let _ = answers.send((id, data, vec![]));
            });
            tx
        }};
    }
    match display {
        Display::Files(req) => Event::Begin(req, channel!()),
        Display::Access(req) => Event::Access(req, channel!()),
        Display::Print(req) => Event::Print(req, channel!()),
        Display::Dialog(req) => Event::Dialog(req, channel!()),
        Display::Scan(preferred, Some(caller)) => {
            let (tx, rx) = oneshot::channel::<scan::Answer>();
            tokio::spawn(async move {
                let (name, fds) = rx.await.unwrap_or_default();
                let _ = answers.send((id, serde_json::to_vec(&name).unwrap_or_default(), fds));
            });
            Event::Scan(preferred, Some((caller, tx)), None)
        }
        Display::Scan(preferred, None) => Event::Scan(preferred, None, Some(channel!())),
        Display::Choices(id, choices) => Event::AppChoicesChanged(id, choices),
        Display::Appearance(light) => Event::Appearance { light },
        Display::Close(id) => Event::Close(id),
    }
}

pub fn prepare() -> std::io::Result<()> {
    crate::dialog_process::prepare_channel("enzimos-portal")
}

pub async fn connect(events: mpsc::UnboundedSender<Event>) -> zbus::Result<()> {
    let socket = crate::dialog_process::take_socket()?;
    let connection = zbus::connection::Builder::unix_stream(socket)
        .p2p()
        .build()
        .await?;
    let (answers, mut rx) = mpsc::unbounded_channel();
    let read = async {
        loop {
            let message = connection
                .call_method(None::<&str>, ENDPOINT, Some(INTERFACE), "Next", &())
                .await?;
            let (id, bytes): Packet = message.body().deserialize()?;
            let display = serde_json::from_slice(&bytes)
                .map_err(|_| zbus::Error::Failure("Invalid request".into()))?;
            if events.send(receive(display, id, answers.clone())).is_err() {
                return Ok(());
            }
        }
    };
    let write = async {
        while let Some(answer) = rx.recv().await {
            connection
                .call_method(None::<&str>, ENDPOINT, Some(INTERFACE), "Answer", &answer)
                .await?;
        }
        Ok(())
    };
    tokio::select! { result=read=>result,result=write=>result }
}

// File chooser paths can contain arbitrary Unix bytes.
pub(super) mod optional_path {
    use super::*;
    #[expect(
        clippy::ref_option,
        reason = "Serde passes a reference to the complete field"
    )]
    pub(crate) fn serialize<S: serde::Serializer>(
        path: &Option<PathBuf>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        path.as_ref().map(|p| p.as_os_str().as_bytes()).serialize(s)
    }
    pub(crate) fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Option<PathBuf>, D::Error> {
        Ok(Option::<Vec<u8>>::deserialize(d)?.map(|b| std::ffi::OsString::from_vec(b).into()))
    }
}
pub(super) mod paths {
    use super::*;
    pub(crate) fn serialize<S: serde::Serializer>(
        paths: &[PathBuf],
        s: S,
    ) -> Result<S::Ok, S::Error> {
        s.collect_seq(paths.iter().map(|p| p.as_os_str().as_bytes()))
    }
    pub(crate) fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<PathBuf>, D::Error> {
        Ok(Vec::<Vec<u8>>::deserialize(d)?
            .into_iter()
            .map(|b| std::ffi::OsString::from_vec(b).into())
            .collect())
    }
}
pub(super) mod icon {
    use super::*;
    use iced::widget::image::Handle;
    pub(crate) fn serialize<S: serde::Serializer>(
        handle: &Handle,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        let Handle::Rgba {
            width,
            height,
            pixels,
            ..
        } = handle
        else {
            return Err(serde::ser::Error::custom("Expected normalized icon"));
        };
        (width, height, pixels.as_ref()).serialize(s)
    }
    pub(crate) fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Handle, D::Error> {
        let (w, h, bytes) = <(u32, u32, Vec<u8>)>::deserialize(d)?;
        if w > 512 || h > 512 || bytes.len() != (w * h * 4) as usize {
            return Err(serde::de::Error::custom("Invalid icon"));
        }
        Ok(Handle::from_rgba(w, h, bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn renderer_round_trip_preserves_unix_paths_and_dismissal() {
        let path = PathBuf::from(std::ffi::OsString::from_vec(vec![b'/', 0xff]));
        let mut request = Request::parse(9, Kind::Save, "test", "Save", &HashMap::new());
        request.current_file = Some(path.clone());
        for dismiss in [false, true] {
            let (tx, rx) = oneshot::channel();
            let (display, pending) = split(Event::Begin(request.clone(), tx));
            let (out, mut input) = mpsc::unbounded_channel();
            let bytes = serde_json::to_vec(&display).unwrap();
            let Event::Begin(req, answer) =
                receive(serde_json::from_slice(&bytes).unwrap(), 1, out)
            else {
                panic!()
            };
            assert_eq!(req, request);
            let chosen = Outcome::Chosen {
                replace: false,
                paths: vec![path.clone()],
                filter: None,
                choices: vec![],
            };
            if dismiss {
                drop(answer);
            } else {
                answer.send(chosen.clone()).unwrap();
            }
            let (serial, bytes, fds) = input.recv().await.unwrap();
            assert_eq!(serial, 1);
            pending.unwrap().resolve(&bytes, fds);
            if dismiss {
                assert!(rx.await.is_err());
            } else {
                assert_eq!(rx.await.unwrap(), chosen);
            }
        }
    }

    #[tokio::test]
    async fn scanner_holds_renderer_and_returns_descriptors() {
        let (out, mut input) = mpsc::unbounded_channel();
        let event = receive(Display::Scan(String::new(), None), 1, out.clone());
        assert!(input.try_recv().is_err());
        drop(event);
        assert_eq!(input.recv().await.unwrap().0, 1);
        let (tx, rx) = oneshot::channel();
        let (display, pending) = split(Event::Scan(String::new(), Some(("test".into(), tx)), None));
        let Event::Scan(_, Some((_, answer)), _) = receive(display, 2, out) else {
            panic!()
        };
        let fd = OwnedFd::from(std::fs::File::open("/dev/null").unwrap());
        answer.send(("page".into(), vec![fd.into()])).unwrap();
        let (_, bytes, fds) = input.recv().await.unwrap();
        pending.unwrap().resolve(&bytes, fds);
        let (name, fds) = rx.await.unwrap();
        assert_eq!(name, "page");
        assert_eq!(fds.len(), 1);
    }
}
