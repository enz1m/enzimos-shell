-- Drag-to-maximize preview for titlebar and compositor-driven moves.
-- Hyprland has no window-moved event; sample positions only while the pointer button is held.

local shell_classes = {
    ["dev.enzim.Desktop"] = true, ["dev.enzim.Launcher"] = true, ["dev.enzim.QuickSearch"] = true,
    ["dev.enzim.ControlCenter"] = true, ["dev.enzim.WorkspaceOverview"] = true,
    ["dev.enzim.Sidebar"] = true, ["dev.enzim.SidebarPane"] = true, ["dev.enzim.SidebarBacking"] = true,
    ["dev.enzim.PluginPanel"] = true, ["dev.enzim.NotificationCenter"] = true,
    ["dev.enzim.AssistantPanel"] = true, ["dev.enzim.AssistantTrigger"] = true,
    ["dev.enzim.NotificationToasts"] = true, ["dev.enzim.RemotePlaceholder"] = true,
}

-- Arm within this depth below the reserved top band and of the side edges.
local TRIGGER_DEPTH = 12

-- A press without pointer travel must not become a drag-to-maximize gesture.
local RESTORE_THRESHOLD = 6

enzui_drag_maximize = enzui_drag_maximize or {
    pipe = nil, command = nil, armed = false, window = nil,
    timer = nil, target = nil,
}

local function eligible(window)
    return window and window.mapped and not window.hidden and window.floating
        and not window.pinned and window.fullscreen == 0
        and not shell_classes[window.class or ""]
end

-- Exclude shell-owned, pinned and hidden windows from restore gestures.
local function restorable(window)
    return window and window.mapped and not window.hidden and window.floating
        and not window.pinned and window.fullscreen == 1
        and not shell_classes[window.class or ""]
end

local function geometry_key(monitor)
    local reserved = monitor.reserved or {}
    return string.format("%s:%d:%d:%d:%d:%d:%d:%d:%d",
        tostring(monitor.name), monitor.x, monitor.y, monitor.width, monitor.height,
        reserved.top or 0, reserved.bottom or 0, reserved.left or 0, reserved.right or 0)
end

-- Readback is stale until maximize settles.
local function estimated_rect(monitor)
    local reserved = monitor.reserved
    if type(reserved) ~= "table" then return nil end
    local border = 0
    local ok, value = pcall(hl.get_config, "general:border_size")
    if ok and type(value) == "number" and value >= 0 and value <= 64 then border = value end
    local x = monitor.x + reserved.left + border
    local y = monitor.y + reserved.top + border
    local width = enzui_output_w(monitor) - reserved.left - reserved.right - border * 2
    local height = enzui_output_h(monitor) - reserved.top - reserved.bottom - border * 2
    if width < 1 or height < 1 then return nil end
    return { x = math.floor(x), y = math.floor(y), width = math.floor(width), height = math.floor(height) }
end

-- A touch drag leaves the mouse pointer where it was.
local function cursor()
    return enzui_drag_maximize.touch or hl.get_cursor_pos()
end

local function window_rect(window)
    if not (window and window.at and window.size) then return nil end
    return enzui_window_frame(window)
end

local function at_press(window, point)
    local rect = window_rect(window)
    return rect and point and point.x >= rect.x and point.y >= rect.y
        and point.x < rect.x + rect.width and point.y < rect.y + rect.height
end

local function pressed_candidates(point)
    local found = {}
    for _,window in ipairs(hl.get_windows()) do
        if (eligible(window) or restorable(window)) and at_press(window, point) then
            found[#found+1] = {window=window, at={x=window.at.x,y=window.at.y},
                size=window.fullscreen==0 and {x=window.size.x,y=window.size.y} or nil}
        end
    end
    return found
end

local function target_rect(window)
    local monitor = window.monitor
    if not monitor then return nil end
    local cached = enzui_drag_maximize.target
    if cached and cached.key == geometry_key(monitor) then return cached end
    return estimated_rect(monitor)
end

local function learn(window)
    if not (window and window.mapped and window.monitor) then return end
    local frame = window_rect(window)
    if not frame or frame.width < 1 or frame.height < 1 then return end
    if window.fullscreen ~= 1 then return end
    local rect = {
        key = geometry_key(window.monitor),
        x = math.floor(frame.x), y = math.floor(frame.y),
        width = math.floor(frame.width), height = math.floor(frame.height),
    }
    enzui_drag_maximize.target = rect
end

local function send(line)
    local state = enzui_drag_maximize
    for _ = 1, 2 do
        if not state.pipe then
            if not state.command then return false end
            -- Detach the preview so closing its pipe cannot block the compositor waiting for
            -- its own client.
            local ok, pipe = pcall(io.popen, "{ " .. state.command .. "\n} 0<&0 &", "w")
            if not ok or not pipe then return false end
            state.pipe = pipe
        end
        local ok = pcall(function()
            local written, write_error = state.pipe:write(line .. "\n")
            if not written then error(write_error or "Preview write failed") end
            local flushed, flush_error = state.pipe:flush()
            if not flushed then error(flush_error or "Preview flush failed") end
        end)
        if ok then return true end
        pcall(function() state.pipe:close() end)
        state.pipe = nil
    end
    return false
end

local function hide_preview()
    local state = enzui_drag_maximize
    if state.preview then send("hide") end
    state.preview = false
    state.armed = false
    state.zone = nil
    state.rect = nil
end

local function same_rect(a, b)
    return a and b and a.x == b.x and a.y == b.y and a.width == b.width and a.height == b.height
end

enzui_drag_maximize_accent = enzui_drag_maximize_accent or "4a90d9"
enzui_drag_maximize_radius = enzui_drag_maximize_radius or 12

local function window_travel(window, start)
    local at = window and window.at
    return at and start and math.max(math.abs(at.x - start.x), math.abs(at.y - start.y)) or 0
end

-- Pulling a window's edge also moves it, but only a drag keeps its size.
local function resized(candidate)
    local before, size = candidate.size, candidate.window.size
    return before and size and (before.x ~= size.x or before.y ~= size.y)
end

local function moved_target(state)
    local chosen
    for _,candidate in ipairs(state.candidates or {}) do
        local window = candidate.window
        if window and window.mapped and (eligible(window) or restorable(window))
            and window_travel(window, candidate.at) > RESTORE_THRESHOLD and not resized(candidate) then
            if chosen then return nil end
            chosen = candidate
        end
    end
    return chosen
end

local function pointer_travel(press)
    local pointer = cursor()
    if not press or not pointer then return nil end
    return math.max(math.abs(pointer.x - press.x), math.abs(pointer.y - press.y))
end

local function drag_zone(window)
    local monitor = window.monitor
    local pointer = cursor()
    if not (monitor and monitor.reserved and pointer) then return nil end
    local reserved = monitor.reserved
    local top_floor = monitor.y + (reserved.top or 0)
    if pointer.y >= monitor.y and pointer.y < top_floor + TRIGGER_DEPTH then
        return "maximize"
    end
    if not enzui_drag_maximize.touch and enzui_sidebar_takes_drop
        and enzui_sidebar_takes_drop(monitor.name) then return nil end
    local left_edge = monitor.x + (reserved.left or 0)
    if pointer.x >= monitor.x and pointer.x < left_edge + TRIGGER_DEPTH then
        return "left"
    end
    local out_w = enzui_output_w(monitor)
    local right_edge = monitor.x + out_w - (reserved.right or 0)
    if pointer.x <= monitor.x + out_w and pointer.x > right_edge - TRIGGER_DEPTH then
        return "right"
    end
    return nil
end

local function snap_rect(window, side)
    local monitor = window.monitor
    if not (monitor and monitor.reserved) then return nil end
    local wx, wy, ww, wh = enzui_app_work_area(monitor, monitor.reserved)
    if ww < 2 or wh < 1 then return nil end
    local gap_in = hl.get_config and hl.get_config("general.gaps_in") or 6
    if type(gap_in) == "table" then gap_in = gap_in.left or 6 end
    gap_in = math.max(0, tonumber(gap_in) or 6)
    local half_w = math.floor((ww - gap_in) / 2)
    if half_w < 1 then return nil end
    local x = side == "left" and wx or (wx + ww - half_w)
    return { x = math.floor(x), y = math.floor(wy), width = half_w, height = math.floor(wh) }
end

local function zone_rect(window, zone)
    if zone == "maximize" then return target_rect(window) end
    if zone == "left" or zone == "right" then return snap_rect(window, zone) end
    return nil
end

local function has_neighbor(monitor, edge, at, size)
    if not (hl.get_monitors and monitor) then return false end
    local out_w, out_h = enzui_output_w(monitor), enzui_output_h(monitor)
    local top_h = math.min(size.y, 48)
    for _, other in ipairs(hl.get_monitors() or {}) do
        if other.name ~= monitor.name then
            local ow, oh = enzui_output_w(other), enzui_output_h(other)
            if edge == "left" and math.abs((other.x + ow) - monitor.x) <= 2
                and at.y >= other.y and at.y + top_h <= other.y + oh
                and at.x >= other.x then
                return true
            end
            if edge == "right" and math.abs(other.x - (monitor.x + out_w)) <= 2
                and at.y >= other.y and at.y + top_h <= other.y + oh
                and at.x + size.x <= other.x + ow then
                return true
            end
            if edge == "top" and math.abs((other.y + oh) - monitor.y) <= 2
                and at.x >= other.x and at.x + size.x <= other.x + ow
                and at.y >= other.y then
                return true
            end
            if edge == "bottom" and math.abs(other.y - (monitor.y + out_h)) <= 2
                and at.x >= other.x and at.x + size.x <= other.x + ow
                and at.y + size.y <= other.y + oh then
                return true
            end
        end
    end
    return false
end

local function clamp_floating(window)
    local monitor = window and window.monitor
    local frame = window_rect(window)
    if not (monitor and monitor.reserved and frame) then return end
    local at, size = { x = frame.x, y = frame.y }, { x = frame.width, y = frame.height }
    if not (hl.dsp and hl.dsp.window and hl.dsp.window.move) then return end
    local wx, wy, ww, wh = enzui_app_work_area(monitor, monitor.reserved)
    local x, y = at.x, at.y
    if x < wx and not has_neighbor(monitor, "left", at, size) then x = wx end
    if not has_neighbor(monitor, "right", at, size) then
        local max_x = size.x <= ww and (wx + ww - size.x) or wx
        if x > max_x then x = max_x end
    end
    if y < wy and not has_neighbor(monitor, "top", at, size) then y = wy end
    if not has_neighbor(monitor, "bottom", at, size) then
        local max_y = size.y <= wh and (wy + wh - size.y) or wy
        if y > max_y then y = max_y end
    end
    x, y = math.floor(x), math.floor(y)
    if x ~= math.floor(at.x) or y ~= math.floor(at.y) then
        hl.dispatch(hl.dsp.window.move({ window = window, x = x, y = y + (window.title_bar or 0) }))
    end
end

local function sample()
    local state = enzui_drag_maximize
    local target = moved_target(state)
    local window = target and target.window
    if state.window ~= window then hide_preview() end
    state.window = window
    state.start_at = target and target.at
    if not window then
        state.rect = nil
        hide_preview()
        return
    end
    local moved = pointer_travel(state.press_pointer)
    local zone = moved and moved > RESTORE_THRESHOLD and drag_zone(window) or nil
    local rect = zone and zone_rect(window, zone) or nil
    if not rect then zone = nil end
    if zone ~= state.zone or not same_rect(rect, state.rect) then hide_preview() end
    state.rect = rect
    state.zone = zone
    state.armed = zone ~= nil
    if not zone and state.preview then hide_preview() end
    local from = window_rect(window)
    if zone and not state.preview and from and rect and window.fullscreen == 0 then
        state.preview = send(string.format("show %d %d %d %d %d %d %d %d %s %d",
            math.floor(from.x), math.floor(from.y),
            math.floor(from.width), math.floor(from.height),
            rect.x, rect.y, rect.width, rect.height,
            enzui_drag_maximize_accent, enzui_drag_maximize_radius))
    end
end

local function stop_timer()
    local state = enzui_drag_maximize
    if state.timer then
        state.timer:set_enabled(false)
        state.timer = nil
    end
end

local function press()
    local state = enzui_drag_maximize
    -- A fresh grab invalidates delayed maximize work from the previous release.
    state.generation = (state.generation or 0) + 1
    local pointer = cursor()
    stop_timer()
    hide_preview()
    state.window = nil
    state.press_pointer = nil
    state.start_at = nil
    state.candidates = pressed_candidates(pointer)
    if #state.candidates == 0 then return end
    state.rect = nil
    state.press_pointer = pointer
    if state.touch then return end
    state.timer = hl.timer(function()
        if not enzui_drag_maximize.press_pointer then return end
        sample()
    end, { timeout = 16, type = "repeat" })
end

local function release()
    local state = enzui_drag_maximize
    stop_timer()
    local target = moved_target(state)
    local window = target and target.window
    local start_at = target and target.at
    local moved = pointer_travel(state.press_pointer)
    local zone = window and moved and moved > RESTORE_THRESHOLD and drag_zone(window) or nil
    local rect = zone and zone_rect(window, zone) or nil
    if not rect then zone = nil end
    state.window = nil
    state.press_pointer = nil
    state.start_at = nil
    state.candidates = nil
    hide_preview()
    if not (window and window.mapped and eligible(window)) then return end
    local ticket = state.generation
    -- Defer snap/clamp until compositor drag-end completes, preserving the saved floating
    -- geometry.
    hl.timer(function()
        local live = enzui_drag_maximize
        if live.generation ~= ticket then return end
        if not (window and window.mapped) then return end
        if not eligible(window) then return end
        if zone == "maximize" then
            hl.dispatch(hl.dsp.window.fullscreen({ window = window, mode = "maximized", action = "set" }))
            hl.timer(function() learn(window) end, { timeout = 150, type = "oneshot" })
        elseif (zone == "left" or zone == "right") and hl.dsp and hl.dsp.window
            and hl.dsp.window.resize and hl.dsp.window.move then
            enzui_snap_saved = enzui_snap_saved or {}
            if not enzui_snap_saved[window.address] and window.size then
                enzui_snap_saved[window.address] = {
                    at = { x = (start_at and start_at.x) or window.at.x, y = (start_at and start_at.y) or window.at.y },
                    size = { x = window.size.x, y = window.size.y },
                }
            end
            enzui_place_window(window, rect)
        else
            clamp_floating(window)
        end
    end, { timeout = 50, type = "oneshot" })
end

function enzui_drag_maximize_install(command)
    assert(type(command) == "string" and #command > 0 and #command <= 8192, "Invalid preview command")
    local state = enzui_drag_maximize
    if state.pipe and state.command ~= command then
        state.retired_pipes = state.retired_pipes or {}
        assert(#state.retired_pipes < 4, "Too many preview output changes")
        pcall(function() state.pipe:write("hide\n");state.pipe:flush() end)
        state.retired_pipes[#state.retired_pipes + 1] = state.pipe
        state.pipe = nil
    end
    state.command = command
    -- Hyprland's zero threshold starts restore on press rather than motion.
    if hl.get_config("binds:drag_threshold") == 0 then
        hl.config({ binds = { drag_threshold = RESTORE_THRESHOLD } })
    end
    stop_timer()
    state.window = nil
    state.armed = false
    state.preview = false
    state.press_pointer = nil
    state.start_at = nil
    state.candidates = nil
    if state.binding then state.binding:remove() end
    if state.touch_binding then state.touch_binding:remove() end
    if state.close_binding then state.close_binding:remove() end
    state.binding = hl.on("enzui.pointer_button", function(button, value)
        if button ~= 272 then return end
        enzui_drag_maximize.touch = nil
        if value == 1 then press() else release() end
    end)
    state.touch_binding = hl.on("enzui.window_touch", function(phase, x, y)
        local live = enzui_drag_maximize
        if phase == "down" then
            live.touch = { x = x, y = y }
            press()
        elseif live.touch and phase == "motion" then
            live.touch = { x = x, y = y }
            if live.press_pointer then sample() end
        elseif live.touch then
            if phase == "up" then release() else hide_preview() end
            live.press_pointer = nil
            live.candidates = nil
            live.touch = nil
        end
    end)
    state.close_binding = hl.on("window.close", function(window)
        local address = window and window.address
        if not address then return end
        if state.window and state.window.address == address then
            state.generation = (state.generation or 0) + 1
            stop_timer()
            hide_preview()
            state.window = nil
            state.press_pointer = nil
            state.start_at = nil
            state.candidates = nil
        end
    end)
    assert(state.binding and state.touch_binding and state.close_binding, "Drag-maximize pointer bindings were rejected")
    return true
end

function enzui_drag_maximize_theme(accent, radius)
    assert(type(accent) == "string" and accent:match("^%x%x%x%x%x%x$"), "Invalid preview accent")
    assert(type(radius) == "number" and radius >= 0 and radius <= 512, "Invalid preview radius")
    enzui_drag_maximize_accent = accent
    enzui_drag_maximize_radius = math.floor(radius)
    if enzui_apply_window_borders then
        enzui_apply_window_borders()
    elseif hl.window_rule then
        pcall(hl.window_rule, { name = "enzui-tiled-focus", match = { float = false },
            border_color = "rgba(" .. accent .. "cc) rgba(55585d33)" })
    end
    return true
end
