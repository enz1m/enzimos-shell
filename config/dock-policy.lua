function enzui_dock_window(owner)
    local found
    for _,w in ipairs(hl.get_windows()) do
        if w.mapped and w.class=="dev.enzim.Dock" and w.pid==owner then
            assert(not found,"Ambiguous dock surface");found=w
        end
    end
    return found
end
function enzui_dock_place(owner,output,width,height)
    local w=enzui_dock_window(owner)
    if not w then return "pending" end
    local monitor
    for _,m in ipairs(hl.get_monitors()) do if m.name==output then monitor=m end end
    assert(monitor and width>0 and height>0 and width<=16384 and height<=16384,"Dock output unavailable")
    local function checked(action) local result=hl.dispatch(action);assert(result and result.ok,"Dock placement rejected") end
    -- Resizing a floating toplevel preserves its center.
    local resized=w.size.x~=width or w.size.y~=height
    if resized then checked(hl.dsp.window.resize({window=w,x=width,y=height})) end
    if resized or w.at.x~=monitor.x or w.at.y~=monitor.y then
        checked(hl.dsp.window.move({window=w,x=monitor.x,y=monitor.y}))
    end
    checked(hl.dsp.window.alter_zorder({window=w,mode="top"}))
    return "ok"
end
function enzui_dock_target(address,pid,stable)
    local w=hl.get_window("address:"..address)
    if not (w and w.mapped and w.pid==pid and w.stable_id==stable) then return nil end
    for _,tag in ipairs(w.tags or {}) do if tag:match("^enzremote%-guard%-") then return nil end end
    return w
end
function enzui_dock_parent(address)
    local scene=hl.plugin and hl.plugin.enzui_sidebar_scene
    return scene and scene.window_parent and scene.window_parent(address)
end
-- The window, the window it belongs to and all their dialogs, parents first.
function enzui_dock_family(w)
    local function root(address)
        local depth=0
        while depth<16 do
            local parent=enzui_dock_parent(address)
            if not parent then break end
            address=parent;depth=depth+1
        end
        return address,depth
    end
    local top=root(w.address)
    local family={}
    for _,o in ipairs(hl.get_windows()) do
        local address,depth=root(o.address)
        if address==top and enzui_dock_target(o.address,o.pid,o.stable_id) then table.insert(family,{window=o,depth=depth}) end
    end
    table.sort(family,function(a,b)
        if a.depth~=b.depth then return a.depth<b.depth end
        return a.window.stable_id<b.window.stable_id
    end)
    for i,o in ipairs(family) do family[i]=o.window end
    return family
end
-- Where a minimized window goes: its dock icon, or the nearest part of the dock.
local function dock_icon(w)
    local shape=enzui_dock_shape
    local dock=shape and shape.body and enzui_dock_window(shape.owner)
    if dock and dock.monitor==w.monitor then
        local icon=shape.icons and shape.icons[w.class]
        if icon then return dock.at.x+icon[1],dock.at.y+icon[2],icon[3],icon[4] end
        local b=shape.body
        local size=math.min(b[3],b[4])
        return dock.at.x+b[1]+(b[3]-size)/2,dock.at.y+b[2]+(b[4]-size)/2,size,size
    end
    -- Without a dock the window recedes a little towards the edge the dock would take.
    return w.at.x+w.size.x*0.1,w.at.y+w.size.y*0.2+24,w.size.x*0.8,w.size.y*0.8
end
local function dock_travel(w,minimize)
    local scene=hl.plugin and hl.plugin.enzui_sidebar_scene
    if scene and scene.dock_travel then scene.dock_travel(w.address,minimize,dock_icon(w)) end
end
local function parked(w)
    return w.workspace and w.workspace.addressable_name=="special:enzui-dock-minimized"
end
-- The Lua table is recreated on reload. Window tags live as long as the window.
local function home_tag(w)
    for _,tag in ipairs(w.tags or {}) do
        local id=tag:match("^enzui%-dock%-home%-(%d+)$")
        if id then return tag,tonumber(id) end
    end
end
-- The desktop a minimized window came from.
function enzui_dock_home(w)
    local _,home=home_tag(w)
    return enzui_dock_minimized and enzui_dock_minimized[w.stable_id] or home
end
local function clear_home(w)
    local tag=home_tag(w)
    if tag then hl.dispatch(hl.dsp.window.tag({window=w,tag="-"..tag})) end
end
function enzui_dock_returned(w)
    clear_home(w)
    dock_travel(w,false)
end
-- Brings back what was minimized together with a window, dialogs above their parents.
function enzui_dock_restore_family(w)
    local restored=false
    for _,o in ipairs(enzui_dock_family(w)) do
        if parked(o) then
            local workspace=enzui_dock_home(o)
            if not workspace then
                local active=hl.get_active_workspace()
                workspace=active and active.id
            end
            assert(workspace and workspace>0,"No desktop for minimized window")
            local moved=hl.dispatch(hl.dsp.window.move({window=o,workspace=workspace,follow=false}))
            assert(moved and moved.ok and not parked(o),"Window could not restore")
            if enzui_dock_minimized then enzui_dock_minimized[o.stable_id]=nil end
            enzui_dock_returned(o)
            restored=true
        end
        if restored then hl.dispatch(hl.dsp.window.alter_zorder({window=o,mode="top"})) end
    end
end
function enzui_dock_action(address,pid,stable,action)
    local w=assert(enzui_dock_target(address,pid,stable),"Dock window changed or unavailable")
    enzui_dock_minimized=enzui_dock_minimized or {}
    local previous=hl.get_config("cursor.no_warps")
    assert(type(previous)=="boolean","Missing cursor policy")
    if not previous then hl.config({cursor={no_warps=true}}) end
    local ok,result=pcall(function()
        if action=="close" then return hl.dispatch(hl.dsp.window.close({window=w})) end
        if action=="minimize" then
            -- A dialog may have gone with its parent.
            if parked(w) then return {ok=true} end
            assert(w.workspace and type(w.workspace.id)=="number" and w.workspace.id>0,"Window is already hidden")
            local family=enzui_dock_family(w)
            for _,o in ipairs(family) do
                for _,tag in ipairs(o.tags or {}) do assert(not tag:match("^enzui%-sidebar%-"),"Miniapp cannot be minimized") end
            end
            for i=#family,1,-1 do
                local o=family[i]
                if o.workspace and type(o.workspace.id)=="number" and o.workspace.id>0 then
                    clear_home(o)
                    local home=o.workspace.id
                    hl.dispatch(hl.dsp.window.tag({window=o,tag="+enzui-dock-home-"..home}))
                    enzui_dock_minimized[o.stable_id]=home
                    dock_travel(o,true)
                    local moved=hl.dispatch(hl.dsp.window.move({window=o,workspace="special:enzui-dock-minimized",follow=false}))
                    assert(moved and moved.ok,"Window could not minimize")
                end
            end
            -- The click that minimized left focus on the dock.
            local active=hl.get_active_window and hl.get_active_window()
            if active and (active.class=="dev.enzim.Dock" or active.class=="dev.enzim.Desktop") then
                local next,last=nil,math.huge
                local workspace=hl.get_active_workspace()
                for _,o in ipairs(hl.get_windows()) do
                    local id=o.focus_history_id
                    if o.mapped and o.accepts_input and o.pid~=active.pid and o.workspace and workspace and o.workspace.id==workspace.id and id and id>=0 and id<last then next=o;last=id end
                end
                if next then hl.dispatch(hl.dsp.focus({window=next})) end
            end
            return {ok=true}
        end
        assert(action=="focus" or action=="activate","Unknown dock action")
        enzui_dock_restore_family(w)
        if action=="activate" then
            -- A modal dialog keeps focus from its parent, so return to whichever was used last.
            local last=math.huge
            for _,o in ipairs(enzui_dock_family(w)) do
                local id=o.focus_history_id
                hl.dispatch(hl.dsp.window.alter_zorder({window=o,mode="top"}))
                if id and id>=0 and id<last then w=o;last=id end
            end
        end
        assert(w.workspace and not parked(w),"Window is still minimized")
        local focused=hl.dispatch(hl.dsp.focus({window=w}))
        assert(focused and focused.ok,"Window focus rejected")
        return hl.dispatch(hl.dsp.window.alter_zorder({window=w,mode="top"}))
    end)
    if not previous then hl.config({cursor={no_warps=false}}) end
    assert(ok,result);assert(result and result.ok,"Dock action rejected")
    return "ok"
end

function enzui_dock_pointer_inside(w,point)
    local shape=enzui_dock_shape and enzui_dock_shape.owner==w.pid and enzui_dock_shape
    if not shape then return false end
    if shape.menu then return true end
    local x,y=point.x-w.at.x,point.y-w.at.y
    for _,r in ipairs(shape.rectangles) do
        if x>=r[1] and y>=r[2] and x<r[1]+r[3] and y<r[2]+r[4] then return true end
    end
    return false
end
-- Hides the dock while a window on its workspace covers its body.
function enzui_dock_check()
    local shape=enzui_dock_shape
    local dock=shape and shape.body and enzui_dock_window(shape.owner)
    if not dock then return end
    local workspace=hl.get_active_workspace(shape.output)
    local b=shape.body
    local hidden=false
    for _,window in ipairs(hl.get_windows()) do
        local borrowed=false
        for _,tag in ipairs(window.tags or {}) do if tag:match("^enzremote%-guard%-") then borrowed=true end end
        if window.mapped and not window.hidden and not borrowed and window.pid~=shape.owner and window.monitor==dock.monitor and workspace and window.workspace and window.workspace.id==workspace.id then
            local x,y=window.at.x-dock.at.x,window.at.y-dock.at.y
            if x<b[1]+b[3] and x+window.size.x>b[1] and y<b[2]+b[4] and y+window.size.y>b[2] then hidden=true;break end
        end
    end
    if hidden~=shape.overlapped then
        shape.overlapped=hidden;hl.dispatch(hl.dsp.event("enzui-dock-changed"))
    end
end
function enzui_dock_update(owner,output,rectangles,menu,side,amount,body,overlap,icons)
    assert(type(owner)=="number" and type(menu)=="boolean" and type(amount)=="number" and amount>=0 and amount<=160,"Invalid dock policy")
    assert(side=="left" or side=="right" or side=="top" or side=="bottom","Invalid dock edge")
    assert(type(rectangles)=="table" and #rectangles<=3,"Invalid dock regions")
    for _,r in ipairs(rectangles) do assert(#r==4,"Invalid dock rectangle");for _,n in ipairs(r) do assert(type(n)=="number" and n==n and n>=0 and n<=16384,"Invalid dock coordinate") end end
    local w=enzui_dock_window(owner)
    if not w and (#rectangles>0 or menu or amount>0) then return "pending" end
    local old_overlap=enzui_dock_shape and enzui_dock_shape.overlapped
    enzui_dock_shape={owner=owner,output=output,rectangles=rectangles,menu=menu,body=body,icons=icons,overlapped=old_overlap}
    if overlap and not enzui_dock_watch then
        -- Geometry has no compositor event, so poll during pointer grabs and check less often for
        -- client-initiated resizes.
        local watch={events={}}
        enzui_dock_watch=watch
        local check=enzui_dock_check
        watch.slow=hl.timer(function()
            -- Nothing is visible while every output is off, so check rarely until one is on.
            for _,m in ipairs(hl.get_monitors()) do if m.dpms_status then check();return end end
            watch.slow:set_timeout(30000)
        end,{timeout=2000,type="repeat"})
        for _,name in ipairs({"window.open","window.close","window.destroy","window.move_to_workspace","window.fullscreen","window.minimize","workspace.active","monitor.layout_changed"}) do
            table.insert(watch.events,hl.on(name,function() check() end))
        end
        -- Return to the normal interval as soon as an output wakes, not after the long one.
        local woke,wake=pcall(hl.on,"monitor.dpms_changed",function(m)
            if m and m.dpms_status then watch.slow:set_timeout(2000);check() end
        end)
        if woke then table.insert(watch.events,wake) end
        local ok,pointer=pcall(hl.on,"enzui.pointer_button",function(_,state)
            if state==1 and not watch.fast then
                watch.fast=hl.timer(check,{timeout=160,type="repeat"})
            elseif state==0 and watch.fast then
                watch.fast:set_enabled(false);watch.fast=nil;check()
            end
        end)
        if ok then table.insert(watch.events,pointer) else watch.fast=hl.timer(check,{timeout=160,type="repeat"}) end
        table.insert(watch.events,hl.on("input.keyboard.key",function(_,_,state)
            if state==0 and not watch.soon then
                watch.soon=hl.timer(function() watch.soon=nil;check() end,{timeout=250,type="oneshot"})
            end
        end))
        check()
    elseif not overlap and enzui_dock_watch then
        local watch=enzui_dock_watch
        for _,binding in ipairs(watch.events) do binding:remove() end
        for _,key in ipairs({"slow","fast","soon"}) do if watch[key] then watch[key]:set_enabled(false) end end
        enzui_dock_watch=nil
    end
    local monitor
    for _,m in ipairs(hl.get_monitors()) do if m.name==output then monitor=m end end
    if not monitor then return "ok" end
    local previous=enzui_dock_reservation
    if previous and previous.output~=output then
        enzui_dock_reservation=nil
        for _,old in ipairs(hl.get_monitors()) do
            local base=enzui_shell_reservation_base and enzui_shell_reservation_base[old.name]
            if old.name==previous.output and base then enzui_apply_reservations(old,base) end
        end
    end
    local base=enzui_shell_reservation_base and enzui_shell_reservation_base[output]
    if not base then base={left=monitor.reserved.left,right=monitor.reserved.right,top=monitor.reserved.top,bottom=monitor.reserved.bottom} end
    enzui_dock_reservation={owner=owner,output=output,side=side,amount=amount}
    enzui_apply_reservations(monitor,base)
    if w then hl.dispatch(hl.dsp.window.alter_zorder({window=w,mode="top"})) end
    return "ok"
end
