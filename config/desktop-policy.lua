enzui_desktop = enzui_desktop or { tiling = false, saved = {} }

local function borrowed(window)
    for _, tag in ipairs(window.tags or {}) do
        if tag:match("^enzremote%-guard%-%x+$") then return true end
    end
    return false
end

local function parked(window)
    for _,tag in ipairs(window.tags or {}) do if tag:match("^enzui%-sidebar%-") then return true end end
    return false
end

local function regular(window)
    return not parked(window) and not borrowed(window) and window.mapped and not window.hidden and not window.pinned
        and window.class ~= "dev.enzim.Dock" and window.class ~= "dev.enzim.Desktop" and window.class ~= "dev.enzim.Launcher" and window.class ~= "dev.enzim.QuickSearch"
        and window.class ~= "dev.enzim.Welcome" and window.class ~= "dev.enzim.ControlCenter" and window.class ~= "dev.enzim.Sidebar"
        and window.class ~= "dev.enzim.SidebarPane" and window.class ~= "dev.enzim.SidebarBacking" and window.class ~= "dev.enzim.WorkspaceOverview"
        and window.class ~= "dev.enzim.PluginPanel" and window.class ~= "dev.enzim.WindowSpread" and window.class ~= "dev.enzim.Shortcuts"
        and window.class ~= "dev.enzim.Switcher"
        and window.class ~= "dev.enzim.AssistantPanel" and window.class ~= "dev.enzim.AssistantTrigger"
        and window.class ~= "dev.enzim.NotificationCenter" and window.class ~= "dev.enzim.NotificationToasts"
end

local function checked(dispatcher)
    local result = hl.dispatch(dispatcher)
    if result and result.ok == false then error(result.error or "Window operation failed") end
end

-- Per-desktop mode overrides the default; floating rules preserve dialog behavior.
if enzui_desktop.default == nil then enzui_desktop.default = enzui_desktop.tiling == true end
enzui_desktop.modes = enzui_desktop.modes or {}
enzui_desktop.home = enzui_desktop.home or {}

function enzui_desktop_tiling_at(id)
    if type(id) == "number" and enzui_desktop.modes[id] ~= nil then return enzui_desktop.modes[id] end
    return enzui_desktop.default
end

local function active_id()
    local ws = hl.get_active_workspace and hl.get_active_workspace()
    return ws and ws.id
end

local function sync_rules()
    -- Remove the legacy global rule when reloading the configuration.
    hl.window_rule({ name = "desktop-floating-default", match = { class = ".*" }, enabled = false, float = true })
    local last = math.max(10, enzui_desktop.rule_last or 0)
    for id in pairs(enzui_desktop.modes) do last = math.max(last, id) end
    for _, ws in ipairs(hl.get_workspaces and hl.get_workspaces() or {}) do
        if type(ws.id) == "number" and ws.id > 0 then last = math.max(last, ws.id) end
    end
    for id = 1, last do
        hl.window_rule({ name = "desktop-floating-" .. id, match = { class = ".*", workspace = tostring(id) },
            enabled = not enzui_desktop_tiling_at(id), float = true })
    end
    -- Special workspaces (the scratchpad) follow the default.
    hl.window_rule({ name = "desktop-floating-special", match = { class = ".*", workspace = "s[true]" },
        enabled = not enzui_desktop.default, float = true })
    enzui_desktop.rule_last = last
    enzui_desktop.tiling = enzui_desktop_tiling_at(active_id())
end

local function workspace_of(window)
    return window.workspace and window.workspace.id
end

-- Restore saved floating geometry when a tiled window returns to floating mode.
local function convert(window, tile)
    local previous = enzui_desktop.saved[window.address]
    if tile then
        if window.floating then
            enzui_desktop.saved[window.address] = { window = window, at = window.at, size = window.size }
            checked(hl.dsp.window.float({ window = window, action = "off" }))
        end
    else
        if not window.floating then checked(hl.dsp.window.float({ window = window, action = "on" })) end
        -- A retained weak window handle prevents address reuse from restoring another client.
        if previous and previous.window.mapped and previous.window.address == window.address then
            checked(hl.dsp.window.resize({ window = window, x = previous.size.x, y = previous.size.y }))
            checked(hl.dsp.window.move({ window = window, x = previous.at.x, y = previous.at.y }))
            -- The saved box can belong to an output that has since been removed.
            if enzui_reflow_output_windows and window.monitor then pcall(enzui_reflow_output_windows, window.monitor, window) end
        end
        enzui_desktop.saved[window.address] = nil
    end
end

-- Convert windows only on desktops whose effective mode changed, unless forced.
function enzui_set_desktop_modes(default, modes, force)
    assert(type(default) == "boolean")
    assert(type(modes) == "table")
    local clean = {}
    for id, mode in pairs(modes) do
        assert(type(id) == "number" and id % 1 == 0 and id > 0 and type(mode) == "boolean", "Invalid desktop mode")
        clean[id] = mode
    end
    local all = hl.get_windows()
    local before = {}
    for _, window in ipairs(all) do
        local id = workspace_of(window)
        if id ~= nil and before[id] == nil then before[id] = enzui_desktop_tiling_at(id) end
    end
    enzui_desktop.default = default
    enzui_desktop.modes = clean
    sync_rules()
    local source, placeholder
    for _, window in ipairs(all) do
        if window.mapped and borrowed(window) then source = window end
        if window.mapped and window.class == "dev.enzim.RemotePlaceholder" then placeholder = window end
    end
    -- Remote loans inherit their placeholder's saved floating geometry.
    if source and placeholder then
        local previous = enzui_desktop.saved[source.address]
        if previous and previous.window.mapped and previous.window.address == source.address
            and not enzui_desktop.saved[placeholder.address] then
            enzui_desktop.saved[placeholder.address] = { window = placeholder, at = previous.at, size = previous.size }
        end
    end
    local covering = {}
    for _, window in ipairs(all) do
        local id = workspace_of(window)
        local tile = enzui_desktop_tiling_at(id)
        if regular(window) and window.fullscreen < 2 and (force or before[id] ~= tile) then
            -- A maximized window left floating would cover every tile, and so would a second
            -- maximized tile. Only the front one, which comes last, stays maximized there.
            local maximized = window.fullscreen == 1
            if maximized then checked(hl.dsp.window.fullscreen({ window = window, mode = "maximized", action = "unset" })) end
            convert(window, tile)
            if maximized and tile then covering[id] = window
            elseif maximized then checked(hl.dsp.window.fullscreen({ window = window, mode = "maximized", action = "set" })) end
        end
    end
    for _, window in pairs(covering) do
        checked(hl.dsp.window.fullscreen({ window = window, mode = "maximized", action = "set" }))
    end
    if source and placeholder and enzui_desktop.saved[placeholder.address] and enzui_desktop_tiling_at(workspace_of(placeholder)) then
        local previous = enzui_desktop.saved[placeholder.address]
        enzui_desktop.saved[source.address] = { window = source, at = previous.at, size = previous.size }
    end
    for address, saved in pairs(enzui_desktop.saved) do
        if not saved.window.mapped or saved.window.address ~= address then enzui_desktop.saved[address] = nil end
    end
    return "ok"
end

function enzui_set_tiling(enabled)
    assert(type(enabled) == "boolean")
    return enzui_set_desktop_modes(enabled, {}, true)
end

-- Moved windows adopt the destination mode; special-workspace restore remains caller-owned.
function enzui_desktop_window_moved(window, workspace)
    local from = enzui_desktop.home[window.address]
    local to = workspace and workspace.id
    enzui_desktop.home[window.address] = to
    if type(from) ~= "number" or from <= 0 or type(to) ~= "number" or to <= 0 or from == to then return end
    if not regular(window) or window.fullscreen ~= 0 then return end
    local tile = enzui_desktop_tiling_at(to)
    if tile == enzui_desktop_tiling_at(from) then return end
    convert(window, tile)
    -- The compositor settles the floating size after the workspace move.
    if not tile and enzui_reflow_output_windows and hl.timer then
        hl.timer(function()
            if window.mapped and window.floating and workspace_of(window) == to and window.monitor then
                enzui_reflow_output_windows(window.monitor, window)
            end
        end, { timeout = 50, type = "oneshot" })
    end
end

-- Keep the originals in place under their pictures until the overlay disappears.
enzui_desktop.spread = enzui_desktop.spread or {}
enzui_desktop.spread_closing = enzui_desktop.spread_closing or {}

local function set_opacity(window, value)
    hl.dispatch(hl.dsp.window.set_prop({ prop = "opacity", value = value, window = window }))
    hl.dispatch(hl.dsp.window.set_prop({ prop = "opacity_inactive", value = value, window = window }))
    local scene = hl.plugin and hl.plugin.enzui_sidebar_scene
    if scene and scene.settle_spread_opacity then scene.settle_spread_opacity(window.address) end
end

local function spread_workspace_of(window)
    local id = workspace_of(window)
    if id then return id end
    if window.workspace and window.workspace.addressable_name == "special:enzui-dock-minimized" then
        local saved = enzui_dock_home and enzui_dock_home(window)
        if type(saved) == "number" and saved > 0 then return saved end
        return active_id()
    end
    return nil
end

function enzui_spread_hide(addresses, output)
    assert(type(addresses) == "table", "Invalid window list")
    local wanted = {}
    for _, address in ipairs(addresses) do
        assert(type(address) == "string" and address:match("^0x%x+$"), "Invalid window")
        wanted[address] = true
    end
    local desktop = active_id()
    enzui_desktop.spread_output = output
    -- Floating and tiled desktops alike: windows are only made transparent
    -- while their pictures stand in for them, so tiles keep their places.
    for _, window in ipairs(hl.get_windows()) do
        local ws = spread_workspace_of(window)
        local on_output = output and window.monitor and window.monitor.name == output
            and (ws or 0) > 0
        if wanted[window.address] and regular(window) and (on_output or (not output and ws == desktop)) then
            enzui_desktop.spread[window.address] = window
            -- Hide windows immediately so their fade does not overlap the spread animation.
            hl.dispatch(hl.dsp.window.set_prop({ prop = "no_anim", value = "1", window = window }))
            set_opacity(window, "0")
        end
    end
    for _, window in ipairs(hl.get_windows()) do
        if window.mapped and (window.class == "dev.enzim.Desktop" or window.class == "dev.enzim.AssistantTrigger") then
            hl.dispatch(hl.dsp.window.alter_zorder({ mode = "top", window = window }))
        end
    end
    local search = enzui_search_presented
    if output and search and search.mapped and search.pinned then
        hl.dispatch(hl.dsp.window.alter_zorder({mode="top", window=search}))
    end
    if enzui_raise_private_preview then enzui_raise_private_preview() end
    return "ok"
end

function enzui_spread_request_close(owner, id)
    for address, window in pairs(enzui_desktop.spread) do
        if window.mapped and window.address == address and window.stable_id == id
            and regular(window) and spread_workspace_of(window) == active_id() then
            local active = hl.get_active_window()
            if active and active.pid == owner and active.class == "dev.enzim.WindowSpread" then
                for _, popup in ipairs(hl.get_windows()) do
                    if popup.mapped and popup.pid == owner and popup.class == "dev.enzim.QuickSearch"
                        and workspace_of(popup) == active_id() then
                        hl.dispatch(hl.dsp.focus({ window = popup }))
                        break
                    end
                end
            end
            enzui_desktop.spread_closing[id] = true
            local result = hl.dispatch(hl.dsp.window.close({ window = window }))
            if not result.ok then enzui_desktop.spread_closing[id] = nil end
            return result
        end
    end
    return { ok = false, error = "Window is no longer in the spread" }
end

function enzui_spread_move(id, source, destination)
    for address, window in pairs(enzui_desktop.spread) do
        if window.mapped and window.address == address and window.stable_id == id
            and regular(window) and spread_workspace_of(window) == source and window.monitor
            and not enzui_desktop.spread_closing[id] then
            local state = enzui_desktop_state(window.monitor.name)
            if state.active ~= source or source == destination then break end
            for _, candidate in ipairs(state.order) do
                if candidate == destination then
                    local result = hl.dispatch(hl.dsp.window.move({
                        window = window, workspace = destination, follow = false,
                    }))
                    if result and result.ok and workspace_of(window) == destination then
                        if enzui_dock_minimized then enzui_dock_minimized[id] = nil end
                        -- Parking Search must not follow the previously focused window to its new desktop.
                        if enzui_search_return and enzui_search_return.stable_id == id then
                            enzui_search_return = nil
                        end
                        if not enzui_desktop.spread_output then
                            set_opacity(window, "1")
                            hl.dispatch(hl.dsp.window.set_prop({prop="no_anim", value="unset", window=window}))
                            enzui_desktop.spread[address] = nil
                        end
                        pcall(enzui_search_refocus_spread)
                        return {ok=true}
                    end
                    return {ok=false}
                end
            end
            break
        end
    end
    return {ok=false}
end

local function spread_prompt_focused(window)
    local old = enzui_desktop.spread_prompt
    local id = window and window.stable_id
    if old and old.mapped and old.stable_id == id then return end
    if old and old.mapped and enzui_desktop.spread[old.address] then set_opacity(old, "0") end
    enzui_desktop.spread_prompt = nil
    if id and enzui_desktop.spread_closing[id] and window.mapped then
        -- A client can show its save prompt inside the original surface.
        set_opacity(window, "1")
        enzui_desktop.spread_prompt = window
    end
end

function enzui_spread_restore(focus)
    assert(focus == nil or type(focus) == "string" and focus:match("^%x+$"), "Invalid window")
    for address, window in pairs(enzui_desktop.spread) do
        -- A retained weak window handle: a reused address is another client.
        if window.mapped and window.address == address then
            set_opacity(window, "1")
            hl.dispatch(hl.dsp.window.set_prop({prop="no_anim", value="unset", window=window}))
        end
    end
    enzui_desktop.spread = {}
    enzui_desktop.spread_output = nil
    enzui_desktop.spread_closing = {}
    enzui_desktop.spread_prompt = nil
    local target
    for _, window in ipairs(focus and hl.get_windows() or {}) do
        if window.stable_id == focus and regular(window) then target = window end
    end
    if target then
        local no_warps = hl.get_config("cursor.no_warps")
        hl.config({ cursor = { no_warps = true } })
        local ok, error = pcall(function()
            if target.workspace and target.workspace.addressable_name == "special:enzui-dock-minimized" then
                local restore_ws = enzui_dock_home and enzui_dock_home(target) or active_id()
                if enzui_dock_minimized then enzui_dock_minimized[target.stable_id] = nil end
                if restore_ws then
                    checked(hl.dsp.window.move({ window = target, workspace = restore_ws, follow = false }))
                end
            end
            checked(hl.dsp.window.alter_zorder({ mode = "top", window = target }))
            if enzui_dock_restore_family then enzui_dock_restore_family(target) end
            checked(hl.dsp.focus({ window = target }))
        end)
        hl.config({ cursor = { no_warps = no_warps } })
        assert(ok, error)
    end
    return "ok"
end

local function spread_gone()
    if enzui_desktop.spread_output or next(enzui_desktop.spread) then enzui_spread_restore(nil) end
end

if hl.on and not enzui_desktop.spread_bindings then
    local pointer, held, pending
    local function refocus_after_dispatch()
        hl.timer(function()
            -- A new press can also arrive while a swipe's timer is queued.
            if held then pending = true else pcall(enzui_search_refocus_spread) end
        end, {timeout=1, type="oneshot"})
    end
    enzui_desktop.spread_bindings = {
        hl.on("window.open", function(window)
            -- The scene plugin loads after this policy. Subscribe once it is available.
            if not pointer and window and window.class == "dev.enzim.WindowSpread"
                and hl.plugin and hl.plugin.enzui_pointer_events then
                if hl.plugin.enzui_pointer_events.workspace_position then
                    enzui_desktop.position_binding = hl.on("enzui.workspace_position", function(output, active, other, offset)
                        if enzui_desktop.spread_output == output then
                            hl.dispatch(hl.dsp.event(string.format("enzui-spread:%d:%d:%d",active,other,offset)))
                        end
                    end)
                end
                pointer = hl.on("enzui.pointer_button", function(button, state)
                    if button ~= 272 then return end
                    held = state == 1
                    if not held and pending then
                        pending = false
                        refocus_after_dispatch()
                    end
                end)
            end
        end),
        hl.on("window.close", function(window)
            if window and window.class == "dev.enzim.WindowSpread" then spread_gone() end
            if window and window.stable_id then enzui_desktop.spread_closing[window.stable_id] = nil end
        end),
        hl.on("workspace.active", function(workspace)
            local search = enzui_search_presented
            if not (search and search.mapped and search.pinned) then return spread_gone() end
            if not workspace or workspace.monitor ~= search.monitor then return end
            -- The pinned surface follows natively. Keep both desktops hidden
            -- during travel, including a swipe that turns back before release.
            if not enzui_desktop.spread_output then spread_gone() end
            if enzui_search_epoch then
                pcall(enzui_search_follow, search.pid, enzui_search_epoch.value)
            end
        end),
        hl.on("window.active", function(window)
            spread_prompt_focused(window)
            -- Finger lift can focus the spread even when the swipe was cancelled
            -- and there was no workspace change. Recheck ownership after dispatch.
            local search = enzui_search_presented
            -- A pointer press also focuses the spread. Returning focus to Search
            -- before release would cancel the button or drag in the client.
            if pointer and window and window.class == "dev.enzim.WindowSpread" and search and search.pinned
                and window.pid == search.pid and window.monitor == search.monitor then
                refocus_after_dispatch()
            end
        end),
    }
end

-- Wrap the cascade to the work-area corner once it reaches the opposite edge.
local CASCADE = 40
function enzui_desktop_cascade(window)
    if window and window.fullscreen and window.fullscreen ~= 0 then return end
    if not (window and regular(window) and window.floating and not window.borderless_fullscreen and window.at and window.size) then return end
    local id = workspace_of(window)
    if id == nil or enzui_desktop_tiling_at(id) then return end
    local others = {}
    for _, other in ipairs(hl.get_windows()) do
        if other.address ~= window.address and regular(other) and other.floating and workspace_of(other) == id and other.at then
            others[#others + 1] = other
        end
    end
    -- Compare centers so differently sized windows share the same cascade origin.
    local function taken(x, y)
        local cx, cy = x + window.size.x / 2, y + window.size.y / 2
        for _, other in ipairs(others) do
            local ox, oy = other.at.x + (other.size and other.size.x or 0) / 2, other.at.y + (other.size and other.size.y or 0) / 2
            if math.abs(ox - cx) < 36 and math.abs(oy - cy) < 36 then return true end
        end
        return false
    end
    local x, y = window.at.x, window.at.y
    if not taken(x, y) then return end
    local monitor = window.monitor
    local scale = monitor and monitor.scale or 1
    local reserved = monitor and monitor.reserved or {}
    local left = (monitor and monitor.x or 0) + (reserved.left or 0)
    local top = (monitor and monitor.y or 0) + (reserved.top or 0)
    local right = (monitor and monitor.x or 0) + math.floor((monitor and monitor.width or 1e6) / scale + 0.5) - (reserved.right or 0)
    local bottom = (monitor and monitor.y or 0) + math.floor((monitor and monitor.height or 1e6) / scale + 0.5) - (reserved.bottom or 0)
    for _ = 1, 64 do
        x, y = x + CASCADE, y + CASCADE
        if x + window.size.x > right or y + window.size.y > bottom then
            x, y = left + CASCADE / 2, top + CASCADE / 2
        end
        if not taken(x, y) then break end
    end
    checked(hl.dsp.window.move({ window = window, x = math.floor(x), y = math.floor(y) }))
end

if hl.on and not enzui_desktop.bindings then
    enzui_desktop.bindings = {
        hl.on("window.open", function(window)
            enzui_desktop.home[window.address] = workspace_of(window)
            enzui_desktop_cascade(window)
        end),
        hl.on("window.destroy", function(window) if window then enzui_desktop.home[window.address] = nil end end),
        hl.on("window.move_to_workspace", function(window, workspace) enzui_desktop_window_moved(window, workspace) end),
        hl.on("workspace.active", function()
            enzui_desktop.tiling = enzui_desktop_tiling_at(active_id())
            if enzui_sidebar_wake then enzui_sidebar_wake() end
        end),
        hl.on("workspace.created", function(workspace)
            if workspace and type(workspace.id) == "number" and workspace.id > (enzui_desktop.rule_last or 0) then sync_rules() end
        end),
    }
end
sync_rules()
