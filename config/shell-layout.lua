-- Move shell panels to the output workspace before native bar registration; retry unfinished
-- moves.
function enzui_panels_onto(output,owner)
    local monitor
    for _,candidate in ipairs(hl.get_monitors()) do
        if candidate.name==output and candidate.enabled then monitor=candidate;break end
    end
    assert(monitor and not monitor.is_mirror, "Unsupported shell output")
    local elsewhere=false
    for _,window in ipairs(hl.get_windows()) do
        if window.mapped and window.class=="dev.enzim.Desktop" and window.pid==owner and not (window.monitor and window.monitor.name==output) then
            local result=hl.dispatch(hl.dsp.window.move({window=window,monitor=output,follow=false}))
            assert(result and result.ok==true, "Could not move desktop panel")
            result=hl.dispatch(hl.dsp.window.move({window=window,x=monitor.x,y=monitor.y}))
            assert(result and result.ok==true, "Could not position desktop panel")
            elsewhere=elsewhere or not (window.monitor and window.monitor.name==output)
        end
    end
    return elsewhere
end

-- Remember the Settings geometry while a temporary display mode forces it
-- smaller. The window's stable ID prevents a reopened Settings from inheriting it.
enzui_settings_fits=enzui_settings_fits or {}

local function fitted_size(window,available_width,available_height)
    local width,height=window.size.x,window.size.y
    if window.class~="dev.enzim.Settings" or not window.stable_id then
        return math.min(width,available_width),math.min(height,available_height)
    end
    local id=window.stable_id
    local previous=enzui_settings_fits[id]
    if previous and previous.width==width and previous.height==height then
        width,height=previous.requested_width,previous.requested_height
    end
    local fitted_width,fitted_height=math.min(width,available_width),math.min(height,available_height)
    enzui_settings_fits[id]=nil
    if fitted_width~=width or fitted_height~=height then
        enzui_settings_fits[id]={width=fitted_width,height=fitted_height,requested_width=width,requested_height=height}
    end
    return fitted_width,fitted_height
end

-- Clamp stranded floating windows to the work area; shell and sidebar windows keep their own
-- policies.
local function enzui_fit_windows(monitor,reserved,panels,only)
    local x0,y0,w0,h0=enzui_app_work_area(monitor,reserved)
    if w0<80 or h0<80 then return end
    local skip={}
    for _,panel in ipairs(panels) do skip[panel.pid]=true end
    local held={}
    for _,e in ipairs(enzui_sidebar and enzui_sidebar.entries or {}) do
        local ok,address=pcall(function() return e.window.address end)
        if ok and address then held[address]=true end
    end
    for _,w in ipairs(hl.get_windows()) do
        if (not only or (w.address == only.address and w.pid == only.pid)) and w.mapped and w.floating and not w.pinned and not skip[w.pid] and not held[w.address]
            and not w.borderless_fullscreen and not (type(w.fullscreen)=="number" and w.fullscreen>0)
            and w.monitor and w.monitor.name==monitor.name and w.workspace and type(w.workspace.id)=="number" and w.workspace.id>0 then
            local width,height=fitted_size(w,w0,h0)
            local x=math.max(x0,math.min(w.at.x,x0+w0-width))
            local y=math.max(y0,math.min(w.at.y,y0+h0-height))
            if width~=w.size.x or height~=w.size.y then hl.dispatch(hl.dsp.window.resize({window=w,x=width,y=height})) end
            if x~=w.at.x or y~=w.at.y then hl.dispatch(hl.dsp.window.move({window=w,x=x,y=y})) end
        end
    end
end

local function desktop_panels()
    local panels={}
    for _,window in ipairs(hl.get_windows()) do
        if window.mapped and window.class=="dev.enzim.Desktop" then
            panels[#panels+1]=window
        end
    end
    return panels
end

function enzui_reflow_output_windows(monitor,window)
    enzui_fit_windows(monitor,monitor.reserved or {left=0,right=0,top=0,bottom=0},desktop_panels(),window)
end

local function reflowable_output(monitor)
    return monitor.enabled and not monitor.is_mirror and not monitor.name:match("^ENZREMOTE%-")
end

-- Windows from a removed output can land outside the survivor's work area, and a fullscreen or
-- maximized window keeps its restore box in the removed output's coordinates.
enzui_output_removed_refits=enzui_output_removed_refits or {}

function enzui_reflow_after_output_removal()
    for _,monitor in ipairs(hl.get_monitors()) do
        if reflowable_output(monitor) then pcall(enzui_reflow_output_windows,monitor) end
    end
    for _,window in ipairs(hl.get_windows()) do
        if window.mapped and type(window.fullscreen)=="number" and window.fullscreen>0 then
            enzui_output_removed_refits[window.address]=true
        end
    end
end

if hl.on and not enzui_output_removed_reflow then
    enzui_output_removed_reflow=hl.on("monitor.removed",function()
        -- The compositor drops the output from its list after this event.
        hl.timer(function() pcall(enzui_reflow_after_output_removal) end,{timeout=50,type="oneshot"})
    end)
    hl.on("window.fullscreen",function(window)
        if not window or not enzui_output_removed_refits[window.address] then return end
        if type(window.fullscreen)=="number" and window.fullscreen>0 then return end
        enzui_output_removed_refits[window.address]=nil
        local monitor=window.monitor
        if monitor and reflowable_output(monitor) then enzui_reflow_output_windows(monitor,window) end
    end)
end

function enzui_apply_shell_layout(output,edge,metrics)
    metrics=enzui_resolve_metrics(metrics)
    assert(type(output)=="string" and output~="" and not output:match("^ENZREMOTE%-"), "Explicit desktop output required")
    assert(edge=="top" or edge=="bottom", "Invalid bar position")
    local monitor
    for _,candidate in ipairs(hl.get_monitors()) do
        if candidate.name==output and candidate.enabled then monitor=candidate;break end
    end
    assert(monitor and not monitor.is_mirror, "Unsupported shell output")
    local width,height=enzui_output_w(monitor),enzui_output_h(monitor)
    assert(width>=320 and height>=240 and width<=16384 and height<=16384, "Unsupported shell geometry")
    local panels=desktop_panels()
    local scene=hl.plugin and hl.plugin.enzui_sidebar_scene
    local offset=enzui_bar_offset(metrics)
    local y=edge=="top" and offset or height-metrics.bar-offset
    local sidebar=enzui_sidebar
    local configured=sidebar and sidebar.output==output
    local behavior,occupied=nil,false
    if configured and enzui_sidebar_reservation_inputs then
        behavior,occupied=enzui_sidebar_reservation_inputs()
    elseif configured then
        behavior,occupied=sidebar.enabled~=false and sidebar.behavior or nil,sidebar.enabled~=false and (#sidebar.entries>0 or sidebar.error~="")
    end
    local reserved=enzui_sidebar_reservations(metrics,edge,configured and sidebar.side or "left",behavior,occupied)
    enzui_apply_reservations(monitor,reserved)
    enzui_frame_opening(metrics,reserved)
    -- An output that no longer hosts the shell gives its band back.
    for _,other in ipairs(hl.get_monitors()) do
        local band=other.reserved
        if other.name~=output and other.enabled and band
            and not (enzui_secondary_bars and enzui_secondary_bars[other.name])
            and not other.name:match("^ENZREMOTE%-")
            and (band.left~=0 or band.right~=0 or band.top~=0 or band.bottom~=0) then
            pcall(enzui_apply_reservations,other,{left=0,right=0,top=0,bottom=0})
        end
    end
    pcall(enzui_fit_windows,monitor,reserved,panels)
    hl.window_rule({name="desktop-panel",match={class="^dev[.]enzim[.]Desktop$"},monitor=output,
        move=string.format("0 %.0f",y),size=string.format("%.0f %d",width,metrics.bar),
        min_size=string.format("%.0f %d",width,metrics.bar),max_size=string.format("%.0f %d",width,metrics.bar)})
    for _,window in ipairs(panels) do
        if scene and scene.version()==8 then
            assert(scene.anchor_panel(window.address,window.pid,monitor.x,monitor.y+y,width,metrics.bar,edge=="bottom"),"Bar anchor rejected")
        end
        -- Position after resizing because the compositor preserves the window center.
        local resized=window.size.x~=width or window.size.y~=metrics.bar
        if resized then
            local result=hl.dispatch(hl.dsp.window.resize({window=window,x=width,y=metrics.bar}))
            assert(result and result.ok==true, "Could not size desktop panel")
        end
        if resized or window.at.x~=monitor.x or window.at.y~=monitor.y+y then
            local result=hl.dispatch(hl.dsp.window.move({window=window,x=monitor.x,y=monitor.y+y}))
            assert(result and result.ok==true, "Could not position desktop panel")
        end
    end
    enzui_bar_edge=edge
    enzui_bar_output=output
    return {ok=true}
end

-- Bound clients that ignore initial xdg configure bounds before their next presentation.
if hl.on and not enzui_float_admission then
    enzui_float_admission=hl.on("window.open",function(window)
            if not window.mapped then return end
            local monitor=window.monitor
            if not monitor or monitor.name:match("^ENZREMOTE%-") or monitor.is_mirror then return end
            enzui_reflow_output_windows(monitor,window)
    end)
end


-- A secondary bar uses its own client and reserves only its own output.
function enzui_layout_secondary_bars(primary,edge,metrics,owner,outputs)
    local previous=enzui_secondary_bars or {}
    enzui_secondary_bars={}
    local monitors={}
    for _,monitor in ipairs(hl.get_monitors()) do
        if monitor.enabled and not monitor.is_mirror then monitors[monitor.name]=monitor end
    end
    for name,_ in pairs(previous) do
        if name~=primary and monitors[name] and outputs[name]==nil then
            enzui_apply_reservations(monitors[name],{left=0,right=0,top=0,bottom=0})
        end
    end
    metrics=enzui_resolve_metrics(metrics)
    for name,slot in pairs(outputs) do
        local monitor=monitors[name]
        if monitor and name~=primary and not name:match("^ENZREMOTE%-") then
            local width,height=enzui_output_w(monitor),enzui_output_h(monitor)
            local y=edge=="top" and 0 or height-metrics.bar
            local class="dev.enzim.SecondaryBar-"..slot
            local band={left=0,right=0,top=0,bottom=0}
            band[edge]=metrics.bar
            local key=table.concat({edge,width,height,metrics.bar,slot,monitor.x,monitor.y,owner},":")
            if previous[name]~=key then
                enzui_apply_reservations(monitor,band)
                hl.window_rule({name="desktop-secondary-bar-"..slot,match={class="^dev[.]enzim[.]SecondaryBar-"..slot.."$"},
                    monitor=name,move="0 "..y,size=width.." "..metrics.bar,min_size=width.." "..metrics.bar,max_size=width.." "..metrics.bar,
                    float=true,pin=true,border_size=0,rounding=0,decorate=false,no_anim=true,no_shadow=true,no_initial_focus=true,no_xdg_drags=true})
                for _,window in ipairs(hl.get_windows()) do
                    if window.mapped and window.pid==owner and window.class==class and window.monitor and window.monitor.name==name then
                        hl.dispatch(hl.dsp.window.resize({window=window,x=width,y=metrics.bar}))
                        hl.dispatch(hl.dsp.window.move({window=window,x=monitor.x,y=monitor.y+y}))
                    end
                end
            end
            enzui_secondary_bars[name]=key
        end
    end
    return {ok=true}
end


if hl.on and not enzui_settings_fit_close then
    enzui_settings_fit_close=hl.on("window.close",function(window)
        if window.stable_id then enzui_settings_fits[window.stable_id]=nil end
        enzui_output_removed_refits[window.address]=nil
    end)
end
