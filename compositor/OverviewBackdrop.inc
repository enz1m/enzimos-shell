struct OverviewBackdrop {
    PHLWINDOWREF window, dismissed;
    double progress = 0, from = 0, goal = 0;
    bool painted = false;
    Time::steady_tp began;
};
static OverviewBackdrop overviewBackdrop;

static PHLWINDOW overviewWindow() {
    for (const auto& w : Desktop::windowState()->windows())
        if (w->mapped() && !w->isHidden() && w->backend().pid() == ownerPid &&
            w->backend().metadata().appID == "dev.enzui.WorkspaceOverview" &&
            w->m_monitor == output && w->m_workspace == output->m_activeWorkspace && !remote(w))
            return w;
    return nullptr;
}

static void tickOverviewBackdrop() {
    auto& state = overviewBackdrop;
    state.painted = false;
    if (!ownerAlive() || !output->enabled()) {
        if (state.progress > 0) damage();
        state = {};
        return;
    }
    // The pinned switcher follows a desktop switch, so the scrim stays continuous across it and
    // lifts once the Shell dismisses the switcher, together with the switcher's own fade.
    const auto overview = overviewWindow();
    if (state.dismissed && state.dismissed.lock() != overview) state.dismissed.reset();
    const double goal = overview && !state.dismissed ? 1 : 0;
    const auto now = Time::steadyNow();
    if (goal != state.goal) {
        state.from = state.progress;
        state.goal = goal;
        state.began = now;
        if (overview) state.window = overview;
    }
    const auto before = state.progress;
    state.progress = windowMotion ? Enzui::sceneProgress(state.from, state.goal,
        std::chrono::duration<double>(now - state.began).count(), motionRate) : state.goal;
    if (state.progress != before || state.progress != state.goal) damage();
}

static int setOverviewBackdrop(lua_State* L) {
    if (lua_gettop(L) != 2 || !motionOwner(L) || !lua_isboolean(L, 2)) return result(L, false);
    auto& state = overviewBackdrop;
    const auto overview = overviewWindow();
    if (lua_toboolean(L, 2)) {
        if (state.dismissed.lock() == overview) state.dismissed.reset();
    } else if (overview) {
        state.dismissed = overview;
    }
    damage();
    return result(L, true);
}

static void paintOverviewBackdrop(eRenderStage stage) {
    auto& state = overviewBackdrop;
    if (state.painted || state.progress <= 0 || !ownerAlive() ||
        g_pHyprRenderer->m_renderData.pMonitor != output || g_pHyprRenderer->m_bRenderingSnapshot || redirect)
        return;
    if (!workspaceFullscreenPainted && output->m_activeWorkspace &&
        Fullscreen::controller()->hasFullscreen(output->m_activeWorkspace)) return;
    if (stage != RENDER_POST_WINDOWS && !(stage == RENDER_PRE_WINDOW &&
        g_pHyprRenderer->m_renderData.currentWindow == state.window)) return;
    // The scrim covers the wallpaper behind an Islands bar and leaves the Frame's reserved chrome
    // visible.
    auto box = barRegions.enabled ? output->logicalBox() : output->logicalBoxMinusReserved();
    box.translate(-output->logicalBox().pos());
    box.scale(output->m_scale);
    CRectPassElement::SRectData data;
    data.box = box.round();
    data.color = CHyprColor(0, 0, 0, 0.55 * state.progress);
    g_pHyprRenderer->addPassElement(makeUnique<CRectPassElement>(data));
    state.painted = true;
}
