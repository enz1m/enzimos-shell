-- Private greeter compositor; exit returns session launch or recovery to greetd.
hl.monitor({ output = "", mode = "preferred", position = "auto", scale = 1 })
hl.env("XCURSOR_SIZE", "24")
hl.env("HYPRCURSOR_SIZE", "24")
local tone = "000000"
do
    local handoff <close> = io.open("/run/enzimos-drm-handoff/active", "r")
    if handoff then
        tone = "202224"
        hl.env("AQ_DRM_RETAIN_SCANOUT", "1")
        hl.env("AQ_DRM_START_COLOR", tone)
        hl.env("ENZUI_KEEP_INITIAL_SCANOUT", "1")
        -- If this compositor dies, the escrow replaces its frame with the tone.
        hl.env("AQ_DRM_SCANOUT_ESCROW", "/run/enzimos-drm-handoff/escrow")
    end
end
hl.config({
    animations = { enabled = false },
    misc = {
        -- A crashed greeter can be restarted over its still-locked outputs.
        allow_session_lock_restore = true,
        disable_hyprland_logo = true, disable_splash_rendering = true, force_default_wallpaper = 0,
        -- The desktop supervises its compositor itself and ships no Hyprland dialogs.
        disable_watchdog_warning = true, disable_hyprland_guiutils_check = true, disable_xdg_env_checks = true,
        background_color = tonumber("ff" .. tone, 16),
        disable_autoreload = true,
    },
    ecosystem = { no_update_news = true, no_donation_nag = true },
    -- Errors go to the compositor log instead of a bar across the greeter.
    debug = { suppress_errors = true },
    -- Disable Xwayland to avoid aborting an unused X server at sign-in.
    xwayland = { enabled = false },
})
-- Read the system keyboard configuration before accepting passwords.
do
    local file=io.open("/etc/X11/xorg.conf.d/00-keyboard.conf","r")
    if file then
        local text=file:read(65536) or ""
        file:close()
        local function option(name) return text:match('Option%s+"'..name..'"%s+"([^"]*)"') end
        local input={}
        local layout,variant,options=option("XkbLayout"),option("XkbVariant"),option("XkbOptions")
        local model=option("XkbModel")
        if model and model:match("^[a-zA-Z0-9_+-]+$") then input.kb_model=model end
        if layout and layout:match("^[a-z0-9_,]+$") then input.kb_layout=layout end
        if variant and variant:match("^[a-zA-Z0-9_,-]*$") and variant~="" then input.kb_variant=variant end
        if options and options:match("^[a-z0-9:_,-]*$") and options~="" then input.kb_options=options end
        -- Several sign-in layouts always get the desktop's default switch shortcut.
        if input.kb_layout and input.kb_layout:find(",") and not (input.kb_options or ""):find("grp:") then
            input.kb_options=(input.kb_options and input.kb_options.."," or "").."grp:ctrl_space_toggle"
        end
        if next(input) then hl.config({ input=input }) end
    end
end
hl.bind("SUPER + ALT + S", hl.dsp.exec_cmd('pkill -u "$(id -u)" -x orca || exec orca --replace'), { locked = true })
local function kiosk_scale(width, height)
    for _, scale in ipairs({ 2, 1.6, 1.5, 1.25 }) do
        local w, h = width / scale, height / scale
        if w >= 1280 and h >= 800 and w == math.floor(w) and h == math.floor(h) then
            return scale
        end
    end
    return 1
end
hl.on("hyprland.start", function()
    for _, monitor in ipairs(hl.get_monitors()) do
        hl.monitor({ output = monitor.name, scale = kiosk_scale(monitor.width, monitor.height) })
    end
    hl.exec_cmd("enzimos-greeter; \"$(command -v enzimos-hyprctl || command -v hyprctl)\" dispatch 'hl.dsp.exit()'")
end)
