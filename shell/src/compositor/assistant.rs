use super::{Compositor, policy::control_geometry};
use crate::settings::{
    AssistantCorner, BarEdge, MAX_ASSISTANT_WIDTH, MIN_ASSISTANT_WIDTH, Metrics,
};
use enzimos_shell::i18n::tr;
use iced::{Rectangle, Size};

/// The corner panel's height, before the screen limits it.
const PANEL_HEIGHT: f32 = 744.0;
/// The Ask bar's body.
const BAR: Size = Size::new(736.0, 720.0);
/// The resting button that grows out of the frame's corner, with the star alone
/// and with a microphone beside it.
const FRAME_BUTTON: [Size; 2] = [Size::new(48.0, 44.0), Size::new(84.0, 44.0)];
/// The widths of a resting button that floats; it is as high as the bar's islands.
pub const ISLAND_BUTTON: [f32; 2] = [40.0, 70.0];
/// The widest button body, with a running step in it.
pub const BUTTON_WIDTH: f32 = 280.0;
/// How far the floating button stands in from the frame.
const BUTTON_INSET: f32 = 12.0;
/// The space between the Assistant and a dock it has to clear.
const DOCK_GAP: f32 = 8.0;
/// The radius, in logical pixels, of the quarter disc around the corner where a
/// resting pointer reveals the trigger.
pub(super) const CORNER_REACH: f32 = 32.0;
/// The same reach for a touch, kept small so swipes from the corner still work.
pub(super) const CORNER_TOUCH_REACH: f32 = 12.0;
/// The pointer reach on the bar's own edge, where the bar's end item sits inside
/// the wider reach and resting on it would reveal the trigger beside it.
pub(super) const CORNER_BAR_REACH: f32 = 12.0;
/// How far around a hidden button the pointer reveals it on a free desktop.
const NEAR: f32 = 40.0;

/// The screen around the Assistant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Surroundings {
    pub metrics: Metrics,
    pub bar: BarEdge,
    /// What the desktop's left and right edges already take.
    pub sides: (f32, f32),
    pub dock: Option<Dock>,
    /// The button has a microphone beside its star.
    pub talk: bool,
}

/// A dock that stays on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dock {
    /// Output-local.
    pub body: Rectangle,
    /// It stands at the screen's left or right edge.
    pub vertical: bool,
}

/// Where a resting pointer or a tap reveals the corner button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    Off,
    /// Only the screen's corner.
    Corner,
    /// The corner, and around the button where no app window lies.
    Button,
}

/// Which of the Assistant's surfaces a window holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    /// The panel in its corner. `full` asks for the frame's full height, which
    /// moves to the other side when a dock is in the way.
    Corner { corner: AssistantCorner, full: bool },
    /// The Ask bar at the bottom centre.
    Bar,
}

/// Where the corner button's window sits and how the button is held inside.
#[derive(Clone, Debug, PartialEq)]
pub struct TriggerLayout {
    /// The window, output-local.
    pub window: Rectangle,
    /// The widest button, with the room its join needs.
    pub body: Size,
    pub attachment: crate::reveal::Attachment,
    pub corner: AssistantCorner,
    /// The button grows out of the frame's corner instead of floating.
    pub joined: bool,
    pub radius: f32,
    /// The resting button, output-local.
    pub rest: Rectangle,
    /// Where the pointer is near the button, clear of the bar, a miniapp rail
    /// and the dock; output-local.
    pub near: Rectangle,
}

/// Where the panel's window sits and how its body is held inside.
#[derive(Clone, Debug, PartialEq)]
pub struct PanelLayout {
    /// The window, output-local.
    pub window: Rectangle,
    /// The body at its normal size, with the room its join needs.
    pub body: Size,
    pub attachment: crate::reveal::Attachment,
    pub bottom: bool,
    /// The side the body keeps to, or the middle.
    pub side: iced::alignment::Horizontal,
    /// The window reaches the desktop's far edge, so the body can as well.
    pub tall: bool,
    /// Full height is on offer, here or on the side without a dock.
    pub can_fill: bool,
}

fn bar_on_edge(bar: BarEdge, corner: AssistantCorner) -> bool {
    (bar == BarEdge::Bottom) == corner.bottom()
}

impl Surroundings {
    /// The resting button where it floats.
    fn pill(&self) -> Size {
        Size::new(
            ISLAND_BUTTON[usize::from(self.talk)],
            f32::from(self.metrics.bar),
        )
    }

    /// What the desktop's top and bottom edges take.
    fn bands(&self) -> (f32, f32) {
        let (bar, free) = match self.metrics.islands {
            None => (f32::from(self.metrics.bar), f32::from(self.metrics.frame)),
            Some(style) => (
                f32::from(self.metrics.bar_band()),
                f32::from(style.edge_gap),
            ),
        };
        if self.bar == BarEdge::Top {
            (bar, free)
        } else {
            (free, bar)
        }
    }

    fn side(&self, right: bool) -> f32 {
        let side = if right { self.sides.1 } else { self.sides.0 };
        self.metrics.islands.map_or(side, |style| {
            // A miniapp rail floats a gap in from the edge.
            let gap = f32::from(style.side_gap);
            if side > gap { side + DOCK_GAP } else { gap }
        })
    }

    /// The side the full-height column takes: the Assistant's own, unless the
    /// dock lives there.
    #[must_use]
    pub fn column_right(&self, screen: Size, corner: AssistantCorner) -> bool {
        let right = corner.right();
        let taken = self.dock.is_some_and(|dock| {
            dock.vertical && (dock.body.center_x() > screen.width / 2.0) == right
        });
        right != taken
    }
}

/// The button window's layout for an output of `screen` logical pixels.
#[must_use]
pub fn trigger_layout(
    screen: Size,
    around: &Surroundings,
    corner: AssistantCorner,
) -> TriggerLayout {
    use crate::reveal::Attachment;
    let (top, bottom) = around.bands();
    let right = corner.right();
    let place = |size: Size, side: f32, edge: f32| {
        Rectangle::new(
            iced::Point::new(
                if right {
                    screen.width - side - size.width
                } else {
                    side
                },
                if corner.bottom() {
                    screen.height - edge - size.height
                } else {
                    edge
                },
            ),
            size,
        )
    };
    let side = around.side(right);
    let edge = if corner.bottom() { bottom } else { top };
    // Among islands the button keeps the bar's side gap on both of its edges.
    let (edge, floating) = match around.metrics.islands {
        Some(_) if bar_on_edge(around.bar, corner) => (edge, 0.0),
        Some(style) => (f32::from(style.side_gap), 0.0),
        None => (edge, BUTTON_INSET),
    };
    let pill = around.pill();
    // The widest button decides, so its words never open over the dock.
    let reach = Size::new(BUTTON_WIDTH + floating, pill.height + floating);
    let dock = around
        .dock
        .filter(|dock| dock.body.intersects(&place(reach, side, edge)));
    let joined = around.metrics.islands.is_none() && dock.is_none();
    let (attachment, button, inset, radius) = if joined {
        (
            if right {
                Attachment::RightFrame
            } else {
                Attachment::LeftFrame
            },
            FRAME_BUTTON[usize::from(around.talk)],
            0.0,
            f32::from(around.metrics.radius).min(22.0),
        )
    } else {
        (
            Attachment::Island {
                center: if right {
                    BUTTON_WIDTH - pill.width / 2.0
                } else {
                    pill.width / 2.0
                },
                seed_width: pill.width,
            },
            pill,
            floating,
            pill.height / 2.0,
        )
    };
    let (mut side, mut edge) = (side + inset, edge + inset);
    if let Some(dock) = dock {
        let body = dock.body;
        if dock.vertical {
            side = DOCK_GAP
                + if right {
                    screen.width - body.x
                } else {
                    body.x + body.width
                };
        } else {
            edge = DOCK_GAP
                + if corner.bottom() {
                    screen.height - body.y
                } else {
                    body.y + body.height
                };
        }
    }
    let rest = place(button, side, edge);
    // A thin frame or gap beside the button belongs to it.
    let lead = |taken: bool, inset: f32| if taken { 0.0 } else { inset };
    let beyond = Size::new(
        lead(
            around.side(right) > CORNER_REACH || dock.is_some_and(|dock| dock.vertical),
            side,
        ),
        lead(
            bar_on_edge(around.bar, corner) || dock.is_some_and(|dock| !dock.vertical),
            edge,
        ),
    );
    let near = place(
        Size::new(
            rest.width + beyond.width + NEAR,
            rest.height + beyond.height + NEAR,
        ),
        side - beyond.width,
        edge - beyond.height,
    );
    let join = if joined { radius } else { 0.0 };
    let body = Size::new(BUTTON_WIDTH + join, button.height + join);
    let m = crate::reveal::margins(corner.bottom(), attachment);
    TriggerLayout {
        window: place(
            Size::new(
                body.width + m.left + m.right,
                body.height + m.top + m.bottom,
            ),
            side - if right { m.right } else { m.left },
            edge - if corner.bottom() { m.bottom } else { m.top },
        ),
        body,
        attachment,
        corner,
        joined,
        radius,
        rest,
        near,
    }
}

/// The panel window's layout, or an error on a screen too small for it.
pub fn panel_layout(
    screen: Size,
    around: &Surroundings,
    spot: Spot,
) -> Result<PanelLayout, String> {
    use crate::reveal::Attachment;
    use iced::alignment::Horizontal;
    let radius = f32::from(around.metrics.radius);
    let framed = around.metrics.islands.is_none();
    let (top, bottom) = around.bands();
    let layout = match spot {
        Spot::Corner { corner, full } => {
            let right = if full && framed {
                around.column_right(screen, corner)
            } else {
                corner.right()
            };
            let side = around.side(right);
            let edge = if corner.bottom() { bottom } else { top };
            let height = PANEL_HEIGHT.min(screen.height - top - bottom - 24.0);
            let beside = around
                .dock
                .filter(|dock| {
                    dock.vertical && (dock.body.center_x() > screen.width / 2.0) == right
                })
                .map_or(0.0, |dock| {
                    let inner = if right {
                        screen.width - dock.body.x
                    } else {
                        dock.body.x + dock.body.width
                    };
                    (inner + DOCK_GAP - side).max(0.0)
                });
            let mut width =
                f32::from(MAX_ASSISTANT_WIDTH).min(screen.width - 2.0 * side - beside - 24.0);
            let body = Rectangle::new(
                iced::Point::new(
                    if right {
                        screen.width - side - width
                    } else {
                        side
                    },
                    if corner.bottom() {
                        screen.height - edge - height
                    } else {
                        edge
                    },
                ),
                Size::new(width, height),
            );
            // A dock beside the corner keeps its place: the panel stands next to it.
            let mut dock = around.dock.filter(|dock| dock.body.intersects(&body));
            // The window bounds the whole resize gesture, including the curved join.
            if framed && let Some(horizontal) = dock.filter(|dock| !dock.vertical) {
                let span = if right {
                    screen.width - horizontal.body.x - horizontal.body.width
                } else {
                    horizontal.body.x
                };
                let room = span - side - radius - DOCK_GAP;
                if room >= f32::from(MIN_ASSISTANT_WIDTH) {
                    width = room.floor();
                    dock = None;
                }
            }
            let (aside, lifted) = match dock.map(|dock| (dock.body, dock.vertical)) {
                Some((_, true)) => (beside, 0.0),
                Some((dock, _)) if corner.bottom() => (0.0, screen.height - dock.y + DOCK_GAP - edge),
                Some((dock, _)) => (0.0, dock.y + dock.height + DOCK_GAP - edge),
                None => (0.0, 0.0),
            };
            let height = height.min(screen.height - top - bottom - lifted - 24.0);
            let (attachment, body) = if !framed || lifted > 0.0 {
                (
                    Attachment::Island {
                        center: if right {
                            width - around.pill().width / 2.0
                        } else {
                            around.pill().width / 2.0
                        },
                        seed_width: around.pill().width,
                    },
                    Size::new(width, height),
                )
            } else if aside > 0.0 {
                (
                    Attachment::Bar,
                    Size::new(width + 2.0 * radius, height + radius),
                )
            } else {
                (
                    if right {
                        Attachment::RightFrame
                    } else {
                        Attachment::LeftFrame
                    },
                    Size::new(width + radius, height + radius),
                )
            };
            let tall = framed && dock.is_none();
            let m = crate::reveal::margins(corner.bottom(), attachment);
            let size = Size::new(
                body.width + m.left + m.right,
                if tall {
                    screen.height - top - bottom
                } else {
                    body.height + m.top + m.bottom
                },
            );
            let (side, edge) = (side + aside, edge + lifted);
            PanelLayout {
                window: Rectangle::new(
                    iced::Point::new(
                        if right {
                            screen.width - side - size.width + m.right
                        } else {
                            side - m.left
                        },
                        if corner.bottom() {
                            screen.height - edge - size.height + m.bottom
                        } else {
                            edge - m.top
                        },
                    ),
                    size,
                ),
                body,
                attachment,
                bottom: corner.bottom(),
                side: if right {
                    Horizontal::Right
                } else {
                    Horizontal::Left
                },
                tall,
                can_fill: framed && dock.is_none_or(|dock| dock.vertical),
            }
        }
        Spot::Bar => {
            let dock = around
                .dock
                .filter(|dock| !dock.vertical && dock.body.y > screen.height / 2.0)
                .map(|dock| dock.body);
            let edge = dock.map_or(bottom, |dock| screen.height - dock.y + DOCK_GAP);
            let height = BAR.height.min(screen.height - top - edge - 24.0);
            let width = BAR
                .width
                .min(screen.width - 2.0 * around.side(true).max(around.side(false)) - 48.0);
            let (attachment, body) = if framed && dock.is_none() {
                (
                    Attachment::Bar,
                    Size::new(width + 2.0 * radius, height + radius),
                )
            } else {
                (
                    Attachment::Island {
                        center: width / 2.0,
                        seed_width: 220.0,
                    },
                    Size::new(width, height),
                )
            };
            let m = crate::reveal::margins(true, attachment);
            let size = Size::new(
                body.width + m.left + m.right,
                body.height + m.top + m.bottom,
            );
            PanelLayout {
                window: Rectangle::new(
                    iced::Point::new(
                        ((screen.width - size.width) / 2.0).round(),
                        screen.height - edge - size.height + m.bottom,
                    ),
                    size,
                ),
                body,
                attachment,
                bottom: true,
                side: Horizontal::Center,
                tall: false,
                can_fill: false,
            }
        }
    };
    if layout.body.width < 280.0 || layout.body.height < 240.0 {
        return Err(tr("shell-the-screen-is-too-small-for-the-assistant").into());
    }
    Ok(layout)
}

/// The Lua call that arms the corner hover on `output`, or clears it.
pub(super) fn corner_zone_call(
    output: &str,
    bar: BarEdge,
    layout: &TriggerLayout,
    zone: Zone,
) -> String {
    let corner = layout.corner;
    let on_bar = bar_on_edge(bar, corner);
    let reach = if on_bar {
        CORNER_BAR_REACH
    } else {
        CORNER_REACH
    };
    let rect = |r: Rectangle| format!("{{{},{},{},{}}}", r.x, r.y, r.width, r.height);
    let around = if zone == Zone::Button {
        format!(", {}, {}", rect(layout.near), rect(layout.rest))
    } else {
        String::new()
    };
    if zone == Zone::Off {
        "enzui_edge_assistant(nil);".to_owned()
    } else {
        format!(
            "enzui_edge_assistant({}, {}, {}, {reach}, {CORNER_TOUCH_REACH}, {on_bar}{around});",
            serde_json::to_string(output).expect("serializing a string cannot fail"),
            corner.right(),
            corner.bottom(),
        )
    }
}

fn screen(output: &serde_json::Value) -> Result<(f32, f32, f64, f64), String> {
    let scale = output["scale"]
        .as_f64()
        .ok_or_else(|| tr("shell-missing-output-scale"))?;
    let width = (output["width"].as_f64().ok_or("Missing output width")? / scale).round() as f32;
    let height = (output["height"].as_f64().ok_or("Missing output height")? / scale).round() as f32;
    let x = output["x"]
        .as_f64()
        .ok_or_else(|| tr("shell-missing-output-origin"))?;
    let y = output["y"]
        .as_f64()
        .ok_or_else(|| tr("shell-missing-output-origin"))?;
    Ok((width, height, x, y))
}

impl Compositor {
    pub async fn clear_assistant_edge(&self) {
        let _ = self
            .request(&[
                "eval",
                "if enzui_edge_assistant then enzui_edge_assistant(nil) end if enzui_assistant_rest then enzui_assistant_rest() end",
            ])
            .await;
    }

    async fn assistant_screen(&self) -> Result<(String, Size, f64, f64), String> {
        let output = self.desktop_output().await?;
        control_geometry(&output)?;
        let name = output["name"]
            .as_str()
            .ok_or_else(|| tr("shell-missing-output"))?
            .to_owned();
        let (width, height, origin_x, origin_y) = screen(&output)?;
        Ok((name, Size::new(width, height), origin_x, origin_y))
    }

    /// Places the corner trigger: pinned, never focused on opening. Once it is
    /// mapped, `zone` also arms the corner hover and starts reporting windows
    /// that cover the resting button; until then, a placement with a zone is
    /// an error.
    pub async fn place_assistant_trigger(
        &self,
        around: Surroundings,
        corner: AssistantCorner,
        zone: Option<Zone>,
    ) -> Result<(String, TriggerLayout), String> {
        let (name, screen, origin_x, origin_y) = self.assistant_screen().await?;
        let layout = trigger_layout(screen, &around, corner);
        self.place(
            "dev.enzim.AssistantTrigger",
            "desktop-assistant-trigger",
            &name,
            layout.window,
            origin_x,
            origin_y,
            "no_initial_focus=true,",
            zone.is_some(),
        )
        .await?;
        if let Some(zone) = zone {
            let rest = layout.rest;
            let quoted = serde_json::to_string(&name).expect("serializing a string cannot fail");
            let lua = format!(
                "{}\n{}\n{}\n{} enzui_assistant_rest({},{quoted},{},{},{},{}) return \"ok\"",
                include_str!("../../../config/output-size.lua"),
                include_str!("../../../config/edge-reveal.lua"),
                include_str!("../../../config/assistant-policy.lua"),
                corner_zone_call(&name, around.bar, &layout, zone),
                std::process::id(),
                f64::from(rest.x) + origin_x,
                f64::from(rest.y) + origin_y,
                rest.width,
                rest.height,
            );
            if self.request(&["eval", &lua]).await?.trim() != "ok" {
                return Err(tr("shell-assistant-placement-was-rejected").into());
            }
        }
        Ok((name, layout))
    }

    /// Places the assistant surface at its largest extent, so the panel can
    /// change size within it. Once `mapped`, an error means the compositor has
    /// not mapped it at the requested size yet.
    pub async fn place_assistant_panel(
        &self,
        around: Surroundings,
        spot: Spot,
        mapped: bool,
    ) -> Result<(String, PanelLayout), String> {
        let (name, screen, origin_x, origin_y) = self.assistant_screen().await?;
        let layout = panel_layout(screen, &around, spot)?;
        self.place(
            "dev.enzim.AssistantPanel",
            "desktop-assistant-panel",
            &name,
            layout.window,
            origin_x,
            origin_y,
            "",
            mapped,
        )
        .await?;
        Ok((name, layout))
    }

    /// Makes the windows on `output` leave `width` free for the full-height
    /// panel; zero gives the room back.
    pub async fn reserve_assistant(
        &self,
        output: &str,
        right: bool,
        width: f32,
    ) -> Result<(), String> {
        let lua = format!(
            "{}\n{}\nreturn enzui_assistant_reserve({},{},\"{}\",{width})",
            include_str!("../../../config/shell-reservations.lua"),
            include_str!("../../../config/assistant-policy.lua"),
            std::process::id(),
            serde_json::to_string(output).expect("serializing a string cannot fail"),
            if right { "right" } else { "left" },
        );
        if self.request(&["eval", &lua]).await?.trim() != "ok" {
            return Err(tr("shell-assistant-placement-was-rejected").into());
        }
        Ok(())
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "The view composes independent state and actions supplied by its caller."
    )]
    async fn place(
        &self,
        class: &str,
        rule: &str,
        output: &str,
        window: Rectangle,
        origin_x: f64,
        origin_y: f64,
        focus: &str,
        mapped: bool,
    ) -> Result<(), String> {
        let (x, y, width, height) = (
            window.x.round() as i32,
            window.y.round() as i32,
            window.width.round() as i32,
            window.height.round() as i32,
        );
        let lua = format!(
            // Set move and size in the window rule so the surface maps at its docked corner
            // instead of centering on the work area before the post-map move runs.
            "hl.window_rule({{name={},match={{class={}}},float=true,pin=true,monitor={},move={},size={},border_size=0,rounding=0,decorate=false,no_anim=true,no_shadow=true,no_blur=true,{focus}no_xdg_drags=true}});local sized=false;for _,w in ipairs(hl.get_windows()) do if w.mapped and w.pid=={} and w.class=={} then if math.abs(w.size.x-{width})<1.5 and math.abs(w.size.y-{height})<1.5 then sized=true end;if {mapped} and not w.pinned then local result=hl.dispatch(hl.dsp.window.pin({{window=w,action=\"on\"}}));assert(result and result.ok) end;hl.dispatch(hl.dsp.window.resize({{window=w,x={width},y={height}}})) hl.dispatch(hl.dsp.window.move({{window=w,x={},y={}}})) end end;if {mapped} and not sized then error('not mapped') end",
            serde_json::to_string(rule).expect("serializing a string cannot fail"),
            serde_json::to_string(&format!("^{}$", class.replace('.', "[.]")))
                .expect("serializing a string cannot fail"),
            serde_json::to_string(output).expect("serializing a string cannot fail"),
            serde_json::json!(format!("{x} {y}")),
            serde_json::json!(format!("{width} {height}")),
            std::process::id(),
            serde_json::to_string(class).expect("serializing a string cannot fail"),
            f64::from(x) + origin_x,
            f64::from(y) + origin_y,
        );
        if self.request(&["eval", &lua]).await?.trim() != "ok" {
            return Err(tr("shell-assistant-placement-was-rejected").into());
        }
        Ok(())
    }
}
