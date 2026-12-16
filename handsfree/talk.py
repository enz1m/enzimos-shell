#!/usr/bin/python3
"""Talk to the hands-free agent with streamed text instead of a microphone.

  talk.py serve                 stand-in speech service (set "speech_socket" in handsfree.json to its socket)
  talk.py "LINE" ["@6 LINE"...] speak each line word by word, the later ones N seconds after the first
                                starts, and follow what the agent does until it finishes or asks

Lines stream as partial transcripts at speaking pace, like the speech service does, so the
agent can start before a line ends. Times are printed from the start of the first line.
"""
import json
import os
import queue
import select
import socket
import sys
import threading
import time
from pathlib import Path

RUNTIME = Path(os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}")
SPEECH = RUNTIME / "hf-test-speech.sock"
CONTROL = RUNTIME / "hf-test-speech-ctl.sock"
SESSIONS = Path.home() / ".local/state/enzimos-handsfree/sessions"
WORDS_PER_SECOND = float(os.environ.get("WPS", "2.6"))


def parse(line):
    """A log record, or an empty one for a line still being written."""
    try:
        return json.loads(line)
    except ValueError:
        return {"kind": "partial", "t": 0}


def serve():
    lines = queue.Queue()
    for path in (SPEECH, CONTROL):
        path.unlink(missing_ok=True)

    def control():
        server = socket.socket(socket.AF_UNIX)
        server.bind(str(CONTROL))
        os.chmod(CONTROL, 0o600)
        server.listen(4)
        while True:
            conn, _ = server.accept()
            with conn:
                data = conn.recv(65536).decode()
                lines.put(data.strip())
                conn.sendall(b"ok\n")

    threading.Thread(target=control, daemon=True).start()
    server = socket.socket(socket.AF_UNIX)
    server.bind(str(SPEECH))
    os.chmod(SPEECH, 0o600)
    server.listen(1)
    while True:
        conn, _ = server.accept()
        with conn:
            try:
                conn.recv(2)
                text = None
                while text is None:
                    try:
                        text = lines.get(timeout=0.5)
                    except queue.Empty:
                        if select.select([conn], [], [], 0)[0] and not conn.recv(1, socket.MSG_PEEK):
                            break  # the listener went away; keep waiting lines for the next one
                if text is None:
                    continue
                words = text.split()
                for n in range(1, len(words) + 1):
                    time.sleep(1 / WORDS_PER_SECOND)
                    conn.sendall(f"partial\t{' '.join(words[:n])}\n".encode())
                conn.sendall(b"transcribing\n")
                time.sleep(0.25)
                conn.sendall(f"final\t{text}\n".encode())
            except OSError:
                pass


def say(text):
    s = socket.socket(socket.AF_UNIX)
    s.connect(str(CONTROL))
    s.sendall(text.encode())
    s.recv(16)
    s.close()


def talk(items):
    limit = float(os.environ.get("LIMIT", "150"))
    session = max(SESSIONS.iterdir(), key=lambda p: p.stat().st_mtime)
    log = session / "session.jsonl"
    offset = log.stat().st_size
    script = []
    for item in items:
        at, text = 0.0, item
        if item.startswith("@"):
            at, _, text = item[1:].partition(" ")
            at = float(at)
        script.append((at, text))
    started = time.monotonic()
    spoken, ends, first_action, last_frame = 0, [], None, None
    while time.monotonic() - started < limit:
        now = time.monotonic() - started
        if spoken < len(script) and now >= script[spoken][0]:
            at, text = script[spoken]
            say(text)
            ends.append(now + len(text.split()) / WORDS_PER_SECOND + 0.25)
            print(f"{now:6.1f}s YOU: {text}   (speech ends ~{ends[-1]:.1f}s)")
            spoken += 1
        time.sleep(0.1)
        with open(log) as f:
            f.seek(offset)
            chunk = f.read()
            offset = f.tell()
        for line in chunk.splitlines():
            r = parse(line)
            t = f"{time.monotonic() - started:6.1f}s"
            kind = r["kind"]
            if kind == "step":
                last_frame = session / r["frame"]
                print(t, f"step {r['index']} ({r['think_ms']} ms)", json.dumps(r["action"], ensure_ascii=False)[:150])
                print(" " * 8, "sees:", (r.get("observation") or "")[:140])
            elif kind == "result":
                print(" " * 8, "→", r["result"][:120], "| plan:", (r.get("plan") or "")[:110])
            elif kind == "first_action" and first_action is None:
                first_action = time.monotonic() - started
                print(t, f"FIRST ACTION ({first_action - ends[0]:+.1f}s from the end of the first line)")
            elif kind in ("ask", "confirm_asked"):
                print(t, kind.upper(), r.get("question") or r.get("say"))
                if spoken >= len(script):
                    print("FRAME", last_frame)
                    return
            elif kind == "final_frame":
                last_frame = session / r["frame"]
            elif kind == "task_end":
                print(t, "END", r["outcome"], "-", r["summary"], f"({r['steps']} steps, {r['seconds']} s)")
                if spoken >= len(script):
                    print("FRAME", last_frame)
                    return
            elif kind in ("early_start", "live_request", "replan", "held_for_speech", "guard", "barge_in",
                          "model_error", "crash"):
                print(t, kind, {k: v for k, v in r.items() if k not in ("t", "kind", "trace", "dropped")})
    print("still running after", limit, "s")
    print("FRAME", last_frame)


if __name__ == "__main__":
    if sys.argv[1:] == ["serve"]:
        serve()
    else:
        talk(sys.argv[1:])
