//! One private full-duplex channel per prompt. Only display data uses JSON.
//! The parent assigns the request ID, so a response cannot target another call.
use crate::dialog_launcher::Launcher;
use enzui_security::secret::{SecretText, wipe_bytes};
use serde::{Serialize, de::DeserializeOwned};
use std::{collections::HashMap, io, os::unix::net::UnixStream, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::{Semaphore, mpsc, oneshot},
};

pub enum Reply {
    Scan,
    Cancel,
    Identity(u32),
    Answer(SecretText),
    Fields(Vec<(String, SecretText)>),
}

pub trait Prompt: Serialize + DeserializeOwned + Send + 'static {
    type Command: Send + 'static;
    const BINARY: &'static str;
    fn route(&self) -> Route;
    fn command(id: u64, reply: Reply) -> Self::Command;
    fn reply(command: Self::Command) -> Reply;
}

pub enum Route {
    Start(u64),
    Update(u64),
    End(u64),
    Unavailable,
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

async fn write_bytes(w: &mut (impl AsyncWriteExt + Unpin), bytes: &[u8]) -> io::Result<()> {
    w.write_u32(bytes.len().try_into().map_err(|_| invalid())?)
        .await?;
    w.write_all(bytes).await
}

struct Buffer(Vec<u8>);
impl Drop for Buffer {
    fn drop(&mut self) {
        wipe_bytes(&mut self.0);
    }
}

async fn read_bytes(r: &mut (impl AsyncReadExt + Unpin), max: usize) -> io::Result<Vec<u8>> {
    let len = r.read_u32().await? as usize;
    if len > max {
        return Err(invalid());
    }
    let mut buf = Buffer(vec![0; len]);
    r.read_exact(&mut buf.0).await?;
    Ok(std::mem::take(&mut buf.0))
}

async fn read_text(r: &mut (impl AsyncReadExt + Unpin)) -> io::Result<String> {
    String::from_utf8(read_bytes(r, 65536).await?).map_err(|error| {
        wipe_bytes(&mut error.into_bytes());
        invalid()
    })
}

impl Reply {
    async fn send(self, w: &mut (impl AsyncWriteExt + Unpin)) -> io::Result<()> {
        match self {
            Self::Cancel => w.write_u8(0).await,
            Self::Scan => w.write_u8(5).await,
            Self::Identity(uid) => {
                w.write_u8(1).await?;
                w.write_u32(uid).await
            }
            Self::Answer(value) => {
                w.write_u8(2).await?;
                write_bytes(w, value.expose_secret().as_bytes()).await
            }
            Self::Fields(values) => {
                w.write_u8(3).await?;
                w.write_u8(values.len().try_into().map_err(|_| invalid())?)
                    .await?;
                for (key, value) in values {
                    write_bytes(w, key.as_bytes()).await?;
                    write_bytes(w, value.expose_secret().as_bytes()).await?;
                }
                Ok(())
            }
        }
    }
    async fn read(r: &mut (impl AsyncReadExt + Unpin)) -> io::Result<Self> {
        match r.read_u8().await? {
            0 => Ok(Self::Cancel),
            5 => Ok(Self::Scan),
            1 => Ok(Self::Identity(r.read_u32().await?)),
            2 => Ok(Self::Answer(SecretText::new(read_text(r).await?))),
            3 => {
                let count = r.read_u8().await?;
                if count > 8 {
                    return Err(invalid());
                }
                let mut fields = Vec::new();
                for _ in 0..count {
                    fields.push((read_text(r).await?, SecretText::new(read_text(r).await?)));
                }
                Ok(Self::Fields(fields))
            }
            _ => Err(invalid()),
        }
    }
}

async fn show<P: Prompt>(
    id: u64,
    mut updates: mpsc::UnboundedReceiver<P>,
    mut done: oneshot::Receiver<()>,
    launcher: &Launcher,
    deadline: tokio::time::Instant,
    commands: &mpsc::UnboundedSender<P::Command>,
) -> io::Result<()> {
    let (_lifetime, parent) = tokio::select! {
        biased;
        _=&mut done=>return Ok(()),
        ()=tokio::time::sleep_until(deadline)=>return Err(io::ErrorKind::TimedOut.into()),
        result=launcher.open()=>result?,
    };
    parent.set_nonblocking(true)?;
    let (mut r, mut w) = tokio::net::UnixStream::from_std(parent)?.into_split();
    let write = async {
        while let Some(event) = updates.recv().await {
            write_bytes(&mut w, &serde_json::to_vec(&event)?).await?;
        }
        Ok(())
    };
    let read = async {
        loop {
            let reply = Reply::read(&mut r).await?;
            commands
                .send(P::command(id, reply))
                .map_err(|_| invalid())?;
        }
    };
    tokio::select! {
        biased;
        _=done=>Ok(()),
        ()=tokio::time::sleep_until(deadline)=>Err(io::ErrorKind::TimedOut.into()),
        result=write=>result,
        result=read=>result,
    }
}

async fn supervise<P: Prompt>(
    launcher: Arc<Launcher>,
    mut events: mpsc::UnboundedReceiver<P>,
    commands: mpsc::UnboundedSender<P::Command>,
) {
    let gate = Arc::new(Semaphore::new(1));
    let mut pending = HashMap::new();
    while let Some(event) = events.recv().await {
        match event.route() {
            Route::Start(id) => {
                let (tx, rx) = mpsc::unbounded_channel();
                let (stop, mut done) = oneshot::channel::<()>();
                let _ = tx.send(event);
                pending.insert(id, (tx, stop));
                let commands = commands.clone();
                let gate = Arc::clone(&gate);
                let launcher = Arc::clone(&launcher);
                tokio::spawn(async move {
                    // The deadline includes time queued behind another prompt.
                    // NetworkManager also withdraws requests at 110 seconds.
                    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
                    let result = tokio::select! {
                        biased;
                        _=&mut done=>return,
                        ()=tokio::time::sleep_until(deadline)=>Err(io::Error::from(io::ErrorKind::TimedOut)),
                        permit=gate.acquire()=>{
                            let _permit=permit.expect("prompt gate stays open");
                            show(id,rx,done,&launcher,deadline,&commands).await
                        }
                    };
                    if let Err(error) = result {
                        eprintln!("{}: dialog failed: {}", P::BINARY, error.kind());
                        let _ = commands.send(P::command(id, Reply::Cancel));
                    }
                });
            }
            Route::Update(id) => {
                if let Some((tx, _)) = pending.get(&id) {
                    let _ = tx.send(event);
                }
            }
            Route::End(id) => {
                if let Some((_, stop)) = pending.remove(&id) {
                    let _ = stop.send(());
                }
            }
            Route::Unavailable => eprintln!("{}: registration unavailable", P::BINARY),
        }
    }
}

pub fn register<P: Prompt, F: Future<Output = Result<(), String>>>(
    run: impl FnOnce(mpsc::UnboundedSender<P>, mpsc::UnboundedReceiver<P::Command>) -> F,
) -> Result<(), String> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--launcher")) {
        return crate::dialog_launcher::run(P::BINARY).map_err(|e| e.to_string());
    }
    crate::polkit_agent::exit_with_parent();
    let launcher = Arc::new(Launcher::start(P::BINARY).map_err(|e| e.to_string())?);
    protect().map_err(|e| e.to_string())?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let result = runtime.block_on(async {
        let (events, incoming) = mpsc::unbounded_channel();
        let (commands, receiver) = mpsc::unbounded_channel();
        tokio::select! {
            result=run(events,receiver)=>result,
            _=launcher.disconnected()=>Err("dialog launcher stopped".into()),
            ()=supervise(Arc::clone(&launcher),incoming,commands)=>Err("dialog service stopped".into()),
        }
    });
    drop(runtime);
    let service = format!("{}-service", P::BINARY);
    if result.is_ok() && stale(&service) {
        return restart(&service);
    }
    result
}

pub async fn connect<P: Prompt>(
    events: mpsc::UnboundedSender<P>,
    mut commands: mpsc::UnboundedReceiver<P::Command>,
) -> io::Result<()> {
    let socket = take_socket()?;
    let (mut r, mut w) = socket.into_split();
    let read = async {
        loop {
            let event = serde_json::from_slice(&read_bytes(&mut r, 1024 * 1024).await?)?;
            events.send(event).map_err(|_| invalid())?;
        }
    };
    let write = async {
        while let Some(command) = commands.recv().await {
            P::reply(command).send(&mut w).await?;
        }
        Ok(())
    };
    tokio::select! { result=read=>result, result=write=>result }
}

pub(crate) fn installed(binary: &str) -> io::Result<std::path::PathBuf> {
    Ok(std::env::current_exe()?.with_file_name(binary))
}

pub(crate) fn stale(binary: &str) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(running) = std::fs::metadata("/proc/self/exe") else {
        return false;
    };
    installed(binary)
        .and_then(std::fs::metadata)
        .is_ok_and(|new| (running.dev(), running.ino()) != (new.dev(), new.ino()))
}

pub(crate) async fn replacement(binary: &str) {
    use enzui_core::file_tree_watch::{EventSink, RawEvent, WatchToken, native_directory_watch};
    struct Changes(tokio::sync::Notify);
    impl EventSink for Changes {
        fn push(&self, _: RawEvent) {
            self.0.notify_one();
        }
    }
    let changes = Arc::new(Changes(tokio::sync::Notify::new()));
    let watcher = native_directory_watch();
    let watch = watcher.as_ref().and_then(|watcher| {
        watcher
            .watch(
                installed(binary).ok()?.parent()?,
                WatchToken::standalone(),
                Arc::<Changes>::clone(&changes),
            )
            .ok()
    });
    while !stale(binary) {
        if watch.is_some() {
            changes.0.notified().await;
        } else {
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    }
}

pub(crate) fn restart(binary: &str) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    let path = installed(binary).map_err(|e| e.to_string())?;
    Err(std::process::Command::new(path).exec().to_string())
}

pub(crate) async fn after_update(binary: &str, bus: &zbus::Connection, idle: impl Fn() -> bool) {
    replacement(binary).await;
    loop {
        let quiet = tokio::time::timeout(Duration::from_secs(3), bus.monitor_activity())
            .await
            .is_err();
        if quiet && idle() && stale(binary) {
            return;
        }
    }
}

fn protect() -> io::Result<()> {
    rustix::process::set_dumpable_behavior(rustix::process::DumpableBehavior::NotDumpable)?;
    Ok(())
}

static CHANNEL: std::sync::Mutex<Option<UnixStream>> = std::sync::Mutex::new(None);

fn channel() -> std::sync::MutexGuard<'static, Option<UnixStream>> {
    CHANNEL.lock().expect("dialog channel")
}

pub fn prepare<P: Prompt>() -> io::Result<()> {
    protect()?;
    use std::os::fd::{AsRawFd, IntoRawFd};
    let socket = parent_socket(&format!("{}-service", P::BINARY))?;
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    let display = crate::dialog_launcher::receive(&socket)?;
    if display.as_raw_fd() != 3
        || std::env::var_os("WAYLAND_SOCKET").as_deref() != Some(std::ffi::OsStr::new("3"))
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    socket.set_read_timeout(None)?;
    socket.set_nonblocking(true)?;
    *channel() = Some(socket);
    // Connection::connect_to_env takes ownership of WAYLAND_SOCKET.
    let _ = display.into_raw_fd();
    Ok(())
}

pub(crate) fn prepare_channel(binary: &str) -> io::Result<()> {
    let socket = parent_socket(binary)?;
    socket.set_nonblocking(true)?;
    *channel() = Some(socket);
    Ok(())
}

pub(crate) fn take_socket() -> io::Result<tokio::net::UnixStream> {
    let socket = channel().take().ok_or(io::ErrorKind::NotConnected)?;
    tokio::net::UnixStream::from_std(socket)
}

fn detach_input() -> io::Result<UnixStream> {
    let socket = UnixStream::from(rustix::io::fcntl_dupfd_cloexec(std::io::stdin(), 4)?);
    rustix::stdio::dup2_stdin(std::fs::File::open("/dev/null")?)?;
    Ok(socket)
}

pub(crate) fn parent_socket(binary: &str) -> io::Result<UnixStream> {
    use std::os::unix::fs::MetadataExt;
    let socket = detach_input()?;
    let peer = rustix::net::sockopt::socket_peercred(&socket)?;
    let pid = std::os::unix::process::parent_id();
    let expected = installed(binary)?;
    let service = std::fs::metadata(&expected)?;
    let path = format!("/proc/{pid}/exe");
    let parent = std::fs::metadata(&path)?;
    // An unlinked generation may still own a registration or open session.
    // Only the exact installed path in the same trusted directory qualifies.
    let mut deleted = expected.into_os_string();
    deleted.push(" (deleted)");
    let replaced = parent.nlink() == 0
        && parent.uid() == service.uid()
        && parent.mode() & 0o022 == 0
        && std::fs::read_link(path)?.as_os_str() == deleted;
    if peer.pid.as_raw_pid() as u32 != pid
        || peer.uid != rustix::process::getuid()
        || ((parent.dev(), parent.ino()) != (service.dev(), service.ino()) && !replaced)
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(socket)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{network_secrets as network, polkit_agent as auth};

    #[test]
    fn private_channel_is_not_inherited_by_launched_programs() {
        use std::os::fd::{AsRawFd, OwnedFd};
        use std::process::{Command, Stdio};
        if std::env::var_os("ENZUI_CHANNEL_CHILD").is_some() {
            protect().unwrap();
            assert_eq!(
                rustix::process::dumpable_behavior().unwrap(),
                rustix::process::DumpableBehavior::NotDumpable
            );
            let channel = detach_input().unwrap();
            assert!(
                rustix::io::fcntl_getfd(&channel)
                    .unwrap()
                    .contains(rustix::io::FdFlags::CLOEXEC)
            );
            assert_eq!(
                std::fs::read_link("/proc/self/fd/0").unwrap(),
                std::path::Path::new("/dev/null")
            );
            // Tests run in parallel and libraries briefly open files that
            // children inherit, so look for this socket, not for any extra file.
            let socket =
                std::fs::read_link(format!("/proc/self/fd/{}", channel.as_raw_fd())).unwrap();
            assert!(
                Command::new("python3")
                    .args([
                        "-c",
                        r#"
import os, sys
for fd in os.listdir('/proc/self/fd'):
    try: target = os.readlink('/proc/self/fd/' + fd)
    except OSError: continue
    assert target != sys.argv[1], fd
"#
                    ])
                    .arg(&socket)
                    .status()
                    .unwrap()
                    .success()
            );
            return;
        }
        let (_parent, child) = UnixStream::pair().unwrap();
        assert!(
            Command::new(std::env::current_exe().unwrap())
                .env("ENZUI_CHANNEL_CHILD", "1")
                .stdin(Stdio::from(OwnedFd::from(child)))
                .arg("private_channel_is_not_inherited_by_launched_programs")
                .status()
                .unwrap()
                .success()
        );
    }

    #[tokio::test]
    async fn replies_are_bound_to_the_parent_request() {
        let (mut a, mut b) = tokio::io::duplex(128);
        let value = SecretText::new("test input".into());
        Reply::Answer(value.clone()).send(&mut a).await.unwrap();
        let command = auth::Event::command(42, Reply::read(&mut b).await.unwrap());
        assert_eq!(
            command,
            auth::Command::Answer {
                id: 42,
                text: value.clone()
            }
        );
        let values = vec![("psk".to_owned(), value)];
        Reply::Fields(values.clone()).send(&mut a).await.unwrap();
        let command = network::Event::command(8, Reply::read(&mut b).await.unwrap());
        assert_eq!(command, network::Command::Answer { id: 8, values });
        assert_eq!(
            network::Event::command(7, Reply::Identity(0)),
            network::Command::Cancel { id: 7 }
        );
    }

    #[tokio::test]
    async fn truncated_and_oversized_replies_fail_closed() {
        for data in [
            &[2, 0, 0, 0, 3, 1][..],
            &[2, 255, 255, 255, 255],
            &[3, 9],
            &[4],
        ] {
            assert!(Reply::read(&mut &data[..]).await.is_err());
        }
    }
}
