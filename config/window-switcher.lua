local reloaded = enzui_switcher == nil
enzui_switcher = enzui_switcher or {revision=0, active=false, entries={}, selected=1}

enzui_modifier_keys = {
    ALT = {"Alt_L", "Alt_R"}, SUPER = {"Super_L", "Super_R"},
    CTRL = {"Control_L", "Control_R"}, SHIFT = {"Shift_L", "Shift_R"},
}
local shell_classes = {
    ["dev.enzim.Desktop"]=true, ["dev.enzim.Dock"]=true, ["dev.enzim.Launcher"]=true, ["dev.enzim.QuickSearch"]=true,
    ["dev.enzim.ControlCenter"]=true, ["dev.enzim.WorkspaceOverview"]=true,
    ["dev.enzim.Sidebar"]=true, ["dev.enzim.SidebarPane"]=true, ["dev.enzim.SidebarBacking"]=true,
    ["dev.enzim.PluginPanel"]=true, ["dev.enzim.WindowSpread"]=true, ["dev.enzim.Switcher"]=true,
    ["dev.enzim.AssistantPanel"]=true, ["dev.enzim.AssistantTrigger"]=true,
    ["dev.enzim.Dictation"]=true, ["dev.enzim.DictationPermission"]=true,
    ["dev.enzim.NotificationCenter"]=true, ["dev.enzim.NotificationToasts"]=true,
    ["dev.enzim.WritingTools"]=true, ["dev.enzim.EmojiPicker"]=true, ["dev.enzim.Keyboard"]=true, ["dev.enzim.Shortcuts"]=true, ["dev.enzim.Osd"]=true, ["dev.enzim.ClipboardPreview"]=true, ["dev.enzim.Capture"]=true,
}
-- A maximized or fullscreen window blocks input to the windows stacked below it
-- until one of them is raised; the switcher lists and raises those windows too.
local function below_fullscreen(window)
    local workspace = window.workspace
    return workspace and workspace.has_fullscreen and window.fullscreen == 0
        and not window.allowed_over_fullscreen and window.group == nil
        and (window.floating or workspace.tiled_layout ~= "monocle")
end
local function minimized_on_workspace(window, workspace_id, workspace_name)
    if not (window.workspace and window.workspace.addressable_name == "special:enzui-dock-minimized") then
        return false
    end
    local saved = enzui_dock_minimized and enzui_dock_minimized[window.stable_id]
    if saved == nil then return true end
    return saved == workspace_id or tostring(saved) == workspace_name
end
local function eligible(window, workspace, output, workspace_id)
    local minimized = minimized_on_workspace(window, workspace_id, workspace)
    return window and window.mapped and not window.hidden
        and (minimized or window.accepts_input ~= false or below_fullscreen(window))
        and (minimized or (window.workspace and window.workspace.addressable_name == workspace))
        and window.monitor and window.monitor.name == output and not output:match("^ENZREMOTE%-")
        and not shell_classes[window.class]
        and not (window.class or ""):match("^dev%.enzim%.Capture%-%d+$")
        and not (window.class or ""):match("^dev%.enzim%.SecondaryBar%-%d+$")
        and not (function()
            for _,tag in ipairs(window.tags or {}) do
                if tag:match("^enzui%-sidebar%-") or tag:match("^enzremote%-") then return true end
            end
            return false
        end)()
end
local function valid(entry, state)
    local ok, value = pcall(function()
        return eligible(entry.window, state.workspace, state.output, state.workspace_id)
            and entry.window.stable_id == entry.stable_id and entry.window.pid == entry.pid
    end)
    return ok and value
end
local function changed()
    enzui_switcher.revision = enzui_switcher.revision + 1
    hl.dispatch(hl.dsp.event("enzui-command:switch-state"))
end
local function overlay_size(count)
    -- Up to ten 112 px tiles on a 120 px pitch, with 32 px padding and 48 px shadow room.
    return math.max(2,math.min(10,count))*120+80, 170+48
end
local function place_overlay(state, monitor)
    -- A monitor rule can change monitor focus and warp even on a no-focus window.
    -- Keep both placement rules silent, including when a map races a workspace change.
    local width, height = overlay_size(#state.entries)
    local size = string.format("%d %d",width,height)
    local mode = monitor.mode
    local x = math.max(0,math.floor((mode.width-width)/2+0.5))
    local y = math.max(0,math.floor((mode.height-height)/2+0.5))
    hl.window_rule({
        name="desktop-overlay-switcher", match={class="^dev[.]enzim[.]Switcher$"},
        monitor=state.output .. " silent", workspace=state.workspace .. " silent",
        float=true, size=size, min_size=size, max_size=size,
        move=string.format("%d %d",x,y),
        border_size=0, rounding=0, decorate=false,
        no_anim=true, no_shadow=true, no_initial_focus=true, no_focus=true, no_xdg_drags=true,
    })
end
function enzui_switcher_step(direction, same_app)
    assert(direction == 1 or direction == -1, "Invalid switcher direction")
    local state = enzui_switcher
    if not state.active then
        local workspace = hl.get_active_workspace()
        if not workspace or not workspace.monitor or workspace.monitor.name:match("^ENZREMOTE%-") then return end
        state.workspace, state.workspace_id, state.output = workspace.addressable_name, workspace.id, workspace.monitor.name
        state.entries, state.selected, state.same_app, state.hold = {}, 1, same_app == true, nil
        local active = hl.get_active_window()
        local class = active and active.class
        for _,window in ipairs(hl.get_windows()) do
            if eligible(window, state.workspace, state.output, state.workspace_id) and (not state.same_app or window.class == class) then
                local rank = window.focus_history_id or 2147483647
                if rank < 0 then rank = 2147483647 end
                state.entries[#state.entries+1] = {window=window, stable_id=window.stable_id, pid=window.pid, rank=rank}
            end
        end
        table.sort(state.entries, function(a,b)
            if a.rank == b.rank then return a.stable_id < b.stable_id end
            return a.rank < b.rank
        end)
        while #state.entries > 64 do table.remove(state.entries) end
        state.active = #state.entries > 0
        state.session = state.revision + 1
        if #state.entries > 1 then place_overlay(state, workspace.monitor) end
    end
    if state.active then state.selected = ((state.selected - 1 + direction) % #state.entries) + 1 end
    changed()
end
function enzui_switcher_cancel()
    enzui_switcher.active = false
    enzui_switcher.entries = {}
    changed()
end
function enzui_switcher_commit()
    local state = enzui_switcher
    if not state.active then return end
    local entry = state.entries[state.selected]
    state.active = false
    local workspace = hl.get_active_workspace()
    if entry and workspace and workspace.addressable_name == state.workspace and workspace.monitor
        and workspace.monitor.name == state.output and valid(entry, state) then
        local warps = hl.get_config("cursor.no_warps")
        hl.config({cursor={no_warps=true}})
        local ok, result = pcall(function()
            if entry.window.workspace and entry.window.workspace.addressable_name == "special:enzui-dock-minimized" then
                local target_ws = (enzui_dock_minimized and enzui_dock_minimized[entry.stable_id])
                    or state.workspace_id or state.workspace
                if enzui_dock_minimized then enzui_dock_minimized[entry.stable_id] = nil end
                local moved = hl.dispatch(hl.dsp.window.move({window=entry.window, workspace=target_ws, follow=false}))
                if not moved or moved.ok ~= true then return moved or {ok=false} end
                if enzui_dock_returned then enzui_dock_returned(entry.window) end
            end
            local raised = hl.dispatch(hl.dsp.window.alter_zorder({window=entry.window,mode="top"}))
            if not raised or raised.ok ~= true then return raised or {ok=false} end
            if enzui_dock_restore_family then enzui_dock_restore_family(entry.window) end
            return hl.dispatch(hl.dsp.focus({window=entry.window}))
        end)
        hl.config({cursor={no_warps=warps}})
        if not ok or result and result.ok == false then
            state.entries = {}
            changed()
            if not ok then error(result) end
            return result
        end
    end
    state.entries = {}
    changed()
end
-- The release of the held modifier can miss its binding, so the pressed keys decide.
function enzui_switcher_settle()
    local mod = enzui_switcher.active and enzui_switcher.hold
    if not mod then return end
    for _,key in ipairs(enzui_modifier_keys[mod]) do
        if hl.is_key_down(key) then return end
    end
    enzui_switcher_commit()
end
function enzui_switcher_pick(revision, index)
    local state = enzui_switcher
    if state.revision ~= revision or not state.active or type(index) ~= "number" or index%1 ~= 0 or index < 1 or index > #state.entries then
        return "stale"
    end
    state.selected = index
    enzui_switcher_commit()
    return "ok"
end
function enzui_switcher_snapshot()
    enzui_switcher_settle()
    local state = enzui_switcher
    local rows = {}
    if state.active then
        for _,entry in ipairs(state.entries) do
            if not valid(entry, state) then enzui_switcher_cancel(); return enzui_switcher_snapshot() end
            rows[#rows+1] = string.format('"%s"',entry.stable_id)
        end
    end
    local width, height = overlay_size(#state.entries)
    return string.format('{"revision":%d,"active":%s,"session":%s,"selected":%d,"size":[%d,%d],"entries":[%s]}',
        state.revision,tostring(state.active),state.active and tostring(state.session) or "null",
        state.selected,width,height,table.concat(rows,","))
end
if hl.on and not enzui_switcher_hook then
    enzui_switcher_hook = hl.on("window.active", enzui_switcher_settle)
end
-- A configuration reload drops an open switcher; the Shell then closes its window.
if reloaded then changed() end
