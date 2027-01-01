# Lending an open window to Phone Link

The installed desktop build includes the companion sources, matching scene
plugin, window snapshot helper and placeholder. The compositor opens its
private endpoint when the installed session starts. Turning on Phone Link
then starts the signalling service without restarting the desktop. A desktop
already running an older compositor needs a new login after the update.

The remote seat exists only for a loan and is visible only to the client
whose window is lent. The transition timer sleeps between loans. Clients
that ignore additional seats cannot receive phone input and are returned.

## Transaction

The compositor's same-UID, mode-0600 `.enzremote.sock` owns the transaction.
Messages are newline-delimited JSON with `v: 1`. Only the installed signalling executable in the Phone Link user unit can
list and prepare windows. Its persistent connection owns the loan. The protocol is local, not an unauthenticated network API.

- `list` returns stable window IDs and bounded metadata; X11 entries are marked so the phone can explain the limitation.
  Protected windows are excluded.
- `prepare` takes `window_id` and a physical `viewport` (`width`, `height`,
  `scale`, `refresh`). It returns a private snapshot path, capture handle and
  separate placeholder/input capabilities. The app is still in its desktop slot.
- A UID/PID-checked placeholder client uses `ui_attach`. It decodes the captured
  PNG before opening its first window on an inactive staging workspace, and says
  `shown` once a frame with the picture is out. Its requests also carry the
  `background` colour of the current mode, which fills the phone's output behind
  translucent apps.
- `activate` requires a mapped desktop-sized placeholder frame. The placeholder
  takes the desktop layout/stacking slot, while the actual app moves to
  `ENZREMOTE-APP` in the same compositor. Mobile decorations are scoped to the
  leased window. The remote seat is enabled after matching app buffers and the
  commit/settling barrier; hidden staging continues frame callbacks.
- `input_bind` authorizes a separate media input connection. It cannot select
  another window. Physical-seat keyboard/pointer focus is blocked from the
  leased surface tree. Verified same-client, parented native transients stay on
  its output, including eligible already-open dialogs, work-area fitting and
  input routing. Remote input does not invoke desktop shortcuts.
- `restore` revokes remote input, configures the same app on a desktop-scale
  staging workspace, waits for its desktop-sized buffer, then puts it back in the
  placeholder's slot. The placeholder has an accessible **Bring it back** action.
  It stays above the returned app without taking input, fades out in 200 ms and
  closes. The app already has its place and its input during that fade, and the
  loan is over. With animations off, the placeholder closes at once.
- Closing the owner or placeholder connection also restores. Input teardown
  sends Escape before releasing a held pointer button, so revocation can cancel
  a drag before release commits it.

`status` exposes phases and readiness, not capability secrets. A pending prepare
is bounded to eight seconds; resize/restore frame waits are bounded to four.
An unresponsive client ultimately gets its desktop geometry back even if a new
buffer did not arrive: status reports a frame-timeout reason. That degraded case
is not claimed visually seamless. Snapshot files and the temporary output are
cleaned after completion.

## Recovery and limits

Controller disconnect, placeholder loss and private-output loss initiate
restoration. Input-channel replacement releases held keys/buttons before binding
the new channel. A new connection cannot redirect a capability to another window.
The placeholder image must be decoded before exposure, and its frozen content
never accepts application input.

Slot replacement refreshes pointer hit testing without warping an unrelated
physical cursor. Tiling policy preserves saved floating geometry through the
placeholder. Changes across a responsive-layout breakpoint can still affect the
application's own widget focus; do not conceal that with a synthetic click.

The implementation permits one app loan per compositor. Source identity belongs
to that compositor process; server failure cannot preserve its Wayland clients.
The loaned app keeps its existing filesystem and desktop-service permissions:
this is not an application sandbox. Clipboard mirroring remains off.

Same-client parented transients can participate; unrelated portal dialogs are
not adopted. Multi-monitor hotplug, broader dialog patterns, cross-surface drag,
physical remote delivery and frame-by-frame visual continuity need explicit
[acceptance](validation.md). A geometry or protocol success alone does not
qualify phone input, latency or every dialog pattern.
