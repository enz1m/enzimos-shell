// Match the spread picture and the original in the same frame. The
// compositor's fadeSwitch channel otherwise keeps running after set_prop.
static int settleSpreadOpacity(lua_State* L) {
    if (const auto w = windowAddress(lua_tostring(L, 1)))
        w->presentation().alpha(Desktop::View::WINDOW_ALPHA_ACTIVE)->warp();
    return 0;
}

static PHLWORKSPACEREF wallpaperCurrent;
static PHLWORKSPACE wallpaperPrevious;
// Forward native travel, including reversals before finger lift. The pinned
// Activity surface moves its pages but keeps Search and the strip stationary.
static void sampleWorkspacePosition(PHLMONITOR monitor) {
    static std::map<std::string, std::pair<int, int>> moving;
    const auto active = monitor->m_activeWorkspace;
    if (!active || !workspacePositionEvent || monitor->m_size.x < 1)
        return;
    const int id = static_cast<int>(active->numberedID().value_or(0));
    const int offset = static_cast<int>(std::round(active->m_renderOffset->value().x * 10000 / monitor->m_size.x));
    const auto& name = monitor->m_name;
    if (!offset) {
        if (moving.erase(name))
            (void)workspacePositionEvent->emit({name, id, 0, 0});
        return;
    }
    const auto sample = std::pair{id, offset};
    if (moving[name] == sample)
        return;
    moving[name] = sample;
    int other = 0;
    for (const auto& w : Desktop::windowState()->windows()) {
        const auto ws = w->m_workspace;
        if (ws && ws != active && ws->m_monitor == monitor && ws->m_renderOffset->value().x * offset < 0 &&
            (ws->m_forceRendering || ws->m_renderOffset->isBeingAnimated())) {
            other = static_cast<int>(ws->numberedID().value_or(0));
            if (other)
                break;
        }
    }
    // Express the same two page locations relative to the predicted desktop.
    // The Activity outline can then cross the threshold without moving a tile.
    if (other && swipe.monitor == monitor && (swipe.timer ? swipe.release.target != 0 :
            std::abs(swipe.motion.position) >= WorkspaceSwipe::threshold)) {
        const int incoming = offset + (offset < 0 ? 10000 : -10000);
        (void)workspacePositionEvent->emit({name, other, id, incoming});
    } else {
        (void)workspacePositionEvent->emit({name, id, other, offset});
    }
}
static uint64_t wallpaperSwitches = 0, wallpaperPaintCalls = 0, wallpaperFrames = 0;
static bool wallpaperSourceReady = false;

static SP<Render::ITexture> wallpaperTexture() {
    if (!output)
        return {};
    const auto& layers = output->m_layerSurfaceLayers[ZWLR_LAYER_SHELL_V1_LAYER_BACKGROUND];
    for (auto it = layers.rbegin(); it != layers.rend(); ++it) {
        auto layer = it->lock();
        if (!layer || !layer->mapped() || layer->m_monitor.lock() != output)
            continue;
        // The live layer stays in place and renders its own desktop parallax.
        if (layer->m_namespace == "enzui-live-wallpaper")
            return {};
        if (layer->m_namespace != "enzimos-wallpaper" && layer->m_namespace != "wallpaper")
            continue;
        auto resource = layer->m_layerSurface.lock();
        auto surface = resource ? resource->m_surface.lock() : nullptr;
        if (surface && surface->m_current.texture)
            return surface->m_current.texture;
    }
    return {};
}

static void paintWorkspaceTransition() {
    // The previous workspace is held strongly so an emptied, destroyed workspace can still slide out;
    // release it as soon as the transition can no longer paint.
    if (wallpaperPrevious && (!output || !ownerAlive() || !wallpaperCurrent)) {
        wallpaperPrevious.reset();
        return;
    }
    if (!output || g_pHyprRenderer->m_renderData.pMonitor != output || !wallpaperPrevious || !wallpaperCurrent)
        return;
    auto before = wallpaperPrevious;
    auto after = wallpaperCurrent.lock();
    if (!before || !after || before == after || before->m_monitor != output || after->m_monitor != output) {
        wallpaperPrevious.reset();
        return;
    }
    ++wallpaperPaintCalls;
    const bool native = before->m_renderOffset->isBeingAnimated() || after->m_renderOffset->isBeingAnimated();
    if (!native) {
        wallpaperPrevious.reset();
        return;
    }
    const auto texture = wallpaperTexture();
    wallpaperSourceReady = bool(texture);
    if (!texture) {
        wallpaperPrevious.reset();
        return;
    }
    const double width = output->m_size.x;
    const double height = output->m_size.y;
    if (width < 320 || height < 200)
        return;
    // Laid out in logical pixels; pass element boxes are physical.
    const auto px = [](CBox box) { return box.scale(output->m_scale); };
    // A single shared physical edge avoids a subpixel gap on fractional
    // outputs. Never synthesize a second transition once native motion ends.
    const double newX = after->m_renderOffset->value().x;
    const double oldX = newX + (before->m_renderOffset->value().x < newX ? -width : width);
    g_pHyprRenderer->addPassElement(makeUnique<CTexPassElement>(CTexPassElement::SRenderData{
        .tex = texture, .box = px({oldX, 0, width, height}).round()}));
    g_pHyprRenderer->addPassElement(makeUnique<CTexPassElement>(CTexPassElement::SRenderData{
        .tex = texture, .box = px({newX, 0, width, height}).round()}));
    ++wallpaperFrames;
    damage();
}

static int wallpaperTransitionState(lua_State* L) {
    lua_newtable(L);
    lua_pushinteger(L, wallpaperSwitches); lua_setfield(L, -2, "switches");
    lua_pushinteger(L, wallpaperPaintCalls); lua_setfield(L, -2, "paint_calls");
    lua_pushinteger(L, wallpaperFrames); lua_setfield(L, -2, "frames");
    lua_pushboolean(L, wallpaperSourceReady); lua_setfield(L, -2, "source_ready");
    lua_pushboolean(L, ownerAlive()); lua_setfield(L, -2, "owner_alive");
    lua_pushboolean(L, bool(wallpaperCurrent)); lua_setfield(L, -2, "current");
    lua_pushboolean(L, bool(wallpaperPrevious)); lua_setfield(L, -2, "previous");
    return 1;
}
