function enzui_place_welcome(owner)
    for _, window in ipairs(hl.get_windows()) do
        if window.mapped and window.pid == owner and window.class == "dev.enzui.Welcome" and window.monitor then
            local monitor = window.monitor
            local x, y, width, height = enzui_app_work_area(monitor, monitor.reserved)
            local w, h = math.max(1, math.min(760, width)), math.max(1, math.min(680, height))
            local resize = hl.dispatch(hl.dsp.window.resize({window=window, x=w, y=h}))
            if not resize.ok then return resize end
            return hl.dispatch(hl.dsp.window.move({
                window=window, x=x+math.floor((width-w)/2), y=y+math.floor((height-h)/2),
            }))
        end
    end
end
