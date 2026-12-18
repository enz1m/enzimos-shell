-- Run from the repository root with Lua 5.4. Exercise the actual timer
-- callback without relying on Shell telemetry or a physical connector.
local source = arg[1] or "shell/src/desktop_preferences/hdr_timeout.lua"
local function trial(timeout)
    local state = { ["@connection:DP-1"] = "7", ["@live:DP-1"] = "7" }
    local callbacks, resets = {}, 0
    local env = {
        name = "DP-1", generation = "7", timeout = timeout,
        p = { colour_state = function() return state end },
        hl = { timer = function(callback, opts)
            assert(opts.type == "oneshot")
            callbacks[opts.timeout] = callback
        end },
        reset = function() resets = resets + 1 end,
    }
    assert(loadfile(source, "t", env))()
    state["@live:DP-1"] = nil -- lock or power-off, same connection
    return state, callbacks[timeout], function() return resets end, env
end

for _, timeout in ipairs({ 8000, 20000 }) do
    local _, expire, count = trial(timeout)
    expire()
    assert(count() == 1, "lock must not postpone rollback")
    expire()
    assert(count() == 1, "a completed timer cannot reset twice")

    local state, stale, replacements = trial(timeout)
    state["@connection:DP-1"] = "8"
    stale()
    assert(replacements() == 0, "never reset a replacement")

    local _, cancelled, kept, env = trial(timeout)
    env.enzui_hdr_deadlines["DP-1"] = nil
    cancelled()
    assert(kept() == 0, "Keep must survive lock")
end
