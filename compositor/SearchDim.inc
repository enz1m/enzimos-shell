struct SearchDim {
    PHLWINDOWREF window;
    PHLWORKSPACEREF workspace;
    uint64_t epoch = 0;
    bool shown = false, fade = true;
};
static SearchDim searchDim;

struct PanelDim {
    PHLWINDOWREF overview;
    double progress = 0, from = 0, goal = 0;
    bool fade = true, painted = false;
    Time::steady_tp began;
};
static PanelDim panelDim;

static void resetPanelDim() {
    searchDim = {};
    dismissedOverview.reset();
    panelDim = {};
}

static bool barPopover(const PHLWINDOW& w) {
    if (!w || !w->mapped() || w->isHidden() || w->backend().pid() != ownerPid ||
        w->m_monitor != output || w->m_workspace != output->m_activeWorkspace || remote(w))
        return false;
    const auto& name = w->backend().metadata().appID;
    if (name != "dev.enzim.ControlCenter" && name != "dev.enzim.PluginPanel" &&
        name != "dev.enzim.NotificationCenter" && name != "dev.enzim.Launcher" &&
        name != "dev.enzim.AssistantPanel")
        return false;
    // Cached panels stay mapped with an empty input region between presentations.
    const auto surface = w->backend().surface();
    return surface && surface->m_current.texture &&
           (surface->m_current.inputIsInfinite || !surface->m_current.input.empty());
}

static void tickPanelDim() {
    if (!ownerAlive() || !output->enabled()) {
        if (panelDim.progress > 0) damage();
        resetPanelDim();
        return;
    }
    if (searchDim.workspace != output->m_activeWorkspace || !searchDim.window ||
        !searchDim.window->mapped() || searchDim.window->m_workspace != searchDim.workspace ||
        searchDim.window->m_monitor != output)
        searchDim = {};
    const auto overview = overviewWindow();
    if (dismissedOverview && dismissedOverview.lock() != overview) dismissedOverview.reset();
    const bool shown = searchDim.shown || (overview && !dismissedOverview) ||
                       std::ranges::any_of(Desktop::windowState()->windows(), barPopover);
    auto& state = panelDim;
    state.overview = overview;
    state.painted = false;
    const auto now = Time::steadyNow();
    const auto previous = state.progress;
    if (state.fade)
        state.progress = Enzui::panelDimProgress(state.from, state.goal,
            std::chrono::duration<double>(now - state.began).count());
    if (shown != (state.goal > 0)) {
        state.from = state.progress;
        state.goal = shown ? 1 : 0;
        state.began = now;
        if (shown) state.fade = !searchDim.shown || searchDim.fade;
    }
    if (!state.fade || !windowMotion) state.progress = state.from = state.goal;
    if (state.progress != state.goal || state.progress != previous) damage();
}

static void paintPanelDim(eRenderStage stage) {
    auto& state = panelDim;
    if (state.painted || state.progress <= 0 || !ownerAlive() ||
        g_pHyprRenderer->m_renderData.pMonitor != output || g_pHyprRenderer->m_bRenderingSnapshot || redirect)
        return;
    if (!workspaceFullscreenPainted && output->m_activeWorkspace &&
        Fullscreen::controller()->hasFullscreen(output->m_activeWorkspace)) return;
    // Search can stack below the pinned bar. Paint once before whichever appears first.
    const auto w = g_pHyprRenderer->m_renderData.currentWindow;
    if (stage != RENDER_POST_WINDOWS && !(stage == RENDER_PRE_WINDOW && w &&
        (w == bar || w == searchDim.window || w == state.overview || barPopover(w.lock())))) return;
    static auto dim = CConfigValue<Config::FLOAT>("decoration:dim_around");
    auto box = barRegions.enabled ? output->logicalBox() : output->logicalBoxMinusReserved();
    box.translate(-output->logicalBox().pos());
    box.scale(output->m_scale);
    CRectPassElement::SRectData data;
    data.box = box.round();
    data.color = CHyprColor(0, 0, 0, *dim * state.progress);
    g_pHyprRenderer->addPassElement(makeUnique<CRectPassElement>(data));
    state.painted = true;
}
static int setSearchDim(lua_State* L) {
    if (lua_gettop(L) != 5 || !motionOwner(L) || !lua_isstring(L, 2) ||
        !lua_isinteger(L, 3) || lua_tointeger(L, 3) < 0 ||
        !lua_isboolean(L, 4) || !lua_isboolean(L, 5)) return result(L, false);
    PHLWINDOW window;
    for (const auto& w : Desktop::windowState()->windows())
        if (address(w) == lua_tostring(L, 2)) window = w;
    if (!window || !window->mapped() || window->backend().pid() != ownerPid ||
        window->backend().metadata().appID != "dev.enzim.QuickSearch" ||
        window->m_monitor != output || remote(window)) return result(L, false);
    const auto epoch = static_cast<uint64_t>(lua_tointeger(L, 3));
    if (epoch < searchDim.epoch) return result(L, false);
    if (lua_toboolean(L, 4)) {
        if (window->m_workspace != output->m_activeWorkspace) return result(L, false);
        searchDim.workspace = output->m_activeWorkspace;
    }
    searchDim.window = window;
    searchDim.epoch = epoch;
    searchDim.shown = lua_toboolean(L, 4);
    searchDim.fade = lua_toboolean(L, 5);
    damage();
    return result(L, true);
}
