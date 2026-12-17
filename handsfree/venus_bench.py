#!/usr/bin/python3
"""Run the 44-task benchmark against the full-duplex hands-free session, by voice.

  venus_bench.py OUT.json [T01 T02 …]

Needs a running hands-free session (Venus brain) whose microphone is the virtual source fed by the sink
named in HF_TEST_SINK (default hf_test_sink). Each request, steering line and yes/no answer is spoken there
with espeak-ng, so the model hears audio as it would from a person. Setups and checks are bench.py's; the
result is built from the session's recording (venus-sessions/<time>/events.jsonl). Only actions the model
chose count: the keyword fallback must be off.
"""
import json
import os
import subprocess
import sys
import time
from pathlib import Path

import bench

SINK = os.environ.get("HF_TEST_SINK", "hf_test_sink")
SESSIONS = bench.HOME / ".local/state/enzimos-handsfree/venus-sessions"
ACTIVE = {"model_text", "force_delegate", "delegate", "model_action", "action", "result", "shown", "confirm_asked"}


def session_dir():
    return max(SESSIONS.iterdir(), key=lambda p: p.stat().st_mtime)


def events(folder, since_ms):
    out = []
    try:
        lines = (folder / "events.jsonl").read_text().splitlines()
    except OSError:
        return out
    for line in lines:
        try:
            e = json.loads(line)
        except ValueError:
            continue
        if e.get("wall", 0) * 1000 >= since_ms:
            out.append(e)
    return out


def say(text):
    """Speak into the virtual microphone; returns when the audio has played."""
    wav = Path("/var/tmp/handsfree/venus-bench-say.wav")
    subprocess.run(["espeak-ng", "-v", "en-us", "-s", "145", "-w", str(wav), text], check=True)
    subprocess.run(["paplay", f"--device={SINK}", str(wav)], check=True)


def run(task):
    folder = session_dir()
    bench.latest_session = lambda: folder  # image checks read the final frame from this recording
    since = int(time.time() * 1000)
    started = time.monotonic()
    lines = list(task["say"])
    say(lines.pop(0)[1])
    spoke_at = time.monotonic()
    deadline = started + task.get("limit", 150) + 30
    answered = 0
    last_activity = None
    while time.monotonic() < deadline:
        elapsed = time.monotonic() - started
        log = events(folder, since)
        while lines and not str(lines[0][0]).startswith("type+") and elapsed >= float(lines[0][0]):
            say(lines.pop(0)[1])
        if lines and str(lines[0][0]).startswith("type+") and any(
                e["kind"] == "action" and (e.get("action") or {}).get("kind") == "type" for e in log):
            time.sleep(float(str(lines[0][0])[5:]))
            say(lines.pop(0)[1])
        asked = [e for e in log if e["kind"] == "confirm_asked"]
        if len(asked) > answered:
            answered = len(asked)
            time.sleep(1.0)
            say(task.get("confirm", "no"))
        active = [e for e in log if e["kind"] in ACTIVE]
        if active:
            last_activity = max(e["wall"] for e in active)
        results = [e for e in log if e["kind"] == "result"]
        quiet = time.time() - (last_activity or 0)
        if results and not lines and quiet > 8:
            break
        if not active and time.monotonic() - spoke_at > 30 and not lines:
            break  # the model did nothing with the request
        if active and not results and quiet > 45:
            break
        time.sleep(0.5)
    log = events(folder, since)
    results = [e for e in log if e["kind"] == "result"]
    outcomes = []
    for e in results:
        text = e.get("result", "")
        outcomes.append("done" if text.startswith("Done") else "stopped" if text.startswith("Stopped by") else
                        "ask" if "needs the user's answer" in text else "declined" if text.startswith("Declined")
                        else "fail")
    frames = [e for e in log if e["kind"] in ("model_action", "frame_sent") and (e.get("frame") or e.get("file"))]
    shown = [e["text"] for e in log if e["kind"] == "shown"]
    return {
        "seconds": round(time.monotonic() - started, 1),
        "steps": sum(1 for e in log if e["kind"] == "model_action"),
        "first_action_ms": None,
        "outcomes": outcomes,
        "summaries": [e.get("result", "") for e in results] + shown,
        "confirmations": sum(1 for e in log if e["kind"] == "confirm_asked"),
        "interventions": len(task["say"]) - 1,
        "final_frame": (frames[-1].get("frame") or frames[-1].get("file")) if frames else None,
        "delegated": [e.get("query") for e in log if e["kind"] == "delegate"],
        "log": log,
    }


def main():
    config = json.loads((bench.HOME / ".config/enzimos/handsfree.json").read_text())
    if config.get("venus_keyword_fallback"):
        sys.exit("turn venus_keyword_fallback off: only the model's own actions are measured")
    bench.run = run
    bench.phase = lambda: "listening"  # the session listens continuously; its state is in the recording
    bench.main()


if __name__ == "__main__":
    main()
