# enzimOS still wallpapers

Six original designs at 3840×2160: Deep Field, Veil, Swatches, Drafting,
Glass Folds and Graphite & Paper. Each has a dark and a light file
(`enzimos-<design>-dark.webp`, `enzimos-<design>-light.webp`). Veil exists
only as a dark file. Every design carries the enzimOS mark in a bottom corner
with the release label “ALPHA” beside it, set in Archivo at width 125.

`aspects/` holds the same pictures drawn for other screen shapes:
`<name>-16x10.webp`, `-3x2`, `-4x3`, `-21x9` and the portrait `-9x16`. The
desktop, lock screen and greeter draw the variant matching each output's
shape after scale and rotation, so the mark stays in view; other shapes and
your own pictures keep the normal fill.

New profiles start with Graphite. `assets/wallpaper.png`, the picture shown
where nothing else is available, is Graphite (dark) at 1920×1080.

They are rendered by `tools/wallpapers/make-wallpapers.py` with Pillow and
numpy from fixed seeds. No photographs or downloaded artwork are included.
The Drafting label is set in JetBrains Mono and the release label in Archivo
(both SIL Open Font License, see `tools/wallpapers/fonts/`).

These original assets use the [MIT license](LICENSE), matching the workspace's
declared license. To regenerate, give the generator an output directory:

```sh
tools/wallpapers/make-wallpapers.py /path/to/output --label Alpha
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
