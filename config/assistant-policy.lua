-- The full-height Assistant takes room beside the windows, and its resting
-- button steps aside for a window that covers it.
function enzui_assistant_reserve(owner,output,side,amount)
    assert(type(owner)=="number" and (side=="left" or side=="right") and type(amount)=="number" and amount>=0 and amount<=800,"Invalid Assistant reservation")
    local previous=enzui_assistant_reservation
    enzui_assistant_reservation=amount>0 and {owner=owner,output=output,side=side,amount=amount} or nil
    for _,monitor in ipairs(hl.get_monitors()) do
        if monitor.name==output or previous and monitor.name==previous.output then
            local base=enzui_shell_reservation_base and enzui_shell_reservation_base[monitor.name]
            if not base then base={left=monitor.reserved.left,right=monitor.reserved.right,top=monitor.reserved.top,bottom=monitor.reserved.bottom} end
            enzui_apply_reservations(monitor,base)
        end
    end
    return "ok"
end
function enzui_assistant_check()
    local watch=enzui_assistant_watch
    local rest=watch and watch.rest
    if not rest then return end
    local workspace=hl.get_active_workspace(rest.output)
    local covered=false
    for _,window in ipairs(hl.get_windows()) do
        if window.mapped and not window.hidden and window.pid~=rest.owner and workspace and window.workspace and window.workspace.id==workspace.id then
            local x,y=window.at.x,window.at.y
            if x<rest.x+rest.w and x+window.size.x>rest.x and y<rest.y+rest.h and y+window.size.y>rest.y then covered=true;break end
        end
    end
    if covered~=rest.covered then
        rest.covered=covered
        hl.dispatch(hl.dsp.event("enzui-edge:assistant:"..(covered and "covered" or "clear")))
    end
end
function enzui_assistant_rest(owner,output,x,y,w,h)
    if not output then
        if enzui_assistant_watch then enzui_assistant_watch.rest=nil end
        return
    end
    enzui_assistant_watch=enzui_assistant_watch or {}
    local watch=enzui_assistant_watch
    watch.rest={owner=owner,output=output,x=x,y=y,w=w,h=h}
    if not watch.hooked then
        watch.hooked=true
        local function check() enzui_assistant_check() end
        for _,name in ipairs({"window.open","window.close","window.destroy","window.move_to_workspace","window.fullscreen","window.minimize","workspace.active","monitor.layout_changed"}) do
            hl.on(name,check)
        end
        -- A move or resize ends with a released button or key.
        local function settle(state)
            if state==0 and not watch.soon then
                watch.soon=hl.timer(function() watch.soon=nil;check() end,{timeout=250,type="oneshot"})
            end
        end
        pcall(hl.on,"enzui.pointer_button",function(_,state) settle(state) end)
        hl.on("input.keyboard.key",function(_,_,state) settle(state) end)
    end
    enzui_assistant_check()
end
