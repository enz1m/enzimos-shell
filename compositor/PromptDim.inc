// A prompt dims what was drawn before it. Drawn after the frame, the docks and the Assistant,
// it dims all of them once.
static bool dimsDesktop(const PHLWINDOW& w) {
    return w && w->mapped() && w->isFloating() && (w->m_state & Desktop::View::WINDOW_STATE_PINNED) &&
           w->m_ruleApplicator->dimAround().valueOrDefault();
}
static bool promptOnOutput() {
    return std::ranges::any_of(Desktop::windowState()->windows(),
        [](const auto& w) { return dimsDesktop(w) && !w->isHidden() && w->m_monitor == output; });
}
// The compositor draws the planes it knows. The scene draws this one itself.
constexpr auto promptPlane = static_cast<Desktop::eFadeoutPlane>(0xE0);
class PromptFadeout final : public Desktop::IFadeout {
    SP<Desktop::IFadeout> closing;

  public:
    PromptFadeout(SP<Desktop::IFadeout> fadeout) : closing(std::move(fadeout)) { m_framebuffer = closing->framebuffer(); }
    PHLMONITORREF monitor() const override { return closing->monitor(); }
    Desktop::eFadeoutPlane plane() const override { return promptPlane; }
    int zIndex() const override { return closing->zIndex(); }
    CBox renderBox() const override { return closing->renderBox(); }
    float alpha() const override { return closing->alpha(); }
    bool done() const override { return closing->done(); }
    Desktop::SFadeoutRenderEffects effects() const override { return closing->effects(); }
};
static void liftPromptFadeouts() {
    const auto liftable = [](const auto& fadeout) {
        return fadeout && (fadeout->plane() == Desktop::FADEOUT_PLANE_WINDOW_FLOATING ||
                           fadeout->plane() == Desktop::FADEOUT_PLANE_WINDOW_OVER_FULLSCREEN) &&
               fadeout->effects().dimAroundAlpha > 0;
    };
    auto& state = Desktop::fadingOutState();
    if (std::ranges::none_of(state->fadeouts(), liftable)) return;
    const auto fadeouts = state->fadeouts();
    state->clear();
    for (const auto& fadeout : fadeouts)
        state->add(liftable(fadeout) ? SP<Desktop::IFadeout>(makeShared<PromptFadeout>(fadeout)) : fadeout);
}
static void dropPromptFadeouts() {
    auto& state = Desktop::fadingOutState();
    const auto fadeouts = state->fadeouts();
    state->clear();
    for (const auto& fadeout : fadeouts)
        if (fadeout && fadeout->plane() != promptPlane) state->add(fadeout);
}
