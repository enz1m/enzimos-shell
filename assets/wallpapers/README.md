# enzimOS still wallpapers

Six original designs at 3840×2160: Deep Field, Veil, Swatches, Drafting,
Glass Folds and Graphite & Paper. Each has a dark and a light file
(`enzimos-<design>-dark.webp`, `enzimos-<design>-light.webp`). Veil exists
only as a dark file. `assets/wallpaper.png`, the picture shown where the
default live scene is unavailable, is Deep Field (dark) at 1920×1080.

They are rendered by `tools/wallpapers/make-wallpapers.py` with Pillow and
numpy from fixed seeds. No photographs or downloaded artwork are included.
The Drafting label is set in JetBrains Mono (SIL Open Font License, see
`tools/wallpapers/fonts/`).

These original assets use the [MIT license](LICENSE), matching the workspace's
declared license. To regenerate, give the generator an output directory:

```sh
tools/wallpapers/make-wallpapers.py /path/to/output
```

Settings › Wallpaper › Still lists these pictures before the user's own. A
chosen design is read in place from the desktop and shows its light or dark
file to match the appearance. Pictures from Pictures/Wallpapers are imported
into the profile's private wallpaper cache instead. To copy the designs into
your own gallery:

```sh
scripts/install-wallpapers "$HOME/Pictures/Wallpapers"
```

Installation is explicit and never overwrites existing names.
