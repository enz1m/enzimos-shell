namespace Pictures {
using Texture = SP<Render::ITexture>;
static constexpr int count = 6;
static wl_global* global = nullptr;
static std::unordered_set<wl_resource*> managers;
static std::map<std::string, std::vector<int>> orders;
static std::map<std::string, int> positions;

struct Set {
    WP<CWLSurfaceResource> layer;
    PHLMONITORREF monitor;
    std::array<Texture, count> pages;
    std::bitset<count> pending;
    int position = 0, workspace = 0;
    Texture previous;
    std::chrono::steady_clock::time_point began;
    bool sliding = false, missed = false;
};
static std::map<wl_resource*, Set> sets;

static void destroy(wl_client*, wl_resource* r) {
    wl_resource_destroy(r);
}

static void supply(wl_client*, wl_resource* r, uint32_t index, wl_resource* picture) {
    auto& set = sets.at(r);
    if (index >= count || !set.pending.test(index))
        return;
    set.pending.reset(index);
    const auto surface = CWLSurfaceResource::fromResource(picture);
    if (!surface || !surface->m_current.texture)
        return;
    set.pages[index] = surface->m_current.texture;
    if (auto monitor = set.monitor.lock())
        g_pHyprRenderer->damageMonitor(monitor);
}

static void getSet(wl_client* client, wl_resource*, uint32_t position, uint32_t id, wl_resource* layer) {
    auto* r = wl_resource_create(client, &enzui_wallpaper_set_v1_interface, 1, id);
    if (!r)
        return wl_client_post_no_memory(client);
    static const struct enzui_wallpaper_set_v1_interface impl = {supply, destroy};
    wl_resource_set_implementation(r, &impl, nullptr, [](wl_resource* resource) { sets.erase(resource); });
    auto& set = sets[r];
    const auto surface = CWLSurfaceResource::fromResource(layer);
    if (!surface || !surface->m_current.texture)
        return;
    set.layer = surface;
    set.position = position % 128;
    set.pages[set.position % count] = surface->m_current.texture;
    enzui_wallpaper_set_v1_send_ready(r);
}

static void init() {
    auto slot = static_cast<decltype(g_pCompositor)*>(dlsym(RTLD_DEFAULT, "g_pCompositor"));
    if (!slot || !*slot)
        return;
    global = wl_global_create((*slot)->m_wlDisplay, &enzui_wallpaper_manager_v1_interface, 1, nullptr,
        [](wl_client* client, void*, uint32_t, uint32_t id) {
            auto* r = wl_resource_create(client, &enzui_wallpaper_manager_v1_interface, 1, id);
            if (!r)
                return wl_client_post_no_memory(client);
            static const struct enzui_wallpaper_manager_v1_interface impl = {getSet, destroy};
            managers.insert(r);
            for (const auto& [name, position] : positions)
                enzui_wallpaper_manager_v1_send_position(r, name.c_str(), position);
            wl_resource_set_implementation(r, &impl, nullptr, [](wl_resource* resource) { managers.erase(resource); });
        });
}

static void stop() {
    while (!sets.empty())
        wl_resource_destroy(sets.begin()->first);
    while (!managers.empty())
        wl_resource_destroy(*managers.begin());
    if (global)
        wl_global_destroy(global);
    global = nullptr;
    orders.clear();
    positions.clear();
}

static int order(lua_State* L) {
    const std::string name = luaL_checkstring(L, 1);
    luaL_checktype(L, 2, LUA_TTABLE);
    std::vector<int> ids;
    for (int i = 1; i <= 128; ++i) {
        lua_rawgeti(L, 2, i);
        const int id = lua_tointeger(L, -1);
        lua_pop(L, 1);
        if (!id)
            break;
        ids.push_back(id);
    }
    const auto active = std::ranges::find(ids, luaL_checkinteger(L, 3));
    const int position = int(active - ids.begin());
    if (active != ids.end() && (!positions.contains(name) || positions[name] != position)) {
        positions[name] = position;
        for (auto* manager : managers)
            enzui_wallpaper_manager_v1_send_position(manager, name.c_str(), position);
    }
    if (orders[name] != ids) {
        orders[name] = std::move(ids);
        for (const auto& [_, set] : sets)
            if (auto monitor = set.monitor.lock(); monitor && monitor->m_name == name)
                g_pHyprRenderer->damageMonitor(monitor);
    }
    return 0;
}

static void paint(wl_resource* r, Set& set, PHLMONITOR monitor) {
    set.monitor = monitor;
    const auto active = monitor->m_activeWorkspace;
    const int id = active ? active->numberedID().value_or(0) : 0;
    const auto& ids = orders[monitor->m_name];
    const auto it = std::ranges::find(ids, id);
    const int target = it == ids.end() ? set.position : int(it - ids.begin());
    const int page = target % count;
    const int old = set.position % count;
    const auto now = Time::steadyNow();
    const auto size = monitor->m_transformedSize;
    const double offset = active ? std::round(active->m_renderOffset->value().x * monitor->m_scale) : 0;
    const auto draw = [&](const Texture& texture, double x, float opacity = 1.F) {
        g_pHyprRenderer->addPassElement(makeUnique<CTexPassElement>(CTexPassElement::SRenderData{
            .tex = texture, .box = {x, 0, size.x, size.y}, .a = opacity}));
    };
    const auto request = [&](int index) {
        if (!set.pages[index] && !set.pending.test(index)) {
            set.pending.set(index);
            enzui_wallpaper_set_v1_send_need(r, index);
        }
    };
    if (!set.pages[page]) {
        request(page);
        draw(set.pages[old], 0);
        set.missed = true;
        return;
    }
    if (target == set.position)
        set.missed = false;
    if (target != set.position) {
        set.previous = set.pages[old];
        // A completed swipe can change the active ID with both offsets already at zero.
        set.sliding = windowMotion && !set.missed && id != set.workspace && std::abs(target - set.position) == 1 &&
            (target - set.position) * offset >= 0;
        set.began = now;
        set.position = target;
        set.missed = false;
    }
    set.workspace = id;
    if (set.previous && set.sliding && offset != 0) {
        draw(set.previous, offset + (offset > 0 ? -size.x : size.x));
        draw(set.pages[page], offset);
        if (active && active->m_renderOffset->isBeingAnimated())
            g_pHyprRenderer->damageMonitor(monitor);
        return;
    }
    if (set.previous && !set.sliding) {
        const float progress = std::chrono::duration<float>(now - set.began).count() / (windowMotion ? .19F : .11F);
        if (progress < 1) {
            draw(set.previous, 0);
            draw(set.pages[page], 0, progress);
            g_pHyprRenderer->damageMonitor(monitor);
            return;
        }
    }
    set.previous.reset();
    if (windowMotion && swipe.monitor == monitor && offset != 0) {
        const int neighbour = (page + (offset < 0 ? 1 : count - 1)) % count;
        if (set.pages[neighbour]) {
            draw(set.pages[page], offset);
            draw(set.pages[neighbour], offset + (offset < 0 ? size.x : -size.x));
            return;
        }
    }
    draw(set.pages[page], 0);
    for (int i = 0; i < count; ++i) {
        if (i == page || (target > 0 && i == (page + count - 1) % count) || i == (page + 1) % count)
            request(i);
        else
            set.pages[i].reset();
    }
}

static bool render() {
    const auto monitor = g_pHyprRenderer->m_renderData.pMonitor.lock();
    if (!monitor || sets.empty())
        return false;
    Texture incoming;
    float opacity = 1;
    const auto& layers = monitor->m_layerSurfaceLayers[ZWLR_LAYER_SHELL_V1_LAYER_BACKGROUND];
    for (auto it = layers.rbegin(); it != layers.rend(); ++it) {
        auto layer = it->lock();
        if (!layer || !layer->mapped())
            continue;
        if (layer->m_namespace != "enzimos-wallpaper")
            return false;
        const auto resource = layer->m_layerSurface.lock();
        if (!resource)
            return false;
        for (auto& [r, set] : sets) {
            if (set.layer && set.layer == resource->m_surface) {
                paint(r, set, monitor);
                if (incoming)
                    g_pHyprRenderer->addPassElement(makeUnique<CTexPassElement>(CTexPassElement::SRenderData{
                        .tex = incoming, .box = {Vector2D{}, monitor->m_transformedSize}, .a = opacity}));
                if (monitor == output)
                    wallpaperPrevious.reset();
                return true;
            }
        }
        const auto surface = resource->m_surface.lock();
        const auto view = surface ? Desktop::View::CWLSurface::fromResource(surface) : nullptr;
        if (!view || view->m_alphaModifier >= 1.F || incoming)
            return false;
        // A replacement layer fades over the picture currently on this desktop.
        incoming = surface->m_current.texture;
        opacity = view->m_alphaModifier;
    }
    return false;
}
}
