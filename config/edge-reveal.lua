if not enzui_edge_reveal then
    local assistant, dock
    local inside = {}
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
        if touch then
            if hit then emit(name, "tap") end
        elseif inside[name] ~= hit then
            inside[name] = hit
            emit(name, hit and "enter" or "leave")
        end
    end
    local function sample(x, y, touch)
        if assistant then
            local ax, ay, w, h = monitor_at(assistant.output, x, y)
            local hit = false
            if ax ~= nil then
                local dx = assistant.right and w - 1 - ax or ax
                local dy = assistant.bottom and h - 1 - ay or ay
                if touch then
                    hit = dx < 4 and dy < 4
                else
                    hit = math.min(dx, dy) < 6 and math.max(dx, dy) < 14
                end
            end
            update("assistant", hit, touch)
        end
        if dock then
            local dx, dy = monitor_at(dock.output, x, y)
            local r = dock.rect
            local hit = dx ~= nil and dx >= r[1] and dy >= r[2] and dx < r[1] + r[3] and dy < r[2] + r[4]
            update("dock", hit, touch)
        end
    end
    function enzui_edge_assistant(output, right, bottom)
        inside.assistant = nil
        assistant = output and {output=output, right=right, bottom=bottom}
        local p = hl.get_cursor_pos()
        sample(p.x, p.y, false)
    end
    function enzui_edge_dock(output, rect)
        dock = rect and {output=output, rect=rect}
        if not dock then update("dock", false, false) end
        local p = hl.get_cursor_pos()
        sample(p.x, p.y, false)
    end
    enzui_edge_reveal = hl.on("enzui.edge_position", function(x, y, touch)
        sample(x, y, touch)
    end)
end
