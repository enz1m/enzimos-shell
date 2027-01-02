#include "src/plugins/PluginAPI.hpp"
#include "src/managers/input/InputManager.hpp"
#include "src/managers/ProtocolManager.hpp"
#include "src/protocols/LayerShell.hpp"
#include "src/protocols/core/DataDevice.hpp"
#include "src/desktop/state/FocusState.hpp"
#include "src/desktop/state/ViewState.hpp"
#include "src/desktop/state/WindowState.hpp"
#include "src/desktop/view/LayerSurface.hpp"
#include "src/desktop/view/window/Window.hpp"
#include "src/ipc/s2/S2.hpp"
#include "src/managers/SeatManager.hpp"
#include "src/managers/SessionLockManager.hpp"
#include "src/pointer/cursor/CursorShapeOverrideController.hpp"
#include "src/render/Renderer.hpp"
#include "src/layout/LayoutManager.hpp"
#include "src/layout/supplementary/DragController.hpp"
#include "src/devices/ITouch.hpp"
#include "src/devices/Tablet.hpp"
#include "src/output/Monitor.hpp"
#include "src/state/MonitorState.hpp"
#include <dlfcn.h>
#include <lua.hpp>
#include <stdexcept>

static HANDLE owner = nullptr;
static SP<Event::CEventBus::CCustomEvent> pointerEvent;
static SP<Event::CEventBus::CCustomEvent> edgePositionEvent;
static SP<Event::CEventBus::CCustomEvent> workspacePositionEvent;
static SP<Event::CEventBus::CCustomEvent> windowTouchEvent;
static CHyprSignalListener pointerListener;
static CHyprSignalListener motionListener;
static CHyprSignalListener penTipListener;
static CHyprSignalListener penProximityListener;
static CHyprSignalListener touchListener;
static CHyprSignalListener touchDragListener;
static CHyprSignalListener touchUpListener;
static CHyprSignalListener dragEndedListener;
static CHyprSignalListener workspaceListener;
static CHyprSignalListener reloadListener;
static PHLMONITORREF windowTouchMonitor;
static std::optional<int32_t> windowTouch;
static bool penDown = false;
static bool ready = false;
static unsigned long seen = 0;
static unsigned long failed = 0;

// Buttons of a Shell window that never takes the keyboard. A press on one stays here and is
// reported to the Shell; every other press reaches the window below.
struct PressArea {
    std::string name;
    CBox box;
};
static struct {
    pid_t pid = 0;
    std::string windowClass;
    CBox surface;
    std::vector<PressArea> buttons;
} pressSurface;
struct HeldPress {
    std::optional<uint32_t> button;
    std::optional<int32_t> touch;
    std::string name;
    Vector2D contact;
    PHLMONITORREF monitor;
};
static std::vector<HeldPress> heldPresses;
static std::optional<std::string> hoveredArea;
static decltype(g_pInputManager)* inputSlot = nullptr;
static decltype(g_pSessionLockManager)* lockSlot = nullptr;
static decltype(g_pSeatManager)* pointerSeat = nullptr;
static decltype(g_pHyprRenderer)* cursorRenderer = nullptr;
static decltype(Pointer::Cursor::overrideController)* cursorSlot = nullptr;
static constexpr uint32_t PEN = 0;
static constexpr uint32_t LEFT = 272;

static void reportPress(const std::string& event) {
    IPC::Socket2::sock()->postEvent({.event = "custom", .data = "enzui-press:" + event});
}

static PHLWINDOW pressWindow() {
    if (pressSurface.windowClass.empty() || !lockSlot || !*lockSlot || (*lockSlot)->isSessionLocked())
        return nullptr;
    for (const auto& window : Desktop::windowState()->windows()) {
        if (window->mapped() && window->acceptsInput() && window->backend().pid() == pressSurface.pid &&
            window->backend().metadata().appID == pressSurface.windowClass)
            return window;
    }
    return nullptr;
}

static bool coveredAt(const PHLWINDOW& window, const Vector2D& point) {
    const auto above = Desktop::viewState()->hitTest().windowAt(point, Desktop::View::ALLOW_FLOATING | Desktop::View::INPUT_EXTENTS);
    const auto& windows = Desktop::windowState()->windows();
    if (above && (above->m_state & Desktop::View::WINDOW_STATE_PINNED) && std::ranges::find(windows, above) > std::ranges::find(windows, window))
        return true;
    const auto monitor = State::monitorState()->query().vec(point).run();
    if (!monitor)
        return true;
    for (const auto layer : {ZWLR_LAYER_SHELL_V1_LAYER_OVERLAY, ZWLR_LAYER_SHELL_V1_LAYER_TOP}) {
        PHLLS found;
        Vector2D local;
        if (Desktop::viewState()->hitTest().layerSurfaceAt(point, &monitor->m_layerSurfaceLayers[layer], &local, &found))
            return true;
    }
    return false;
}

// The button's name, an empty name elsewhere on the surface, or nothing beside it.
static std::optional<std::string> pressAreaAt(const Vector2D& point) {
    const auto window = pressWindow();
    if (!window)
        return std::nullopt;
    const auto local = point - window->position(Desktop::View::IGeometric::GEOMETRIC_CURRENT);
    if (!pressSurface.surface.containsPoint(local) || coveredAt(window, point))
        return std::nullopt;
    for (const auto& area : pressSurface.buttons) {
        if (area.box.containsPoint(local))
            return area.name;
    }
    return "";
}

static void showButtonCursor(bool button, bool was) {
    if (!cursorSlot || !*cursorSlot || !cursorRenderer || !*cursorRenderer || !pointerSeat || !*pointerSeat)
        return;
    if (button) {
        (*cursorSlot)->setOverride("pointer", Pointer::Cursor::CURSOR_OVERRIDE_SPECIAL_ACTION);
        // Losing the last surface under the pointer resets the shape despite the override.
        (*cursorRenderer)->setCursorFromName("pointer");
    } else if (was) {
        (*cursorSlot)->unsetOverride(Pointer::Cursor::CURSOR_OVERRIDE_SPECIAL_ACTION);
        // Ending an override brings back the last client's shape even when no client is there.
        if (!(*pointerSeat)->m_state.pointerFocus)
            (*cursorRenderer)->setCursorFromName("left_ptr");
    }
}

static void hoverAt(const Vector2D& point, bool report = false) {
    const auto area = pressAreaAt(point);
    showButtonCursor(area && !area->empty(), hoveredArea && !hoveredArea->empty());
    if (!report && area == hoveredArea)
        return;
    hoveredArea = area;
    reportPress(area ? "over:" + *area : "out");
}

static bool holdPress(const Vector2D& point, std::optional<uint32_t> button, std::optional<int32_t> touch, const PHLMONITOR& monitor = nullptr) {
    if (button && *button != LEFT && *button != PEN)
        return false;
    const auto area = pressAreaAt(point);
    if (!area || (area->empty() && !touch))
        return false;
    std::erase_if(heldPresses, [&](const auto& held) { return held.button == button && held.touch == touch; });
    heldPresses.push_back({button, touch, *area, point, monitor});
    return true;
}

static bool moveTouch(int32_t touch, const Vector2D& position) {
    const auto held = std::ranges::find(heldPresses, std::optional{touch}, &HeldPress::touch);
    if (held == heldPresses.end())
        return false;
    if (const auto monitor = held->monitor.lock())
        held->contact = monitor->m_position + position * monitor->m_size;
    return true;
}

static bool releasePress(const std::optional<Vector2D>& point, std::optional<uint32_t> button, std::optional<int32_t> touch) {
    const auto held = std::ranges::find_if(heldPresses, [&](const auto& item) { return item.button == button && item.touch == touch; });
    if (held == heldPresses.end())
        return false;
    const auto name = held->name;
    const auto end = point.value_or(held->contact);
    heldPresses.erase(held);
    if (pressAreaAt(end) == name)
        reportPress((touch ? "tap:" : "click:") + name);
    return true;
}

static std::optional<CBox> boxFrom(lua_State* state, int index, int first) {
    double values[4];
    for (int i = 0; i < 4; ++i) {
        lua_rawgeti(state, index, first + i);
        values[i] = lua_isnumber(state, -1) ? lua_tonumber(state, -1) : NAN;
        lua_pop(state, 1);
        if (!std::isfinite(values[i]))
            return std::nullopt;
    }
    return CBox{values[0], values[1], values[2], values[3]};
}

// press_surface(pid, class, {x, y, w, h}, {{name, x, y, w, h}, ...}) in the window's own
// coordinates; without arguments no window has such buttons.
static int pressSurfaceSet(lua_State* state) {
    decltype(pressSurface) next;
    bool valid = lua_gettop(state) == 0;
    if (lua_gettop(state) == 4 && lua_isinteger(state, 1) && lua_type(state, 2) == LUA_TSTRING && lua_istable(state, 3) && lua_istable(state, 4)) {
        const auto surface = boxFrom(state, 3, 1);
        next.pid = lua_tointeger(state, 1);
        next.windowClass = lua_tostring(state, 2);
        valid = surface.has_value() && lua_rawlen(state, 4) <= 8;
        if (surface)
            next.surface = *surface;
        for (size_t i = 1; valid && i <= lua_rawlen(state, 4); ++i) {
            lua_rawgeti(state, 4, i);
            valid = lua_istable(state, -1);
            if (valid) {
                const auto box = boxFrom(state, lua_gettop(state), 2);
                lua_rawgeti(state, -1, 1);
                valid = box && lua_type(state, -1) == LUA_TSTRING;
                if (valid)
                    next.buttons.push_back({lua_tostring(state, -1), *box});
                lua_pop(state, 1);
            }
            lua_pop(state, 1);
        }
    }
    if (valid) {
        pressSurface = std::move(next);
        if (inputSlot && *inputSlot)
            hoverAt((*inputSlot)->getMouseCoordsInternal(), true);
    }
    lua_pushboolean(state, valid);
    return 1;
}

static int counters(lua_State* state) { lua_pushinteger(state, seen); lua_pushinteger(state, failed); return 2; }

// A pen moves the cursor, so its tip counts as the left button.
static void setPenDown(bool down) {
    if (penDown == down)
        return;
    penDown = down;
    (void)pointerEvent->emit({272, down ? 1 : 0});
}

static void endWindowTouch(const char* phase) {
    windowTouch.reset();
    (void)windowTouchEvent->emit({std::string{phase}, 0.0, 0.0});
}

static int version(lua_State* state) {
    lua_pushinteger(state, ready ? 1 : 0);
    return 1;
}

APICALL EXPORT std::string PLUGIN_API_VERSION() {
    return HYPRLAND_API_VERSION;
}

APICALL EXPORT PLUGIN_DESCRIPTION_INFO PLUGIN_INIT(HANDLE handle) {
    if (std::string_view(__hyprland_api_get_hash()) != __hyprland_api_get_client_hash())
        throw std::runtime_error("enzUI pointer event plugin does not match this compositor ABI");
    owner = handle;
    using CustomEvent = Event::CEventBus::CCustomEvent;
    pointerEvent = makeShared<CustomEvent>("enzui.pointer_button", std::vector<CustomEvent::eType>{CustomEvent::TYPE_INT, CustomEvent::TYPE_INT});
    edgePositionEvent = makeShared<CustomEvent>("enzui.edge_position",
        std::vector<CustomEvent::eType>{CustomEvent::TYPE_DOUBLE, CustomEvent::TYPE_DOUBLE, CustomEvent::TYPE_BOOL});
    workspacePositionEvent = makeShared<CustomEvent>("enzui.workspace_position",
        std::vector<CustomEvent::eType>{CustomEvent::TYPE_STRING, CustomEvent::TYPE_INT, CustomEvent::TYPE_INT, CustomEvent::TYPE_INT});
    windowTouchEvent = makeShared<CustomEvent>("enzui.window_touch",
        std::vector<CustomEvent::eType>{CustomEvent::TYPE_STRING, CustomEvent::TYPE_DOUBLE, CustomEvent::TYPE_DOUBLE});
    if (!HyprlandAPI::addEvent(owner, windowTouchEvent) || !HyprlandAPI::addEvent(owner, workspacePositionEvent) || !HyprlandAPI::addEvent(owner, pointerEvent) || !HyprlandAPI::addEvent(owner, edgePositionEvent) ||
        !HyprlandAPI::addLuaFunction(owner, "enzui_pointer_events", "version", version))
        throw std::runtime_error("Cannot register enzUI pointer event observer");
    HyprlandAPI::addLuaFunction(owner, "enzui_pointer_events", "workspace_position", version);
    HyprlandAPI::addLuaFunction(owner, "enzui_pointer_events", "counters", counters);
    HyprlandAPI::addLuaFunction(owner, "enzui_pointer_events", "press_surface", pressSurfaceSet);
    inputSlot = static_cast<decltype(inputSlot)>(dlsym(RTLD_DEFAULT, "g_pInputManager"));
    lockSlot = static_cast<decltype(lockSlot)>(dlsym(RTLD_DEFAULT, "g_pSessionLockManager"));
    pointerSeat = static_cast<decltype(pointerSeat)>(dlsym(RTLD_DEFAULT, "g_pSeatManager"));
    cursorRenderer = static_cast<decltype(cursorRenderer)>(dlsym(RTLD_DEFAULT, "g_pHyprRenderer"));
    cursorSlot = static_cast<decltype(cursorSlot)>(dlsym(RTLD_DEFAULT, "_ZN7Pointer6Cursor18overrideControllerE"));
    reloadListener = Event::bus()->m_events.config.reloaded.listen([] {
        // Lua listeners are recreated on reload while plugin-owned events survive.
        Event::bus()->m_events.pluginEventAdded.emit(workspacePositionEvent);
        Event::bus()->m_events.pluginEventAdded.emit(pointerEvent);
        Event::bus()->m_events.pluginEventAdded.emit(edgePositionEvent);
        Event::bus()->m_events.pluginEventAdded.emit(windowTouchEvent);
        ready = true;
    });
    pointerListener = Event::bus()->m_events.input.mouse.button.listen([](const IPointer::SButtonEvent& event, Event::SCallbackInfo& info) {
        ++seen;
        if (inputSlot && *inputSlot) {
            const auto point = (*inputSlot)->getMouseCoordsInternal();
            if (event.state ? holdPress(point, event.button, {}) : releasePress(point, event.button, {})) {
                info.cancelled = true;
                return;
            }
        }
        if (event.button == 272 || event.button == 273) {
            auto result = pointerEvent->emit({static_cast<int>(event.button), static_cast<int>(event.state)});
            if (!result) ++failed;
        }
    });
    penTipListener = Event::bus()->m_events.input.tablet.tip.listen([](const CTablet::STipEvent& event, Event::SCallbackInfo& info) {
        if (inputSlot && *inputSlot) {
            const auto point = (*inputSlot)->getMouseCoordsInternal();
            if (event.in ? holdPress(point, PEN, {}) : releasePress(point, PEN, {})) {
                info.cancelled = true;
                return;
            }
        }
        setPenDown(event.in);
    });
    penProximityListener = Event::bus()->m_events.input.tablet.proximity.listen([](const CTablet::SProximityEvent& event, const Event::SCallbackInfo&) {
        if (!event.in)
            setPenDown(false);
    });
    const auto input = static_cast<decltype(g_pInputManager)*>(dlsym(RTLD_DEFAULT, "g_pInputManager"));
    const auto layout = static_cast<decltype(g_layoutManager)*>(dlsym(RTLD_DEFAULT, "g_layoutManager"));
    const auto data = static_cast<decltype(PROTO::data)*>(dlsym(RTLD_DEFAULT, "_ZN10NProtocols4dataE"));
    if (!layout || !*layout)
        throw std::runtime_error("Cannot find the layout manager");
    motionListener = Event::bus()->m_events.input.mouse.move.listen([input](const Vector2D& position, const Event::SCallbackInfo& info) {
        // Touch focus runs pointer hit testing at the contact without moving the cursor.
        if (!info.cancelled && input && *input && position == (*input)->getMouseCoordsInternal().floor()) {
            (void)edgePositionEvent->emit({position.x, position.y, false});
            if (!pressSurface.windowClass.empty())
                hoverAt((*input)->getMouseCoordsInternal());
        }
    });
    touchListener = Event::bus()->m_events.input.touch.down.listen([layout](const ITouch::SDownEvent& event, Event::SCallbackInfo& info) {
        if (info.cancelled)
            return;
        auto monitor = State::monitorState()->query().name(event.device->m_boundOutput).run();
        if (!monitor)
            monitor = Desktop::focusState()->monitor();
        if (monitor) {
            const auto position = monitor->m_position + event.pos * monitor->m_size;
            if (holdPress(position, {}, event.touchID, monitor)) {
                info.cancelled = true;
                return;
            }
            (void)edgePositionEvent->emit({position.x, position.y, true});
            // A second finger must not take over a window that is being dragged.
            if (!windowTouch || !(*layout)->dragController()->target()) {
                windowTouch = event.touchID;
                windowTouchMonitor = monitor;
                (void)windowTouchEvent->emit({std::string{"down"}, position.x, position.y});
            }
        }
    });
    touchUpListener = Event::bus()->m_events.input.touch.up.listen([](const ITouch::SUpEvent& event, Event::SCallbackInfo& info) {
        if (releasePress(std::nullopt, {}, event.touchID)) {
            info.cancelled = true;
            return;
        }
        if (windowTouch == event.touchID)
            endWindowTouch("up");
    });
    // A drag that ends before its finger lifts was cancelled.
    dragEndedListener = (*layout)->dragController()->m_events.ended.listen([] {
        if (windowTouch)
            endWindowTouch("cancel");
    });
    touchDragListener = Event::bus()->m_events.input.touch.motion.listen([input, layout, data](const ITouch::SMotionEvent& event, Event::SCallbackInfo& info) {
        if (moveTouch(event.touchID, event.pos)) {
            info.cancelled = true;
            return;
        }
        if (const auto monitor = windowTouchMonitor.lock(); monitor && windowTouch == event.touchID && (*layout)->dragController()->target()) {
            const auto position = monitor->m_position + event.pos * monitor->m_size;
            (void)windowTouchEvent->emit({std::string{"motion"}, position.x, position.y});
        }
        if (!info.cancelled && input && *input && data && *data && (*data)->dndActive()) {
            const auto position = (*input)->m_touchData.lastTouchPos;
            (void)edgePositionEvent->emit({position.x, position.y, true});
        }
    });
    workspaceListener = Event::bus()->m_events.workspace.active.listen([input](PHLWORKSPACE) {
        // A desktop switch can leave keyboard focus assigned to a window on the old workspace.
        if (input && *input)
            (*input)->recheckIdleInhibitorStatus();
    });
    return {"enzui-pointer-events", "Passive pointer and edge events for the enzUI shell", "enzUI", "1"};
}

APICALL EXPORT void PLUGIN_EXIT() {
    if (hoveredArea && !hoveredArea->empty() && cursorSlot && *cursorSlot)
        (*cursorSlot)->unsetOverride(Pointer::Cursor::CURSOR_OVERRIDE_SPECIAL_ACTION);
    hoveredArea.reset();
    pressSurface = {};
    heldPresses.clear();
    pointerListener.reset();
    motionListener.reset();
    penTipListener.reset();
    penProximityListener.reset();
    touchListener.reset();
    touchDragListener.reset();
    touchUpListener.reset();
    dragEndedListener.reset();
    workspaceListener.reset();
    reloadListener.reset();
    ready = false;
    HyprlandAPI::removeEvent(owner, "enzui.pointer_button");
    HyprlandAPI::removeEvent(owner, "enzui.edge_position");
    HyprlandAPI::removeEvent(owner, "enzui.window_touch");
    HyprlandAPI::removeLuaFunction(owner, "enzui_pointer_events", "version");
    HyprlandAPI::removeLuaFunction(owner, "enzui_pointer_events", "workspace_position");
    HyprlandAPI::removeLuaFunction(owner, "enzui_pointer_events", "counters");
    HyprlandAPI::removeLuaFunction(owner, "enzui_pointer_events", "press_surface");
    HyprlandAPI::removeEvent(owner, "enzui.workspace_position");
    workspacePositionEvent.reset();
    pointerEvent.reset();
    edgePositionEvent.reset();
    windowTouchEvent.reset();
    windowTouchMonitor.reset();
    windowTouch.reset();
    penDown = false;
    owner = nullptr;
}
