# EnzimOS Shell

EnzimOS Shell provides the Wayland desktop, Settings, lock screen and greeter for
enzimOS. The desktop runs on a pinned Hyprland stack and includes Search, floating
and tiling modes, a window overview, a plugin sidebar, notifications and Control
Center. Shell and its companion programs use [enzUI](https://github.com/enz1m/enzui).

<p align="center">
  <a href="docs/screenshots/islands.webp"><img src="docs/screenshots/islands.webp" width="800" alt="enzimOS desktop in Islands mode, with Messages, Music and Calendar"></a>
  <br><sub>Islands mode</sub>
</p>

<p align="center">
  <img src="docs/screenshots/workspaces.webp" width="800" alt="Switching between desktops and opening the window overview">
  <br><sub>Switching desktops and the window overview</sub>
</p>

<table>
  <tr>
    <td align="center"><a href="docs/screenshots/frame.webp"><img src="docs/screenshots/frame.webp" width="260" alt="Frame mode with a Markdown document in Text beside Terminal"></a><br><sub>Frame mode</sub></td>
    <td align="center"><a href="docs/screenshots/control-center.webp"><img src="docs/screenshots/control-center.webp" width="260" alt="Control Center with Bluetooth, dark mode, tiling, volume and brightness controls"></a><br><sub>Control Center</sub></td>
    <td align="center"><a href="docs/screenshots/search.webp"><img src="docs/screenshots/search.webp" width="260" alt="Search listing a picture and a calendar event"></a><br><sub>Search</sub></td>
  </tr>
  <tr>
    <td align="center"><a href="docs/screenshots/colours-harbour.webp"><img src="docs/screenshots/colours-harbour.webp" width="260" alt="Photos and Files in deep green colours over sailing boats"></a><br><sub>Harbour colours</sub></td>
    <td align="center"><a href="docs/screenshots/colours-lavender.webp"><img src="docs/screenshots/colours-lavender.webp" width="260" alt="Mail and Reader in lavender colours over a lake"></a><br><sub>Lavender colours</sub></td>
    <td align="center"><a href="docs/screenshots/colours-rosewood.webp"><img src="docs/screenshots/colours-rosewood.webp" width="260" alt="Music and Calculator in light rosewood colours"></a><br><sub>Rosewood colours</sub></td>
  </tr>
</table>

## Overview keyboard shortcuts

With the Island overview open and Search empty, press a window's badge key to
focus it and close the overview. Each desktop numbers its windows from oldest to
newest. The first nine use **1–9**, the tenth uses **0**, and additional windows
have no digit shortcut. Use the arrow keys to move between any thumbnails and
press **Enter** to choose one. Once you start a query, digits, arrows and Enter
work in Search. To close a window, hover over its thumbnail or select it and
use its close button. On a touchscreen, tap the window caption to select it.
With Search empty, **Delete** closes the selected window.

## Build and preview

From a Wayland session, initialize the pinned sources and build the nested desktop.

```sh
scripts/setup-sources
./enzui-hypr build
./enzui-hypr build-shell
./enzui-hypr shell
```

The repository selects Rust 1.99.1 and pins the client from the public
[Phone Link repository](https://github.com/enz1m/enzimos-phone-link). Building
the full desktop also requires a C++26 compiler, CMake, Meson, Ninja, Lua, libsystemd,
systemd user services and the pinned components' native libraries. The Cargo lockfile pins the
Rust dependencies. The source lock and Git submodules pin the compositor, shader
sources, wallpaper engine and other components used for staging. [Source pins](sources.lock.json)

The default nested build root is `.build/desktop`. Runtime state is under
`$XDG_RUNTIME_DIR/enzimos-desktop`. Set `ENZUI_HYPR_BUILDROOT`,
`ENZUI_HYPR_RUNROOT` and `ENZUI_HYPR_CONFIG` to run an isolated preview alongside
another session. Use a fresh prepared root when compositor or shader pins change.

```sh
./enzui-hypr status
./enzui-hypr gpu
./enzui-hypr config-check
./enzui-hypr stop
```

A managed review runs the pinned desktop compositor, the scene plugin and the
shell's helpers under a private profile, as an installed login does. Prepare its
root once per set of pins:

```sh
ENZUI_HYPR_BUILDROOT=$PWD/.build/compositor scripts/build-desktop-compositor
ENZUI_HYPR_BUILDROOT=$PWD/.build/compositor \
    ENZUI_SIDEBAR_BUILDROOT=$PWD/.build/scene scripts/build-sidebar-scene
scripts/build-window-snapshot
scripts/build-enzwall target/debug
cargo build --locked --workspace
scripts/start-shell-platform --experimental --profile review \
    --build-root $PWD/.build/scene
```

The window snapshot helper draws window previews, and the staged Enzwall binary
runs live wallpapers; the preview starts without either. Add `--exit-with-shell`
when closing the review should close the apps it launched.
[Installed and nested session options](docs/installed-session.md)

For login UI work, `scripts/preview-greeter-cu` opens an isolated mock greeter.
[Greeter preview controls](docs/greeter-design-preview.md)

## Xwayland companion

The desktop compositor build downloads the X.Org release pinned in
[`sources.lock.json`](sources.lock.json), checks its SHA-256, and applies
`scripts/xwayland-xdnd.patch` from the pinned enzim-hyprland source. The
companion uses system libraries with no ELF RUNPATH and exports beside
`enzimos-hyprland` in `lib/enzimos-desktop/compositor/hyprland-current-build/`. It uses the
system XKB data and `xkbcomp`.

Arch builders need `curl`, `xz`, `xorgproto`, `xtrans`, `libxkbfile`,
`libxfont2`, `libxcvt`, `libxshmfence`, `libxau`, `libepoxy`, `nettle`,
`mesa`, `libbsd`, and `libei` alongside the compositor build dependencies.

To stage the desktop for packaging, use the pinned compositor and scene build,
then build and export the release from the same checkout.

```sh
scripts/build-pinned-desktop-compositor
scripts/build-release
scripts/export-desktop --compositor "$PWD/.build/pinned-desktop" \
    --bin-dir "$PWD/.build/release/bin" --destdir /path/to/desktop-export
```

To bump Xwayland, update its version, public archive URL and upstream
SHA-256 in the source lock. Port the patch in enzim-hyprland as needed and
advance the Shell gitlink and compositor pin together. Build in a fresh
root, export, and check an X11-to-Wayland drop and system Xwayland fallback
in a nested session. The export requires the companion and its license
notice to match the compositor receipt.

## Where to make changes

| Area | Source |
| --- | --- |
| Desktop runtime, bar, dock, Search, Control Center and sidebar | [shell/src](shell/src) |
| Settings entry point and page UI | [enzimos-settings](shell/src/bin/enzimos-settings.rs), [system pages](shell/src/system_pages), [settings catalog](shell/src/settings_catalog) |
| Lock screen, login and greeter | [lock/src](lock/src) |
| Compositor integration, native material and private protocols | [compositor](compositor), [protocols](protocols) |
| Default compositor configuration | [config](config) |
| Wallpaper scenes and rendering | [Enzwall](https://github.com/enz1m/enzwall) |

## Develop and validate

```sh
scripts/shell-iterate check shell
scripts/shell-iterate check settings
scripts/shell-iterate build shell
scripts/shell-iterate gate
```

Use scoped builds for iteration and the workspace gate before merging. Validate
UI changes in an isolated preview on the relevant renderer. See the
[development workflow](docs/shell-development.md), [script reference](scripts/README.md)
and [documentation index](docs/README.md).

The shell's original code is licensed under MIT. Dependencies, fonts and
wallpapers carry their own notices. [MIT license](LICENSE) · [Third-party notices](third-party/README.md)

## Community

Questions, ideas or something to show? Join the [enzimOS forum](https://forum.enzim.dev).
