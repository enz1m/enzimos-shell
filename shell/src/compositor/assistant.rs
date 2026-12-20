use super::{
    Compositor, ControlGeometry,
    policy::{control_geometry, shadowed},
};
use crate::settings::{AssistantCorner, BarEdge, MAX_ASSISTANT_WIDTH, Metrics};
use enzimos_shell::i18n::tr;
use iced::{Rectangle, Size};

const PANEL_HEIGHT: f32 = 720.0;
/// The islands button's diameter.
pub const ISLAND_BUTTON: f32 = 52.0;
/// The frame tab's body, before its join into the frame.
pub const FRAME_TAB: Size = Size::new(56.0, 40.0);
/// The radius, in logical pixels, of the quarter disc around the corner where a
/// resting pointer reveals the trigger.
pub(super) const CORNER_REACH: f32 = 32.0;
/// The same reach for a touch, kept small so swipes from the corner still work.
pub(super) const CORNER_TOUCH_REACH: f32 = 12.0;
/// The pointer reach on the bar's own edge, where the bar's end item sits inside
/// the wider reach and resting on it would reveal the trigger beside it.
pub(super) const CORNER_BAR_REACH: f32 = 12.0;

/// Where the corner trigger's window sits and what it holds, in the
/// window's own coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct TriggerLayout {
    /// The window, output-local.
    pub window: Rectangle,
    /// The button (islands) or the tab's reveal box (frame).
    pub button: Rectangle,
    pub corner: AssistantCorner,
    /// The tab grows out of the frame (or the bar) instead of floating.
    pub joined: bool,
}

fn bar_on_edge(bar: BarEdge, corner: AssistantCorner) -> bool {
    (bar == BarEdge::Bottom) == corner.bottom()
}

/// Keeps frame and tab corner radii from overlapping.
fn frame_tab_inset(metrics: Metrics) -> f32 {
    f32::from(metrics.frame) + f32::from(metrics.radius) + 24.0
}

/// The trigger window's layout for an output of `screen` logical pixels.
#[must_use]
pub fn trigger_layout(
    screen: Size,
    metrics: Metrics,
    bar: BarEdge,
    corner: AssistantCorner,
) -> TriggerLayout {
    let on_bar = bar_on_edge(bar, corner);
    let (mut button, width, height, band) = match metrics.islands {
        None => {
            let frame = f32::from(metrics.frame);
            let radius = f32::from(metrics.radius);
            let edge = if on_bar {
                f32::from(metrics.bar)
            } else {
                frame
            };
            let tab = Size::new(FRAME_TAB.width + 2.0 * radius, FRAME_TAB.height + radius);
            let inset = frame_tab_inset(metrics) - frame;
            let width = frame + inset + tab.width + 40.0;
            let height = edge + tab.height + 72.0;
            let x = if corner.right() {
                width - frame - inset - tab.width
            } else {
                frame + inset
            };
            let y = if corner.bottom() {
                height - edge - tab.height
            } else {
                edge
            };
            (
                Rectangle::new(iced::Point::new(x, y), tab),
                width,
                height,
                if on_bar { edge } else { 0.0 },
            )
        }
        Some(style) => {
            let side = f32::from(style.side_gap);
            let edge = if on_bar {
                f32::from(metrics.bar_band())
            } else {
                f32::from(style.edge_gap)
            };
            let width = side + ISLAND_BUTTON + 56.0;
            let height = edge + ISLAND_BUTTON + 72.0;
            let x = if corner.right() {
                width - side - ISLAND_BUTTON
            } else {
                side
            };
            let y = if corner.bottom() {
                height - edge - ISLAND_BUTTON
            } else {
                edge
            };
            (
                Rectangle::new(
                    iced::Point::new(x, y),
                    Size::new(ISLAND_BUTTON, ISLAND_BUTTON),
                ),
                width,
                height,
                if on_bar { edge } else { 0.0 },
            )
        }
    };
    let x = if corner.right() {
        screen.width - width
    } else {
        0.0
    };
    let y = if corner.bottom() {
        screen.height - height
    } else {
        0.0
    };
    let offset = if corner.bottom() { 0.0 } else { band };
    button.y -= offset;
    TriggerLayout {
        window: Rectangle::new(
            iced::Point::new(x, y + offset),
            Size::new(width, height - band),
        ),
        button,
        corner,
        joined: metrics.islands.is_none(),
    }
}

/// Returns output-local panel bounds and its frame or island attachment.
pub fn panel_layout(
    screen: Size,
    metrics: Metrics,
    bar: BarEdge,
    corner: AssistantCorner,
    body: Size,
) -> Result<(Rectangle, crate::reveal::Attachment), String> {
    use crate::reveal::Attachment;
    let on_bar = bar_on_edge(bar, corner);
    let radius = f32::from(metrics.radius);
    let (rect, attachment) = match metrics.islands {
        None => {
            let frame = f32::from(metrics.frame);
            let edge = if on_bar {
                f32::from(metrics.bar)
            } else {
                frame
            };
            let far = if on_bar {
                frame
            } else {
                f32::from(metrics.bar)
            };
            // Attach the panel at the same edge as its trigger.
            let inset = frame_tab_inset(metrics);
            let width = body.width.min(screen.width - 2.0 * inset - 2.0 * radius) + 2.0 * radius;
            let height = body.height.min(screen.height - edge - far - 24.0) + radius;
            let x = if corner.right() {
                screen.width - inset - width
            } else {
                inset
            };
            let y = if corner.bottom() {
                screen.height - edge - height
            } else {
                edge
            };
            (
                Rectangle::new(iced::Point::new(x, y), Size::new(width, height)),
                Attachment::Bar,
            )
        }
        Some(style) => {
            let side = f32::from(style.side_gap);
            let edge = if on_bar {
                f32::from(metrics.bar_band())
            } else {
                f32::from(style.edge_gap)
            };
            let far = if on_bar {
                f32::from(style.edge_gap)
            } else {
                f32::from(metrics.bar_band())
            };
            let width = body.width.min(screen.width - 2.0 * side);
            let height = body.height.min(screen.height - edge - far - 24.0);
            let x = if corner.right() {
                screen.width - side - width
            } else {
                side
            };
            let y = if corner.bottom() {
                screen.height - edge - height
            } else {
                edge
            };
            let button = if corner.right() {
                width - ISLAND_BUTTON / 2.0
            } else {
                ISLAND_BUTTON / 2.0
            };
            (
                Rectangle::new(iced::Point::new(x, y), Size::new(width, height)),
                Attachment::Island {
                    center: button,
                    seed_width: ISLAND_BUTTON,
                },
            )
        }
    };
    if rect.width < 280.0 || rect.height < 240.0 {
        return Err(tr("shell-the-screen-is-too-small-for-the-assistant").into());
    }
    Ok((rect, attachment))
}

/// The Lua call that arms the corner hover on `output`, or clears it.
pub(super) fn corner_zone_call(
    output: Option<&str>,
    bar: BarEdge,
    corner: AssistantCorner,
) -> String {
    let on_bar = bar_on_edge(bar, corner);
    let reach = if on_bar {
        CORNER_BAR_REACH
    } else {
        CORNER_REACH
    };
    match output {
        Some(output) => format!(
            "enzui_edge_assistant({}, {}, {}, {reach}, {CORNER_TOUCH_REACH}, {on_bar});",
            serde_json::to_string(output).expect("serializing a string cannot fail"),
            corner.right(),
            corner.bottom(),
        ),
        None => "enzui_edge_assistant(nil);".to_owned(),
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
                "if enzui_edge_assistant then enzui_edge_assistant(nil) end",
            ])
            .await;
    }

    /// Places the corner trigger: pinned, never focused on opening.
    pub async fn prepare_assistant_trigger(
        &self,
        metrics: Metrics,
        bar: BarEdge,
        corner: AssistantCorner,
    ) -> Result<(String, TriggerLayout), String> {
        self.place_assistant_trigger(metrics, bar, corner, false, false)
            .await
    }

    /// Moves the mapped tab to its corner and arms the corner hover when
    /// `hot_zone`; an error while it is not mapped yet (a placement before
    /// mapping only sets up its rule).
    pub async fn move_assistant_trigger(
        &self,
        metrics: Metrics,
        bar: BarEdge,
        corner: AssistantCorner,
        hot_zone: bool,
    ) -> Result<(), String> {
        self.place_assistant_trigger(metrics, bar, corner, true, hot_zone)
            .await
            .map(drop)
    }

    async fn place_assistant_trigger(
        &self,
        metrics: Metrics,
        bar: BarEdge,
        corner: AssistantCorner,
        mapped: bool,
        hot_zone: bool,
    ) -> Result<(String, TriggerLayout), String> {
        let output = self.desktop_output().await?;
        control_geometry(&output)?;
        let name = output["name"]
            .as_str()
            .ok_or_else(|| tr("shell-missing-output"))?
            .to_owned();
        let (width, height, origin_x, origin_y) = screen(&output)?;
        let layout = trigger_layout(Size::new(width, height), metrics, bar, corner);
        self.place(
            "dev.enzim.AssistantTrigger",
            "desktop-assistant-trigger",
            &name,
            layout.window,
            origin_x,
            origin_y,
            "no_initial_focus=true,",
            mapped,
        )
        .await?;
        if mapped {
            let lua = format!(
                "{}\n{}\n{} return \"ok\"",
                include_str!("../../../config/output-size.lua"),
                include_str!("../../../config/edge-reveal.lua"),
                corner_zone_call(hot_zone.then_some(name.as_str()), bar, corner),
            );
            if self.request(&["eval", &lua]).await?.trim() != "ok" {
                return Err(tr("shell-assistant-placement-was-rejected").into());
            }
        }
        Ok((name, layout))
    }

    /// Places the assistant surface at its maximum extent so the panel can reflow within it.
    pub async fn prepare_assistant_panel(
        &self,
        metrics: Metrics,
        bar: BarEdge,
        corner: AssistantCorner,
    ) -> Result<ControlGeometry, String> {
        self.place_assistant_panel(metrics, bar, corner, false)
            .await
    }

    /// Moves the mapped assistant panel to its docked corner; returns an error
    /// while the compositor has not mapped it at the requested size yet.
    pub async fn move_assistant_panel(
        &self,
        metrics: Metrics,
        bar: BarEdge,
        corner: AssistantCorner,
    ) -> Result<(), String> {
        self.place_assistant_panel(metrics, bar, corner, true)
            .await
            .map(drop)
    }

    async fn place_assistant_panel(
        &self,
        metrics: Metrics,
        bar: BarEdge,
        corner: AssistantCorner,
        mapped: bool,
    ) -> Result<ControlGeometry, String> {
        let output = self.desktop_output().await?;
        control_geometry(&output)?;
        let name = output["name"]
            .as_str()
            .ok_or_else(|| tr("shell-missing-output"))?
            .to_owned();
        let (width, height, origin_x, origin_y) = screen(&output)?;
        let (rect, attachment) = panel_layout(
            Size::new(width, height),
            metrics,
            bar,
            corner,
            Size::new(MAX_ASSISTANT_WIDTH.into(), PANEL_HEIGHT),
        )?;
        let (x, y, w, h) = shadowed(
            rect.x,
            f64::from(rect.y),
            rect.width,
            rect.height,
            corner.bottom(),
            attachment,
        );
        let window = Rectangle::new(iced::Point::new(x, y as f32), Size::new(w, h));
        self.place(
            "dev.enzim.AssistantPanel",
            "desktop-assistant-panel",
            &name,
            window,
            origin_x,
            origin_y,
            "",
            mapped,
        )
        .await?;
        Ok(ControlGeometry {
            width: rect.width,
            height: rect.height,
            output: name,
            attachment,
        })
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
