static PHLWINDOWREF dismissedOverview;

static PHLWINDOW overviewWindow() {
    for (const auto& w : Desktop::windowState()->windows())
        if (w->mapped() && !w->isHidden() && w->backend().pid() == ownerPid &&
            w->backend().metadata().appID == "dev.enzim.WorkspaceOverview" &&
            w->m_monitor == output && w->m_workspace == output->m_activeWorkspace && !remote(w))
            return w;
    return nullptr;
}

static int setOverviewBackdrop(lua_State* L) {
    if (lua_gettop(L) != 2 || !motionOwner(L) || !lua_isboolean(L, 2)) return result(L, false);
    const auto overview = overviewWindow();
    if (lua_toboolean(L, 2)) {
        if (dismissedOverview.lock() == overview) dismissedOverview.reset();
    } else if (overview) {
        dismissedOverview = overview;
    }
    damage();
    return result(L, true);
}
