//! Only the pictures travel. The strip, Search and the dimming layer stay put.
use super::{
    BTreeMap, Element, Entry, Length, Message, Padding, Shell, Spread, SpreadWindow, arrange,
    assign_window_keys, picture_pixels, stack,
};
use iced::advanced::{Layout, Widget, layout, renderer, widget::Tree};
use iced::futures::{StreamExt, stream};
use iced::{Rectangle, Size, Vector, mouse};

#[derive(Debug, Clone, Copy)]
pub(super) struct Position {
    active: i64,
    other: i64,
    offset: f32,
}

impl Position {
    pub(super) fn new(active: i64, other: i64, offset: i32) -> Option<Self> {
        (offset != 0).then_some(Self {
            active,
            other,
            offset: (offset as f32 / 10000.0).clamp(-1.0, 1.0),
        })
    }

    pub(super) fn indicated(self) -> i64 {
        self.active
    }

    // The final native sample can precede the asynchronous desktop inventory.
    // Keep the destination visible until switch_page installs that inventory.
    pub(super) fn settled(active: i64, current: i64) -> Option<Self> {
        (active != current).then_some(Self {
            active,
            other: 0,
            offset: 0.0,
        })
    }

    fn offsets(self, width: f32) -> [(i64, f32); 2] {
        let x = (self.offset * width).round();
        [
            (self.active, x),
            (self.other, x - self.offset.signum() * width),
        ]
    }
}

pub(super) async fn prepare(
    root: std::path::PathBuf,
    windows: BTreeMap<i64, Vec<SpreadWindow>>,
    area: [f32; 4],
    insets: Padding,
    scale: f32,
) -> BTreeMap<i64, Vec<Entry>> {
    // Limit speculative snapshots separately from the visible desktop. Always
    // retain the geometry, even when a client cannot supply a picture.
    let mut budget = 12_000_000u64;
    let mut jobs = Vec::new();
    for (id, windows) in windows {
        let places = arrange(&windows, area, insets);
        for (window, (from, to)) in windows.into_iter().zip(places) {
            let (w, h) = picture_pixels(to, scale);
            let pixels = u64::from(w) * u64::from(h);
            let capture = pixels <= budget && jobs.len() < 32;
            if capture {
                budget -= pixels;
            }
            let root = root.clone();
            jobs.push(async move {
                let picture = if capture {
                    enzimos_shell::previews::capture_window(
                        root,
                        window.address.clone(),
                        window.title_bar,
                        w,
                        h,
                    )
                    .await
                    .ok()
                } else {
                    None
                };
                (
                    id,
                    Entry {
                        window,
                        from,
                        to,
                        picture,
                        shortcut: None,
                    },
                )
            });
        }
    }
    let mut pages = BTreeMap::<i64, Vec<Entry>>::new();
    let mut results = stream::iter(jobs).buffered(4);
    while let Some((id, entry)) = results.next().await {
        pages.entry(id).or_default().push(entry);
    }
    for entries in pages.values_mut() {
        assign_window_keys(entries);
    }
    pages
}

impl Spread {
    pub(super) fn track_position(&mut self, active: i64, other: i64, offset: i32) {
        let previous = self.native_desktop.replace(active).unwrap_or(self.desktop);
        // A newly active desktop can start one width away before the compositor
        // reports its outgoing neighbour. At the end of a swipe the same offset
        // with an unchanged active ID and no neighbour means empty space.
        let other = if other == 0 && active != previous && offset.unsigned_abs() >= 9990 {
            previous
        } else {
            other
        };
        self.position = Position::new(active, other, offset).or_else(|| {
            self.position
                .and_then(|_| Position::settled(active, self.desktop))
        });
    }

    fn layout_page(&self, entries: &mut [Entry]) {
        let rects: Vec<_> = entries.iter().map(|e| e.from).collect();
        let places = super::spread_places(&rects, self.area, self.insets);
        for (entry, rect) in entries.iter_mut().zip(places) {
            entry.to = rect;
        }
        assign_window_keys(entries);
    }

    pub(super) fn remember_move(&mut self, id: u64) {
        let Some(drop) = self.drops.placements.last() else {
            return;
        };
        let source = i64::from(drop.source);
        let destination = i64::from(drop.destination);
        let entry = if source == self.desktop {
            self.entries
                .iter()
                .find(|e| e.window.stable_id == id)
                .cloned()
        } else {
            let mut entries = self.pages.remove(&source).unwrap_or_default();
            let moved = entries
                .iter()
                .position(|e| e.window.stable_id == id)
                .map(|i| entries.remove(i));
            self.layout_page(&mut entries);
            self.pages.insert(source, entries);
            moved
        };
        if let Some(entry) = entry {
            let mut entries = if destination == self.desktop {
                std::mem::take(&mut self.entries)
            } else {
                self.pages.remove(&destination).unwrap_or_default()
            };
            if !entries.iter().any(|e| e.window.stable_id == id) {
                entries.push(entry);
                self.layout_page(&mut entries);
            }
            if destination == self.desktop {
                self.entries = entries;
            } else {
                self.pages.insert(destination, entries);
            }
        }
    }

    pub(super) fn prune_pages(&mut self, live: &std::collections::HashSet<u64>) {
        for (id, mut entries) in std::mem::take(&mut self.pages) {
            let count = entries.len();
            entries.retain(|entry| live.contains(&entry.window.stable_id));
            if entries.len() != count {
                self.layout_page(&mut entries);
            }
            self.pages.insert(id, entries);
        }
    }

    pub(super) fn switch_page(&mut self, desktop: i64, empty: bool) -> bool {
        let incoming = if empty {
            Vec::new()
        } else if let Some(entries) = self.pages.remove(&desktop) {
            entries
        } else {
            return false;
        };
        let mut outgoing = std::mem::replace(&mut self.entries, incoming);
        outgoing.retain(|entry| !self.entry_gone(entry));
        self.layout_page(&mut outgoing);
        self.pages.insert(self.desktop, outgoing);
        if self.position.is_some_and(|p| p.offset == 0.0) {
            self.position = None;
        }
        // The inventory can switch before the first native position arrives.
        self.native_desktop.get_or_insert(self.desktop);
        self.desktop = desktop;
        self.selected = None;
        self.hovered = None;
        self.close = Default::default();
        self.started = None;
        self.frames.set(None);
        true
    }
}

impl Shell {
    pub(super) fn sliding_pages(
        &self,
        position: Position,
        palette: &enzui_theme::Palette,
    ) -> Element<'_, Message> {
        let mut pages = Vec::new();
        for (id, x) in position.offsets(self.spread.area[2]) {
            let entries = if id == self.spread.desktop {
                &self.spread.entries
            } else if let Some(entries) = self.spread.pages.get(&id) {
                entries
            } else {
                continue;
            };
            let mut tiles = Vec::new();
            self.resting_tiles(entries, palette, &mut tiles);
            pages.push(Element::new(Page {
                x,
                contents: stack(tiles).width(Length::Fill).height(Length::Fill).into(),
            }));
        }
        stack(pages).width(Length::Fill).height(Length::Fill).into()
    }
}

// Translate after layout. Laying out a page at the visible width would
// shrink each tile as it crossed the edge of the output.
struct Page<'a> {
    x: f32,
    contents: Element<'a, Message>,
}
impl Widget<Message, iced::Theme, iced::Renderer> for Page<'_> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }
    fn diff(&mut self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_mut(&mut self.contents));
    }
    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) {
        tree.size = limits.max();
        self.contents
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        tree.children[0].translation = Vector::new(self.x, 0.0);
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.contents.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout.child(&tree.children, 0),
            mouse::Cursor::Unavailable,
            viewport,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_swipe_never_reuses_the_previous_desktop() {
        let mut spread = Spread {
            desktop: 1,
            ..Spread::default()
        };
        // Inventory arrives first on the initial switch. The outgoing page is
        // still needed for the first frame, even without an explicit neighbour.
        assert!(spread.switch_page(2, true));
        spread.track_position(2, 0, 10000);
        assert_eq!(spread.position.unwrap().offsets(1440.0)[1], (1, 0.0));
        spread.track_position(2, 1, 3500);
        spread.track_position(2, 0, 0);
        assert!(spread.position.is_none());

        // Swipe again, this time into a new desktop with no windows.
        for offset in [-2500, -9800, -9990, -9998, -10000] {
            spread.track_position(2, 0, offset);
            assert_eq!(spread.position.unwrap().other, 0);
        }
        spread.track_position(3, 0, 0);
        assert_eq!(spread.position.unwrap().indicated(), 3);
        assert!(spread.switch_page(3, true));
        assert!(spread.position.is_none());
    }

    #[test]
    fn native_offsets_are_continuous_across_finger_lift() {
        let before = Position::new(1, 2, -6500).unwrap().offsets(1440.0);
        let after = Position::new(2, 1, 3500).unwrap().offsets(1440.0);
        assert_eq!(before, [after[1], after[0]]);
        assert!(Position::new(2, 0, 0).is_none());
        let waiting = Position::settled(2, 1).unwrap();
        assert_eq!(waiting.offsets(1440.0)[0], (2, 0.0));
        assert!(Position::settled(2, 2).is_none());
    }
}
