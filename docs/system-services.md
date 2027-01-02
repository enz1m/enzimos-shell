# OS service integration

Settings treats capability, observed state and permission as separate facts.
Unavailable services remain unavailable; unknown values are not invented zeros
or successful operations. Preview mutations require explicit opt-in and must
never target host services. [Installed startup](installed-session.md) provides
the session identity and authorization agents.

## Reviewed mutations

A review is bound to the original service owner, request, target and digest.
Replacement owners, navigation and expired reviews retire pending authority.
The UI sends an explicit mutation once, then observes its result. Lost replies
and uncertain outcomes require a fresh read/review, never automatic replay.
Closing a window or losing a connection cannot undo a committed operation.
Secrets use redacted storage and protected input channels, not arguments,
environment variables, settings files or public JSON status.

| Consumer | Service or source | Code |
| --- | --- | --- |
| Backups, recovery and memory policy | `dev.enzim.System1` | [System backend](../shell/src/system_settings/enzimos.rs) |
| Developer setup | `dev.enzim.Developer1` | [Developer client](../shell/src/developer_tools.rs) |
| Ports, processes and containers | `dev.enzim.DevMonitor1`, version 2 | [Dev Monitor](../shell/src/dev_monitor.rs) |
| Background app policy | `dev.enzim.Background1` | [Background client](../shell/src/background_apps/client.rs) |
| App icons in the Control Center | `org.kde.StatusNotifierWatcher`, owned by the Shell | [Status notifier host](../shell/src/tray.rs) |
| Flatpak overrides | Shared permissions worker | [Sandbox policy](../shell/src/sandbox_policy.rs) |
| Account administration | AccountsService and polkit | [Account client](../shell/src/user_accounts.rs) |
| Controller testing | Seat-authorized kernel event nodes | [Controller reader](../shell/src/controllers.rs) |
| Desktop game request | `com.feralinteractive.GameMode` | [GameMode client](../shell/src/game_mode.rs) |
| Animation power boost | `dev.enzim.PowerBoost1` (`enzimos-power-boost`) | [Boost client](../shell/src/power_boost.rs), [helper](../power-boost/src/lib.rs) |
| Device firmware | fwupd (`org.freedesktop.fwupd`, `fwupdmgr`) | [Firmware client](../shell/src/firmware.rs) |
| Location | GeoClue agent and `dev.enzim.Location` | [Location agent](../shell/src/location.rs) |
| Thunderbolt approval | bolt (`org.freedesktop.bolt`) | [Thunderbolt client](../shell/src/thunderbolt.rs) |
| Disks and partitions | UDisks2 | [Disks client](../shell/src/disks.rs) |
| Fingerprints | fprintd (`net.reactivated.Fprint`); lock screen PAM `enzimos-fingerprint` | [Fingerprint client](../shell/src/fingerprint.rs) |
| VPNs added by hand | NetworkManager settings service | [VPN forms](../shell/src/vpn_manual.rs) |

## Backups and recovery

Destination enrollment requires the advertised protected-input capability and an
opaque eligible candidate. Selecting a drive does not authorize formatting or
replacement. A read-only administrator review precedes password entry; enrollment
is a separate approved operation. New repositories require matching confirmation.
Enrollment never starts a backup, enables scheduling or confirms a recovery copy.

Protected input uses a private sealed memfd, with bounded single-line UTF-8 and
no trimming of passwords. Service responses must retain request, mode, owner and
plan-digest identity. Only explicit documented refusal/retry states permit another
manually submitted password. Leaving the page clears drafts and retires queued
input. See [the protected-input client](../shell/src/system_settings/backup_setup.rs).

Passive recovery-point reads can contend with mutations. Reads back off, pause
during forms/jobs, and an action requested during an existing read waits for it
before submitting once. Unsupported queries and failed supported queries remain
distinct. A backend `uncertain` result does not become a completed backup.

Retention writes use schema 31 and all six fields: `automatic`, `last`, `daily`,
`weekly`, `monthly`, `yearly`. `last` is 1–1000; calendar tiers are 0–1000.
Presets preserve the automatic-cleanup switch. Saving retention does not change
backup scheduling or claim files were removed. Unknown policies are not replaced
with editable guesses; legacy keep-last metadata remains display-only.

Recovery save/print uses `/usr/lib/enzimos-native/enzimos-policy backup-recovery`.
Password input is inherited as descriptor 3; printing receives a separate sealed
document descriptor 4. Parent descriptors retain CLOEXEC across concurrent app
launches. Password/document bytes never use public status channels. Saving or
printing a recovery key and confirming the user's copy are separate operations.

Memory protection displays configured policy separately from confirmed running
policy. Missing running-preset evidence is unconfirmed, not a mismatch or stopped
guard. Hardware and installed backend behavior require independent acceptance.

## Developer tools

Setup validates offered profiles, package lists and operation capabilities before
review. Transactions retain the reviewing owner's dedicated connection. Service
replacement requires a new review; removal preserves personal data. Downloading
packages uses a separate cache contract and never implies installation. Stopping
observation does not claim rollback after commit.

Dev Monitor performs visible-only bounded reads. Closing or changing views retires
old results. Process actions retain PID/start identity; container actions retain
full container and endpoint identity. Force stop has a separate confirmation and
cannot replace a stale target with a newly observed process. Logs are explicit
reads, unavailable metrics stay unknown, and suggested URLs are not reachability
probes. Read-only observations grant no mutation authority.

## Apps and permissions

Background-app observations distinguish native units from exact portal instances.
Minimized windows still count as windows; missing work observations remain
unknown. Shutdown and future-activation policy use separate reviews. Force quit
requires its own confirmation, and acknowledgements are followed by readback.
Search activation requires the independent `search_policy_adapter` capability and
per-app search permission; it grants neither agent nor tool consent.

Flatpak static access comes from the permissions worker's computed policy and
attributed layers. Settings offers only supported user-override changes and never
reimplements merge policy. Saved portal choices are separate: no saved entry is
not proof of denial or of a request never having happened. Forget removes the
stored decision; portal defaults determine later behavior.

Startup changes create user XDG autostart overrides for the next enzUI login.
System entries and unrelated groups stay untouched. Displayed review digests,
regular-file bounds and no-clobber publication guard writes. Adding an entry never
executes it. The installed session starts the systemd-generated target; no second
launcher is introduced. Session restoration remains a separate opt-in feature.

## Controllers and power

Controller discovery is event-driven; input is read only for the selected open
test. Seat access belongs to logind/udev. Vibration requires a verified active
seat and the exact device identity captured by that test. It is one bounded
rumble effect, not a persistent preference or calibration change. Potentially
blocking driver work stays in a cancellable child whose lease survives until
actual reaping; device loss, navigation and seat loss retire old completions.

GameMode distinguishes the desktop's own registration from game-owned activity.
Turning the desktop request off never unregisters another client and does not
activate an absent daemon. Changes require readback. User configuration updates
only selected general keys, preserving unrelated options and scripts.

### Animation power boost

The Shell and lock ask `dev.enzim.PowerBoost1` for a boost when motion starts:
panels, launcher, overview and window switching, compositor window and desktop
changes, lock start, waking the lock prompt, typing and unlocking. The
bus-activated root helper sets every cpufreq policy's energy-performance
preference (EPP) to `performance` for 1.5 s after the latest request, then
writes the previous value back. Clients send at most one request per 500 ms.
The helper exits after a minute without requests.

polkit grants `dev.enzim.power-boost` only to active local sessions, so any
process there, including a Flatpak with system-bus access, can keep the boost
alive by repeating requests, as power-profiles-daemon already lets it switch to
the performance profile. The helper
leaves the system alone without a writable EPP interface (acpi-cpufreq, passive
amd-pstate), under a `performance` or `power-saver` profile, with a
`performance` governor or `power` preference, and while `auto-cpufreq` or
`auto-epp` runs. It never bus-activates power-profiles-daemon. A value is
restored only if it is still `performance`, the governor is unchanged and the
profile is unchanged; otherwise the newer choice stays and boosts pause for a
minute. A marker under `/run/enzimos-power-boost` lets a restarted helper end a
boost its crashed predecessor began, under the same rule. One-shot managers
such as TLP keep working: a value they write during a boost wins.

The helper changes only EPP, not power-profiles-daemon's profile. A profile
hold would switch the ACPI platform profile and the Settings power mode on
every interaction.

Remote sharing warns from the protected per-account permission grant. This says
sharing is enabled, not that a viewer is connected. Locking revokes the session;
unlock does not resume sharing automatically. Listener, firewall, polkit and
per-account grant policy remain OS-owned. See [portal routing](installed-session.md#portals-and-remote-control)
and [compositor admission](privileged-clients.md).

## Firmware, location, Thunderbolt, disks and fingerprints

- **Device firmware** (Settings > Updates): devices and offered releases come
  from fwupd's D-Bus interface; "Check now" runs `fwupdmgr refresh` and Install
  runs `fwupdmgr update <device>`, which download, verify and ask polkit.
  Nothing is checked automatically.
- **Location** (Settings > Privacy & Security > Location): `enzimos-location-agent`, supervised
  by the shell like the polkit agent, is the only GeoClue agent the enzimOS
  policy accepts. It registers only once GeoClue runs (it never starts it) and
  caps apps at city level (Approximate) or allows nearby Wi-Fi (Precise); Off
  keeps it unregistered, so GeoClue refuses every app. Settings changes the
  choice through `dev.enzim.Location` on the session bus, or saves it in
  `enzimos-shell/location.json` when the agent is not running.
- **Thunderbolt** (Settings > Thunderbolt, only with a Thunderbolt controller):
  bolt's devices and security level; Allow enrolls a device (remembered), Forget
  removes it; bolt asks polkit.
- **Disks** (Settings > Storage & Memory): UDisks2 objects as disks, partitions and free
  space; Format, Create, Delete and Erase first unmount and lock what is open
  on the target themselves, because UDisks' `tear-down` option also edits
  fstab/crypttab and always needs an administrator. Disks holding the running
  system are read-only here; internal disks ask polkit for an administrator.
- **Fingerprints** (Settings > Users & Family): fprintd reports the reader and stores
  the enrolled fingers. The desktop asks for a password for enrollment and
  deletion. The lock screen runs the `enzimos-fingerprint` PAM service in a
  separate thread from password authentication. fprintd is stopped before sleep
  and starts again on the first attempt after waking. A password sign-in or unlock
  opens a 48-hour window in root-owned boot state. Three unsuccessful matches
  across the lock and greeter close the window until the next password.
  When the Secret Service's default collection is locked, the lock gives the
  password to oo7 first. The enzimOS greeter only offers fingerprint sign-in
  to an opted-in account with a fresh receipt. Its explicit fingerprint
  request uses a separate PAM service and records mismatches with faillock.
  The password field uses the distribution password stack. The first sign-in after a
  reboot and the first sign-in after a password change require a password.
  A password change also requires fresh authorization for fingerprint sign-in.
  An additional preference authorizes automatic keyring unlock. At the next
  password sign-in, oo7 derives the encryption key of the existing Login
  collection and the TPM protects that key. The login password remains the
  normal way to open the collection. After fingerprint authentication, the
  registered local graphical seat0 session passes only the collection key
  to oo7 over a private descriptor. Secret Service remains shared by
  sessions of the same UID. Changes to the account password or account
  identity revoke consent. Changes to the collection password or Secure Boot
  policy, TPM clear and disabling the preference invalidate the credential.
  The user can always open the keyring with its password.
  The feature covers fingerprint sign-in. TPM disk unlock leaves desktop
  authentication to the greeter. UEFI protection binds to the Secure Boot
  policy in PCR 7. NV-based unlock lacks a boot-policy binding and is off on
  boards that ship with an unlocked bootloader.
- **Administrator prompts** offer fingerprints independently of sign-in. Settings
  asks in the dialog that adds a finger. For existing prints the first successful approval with
  the user's own password schedules a notification after the prompt closes.
  Settings posts it because the protected authentication process cannot
  expose its executable to the desktop notification identity check.
  The root fingerprint service verifies a fresh password before enabling the
  preference under `/var/lib/enzimos-fingerprint-admin`. A changed password
  invalidates it. Both offers must first claim the same exclusive record.
  A refusal or dismissed notification leaves it off. A confirmed empty
  enrollment list on all attached readers clears the choice. Reader errors
  and a missing reader do not imply deletion.
  The prompt opens with the fingerprint symbol when the account opted in, the
  reader's last answer found a print and nothing shares the desktop. It does not
  wait for fprintd: a new lookup runs beside it and removes the symbol when no
  print is found. The prompt says that the reader is getting ready until
  pam_fprintd reports that it waits for a touch.
  The desktop starts a separate connection to the stock polkit socket helper
  once the prompt is visible and the root service has loaded the PAM module.
  Its abstract socket name selects the scan path. The first message must be
  the gate greeting. An unexpected password prompt disables further scans
  in this process, protecting the password failure counter.
  The desktop runs outside the login scope in a per-user unit. PAM verifies
  the live socket peer's UID, pidfd, unit and installed executable before
  resolving that user's display through logind. It requires the same account,
  one active unlocked local Wayland display on seat0, no second graphical
  login, no remote login for that account and no sharing grants before and
  after pam_fprintd. The desktop also monitors logind, sharing grants and
  session objects on the RemoteDesktop backend while a scan is pending.
  The latter check is a desktop precaution, outside the PAM trust boundary.
  Only the stock helper reports success to polkitd. Once the desktop sends
  confirmation it waits for that result without retrying the same cookie.
  Password submission starts the normal system-auth conversation immediately,
  independent of the reader. Untagged clients, including pkttyagent, and the
  setuid fallback use the password path. Login and sudo are unchanged.
  PAM cannot see the action or original requester. A touch does not attest
  to the displayed action. Requests forwarded into a local session and third-party remote
  control outside the system sharing grants cannot be identified here.
  Dialogs requiring actual key material still require the secret.
- **Saved passwords**: oo7 provides the Secret Service. In an enzUI session
  it sends every graphical password prompt, whether to unlock a keyring,
  create one or change its password, to `enzimos-keyring-prompt` over
  `dev.enzim.SecretPrompter1`. The dialog names the asking app from its
  systemd unit and accepts requests only from the owner of
  `org.freedesktop.secrets`. The GNOME prompter is not used in enzUI.
- **VPNs**: hand-added L2TP/IPsec, IKEv2, Cisco IPsec, PPTP and OpenConnect
  profiles are built from checked fields (no separators or quotes) and added
  through the NetworkManager settings service. Passwords are requested at connect time. The secret agent runs
  OpenConnect's own sign-in program (NetworkManager's auth-dialog protocol).


## Backups and previous versions

- Settings › History & Backups shows "What is backed up" (skip rebuildable
  folders, a person's exclusions, removals still waiting for the backup drive)
  and "Space" (backup drive use and limit, earlier versions and system
  snapshots on this computer, the free-space floor, where the home's space
  goes and what is not backed up). It reads `dev.enzim.History1`
  (`history_client`) and the System1 `backups` query; a drive that is not
  connected shows "Connect … to back up" instead of a failure.
- The shell checks the backup status two minutes after login and every half
  hour (`backup_notices`): a missing drive is announced once per episode, a
  failure once, a week without a backup at most weekly, a too-small space
  limit once; success is silent. What was said is kept in
  `~/.local/state/enzui/backup-notices.json`.


## Network proxy and hotspot

Network Proxy writes the desktop account's GSettings proxy configuration.
Manual mode sets a shared HTTP and HTTPS endpoint and a bypass list. Automatic
mode uses the configured HTTP(S) PAC URL. The installed desktop publishes manual
environment variables to applications launched by the desktop or activated on
its user bus. GIO clients can use the desktop ProxyResolver portal in every mode,
including compatible Flatpak applications with network access. Applications
that read environment variables at startup need a restart to pick up a change.
System services and the update verifier retain their own network policy.

Wi-Fi Hotspot uses a NetworkManager adapter with WPA2 access-point support and
prefers an idle adapter. It requires an active, unlocked local desktop. The
profile is private to that account, has autoconnect disabled, and is discarded
when the hotspot stops. Moving the Wi-Fi adapter into access-point mode can
interrupt its current Wi-Fi connection. NetworkManager supplies IPv4 address
sharing and requires its DHCP/DNS sharing backend on the installed system.
