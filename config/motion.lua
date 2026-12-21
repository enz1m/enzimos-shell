-- Window and desktop motion. A rate of 100 is the base pace and 150 the default.
function enzui_apply_motion(rate)
    local pace = rate / 100
    -- The compositor ignores `speed` for springs, so the stiffness carries the rate. An
    -- interrupted spring keeps its speed.
    local frequency = 24 * pace
    hl.curve("desktop-move", { type = "spring", mass = 1, stiffness = frequency * frequency, damping = 1.84 * frequency })
    enzui_rest_motion()
    hl.curve("desktop-ease", { type = "bezier", points = { { 0.2, 0.8 }, { 0.2, 1.0 } } })
    hl.curve("desktop-fade", { type = "bezier", points = { { 0.3, 0.3 }, { 0.4, 1.0 } } })
    local move = { spring = "desktop-move" }
    local ease, fade = { bezier = "desktop-ease" }, { bezier = "desktop-fade" }
    local function motion(leaf, curve, ms, style)
        hl.animation({ leaf = leaf, enabled = true, speed = ms / 100 / pace,
            spring = curve.spring, bezier = curve.bezier, style = style })
    end
    motion("global", ease, 240)
    motion("windowsIn", move, 300, "popin 92%")
    motion("windowsMove", move, 300)
    motion("windowsOut", fade, 165, "popin 95%")
    motion("fadeIn", fade, 195)
    motion("fadeOut", fade, 165)
    motion("fadeSwitch", fade, 195)
    motion("workspaces", move, 300, "slide")
end
-- The scene plugin loads after this configuration.
function enzui_rest_motion()
    local scene = hl.plugin and hl.plugin.enzui_sidebar_scene
    if scene and scene.spring_rest then scene.spring_rest("desktop-move") end
end
