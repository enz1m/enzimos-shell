-- Arm before the modeset. The compositor can restore standard colour even
-- when the Shell is blocked reading DRM properties or has exited.
enzui_hdr_deadlines = enzui_hdr_deadlines or {}
local deadlines = enzui_hdr_deadlines
local token = {}
deadlines[name] = token
local function expire()
    if deadlines[name] ~= token then return end
    local state = p.colour_state()
    if state["@connection:" .. name] ~= generation then
        deadlines[name] = nil
        return
    end
    -- Only this fixed SDR reset is permitted during lock or DPMS-off.
    -- The private frame commit applies the standard signal on locked wake.
    reset()
    deadlines[name] = nil
end
hl.timer(expire, { timeout = timeout, type = "oneshot" })
