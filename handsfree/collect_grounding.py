#!/usr/bin/python3
"""Collect screen frames with ground-truth element boxes, for measuring a model's visual grounding.

Started by the Shell in place of the hands-free agent (same body channel and lease). For each app it
opens the app, captures the screen at full resolution and records the accessibility boxes of named,
clickable elements in that window, converted to image pixels. Output: OUT/NNN.jpg and OUT/items.jsonl
(OUT is $XDG_STATE_HOME/enzimos-handsfree/grounding/<time>). It exits when done.
"""
import importlib.util
import json
import os
import random
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("handsfree_agent", HERE / "handsfree_agent.py")
H = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(H)

APPS = ["Calculator", "Text", "Settings", "Files", "Calendar", "Clock", "Weather", "enzim Browser"]
ROLES = {"push button", "toggle button", "button", "link", "menu item", "page tab", "list item", "check box",
         "radio button", "entry", "combo box", "table cell", "tree item"}


class Quiet:
    def write(self, *a, **k):
        pass


def main():
    body = H.Body()
    screen = H.Screen(body)
    out = H.STATE / "grounding" / time.strftime("%Y%m%d-%H%M%S")
    out.mkdir(parents=True, exist_ok=True)
    os.chmod(out, 0o700)
    body.status("starting", "Collecting grounding frames", "Recording for diagnostics")
    H.enable_accessibility(Quiet())
    body.call("lease", timeout=90)
    apps = body.call("apps")
    rng = random.Random(7)
    items = open(out / "items.jsonl", "w")
    n = 0
    for want in APPS:
        name = next((a for a in apps if a.lower() == want.lower()), None) or \
            next((a for a in apps if want.lower() in a.lower()), None)
        if not name:
            continue
        body.status("working", f"Opening {name}", "Recording for diagnostics")
        try:
            body.call("open", app=name)
        except H.BodyError:
            continue
        time.sleep(4)
        screen.layout()
        window = screen.focused()
        if window is None:
            continue
        screen.tree(window, limit=300)
        image, meta = screen.capture(scale=1.0)
        n += 1
        frame = out / f"{n:03d}.jpg"
        image.convert("RGB").save(frame, quality=90)
        lw, lh = screen.logical_size()
        sx, sy = image.width / lw, image.height / lh
        mx, my = screen.monitor["x"], screen.monitor["y"]
        candidates = []
        seen = set()
        for e in screen.elements.values():
            label = (e["name"] or "").strip()
            if not label or e["box"] is None or e["role"] not in ROLES or label.lower() in seen or len(label) > 40:
                continue
            bx, by, bw, bh = e["box"]
            if bw < 8 or bh < 8 or bw > lw * 0.6:
                continue
            seen.add(label.lower())
            candidates.append({"frame": frame.name, "app": name, "window": window.get("title"), "name": label,
                               "window_box": [round((window["at"][0] - mx) * sx), round((window["at"][1] - my) * sy),
                                              round((window["at"][0] - mx + window["size"][0]) * sx),
                                              round((window["at"][1] - my + window["size"][1]) * sy)],
                               "role": e["role"],
                               "box": [round((bx - mx) * sx), round((by - my) * sy), round((bx - mx + bw) * sx),
                                       round((by - my + bh) * sy)],
                               "image": [image.width, image.height]})
        for c in rng.sample(candidates, min(6, len(candidates))):
            items.write(json.dumps(c, ensure_ascii=False) + "\n")
        items.flush()
    items.close()
    body.status("done", f"Collected {n} frames", str(out))
    time.sleep(2)


if __name__ == "__main__":
    main()
