if enzui_control_dismiss_version ~= 10 then
    for _,binding in ipairs(enzui_control_center_dismiss or {}) do binding:remove() end
    local function inside(window,point)
        local at,size=window.at,window.size
        if point.x<at.x or point.y<at.y or point.x>=at.x+size.x or point.y>=at.y+size.y then return false end
        local api=hl.plugin and hl.plugin.enzui_sidebar_scene
        if api and type(api.input_at)=="function" then
            local hit=api.input_at(window.address,window.pid,point.x,point.y)
            if type(hit)=="boolean" then return hit end
        end
        return true
    end
    local function dismiss_picker()
        local point = hl.get_cursor_pos()
        for _, window in ipairs(hl.get_windows()) do
            if window.mapped and window.class == "dev.enzim.ClipboardPicker" and not inside(window,point) then
                hl.dispatch(hl.dsp.window.close({window=window}))
            end
        end
    end
    -- A press on the bare wallpaper leaves the keyboard focus with the Assistant panel.
    local function focused_panel()
        local active = hl.get_active_window()
        return active and active.class == "dev.enzim.AssistantPanel" and {owner=active.pid}
    end
    -- The Shell watches a panel that no keyboard focus can close. Its other surfaces and the
    -- prompts it opens do not count as leaving it. It reads the place of the press afterwards:
    -- a touch never moves the pointer, and the mouse can have moved on.
    local function leave_panel(kept,point)
        local watched = enzui_watched_panel or focused_panel()
        if not watched then return end
        for _, window in ipairs(hl.get_windows()) do
            if window.mapped and (window.pid == watched.owner or window.class == "dev.enzim.AgentConsent"
                or window.class == "dev.enzim.PortalAccess") and kept(window) then return end
        end
        enzui_panel_left_at = point
        hl.dispatch(hl.dsp.event("enzui-command:panel-left"))
    end
    function enzui_panel_press(point)
        leave_panel(function(window)
            -- The Dock's window covers the output, a parked panel stays mapped, and the
            -- sidebar's backing takes no input. The Shell knows the Assistant panel's shape.
            if window.class == "dev.enzim.Dock" then
                return enzui_dock_pointer_inside and enzui_dock_pointer_inside(window, point)
            end
            return window.visible ~= false and window.class ~= "dev.enzim.SidebarBacking"
                and window.class ~= "dev.enzim.AssistantPanel" and inside(window, point)
        end, point)
    end
    local function dismiss_outside()
        dismiss_picker()
        local point = hl.get_cursor_pos()
        local windows = hl.get_windows()
        enzui_panel_press(point)
        local spread = {}
        for _, window in ipairs(windows) do
            if window.mapped and window.class == "dev.enzim.Desktop" and inside(window,point) then return end
            if window.mapped and window.class == "dev.enzim.WindowSpread" then spread[window.pid] = true end
        end
        for _, window in ipairs(windows) do
            local api=hl.plugin and hl.plugin.enzui_sidebar_scene
            local shaped_popup=(window.class=="dev.enzim.QuickSearch" or window.class=="dev.enzim.Launcher") and window.workspace and type(window.workspace.id)=="number"
                and api and type(api.input_at)=="function" and type(api.input_at(window.address,window.pid,point.x,point.y))=="boolean"
            -- The overview's spread handles presses around its Search itself.
            if shaped_popup and window.class == "dev.enzim.QuickSearch" and spread[window.pid] then shaped_popup = false end
            if window.mapped and (shaped_popup or window.class == "dev.enzim.ControlCenter" or window.class == "dev.enzim.WorkspaceOverview" or window.class == "dev.enzim.PluginPanel" or window.class == "dev.enzim.NotificationCenter") then
                if not inside(window,point) then hl.dispatch(hl.dsp.window.close({window=window})) end
            end
        end
    end
    enzui_control_center_dismiss = {
        hl.bind("mouse:272", dismiss_outside, { non_consuming = true, ignore_mods = true }),
        hl.bind("mouse:273", dismiss_outside, { non_consuming = true, ignore_mods = true }),
        hl.bind("mouse:274", dismiss_picker, { non_consuming = true, ignore_mods = true }),
        hl.on("window.active", function(active)
            if active then leave_panel(function(window) return window.address == active.address end) end
        end),
    }
    enzui_control_dismiss_version = 10
end
-- The plugin that reports touches can load after this file first ran.
if not enzui_panel_touch and hl.plugin and hl.plugin.enzui_pointer_events then
    enzui_panel_touch = hl.on("enzui.window_touch", function(phase,x,y)
        if phase == "down" then enzui_panel_press({x=x,y=y}) end
    end)
end

-- A key typed into the clipboard list at the pointer goes to the window that asked for it.
-- Moving the focus before the key is delivered keeps the typed order.
function enzui_clipboard_typing(address,pid)
    if enzui_clipboard_keys then enzui_clipboard_keys:remove() end
    -- Escape, Return, the modifier and lock keys, Print, Up and Down stay with the list.
    local stay={}
    for _,code in ipairs({9,36,37,50,62,64,66,77,78,104,105,107,108,111,116}) do stay[code]=true end
    local shown=false
    enzui_clipboard_keys=hl.on("input.keyboard.key",function(code,_,state)
        local active=hl.get_active_window()
        if not active or active.class~="dev.enzim.ClipboardPicker" then
            if shown and enzui_clipboard_keys then enzui_clipboard_keys:remove();enzui_clipboard_keys=nil end
            return
        end
        shown=true
        if state~=1 or code>119 or stay[code] then return end
        for _,window in ipairs(hl.get_windows()) do
            if window.mapped and window.address==address and window.pid==pid then
                local warps=hl.get_config("cursor.no_warps")
                hl.config({cursor={no_warps=true}})
                hl.dispatch(hl.dsp.focus({window=window}))
                hl.config({cursor={no_warps=warps}})
            end
        end
    end)
end

function enzui_control_center_cache(owner,visible)
    local target
    for _,w in ipairs(hl.get_windows()) do
        if w.mapped and w.pid==owner and w.class=="dev.enzim.ControlCenter" then
            if target then return false end
            target=w
        end
    end
    if not target or not target.monitor then return false end
    local current=hl.get_active_window()
    local was_focused=current and current.address==target.address
    local ws=hl.get_active_workspace(target.monitor.name)
    if not ws or type(ws.id)~="number" then return false end
    local function focus(w)
        local no_warps=hl.get_config("cursor.no_warps")
        hl.config({cursor={no_warps=true}})
        local ok,err=pcall(function()hl.dispatch(hl.dsp.focus({window=w}))end)
        hl.config({cursor={no_warps=no_warps}})
        if not ok then error(err) end
    end
    hl.dispatch(hl.dsp.window.set_prop({prop="render_unfocused",value="0",window=target}))
    local preparing=visible=="prepare"
    local showing=visible==true
    local api=hl.plugin and hl.plugin.enzui_sidebar_scene
    local frames=api and type(api.panel_frame)=="function" and api.owner_alive(owner)
    local shown=enzui_control_shown
    local already_shown=shown and shown.owner==owner and shown.stable_id==target.stable_id
    if showing then enzui_control_shown={owner=owner,stable_id=target.stable_id}
    elseif not preparing and shown and shown.owner==owner then enzui_control_shown=nil end
    -- Older providers retain immediate reveal; current providers reveal only a fresh buffer.
    local opacity=(showing or (preparing and (already_shown or not frames))) and "1" or "0"
    hl.dispatch(hl.dsp.window.set_prop({prop="opacity",value=opacity,window=target}))
    hl.dispatch(hl.dsp.window.set_prop({prop="opacity_inactive",value=opacity,window=target}))
    if showing then
        if not was_focused then
            local previous
            for _,w in ipairs(hl.get_windows()) do
                if w.mapped and not w.hidden and w.pid~=owner and w.monitor and w.monitor.name==target.monitor.name
                    and w.workspace and w.workspace.id==ws.id
                    and (not previous or w.focus_history_id<previous.focus_history_id) then previous=w end
            end
            enzui_control_return=previous and {owner=owner,window=previous,stable_id=previous.stable_id} or nil
        end
        if not target.workspace or target.workspace.id~=ws.id then
            hl.dispatch(hl.dsp.window.move({window=target,workspace=ws.id,follow=false}))
        end
        hl.dispatch(hl.dsp.window.pin({window=target,action="on"}))
        focus(target)
        hl.dispatch(hl.dsp.window.alter_zorder({window=target,mode="top"}))
    elseif not (preparing and already_shown) then
        -- Retain the live workspace and empty input region. Opacity also hides
        -- the last submitted buffer if the renderer reuses an empty frame.
        hl.dispatch(hl.dsp.window.pin({window=target,action="on"}))
        local previous=enzui_control_return
        if was_focused and previous and previous.owner==owner then
            pcall(function()
                local w=previous.window
                if w.mapped and not w.hidden and w.stable_id==previous.stable_id and w.monitor
                    and w.monitor.name==target.monitor.name and w.workspace and w.workspace.id==ws.id then focus(w) end
            end)
        end
        enzui_control_return=nil
    end
    if frames then assert(api.panel_frame(target.address,owner,preparing),"Panel frame preparation rejected") end
    return true
end


-- Reuse a parked popup on the newly focused output.
function enzui_move_popup_to_output(window,output)
    if window.monitor and window.monitor.name==output then return end
    local workspace=hl.get_active_workspace(output)
    if not workspace or type(workspace.id)~="number" then return end
    hl.dispatch(hl.dsp.window.move({window=window,workspace=workspace.id,follow=false}))
end
