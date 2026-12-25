// The pane's edge handle and corner grip, held by a finger.
struct ChromeTouch {
    int32_t id = 0;
    PHLMONITORREF monitor;
    Vector2D start;
    bool resize = false, dragging = false;
};
static std::optional<ChromeTouch> chromeTouch;
static CHyprSignalListener touchDownListener, touchMotionListener, touchUpListener, touchCancelListener, penTipListener, penProximityListener;
enum class ChromePart { Handle, Grip };

// A finger gets extra room, but only outside the pane, so the app loses no touch.
static std::optional<ChromePart> touchedChrome(const Vector2D& point) {
    static constexpr double TOUCH_MARGIN = 16;
    const auto tab = detachTab(), grip = resizeGrip();
    if (tab.w <= 0)
        return {};
    static auto lock = static_cast<decltype(g_pSessionLockManager)*>(dlsym(RTLD_DEFAULT, "g_pSessionLockManager"));
    if (!lock || !*lock || (*lock)->isSessionLocked())
        return {};
    const bool outside = !app->geometricBox(Desktop::View::IGeometric::GEOMETRIC_CURRENT).containsPoint(point);
    const auto hit = [&](const CBox& box) { return box.w > 0 && box.copy().expand(outside ? TOUCH_MARGIN : 0).containsPoint(point); };
    const auto part = hit(grip) ? std::optional{ChromePart::Grip} : hit(tab) ? std::optional{ChromePart::Handle} : std::nullopt;
    if (!part)
        return {};
    // Popups, panels and the rail keep their touches.
    const auto top = Desktop::viewState()->hitTest().windowAt(point, Desktop::View::RESERVED_EXTENTS | Desktop::View::INPUT_EXTENTS | Desktop::View::ALLOW_FLOATING);
    if (top == app ? app->hasPopupAt(point) : !outside || (top && top != backing && top->backend().pid() == ownerPid))
        return {};
    return part;
}
static int touchHandle(lua_State* L) {
    if (lua_gettop(L) != 2 || !lua_isnumber(L, 1) || !lua_isnumber(L, 2)) { lua_pushnil(L); return 1; }
    const auto part = touchedChrome({lua_tonumber(L, 1), lua_tonumber(L, 2)});
    if (part) lua_pushstring(L, *part == ChromePart::Grip ? "grip" : "handle");
    else lua_pushnil(L);
    return 1;
}
static void damageChrome() {
    for (const auto& box : {detachTab(), resizeGrip()})
        if (box.w > 0)
            g_pHyprRenderer->damageBox(box.copy().expand(2));
}
static std::optional<Layout::eRectCorner> chromeCorner(bool resize) {
    if (!resize) return {};
    return right ? Layout::CORNER_BOTTOMLEFT : Layout::CORNER_BOTTOMRIGHT;
}
static bool endChromeTouch(int32_t id) {
    if (!chromeTouch || chromeTouch->id != id)
        return false;
    const bool dragging = chromeTouch->dragging && draggingApp();
    chromeTouch.reset();
    if (dragging)
        g_layoutManager->endDragTarget();
    damageChrome();
    return true;
}
// Like a mouse button, the pen tip holds the drag that the cursor moves.
static bool holdChrome(const Vector2D& point) {
    const bool resize = resizeGrip().containsPoint(point);
    if (g_layoutManager->dragController()->target() || (!resize && !detachTab().containsPoint(point)))
        return false;
    g_layoutManager->beginDragTarget(app->layoutTarget(), resize ? MBIND_RESIZE : MBIND_MOVE, chromeCorner(resize), true);
    chromeHeld = bool(g_layoutManager->dragController()->target());
    if (chromeHeld)
        updateChromeCursor();
    return chromeHeld;
}
static bool releaseChrome() {
    if (!chromeHeld)
        return false;
    chromeHeld = false;
    g_layoutManager->endDragTarget();
    updateChromeCursor();
    return true;
}
struct AssistantSwipe {
    int32_t id;
    Vector2D start;
    WP<ITouch> device;
    bool claimed = false;
};
static std::optional<AssistantSwipe> assistantSwipe;
static std::string assistantOutput;
static bool assistantRight = false;
static CHyprSignalListener swipeCancel;

static int assistantEdge(lua_State* L) {
    const auto name = lua_isstring(L, 1) ? lua_tostring(L, 1) : "";
    const bool right = lua_toboolean(L, 2);
    if (assistantSwipe && !assistantSwipe->claimed && (assistantOutput != name || assistantRight != right))
        assistantSwipe.reset();
    assistantOutput = name;
    assistantRight = right;
    return 0;
}

// The hidden button keeps its window, with an empty input region.
static bool assistantShowing() {
    return std::ranges::any_of(Desktop::windowState()->windows(), [](const auto& w) {
        if (!w->mapped() || w->isHidden() || w->backend().pid() != ownerPid)
            return false;
        const auto& name = w->backend().metadata().appID;
        const auto surface = w->backend().surface();
        return name == "dev.enzim.AssistantPanel" || (name == "dev.enzim.AssistantTrigger" && surface &&
            !surface->m_current.inputIsInfinite && !surface->m_current.input.empty());
    });
}

static bool assistantAvailable() {
    static auto lock = static_cast<decltype(g_pSessionLockManager)*>(dlsym(RTLD_DEFAULT, "g_pSessionLockManager"));
    static auto data = static_cast<decltype(PROTO::data)*>(dlsym(RTLD_DEFAULT, "_ZN10NProtocols4dataE"));
    return output && output->m_name == assistantOutput && ownerAlive() && lock && *lock && !(*lock)->isSessionLocked() &&
           !fullscreenOnOutput() && !assistantShowing() && !g_layoutManager->dragController()->target() && !(data && *data && (*data)->dndActive());
}

static void startAssistantSwipe(const ITouch::SDownEvent& event, Vector2D point) {
    const auto local = point - output->m_position;
    const auto edge = assistantRight ? output->m_size.x - local.x : local.x;
    if (edge > 16 || local.y < std::max<double>(16.0, output->m_reservedArea.top()) ||
        output->m_size.y - local.y < std::max<double>(16.0, output->m_reservedArea.bottom()) ||
        !g_pInputManager->m_heldTouches.empty() || chromeTouch || railPoint(point) || !assistantAvailable())
        return;
    assistantSwipe = {event.touchID, point, event.device};
    swipeCancel = event.device->m_touchEvents.cancel.listen([](const auto&) { assistantSwipe.reset(); });
}

static bool moveAssistantSwipe(const ITouch::SMotionEvent& event) {
    if (!assistantSwipe || assistantSwipe->id != event.touchID)
        return false;
    auto& contact = *assistantSwipe;
    if (contact.claimed)
        return true;
    const auto device = contact.device.lock();
    const auto& held = g_pInputManager->m_heldTouches;
    const auto& focus = g_pInputManager->m_touchData;
    // Wallpaper has no input surface. A client cancellation ends all its contacts.
    const bool client = !held.empty();
    const bool protectedTouch = client && (held.size() != 1 || !held.contains({device.get(), contact.id}) ||
        (focus.touchFocusWindow && focus.touchFocusWindow->backend().pid() == ownerPid) ||
        (focus.touchFocusLS && focus.touchFocusLS->m_layer >= ZWLR_LAYER_SHELL_V1_LAYER_TOP));
    if (!device || !assistantAvailable() || (nativeSwipe() && nativeSwipe()->isGestureInProgress()) ||
        CHyprTitleBarDecoration::ownsContact({device.get(), contact.id}) || protectedTouch) {
        assistantSwipe.reset();
        return false;
    }
    const auto delta = output->m_position + event.pos * output->m_size - contact.start;
    const auto inward = assistantRight ? -delta.x : delta.x;
    if (std::abs(delta.y) > std::max(8.0, inward) || inward < -8) {
        assistantSwipe.reset();
        return false;
    }
    if (inward < 40)
        return false;
    contact.claimed = true;
    if (client)
        g_pInputManager->onTouchCancel({event.timeMs, event.touchID}, device);
    IPC::Socket2::sock()->postEvent({.event = "custom", .data = "enzui-edge:assistant:tap"});
    return true;
}

static void listenChromeTouch() {
    auto& touch = Event::bus()->m_events.input.touch;
    touchDownListener = touch.down.listen([](const ITouch::SDownEvent& event, Event::SCallbackInfo& info) {
        const bool another = assistantSwipe && assistantSwipe->device && assistantSwipe->id != event.touchID;
        if (assistantSwipe && (!assistantSwipe->claimed || !another))
            assistantSwipe.reset();
        if (info.cancelled || !output || g_layoutManager->dragController()->target())
            return;
        const auto named = State::monitorState()->query().name(event.device->m_boundOutput).run();
        const auto monitor = named ? named : Desktop::focusState()->monitor();
        if (monitor != output)
            return;
        const auto point = monitor->m_position + event.pos * monitor->m_size;
        const auto part = touchedChrome(point);
        if (!part) {
            if (!another)
                startAssistantSwipe(event, point);
            return;
        }
        chromeTouch = {event.touchID, monitor, point, *part == ChromePart::Grip, false};
        info.cancelled = true;
        damageChrome();
    });
    touchMotionListener = touch.motion.listen([](const ITouch::SMotionEvent& event, Event::SCallbackInfo& info) {
        if (!info.cancelled && moveAssistantSwipe(event)) {
            info.cancelled = true;
            return;
        }
        if (!chromeTouch || chromeTouch->id != event.touchID)
            return;
        info.cancelled = true;
        const auto monitor = chromeTouch->monitor.lock();
        if (!monitor)
            return;
        const auto point = monitor->m_position + event.pos * monitor->m_size;
        const auto& drag = g_layoutManager->dragController();
        if (!chromeTouch->dragging) {
            if (chromeTouch->start.distance(point) <= 8 || detachTab().w <= 0 || drag->target())
                return;
            chromeTouch->dragging = true;
            drag->dragBegin(app->layoutTarget(), chromeTouch->resize ? MBIND_RESIZE : MBIND_MOVE, chromeCorner(chromeTouch->resize), true, chromeTouch->start);
        }
        if (draggingApp())
            drag->mouseMove(point);
    });
    touchUpListener = touch.up.listen([](const ITouch::SUpEvent& event, Event::SCallbackInfo& info) {
        if (assistantSwipe && assistantSwipe->id == event.touchID) {
            info.cancelled |= assistantSwipe->claimed;
            assistantSwipe.reset();
        }
        if (endChromeTouch(event.touchID)) info.cancelled = true;
    });
    touchCancelListener = touch.cancel.listen([](const ITouch::SCancelEvent& event, Event::SCallbackInfo& info) {
        if (endChromeTouch(event.touchID)) info.cancelled = true;
    });
    auto& tablet = Event::bus()->m_events.input.tablet;
    penTipListener = tablet.tip.listen([](const CTablet::STipEvent& event, Event::SCallbackInfo& info) {
        if (!info.cancelled && (event.in ? holdChrome(g_pInputManager->getMouseCoordsInternal()) : releaseChrome()))
            info.cancelled = true;
    });
    penProximityListener = tablet.proximity.listen([](const CTablet::SProximityEvent& event, Event::SCallbackInfo&) {
        if (!event.in) releaseChrome();
    });
}
static void forgetChromeTouch() {
    swipeCancel.reset();
    assistantSwipe.reset();
    assistantOutput.clear();
    for (auto* listener : {&touchDownListener, &touchMotionListener, &touchUpListener, &touchCancelListener, &penTipListener, &penProximityListener})
        listener->reset();
    chromeTouch.reset();
}
