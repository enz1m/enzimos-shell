# enzimOS still wallpapers

Thirteen original designs at 3840×2160. Deep Field, Veil, Swatches, Drafting,
Glass Folds and Graphite & Paper each have a dark and a light file
(`enzimos-<design>-dark.webp`, `enzimos-<design>-light.webp`), except Veil,
which is one dark file. Lemons, Lagoon, Retro, Silk, Atoll, Tiles and Tulips are
colourful drawings with one file for both appearances. Every design carries the enzimOS
mark in a bottom corner.
The bundled set omits the release label so it can stay in use across releases.

`aspects/` holds the same pictures drawn for other screen shapes:
`<name>-16x10.webp`, `-3x2`, `-4x3`, `-21x9` and the portrait `-9x16`. The
desktop, lock screen and greeter draw the variant matching each output's
shape after scale and rotation, so the mark stays in view; other shapes and
your own pictures keep the normal fill.

New profiles start with Graphite. `assets/wallpaper.png`, the picture shown
where nothing else is available, is Graphite (dark) at 1920×1080.

`desktops/` holds sets with another picture on each desktop: six per set, and
desktop 7 starts again with the first. The files are
`enzimos-<set>-<place>.webp` for 16:9 and `enzimos-<set>-<place>-<shape>.webp`
for 16x10, 3x2, 4x3 and 9x16, with places 1 to 6. In `lagoon`, `silk`,
`retro` and `atoll` one picture runs on across all six; in `lemons` the fruit and
in `tiles` the pattern changes at each edge. Neighbouring pictures of one shape meet at the sides, so never cut
the sides: for another screen shape, take the next narrower one and cut from
the top, which also keeps the mark. `enzimos-<set>-tile.webp` is the picture
for the wallpaper chooser: desktop 1, a clear gap and the start of desktop 2.

They are rendered by `tools/wallpapers/make-wallpapers.py` with Pillow and
numpy from fixed seeds. The colourful drawings are vector pictures from
`tools/wallpapers/drawings.py` and `loops.py`, which rsvg-convert turns into
pixels; Atoll is computed directly. No
photographs or downloaded artwork are included.
The Drafting label uses JetBrains Mono. Optional labels use Archivo. Both
fonts use the SIL Open Font License (see `tools/wallpapers/fonts/`).

These original assets use the [MIT license](LICENSE), matching the workspace's
declared license. To regenerate, give the generator an output directory:

```sh
tools/wallpapers/make-wallpapers.py /path/to/output
tools/wallpapers/make-wallpapers.py /path/to/output --loops lagoon silk lemons retro atoll tiles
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
