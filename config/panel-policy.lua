hl.window_rule({
    name = "desktop-panel", match = { class = "^dev[.]enzim[.]Desktop$" },
    no_xdg_drags = true, suppress_event = "maximize fullscreen",
})

local consent_tag = "enzui-assistant-consent-hidden"
hl.window_rule({
    name = "desktop-assistant-consent", match = { tag = consent_tag },
    opacity = "0 override 0 override", no_focus = true,
})

if enzui_panel_policy_installed ~= 28 then
    local function consent_prompt(window)
        return window.class == "dev.enzim.PortalAccess" or window.class == "dev.enzim.SharePicker"
            or window.class == "dev.enzim.AgentConsent"
    end
    local function consent_window(window)
        return window and (window.class == "dev.enzim.AssistantPanel"
            or consent_prompt(window))
    end
    local function place_consent(prompt, panel)
        if prompt.fullscreen and prompt.fullscreen ~= 0 then return false end
        local m = panel.monitor
        local x, y, width, height = enzui_app_work_area(m, m.reserved)
        -- Reserve the whole surface so expanding the panel cannot cover a decision.
        local left = panel.at.x - x
        local right = x + width - (panel.at.x + panel.size.x)
        local space = math.max(left, right)
        if space < prompt.size.x then return false end
        if right > left then x = panel.at.x + panel.size.x end
        x = x + math.floor((space - prompt.size.x) / 2)
        local top = m.y + m.reserved.top
        local bottom = m.y + enzui_output_h(m) - m.reserved.bottom
        local centered = y + math.floor((height - prompt.size.y) / 2)
        y = math.max(top, math.min(centered, bottom - prompt.size.y))
        if prompt.at.x == x and prompt.at.y == y then return true end
        return hl.dispatch(hl.dsp.window.move({ window = prompt, x = x, y = y })).ok
    end
    local function refresh_consent(closing)
        local windows, prompts = hl.get_windows(), {}
        for _, window in ipairs(windows) do
            if window ~= closing and window.mapped and not window.hidden and window.monitor
                and consent_prompt(window) then
                table.insert(prompts, window)
            end
        end
        for _, window in ipairs(windows) do
            if window ~= closing and window.class == "dev.enzim.AssistantPanel" and window.mapped then
                local hide = false
                for _, prompt in ipairs(prompts) do
                    if window.monitor and prompt.monitor.name == window.monitor.name then
                        if prompt.class ~= "dev.enzim.AgentConsent" or not place_consent(prompt, window) then
                            hide = true
                            break
                        end
                    end
                end
                local hidden = false
                for _, tag in ipairs(window.tags or {}) do
                    hidden = hidden or tag == consent_tag
                end
                if hide ~= hidden then
                    hl.dispatch(hl.dsp.window.tag({ window = window, tag = (hide and "+" or "-") .. consent_tag }))
                end
            end
        end
    end
    -- The sidebar is composited above ordinary pinned windows.
    for _, event in ipairs({ "window.open", "window.move_to_workspace" }) do
        hl.on(event, function(window)
            if consent_window(window) then refresh_consent() end
        end)
    end
    hl.on("monitor.layout_changed", function() refresh_consent() end)
    hl.on("window.close", function(window)
        if consent_window(window) then refresh_consent(window) end
        if enzui_snap_saved and window and window.address then
            enzui_snap_saved[window.address] = nil
        end
    end)
    refresh_consent()

    local function panel(window)
        return window and window.mapped and not window.hidden
            and (window.class == "dev.enzim.Dock" or window.class == "dev.enzim.Desktop" or window.class == "dev.enzim.Shortcuts" or window.class == "dev.enzim.QuickSearch" or window.class == "dev.enzim.WorkspaceOverview" or window.class == "dev.enzim.ControlCenter" or window.class == "dev.enzim.PluginPanel"
                or window.class == "dev.enzim.NotificationCenter" or window.class == "dev.enzim.NotificationToasts"
                or window.class == "dev.enzim.AssistantPanel" or window.class == "dev.enzim.AssistantTrigger"
                or (window.class == "dev.enzim.Sidebar" and enzui_sidebar and (enzui_sidebar.reveal or #enzui_sidebar.entries>0 or enzui_sidebar.error~="")))
    end
    local function panel_at_pointer()
        local point = hl.get_cursor_pos()
        for _, window in ipairs(hl.get_windows()) do
            if window.class=="dev.enzim.Dock" then
                if enzui_dock_pointer_inside and enzui_dock_pointer_inside(window,point) then return true end
            -- Parked panels stay mapped: Quick Search on its special workspace and a cached
            -- Control Center that is not visible. Neither may claim the pointer.
            elseif (panel(window) or (window.class=="dev.enzim.PortalAccess" and window.mapped and not window.hidden))
                and not (enzui_fullscreen_chrome_hidden and enzui_fullscreen_chrome_hidden(window))
                and window.visible~=false
                and not (window.workspace and type(window.workspace.name)=="string" and window.workspace.name:sub(1,8)=="special:") then
                local api=hl.plugin and hl.plugin.enzui_sidebar_scene
                local class = window.class
                local shaped = class == "dev.enzim.AssistantTrigger" or class == "dev.enzim.Sidebar"
                local hit
                if shaped and api and api.input_at then
                    hit = api.input_at(window.address, window.pid, point.x, point.y)
                end
                if hit then return true end
                if hit == nil and class ~= "dev.enzim.AssistantTrigger" then
                    local bar_state = class == "dev.enzim.Desktop" and api and api.bar_regions_state and api.bar_regions_state(window.pid)
                    local at, size = window.at, window.size
                    if not (bar_state and bar_state.suppressed) and point.x >= at.x - 2 and point.y >= at.y - 2
                        and point.x < at.x + size.x + 2 and point.y < at.y + size.y + 2 then
                        return true
                    end
                end
            end
        end
        return false
    end
    local function focused(action)
        return function()
            local window = hl.get_active_window()
            if window and not panel(window) then return hl.dispatch(action) end
        end
    end
    local function mouse(action)
        local awaiting_release = false
        return function()
            if awaiting_release then
                awaiting_release = false
                local result=hl.dispatch(action)
                if enzui_sidebar_release and not enzui_sidebar_pointer_binding then enzui_sidebar_release() end
                return result
            end
            if enzui_switcher_press and enzui_switcher_press() then return {ok=true} end
            if panel_at_pointer() then return {ok=true, pass_event=true} end
            if enzui_sidebar_press and not enzui_sidebar_pointer_binding then enzui_sidebar_press() end
            local result = hl.dispatch(action)
            awaiting_release = result and result.request_release == true
            return result
        end
    end
    local function bind(key, action, options)
        hl.unbind(key)
        hl.bind(key, action, options)
    end
    -- A close request, so apps can ask about unsaved work; never a kill.
    bind("SUPER + Q", focused(hl.dsp.window.close()))
    bind("ALT + F4", focused(hl.dsp.window.close()))
    bind("SUPER + ALT + V", focused(function()
        local window = hl.get_active_window()
        local result = hl.dispatch(hl.dsp.window.float({window=window, action="toggle"}))
        if enzui_reflow_output_windows and window.floating and window.monitor then
            enzui_reflow_output_windows(window.monitor, window)
        end
        return result
    end))
    bind("SUPER + F", focused(hl.dsp.window.fullscreen()))
    bind("SUPER + M", focused(hl.dsp.window.fullscreen({mode="maximized"})))
    enzui_snap_saved = enzui_snap_saved or {}
    bind("SUPER + Up", focused(function()
        local window = hl.get_active_window()
        if not window then return end
        return hl.dispatch(hl.dsp.window.fullscreen({ window = window, mode = "maximized", action = "set" }))
    end))
    bind("SUPER + Down", focused(function()
        local window = hl.get_active_window()
        if not window then return end
        if window.fullscreen == 1 then
            return hl.dispatch(hl.dsp.window.fullscreen({ window = window, mode = "maximized", action = "unset" }))
        elseif window.fullscreen and window.fullscreen > 1 then
            return hl.dispatch(hl.dsp.window.fullscreen({ window = window, action = "unset" }))
        end
        local saved = enzui_snap_saved[window.address]
        if saved and window.floating then
            enzui_snap_saved[window.address] = nil
            hl.dispatch(hl.dsp.window.resize({ window = window, x = saved.size.x, y = saved.size.y }))
            return hl.dispatch(hl.dsp.window.move({ window = window, x = saved.at.x, y = saved.at.y }))
        end
    end))
    local function snap_window(side)
        return focused(function()
            if enzui_switcher and enzui_switcher.active then
                return enzui_switcher_step(side == "left" and -1 or 1, false)
            end
            local window = hl.get_active_window()
            local monitor = window and window.monitor
            if not (window and monitor and monitor.reserved) then return end
            local wx, wy, ww, wh = enzui_app_work_area(monitor, monitor.reserved)
            if ww < 2 or wh < 1 then return end
            local gap_in = hl.get_config and hl.get_config("general.gaps_in") or 6
            if type(gap_in) == "table" then gap_in = gap_in.left or 6 end
            gap_in = math.max(0, tonumber(gap_in) or 6)
            local half_w = math.floor((ww - gap_in) / 2)
            if half_w < 1 then return end
            if window.fullscreen and window.fullscreen ~= 0 then
                local mode = window.fullscreen == 1 and "maximized" or nil
                hl.dispatch(hl.dsp.window.fullscreen({ window = window, mode = mode, action = "unset" }))
            end
            if not window.floating then
                hl.dispatch(hl.dsp.window.float({ window = window, action = "on" }))
            elseif not enzui_snap_saved[window.address] and window.at and window.size then
                enzui_snap_saved[window.address] = {
                    at = { x = window.at.x, y = window.at.y },
                    size = { x = window.size.x, y = window.size.y },
                }
            end
            local x = side == "left" and wx or (wx + ww - half_w)
            return enzui_place_window(window, { x = x, y = wy, width = half_w, height = wh })
        end)
    end
    bind("SUPER + Left", snap_window("left"))
    bind("SUPER + Right", snap_window("right"))
    bind("SUPER + SHIFT + M", focused(function()
        local window = hl.get_active_window()
        if not window or not window.workspace or type(window.workspace.id) ~= "number" or window.workspace.id <= 0 then return end
        for _, tag in ipairs(window.tags or {}) do
            if tag:match("^enzui%-sidebar%-") or tag:match("^enzremote%-guard%-") then return end
        end
        return enzui_dock_action(window.address, window.pid, window.stable_id, "minimize")
    end))
    for i=1,9 do
        bind("SUPER + SHIFT + code:" .. (i + 9), focused(function()
            local window=hl.get_active_window()
            local id=i
            if enzui_workspace_id_at then
                if not window or not window.monitor then return end
                id=enzui_workspace_id_at(window.monitor.name,i)
            end
            if id then return hl.dispatch(hl.dsp.window.move({workspace=id})) end
        end))
    end
    hl.unbind("SUPER + SHIFT + Prior")
    hl.unbind("SUPER + SHIFT + Next")
    for _, spec in ipairs({{"A",-1},{"D",1}}) do
        bind("SUPER + SHIFT + " .. spec[1], focused(function()
            local window = hl.get_active_window()
            if not window.workspace or not window.monitor or not enzui_workspace_neighbor then return end
            local id = enzui_workspace_neighbor(window.monitor.name, window.workspace.id, spec[2])
            if id then return hl.dispatch(hl.dsp.window.move({workspace=id})) end
        end))
    end
    bind("SUPER + mouse:272", mouse(hl.dsp.window.drag()), {mouse=true})
    bind("SUPER + mouse:273", mouse(hl.dsp.window.resize()), {mouse=true})
    enzui_panel_policy_installed = 28
end

-- A system prompt closes the Shell's transient panels, so none of them covers it, and a
-- transient panel that opens while a prompt is showing closes again at once.
if hl.on and enzui_prompt_panels_installed ~= 2 then
    local prompts = {
        ["dev.enzim.AgentConsent"] = true, ["dev.enzim.Authentication"] = true,
        ["dev.enzim.DriveUnlock"] = true, ["dev.enzim.KeyringPrompt"] = true,
        ["dev.enzim.NetworkSecrets"] = true, ["dev.enzim.Pinentry"] = true,
        ["dev.enzim.PortalAccess"] = true,
    }
    local transient = {
        ["dev.enzim.ControlCenter"] = true, ["dev.enzim.Launcher"] = true,
        ["dev.enzim.NotificationCenter"] = true, ["dev.enzim.PluginPanel"] = true,
        ["dev.enzim.QuickSearch"] = true, ["dev.enzim.WorkspaceOverview"] = true,
    }
    local function close(window)
        hl.dispatch(hl.dsp.window.close({ window = window }))
    end
    hl.on("window.open", function(window)
        if not window then return end
        if prompts[window.class] then
            for _, other in ipairs(hl.get_windows()) do
                if other.mapped and transient[other.class] then close(other) end
            end
        elseif transient[window.class] then
            for _, other in ipairs(hl.get_windows()) do
                if other ~= window and other.mapped and not other.hidden and prompts[other.class] then
                    return close(window)
                end
            end
        end
    end)
    enzui_prompt_panels_installed = 2
end

-- One system prompt takes input at a time: the one shown first. Later ones stay behind it and
-- come forward, oldest first, once it is answered.
local waiting_tag = "enzui-prompt-waiting"
if hl.on and enzui_prompt_order_installed ~= 1 then
    local prompts = {
        ["dev.enzim.AgentConsent"] = true, ["dev.enzim.Authentication"] = true,
        ["dev.enzim.DriveUnlock"] = true, ["dev.enzim.KeyringPrompt"] = true,
        ["dev.enzim.NetworkSecrets"] = true, ["dev.enzim.Pinentry"] = true,
        ["dev.enzim.PortalAccess"] = true, ["dev.enzim.RemoveApp"] = true,
        ["dev.enzim.SharePicker"] = true,
    }
    -- These stay open while the action they started asks for an administrator.
    local authenticates = { ["dev.enzim.DriveUnlock"] = true, ["dev.enzim.RemoveApp"] = true }
    local queue, reopening, closed = {}, nil, {}

    local function waits(window)
        for _, tag in ipairs(window.tags or {}) do
            if tag == waiting_tag then return true end
        end
        return false
    end
    local function order(closing)
        local shown, leaving = {}, {}
        if closing and closing.address then closed[closing.address] = true end
        for _, window in ipairs(hl.get_windows()) do
            -- A prompt held back by a fullscreen app is hidden and takes its turn when it is shown.
            if window.address and prompts[window.class] and window.mapped then
                -- A closing window still counts as mapped while the next one gets the focus.
                if closed[window.address] then
                    leaving[window.address] = true
                elseif not window.hidden then
                    shown[window.address] = window
                end
            end
        end
        closed = leaving
        local first = queue[1]
        if closing and first and first.address == closing.address and next(shown) then
            -- A prompt that needs another height closes and opens again; it keeps its turn.
            local turn = { class = first.class, pid = first.pid }
            reopening = turn
            hl.timer(function()
                if reopening == turn then
                    reopening = nil
                    order()
                end
            end, { timeout = 300, type = "oneshot" })
        end
        local kept, known = {}, {}
        for _, entry in ipairs(queue) do
            if shown[entry.address] then
                table.insert(kept, entry)
                known[entry.address] = true
            end
        end
        queue = kept
        local added = {}
        for address, window in pairs(shown) do
            if not known[address] then
                table.insert(added, { address = address, class = window.class, pid = window.pid,
                    waits = waits(window), opened = tonumber(window.stable_id or "0", 16) })
            end
        end
        -- After a reload the queue is empty and the waiting tags are still set.
        table.sort(added, function(a, b)
            if a.waits ~= b.waits then return b.waits end
            return a.opened < b.opened
        end)
        for _, entry in ipairs(added) do
            local again = reopening and reopening.class == entry.class and reopening.pid == entry.pid
            if again then reopening = nil end
            local ahead = again or (entry.class == "dev.enzim.Authentication"
                and queue[1] and authenticates[queue[1].class])
            table.insert(queue, ahead and 1 or #queue + 1, entry)
        end
        local front = not reopening and queue[1] and queue[1].address
        for _, entry in ipairs(queue) do
            local window = shown[entry.address]
            if entry.address ~= front and not waits(window) then
                hl.dispatch(hl.dsp.window.tag({ window = window, tag = "+" .. waiting_tag }))
            end
        end
        if front then
            local window = shown[front]
            local promoted = waits(window)
            if promoted then
                hl.dispatch(hl.dsp.window.tag({ window = window, tag = "-" .. waiting_tag }))
            end
            if promoted or #queue > 1 then
                hl.dispatch(hl.dsp.window.alter_zorder({ mode = "top", window = window }))
            end
            if promoted then hl.dispatch(hl.dsp.focus({ window = window })) end
        end
    end
    -- The early event comes before a new window is focused.
    for _, event in ipairs({ "window.open_early", "window.open", "window.active" }) do
        hl.on(event, function(window)
            if window and prompts[window.class] then
                if event == "window.open_early" then closed[window.address or ""] = nil end
                order()
            end
        end)
    end
    hl.on("window.close", function(window)
        if window and prompts[window.class] then order(window) end
    end)
    -- A reload drops the queue and its timer, but not the tags.
    hl.on("config.reloaded", function() order() end)
    enzui_prompt_order_installed = 1
end
