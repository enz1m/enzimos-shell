#pragma once

#include <algorithm>
#include <cmath>
#include <cstdint>

// Distances are fractions of the logical output width, speeds are widths/s.
// Unlike delta per event this is independent of the touchpad's reporting rate.
struct WorkspaceSwipe {
    static constexpr double threshold = .30;
    double position = 0, speed = 0;
    uint32_t last = 0;

    void move(double delta, uint32_t now) {
        const auto dt = now - last;
        last = now;
        const double previous = position;
        position = std::clamp(previous + delta, -1., 1.);
        if (dt > 0) {
            const double seconds = dt / 1000.;
            speed += (1. - std::exp(-seconds / .040)) * ((position - previous) / seconds - speed);
        }
    }

    struct Release {
        double from, target, velocity;

        double sample(double seconds) const {
            // Critically damped spring with the measured initial derivative.
            // Limit the tail to less than half a pixel before snapping to rest.
            constexpr double omega = 26.;
            const double distance = from - target;
            const double remainder = (distance + (velocity + omega * distance) * seconds) * std::exp(-omega * seconds);
            const double value = std::clamp(target + remainder, from < 0 ? -1. : 0., from < 0 ? 0. : 1.);
            return seconds >= .45 || (seconds > .04 && std::abs(value - target) < .00015) ? target : value;
        }
    };

    Release release(uint32_t now, bool cancelled) const {
        // A pause before lifting cancels flick momentum. A reversal should
        // never force a commit on the strength of the earlier outward stroke.
        const auto idle = now - last;
        const double velocity = std::clamp(speed, -8., 8.) * std::clamp((100. - idle) / 75., 0., 1.);
        const double distance = std::abs(position);
        const bool flick = distance >= .06 && velocity * std::copysign(1., position) >= 1.2;
        const bool commit = !cancelled && (distance >= threshold || flick);
        return {position, commit ? std::copysign(1., position) : 0., velocity};
    }
};
