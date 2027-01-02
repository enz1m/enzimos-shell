use super::{
    policy::{
        attached_y, control_geometry, even_height, launcher_rule_selection,
        notification_toast_height, panel_anchor, popup_layout, shadowed,
    },
    types::{
        Compositor, ControlContent, ControlGeometry, MAX_TOAST_OVERSHOOT, PopupPlacement,
        ToastPlacement,
    },
};
use crate::{notifications::preferences::Position, search::WindowTarget};
use enzimos_shell::i18n::tr;

const TOASTS: &str = "dev.enzim.NotificationToasts";
/// Windows that ask for a password or a permission.
const PROMPTS: [&str; 12] = [
    "dev.enzim.AgentConsent",
    "dev.enzim.Authentication",
    "dev.enzim.DictationPermission",
    "dev.enzim.DriveUnlock",
    "dev.enzim.KeyringPrompt",
    "dev.enzim.NetworkSecrets",
    "dev.enzim.Pinentry",
    "dev.enzim.PortalAccess",
    "dev.enzim.PortalDialog",
    "dev.enzim.SecretPrompter",
    "dev.enzim.SharePicker",
    "gcr-prompter",
];

struct NotificationPlacement<'a> {
    position: Position,
    output: Option<&'a str>,
    obstacle: Option<(String, iced::Rectangle)>,
}

fn popup_anchor(
    anchor: Option<iced::Rectangle>,
    on_primary: bool,
    screen_width: f32,
    bar_height: f32,
    fallback_alignment: f32,
) -> iced::Rectangle {
    anchor.filter(|_| on_primary).unwrap_or_else(|| {
        iced::Rectangle::new(
            iced::Point::new((screen_width - 1.0) * fallback_alignment, 0.0),
            iced::Size::new(1.0, bar_height),
        )
    })
}

impl Compositor {
    /// Places the shortcut reference over the Shell's output.
    pub async fn prepare_shortcuts_overlay(&self) -> Result<iced::Size, String> {
        let output = self.desktop_output().await?;
        let name = output["name"]
            .as_str()
            .ok_or_else(|| tr("shell-missing-output"))?;
        let scale = output["scale"]
            .as_f64()
            .filter(|scale| (0.5..=4.0).contains(scale))
            .ok_or_else(|| tr("shell-invalid-output-scale"))?;
        let dimension = |axis: &str| {
            output[axis]
                .as_f64()
                .map(|value| (value / scale).round())
                .filter(|value| (1.0..=16384.0).contains(value))
                .ok_or_else(|| tr("shell-shortcuts-overlay-unavailable"))
        };
        let (width, height) = (dimension("width")?, dimension("height")?);
        let monitor = serde_json::json!(name);
        let size = serde_json::json!(format!("{width} {height}"));
        let lua = format!(
            "hl.window_rule({{name='desktop-overlay-shortcuts',match={{class='^dev[.]enzim[.]Shortcuts$'}},float=true,pin=true,monitor={monitor},move='0 0',size={size},min_size={size},max_size={size},border_size=0,rounding=0,decorate=false,animation='popin 100%',no_shadow=true,no_blur=true,no_xdg_drags=true}})"
        );
        if self.request(&["eval", &lua]).await?.trim() != "ok" {
            return Err(tr("shell-shortcuts-overlay-unavailable").into());
        }
        Ok(iced::Size::new(width as f32, height as f32))
    }

    /// Requests the running Shell's shortcut reference from Settings.
    pub async fn show_shortcuts_overlay(&self) -> Result<(), String> {
        let script = "return hl.dispatch(hl.dsp.event('enzui-command:show-shortcuts'))";
        if self.request(&["eval", script]).await?.trim() != "ok" {
            return Err(tr("shell-shortcuts-overlay-unavailable").into());
        }
        Ok(())
    }

    pub async fn prepare_overview(
        &self,
        edge: crate::settings::BarEdge,
        metrics: crate::settings::Metrics,
        anchor: Option<iced::Rectangle>,
        width: f32,
    ) -> Result<ControlGeometry, String> {
        let output = self.focused_output().await?;
        let primary = self.desktop_output().await?;
        control_geometry(&output)?;
        let name = output["name"]
            .as_str()
            .ok_or_else(|| tr("shell-missing-desktop-output"))?;
        let scale = output["scale"]
            .as_f64()
            .ok_or_else(|| tr("shell-missing-output-scale"))?;
        let screen =
            (output["width"].as_f64().ok_or("Missing output width")? / scale).round() as f32;
        let screen_height =
            (output["height"].as_f64().ok_or("Missing output height")? / scale).round() as f32;
        let (x, width, attachment) = if metrics.islands.is_some() {
            popup_layout(
                screen,
                metrics,
                width.clamp(264.0, 776.0),
                0.0,
                0.0,
                popup_anchor(
                    anchor,
                    primary["name"] == output["name"],
                    screen,
                    f32::from(metrics.bar),
                    0.5,
                ),
            )?
        } else {
            (0.0, screen, Default::default())
        };
        // Room for the tallest desktop picture and its ring; an island's
        // popover is no taller than that.
        let cards = 188.0;
        let mut height = if metrics.islands.is_some() {
            cards
        } else {
            (screen_height * 0.25 - f32::from(metrics.bar)).clamp(cards, 360.0)
        } + attachment.join(f32::from(metrics.radius));
        if let Some(style) = metrics.islands {
            height = height
                .min(screen_height - f32::from(metrics.bar_band()) - f32::from(style.edge_gap));
            if height < 80.0 {
                return Err(tr("shell-no-island-overview-work-area").into());
            }
        }
        let y = attached_y(&output, height, edge, metrics)?;
        let panel_origin = Some(iced::Point::new(x, y as f32));
        let panel = (width, height);
        let (x, y, width, height) = if metrics.islands.is_some() {
            shadowed(
                x,
                y,
                width,
                height,
                edge == crate::settings::BarEdge::Bottom,
                attachment,
            )
        } else {
            (x, y, width, height)
        };
        let policy = format!(
            "{}\nhl.window_rule({{name=\"desktop-overview\",match={{class=\"^dev[.]enzim[.]WorkspaceOverview$\"}},float=true,pin=true,monitor={},move={},size={},border_size=0,rounding=0,decorate=false,no_shadow=true,no_anim=true,no_xdg_drags=true}})",
            include_str!("../../../config/control-center.lua"),
            serde_json::to_string(name).expect("serializing a string cannot fail"),
            serde_json::json!(format!("{x} {y}")),
            serde_json::json!(format!("{width} {height}"))
        );
        if self.request(&["eval", &policy]).await?.trim() != "ok" {
            return Err(tr("shell-desktop-overview-placement-was-rejected").into());
        }
        Ok(ControlGeometry {
            panel_origin,
            width: panel.0,
            height: panel.1,
            output: name.into(),
            attachment,
        })
    }

    pub async fn prepare_control_center(
        &self,
        edge: crate::settings::BarEdge,
        left_edge: u32,
        right_edge: u32,
        metrics: crate::settings::Metrics,
        anchor: iced::Rectangle,
        controls: ControlContent,
    ) -> Result<ControlGeometry, String> {
        if left_edge > 64 || right_edge > 64 {
            return Err(tr("shell-invalid-desktop-frame-inset").into());
        }
        let output = self.focused_output().await?;
        let primary = self.desktop_output().await?;
        control_geometry(&output)?;
        let maximum_width = (output["width"]
            .as_f64()
            .expect("control_geometry validated finite output dimensions and scale")
            / output["scale"]
                .as_f64()
                .expect("control_geometry validated finite output dimensions and scale")
            - 24.0) as f32;
        let radius = f32::from(metrics.radius);
        let padding = crate::panel_style::INSET;
        let width = (crate::control_layout::grid_width_for(
            f32::from(metrics.text),
            controls.grid.layout.column_count(),
        ) + padding * 2.0)
            .min(maximum_width);
        let name = output["name"]
            .as_str()
            .ok_or_else(|| tr("shell-missing-output-name"))?;
        let scale = output["scale"]
            .as_f64()
            .ok_or_else(|| tr("shell-missing-output-scale"))?;
        let screen_width =
            (output["width"].as_f64().ok_or("Missing output width")? / scale).round();
        let (x, width, attachment) = popup_layout(
            screen_width as f32,
            metrics,
            width,
            left_edge as f32,
            right_edge as f32,
            popup_anchor(
                Some(anchor),
                primary["name"] == output["name"],
                screen_width as f32,
                f32::from(metrics.bar),
                1.0,
            ),
        )?;
        let (left, right) = attachment.insets(radius);
        let preferred = controls.reserved_height(
            width - left - right - padding * 2.0,
            crate::control_layout::row_height(f32::from(metrics.text)),
            padding,
            attachment.join(radius),
        );
        let available = (output["height"]
            .as_f64()
            .expect("control_geometry validated finite output dimensions and scale")
            / scale)
            .round() as f32
            - f32::from(metrics.bar_band())
            - f32::from(
                metrics
                    .islands
                    .map_or(metrics.frame, |style| style.edge_gap),
            );
        let height = super::policy::control_height(preferred, available);
        let y = attached_y(&output, height, edge, metrics)?;
        let panel_origin = Some(iced::Point::new(x, y as f32));
        let panel = (width, height);
        let (x, y, width, height) = shadowed(
            x,
            y,
            width,
            height,
            edge == crate::settings::BarEdge::Bottom,
            attachment,
        );
        let lua = format!(
            "hl.window_rule({{name=\"desktop-control-center\",match={{class=\"^dev[.]enzim[.]ControlCenter$\"}},float=true,pin=true,monitor={},move={},size={},min_size=\"{width} {height}\",max_size=\"{width} {height}\",border_size=0,rounding=0,decorate=false,no_anim=true,no_initial_focus=true,opacity=\"0 override\",render_unfocused=true,no_shadow=true,no_xdg_drags=true}})",
            serde_json::to_string(name).expect("serializing a string cannot fail"),
            serde_json::json!(format!("{x} {y}")),
            serde_json::json!(format!("{width} {height}"))
        );
        let pid = std::process::id();
        let absolute_x = x + output["x"].as_f64().ok_or("Missing output origin")? as f32;
        let absolute_y = y + output["y"].as_f64().ok_or("Missing output origin")?;
        let anchor = panel_anchor(edge, pid, absolute_x, absolute_y, width, height);
        let lua = format!(
            "{}\n{lua}\nfor _,w in ipairs(hl.get_windows()) do if w.mapped and w.pid=={pid} and w.class==\"dev.enzim.ControlCenter\" then enzui_move_popup_to_output(w,{monitor});{anchor}hl.dispatch(hl.dsp.window.resize({{window=w,x={width},y={height}}})) hl.dispatch(hl.dsp.window.move({{window=w,x={absolute_x},y={absolute_y}}})) end end",
            include_str!("../../../config/control-center.lua"),
            monitor = serde_json::json!(name),
        );
        let response = self.request(&["eval", &lua]).await?;
        if response.trim() != "ok" {
            return Err(tr("shell-control-center-placement-was-rejected").into());
        }
        Ok(ControlGeometry {
            panel_origin,
            width: panel.0,
            height: panel.1,
            output: name.into(),
            attachment,
        })
    }

    pub async fn prepare_launcher(
        &self,
        placement: PopupPlacement,
    ) -> Result<ControlGeometry, String> {
        if placement.metrics.islands.is_some() {
            return self
                .prepare_popup(
                    placement,
                    "dev.enzim.Launcher",
                    "desktop-island-launcher",
                    false,
                    false,
                    None,
                )
                .await;
        }
        let output = self.desktop_output().await?;
        control_geometry(&output)?;
        let name = output["name"]
            .as_str()
            .ok_or_else(|| tr("shell-missing-launcher-output"))?;
        let scale = output["scale"]
            .as_f64()
            .ok_or_else(|| tr("shell-missing-output-scale"))?;
        let width = 720.0_f32.min(
            (output["width"]
                .as_f64()
                .expect("control_geometry validated finite output dimensions and scale")
                / scale)
                .round() as f32
                - f32::from(placement.metrics.frame) * 2.0,
        );
        let height = 500.0_f32.min(
            (output["height"]
                .as_f64()
                .expect("control_geometry validated finite output dimensions and scale")
                / scale)
                .round() as f32
                - f32::from(placement.metrics.bar + placement.metrics.frame),
        );
        if width < 240.0 || height < 160.0 {
            return Err(tr("shell-output-is-too-small-for-applications").into());
        }
        let lua = format!(
            "{}hl.window_rule({{name=\"desktop-frame-launcher\",match={{class=\"^dev[.]enzim[.]Launcher$\"}},float=true,pin=false,center=true,monitor={},size={},border_size=0,rounding=16,no_anim=true}})",
            launcher_rule_selection(false),
            serde_json::to_string(name).expect("serializing a string cannot fail"),
            serde_json::json!(format!("{width} {height}"))
        );
        if self.request(&["eval", &lua]).await?.trim() != "ok" {
            return Err(tr("shell-applications-placement-was-rejected").into());
        }
        Ok(ControlGeometry {
            panel_origin: None,
            width,
            height,
            output: name.into(),
            attachment: Default::default(),
        })
    }

    pub async fn prepare_plugin_panel(
        &self,
        placement: PopupPlacement,
    ) -> Result<ControlGeometry, String> {
        self.prepare_popup(
            placement,
            "dev.enzim.PluginPanel",
            "desktop-plugin-panel",
            true,
            false,
            None,
        )
        .await
    }
    /// Anchors an open Control Center to the bar while its height changes.
    pub async fn prepare_notification_center(
        &self,
        placement: PopupPlacement,
        passive: bool,
    ) -> Result<ControlGeometry, String> {
        self.prepare_popup(
            placement,
            "dev.enzim.NotificationCenter",
            "desktop-notification-center",
            true,
            passive,
            None,
        )
        .await
    }
    pub async fn prepare_notification_popup(
        &self,
        placement: PopupPlacement,
        position: Position,
        output: Option<&str>,
        obstacle: Option<(String, iced::Rectangle)>,
    ) -> Result<ControlGeometry, String> {
        self.prepare_popup(
            placement,
            TOASTS,
            "desktop-notification-toasts",
            // Under the pointer the compositor holds back a size the panel
            // asks for itself.
            true,
            true,
            Some(NotificationPlacement {
                position,
                output,
                obstacle,
            }),
        )
        .await
    }
    pub async fn activity_pointer_inside(&self, anchor: iced::Rectangle) -> bool {
        let owner = std::process::id();
        let right = anchor.x + anchor.width;
        let bottom = anchor.y + anchor.height;
        let query = format!(
            "repl local p=hl.get_cursor_pos() for _,w in ipairs(hl.get_windows()) do if w.mapped and w.pid=={owner} then local x=p.x-w.at.x local y=p.y-w.at.y if w.class==\"dev.enzim.Desktop\" and x>={left} and x<{right} and y>={top} and y<{bottom} then return true end if w.class==\"dev.enzim.NotificationCenter\" and x>=0 and y>=0 and x<w.size.x and y<w.size.y then return true end end end return false",
            left = anchor.x,
            top = anchor.y,
        );
        self.request(&["--batch", &query])
            .await
            .is_ok_and(|value| value.trim() == "true")
    }

    async fn prepare_popup(
        &self,
        placement: PopupPlacement,
        class: &str,
        rule: &str,
        resize_existing: bool,
        passive: bool,
        notification: Option<NotificationPlacement<'_>>,
    ) -> Result<ControlGeometry, String> {
        let PopupPlacement {
            bar,
            left,
            right,
            metrics,
            anchor,
            body,
        } = placement;
        if left > 64
            || right > 64
            || !body.width.is_finite()
            || !body.height.is_finite()
            || !(240.0..=640.0).contains(&body.width)
            || !(48.0..=800.0).contains(&body.height)
        {
            return Err(tr("shell-invalid-plugin-panel-geometry").into());
        }
        let toasts = notification.is_some();
        let follow_focus = toasts || class == "dev.enzim.NotificationCenter" && !passive;
        let primary = self.desktop_output().await?;
        let output = if let Some(name) = notification.as_ref().and_then(|n| n.output) {
            match self.named_desktop_output(name).await {
                Ok(output) => output,
                Err(_) => self.focused_output().await?,
            }
        } else if follow_focus {
            self.focused_output().await?
        } else {
            primary.clone()
        };
        control_geometry(&output)?;
        let name = output["name"]
            .as_str()
            .ok_or_else(|| tr("shell-missing-plugin-panel-output"))?;
        let scale = output["scale"]
            .as_f64()
            .ok_or_else(|| tr("shell-missing-output-scale"))?;
        let screen_width =
            (output["width"].as_f64().ok_or("Missing output width")? / scale).round() as f32;
        let position = notification
            .as_ref()
            .map_or(Position::UnderBell, |n| n.position);
        let edge = position.edge(bar);
        let alignment = match position {
            Position::TopLeft | Position::BottomLeft => 0.0,
            Position::TopRight | Position::BottomRight => 1.0,
            Position::UnderBell => 0.5,
        };
        let anchor = popup_anchor(
            anchor,
            primary["name"] == output["name"],
            screen_width,
            f32::from(metrics.bar),
            alignment,
        );
        let (mut x, mut width, mut attachment) = popup_layout(
            screen_width,
            metrics,
            body.width,
            left as f32,
            right as f32,
            anchor,
        )?;
        let height = (body.height + attachment.join(f32::from(metrics.radius))).min(
            (output["height"].as_f64().ok_or("Missing output height")? / scale).round() as f32
                - f32::from(metrics.bar_band())
                - f32::from(
                    metrics
                        .islands
                        .map_or(metrics.frame, |style| style.edge_gap),
                ),
        );
        let height = if resize_existing {
            even_height(height)
        } else {
            height
        };
        let y = if edge == bar {
            attached_y(&output, height, edge, metrics)?
        } else {
            let inset = f64::from(
                metrics
                    .islands
                    .map_or(metrics.frame, |style| style.edge_gap),
            );
            if edge == crate::settings::BarEdge::Top {
                inset
            } else {
                output["height"].as_f64().ok_or("Missing output height")? / scale
                    - inset
                    - f64::from(height)
            }
        };
        if let Some((output, obstacle)) = notification.and_then(|n| n.obstacle)
            && output == name
            && obstacle.intersects(&iced::Rectangle {
                x,
                y: y as f32,
                width,
                height,
            })
        {
            let join = if metrics.islands.is_none() {
                f32::from(metrics.radius)
            } else {
                0.0
            };
            let half = body.width / 2.0 + join;
            let center = if obstacle.center_x() > screen_width / 2.0 {
                obstacle.x - 8.0 - half
            } else {
                obstacle.x + obstacle.width + 8.0 + half
            };
            if (half..=screen_width - half).contains(&center) {
                (x, width, attachment) = popup_layout(
                    screen_width,
                    metrics,
                    body.width,
                    left as f32,
                    right as f32,
                    iced::Rectangle {
                        x: center - 0.5,
                        width: 1.0,
                        ..anchor
                    },
                )?;
            }
        }
        let panel_origin = Some(iced::Point::new(x, y as f32));
        let panel = (width, height);
        let (x, y, width, height) = shadowed(
            x,
            y,
            width,
            height,
            edge == crate::settings::BarEdge::Bottom,
            attachment,
        );
        let size_lock = if resize_existing {
            format!(",min_size=\"{width} {height}\",max_size=\"{width} {height}\"")
        } else {
            String::new()
        };
        let resize = if resize_existing {
            // The scene anchors only panels it owns, and pop-ups are not one.
            let anchor = if toasts || bar != crate::settings::BarEdge::Bottom {
                String::new()
            } else {
                panel_anchor(
                    bar,
                    std::process::id(),
                    x + output["x"].as_f64().ok_or("Missing output origin")? as f32,
                    y + output["y"].as_f64().ok_or("Missing output origin")?,
                    width,
                    height,
                )
            };
            format!("{anchor}hl.dispatch(hl.dsp.window.resize({{window=w,x={width},y={height}}}));")
        } else {
            String::new()
        };
        let switch = if class == "dev.enzim.Launcher" {
            launcher_rule_selection(true)
        } else {
            ""
        };
        let unfocused = if toasts { ",no_initial_focus=true" } else { "" };
        let focus_rule = if toasts {
            ""
        } else if passive {
            r#"hl.window_rule({name="desktop-activity-preview",match={class="^dev[.]enzim[.]NotificationCenter$"},enabled=true,no_initial_focus=true,no_follow_mouse=true});"#
        } else if class == "dev.enzim.NotificationCenter" {
            r#"hl.window_rule({name="desktop-activity-preview",enabled=false});"#
        } else {
            ""
        };
        let follow_output = if follow_focus {
            format!("enzui_move_popup_to_output(w,{});", serde_json::json!(name))
        } else {
            String::new()
        };
        let lua = format!(
            "{}\n{switch}{focus_rule}hl.window_rule({{name={},match={{class={}}},float=true,pin=true,monitor={},move={},size={},border_size=0,rounding=0,decorate=false,no_anim=true,no_shadow=true,no_xdg_drags=true{unfocused}{size_lock}}});for _,w in ipairs(hl.get_windows()) do if w.mapped and w.pid=={} and w.class=={} then {follow_output}{resize}hl.dispatch(hl.dsp.window.move({{window=w,x={},y={}}})) end end",
            include_str!("../../../config/control-center.lua"),
            serde_json::to_string(rule).expect("serializing a string cannot fail"),
            serde_json::to_string(&format!("^{}$", class.replace('.', "[.]")))
                .expect("serializing a string cannot fail"),
            serde_json::to_string(name).expect("serializing a string cannot fail"),
            serde_json::json!(format!("{x} {y}")),
            serde_json::json!(format!("{width} {height}")),
            std::process::id(),
            serde_json::to_string(class).expect("serializing a string cannot fail"),
            x + output["x"]
                .as_f64()
                .ok_or_else(|| tr("shell-missing-output-origin"))? as f32,
            y + output["y"]
                .as_f64()
                .ok_or_else(|| tr("shell-missing-output-origin"))?
        );
        if self.request(&["eval", &lua]).await?.trim() != "ok" {
            return Err(tr("shell-plugin-panel-placement-was-rejected").into());
        }
        Ok(ControlGeometry {
            panel_origin,
            width: panel.0,
            height: panel.1,
            output: name.into(),
            attachment,
        })
    }

    pub async fn prepare_notification_toasts(
        &self,
        placement: ToastPlacement,
    ) -> Result<ControlGeometry, String> {
        use crate::{notifications::preferences::Position, settings::BarEdge};
        let ToastPlacement {
            bar,
            metrics,
            left,
            right,
            width,
            heights,
            count,
            position,
            overshoot,
        } = placement;
        use crate::notifications::card::SHADOW_MARGIN;
        if left > 64
            || right > 64
            || !width.is_finite()
            || !(240.0..=640.0).contains(&width)
            || !(0.0..=MAX_TOAST_OVERSHOOT).contains(&overshoot)
        {
            return Err(tr("shell-invalid-notification-toast-geometry").into());
        }
        let output = self.focused_output().await?;
        control_geometry(&output)?;
        let name = output["name"]
            .as_str()
            .ok_or_else(|| tr("shell-missing-toast-output"))?;
        let scale = output["scale"]
            .as_f64()
            .ok_or_else(|| tr("shell-missing-output-scale"))?;
        let screen_width =
            (output["width"].as_f64().ok_or("Missing output width")? / scale).round() as f32;
        let screen_height =
            (output["height"].as_f64().ok_or("Missing output height")? / scale).round() as f32;
        let islands = metrics.islands.is_some();
        let (left_gap, left_margin) = crate::notifications::card::toast_edge(left, islands);
        let (right_gap, right_margin) = crate::notifications::card::toast_edge(right, islands);
        // Beside the bar the cards clear its band (islands float below their
        // edge gap); elsewhere they keep the frame's inner gap.
        let band =
            f32::from(metrics.bar_band()) + if metrics.islands.is_some() { 0.0 } else { 8.0 };
        let far =
            f32::from(metrics.screen_inset()) + if metrics.islands.is_some() { 0.0 } else { 8.0 };
        let top = if bar == BarEdge::Top { band } else { far } - SHADOW_MARGIN;
        let bottom = if bar == crate::settings::BarEdge::Bottom {
            band
        } else {
            far
        } - SHADOW_MARGIN;
        let card_width = width.min((screen_width - left_gap - right_gap).max(1.0));
        let start = matches!(position, Position::TopLeft | Position::BottomLeft);
        let edge_margin = if start { left_margin } else { right_margin };
        let width = card_width + SHADOW_MARGIN + edge_margin + overshoot;
        let height =
            notification_toast_height(&heights[..count.min(5)], screen_height - top - bottom)?;
        let lower = position.is_bottom(bar);
        let x = if start {
            left_gap - left_margin
        } else {
            screen_width - right_gap - card_width - SHADOW_MARGIN - overshoot
        };
        let y = if lower {
            screen_height - bottom - height
        } else {
            top
        };
        let absolute_x = x + output["x"].as_f64().ok_or("Missing output origin")? as f32;
        let absolute_y = y + output["y"].as_f64().ok_or("Missing output origin")? as f32;
        // The rule places a newly mapped window. Registering it again re-applies it to the
        // mapped window, which moves it by a pixel, so a shown stack is resized and moved
        // directly. The rule has no size limits: re-applied later, they would clamp a stack
        // resized since it opened.
        let lua = format!(
            "{}\nlocal placed=false for _,w in ipairs(hl.get_windows()) do if w.mapped and w.pid=={} and w.class==\"dev.enzim.NotificationToasts\" then placed=true enzui_move_popup_to_output(w,{monitor});if w.size.x~={width} or w.size.y~={height} then hl.dispatch(hl.dsp.window.resize({{window=w,x={width},y={height}}})) end if w.at.x~={absolute_x} or w.at.y~={absolute_y} then hl.dispatch(hl.dsp.window.move({{window=w,x={absolute_x},y={absolute_y}}})) end end end if not placed then hl.window_rule({{name=\"desktop-notification-toasts\",match={{class=\"^dev[.]enzim[.]NotificationToasts$\"}},float=true,pin=true,monitor={monitor},move={},size={},border_size=0,rounding=0,decorate=false,no_anim=true,no_shadow=true,no_initial_focus=true,no_xdg_drags=true}}) end",
            include_str!("../../../config/control-center.lua"),
            std::process::id(),
            serde_json::json!(format!("{x} {y}")),
            serde_json::json!(format!("{width} {height}")),
            monitor = serde_json::json!(name),
        );
        if self.request(&["eval", &lua]).await?.trim() != "ok" {
            return Err(tr("shell-notification-toast-placement-was-rejected").into());
        }
        Ok(ControlGeometry {
            panel_origin: None,
            width,
            height,
            output: name.into(),
            attachment: Default::default(),
        })
    }

    /// Returns focus from the desktop or a retired popup, preserving a new popup.
    pub async fn return_focus_to_app(&self) -> Result<(), String> {
        if crate::session_lock::locked() {
            return Ok(());
        }
        let active: serde_json::Value =
            serde_json::from_str(&self.request(&["-j", "activewindow"]).await?).unwrap_or_default();
        let class = active["class"].as_str().unwrap_or_default();
        let desktop = matches!(
            class,
            "" | "dev.enzim.Desktop" | "dev.enzim.Sidebar" | "dev.enzim.AssistantTrigger"
        );
        let popup = matches!(
            class,
            "dev.enzim.QuickSearch"
                | "dev.enzim.ControlCenter"
                | "dev.enzim.NotificationCenter"
                | "dev.enzim.WorkspaceOverview"
        );
        let retired = active["mapped"].as_bool() == Some(false)
            || active["hidden"].as_bool() == Some(true)
            || active["visible"].as_bool() == Some(false);
        if desktop || (popup && retired) {
            self.focus_previous().await
        } else {
            Ok(())
        }
    }

    /// Focuses the app window used most recently on the active desktop,
    /// passing over the shell's own surfaces (the bar, overlays).
    pub async fn focus_previous(&self) -> Result<(), String> {
        match self.switcher_windows().await?.into_iter().next() {
            Some(entry) => self.focus_exact(&entry.target).await,
            None => Ok(()),
        }
    }

    async fn focus_exact(&self, target: &WindowTarget) -> Result<(), String> {
        if !target.address.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Err(tr("shell-invalid-window-address").into());
        }
        let lua = format!(
            "local old=hl.get_config(\"cursor.no_warps\");hl.config({{cursor={{no_warps=true}}}});local found=false;for _,w in ipairs(hl.get_windows()) do if w.mapped and w.address=={} and w.pid=={} then hl.dispatch(hl.dsp.focus({{window=w}}));found=true end end;hl.config({{cursor={{no_warps=old}}}});return found and \"ok\" or \"missing\"",
            serde_json::to_string(&target.address)
                .map_err(|_| tr("shell-invalid-window-address"))?,
            target.pid,
        );
        if self.request(&["eval", &lua]).await?.trim() == "ok" {
            Ok(())
        } else {
            Err(tr("shell-the-window-being-typed-into-went-away").into())
        }
    }

    async fn active_window(&self) -> Option<serde_json::Value> {
        serde_json::from_str(&self.request(&["-j", "activewindow"]).await.ok()?).ok()
    }

    /// The app window that has the keyboard; `None` while the Shell or a prompt has it.
    pub async fn typing_window(&self) -> Option<WindowTarget> {
        let active = self.active_window().await?;
        let class = active["class"].as_str().unwrap_or_default();
        let app = class == "dev.enzim.AssistantPanel"
            || !class.is_empty() && !crate::workspaces::is_shell_surface(class);
        (app && !PROMPTS.contains(&class))
            .then(|| crate::search::compositor::target(&active))
            .flatten()
    }
    pub async fn ask_before_middle_click(&self, asks: bool) -> Result<(), String> {
        let lua = format!("hl.config({{misc={{middle_click_asks={asks}}}}}) return 'ok'");
        match self.request(&["eval", &lua]).await?.trim() {
            "ok" => Ok(()),
            other => Err(other.to_owned()),
        }
    }
    /// Whether the compositor still waited for this answer. `false` lets the clicked field
    /// paste the selected text, also after a list had opened for the click.
    pub async fn answer_middle_click(&self, click: u32, opened: bool) -> bool {
        let lua = format!(
            "local done=hl.dispatch(hl.dsp.middle_click_paste({click},{opened})) return done and done.ok and 'ok' or 'late'"
        );
        self.request(&["eval", &lua])
            .await
            .is_ok_and(|reply| reply.trim() == "ok")
    }

    /// The window a panel opened now returns to: the one with the keyboard, or the last one
    /// used on this desktop while a bar or popup of the Shell has it.
    pub async fn paste_origin(&self) -> Option<WindowTarget> {
        let active = self.active_window().await.unwrap_or_default();
        let class = active["class"].as_str().unwrap_or_default();
        if class == "dev.enzim.AssistantPanel"
            || !class.is_empty() && !crate::workspaces::is_shell_surface(class)
        {
            return crate::search::compositor::target(&active);
        }
        let windows = self.switcher_windows().await.ok()?;
        windows.into_iter().next().map(|entry| entry.target)
    }

    /// Gives `origin` the keyboard again once a panel has closed. Its class, or `None` when it
    /// is gone, does not get the keyboard, or asks for a password or a permission.
    pub async fn return_to(&self, origin: &WindowTarget) -> Option<String> {
        let mut asked = false;
        for _ in 0..12 {
            let active = self.active_window().await.unwrap_or_default();
            let class = active["class"].as_str().unwrap_or_default();
            if PROMPTS.contains(&class) {
                return None;
            }
            if active["address"] == origin.address.as_str() && active["pid"] == origin.pid {
                return Some(class.to_owned());
            }
            if class != "dev.enzim.PluginPanel" && !std::mem::replace(&mut asked, true) {
                self.focus_exact(origin).await.ok()?;
                continue;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        None
    }

    /// Places a shell-owned overlay; Capture always covers the complete output.
    pub async fn prepare_capture_overlay(
        &self,
        output: &str,
        index: usize,
    ) -> Result<ControlGeometry, String> {
        let output = self.named_desktop_output(output).await?;
        control_geometry(&output)?;
        let name = output["name"]
            .as_str()
            .ok_or_else(|| tr("shell-missing-output"))?;
        let scale = output["scale"]
            .as_f64()
            .ok_or_else(|| tr("shell-missing-output-scale"))?;
        let width = (output["width"].as_f64().unwrap_or_default() / scale).round() as f32;
        let height = (output["height"].as_f64().unwrap_or_default() / scale).round() as f32;
        let size = serde_json::json!(format!("{width} {height}"));
        let lua = format!(
            "hl.window_rule({{name='desktop-overlay-capture-{index}',match={{class='^dev[.]enzim[.]Capture-{index}$'}},float=true,pin=true,monitor={},move='0 0',size={size},min_size={size},max_size={size},border_size=0,rounding=0,decorate=false,no_anim=true,no_shadow=true,no_initial_focus={},no_xdg_drags=true}})",
            serde_json::json!(name),
            index != 0
        );
        if self.request(&["eval", &lua]).await?.trim() != "ok" {
            return Err(tr("shell-overlay-placement-was-rejected").into());
        }
        Ok(ControlGeometry {
            panel_origin: None,
            width,
            height,
            output: name.into(),
            attachment: Default::default(),
        })
    }

    /// Gives what is typed while the clipboard list is open to `target`, closing the list.
    pub async fn type_past_list(&self, target: &WindowTarget) -> Result<(), String> {
        let address =
            serde_json::to_string(&target.address).expect("serializing a string cannot fail");
        let lua = format!(
            "{}\nenzui_clipboard_typing({address},{}) return 'ok'",
            include_str!("../../../config/control-center.lua"),
            target.pid
        );
        match self.request(&["eval", &lua]).await?.trim() {
            "ok" => Ok(()),
            other => Err(other.to_owned()),
        }
    }

    async fn pointer(&self) -> Option<(f64, f64)> {
        let reply = self.request(&["-j", "cursorpos"]).await.ok()?;
        let cursor: serde_json::Value = serde_json::from_str(&reply).ok()?;
        cursor["x"].as_f64().zip(cursor["y"].as_f64())
    }

    pub async fn prepare_overlay(
        &self,
        class: &str,
        width: f32,
        height: f32,
        centred: bool,
        metrics: crate::settings::Metrics,
        bar: crate::settings::BarEdge,
    ) -> Result<ControlGeometry, String> {
        self.prepare_overlay_avoiding(class, (width, height), centred, metrics, bar, None)
            .await
    }

    pub async fn prepare_overlay_avoiding(
        &self,
        class: &str,
        (width, height): (f32, f32),
        centred: bool,
        metrics: crate::settings::Metrics,
        bar: crate::settings::BarEdge,
        obstacle: Option<(String, iced::Rectangle)>,
    ) -> Result<ControlGeometry, String> {
        use crate::{reveal::Attachment, settings::BarEdge};
        if !matches!(
            class,
            "dev.enzim.Osd"
                | "dev.enzim.EmojiPicker"
                | "dev.enzim.WritingTools"
                | "dev.enzim.ClipboardPicker"
                | "dev.enzim.Keyboard"
                | "dev.enzim.Dictation"
                | "dev.enzim.DictationPermission"
        ) {
            return Err(tr("shell-unknown-overlay").into());
        }
        // Hyprland denies pointer input to no-focus windows; the keyboard instead skips focus
        // on mapping.
        let focus = match class {
            "dev.enzim.EmojiPicker" | "dev.enzim.WritingTools" | "dev.enzim.ClipboardPicker" => "",
            "dev.enzim.DictationPermission" => "stay_focused=true,",
            "dev.enzim.Keyboard" => "no_initial_focus=true,",
            _ => "no_initial_focus=true,no_focus=true,",
        };
        // The dictation permission matches the desktop's other permission prompts.
        let frame = if class == "dev.enzim.DictationPermission" {
            "rounding=16,dim_around=true,"
        } else {
            "rounding=0,no_anim=true,no_shadow=true,"
        };
        if !(width.is_finite()
            && height.is_finite()
            && (1.0..=1600.0).contains(&width)
            && (1.0..=900.0).contains(&height))
        {
            return Err(tr("shell-invalid-overlay-geometry").into());
        }
        let (pointer, anchored_to_window) = if class == "dev.enzim.WritingTools" {
            let active = self
                .request(&["-j", "activewindow"])
                .await
                .ok()
                .and_then(|reply| serde_json::from_str::<serde_json::Value>(&reply).ok());
            if let Some(pos) = writing_tools_window_anchor(active.as_ref(), width) {
                (Some(pos), true)
            } else {
                (self.pointer().await, false)
            }
        } else if class == "dev.enzim.ClipboardPicker" {
            (self.pointer().await, false)
        } else {
            (None, false)
        };
        let mut output = self.desktop_output().await?;
        if let Some((x, y)) = pointer {
            let monitors = self.request(&["-j", "monitors"]).await?;
            if let Ok(monitors) = serde_json::from_str::<Vec<serde_json::Value>>(&monitors)
                && let Some(monitor) = monitors.into_iter().find_map(|mut output| {
                    if output["transform"]
                        .as_i64()
                        .is_some_and(|transform| transform % 2 == 1)
                    {
                        let (width, height) = (output["width"].take(), output["height"].take());
                        output["width"] = height;
                        output["height"] = width;
                    }
                    let (ox, oy) = (output["x"].as_f64()?, output["y"].as_f64()?);
                    let scale = output["scale"].as_f64()?;
                    let (w, h) = (
                        output["width"].as_f64()? / scale,
                        output["height"].as_f64()? / scale,
                    );
                    (x >= ox && x < ox + w && y >= oy && y < oy + h).then_some(output)
                })
            {
                output = monitor;
            }
        }
        control_geometry(&output)?;
        let name = output["name"]
            .as_str()
            .ok_or_else(|| tr("shell-missing-output"))?;
        let scale = output["scale"]
            .as_f64()
            .ok_or_else(|| tr("shell-missing-output-scale"))?;
        let screen_width =
            (output["width"].as_f64().ok_or("Missing output width")? / scale).round() as f32;
        let screen_height =
            (output["height"].as_f64().ok_or("Missing output height")? / scale).round() as f32;
        let bottom = if bar == crate::settings::BarEdge::Bottom {
            f32::from(metrics.bar_band())
        } else {
            f32::from(metrics.screen_inset())
        } + 48.0;
        // A layout with long rows asks for a wider keyboard; on a narrow
        // output it keeps a margin and narrows its keys instead.
        let width = if class == "dev.enzim.Keyboard" {
            width.min((screen_width - 16.0).max(1.0)).round()
        } else {
            width
        };
        let x = ((screen_width - width) / 2.0).max(0.0).round();
        let y = if centred {
            ((screen_height - height) / 2.0).max(0.0).round()
        } else {
            (screen_height - bottom - height).max(0.0).round()
        };
        let ox = output["x"].as_f64().ok_or("Missing output origin")? as f32;
        let oy = output["y"].as_f64().ok_or("Missing output origin")? as f32;
        let (x, y) = if let Some((px, py)) = pointer {
            let inset = f32::from(metrics.bar_band());
            let px = px as f32 - ox;
            let py = py as f32 - oy;
            if class == "dev.enzim.ClipboardPicker" {
                // Over a bar if need be: with the pointer on the list, a second click pastes.
                let edge = 8.0;
                (
                    (px - 30.0).clamp(edge, (screen_width - width - edge).max(edge)),
                    (py - 30.0).clamp(edge, (screen_height - height - edge).max(edge)),
                )
            } else if anchored_to_window {
                (
                    px.clamp(0.0, (screen_width - width).max(0.0)),
                    py.clamp(inset, (screen_height - height - inset).max(inset)),
                )
            } else {
                let below = py + 14.0;
                let y = if below + height <= screen_height - inset {
                    below
                } else {
                    py - height - 14.0
                };
                (
                    (px + 12.0).clamp(0.0, (screen_width - width).max(0.0)),
                    y.clamp(inset, (screen_height - height - inset).max(inset)),
                )
            }
        } else {
            (x, y)
        };
        let (x, y, width, height, attachment) = if class == "dev.enzim.Dictation" {
            let radius = f32::from(metrics.radius);
            let bottom = bar == BarEdge::Bottom;
            let (attachment, width, gap) = if metrics.islands.is_some() {
                (
                    Attachment::Island {
                        center: width / 2.0,
                        seed_width: width,
                    },
                    width,
                    -3.0,
                )
            } else {
                (Attachment::Bar, width + 2.0 * radius, 0.0)
            };
            let height = height + attachment.join(radius);
            let y = attached_y(&output, height, bar, metrics)? + if bottom { -gap } else { gap };
            let x = ((screen_width - width) / 2.0).max(0.0).round();
            let (x, y, width, height) = shadowed(x, y, width, height, bottom, attachment);
            (x, y as f32, width, height, attachment)
        } else {
            (x, y, width, height, Attachment::default())
        };
        let mut x = x;
        let mut y = y;
        if let Some((output, panel)) = obstacle
            && output == name
            && panel.intersects(&iced::Rectangle { x, y, width, height })
        {
            // Keep the permission buttons clear of the Assistant on the same display.
            if let Some(left) = [panel.x - width - 8.0, panel.x + panel.width + 8.0]
                .into_iter()
                .find(|left| *left >= 0.0 && *left + width <= screen_width)
            {
                x = left.round();
            } else if let Some(top) = [panel.y - height - 8.0, panel.y + panel.height + 8.0]
                .into_iter()
                .find(|top| *top >= 0.0 && *top + height <= screen_height)
            {
                y = top.round();
            }
        }
        let absolute_x = x + ox;
        let absolute_y = y + oy;
        let size = serde_json::json!(format!("{width} {height}"));
        let rule = class
            .replace("dev.enzim.", "desktop-overlay-")
            .to_lowercase();
        let pattern = format!("^{}$", class.replace('.', "[.]"));
        let lua = format!(
            "hl.window_rule({{name={},match={{class={}}},float=true,pin=true,monitor={},move={},size={size},min_size={size},max_size={size},border_size=0,{frame}decorate=false,{focus}no_xdg_drags=true}});for _,w in ipairs(hl.get_windows()) do if w.mapped and w.pid=={} and w.class=={} then hl.dispatch(hl.dsp.window.resize({{window=w,x={width},y={height}}})) hl.dispatch(hl.dsp.window.move({{window=w,x={absolute_x},y={absolute_y}}})) end end",
            serde_json::to_string(&rule).expect("serializing a string cannot fail"),
            serde_json::to_string(&pattern).expect("serializing a string cannot fail"),
            serde_json::to_string(name).expect("serializing a string cannot fail"),
            serde_json::json!(format!("{x} {y}")),
            std::process::id(),
            serde_json::to_string(class).expect("serializing a string cannot fail"),
        );
        if self.request(&["eval", &lua]).await?.trim() != "ok" {
            return Err(tr("shell-overlay-placement-was-rejected").into());
        }
        Ok(ControlGeometry {
            panel_origin: None,
            width,
            height,
            output: name.into(),
            attachment,
        })
    }

    /// Has presses on the dictation indicator's buttons reported as
    /// [`crate::commands::DictationContact`] instead of reaching the window below. The rectangles
    /// are in the indicator's own coordinates; `None` ends it.
    ///
    /// # Errors
    ///
    /// Returns an error when the compositor cannot report them.
    pub async fn watch_dictation(
        &self,
        areas: Option<(
            iced::Rectangle,
            Vec<(crate::commands::DictationButton, iced::Rectangle)>,
        )>,
    ) -> Result<(), String> {
        let arguments = areas.map_or_else(String::new, |(surface, buttons)| {
            let numbers = |r: iced::Rectangle| format!("{},{},{},{}", r.x, r.y, r.width, r.height);
            let buttons = buttons
                .into_iter()
                .map(|(button, area)| format!("{{\"{}\",{}}}", button.name(), numbers(area)))
                .collect::<Vec<_>>()
                .join(",");
            format!(
                "{},\"dev.enzim.Dictation\",{{{}}},{{{buttons}}}",
                std::process::id(),
                numbers(surface)
            )
        });
        let lua = format!(
            "local p=hl.plugin and hl.plugin.enzui_pointer_events;return p and p.press_surface and p.press_surface({arguments}) and \"ok\" or \"unsupported\""
        );
        match self.request(&["eval", &lua]).await?.trim() {
            "ok" => Ok(()),
            answer => Err(answer.to_owned()),
        }
    }

    /// Places the spread over the shell output, leaving the bar and overview Search above it.
    pub async fn prepare_spread(
        &self,
        desktop: &crate::search::compositor::SpreadDesktop,
        overview: bool,
    ) -> Result<(), String> {
        let [x, y, width, height] = desktop.output;
        if !(1.0..=16384.0).contains(&width) || !(1.0..=16384.0).contains(&height) {
            return Err(tr("shell-invalid-spread-geometry").into());
        }
        let size = serde_json::json!(format!("{width} {height}"));
        let lua = format!(
            "hl.window_rule({{name='desktop-overlay-windowspread',match={{class='^dev[.]enzim[.]WindowSpread$'}},float=true,pin=true,monitor={},move={},size={size},min_size={size},max_size={size},border_size=0,rounding=0,decorate=false,no_anim=true,no_shadow=true,no_blur=true,no_xdg_drags=true,no_initial_focus={overview}}});for _,w in ipairs(hl.get_windows()) do if w.mapped and w.pid=={} and w.class=='dev.enzim.WindowSpread' then hl.dispatch(hl.dsp.window.resize({{window=w,x={width},y={height}}})) hl.dispatch(hl.dsp.window.move({{window=w,x={x},y={y}}})) end end",
            serde_json::to_string(&desktop.output_name).expect("serializing a string cannot fail"),
            serde_json::json!("0 0"),
            std::process::id(),
        );
        if self.request(&["eval", &lua]).await?.trim() != "ok" {
            return Err(tr("shell-window-spread-placement-was-rejected").into());
        }
        Ok(())
    }

    /// Hides the spread's windows while its pictures stand in for them.
    pub async fn spread_hide(
        &self,
        addresses: &[String],
        output: Option<&str>,
    ) -> Result<(), String> {
        let list = addresses
            .iter()
            .map(|address| spread_address(address))
            .collect::<Result<Vec<_>, _>>()?;
        let reply = self
            .request(&[
                "eval",
                &format!(
                    "return enzui_spread_hide({{{}}}, {})",
                    list.join(","),
                    output.map_or_else(
                        || "nil".to_owned(),
                        |name| serde_json::json!(name).to_string()
                    )
                ),
            ])
            .await?;
        if reply.trim() == "ok" {
            Ok(())
        } else {
            Err(tr("shell-the-windows-could-not-be-hidden").into())
        }
    }

    /// Asks the application to close a window currently represented in the spread.
    pub async fn spread_request_close(&self, id: u64) -> Result<(), String> {
        let owner = std::process::id();
        let reply = self
            .request(&[
                "eval",
                &format!("return enzui_spread_request_close({owner}, '{id:x}')"),
            ])
            .await?;
        if reply.trim() == "ok" {
            Ok(())
        } else {
            Err(tr("shell-overview-window-close-failed").into())
        }
    }

    /// Moves a spread window to another desktop without switching to it.
    pub async fn spread_move(&self, id: u64, source: i64, destination: u32) -> Result<(), String> {
        let reply = self
            .request(&[
                "eval",
                &format!("return enzui_spread_move('{id:x}', {source}, {destination})"),
            ])
            .await?;
        if reply.trim() == "ok" {
            Ok(())
        } else {
            Err(tr("shell-overview-window-move-failed").into())
        }
    }

    /// Returns mapped window identities so a close request is confirmed by disappearance.
    pub async fn spread_live_windows(&self) -> Result<std::collections::HashSet<u64>, String> {
        let response = self.request(&["-j", "clients"]).await?;
        if response.len() > 2 * 1024 * 1024 {
            return Err(tr("shell-window-list-is-too-large").into());
        }
        let windows: Vec<serde_json::Value> =
            serde_json::from_str(&response).map_err(|_| tr("shell-invalid-window-list"))?;
        Ok(windows
            .into_iter()
            .filter(|window| window["mapped"] != false)
            .filter_map(|window| u64::from_str_radix(window["stableId"].as_str()?, 16).ok())
            .collect())
    }

    /// Shows the spread's windows again and focuses the given stable window ID.
    pub async fn spread_restore(&self, focus: Option<u64>) -> Result<(), String> {
        let focus = focus.map_or_else(|| "nil".into(), |id| format!("'{id:x}'"));
        let reply = self
            .request(&["eval", &format!("return enzui_spread_restore({focus})")])
            .await?;
        if reply.trim() == "ok" {
            Ok(())
        } else {
            Err(tr("shell-the-windows-could-not-be-shown-again").into())
        }
    }
}

fn spread_address(address: &str) -> Result<String, String> {
    let valid = address.len() > 2
        && address.len() <= 20
        && address.starts_with("0x")
        && address
            .strip_prefix("0x")
            .is_some_and(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()));
    if valid {
        Ok(format!("'{address}'"))
    } else {
        Err(tr("shell-invalid-window").into())
    }
}

fn writing_tools_window_anchor(
    active: Option<&serde_json::Value>,
    overlay_width: f32,
) -> Option<(f64, f64)> {
    let active = active?;
    let ax = active["at"].get(0)?.as_f64()?;
    let ay = active["at"].get(1)?.as_f64()?;
    let aw = active["size"].get(0)?.as_f64()?;
    let ah = active["size"].get(1)?.as_f64()?;
    if aw <= 0.0 || ah <= 0.0 {
        return None;
    }
    Some((ax + (aw - f64::from(overlay_width)) / 2.0, ay + 48.0))
}
