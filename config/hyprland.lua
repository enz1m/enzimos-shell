local mod = "SUPER"
local directory = debug.getinfo(1, "S").source:sub(2):match("^(.*)/")
dofile(directory .. "/shortcut-map.lua")
dofile(directory .. "/shell-metrics.lua")
dofile(directory .. "/motion.lua")
dofile(directory .. "/output-size.lua")
dofile(directory .. "/dock-policy.lua")
dofile(directory .. "/desktop-policy.lua")
dofile(directory .. "/panel-policy.lua")
dofile(directory .. "/display-frame.lua")
dofile(directory .. "/desktop-scale.lua")
dofile(directory .. "/wallpaper-layer.lua")
dofile(directory .. "/fullscreen-policy.lua")

hl.monitor({ output = "", mode = "1440x900@60", position = "0x0", scale = 1, reserved = { top = 36 } })
hl.env("XCURSOR_SIZE", "24")
hl.env("HYPRCURSOR_SIZE", "24")
hl.env("ENZUI_LOCK_XRAY", "1")
if os.getenv("ENZUI_DESKTOP_SESSION") == "installed" then
    local handoff <close> = io.open("/run/enzimos-drm-handoff/active", "r")
    if handoff then
        local tone = "202224"
        hl.config({ misc = { background_color = tonumber("ff" .. tone, 16) } })
        hl.env("AQ_DRM_START_COLOR", tone)
        hl.env("AQ_DRM_EXIT_COLOR", tone)
        hl.env("ENZUI_KEEP_INITIAL_SCANOUT", "1")
        -- If this compositor dies, the escrow replaces its frame with the tone.
        hl.env("AQ_DRM_SCANOUT_ESCROW", "/run/enzimos-drm-handoff/escrow")
    end
end
hl.config({
    general = {
        gaps_in = 6, gaps_out = 12, float_gaps = 12, border_size = 2, resize_on_border = true,
        col = { active_border = "rgba(92969da8)", inactive_border = "rgba(55585d00)" },
    },
    decoration = {
        rounding = 12,
        -- Only the Browser's frosted frame asks for this ("desktop-only-browser-blur"); enzUI
        -- glass is painted by the scene plugin.
        blur = {
            enabled = true, size = 8, passes = 3, new_optimizations = false,
            noise = 0, contrast = 1, brightness = 1, vibrancy = 0,
        },
        shadow = { enabled = true, range = 18, render_power = 3, color = "rgba(00000034)", color_inactive = "rgba(00000016)" },
        -- Applications that leave their frame to the compositor get a title bar; the Shell
        -- gives it the enzUI theme.
        titlebar = { enabled = true },
        dim_around = 0.22,
    },
    animations = { enabled = true },
    binds = { drag_center_window = false },
    input = { follow_mouse = 2, float_switch_override_focus = 0 },
    render = { direct_scanout = "auto", cm_auto_hdr = 0, expand_undersized_textures = false },
    misc = {
        protect_fullscreen_focus = true,
        vrr = "fullscreen_game",
        -- Allow a replacement client to recover the prompt while compositor enforcement remains
        -- active.
        allow_session_lock_restore = true,
        -- Keep desktop rendering beneath lock fades; client failure still leaves outputs
        -- covered.
        session_lock_xray = true,
        -- The panel belongs inside the reserved band, not the application work area.
        new_float_force_onscreen = 0,
        disable_hyprland_logo = true, disable_splash_rendering = true, force_default_wallpaper = 0,
        -- The desktop supervisor and portal environment own these integration checks.
        disable_watchdog_warning = true, disable_hyprland_guiutils_check = true, disable_xdg_env_checks = true,
        -- The launcher writes this configuration once and removes it at logout; a reload
        -- from the file watcher would only find it gone.
        disable_autoreload = true,
    },
    ecosystem = { no_update_news = true, no_donation_nag = true },
    -- Use the requested scale and round the logical size in Shell layout. Errors go to the
    -- compositor log instead of a bar across the screen.
    debug = { disable_scale_checks = true, suppress_errors = true },
})
enzui_apply_motion(100)

hl.window_rule({
    name = "desktop-panel", match = { class = "^dev[.]enzim[.]Desktop$" },
    float = true, pin = true, move = "0 0", size = "monitor_w 36",
    min_size = "monitor_w 36", max_size = "monitor_w 36",
    border_size = 0, rounding = 0, decorate = false, no_shadow = true, no_anim = true, no_initial_focus = true,
})
-- Copied content shown on the bar: screen captures, screenshots and remote viewers never see it.
hl.window_rule({
    name = "desktop-clipboard-preview", match = { class = "^dev[.]enzim[.]ClipboardPreview$" },
    float = true, pin = true, no_screen_share = true, border_size = 0, rounding = 6,
    decorate = false, no_anim = true, no_shadow = true, no_blur = true,
    no_initial_focus = true, no_focus = true,
})
-- Floating windows rise when focused or restacked, and the bar is one of them; the preview must
-- stay above it, so it rises again after anything that can restack the bar.
function enzui_raise_private_preview()
    for _, window in ipairs(hl.get_windows()) do
        if window.mapped and window.class == "dev.enzim.ClipboardPreview" then
            hl.dispatch(hl.dsp.window.alter_zorder({ mode = "top", window = window }))
        end
    end
end
if hl.on and not enzui_private_preview_hooks then
    enzui_private_preview_hooks = {}
    for _, event in ipairs({ "window.active", "window.open", "window.close", "window.fullscreen", "workspace.active" }) do
        table.insert(enzui_private_preview_hooks, hl.on(event, enzui_raise_private_preview))
    end
end
hl.window_rule({
    name = "desktop-launcher", match = { class = "^dev[.]enzim[.]Launcher$" },
    float = true, center = true, size = "720 500", border_size = 0, rounding = 16,
    decorate = false, no_anim = true,
})

hl.window_rule({
    name = "desktop-quick-search", match = { class = "^dev[.]enzim[.]QuickSearch$" },
    float = true, move = "10000 10000", no_initial_focus = true, border_size = 0, rounding = 0,
    decorate = false, no_anim = true, no_shadow = true, no_xdg_drags = true,
    suppress_event = "maximize fullscreen",
})

hl.window_rule({
    name = "desktop-welcome", match = { class = "^dev[.]enzim[.]Welcome$" },
    float = true, center = true,
})

hl.window_rule({
    name = "desktop-authentication", match = { class = "^dev[.]enzim[.]Authentication$" },
    float = true, center = true, pin = true, border_size = 0, rounding = 16,
    decorate = false, stay_focused = true, dim_around = true,
})
hl.window_rule({
    name = "desktop-keyring", match = { class = "^dev[.]enzim[.]KeyringPrompt$" },
    float = true, center = true, pin = true, border_size = 0, rounding = 16,
    decorate = false, stay_focused = true, dim_around = true,
})
hl.window_rule({
    name = "desktop-drive-unlock", match = { class = "^dev[.]enzim[.]DriveUnlock$" },
    float = true, center = true, pin = true, border_size = 0, rounding = 16,
    decorate = false, stay_focused = true, dim_around = true,
})
hl.window_rule({
    name = "desktop-pinentry", match = { class = "^dev[.]enzim[.]Pinentry$" },
    float = true, center = true, pin = true, border_size = 0, rounding = 16,
    decorate = false, stay_focused = true, dim_around = true,
})
hl.window_rule({
    name = "desktop-network-secrets", match = { class = "^dev[.]enzim[.]NetworkSecrets$" },
    float = true, center = true, pin = true, border_size = 0, rounding = 16,
    decorate = false, stay_focused = true, dim_around = true,
})
hl.window_rule({
    name = "desktop-file-chooser", match = { class = "^dev[.]enzim[.]FileChooser$" },
    float = true, center = true,
})
hl.window_rule({
    name = "desktop-portal-access", match = { class = "^dev[.]enzim[.]PortalAccess$" },
    float = true, center = true, pin = true, border_size = 0, rounding = 16,
    decorate = false, stay_focused = true, dim_around = true,
})
hl.window_rule({
    name = "desktop-portal-print", match = { class = "^dev[.]enzim[.]PortalPrint$" },
    float = true, center = true,
})
hl.window_rule({
    name = "desktop-portal-dialog", match = { class = "^dev[.]enzim[.]PortalDialog$" },
    float = true, center = true,
})
hl.window_rule({
    name = "desktop-share-picker", match = { class = "^dev[.]enzim[.]SharePicker$" },
    float = true, center = true, pin = true, border_size = 0, rounding = 16,
    decorate = false, dim_around = true,
})
hl.window_rule({
    name = "desktop-agent-consent", match = { class = "^dev[.]enzim[.]AgentConsent$" },
    float = true, center = true, pin = true, border_size = 0, rounding = 16,
    decorate = false, stay_focused = true, dim_around = true,
})
hl.window_rule({
    name = "desktop-remove-app", match = { class = "^dev[.]enzim[.]RemoveApp$" },
    float = true, center = true, pin = true, border_size = 0, rounding = 16,
    decorate = false, stay_focused = true, dim_around = true,
})

-- A prompt behind another one (panel-policy.lua). The last matching rule wins, so this follows
-- the rules of the prompts.
hl.window_rule({
    name = "desktop-prompt-waiting", match = { tag = "enzui-prompt-waiting" },
    stay_focused = false, no_focus = true, dim_around = false,
})

-- The recorder's controls: pinned above everything, and captures show what lies beneath them.
hl.window_rule({
    name = "desktop-recorder-controls", match = { class = "^dev[.]enzim[.]Studio[.]Control$" },
    float = true, pin = true, outside_captures = true, border_size = 0, rounding = 16,
    move = "((monitor_w-window_w)/2) (monitor_h-window_h-24)",
    decorate = false, no_anim = true, no_initial_focus = true,
})

-- Every app, but no panels and dialogs of the desktop itself.
hl.window_rule({
    name = "desktop-remember-size", match = { class = "negative:^dev[.]enzim[.].*$" },
    persistent_size = true,
})
hl.window_rule({
    name = "desktop-remember-size-own", match = { class = "^dev[.]enzim[.](Browser|Calculator|Calendar|Clock|Files|Mail|Maps"
        .. "|Messages|Music|Passwords|Photos|Reader|Record|Remote|Settings|Store|TaskManager|Terminal|Text|Video|Weather)$" },
    persistent_size = true,
})

-- Without this, every see-through window that asks for nothing would be blurred.
hl.window_rule({
    name = "desktop-only-browser-blur", match = { class = "negative:^dev[.]enzim[.]Browser([.]WebApp[.].*)?$" },
    no_blur = true,
})

local search_press = hl.dsp.event("enzui-command:pointer-press")
hl.bind("mouse:272", function()
    if enzui_search_presented then hl.dispatch(search_press) end
end, { non_consuming = true, ignore_mods = true })
local open_terminal = hl.dsp.exec_cmd('exec "${ENZUI_TERMINAL:-foot}"')
hl.bind(mod .. " + Return", open_terminal)
hl.bind(mod .. " + T", open_terminal)
hl.bind(mod .. " + ALT + S", hl.dsp.exec_cmd('pkill -u "$(id -u)" -x orca || exec orca --replace'), { locked = true })
for i = 1, 9 do
    hl.bind(mod .. " + code:" .. (i + 9), hl.dsp.focus({ workspace = i }))
end
dofile(directory .. "/panel-policy.lua")
dofile(directory .. "/shell-keys.lua")
