# Fast, scoped shell development

Use a batch of related changes before native builds. The shell includes many
executables; rebuilding all of them for a Settings-only change wastes time.

## Compositor and portal forks

The Hyprland, Aquamarine and portal submodules pin commits from the enzimOS
forks. The other compositor variants use the revisions in
[sources.lock.json](../sources.lock.json). Build scripts prepare clean
worktrees at those revisions.

To update an existing checkout, refresh its submodule URLs and pins.

```sh
git submodule sync
git submodule update --init
scripts/setup-sources
```

| Build | Hyprland branch | Aquamarine branch |
| --- | --- | --- |
| Installed desktop | `enzim` | `nested-wayland` |
| Input preview | `scoped-eis` | `nested-wayland` |
| Shared desktop | `shared-desktop` | `nested-wayland` |
| Remote session | `enzim` | `headless-render-node` |

Installed and remote-session builds produce `enz-hyprland` and `enz-hyprctl`.
The historical `desktop-unrenamed` branch is frozen. Its title-bar changes and
follow-ups are already on `enzim`. The `enzim` line also adds trusted Wayland
activation, preserves closing window contents for animation, and locates
plugin hook memory using the renamed executable.

Use a fresh build root when changing compositor pins. For local builds set
`CMAKE_BUILD_PARALLEL_LEVEL` to the number of concurrent compiler jobs the
machine can support. The default is one.

The portal builds from the `enzim` branch of the
[portal fork](https://github.com/enz1m/enzim-xdg-desktop-portal-hyprland).
`scripts/build-remote-desktop-portal` prints the output directory. It contains
the binary, the receipt, and the upstream-to-fork diff used by the package builder.
A preview whose `--shell-bin-dir` holds that binary as
`xdg-desktop-portal-enzui-remote` beside `enzui-portal` registers it as its
Hyprland portal backend, so screenshots and screen casts work on a host without
`/usr/lib/xdg-desktop-portal-hyprland`. The portal asks with `enzui-share-picker`
when that binary sits in the same directory as the portal's resolved executable,
and with `hyprland-share-picker` otherwise; a `screencopy:custom_picker_binary`
in `xdph.conf` overrides both. Copy or hard-link both binaries into the
preview's binary directory rather than symlinking the portal.

## Iteration commands

Run `scripts/setup-sources` before the first build or after a pin changes.
The iteration helper uses the lockfile and the fetched sources. It builds one
target at a time and runs subprocess fixtures serially. Use `CARGO_TARGET_DIR`
to choose a dedicated cache. To cap memory on a machine with systemd user
services, set `ENZUI_BUILD_MEMORY_MAX` to a value such as `4G`.

```sh
scripts/shell-iterate check settings
scripts/shell-iterate test settings settings_app_tests::settings_pages_publish_routable_controls
scripts/shell-iterate test lib developer_tools::tests
scripts/shell-iterate build settings
scripts/shell-iterate lint
```

Targets are `lib`, `settings` and `shell`. `check` performs type checking without
code generation/linking. Focused tests require a test-name filter and always use
`--test-threads=1` because fixtures run subprocesses and private buses. Inspect
the result count: a mistyped filter passing zero tests is not qualification.
`build settings` compiles only `enzui-settings` and its dependencies. There is
no `--bins` or release build hidden in the helper.

The lint policy matches the local framework policy in the workspace manifests.
`lint` checks the desktop workspace and the WGSL translation tool in
sequence; vendor snapshots remain dependency inputs. Test panic/print exceptions
live in `clippy.toml`. Application-internal library records are exempt from API
documentation lints so comments remain about contracts rather than field names.
Other exceptions require a local reason, including native FFI boundaries and
intentional CLI/protocol output.

Workflow:

1. Read and implement related fixes and regression tests as one batch.
2. Type-check the affected target; run its focused tests.
3. Build only the binary actually needed for native QA. For a shell-only change,
   select `shell`; do not rebuild Settings, lock or the app fleet automatically.
4. Before committing a coherent milestone, run the full required gate once:
   `scripts/shell-iterate gate`. It refuses unless `enzui-enzimos-vm.service` is
   inactive; it never stops the VM. It first denies Clippy warnings across all
   owned Rust targets and features, then runs the Shell and greeter tests with serial test fixtures.
   Desktop linting covers both production defaults and preview/report features.
5. Build/export a fresh release only at a qualified release milestone. Existing
   exported binaries, app snapshots and their receipts are not replaced or
   relabeled during iteration.

Do not batch dependent shell binaries into one native review without checking
which exact binaries changed. Keep owned QA and builds serialized. The helper
reports actual wall time and exit code; a timed-out outer invocation is not a
successful build, even if earlier tests completed.

## Expandable desktop panels

Size a popup's native window for its usable content before revealing it.
Use the fitted popup renderer for disclosure animations. Layout, paint and
the Wayland input region follow the visible card inside the reserved window.
On small outputs, cap the window at the available height and scroll the body.

## Test scope

Keep tests for distinct product behavior: persisted settings and migrations,
authentication and account guards, protocol/input bounds, asynchronous ownership,
resource cleanup, and representative layout or rendering invariants. Prefer
extending an existing scenario over adding a test for each issue or branch.
Keep a small set of representative subsystem scenarios; do not retain a separate
case for every animation phase, navigation event or stale-callback permutation.

Do not add tests that repeat implementation constants, inspect source text or icon
spellings, merely construct a widget, or check a synthetic screenshot analyzer.
Review cosmetic changes in the native preview. Keep native QA probes for actual
rendering, input and compositor behavior; do not replace them with mock pixels.
A reversible UI adjustment does not automatically need a new test.

## Compilation profiles

Only the local `enzui-shell` package enables incremental compilation in dev and
test; dependency profile settings remain unchanged. Production-like dev/native
QA keeps shell `opt-level=2`, debug=0 and the existing codegen-units. The compositor
maximize-preview composition cost is the reason not to lower native optimization
merely to make builds faster.

Shell test-only code uses `opt-level=0`, debug=0 and incremental=true. These are
correctness test executables, not visual/performance benchmark binaries. Runtime
acceptance still uses the optimized dev or release app. Use the committed Cargo lockfile for reproducible builds.

Incremental cache stays on disk in this repository's `target/debug/incremental`;
never delete a shared target wholesale. A profile change has an initial cache
cost, and an edit affecting the shell library can still rebuild many dependents
at the full gate. Dependency upgrades and release builds remain expensive.

Enzwall is an independent pinned dependency. Run its `scripts/check` in the
[Enzwall checkout](https://github.com/enz1m/enzwall) before updating the shell submodule; the shell gate does not duplicate
that workspace suite. The owned greeter preview uses a separate service/runtime
and VNC port 5929 (override with `ENZUI_GREETER_PREVIEW_VNC`), preserving the original checkout's running preview.

## Fullscreen policy

True native fullscreen fills the output and hides the top bar and Assistant
trigger on the affected output, including their input regions. Keyboard shortcuts
and explicitly opened shell controls remain available. The passive display frame
uses the top layer so native fullscreen occludes it. Custom input regions commit
independently of pixel buffer changes, allowing explicit reveals when the renderer
reuses a buffer.
Shell work-area spacing applies to maximized windows, including the preference serialized as `fullscreen_padding`.
Passive sidebar and dock edge-hover reveal is suppressed while a mapped fullscreen
window occupies the selected output and active workspace. Other outputs and
workspaces keep their own behavior. The sidebar shortcut remains an explicit
reveal. Sidebar errors wait for fullscreen to end. Hiding the idle sidebar
backing lets a fullscreen window qualify for scanout. Fullscreen and minimize
events wake sidebar policy immediately.

A fullscreen app on a visible desktop inhibits idle. Notifications holds new
banners by default while a fullscreen app occupies the active desktop on the
shell's output. Held alerts stay in the center, and critical alerts follow the
normal delivery policy. Direct scanout auto mode admits fullscreen game content.
The VRR content-type mode covers fullscreen game and video content.


A focused floating window also gets fullscreen chrome policy when its logical
box exactly matches the output and it has no server frame, either by window rule
or client decoration mode. A managed XWayland client that requests this exact
box at map time can enter floating mode with that placement. Explicit placement
rules still apply. Maximized, pinned and override-redirect windows are excluded. The compositor reports coverage transitions, and the Shell coalesces
geometry and focus changes before updating chrome. On that output the bar and
Assistant trigger hide, sidebar and dock edge reveal pause, and notifications
are held. Borderless windows retain their normal Wayland and fullscreen
protocol state. Idle inhibition, scanout and VRR use the native fullscreen
path described above.

`enzui_fullscreen_focused()` checks current focus and geometry synchronously.
The desktop shortcut map uses it for the Island overview's lone Super release
bindings. Ordinary desktop bindings, including remapped shortcuts and the
overview release, use the compositor's keyboard-shortcuts-inhibit check.

The installed desktop enables `misc:protect_fullscreen_focus`. A floating
pinned dialog with `stay_focused`, or a floating transient/modal dialog from a
background app, stays hidden and out of input routing while a game has focus.
The Shell posts a notification with a Show action for a waiting dialog. The
notification follows the critical banner policy and is withdrawn when the
dialog appears or closes. Show can raise the dialog over fullscreen. The
compositor also releases it when focus leaves fullscreen, subject to session
locks and already-active modal prompts. A background
activation waits and is then processed under the normal activation policy,
which marks the window as needing attention by default.

A fresh xdg-activation token tied to input delivered to the focused app can
present a prompt immediately. This also covers tokens delivered before the
prompt's first map. The keyring prompter forwards the token from the credential
service. Other brokers that receive no validated token wait, and the original
service can still cancel or time out its request. A modal attached to the
focused application itself follows the compositor's normal transient policy.

## Printer queues

Settings pauses a printer after its active job finishes. Waiting jobs stay in
CUPS and can be cancelled by their owners. Pause and resume use a local
PolicyKit helper, and pause requires the enzimOS CUPS build that implements
`Pause-Printer-After-Current-Job`. Settings reports an error if the operation
is unavailable. Add and remove continue to use cups-pk-helper.

A printer can reappear after removal when its DNS-SD advertisement is still
visible. Settings saves a manually added queue with a `_Manual` suffix when
discovery already claims the requested queue name. The discovered destination
keeps its original address. A same-name permanent queue or an occupied manual
name still requires the operator to choose another name.
