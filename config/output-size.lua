-- Match the compositor's whole-pixel rounding after scale and rotation.
function enzui_output_w(m) return math.floor((m.transform%2==1 and m.height or m.width)/m.scale+0.5) end
function enzui_output_h(m) return math.floor((m.transform%2==1 and m.width or m.height)/m.scale+0.5) end

-- A title bar drawn by the compositor sits above the window's own box.
function enzui_window_frame(window)
    local bar=window.title_bar or 0
    return {x=window.at.x,y=window.at.y-bar,width=window.size.x,height=window.size.y+bar}
end
function enzui_place_window(window,rect)
    local bar=window.title_bar or 0
    hl.dispatch(hl.dsp.window.resize({window=window,x=rect.width,y=math.max(1,rect.height-bar)}))
    return hl.dispatch(hl.dsp.window.move({window=window,x=rect.x,y=rect.y+bar}))
end

function enzui_app_work_area(m, reserved)
    local outer=hl.get_config and hl.get_config("general.gaps_out") or 12
    local floating=hl.get_config and hl.get_config("general.float_gaps") or -1
    local border=hl.get_config and hl.get_config("general.border_size") or 2
    local function gap(edge)
        local value=type(floating)=="table" and floating[edge] or floating
        if type(value)~="number" or value<0 then value=type(outer)=="table" and outer[edge] or outer end
        return math.max(0,tonumber(value) or 12)+math.max(0,tonumber(border) or 2)
    end
    local left,right,top,bottom=gap("left"),gap("right"),gap("top"),gap("bottom")
    return (m.x or 0)+reserved.left+left,(m.y or 0)+reserved.top+top,
        enzui_output_w(m)-reserved.left-reserved.right-left-right,
        enzui_output_h(m)-reserved.top-reserved.bottom-top-bottom
end
