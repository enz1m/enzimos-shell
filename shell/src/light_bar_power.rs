use super::Message;
use iced::futures::{SinkExt, StreamExt};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    io::retry_on_intr,
};
use std::os::fd::AsFd;
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum,
    protocol::{wl_output, wl_registry},
};
use wayland_protocols_wlr::output_power_management::v1::client::{
    zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1,
    zwlr_output_power_v1::{self, ZwlrOutputPowerV1},
};

#[derive(Debug, Clone, Copy)]
pub(crate) enum Event {
    Session(bool),
    Panel(bool),
    Lid(bool),
    Awake(bool),
    Backend,
}

pub(super) fn bus() -> impl iced::futures::Stream<Item = Message> {
    iced::stream::channel(8, async |mut out| {
        loop {
            let follow = async {
                let connection = enzimos_shell::bus::system().await?;
                let dbus = zbus::fdo::DBusProxy::new(&connection).await.ok()?;
                let mut backend = dbus
                    .receive_name_owner_changed_with_args(&[(0, "dev.enzim.System1")])
                    .await
                    .ok()?;
                let manager = zbus::Proxy::new(
                    &connection,
                    "org.freedesktop.login1",
                    "/org/freedesktop/login1",
                    "org.freedesktop.login1.Manager",
                )
                .await
                .ok()?;
                let mut login = manager.receive_owner_changed().await.ok()?;
                let mut lid = manager.receive_property_changed::<bool>("LidClosed").await;
                let mut sleep = manager.receive_signal("PrepareForSleep").await.ok()?;
                let open = !manager.get_property::<bool>("LidClosed").await.ok()?;
                let awake = !manager
                    .get_property::<bool>("PreparingForSleep")
                    .await
                    .ok()?;
                for event in [Event::Lid(open), Event::Awake(awake), Event::Backend] {
                    out.send(Message::LightBarPower(event)).await.ok()?;
                }
                loop {
                    let event = tokio::select! {
                        _ = login.next() => return None::<()>,
                        signal = backend.next() => { signal?; Event::Backend },
                        change = lid.next() => Event::Lid(!change?.get().await.ok()?),
                        signal = sleep.next() => Event::Awake(!signal?.body().deserialize::<bool>().ok()?),
                    };
                    out.send(Message::LightBarPower(event)).await.ok()?;
                }
            };
            follow.await;
            if out
                .send(Message::LightBarPower(Event::Awake(false)))
                .await
                .is_err()
            {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        }
    })
}

// Observe the built-in output independently of the user's idle blanking timer.
#[derive(Default)]
struct Panel {
    outputs: std::collections::BTreeMap<u32, wl_output::WlOutput>,
    manager: Option<ZwlrOutputPowerManagerV1>,
    internal: Option<u32>,
    control: Option<ZwlrOutputPowerV1>,
    on: bool,
}

impl Panel {
    fn bind(&mut self, qh: &QueueHandle<Self>) {
        if self.control.is_none()
            && let Some(id) = self.internal
            && let Some(output) = self.outputs.get(&id)
            && let Some(manager) = &self.manager
        {
            self.control = Some(manager.get_output_power(output, qh, ()));
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for Panel {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } if interface == "wl_output" => {
                state
                    .outputs
                    .insert(name, registry.bind(name, version.min(4), qh, name));
            }
            wl_registry::Event::Global {
                name, interface, ..
            } if interface == "zwlr_output_power_manager_v1" => {
                state.manager = Some(registry.bind(name, 1, qh, ()));
                state.bind(qh);
            }
            wl_registry::Event::GlobalRemove { name } => {
                state.outputs.remove(&name);
                if state.internal == Some(name) {
                    state.internal = None;
                    state.on = false;
                    if let Some(control) = state.control.take() {
                        control.destroy();
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, u32> for Panel {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        id: &u32,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event
            && name.starts_with("eDP-")
        {
            state.internal = Some(*id);
            state.bind(qh);
        }
    }
}

wayland_client::delegate_noop!(Panel: ZwlrOutputPowerManagerV1);
impl Dispatch<ZwlrOutputPowerV1, ()> for Panel {
    fn event(
        state: &mut Self,
        control: &ZwlrOutputPowerV1,
        event: zwlr_output_power_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if state.control.as_ref() == Some(control) {
            state.on = matches!(
                event,
                zwlr_output_power_v1::Event::Mode {
                    mode: WEnum::Value(zwlr_output_power_v1::Mode::On)
                }
            );
        }
    }
}

pub(super) fn panel() -> impl iced::futures::Stream<Item = Message> {
    iced::stream::channel(2, async |mut out| {
        let follow = async {
            let connection = Connection::connect_to_env().ok()?;
            let mut queue = connection.new_event_queue::<Panel>();
            connection.display().get_registry(&queue.handle(), ());
            let mut state = Panel::default();
            // Let Tokio track readiness on a duplicate. Wayland keeps exclusive
            // responsibility for consuming protocol messages and ancillary FDs.
            let fd = connection.as_fd().try_clone_to_owned().ok()?;
            let socket = std::os::unix::net::UnixStream::from(fd);
            socket.set_nonblocking(true).ok()?;
            let socket = tokio::net::UnixStream::from_std(socket).ok()?;
            let mut last = false;
            loop {
                queue.dispatch_pending(&mut state).ok()?;
                connection.flush().ok()?;
                if last != state.on {
                    last = state.on;
                    out.send(Message::LightBarPower(Event::Panel(last)))
                        .await
                        .ok()?;
                }
                socket
                    .async_io(tokio::io::Interest::READABLE, || {
                        // libwayland reports success when there is nothing to read, so Tokio
                        // has to hear it from here or it would never wait.
                        let mut fds = [PollFd::new(&connection, PollFlags::IN)];
                        let ready = retry_on_intr(|| poll(&mut fds, Some(&Timespec::default())))?;
                        if ready == 0 {
                            return Err(std::io::ErrorKind::WouldBlock.into());
                        }
                        let Some(guard) = connection.prepare_read() else {
                            return Ok(());
                        };
                        match guard.read() {
                            Ok(_) => Ok(()),
                            Err(wayland_client::backend::WaylandError::Io(error)) => Err(error),
                            Err(error) => Err(std::io::Error::other(error)),
                        }
                    })
                    .await
                    .ok()?;
            }
        };
        let _: Option<()> = follow.await;
        let _ = out.send(Message::LightBarPower(Event::Panel(false))).await;
    })
}
