-- State lives in one global table so a newer Shell can redefine these
-- functions in a running compositor; the event hook is registered once and
-- calls whichever `enzui_edge_sample` is current.
if enzui_edge_reveal and not enzui_edge then
    -- An earlier definition's hook keeps its own state; empty it so only
    -- the hook below reports contacts.
    enzui_edge_assistant(nil)
    enzui_edge_dock(nil)
end
enzui_edge = enzui_edge or {inside = {}}
local function emit(name, state)
    hl.dispatch(hl.dsp.event("enzui-edge:" .. name .. ":" .. state))
end
local function monitor_at(name, x, y)
    if not name then return end
    local m = hl.get_monitor(name)
    if not m or not m.enabled or m.is_mirror then return end
    local w, h = enzui_output_w(m), enzui_output_h(m)
    x, y = x - m.x, y - m.y
    if x >= 0 and y >= 0 and x < w and y < h then
        return x, y, w, h
    end
end
local function update(name, hit, touch)
    local inside = enzui_edge.inside
    if touch then
        if hit then emit(name, "tap") end
    elseif inside[name] ~= hit then
        inside[name] = hit
        emit(name, hit and "enter" or "leave")
    end
end
local function app_window(output, matches)
    local workspace = hl.get_active_workspace(output)
    if not workspace then return false end
    local windows, shell = hl.get_windows(), {}
    for _, window in ipairs(windows) do
        if window.class == "dev.enzim.Desktop" and window.pid then shell[window.pid] = true end
    end
    for _, window in ipairs(windows) do
        if window.mapped and not window.hidden and not shell[window.pid]
            and (window.pinned or window.workspace == workspace) and matches(window) then
            return true
        end
    end
    return false
end
-- A maximized or fullscreen app on the corner's desktop owns that corner: its
-- close button can sit under the zone, so the zone stays inert. On the bar's
-- edge only fullscreen reaches the corner; the bar sits between a maximized
-- window and the screen edge.
local function corner_owned(assistant)
    return app_window(assistant.output, function(window)
        local mode = window.fullscreen or 0
        return not window.pinned and (mode == 2 or mode == 1 and not assistant.on_bar)
    end)
end
local function within(r, x, y)
    return r ~= nil and x >= r[1] and y >= r[2] and x < r[1] + r[3] and y < r[2] + r[4]
end
-- Around the button, a window under the contact keeps its own scroll bars and
-- controls; only the corner itself reveals the button over a window.
local function free_at(assistant, x, y)
    return not app_window(assistant.output, function(window)
        return within({window.at.x, window.at.y, window.size.x, window.size.y}, x, y)
    end)
end
function enzui_edge_sample(x, y, touch)
    local assistant, dock = enzui_edge.assistant, enzui_edge.dock
    if assistant then
        local ax, ay, w, h = monitor_at(assistant.output, x, y)
        local hit = false
        if ax ~= nil then
            -- A quarter disc around the corner, in logical pixels.
            local dx = assistant.right and w - 1 - ax or ax
            local dy = assistant.bottom and h - 1 - ay or ay
            local reach = touch and assistant.touch_reach or assistant.reach
            hit = dx * dx + dy * dy < reach * reach
                or within(touch and assistant.rest or assistant.near, ax, ay) and free_at(assistant, x, y)
            hit = hit and not corner_owned(assistant)
        end
        update("assistant", hit, touch)
    end
    if dock then
        local dx, dy = monitor_at(dock.output, x, y)
        local hit = dx ~= nil and within(dock.rect, dx, dy)
        update("dock", hit, touch)
    end
end
function enzui_edge_assistant(output, right, bottom, reach, touch_reach, on_bar, near, rest)
    local scene = hl.plugin and hl.plugin.enzui_sidebar_scene
    if scene and scene.assistant_edge then scene.assistant_edge(output, right) end
    local was = enzui_edge.assistant
    enzui_edge.assistant = output and {output=output, right=right, bottom=bottom,
        reach=reach or 32, touch_reach=touch_reach or 12, on_bar=on_bar == true, near=near, rest=rest}
    if not enzui_edge.assistant then
        if was and enzui_edge.inside.assistant then update("assistant", false, false) end
        enzui_edge.inside.assistant = nil
        return
    end
    enzui_edge.inside.assistant = nil
    local p = hl.get_cursor_pos()
    enzui_edge_sample(p.x, p.y, false)
end
function enzui_edge_dock(output, rect)
    enzui_edge.dock = rect and {output=output, rect=rect}
    if not enzui_edge.dock then update("dock", false, false) end
    local p = hl.get_cursor_pos()
    enzui_edge_sample(p.x, p.y, false)
end
if not enzui_edge.hook then
    enzui_edge.hook = hl.on("enzui.edge_position", function(x, y, touch)
        enzui_edge_sample(x, y, touch)
    end)
end
