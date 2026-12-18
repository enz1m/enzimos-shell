//! One private full-duplex channel per prompt. Only display data uses JSON.
//! The parent assigns the request ID, so a response cannot target another call.
use enzui_security::secret::{SecretText, wipe_bytes};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    collections::HashMap, io, os::fd::OwnedFd, os::unix::net::UnixStream, process::Stdio,
    sync::Arc, time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::{Semaphore, mpsc, oneshot},
};

pub enum Reply {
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
    done: oneshot::Receiver<()>,
    deadline: tokio::time::Instant,
    commands: &mpsc::UnboundedSender<P::Command>,
) -> io::Result<()> {
    let (parent, child) = UnixStream::pair()?;
    parent.set_nonblocking(true)?;
    let (mut r, mut w) = tokio::net::UnixStream::from_std(parent)?.into_split();
    let path = std::env::current_exe()?.with_file_name(P::BINARY);
    let mut dialog = tokio::process::Command::new(path)
        .stdin(Stdio::from(OwnedFd::from(child)))
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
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
    let result = tokio::select! {
        biased;
        _=done=>Ok(()),
        _=tokio::time::sleep_until(deadline)=>Err(io::ErrorKind::TimedOut.into()),
        result=write=>result,
        result=read=>result,
        _=dialog.wait()=>return Err(io::ErrorKind::BrokenPipe.into()),
    };
    // Reap the previous window before allowing another to take focus.
    let _ = dialog.kill().await;
    result
}

async fn supervise<P: Prompt>(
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
                let gate = gate.clone();
                tokio::spawn(async move {
                    // The deadline includes time queued behind another prompt.
                    // NetworkManager also withdraws requests at 110 seconds.
                    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
                    let result = tokio::select! {
                        biased;
                        _=&mut done=>return,
                        _=tokio::time::sleep_until(deadline)=>Err(io::Error::from(io::ErrorKind::TimedOut)),
                        permit=gate.acquire()=>{
                            let _permit=permit.expect("prompt gate stays open");
                            show(id,rx,done,deadline,&commands).await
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
    crate::polkit_agent::exit_with_parent();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async {
        let (events, incoming) = mpsc::unbounded_channel();
        let (commands, receiver) = mpsc::unbounded_channel();
        tokio::select! {
            result=run(events,receiver)=>result,
            ()=supervise(incoming,commands)=>Err("dialog service stopped".into()),
        }
    })
}

pub async fn connect<P: Prompt>(
    events: mpsc::UnboundedSender<P>,
    mut commands: mpsc::UnboundedReceiver<P::Command>,
) -> io::Result<()> {
    let socket = parent_socket(&format!("{}-service", P::BINARY))?;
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

pub(crate) fn parent_socket(binary: &str) -> io::Result<tokio::net::UnixStream> {
    use std::os::unix::fs::MetadataExt;
    let socket = UnixStream::from(rustix::io::dup(std::io::stdin())?);
    let peer = rustix::net::sockopt::socket_peercred(&socket)?;
    let pid = std::os::unix::process::parent_id();
    let expected = std::env::current_exe()?.with_file_name(binary);
    let service = std::fs::metadata(expected)?;
    let parent = std::fs::metadata(format!("/proc/{pid}/exe"))?;
    if peer.pid.as_raw_pid() as u32 != pid
        || peer.uid != rustix::process::getuid()
        || (parent.dev(), parent.ino()) != (service.dev(), service.ino())
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    socket.set_nonblocking(true)?;
    tokio::net::UnixStream::from_std(socket)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{network_secrets as network, polkit_agent as auth};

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
