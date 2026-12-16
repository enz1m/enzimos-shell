#!/usr/bin/python3
"""Say one line to the running hands-free agent and follow what it does.

Prints each step as it happens and returns when the agent finishes, asks a
question or waits for a confirmation. The last frame's path is printed so
the screen can be checked.
"""
import json
import os
import socket
import sys
import time
from pathlib import Path

RUNTIME = Path(os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}")
SESSIONS = Path.home() / ".local/state/enzimos-handsfree/sessions"


def control(line):
    s = socket.socket(socket.AF_UNIX)
    s.settimeout(5)
    s.connect(str(RUNTIME / "enzui-handsfree.sock"))
    s.sendall((line + "\n").encode())
    data = b""
    while chunk := s.recv(65536):
        data += chunk
    return json.loads(data)


def main():
    text = " ".join(sys.argv[1:])
    limit = float(os.environ.get("LIMIT", "150"))
    session = max(SESSIONS.iterdir(), key=lambda p: p.stat().st_mtime)
    log = session / "session.jsonl"
    offset = log.stat().st_size
    control("say " + text)
    started = time.monotonic()
    last_frame = None
    while time.monotonic() - started < limit:
        time.sleep(0.25)
        with open(log) as f:
            f.seek(offset)
            chunk = f.read()
            offset = f.tell()
        for line in chunk.splitlines():
            r = json.loads(line)
            t = f"{time.monotonic() - started:6.1f}s"
            kind = r["kind"]
            if kind == "step":
                last_frame = session / r["frame"]
                print(t, f"step {r['index']} ({r['think_ms']} ms)", json.dumps(r["action"], ensure_ascii=False)[:160])
                print(" " * 8, "sees:", (r.get("observation") or "")[:150])
            elif kind == "result":
                print(" " * 8, "→", r["result"][:120], "| plan:", (r.get("plan") or "")[:120])
            elif kind in ("ask", "confirm_asked"):
                print(t, kind.upper(), r.get("question") or r.get("say"))
                print("FRAME", last_frame)
                return
            elif kind == "final_frame":
                last_frame = session / r["frame"]
            elif kind == "task_end":
                print(t, "END", r["outcome"], "-", r["summary"], f"({r['steps']} steps, {r['seconds']} s)")
                print("FRAME", last_frame)
                return
            elif kind in ("guard", "barge_in", "first_action", "model_error", "crash"):
                print(t, kind, {k: v for k, v in r.items() if k not in ("t", "kind", "trace")})
    print("still running after", limit, "s; status:", control("status"))
    print("FRAME", last_frame)


if __name__ == "__main__":
    main()
