//! The launcher authenticates its parent before registration, then only handles
//! process lifetime and descriptor transfer. A protected service's executable
//! cannot be inspected by an unprivileged dialog through procfs.
use crate::dialog_process::{installed, parent_socket};
use rustix::net::{
    self, RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer,
    SendAncillaryMessage, SendFlags,
};
use std::{
    io::{self, IoSlice, IoSliceMut, Read, Write},
    mem::MaybeUninit,
    os::{
        fd::{AsFd, OwnedFd},
        unix::net::UnixStream,
    },
    process::{Child, Command, Stdio},
    time::Duration,
};

fn send(socket: &UnixStream, stream: &UnixStream) -> io::Result<()> {
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let fds = [stream.as_fd()];
    let mut control = SendAncillaryBuffer::new(&mut space);
    if !control.push(SendAncillaryMessage::ScmRights(&fds)) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    net::sendmsg(
        socket,
        &[IoSlice::new(&[1])],
        &mut control,
        SendFlags::NOSIGNAL,
    )?;
    Ok(())
}

pub(crate) fn receive(socket: &UnixStream) -> io::Result<UnixStream> {
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut control = RecvAncillaryBuffer::new(&mut space);
    net::recvmsg(
        socket,
        &mut [IoSliceMut::new(&mut [0])],
        &mut control,
        RecvFlags::CMSG_CLOEXEC,
    )?;
    if let Some(RecvAncillaryMessage::ScmRights(mut fds)) = control.drain().next()
        && let Some(fd) = fds.next()
    {
        return Ok(UnixStream::from(fd));
    }
    Err(io::ErrorKind::UnexpectedEof.into())
}

pub(crate) struct Launcher {
    control: UnixStream,
    child: Child,
}

impl Drop for Launcher {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Launcher {
    pub(crate) fn start(binary: &str) -> io::Result<Self> {
        let (control, child) = UnixStream::pair()?;
        control.set_read_timeout(Some(Duration::from_secs(5)))?;
        control.set_write_timeout(Some(Duration::from_secs(2)))?;
        let child = Command::new(installed(&format!("{binary}-service"))?)
            .arg("--launcher")
            .stdin(Stdio::from(OwnedFd::from(child)))
            .spawn()?;
        let mut launcher = Self { control, child };
        launcher.control.read_exact(&mut [0])?;
        Ok(launcher)
    }

    pub(crate) async fn disconnected(&self) -> io::Result<()> {
        use tokio::io::AsyncReadExt;
        let socket = self.control.try_clone()?;
        socket.set_nonblocking(true)?;
        let mut socket = tokio::net::UnixStream::from_std(socket)?;
        let _ = socket.read_u8().await?;
        Ok(())
    }

    pub(crate) async fn open(&self) -> io::Result<(UnixStream, UnixStream)> {
        let (request, peer) = UnixStream::pair()?;
        send(&self.control, &peer)?;
        drop(peer);
        request.set_read_timeout(Some(Duration::from_secs(5)))?;
        tokio::task::spawn_blocking(move || {
            let stream = receive(&request)?;
            Ok((request, stream))
        })
        .await?
    }
}

fn display() -> io::Result<UnixStream> {
    let name = std::env::var_os("WAYLAND_DISPLAY").ok_or(io::ErrorKind::NotFound)?;
    let path = std::path::PathBuf::from(name);
    if path.is_absolute() {
        return UnixStream::connect(path);
    }
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").ok_or(io::ErrorKind::NotFound)?;
    UnixStream::connect(std::path::PathBuf::from(runtime).join(path))
}

pub(crate) fn run(binary: &str) -> io::Result<()> {
    let mut control = parent_socket(&format!("{binary}-service"))?;
    crate::polkit_agent::exit_with_parent();
    control.write_all(&[1])?;
    let mut successor = None;
    while let Ok(mut lifetime) = receive(&control) {
        // A newly connected Wayland peer must still match an installed inode.
        if crate::dialog_process::stale(&format!("{binary}-service")) {
            if successor.is_none() {
                successor = Launcher::start(binary).ok();
            }
            if let Some(next) = &successor {
                send(&next.control, &lifetime)?;
            }
            continue;
        }
        let Ok(display) = display() else { continue };
        let (parent, child) = UnixStream::pair()?;
        let mut command = Command::new(installed(binary)?);
        command
            .env("WAYLAND_SOCKET", "3")
            .stdin(Stdio::from(OwnedFd::from(child)))
            .stdout(Stdio::null());
        let mut dialog = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                eprintln!("{binary}: launch failed: {error}");
                continue;
            }
        };
        drop(command);
        // The compositor authenticates the connecting executable through procfs.
        // Transfer its connected socket before the protected UI starts winit.
        let sent = send(&parent, &display).and_then(|()| send(&lifetime, &parent));
        drop(display);
        drop(parent);
        if sent.is_ok() {
            // The request end closes this descriptor on cancellation, timeout
            // or renderer EOF. No credential frame passes through the launcher.
            let _ = lifetime.read_exact(&mut [0]);
        }
        let _ = dialog.kill();
        let _ = dialog.wait();
    }
    Ok(())
}
