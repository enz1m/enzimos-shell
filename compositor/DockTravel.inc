// Carries a minimized window into its dock icon and back out. A retained picture travels in
// both directions, so the window's own title bar and shadow move and fade as one.
struct DockTravel {
    PHLWINDOWREF window;
    PHLMONITORREF monitor;
    SP<Render::IFramebuffer> picture;
    CBox home, icon;
    double progress = 0, velocity = 0, goal = 0;
    Time::steady_tp last;

    double scale() const { return std::lerp(1.0, icon.w / home.w, progress); }
    CBox box() const {
        const auto center = home.middle() + (icon.middle() - home.middle()) * progress;
        const auto size = home.size() * scale();
        return {center - size / 2.0, size};
    }
    float alpha() const {
        const auto t = std::clamp((progress - 0.35) / 0.55, 0.0, 1.0);
        return 1 - t * t * (3 - 2 * t);
    }
    // Room for the window's shadow.
    CBox painted() const { return box().expand(64 * scale()); }
};
static std::vector<DockTravel> dockTravels;
static constexpr double dockTravelFrequency = 24;

static void showTraveller(const PHLWINDOW& w, bool shown) {
    w->presentation().alpha(Desktop::View::WINDOW_ALPHA_MOVE_FROM_WORKSPACE)->setValueAndWarp(shown ? 1.F : 0.F);
}
static void endDockTravel(DockTravel& travel) {
    if (const auto w = travel.window.lock(); w && travel.goal == 0) showTraveller(w, true);
    g_pHyprRenderer->damageBox(travel.painted());
}
static void clearDockTravels() {
    for (auto& travel : dockTravels) endDockTravel(travel);
    dockTravels.clear();
}
static void tickDockTravels(PHLMONITOR monitor) {
    if (dockTravels.empty()) return;
    const auto now = Time::steadyNow();
    std::erase_if(dockTravels, [&](DockTravel& travel) {
        if (travel.monitor != monitor) return !travel.monitor;
        const auto w = travel.window.lock();
        const bool returning = travel.goal == 0;
        if (returning && (!w || !w->mapped() || w->m_monitor != monitor || !w->m_workspace || !w->m_workspace->visible())) {
            endDockTravel(travel);
            return true;
        }
        // The picture replaces the compositor's own fades of the window.
        if (returning)
            showTraveller(w, false);
        else if (w)
            if (auto& fade = w->presentation().alpha(Desktop::View::WINDOW_ALPHA_MOVE_TO_WORKSPACE); fade->isBeingAnimated()) fade->warp();
        const auto before = travel.painted();
        const auto elapsed = std::clamp(std::chrono::duration<double>(now - travel.last).count(), 0.0, 0.05);
        travel.last = now;
        const bool done = Enzui::settle(travel.progress, travel.velocity, travel.goal, dockTravelFrequency * motionRate / 100.0, elapsed);
        g_pHyprRenderer->damageBox(before);
        if (done || (!returning && travel.alpha() <= 0)) {
            endDockTravel(travel);
            return true;
        }
        g_pHyprRenderer->damageBox(travel.painted());
        return false;
    });
}
static void paintDockTravels() {
    const auto monitor = g_pHyprRenderer->m_renderData.pMonitor.lock();
    for (const auto& travel : dockTravels) {
        if (travel.monitor != monitor || !travel.picture->getTexture()) continue;
        const auto s = travel.scale();
        const auto home = travel.home.pos() - monitor->m_position;
        const auto shown = travel.box().pos() - monitor->m_position;
        g_pHyprRenderer->addPassElement(makeUnique<CTexPassElement>(CTexPassElement::SRenderData{
            .tex = travel.picture->getTexture(),
            .box = {(shown - home * s) * monitor->m_scale, monitor->m_transformedSize * s},
            .a = travel.alpha()}));
    }
}
// Called just before a window is minimized and just after it returns.
static int dockTravel(lua_State* L) {
    const auto w = find(L);
    if (lua_gettop(L) != 6 || !lua_isboolean(L, 2)) return luaL_error(L, "Invalid dock travel");
    CBox icon;
    for (const auto& [index, field] : {std::pair{3, &icon.x}, {4, &icon.y}, {5, &icon.w}, {6, &icon.h}}) {
        if (!lua_isnumber(L, index) || !std::isfinite(lua_tonumber(L, index))) return luaL_error(L, "Invalid dock icon");
        *field = lua_tonumber(L, index);
    }
    const bool minimize = lua_toboolean(L, 2);
    const auto monitor = w ? w->m_monitor.lock() : nullptr;
    static auto enabled = CConfigValue<Config::INTEGER>("animations:enabled");
    if (!w || !w->mapped() || remote(w) || !monitor || !*enabled || !windowMotion || icon.w < 1 || icon.h < 1 ||
        !w->m_workspace || !w->m_workspace->visible())
        return result(L, false);
    const double goal = minimize ? 1 : 0;
    const auto current = std::ranges::find_if(dockTravels, [&](const DockTravel& t) { return t.window == w; });
    if (current != dockTravels.end()) {
        // Turned around midway: the same picture goes back from where it is, with its speed.
        if (minimize) showTraveller(w, true);
        current->goal = goal;
        g_pHyprRenderer->damageMonitor(monitor);
        return result(L, true);
    }
    DockTravel travel{.window = w, .monitor = monitor, .home = w->geometricBox(Desktop::View::IGeometric::GEOMETRIC_CURRENT),
                      .icon = icon, .progress = 1 - goal, .goal = goal, .last = Time::steadyNow()};
    if (travel.home.w < 1 || travel.home.h < 1) return result(L, false);
    // Fit the whole window inside the icon.
    travel.icon.w = std::min(icon.w, icon.h * travel.home.w / travel.home.h);
    travel.icon.h = travel.icon.w * travel.home.h / travel.home.w;
    travel.icon.x = icon.middle().x - travel.icon.w / 2;
    travel.icon.y = icon.middle().y - travel.icon.h / 2;
    if (!minimize) {
        showTraveller(w, true);
        w->presentation().alpha(Desktop::View::WINDOW_ALPHA_MOVE_TO_WORKSPACE)->warp();
    }
    travel.picture = g_pHyprRenderer->makeSnapshotFB(w);
    if (!travel.picture) return result(L, false);
    if (!minimize) showTraveller(w, false);
    dockTravels.push_back(std::move(travel));
    g_pHyprRenderer->damageMonitor(monitor);
    return result(L, true);
}
