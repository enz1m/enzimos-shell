-- Shell bindings emit enzui-command events; level keys repeat and remain available while
-- locked.
local function command(name)
    return function() hl.dispatch(hl.dsp.event("enzui-command:" .. name)) end
end
local level = { locked = true, repeating = true }
hl.bind("XF86AudioRaiseVolume", command("volume-up"), level)
hl.bind("XF86AudioLowerVolume", command("volume-down"), level)
hl.bind("XF86AudioMute", command("volume-mute"), { locked = true })
hl.bind("XF86AudioMicMute", command("microphone-mute"), { locked = true })
hl.bind("XF86MonBrightnessUp", command("brightness-up"), level)
hl.bind("XF86MonBrightnessDown", command("brightness-down"), level)
hl.bind("XF86KbdLightOnOff", command("keyboard-light-toggle"), { locked = true })
hl.bind("XF86KbdBrightnessUp", command("keyboard-light-up"), level)
hl.bind("XF86KbdBrightnessDown", command("keyboard-light-down"), level)
hl.bind("XF86AudioPlay", command("media-play-pause"), { locked = true })
hl.bind("XF86AudioPause", command("media-play-pause"), { locked = true })
hl.bind("XF86AudioNext", command("media-next"), { locked = true })
hl.bind("XF86AudioPrev", command("media-previous"), { locked = true })
hl.bind("XF86AudioStop", command("media-stop"), { locked = true })
-- Focus commits in the key callback before ordinary keys can reach the old surface.
dofile(debug.getinfo(1,"S").source:sub(2):match("^(.*)/") .. "/window-switcher.lua")
local function switch(key, direction, same_app)
    local function modifier()
        local chord = enzui_shortcut_chord(key)
        for _, mod in ipairs({"ALT", "SUPER", "CTRL", "SHIFT"}) do
            if chord:upper():match("%f[%a]" .. mod .. "%f[%A] *%+") then return mod end
        end
    end
    hl.bind(key, function()
        enzui_switcher_step(direction, same_app)
        if enzui_switcher.active then enzui_switcher.hold = modifier() end
    end, { repeating = true })
    hl.bind(key, function()
        if enzui_switcher.hold then return enzui_switcher_settle() end
        if not modifier() then enzui_switcher_commit() end
    end, { release = true, non_consuming = true })
end
switch("ALT + Tab", 1, false)
switch("ALT + SHIFT + Tab", -1, false)
switch("SUPER + code:49", 1, true)
hl.bind("ALT + Escape", function()
    if enzui_switcher.active then return enzui_switcher_cancel() end
    return {ok=true, pass_event=true}
end)
hl.bind("ALT + mouse:272", function()
    return {ok=true, pass_event=not enzui_switcher_press()}
end)
for key, direction in pairs({ Left = -1, Right = 1 }) do
    hl.bind("ALT + " .. key, function()
        if enzui_switcher.active then return enzui_switcher_step(direction, false) end
        return {ok=true, pass_event=true}
    end, { repeating = true })
end
for mod, keys in pairs(enzui_modifier_keys) do
    for _, key in ipairs(keys) do
        hl.bind(key, function()
            if enzui_switcher.hold == mod then enzui_switcher_commit() end
        end, { release = true, ignore_mods = true, transparent = true, non_consuming = true, locked = true, dont_inhibit = true })
    end
end
hl.bind("SUPER + SPACE", command("search"))
hl.bind("unbound:launcher", command("launcher"))
hl.bind("SUPER + SHIFT + SPACE", command("assistant"))
hl.bind("SUPER + code:61", command("shortcuts"))
hl.bind("SUPER + C", command("controls"))
hl.bind("SUPER + SHIFT + V", command("desktop-layout"))
hl.bind("SUPER + N", command("notifications"))
hl.bind("SUPER + B", command("dock"))
hl.bind("SUPER + ALT + D", command("focus-dock"))
hl.bind("unbound:overview", command("overview"))
hl.bind("SUPER + ALT + K", command("keyboard"))
hl.bind("SUPER + code:60", command("emoji-picker"))
hl.bind("SUPER + V", command("clipboard"))
hl.bind("SUPER + SHIFT + code:25", command("writing-tools"))
hl.bind("SUPER + H", hl.dsp.exec_cmd("enzimos-dictation press"))
hl.bind("SUPER + H", hl.dsp.exec_cmd("enzimos-dictation release"), { release = true })
hl.bind("SUPER + W", command("window-spread"))
-- Run no binding on press so applications still receive Super.
local TAP_MS = 600
enzui_super_tap = enzui_super_tap or { pointer = 0 }
local tap = enzui_super_tap
-- Reloads drop subscriptions, and key event timestamps vary by backend.
if hl.on then
    hl.on("input.keyboard.key", function(code, _, state)
        if state == 1 then
            tap.serial = (tap.serial or 0) + 1
            tap.pressed, tap.pointer_at_press, tap.held = code, tap.pointer, false
            local serial = tap.serial
            hl.timer(function()
                if tap.serial == serial then tap.held = true end
            end, { timeout = TAP_MS, type = "oneshot" })
        else
            tap.released = code
        end
    end)
end
for _, input in ipairs({ "mouse:272", "mouse:273", "mouse:274", "mouse_up", "mouse_down", "mouse_left", "mouse_right" }) do
    hl.bind(input, function() tap.pointer = tap.pointer + 1 end, { non_consuming = true, ignore_mods = true })
end
local function super_released()
    if enzui_fullscreen_focused() then return { ok = true, pass_event = true } end
    -- The key event precedes its binds: the released key is the one pressed last.
    if tap.released == nil or tap.released ~= tap.pressed or tap.pointer ~= tap.pointer_at_press then return end
    if tap.held then return end
    local desktop = hl.get_active_workspace and hl.get_active_workspace()
    local spread = not enzui_desktop_tiling_at(desktop and desktop.id)
    hl.dispatch(hl.dsp.event("enzui-command:" .. (spread and "activities" or "activities-search")))
end
hl.bind("SUPER + Super_L", super_released, { release = true })
hl.bind("SUPER + Super_R", super_released, { release = true })
-- Locking goes through the shell, which supervises the lock client.
hl.bind("SUPER + L", command("lock"))
hl.bind("CTRL + ALT + Delete", command("power-menu"))
hl.bind("CTRL + ALT + SHIFT + R", command("record"))
-- The app offers this shortcut only while it records.
hl.bind("SUPER + SHIFT + R", hl.dsp.global("dev.enzim.Studio:stop"))
hl.bind("Print", command("capture"))
hl.bind("SHIFT + Print", command("screenshot-screen"))
hl.bind("ALT + Print", command("screenshot-window"))
hl.bind("SUPER + ALT + code:21", command("zoom-in"), level)
hl.bind("SUPER + ALT + code:20", command("zoom-out"), level)
hl.bind("SUPER + ALT + code:17", command("zoom-reset"), { locked = true })
