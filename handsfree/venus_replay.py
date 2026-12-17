#!/usr/bin/python3
"""Feed a recorded hands-free session back into the full-duplex model, offline.

  venus_replay.py SESSION_DIR [--direct HOST:PORT] [--fast]

The recording's microphone audio goes in one second at a time with the frames that were sent
alongside it, at the recorded pace (or as fast as the model answers with --fast). Tasks the model
hands off are answered with the results recorded for the same task text, in order, so the model
sees what it saw live; nothing is carried out on this computer. The model's text, what the pill would
have shown, its tasks and timing are written to SESSION_DIR/replay-<time>.jsonl and printed.

By default the connection goes through the authenticated gateway named in
~/.config/enzimos/handsfree.json (venus_endpoint, venus_bearer_file). --direct connects to the
bridge itself, for a replay run on the model host.
"""
import argparse
import base64
import json
import socket
import sys
import threading
import time
import wave
from pathlib import Path


def connect(args):
    if args.direct:
        host, port = args.direct.rsplit(":", 1)
        sock = socket.create_connection((host, int(port)), timeout=15)
        sock.settimeout(None)
        return sock
    config = json.loads((Path.home() / ".config/enzimos/handsfree.json").read_text())
    host, port = config["venus_endpoint"].rsplit(":", 1)
    bearer = Path(config["venus_bearer_file"]).expanduser().read_text().strip()
    sock = socket.create_connection((host, int(port)), timeout=15)
    sock.sendall((f"GET /v1/realtime HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {bearer}\r\n"
                  "Upgrade: enz-realtime\r\nConnection: Upgrade\r\n\r\n").encode())
    head = b""
    while b"\r\n\r\n" not in head:
        data = sock.recv(1)
        if not data:
            sys.exit("the gateway closed the connection")
        head += data
    if b" 101 " not in head.split(b"\r\n", 1)[0] + b" ":
        sys.exit("gateway: " + head.split(b"\r\n", 1)[0].decode(errors="replace"))
    sock.settimeout(None)
    return sock


def main():
    p = argparse.ArgumentParser()
    p.add_argument("session")
    p.add_argument("--direct")
    p.add_argument("--fast", action="store_true")
    p.add_argument("--gain", type=float, default=1.0, help="multiply the recorded audio (clipped)")
    p.add_argument("--start", type=int, default=0, help="begin at this second of the recording (a fresh session)")
    p.add_argument("--frames", choices=["as-recorded", "none"], default="as-recorded",
                   help="none: audio only, to tell what the frames change")
    args = p.parse_args()
    folder = Path(args.session)
    events = [json.loads(line) for line in (folder / "events.jsonl").read_text().splitlines() if line.strip()]
    frames = {e["seq"]: folder / e["file"] for e in events if e["kind"] == "frame_sent"}
    recorded = [(e["query"], e["result"]) for e in events if e["kind"] == "result"]
    with wave.open(str(folder / "mic.wav"), "rb") as w:
        pcm = w.readframes(w.getnframes())
    if args.gain != 1.0:
        import array
        samples = array.array("h", pcm)
        pcm = array.array("h", (max(-32768, min(32767, int(v * args.gain))) for v in samples)).tobytes()
    seconds = [pcm[i:i + 32000] for i in range(0, len(pcm), 32000)]
    out_path = folder / f"replay-{time.strftime('%Y%m%d-%H%M%S')}.jsonl"
    out = open(out_path, "w", buffering=1)
    t0 = time.monotonic()

    def log(kind, **data):
        record = {"ms": int((time.monotonic() - t0) * 1000), "kind": kind, **data}
        out.write(json.dumps(record, ensure_ascii=False) + "\n")
        print(json.dumps(record, ensure_ascii=False)[:300], flush=True)

    sock = connect(args)
    lock = threading.Lock()

    def send(obj):
        with lock:
            sock.sendall((json.dumps(obj) + "\n").encode())

    steps = threading.Semaphore(0)

    said = []

    def receive():
        for line in sock.makefile("rb"):
            msg = json.loads(line)
            kind = msg.get("type")
            log(kind, **{k: v for k, v in msg.items() if k != "type"})
            if kind == "text":
                said.append(msg["text"])
            if kind == "turn_end" and "".join(said).strip():
                # What the pill would have shown for this turn (hands-free never speaks).
                log("shown", text="".join(said).strip()[:150])
                said.clear()
            if kind == "step":
                steps.release()
            if kind == "delegate":
                answer = next((r for q, r in recorded if q == msg["query"]), None)
                if answer is not None:
                    recorded.remove((msg["query"], answer))
                else:
                    answer = "(replay: this task was not recorded, so it was not carried out)"
                send({"type": "result", "work_id": msg["work_id"], "text": answer})
                log("replayed_result", query=msg["query"], result=answer)
        steps.release()

    threading.Thread(target=receive, daemon=True).start()
    for seq, second in enumerate(seconds, 1):
        if seq <= args.start:
            continue
        started = time.monotonic()
        if args.frames != "none" and seq in frames and frames[seq].exists():
            send({"type": "frame", "jpeg": base64.b64encode(frames[seq].read_bytes()).decode()})
        send({"type": "audio", "pcm": base64.b64encode(second.ljust(32000, b"\0")).decode()})
        if args.fast:
            steps.acquire(timeout=120)
        else:
            time.sleep(max(0.0, 1.0 - (time.monotonic() - started)))
    time.sleep(3)
    send({"type": "stop"})
    time.sleep(1)
    sock.close()
    print("replay log:", out_path)


if __name__ == "__main__":
    main()
