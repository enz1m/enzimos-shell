#include "src/plugins/PluginAPI.hpp"
#include "src/managers/input/InputManager.hpp"
#include "src/managers/ProtocolManager.hpp"
#include "src/protocols/core/DataDevice.hpp"
#include "src/desktop/state/FocusState.hpp"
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
    reloadListener = Event::bus()->m_events.config.reloaded.listen([] {
        // Lua listeners are recreated on reload while plugin-owned events survive.
        Event::bus()->m_events.pluginEventAdded.emit(workspacePositionEvent);
        Event::bus()->m_events.pluginEventAdded.emit(pointerEvent);
        Event::bus()->m_events.pluginEventAdded.emit(edgePositionEvent);
        Event::bus()->m_events.pluginEventAdded.emit(windowTouchEvent);
        ready = true;
    });
    pointerListener = Event::bus()->m_events.input.mouse.button.listen([](const IPointer::SButtonEvent& event, const Event::SCallbackInfo&) {
        ++seen;
        if (event.button == 272 || event.button == 273) {
            auto result = pointerEvent->emit({static_cast<int>(event.button), static_cast<int>(event.state)});
            if (!result) ++failed;
        }
    });
    penTipListener = Event::bus()->m_events.input.tablet.tip.listen([](const CTablet::STipEvent& event, const Event::SCallbackInfo&) { setPenDown(event.in); });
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
        if (!info.cancelled && input && *input && position == (*input)->getMouseCoordsInternal().floor())
            (void)edgePositionEvent->emit({position.x, position.y, false});
    });
    touchListener = Event::bus()->m_events.input.touch.down.listen([layout](const ITouch::SDownEvent& event, const Event::SCallbackInfo& info) {
        if (info.cancelled)
            return;
        auto monitor = State::monitorState()->query().name(event.device->m_boundOutput).run();
        if (!monitor)
            monitor = Desktop::focusState()->monitor();
        if (monitor) {
            const auto position = monitor->m_position + event.pos * monitor->m_size;
            (void)edgePositionEvent->emit({position.x, position.y, true});
            // A second finger must not take over a window that is being dragged.
            if (!windowTouch || !(*layout)->dragController()->target()) {
                windowTouch = event.touchID;
                windowTouchMonitor = monitor;
                (void)windowTouchEvent->emit({std::string{"down"}, position.x, position.y});
            }
        }
    });
    touchUpListener = Event::bus()->m_events.input.touch.up.listen([](const ITouch::SUpEvent& event, const Event::SCallbackInfo&) {
        if (windowTouch == event.touchID)
            endWindowTouch("up");
    });
    // A drag that ends before its finger lifts was cancelled.
    dragEndedListener = (*layout)->dragController()->m_events.ended.listen([] {
        if (windowTouch)
            endWindowTouch("cancel");
    });
    touchDragListener = Event::bus()->m_events.input.touch.motion.listen([input, layout, data](const ITouch::SMotionEvent& event, const Event::SCallbackInfo& info) {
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
