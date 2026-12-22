#pragma once
#include <algorithm>
#include <cmath>

namespace Enzui {
inline double panelDimProgress(double from, double goal, double seconds) {
    const auto t = std::clamp(seconds / 0.100, 0.0, 1.0);
    if (t == 1) return goal;
    const auto remaining = 1 - t;
    return from + (goal - from) * (1 - remaining * remaining * remaining);
}
// A spring this close to its goal is less than a pixel away.
inline constexpr double springRest = 0.001, springRestVelocity = 0.05;
// The desktop-move spring. A reversal keeps its speed. The damping ratio
// arrives without a slow tail and overshoots by about 0.06% of the distance.
inline bool settle(double &value, double &velocity, double goal, double frequency, double seconds) {
    constexpr double ratio = 0.92;
    const auto damping = ratio * frequency;
    const auto rate = frequency * std::sqrt(1 - ratio * ratio);
    const auto distance = value - goal;
    const auto decay = std::exp(-damping * seconds);
    const auto sine = std::sin(rate * seconds), cosine = std::cos(rate * seconds);
    value = goal + decay * (distance * cosine + (velocity + damping * distance) / rate * sine);
    velocity = decay * (velocity * cosine - (damping * velocity + frequency * frequency * distance) / rate * sine);
    if (std::abs(value - goal) > springRest || std::abs(velocity) > springRestVelocity)
        return false;
    value = goal;
    velocity = 0;
    return true;
}
inline double railOffset(double width, double frame, double progress) {
    return width - frame - std::round((width - frame) * std::clamp(progress, 0.0, 1.0));
}
inline double sceneTravelSeconds(double from, double goal, double rate = 100.0) {
    const auto factor = std::isfinite(rate) && rate >= 25 && rate <= 200 ? 100.0 / rate : 1.0;
    return std::max(0.060, (goal > from ? 0.180 : 0.140) * std::abs(goal - from)) * factor;
}
inline double iconTravelSeconds(double from, double goal, double rate = 100.0) {
    const auto factor = std::isfinite(rate) && rate >= 25 && rate <= 200 ? 100.0 / rate : 1.0;
    return std::max(0.090, (goal > from ? 0.300 : 0.260) * std::abs(goal - from)) * factor;
}
inline double iconProgress(double from, double goal, double seconds, double rate = 100.0) {
    const auto t = std::clamp(seconds / iconTravelSeconds(from, goal, rate), 0.0, 1.0);
    const auto eased = goal > from ? 1 - std::pow(1 - t, 3) : t * t * (3 - 2 * t);
    return from + (goal - from) * eased;
}
inline double pocketTravelSeconds(double from, double goal, double rate = 100.0) {
    const auto distance = std::min(1.0, std::abs(goal - from) / 0.36);
    return goal > from ? sceneTravelSeconds(0, distance, rate)
                       : sceneTravelSeconds(distance, 0, rate);
}
inline double pocketProgress(double from, double goal, double seconds, double rate = 100.0) {
    const auto t = std::clamp(seconds / pocketTravelSeconds(from, goal, rate), 0.0, 1.0);
    if (t == 1.0)
        return goal;
    const auto remaining = 1.0 - t;
    return from + (goal - from) * (1.0 - remaining * remaining * remaining);
}
inline double restoreTravelSeconds(double from, double rate = 100.0) {
    const auto factor = std::isfinite(rate) && rate >= 25 && rate <= 200 ? 100.0 / rate : 1.0;
    return std::max(0.060, 0.240 * (1.0 - std::clamp(from, 0.0, 1.0))) * factor;
}
inline double restoreProgress(double from, double seconds, double rate = 100.0) {
    const auto t = std::clamp(seconds / restoreTravelSeconds(from, rate), 0.0, 1.0);
    const auto remaining = 1.0 - t;
    return from + (1.0 - from) * (1.0 - remaining * remaining * remaining);
}
inline double sceneProgress(double from, double goal, double seconds, double rate = 100.0) {
    const auto t = std::clamp(seconds / sceneTravelSeconds(from, goal, rate), 0.0, 1.0);
    const auto remaining = 1.0 - t;
    return from + (goal - from) * (1.0 - remaining * remaining * remaining);
}
}
