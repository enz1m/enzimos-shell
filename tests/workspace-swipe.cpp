#include "../compositor/WorkspaceSwipe.hpp"
#include <cassert>

int main() {
    // Equal-speed motion sampled at 100 and 200 Hz makes the same decision.
    WorkspaceSwipe slow, fast, frequent;
    for (unsigned i = 1; i <= 10; ++i) {
        fast.move(.018, i * 10);
        slow.move(.018, i * 35);
    }
    for (unsigned i = 1; i <= 20; ++i)
        frequent.move(.009, i * 5);
    assert(std::abs(fast.speed - frequent.speed) < .00001);
    assert(fast.release(100, false).target == 1);
    assert(frequent.release(100, false).target == 1);
    assert(slow.release(350, false).target == 0);
    assert(fast.release(211, false).target == 0);
    assert(fast.release(100, true).target == 0);
    assert((WorkspaceSwipe{.039, 8}.release(0, false).target == 0));
    assert((WorkspaceSwipe{-.3, 0}.release(0, false).target == -1));
    assert((WorkspaceSwipe{-.299, 0}.release(0, false).target == 0));
    assert((WorkspaceSwipe{-.12, 4}.release(0, false).target == 0));
    assert((WorkspaceSwipe{-.12, -4, UINT32_MAX-5}.release(8, false).target == -1));
    for (const auto& release : {fast.release(100, false), slow.release(350, false),
                                WorkspaceSwipe{-.55, -2}.release(0, false), fast.release(100, true)}) {
        assert(std::abs(release.sample(0) - release.from) < 1e-10);
        const double slope = (release.sample(.000001) - release.sample(0)) / .000001;
        assert(std::abs(slope - release.velocity) < .001);
        for (int i = 0; i <= 500; ++i) {
            const auto x = release.sample(i / 1000.);
            assert(std::abs(x) <= 1 && x * release.from >= 0);
        }
        assert(release.sample(.5) == release.target);
    }
}
