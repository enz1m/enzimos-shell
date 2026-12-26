// Feed the compositor's own workspace gesture until the release reaches
// its endpoint. This keeps focus, workspace creation and edge rules native.
static auto nativeSwipe() {
    static auto slot = static_cast<decltype(g_pUnifiedWorkspaceSwipe)*>(dlsym(RTLD_DEFAULT, "g_pUnifiedWorkspaceSwipe"));
    return slot && *slot ? slot->get() : nullptr;
}

static struct {
    PHLMONITORREF monitor;
    PHLWORKSPACEREF origin;
    WorkspaceSwipe motion;
    WorkspaceSwipe::Release release;
    std::chrono::steady_clock::time_point start;
    wl_event_source* timer = nullptr;
    double distance = 0;
} swipe;

static void finishSwipe(double target = 0) {
    if (swipe.timer)
        wl_event_source_remove(swipe.timer);
    const auto monitor = swipe.monitor.lock();
    const auto origin = swipe.origin.lock();
    const auto distance = swipe.distance;
    swipe = {};
    auto* native = nativeSwipe();
    if (!distance || !native || !native->isGestureInProgress())
        return;
    if (monitor && origin && monitor->m_activeWorkspace == origin)
        native->update(distance * target);
    else if (monitor && origin)
        native->update(0);
    native->end();
}

static bool swipeValid() {
    static auto lock = static_cast<decltype(g_pSessionLockManager)*>(dlsym(RTLD_DEFAULT, "g_pSessionLockManager"));
    const auto monitor = swipe.monitor.lock();
    return lock && *lock && !(*lock)->isSessionLocked() && monitor && monitor->enabled() &&
        monitor == Desktop::focusState()->monitor() && monitor->m_activeWorkspace == swipe.origin &&
        nativeSwipe() && nativeSwipe()->isGestureInProgress();
}

static int settleSwipe(void*) {
    if (!swipeValid()) {
        finishSwipe();
        return 0;
    }
    const double seconds = std::chrono::duration<double>(std::chrono::steady_clock::now() - swipe.start).count();
    const double position = swipe.release.sample(seconds);
    if (position == swipe.release.target)
        finishSwipe(position);
    else {
        nativeSwipe()->update(position * swipe.distance);
        swipe.motion.position = position;
        wl_event_source_timer_update(swipe.timer, 8);
    }
    return 0;
}

static int workspaceSwipe(lua_State* L) {
    const std::string_view phase = luaL_checkstring(L, 1);
    auto* native = nativeSwipe();
    if (!native)
        return 0;
    if (phase == "cancel") {
        finishSwipe();
        return 0;
    }
    const auto now = static_cast<uint32_t>(luaL_checkinteger(L, 2));
    if (phase == "begin") {
        if (swipe.timer && swipeValid()) {
            // Catch the moving page at the last displayed position.
            wl_event_source_remove(swipe.timer);
            swipe.timer = nullptr;
            swipe.motion.speed = 0;
            swipe.motion.last = now;
            return 0;
        }
        finishSwipe();
        const auto monitor = Desktop::focusState()->monitor();
        static auto lock = static_cast<decltype(g_pSessionLockManager)*>(dlsym(RTLD_DEFAULT, "g_pSessionLockManager"));
        if (!monitor || !monitor->m_activeWorkspace || !lock || !*lock || (*lock)->isSessionLocked() || native->isGestureInProgress())
            return 0;
        static auto distance = CConfigValue<Config::INTEGER>("gestures:workspace_swipe_distance");
        swipe.distance = std::max<double>(1, *distance);
        swipe.monitor = monitor;
        swipe.origin = monitor->m_activeWorkspace;
        swipe.motion.last = now;
        native->begin();
    } else if (!swipeValid()) {
        finishSwipe();
    } else if (phase == "move") {
        static auto invert = CConfigValue<Config::INTEGER>("gestures:workspace_swipe_invert");
        const auto monitor = swipe.monitor.lock();
        const double dx = luaL_checknumber(L, 3) * (*invert ? -1 : 1);
        swipe.motion.move(dx / std::max(1., monitor->m_size.x), now);
        native->update(std::clamp(swipe.motion.position, -.9998, .9998) * swipe.distance);
        // Respect the native direction lock and first/last desktop limits.
        if (monitor->m_activeWorkspace->m_renderOffset->value().x == 0) {
            swipe.motion.position = 0;
            swipe.motion.speed = 0;
        }
    } else if (phase == "end") {
        static auto animations = CConfigValue<Config::INTEGER>("animations:enabled");
        static auto compositor = static_cast<decltype(g_pCompositor)*>(dlsym(RTLD_DEFAULT, "g_pCompositor"));
        swipe.release = swipe.motion.release(now, lua_toboolean(L, 3));
        if (*animations && swipe.release.from != swipe.release.target && compositor && *compositor)
            swipe.timer = wl_event_loop_add_timer((*compositor)->m_wlEventLoop, settleSwipe, nullptr);
        if (!swipe.timer)
            finishSwipe(swipe.release.target);
        else {
            swipe.start = std::chrono::steady_clock::now();
            wl_event_source_timer_update(swipe.timer, 8);
        }
    }
    return 0;
}
