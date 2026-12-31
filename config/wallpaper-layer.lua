-- Wallpaper opacity is renderer-owned; compositor fades could reveal the retired layer.
hl.layer_rule({
    name = "desktop-wallpaper", match = { namespace = "^wallpaper$" },
    no_anim = true,
})
hl.layer_rule({
    name = "desktop-wallpaper-renderer", match = { namespace = "^enzimos-wallpaper$" },
    no_anim = true,
})
hl.layer_rule({
    name = "desktop-live-wallpaper", match = { namespace = "^enzui-live-wallpaper$" },
    no_anim = true,
})
