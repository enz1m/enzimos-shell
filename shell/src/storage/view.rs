use super::*;
use enzimos_shell::disks::{Disk, size_text};
use enzui_core::placement::{Alignment as PlaceAlign, Placement, Side};
use enzui_theme::WeightRung;
use enzui_widgets::enz_text;
use enzui_widgets::{
    anchored_overlay::dismissible_anchored_menu,
    button::{ButtonKind, ButtonSize, enz_button},
    card::enz_card,
    enz_icon,
    menu::enz_menu,
    menu_row::enz_menu_row,
    pressable::{PressableStyle, enz_pressable},
    progress_bar::enz_progress_bar,
    responsive::enz_responsive,
    toolbar_icon::enz_toolbar_icon,
};
use iced::widget::canvas::{self, Frame, Path, Program, Stroke};
use iced::widget::{Space, column, container, row, stack};
use iced::{
    Alignment, Border, Color, Length, Padding, Point, Rectangle, Renderer, Size, Theme, mouse,
};
use std::f32::consts::TAU;

type El<'a> = iced::Element<'a, Message>;
fn size_label(n: f32) -> String {
    size_text(n as u64)
}
impl super::Report {
    fn current(&self) -> bool {
        // Everyday writes move the total a little all the time.
        self.time != 0
            && self.total == self.live.0
            && self.used.abs_diff(self.live.1) <= self.total / 50
    }
}
fn dated(r: &super::Report) -> String {
    chrono::DateTime::from_timestamp(r.time, 0)
        .map(|d| {
            format!(
                "{} · {}",
                super::super::system_pages::backups::when(&d.to_rfc3339(), chrono::Local::now()),
                size_text(r.total)
            )
        })
        .unwrap_or_default()
}
fn join(way: &[usize], index: usize) -> Way {
    let mut result = way.to_vec();
    result.push(index);
    result
}
fn block<'a>(width: impl Into<Length>, height: f32, color: Color, radius: f32) -> El<'a> {
    container(Space::new())
        .width(width)
        .height(height)
        .style(move |_| container::Style {
            background: Some(color.into()),
            border: Border {
                radius: radius.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}
const LIGHT: [[u32; 7]; 3] = [
    [
        0x0464CE, 0xBB580B, 0x05755D, 0x855BDC, 0x836205, 0xC44680, 0x02781E,
    ],
    [
        0x0D6EDE, 0xCC6006, 0x118067, 0x9066E9, 0x906B03, 0xD0518B, 0x138327,
    ],
    [
        0x227BED, 0xDC6E21, 0x008F72, 0x9D74F8, 0x9F7807, 0xE06099, 0x289035,
    ],
];
const DARK: [[u32; 7]; 3] = [
    [
        0x4F98FD, 0xF5853E, 0x03AC8A, 0xAF91FD, 0xBF9111, 0xFA77B0, 0x47AB50,
    ],
    [
        0x388DFD, 0xE97A31, 0x0DA081, 0xA782FF, 0xB38704, 0xEE6CA5, 0x3CA146,
    ],
    [
        0x2880F2, 0xDC6E22, 0x109376, 0x9D74F8, 0xA57C04, 0xE06099, 0x2E953A,
    ],
];
const GRAY_LIGHT: [u32; 3] = [0x666B75, 0x757B86, 0x838994];
const GRAY_DARK: [u32; 3] = [0xA6ABB5, 0x989DA8, 0x8A909B];
fn ink(hue: Option<usize>, shade: usize, dark: bool) -> Color {
    let shade = shade.min(2);
    let hex = match (hue, dark) {
        (Some(hue), false) => LIGHT[shade][hue],
        (Some(hue), true) => DARK[shade][hue],
        (None, false) => GRAY_LIGHT[shade],
        (None, true) => GRAY_DARK[shade],
    };
    Color::from_rgb8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

fn shade(way: Option<&Way>) -> usize {
    match way {
        None => 1,
        Some(way) if *way == [3] => 2,
        Some(way) if *way == [4] => 1,
        Some(way) if way.len() < 2 || way.len() == 2 && way[0] == 0 => 0,
        Some(way) => (way.len() - 1 + way[way.len() - 1]) % 3,
    }
}

impl State {
    fn ring_name(&self, way: &[usize]) -> String {
        let name = &self.node(way).name;
        tr(match way {
            [1, _, ..] => "shell-disks-type-basic-data",
            [2, _] => match name.as_str() {
                "swap" => "shell-storage-swap",
                "usr" | "bin" | "opt" | "sbin" => "shell-storage-programs",
                "etc" => "shell-settings",
                "var" => "shell-disks-type-basic-data",
                _ => "shell-system-files",
            },
            [2, _, _, ..] => "shell-system-files",
            _ => return name.clone(),
        })
        .into()
    }
    fn hue(&self, way: &[usize]) -> Option<usize> {
        self.node(&way[..way.len().min(if way.first() == Some(&0) { 2 } else { 1 })])
            .hue
            .filter(|h| *h < 7)
    }
}

#[derive(Clone)]
struct Slice {
    name: String,
    way: Option<Way>,
    size: f32,
    count: u32,
}

fn slices(state: &State, way: &[usize], least: f32) -> Vec<Slice> {
    let folder = state.node(way);
    let mut all: Vec<Slice> = (0..folder.kids.len())
        .map(|at| {
            let way = join(way, at);
            Slice {
                name: folder.kids[at].name.clone(),
                size: state.size(&way),
                count: 0,
                way: Some(way),
            }
        })
        .filter(|slice| slice.size > 0.0)
        .collect();
    let known = folder
        .kids
        .iter()
        .fold(0u64, |sum, n| sum.saturating_add(n.size));
    let mut rest = Slice {
        name: tr("shell-disks-fs-other").into(),
        way: None,
        size: folder.size.saturating_sub(known) as f32,
        count: folder.more,
    };
    if folder.kids.is_empty() {
        return Vec::new();
    }
    all.retain(|slice| {
        let keep = way.is_empty() || slice.size >= least;
        if !keep {
            rest.size += slice.size;
            rest.count = rest.count.saturating_add(1);
        }
        keep
    });
    all.sort_by(|a, b| b.size.total_cmp(&a.size));
    if rest.size > 0.0 && !way.is_empty() {
        all.push(rest);
    }
    all
}

#[derive(Clone)]
struct Seg {
    active: bool,
    name: String,
    way: Option<Way>,
    level: usize,
    from: f32,
    to: f32,
    color: Color,
}
struct Ring {
    segs: Vec<Seg>,
    hover: Option<Way>,

    way: Way,

    edges: [f32; 4],
    gap: Color,
    track: Color,
    line: Color,
    label: Color,
}

fn edges(levels: usize) -> [f32; 4] {
    match levels {
        0 | 1 => [0.52, 1.0, 1.0, 1.0],
        2 => [0.42, 0.74, 1.0, 1.0],
        _ => [0.36, 0.62, 0.83, 1.0],
    }
}
fn depth(folder: &Node) -> usize {
    folder
        .kids
        .iter()
        .map(|kid| 1 + depth(kid))
        .max()
        .unwrap_or(0)
}

fn wedge(center: Point, inner: f32, outer: f32, from: f32, to: f32) -> Path {
    let edge = |radius: f32| (1.0 / radius).min((to - from) * 0.35);
    let at = |radius: f32, angle: f32| {
        Point::new(
            center.x + radius * angle.cos(),
            center.y + radius * angle.sin(),
        )
    };
    Path::new(|path| {
        let steps = (((to - from) / 0.02).ceil() as usize).max(2);
        for (radius, back) in [(outer, false), (inner, true)] {
            let (a, b) = (from + edge(radius), to - edge(radius));
            for step in 0..=steps {
                let t = step as f32 / steps as f32;
                let t = if back { 1.0 - t } else { t };
                let point = at(radius, a + (b - a) * t);
                if step == 0 && !back {
                    path.move_to(point);
                } else {
                    path.line_to(point);
                }
            }
        }
        path.close();
    })
}
impl Ring {
    fn radii(&self, size: Size, level: usize) -> (f32, f32) {
        let radius = size.width.min(size.height) / 2.0 - 2.0;
        (
            radius * self.edges[level] + 1.0,
            radius * self.edges[level + 1] - 1.0,
        )
    }
    fn hit(&self, bounds: Rectangle, cursor: mouse::Cursor) -> Option<Option<&Seg>> {
        let point = cursor.position_in(bounds)?;
        let (x, y) = (point.x - bounds.width / 2.0, point.y - bounds.height / 2.0);
        let radius = x.hypot(y) / (bounds.width.min(bounds.height) / 2.0 - 2.0);
        if radius < self.edges[0] {
            return Some(None);
        }
        let level = self.edges[1..].iter().position(|edge| radius < *edge)?;
        let angle = (y.atan2(x) + TAU / 4.0).rem_euclid(TAU) - TAU / 4.0;
        self.segs
            .iter()
            .find(|seg| seg.level == level && seg.from <= angle && angle < seg.to)
            .map(Some)
    }
}
impl Program<Message> for Ring {
    type State = ();
    fn update(
        &self,
        (): &mut (),
        event: &iced::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        use iced::Event;
        match event {
            Event::Mouse(mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft) => {
                let over = self
                    .hit(bounds, cursor)
                    .flatten()
                    .and_then(|seg| seg.way.clone());
                (over != self.hover).then(|| canvas::Action::publish(go(Step::Hover(over))))
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                match self.hit(bounds, cursor)? {
                    None => {
                        let mut up = self.way.clone();
                        up.pop()?;
                        Some(canvas::Action::publish(go(Step::Enter(up))).and_capture())
                    }
                    Some(seg) => {
                        if !seg.active {
                            return None;
                        }
                        let way = seg.way.clone()?;
                        let step = Step::Enter(way);
                        Some(canvas::Action::publish(go(step)).and_capture())
                    }
                }
            }
            _ => None,
        }
    }
    fn mouse_interaction(
        &self,
        (): &(),
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        match self.hit(bounds, cursor) {
            Some(Some(seg)) if seg.active => mouse::Interaction::Pointer,
            Some(None) if !self.way.is_empty() => mouse::Interaction::Pointer,
            _ => mouse::Interaction::default(),
        }
    }
    fn draw(
        &self,
        (): &(),
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let center = Point::new(bounds.width / 2.0, bounds.height / 2.0);
        let (inner, outer) = self.radii(bounds.size(), 0);
        let done = self
            .segs
            .iter()
            .filter(|seg| seg.level == 0)
            .map(|seg| seg.to)
            .fold(-TAU / 4.0, f32::max);
        if done < TAU * 0.75 - 0.02 {
            frame.fill(&wedge(center, inner, outer, done, TAU * 0.75), self.track);
        }
        for seg in &self.segs {
            let (inner, outer) = self.radii(bounds.size(), seg.level);
            frame.fill(&wedge(center, inner, outer, seg.from, seg.to), seg.color);
        }

        if let Some(mark) = &self.hover
            && let Some(seg) = self.segs.iter().find(|seg| seg.way.as_ref() == Some(mark))
        {
            let (inner, outer) = self.radii(bounds.size(), seg.level);
            let path = wedge(center, inner, outer, seg.from, seg.to);
            frame.stroke(
                &path,
                Stroke::default().with_width(5.0).with_color(self.gap),
            );
            frame.stroke(
                &path,
                Stroke::default().with_width(2.5).with_color(self.line),
            );
        }
        for seg in &self.segs {
            let (inner, outer) = self.radii(bounds.size(), seg.level);
            let (middle, angle) = ((inner + outer) / 2.0, (seg.from + seg.to) / 2.0);
            let at = Point::new(
                center.x + middle * angle.cos(),
                center.y + middle * angle.sin(),
            );
            let half = Size::new(seg.name.chars().count() as f32 * 3.15 + 3.0, 7.5);
            let fits = [-1.0, 0.0, 1.0].iter().all(|x| {
                [-1.0, 1.0].iter().all(|y| {
                    let (x, y) = (
                        at.x + x * half.width - center.x,
                        at.y + y * half.height - center.y,
                    );
                    let turn = (y.atan2(x) - seg.from).rem_euclid(TAU);
                    let radius = x.hypot(y);
                    radius > inner + 1.0 && radius < outer - 1.0 && turn < seg.to - seg.from
                })
            });
            if fits {
                frame.fill_text(canvas::Text {
                    content: seg.name.clone(),
                    position: at,
                    color: self.label,
                    size: 11.5.into(),
                    align_x: iced::advanced::text::Alignment::Center,
                    align_y: iced::alignment::Vertical::Center,
                    font: iced::Font {
                        weight: iced::font::Weight::Semibold,
                        ..iced::Font::default()
                    },
                    ..canvas::Text::default()
                });
            }
        }
        vec![frame.into_geometry()]
    }
}

impl SettingsApp {
    fn text<'a>(&self, text: impl Into<String>, size: f32) -> El<'a> {
        enz_text(text.into())
            .size_px(self.text_px(size))
            .into_element()
    }
    fn strong<'a>(&self, text: impl Into<String>, size: f32) -> El<'a> {
        enz_text(text.into())
            .size_px(self.text_px(size))
            .weight_rung(WeightRung::Semibold)
            .into_element()
    }
    fn quiet<'a>(&self, text: impl Into<String>, size: f32) -> El<'a> {
        enz_text(text.into())
            .size_px(self.text_px(size))
            .muted_on(self.tokens().palette.surface)
            .into_element()
    }
    fn dark(&self) -> bool {
        self.tokens().palette.is_dark()
    }
    fn button(
        label: &'static str,
        step: Step,
    ) -> enzui_widgets::button::EnzButton<'static, Message> {
        enz_button(label, go(step)).size(ButtonSize::Lg)
    }
    fn button_id(
        button: enzui_widgets::button::EnzButton<'static, Message>,
        id: &str,
    ) -> El<'static> {
        button
            .id(format!("storage-storage-{id}").into())
            .into_element()
    }
    fn ring<'a>(&self, state: &State, side: f32) -> El<'a> {
        let palette = self.tokens().palette;
        let dark = self.dark();
        let root = &state.way;
        let total = state.size(root).max(1.0);
        let mut segs = Vec::new();

        let mut todo = vec![(root.clone(), -TAU / 4.0, 0usize)];
        while let Some((way, start, level)) = todo.pop() {
            let mut angle = start;
            let parts = slices(state, &way, total * 0.017);
            for part in parts {
                let sweep = part.size / total * TAU;
                if sweep > 0.028 {
                    let hue = part.way.as_ref().and_then(|way| self.storage.hue(way));
                    segs.push(Seg {
                        active: !state.running()
                            && part
                                .way
                                .as_ref()
                                .is_some_and(|w| !state.node(w).kids.is_empty()),
                        name: part.way.as_ref().map_or(part.name, |w| state.ring_name(w)),
                        way: part.way.clone(),
                        level,
                        from: angle,
                        to: angle + sweep,
                        color: ink(hue, shade(part.way.as_ref()), dark),
                    });
                    if let Some(way) = part.way
                        && level < 2
                    {
                        todo.push((way, angle, level + 1));
                    }
                }
                angle += sweep;
            }
        }
        let edges = edges(depth(state.node(root)));
        let shown = state.hover.clone().filter(|way| way.len() > root.len());
        let (name, size, note) = match &shown {
            Some(way) => (
                state.ring_name(way),
                size_label(state.size(way)),
                format!("{:.0}%", state.size(way) / total * 100.0),
            ),
            None if root.is_empty() => (
                tr("shell-in-use").to_owned(),
                size_label(state.size(root)),
                format!("/ {}", size_text(state.report.total)),
            ),
            None => (
                state.ring_name(root),
                size_label(state.size(root)),
                String::new(),
            ),
        };
        let mut middle = column![]
            .align_x(Alignment::Center)
            .spacing(3)
            .width(side * edges[0] * 0.92);
        if shown.is_none() && !root.is_empty() {
            middle = middle.push(enz_icon("chevron-left").size(18.0).into_element());
        }
        middle = middle
            .push(self.text(name, 13.0))
            .push(self.strong(size, if side > 340.0 { 21.0 } else { 18.0 }));
        if !note.is_empty() {
            middle = middle.push(self.quiet(note, 11.0));
        }
        let ring = Ring {
            segs,
            hover: state.hover.clone(),

            way: root.clone(),

            edges,
            gap: palette.background,
            track: if dark {
                Color::from_rgb8(0x45, 0x45, 0x49)
            } else {
                Color::from_rgb8(0xDD, 0xDF, 0xE4)
            },
            line: palette.text,
            label: if dark {
                Color::from_rgb8(0x10, 0x12, 0x16)
            } else {
                Color::WHITE
            },
        };
        stack![
            canvas::Canvas::new(ring).width(side).height(side),
            container(middle).center(Length::Fill),
        ]
        .width(side)
        .height(side)
        .into()
    }

    fn folder_icon<'a>(&self, way: Option<&Way>, size: f32) -> El<'a> {
        let name = match way.map(Vec::as_slice) {
            Some([0]) => "house",
            Some([1]) => "layout-grid",
            Some([2]) => "settings",
            Some([3]) => "history",
            Some([4]) => "ellipsis",
            Some([5]) => "users",

            Some([1, ..]) => "package",
            None => "ellipsis",
            _ => "folder",
        };
        enz_icon(name).size(size).into_element()
    }

    fn key<'a>(&self, way: Option<&Way>) -> El<'a> {
        block(
            4.0,
            18.0,
            ink(
                way.and_then(|way| self.storage.hue(way)),
                shade(way),
                self.dark(),
            ),
            2.0,
        )
    }
    fn folder_menu<'a>(&self, way: &Way) -> El<'a> {
        let mut menu = enz_menu();
        if !self.storage.node(way).kids.is_empty() {
            menu = menu.push(
                enz_menu_row(tr("shell-storage-inside"), go(Step::Enter(way.clone())))
                    .icon("corner-down-right")
                    .into_element(),
            );
        }
        menu = if way.first() == Some(&1) {
            menu.push(
                enz_menu_row(tr("shell-storage-apps"), go(Step::Apps))
                    .icon("layout-grid")
                    .into_element(),
            )
        } else if *way == [3] {
            if self.offers(enzimos_shell::platform::Feature::Updates) {
                menu = menu.push(
                    enz_menu_row(
                        tr("shell-storage-history"),
                        Message::Reveal("updates/generations"),
                    )
                    .icon("history")
                    .into_element(),
                );
            }
            menu.push(
                enz_menu_row(tr("shell-snapshots"), Message::Reveal("backups/history"))
                    .icon("history")
                    .into_element(),
            )
        } else {
            menu.push(
                enz_menu_row(tr("shell-storage-open"), go(Step::Files(way.clone())))
                    .icon("folder-open")
                    .into_element(),
            )
        };
        menu.into_element()
    }

    fn folder_row<'a>(&self, state: &State, slice: &Slice) -> El<'a> {
        let way = slice.way.clone();
        let mut line = row![].spacing(12).align_y(Alignment::Center);
        line = line
            .push(self.key(way.as_ref()))
            .push(self.folder_icon(way.as_ref(), 18.0))
            .push(
                enz_text(slice.name.clone())
                    .size_px(self.text_px(13.0))
                    .single_line_elided()
                    .width(Length::Fill)
                    .into_element(),
            );
        if slice.way.is_none() && slice.count > 0 {
            line = line.push(self.quiet(format!("({})", slice.count), 12.0));
        }
        line = line.push(self.quiet(size_label(slice.size), 13.0));
        if !state.running() {
            line = line.push(
                match way.clone().filter(|w| matches!(w.first(), Some(0 | 1 | 3))) {
                    Some(way) => {
                        let open = state.menu.as_ref() == Some(&way);
                        let button = enz_toolbar_icon(
                            "ellipsis",
                            go(Step::Menu(Some(way.clone()))),
                        )
                        .aria_label(
                            enzimos_shell::tr!("shell-a11y-options-for","arg0"=>slice.name.clone()),
                        )
                        .into_element();
                        dismissible_anchored_menu(
                            button,
                            open.then(|| self.folder_menu(&way)),
                            Placement::new(Side::Bottom).alignment(PlaceAlign::End),
                            || go(Step::Menu(None)),
                        )
                    }
                    None => Space::new().width(28).into(),
                },
            );
        }
        let lit = way.as_ref().is_some_and(|way| {
            state
                .hover
                .as_ref()
                .is_some_and(|over| over.starts_with(way))
        });
        let Some(target) = way.filter(|w| {
            !state.running()
                && (matches!(w.first(), Some(0 | 1 | 3)) || !state.node(w).kids.is_empty())
        }) else {
            return container(line)
                .padding([0, 10])
                .height(36)
                .align_y(Alignment::Center)
                .into();
        };
        let step = if !state.node(&target).kids.is_empty() {
            Step::Enter(target.clone())
        } else if target[0] == 1 {
            Step::Apps
        } else if target == [3] {
            Step::Menu(Some(target.clone()))
        } else {
            Step::Files(target.clone())
        };
        enz_pressable(line.width(Length::Fill).into(), go(step))
            .style(PressableStyle::Row)
            .selected(lit)
            .padding(Padding::from([0, 10]))
            .min_height(36.0)
            .min_height_center()
            .width(Length::Fill)
            .aria_label(format!("{} {}", slice.name, size_label(slice.size)))
            .id(format!("storage-folder-{target:?}").into())
            .into_element()
    }
    fn folder_list<'a>(&self, state: &State) -> El<'a> {
        let total = state.size(&state.way);
        let mut list = column![].spacing(2);
        for slice in slices(state, &state.way, total * 0.017) {
            list = list.push(self.folder_row(state, &slice));
        }
        list.into()
    }
    fn trail<'a>(&self, state: &State) -> El<'a> {
        let mut names = vec![
            tr(if state.on_home {
                "shell-disk"
            } else {
                "shell-storage-disk"
            })
            .to_owned(),
        ];
        for end in 1..=state.way.len() {
            names.push(state.node(&state.way[..end]).name.clone());
        }
        let last = names.len() - 1;
        let mut trail = row![].spacing(4).align_y(Alignment::Center);
        for (at, name) in names.into_iter().enumerate() {
            if at == last {
                trail = trail.push(container(self.strong(name, 14.0)).padding([0, 6]));
            } else {
                trail = trail
                    .push(
                        enz_pressable(
                            self.quiet(name.clone(), 14.0),
                            go(Step::Enter(state.way[..at].to_vec())),
                        )
                        .style(PressableStyle::Plain)
                        .padding([4, 6])
                        .width(Length::Shrink)
                        .aria_label(name)
                        .id(format!("storage-trail-{at}").into())
                        .into_element(),
                    )
                    .push(enz_icon("chevron-right").size(14.0).into_element());
            }
        }
        trail.into()
    }

    fn working<'a>(&self, state: &State, tip: &'static str) -> El<'a> {
        let p = (state.size(&[]) / state.report.used.max(1) as f32).min(1.0);
        let place = state.place.clone();
        column![
            row![
                column![
                    self.strong(
                        tr(if state.on_home {
                            "shell-home"
                        } else {
                            "shell-storage-running"
                        }),
                        14.0
                    ),
                    self.quiet(tip, 12.0),
                ]
                .spacing(3)
                .width(Length::Fill),
                Self::button_id(
                    Self::button(tr("shell-stop"), Step::Stop).kind(ButtonKind::Secondary),
                    "stop"
                ),
            ]
            .spacing(16)
            .align_y(Alignment::Center),
            enz_progress_bar(p).bar_height(6.0).into_element(),
            row![
                container(self.quiet(place, 12.0)).width(Length::Fill),
                self.quiet(
                    format!(
                        "{} / {}",
                        size_label(state.size(&[])),
                        size_text(state.report.used)
                    ),
                    12.0
                ),
            ],
        ]
        .spacing(10)
        .into()
    }
    fn storage_bar<'a>(&self, height: f32) -> El<'a> {
        let dark = self.dark();
        let mut bar = row![].spacing(2).height(height);

        let r = &self.storage.report;
        let portion = |n: u64| {
            Length::FillPortion(((n as f64 / r.live.0.max(1) as f64 * 10000.) as u16).max(1))
        };
        if !r.current() {
            bar = bar.push(block(portion(r.live.1), height, ink(Some(0), 0, dark), 3.0));
        } else {
            for (at, kid) in r.root.kids.iter().enumerate().filter(|(_, n)| n.size > 0) {
                bar = bar.push(block(
                    portion(kid.size),
                    height,
                    ink(self.storage.hue(&[at]), shade(Some(&vec![at])), dark),
                    3.,
                ));
            }
        }
        let track = if dark {
            Color::from_rgb8(0x4B, 0x4B, 0x50)
        } else {
            Color::from_rgb8(0xDD, 0xDF, 0xE4)
        };
        if r.live.2 > 0 {
            bar = bar.push(block(portion(r.live.2), height, track, 3.0));
        }
        container(bar)
            .clip(true)
            .style(|_| container::Style {
                border: Border {
                    radius: 7.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .into()
    }
    fn disk_legend<'a>(&self, wide: bool) -> El<'a> {
        let r = &self.storage.report;
        let mut items = Vec::new();
        let mut item = |name: String, n, h, shade| {
            items.push(El::from(
                row![
                    container(block(10., 10., ink(h, shade, self.dark()), 3.))
                        .padding(Padding::ZERO.top(4)),
                    column![self.quiet(name, 12.), self.strong(size_text(n), 14.)].spacing(2)
                ]
                .spacing(8)
                .width(Length::Fill),
            ));
        };
        if !r.current() {
            item(tr("shell-in-use").into(), r.live.1, Some(0), 0);
        } else {
            for (at, kid) in r.root.kids.iter().enumerate().filter(|(_, n)| n.size > 0) {
                item(
                    kid.name.clone(),
                    kid.size,
                    self.storage.hue(&[at]),
                    shade(Some(&vec![at])),
                );
            }
        }
        let mut rows = column![].spacing(12);
        while !items.is_empty() {
            let count = items.len().min(if wide { 5 } else { 2 });
            rows = rows.push(iced::widget::Row::with_children(items.drain(..count)).spacing(12));
        }
        rows.into()
    }
    fn other_drives<'a>(&self, drives: &[Disk], space: &DriveSpace) -> Option<El<'a>> {
        let mut list = column![].spacing(2);
        let mut any = false;
        for disk in drives {
            let home = disk.partitions.iter().find(|p| {
                p.mounts.iter().any(|m| m == "/home") && !p.mounts.iter().any(|m| m == "/")
            });
            if disk.system && home.is_none() {
                continue;
            }
            let name = if home.is_some() {
                format!("{} · {}", tr("shell-home"), disk.name)
            } else {
                disk.name.clone()
            };
            any = true;
            let (size, bar) = match space.get(&disk.path) {
                Some(&(total, free)) => {
                    let part = (total.saturating_sub(free) as f64 / total as f64 * 1000.) as u16;
                    let track = if self.dark() {
                        Color::from_rgb8(0x55, 0x55, 0x5a)
                    } else {
                        Color::from_rgb8(0xdd, 0xdf, 0xe4)
                    };
                    let bar = container(
                        row![
                            block(
                                Length::FillPortion(part.max(1)),
                                6.,
                                self.tokens().palette.accent,
                                3.
                            ),
                            block(Length::FillPortion((1000 - part).max(1)), 6., track, 3.)
                        ]
                        .spacing(2),
                    )
                    .width(110);
                    (
                        enzimos_shell::tr!("shell-storage-free","size"=>size_text(free)),
                        Some(bar),
                    )
                }
                None => (size_text(home.map_or(disk.size, |p| p.size)), None),
            };
            let icon = if disk.bus.eq_ignore_ascii_case("usb") {
                "usb"
            } else {
                "hard-drive"
            };
            list = list.push(
                enz_pressable(
                    row![
                        enz_icon(icon).size(20.0).into_element(),
                        self.text(name.clone(), 13.0),
                        Space::new().width(Length::Fill),
                        self.quiet(size.clone(), 13.0),
                        bar,
                        enz_icon("chevron-right").size(16.0).into_element(),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center)
                    .width(Length::Fill)
                    .into(),
                    go(Step::Drive(disk.path.clone())),
                )
                .style(PressableStyle::Row)
                .padding([0, 12])
                .min_height(44.0)
                .min_height_center()
                .width(Length::Fill)
                .aria_label(format!("{name} {size}"))
                .id(format!("storage-drive-{}", disk.path).into())
                .into_element(),
            );
        }
        any.then(|| {
            column![
                self.strong(tr("shell-storage-drives"), 14.),
                enz_card(list).padding(8).into_element()
            ]
            .spacing(10)
            .into()
        })
    }
    fn partitions<'a>(&self) -> El<'a> {
        enz_card(
            super::super::settings_row(tr("shell-storage-parts"))
                .icon("hard-drive")
                .action(String::new(), go(Step::Drive(String::new())))
                .into_element(),
        )
        .padding([8, 16])
        .into_element()
    }

    pub(in super::super) fn storage_view<'a>(
        &'a self,
        drives: Option<&'a [Disk]>,
        space: &'a DriveSpace,
    ) -> El<'a> {
        enz_responsive(move |size| {
            if self.storage.page {
                self.analysis(size.width)
            } else {
                self.overview(drives.unwrap_or_default(), space, size.width > 640.)
            }
        })
        .height(Length::Shrink)
        .into()
    }
    fn overview<'a>(&'a self, drives: &[Disk], space: &DriveSpace, wide: bool) -> El<'a> {
        let state = &self.storage;
        let r = &state.report;
        if r.live.0 == 0 {
            let message = if state.note.is_empty() {
                tr("shell-checking")
            } else {
                &state.note
            };
            return column![
                self.quiet(message, 14.),
                self.offers(enzimos_shell::platform::Feature::Disks)
                    .then(|| self.partitions())
            ]
            .spacing(16)
            .into();
        }
        let free = enzimos_shell::tr!("shell-storage-free","size"=>size_text(r.live.2));
        let total = format!("/ {}", size_text(r.live.0));
        let hero = enz_card(
            column![
                row![
                    column![
                        self.quiet(tr("shell-storage-disk"), 13.0),
                        row![
                            self.strong(free, 26.),
                            container(self.quiet(total, 13.)).padding(Padding::ZERO.bottom(4))
                        ]
                        .spacing(8)
                        .align_y(Alignment::End),
                    ]
                    .spacing(4)
                    .width(Length::Fill),
                ],
                self.storage_bar(22.0),
                self.disk_legend(wide),
            ]
            .spacing(18),
        )
        .padding([20, 24])
        .into_element();
        let done = r.time != 0 || state.running();
        let subtitle = if state.running() {
            tr("shell-storage-running").to_owned()
        } else if done {
            dated(r)
        } else {
            tr("shell-storage-hint").to_owned()
        };
        let analyze = enz_card(
            row![
                enz_icon("chart-pie").size(24.0).into_element(),
                column![
                    self.strong(tr("shell-storage-see"), 14.0),
                    self.quiet(subtitle, 12.0),
                ]
                .spacing(3)
                .width(Length::Fill),
                Self::button_id(
                    Self::button(
                        if done {
                            tr("shell-show")
                        } else {
                            tr("shell-storage-start")
                        },
                        if done || state.other.is_some() {
                            Step::Show
                        } else {
                            Step::Start
                        }
                    )
                    .kind(if done {
                        ButtonKind::Primary
                    } else {
                        ButtonKind::Accent
                    }),
                    "start"
                ),
            ]
            .spacing(16)
            .align_y(Alignment::Center),
        )
        .padding([16, 24])
        .into_element();

        let note = (!state.note.is_empty()).then(|| self.quiet(state.note.clone(), 12.));
        column![
            self.mark_setting("disks/list", hero),
            self.mark_setting("about/storage", analyze),
            note,
            self.offers(enzimos_shell::platform::Feature::Disks)
                .then(|| self.other_drives(drives, space))
                .flatten(),
            self.offers(enzimos_shell::platform::Feature::Disks)
                .then(|| self.partitions())
        ]
        .spacing(16)
        .into()
    }

    fn analysis(&self, width: f32) -> El<'_> {
        let state = &self.storage;
        let r = &state.report;
        let wide = width > 640.;
        let mut page = column![].spacing(18);
        if state.other.is_some() {
            let choice = |home, id| {
                Self::button_id(
                    Self::button(
                        tr(if home {
                            "shell-home"
                        } else {
                            "shell-storage-disk"
                        }),
                        Step::Select(home),
                    )
                    .kind(if home == state.on_home {
                        ButtonKind::Accent
                    } else {
                        ButtonKind::Secondary
                    }),
                    id,
                )
            };
            page = page.push(
                row![
                    choice(false, "system"),
                    choice(true, "home"),
                    (r.time != 0).then(|| self.quiet(dated(r), 12.))
                ]
                .align_y(Alignment::Center)
                .spacing(8),
            );
        }
        if state.running() {
            page = page.push(
                enz_card(self.working(state, tr("shell-storage-hint")))
                    .padding([16, 20])
                    .into_element(),
            );
        }

        if !state.note.is_empty() {
            page = page.push(self.quiet(state.note.clone(), 13.));
        }
        if r.live.0 == 0 {
            return page.push(self.quiet(tr("shell-storage-error"), 13.)).into();
        }
        if r.time == 0 && !state.running() {
            return page
                .push(self.quiet(tr("shell-storage-hint"), 13.))
                .push(Self::button_id(
                    Self::button(tr("shell-storage-start"), Step::Start).kind(ButtonKind::Accent),
                    "scan",
                ))
                .into();
        }
        let again =
            (!state.running() && (state.way.is_empty() || !state.note.is_empty())).then(|| {
                let button = Self::button(tr("shell-storage-again"), Step::Start)
                    .kind(ButtonKind::Secondary);
                Self::button_id(button, "again")
            });
        let open = (!state.way.is_empty()
            && state.node(&state.way).path.is_some()
            && state.way[0] == 0)
            .then(|| {
                let button = Self::button(tr("shell-storage-open"), Step::Files(state.way.clone()))
                    .kind(ButtonKind::Secondary)
                    .icon("folder-open");
                Self::button_id(button, "files")
            });
        page = page.push(
            row![
                container(self.trail(state)).width(Length::Fill),
                again,
                open
            ]
            .height(32)
            .align_y(Alignment::Center),
        );
        let list = enz_card(self.folder_list(state)).padding(8).into_element();
        let list: El<'_> = if state.way.is_empty()
            && state.node(&[0]).kids.iter().any(|k| !k.kids.is_empty())
            && !state.running()
        {
            column![
                list,
                self.strong(tr("shell-storage-largest"), 14.0),
                self.largest(state)
            ]
            .spacing(12)
            .into()
        } else {
            list
        };
        page = page.push(if wide {
            El::from(
                row![
                    self.ring(state, 420.0_f32.min(width - 340.)),
                    container(list).width(Length::Fill)
                ]
                .spacing(28)
                .align_y(Alignment::Center),
            )
        } else {
            column![
                container(self.ring(state, 330.0_f32.min(width))).center_x(Length::Fill),
                list
            ]
            .spacing(20)
            .into()
        });
        if r.time != 0 && state.way.is_empty() {
            if r.root.kids.get(4).is_some_and(|n| n.size > 0) {
                page = page.push(self.quiet(tr("shell-storage-other-hint"), 12.));
            }
            if r.shared > 0 {
                page = page.push(self.quiet(tr("shell-storage-shared"), 12.));
            }
        }
        page.into()
    }

    fn largest<'a>(&self, state: &State) -> El<'a> {
        let mut all: Vec<Way> = Vec::new();
        for (at, kid) in state.node(&[0]).kids.iter().enumerate() {
            all.extend((0..kid.kids.len()).map(|inner| vec![0, at, inner]));
        }
        all.retain(|way| state.size(way) > 0.0);
        all.sort_by(|a, b| state.size(b).total_cmp(&state.size(a)));
        let mut list = column![].spacing(2);
        for way in all.into_iter().take(4) {
            let into = if state.node(&way).kids.is_empty() {
                way[..2].to_vec()
            } else {
                way.clone()
            };
            list = list.push(
                enz_pressable(
                    row![
                        self.key(Some(&way)),
                        self.folder_icon(Some(&way), 18.0),
                        enz_text(state.node(&way).name.clone())
                            .size_px(self.text_px(13.0))
                            .single_line_elided()
                            .width(Length::Fill)
                            .into_element(),
                        self.quiet(state.node(&way[..2]).name.clone(), 12.0),
                        self.quiet(size_label(state.size(&way)), 13.0),
                        enz_icon("chevron-right").size(16.0).into_element(),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center)
                    .width(Length::Fill)
                    .into(),
                    go(Step::Enter(into)),
                )
                .style(PressableStyle::Row)
                .padding([0, 10])
                .min_height(36.0)
                .min_height_center()
                .width(Length::Fill)
                .aria_label(format!(
                    "{} {}",
                    state.node(&way).name,
                    size_label(state.size(&way))
                ))
                .id(format!("storage-largest-{way:?}").into())
                .into_element(),
            );
        }
        enz_card(list).padding(8).into_element()
    }
}
