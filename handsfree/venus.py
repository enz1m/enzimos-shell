#!/usr/bin/python3
"""Hands-free with a full-duplex model: microphone audio and screen frames stream to the model
continuously, and the tasks it hands off are carried out through the Shell's desktop-control body.

The Shell starts this file like the step agent (body channel on stdin/stdout; see INTERFACE.md).
Hands-free never speaks: everything the model says, asks or confirms is shown as text in the pill.
Safety is unchanged: the Shell's lease and red bar, stop by voice, the pill and Super+Esc,
confirmation before sending, deleting, paying or closing, no typing into terminals, password
fields, or chat, mail and password apps the user did not name, and no acting on reported speech.

Every session is recorded for diagnostics (the pill says so): the microphone audio, the frames
sent, the model's text as shown, each task and its result, on one clock, under
$XDG_STATE_HOME/enzimos-handsfree/venus-sessions/<time>/. replay.py feeds a recording back in.
"""
import base64
import importlib.util
import io
import json
import os
import queue
import re
import socket
import subprocess
import threading
import time
import wave
from pathlib import Path

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("handsfree_agent", HERE / "handsfree_agent.py")
H = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(H)

SESSIONS = H.STATE / "venus-sessions"
CHUNK = 32000  # one second of 16 kHz mono s16le, the model's input step
DETAIL = "Recording for diagnostics"


class Recorder:
    """One session's recording: everything on one monotonic clock, stored privately."""

    def __init__(self):
        self.dir = SESSIONS / time.strftime("%Y%m%d-%H%M%S")
        (self.dir / "frames").mkdir(parents=True, exist_ok=True)
        for path in (H.STATE, SESSIONS, self.dir, self.dir / "frames"):
            os.chmod(path, 0o700)
        self.t0 = time.monotonic()
        self.lock = threading.Lock()
        self.events = open(self.dir / "events.jsonl", "a", buffering=1, opener=lambda p, f: os.open(p, f, 0o600))
        self.mic = self._wav("mic.wav", 16000)
        self.frames = 0

    def _wav(self, name, rate):
        fd = os.open(self.dir / name, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        w = wave.open(os.fdopen(fd, "wb"), "wb")
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(rate)
        return w

    def ms(self):
        return int((time.monotonic() - self.t0) * 1000)

    def write(self, kind, **data):
        with self.lock:
            self.events.write(json.dumps({"ms": self.ms(), "wall": time.time(), "kind": kind, **data},
                                         ensure_ascii=False) + "\n")

    def audio(self, pcm):
        with self.lock:
            self.mic.writeframes(pcm)

    def frame(self, jpeg):
        with self.lock:
            self.frames += 1
            name = f"frames/{self.frames:05d}.jpg"
        path = self.dir / name
        path.write_bytes(jpeg)
        os.chmod(path, 0o600)
        return name

    def close(self):
        with self.lock:
            for w in (self.mic,):
                try:
                    w.close()
                except Exception:
                    pass
            self.events.close()


class Link:
    """The model session through the authenticated gateway (one upgraded connection, JSON lines)."""

    def __init__(self, config):
        host, port = config["venus_endpoint"].rsplit(":", 1)
        bearer = Path(os.path.expanduser(config["venus_bearer_file"])).read_text().strip()
        self.sock = socket.create_connection((host, int(port)), timeout=15)
        self.sock.sendall((f"GET /v1/realtime HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {bearer}\r\n"
                           "Upgrade: enz-realtime\r\nConnection: Upgrade\r\n\r\n").encode())
        head = b""
        while b"\r\n\r\n" not in head:
            data = self.sock.recv(1)
            if not data:
                raise ConnectionError("the model gateway closed the connection")
            head += data
        status = head.split(b"\r\n", 1)[0].decode(errors="replace")
        if " 101 " not in status + " ":
            raise ConnectionError(f"the model gateway answered: {status}")
        self.sock.settimeout(None)
        self.reader = self.sock.makefile("rb")
        self.wlock = threading.Lock()

    def send(self, obj):
        with self.wlock:
            self.sock.sendall((json.dumps(obj) + "\n").encode())

    def messages(self):
        for line in self.reader:
            try:
                yield json.loads(line)
            except ValueError:
                continue

    def close(self):
        try:
            self.send({"type": "stop"})
        except OSError:
            pass
        try:
            self.sock.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        self.sock.close()


POLITE = re.compile(r"^(?:(?:hey|hi|ok|okay|so|um|uh|right)[,\s]+)*(?:(?:can|could|would|will) you\s+|"
                    r"(?:i (?:want|need|would like) you to)\s+|please\s+|i want to\s+|let'?s\s+)*", re.I)
COMMIT = re.compile(r"\b(sure|okay|ok|of course|alright|certainly|i can|i'?ll|i will|let me|i'?m (?:opening|going))\b",
                    re.I)

MATH = [(r"\btimes\b|\bmultiplied by\b|×|\bx\b", "*"), (r"\bplus\b|\badd\b", "+"), (r"\bminus\b|\bsubtract\b", "-"),
        (r"\bdivided by\b|\bover\b|÷", "/"), (r"\bpercent of\b", "% *"), (r"\bpoint\b", ".")]


class Duplex:
    def __init__(self):
        self.config = H.load_config()
        self.body = H.Body()
        self.screen = H.Screen(self.body)
        self.rec = Recorder()
        self.running = threading.Event()
        self.running.set()
        self.tasks = queue.Queue()
        self.confirm = queue.Queue()
        self.heard = []  # (monotonic time, text) of the user's recent words from the local recognizer
        self.reported_until = 0.0
        self.said = ""
        self.turn_delegated = False
        self.acted_on = set()  # user utterances already carried out
        self.link = None
        self.apps = []

    # ---- pill -------------------------------------------------------------------------------
    def show(self, phase, text="", detail=DETAIL, **extra):
        self.body.status(phase, text, detail, **extra)

    # ---- start and stop ---------------------------------------------------------------------
    def run(self):
        self.show("starting", "Starting hands-free")
        H.enable_accessibility(self.rec)
        try:
            self.body.call("lease", timeout=90)
        except H.BodyError as error:
            self.rec.write("lease_refused", error=str(error))
            self.show("held", "Desktop control wasn't allowed", "Hands-free is off")
            time.sleep(3)
            return
        try:
            self.apps = self.body.call("apps")
        except H.BodyError:
            self.apps = []
        try:
            self.link = Link(self.config)
        except (OSError, ConnectionError, KeyError) as error:
            self.rec.write("link_failed", error=str(error))
            self.show("held", "Can't reach the model", str(error)[:120])
            time.sleep(4)
            return
        self.rec.write("start", endpoint=self.config.get("venus_endpoint"), recording=str(self.rec.dir))
        self.show("listening", "Listening")
        for path in H.speech_sockets():
            H.Listener(self.heard_utterance, self.heard_partial, self.rec, path)
        threads = [threading.Thread(target=f, daemon=True) for f in
                   (self.microphone, self.frames, self.receive, self.executor, self.events)]
        for t in threads:
            t.start()
        while self.running.is_set():
            time.sleep(0.2)
        self.rec.write("end")
        if self.link:
            self.link.close()
        self.rec.close()

    def stop(self, reason):
        if self.running.is_set():
            self.rec.write("stop", reason=reason)
            self.running.clear()
            self.show("off", "")

    def events(self):
        while self.running.is_set():
            try:
                event = self.body.events.get(timeout=0.5)
            except queue.Empty:
                continue
            kind = event.get("event")
            self.rec.write("body_event", event=event)
            if kind in ("stop", "lease_ended"):
                self.stop(kind)
            elif kind == "confirm":
                self.confirm.put(bool(event.get("yes")))

    # ---- the user's words (local recognizer: stop, yes/no, reported speech, named apps) -----
    def heard_partial(self, text, final=False):
        if H.is_stop(text):
            self.rec.write("voice_stop", text=text)
            self.stop("voice")

    def heard_utterance(self, text, ended):
        self.rec.write("heard", text=text)
        self.heard.append((time.monotonic(), text))
        self.heard = self.heard[-20:]
        low = text.lower().strip(" .!?")
        if low in H.YES or low in H.NO:
            self.confirm.put(low in H.YES)
        if H.REPORTED.search(text):
            self.reported_until = time.monotonic() + 15
            self.rec.write("guard", guard="reported speech", text=text)

    def recent_words(self, seconds=90):
        now = time.monotonic()
        return " ".join(t for at, t in self.heard if now - at < seconds).lower()

    # ---- streams to the model ---------------------------------------------------------------
    def microphone(self):
        device = self.config.get("venus_mic_device")
        command = ["parecord", "--raw", "--format=s16le", "--rate=16000", "--channels=1", "--latency-msec=100"]
        if device:
            command.append(f"--device={device}")
        proc = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        sent = 0
        try:
            while self.running.is_set():
                pcm = proc.stdout.read(CHUNK)
                if not pcm:
                    break
                self.rec.audio(pcm)
                frame = self.latest_frame
                self.latest_frame = None
                if frame is not None:
                    self.link.send({"type": "frame", "jpeg": base64.b64encode(frame[0]).decode()})
                    self.rec.write("frame_sent", file=frame[1], seq=sent + 1)
                self.link.send({"type": "audio", "pcm": base64.b64encode(pcm).decode()})
                sent += 1
                self.rec.write("audio_sent", seq=sent, rms=rms(pcm))
        except OSError as error:
            self.rec.write("link_error", error=str(error))
            self.stop("link")
        finally:
            proc.terminate()

    latest_frame = None

    def frames(self):
        """About one frame per second of the focused output through the lease's capture, at most 720 px."""
        while self.running.is_set():
            started = time.monotonic()
            try:
                image, _ = self.screen.capture(scale=0.5)
                image = image.convert("RGB")
                image.thumbnail((720, 720))
                out = io.BytesIO()
                image.save(out, format="JPEG", quality=80)
                jpeg = out.getvalue()
                self.latest_frame = (jpeg, self.rec.frame(jpeg))
            except Exception as error:  # capture can fail while the screen locks or a window moves
                self.rec.write("capture_error", error=str(error)[:200])
            time.sleep(max(0.2, 1.0 - (time.monotonic() - started)))

    # ---- what the model says and asks for ---------------------------------------------------
    def receive(self):
        try:
            for msg in self.link.messages():
                kind = msg.get("type")
                if kind == "text":
                    self.said += msg["text"]
                    self.rec.write("model_text", text=msg["text"], backend=msg.get("backend", False))
                    self.show("working", H.short(self.said.strip(), 150))
                elif kind == "delegate":
                    self.rec.write("delegate", work_id=msg["work_id"], query=msg["query"])
                    self.turn_delegated = True
                    self.tasks.put(msg)
                elif kind == "turn_end":
                    said = self.said.strip()
                    if said:
                        self.rec.write("shown", text=H.short(said, 150))
                    if not msg.get("backend") and not self.turn_delegated:
                        self.commitment(said)
                    self.said = ""
                    self.turn_delegated = False
                elif kind == "step":
                    self.rec.write("model_step", step_ms=msg.get("ms"), lag_ms=msg.get("lag"))
                elif kind == "ready":
                    self.rec.write("model_ready", session=msg.get("session_id"))
                elif kind == "error":
                    self.rec.write("model_error", error=msg.get("error"))
                    self.show("held", "The model stopped", str(msg.get("error"))[:120])
                    time.sleep(3)
                    self.stop("model_error")
                    return
        except OSError as error:
            self.rec.write("link_error", error=str(error))
        self.stop("link_closed")

    def commitment(self, said):
        """The model agreed to do something but handed nothing off: carry out what the user asked.

        The model only delegates what it was trained to (lookups). For an action on this computer it answers
        "Sure, I can open the calculator" instead; the user's own words then say what to do."""
        if not COMMIT.search(said):
            return
        now = time.monotonic()
        recent = [(at, text) for at, text in self.heard if now - at < 25 and (at, text) not in self.acted_on]
        if not recent:
            self.rec.write("commitment_without_words", said=said)
            return
        at, text = recent[-1]
        self.acted_on.add((at, text))
        task = {"work_id": f"commit-{int(now * 1000)}", "query": text, "source": "commitment", "said": said}
        self.rec.write("delegate", work_id=task["work_id"], query=text, source="commitment", said=said)
        self.tasks.put(task)

    # ---- carrying out handed-off tasks ------------------------------------------------------
    def executor(self):
        while self.running.is_set():
            try:
                task = self.tasks.get(timeout=0.5)
            except queue.Empty:
                continue
            started = time.monotonic()
            try:
                result = self.carry_out(task["query"])
            except Exception as error:  # report, never crash the session
                result = f"That did not work: {error}"
            self.rec.write("result", work_id=task["work_id"], query=task["query"], result=result,
                           took_ms=int((time.monotonic() - started) * 1000))
            if self.running.is_set():
                try:
                    self.link.send({"type": "result", "work_id": task["work_id"], "text": result})
                except OSError:
                    self.stop("link")

    def carry_out(self, query):
        if time.monotonic() < self.reported_until:
            return "Not done: the user was repeating what someone else said, not asking for this."
        steps = split_steps(query)
        done = []
        for step in steps:
            if not self.running.is_set():
                return "Stopped by the user."
            outcome = self.one_step(step)
            self.rec.write("action", step=step, outcome=outcome)
            done.append(outcome)
            if outcome.startswith(("Not done", "Declined", "I can't", "Couldn't")):
                break
            time.sleep(0.4)
        return " ".join(done)

    def one_step(self, step):
        s = POLITE.sub("", step.strip().strip(".?!")).strip()
        s = re.sub(r"\s+(?:for me|please|on my computer|on the computer|now)$", "", s, flags=re.I).strip()
        low = s.lower()
        m = re.match(r"(?:please\s+)?(?:open|launch|start|run)\s+(?:the\s+)?(.+?)(?:\s+app(?:lication)?)?$", low)
        if m:
            return self.open_app(m.group(1))
        m = re.match(r"(?:switch|go|change)\s+(?:back\s+)?to\s+(?:the\s+)?(.+?)(?:\s+app|\s+window)?$", low) or \
            re.match(r"(?:focus|bring up|show)\s+(?:the\s+)?(.+?)(?:\s+app|\s+window)?$", low)
        if m:
            return self.open_app(m.group(1), switch=True)
        m = re.match(r"(?:search|look up|google)\s+(?:the web\s+|online\s+|the internet\s+)?(?:for\s+)?(.+)$", low)
        if m:
            return self.search(s[m.start(1):])
        m = re.match(r"(?:calculate|compute|work out|what is|what's)\s+(.+)$", low)
        if m and re.search(r"\d", m.group(1)):
            return self.calculate(s[m.start(1):])
        m = re.match(r"(?:type|write|enter|input)\s+(.+)$", s, re.I)
        if m:
            return self.type_text(m.group(1).strip().strip('"“”'))
        m = re.match(r"(?:press|hit|push)\s+(?:the\s+)?(.+?)(?:\s+key)?$", low)
        if m and H.normalize_key(m.group(1).replace(" ", "+")):
            return self.press(m.group(1))
        m = re.match(r"scroll\s+(up|down)(?:\s+(\d+))?", low)
        if m:
            return self.scroll(m.group(1), int(m.group(2) or 3))
        m = re.match(r"(?:click|tap|select|choose|press|hit)\s+(?:on\s+)?(?:the\s+)?(.+?)"
                     r"(?:\s+(?:button|link|tab|item|option|icon|field|box))?$", low)
        if m:
            return self.click(m.group(1))
        m = re.match(r"close\s+(?:the\s+)?(.+?)(?:\s+app|\s+window)?$", low)
        if m:
            return self.close(m.group(1))
        if re.search(r"\b(read|what(?:'s| is) on (?:the |my )?screen|describe|tell me what you see)\b", low):
            return self.read()
        if re.search(r"\b(check|find|look up|what(?:'s| is| are| will)|when|where|how|who|weather|news|"
                     r"opening hours|price)\b", low):
            # A lookup, as the model hands them off: search the web and read the result.
            return self.search(re.sub(r"^(?:check|find|look up)\s+(?:online\s+)?", "", s, flags=re.I))
        return ("I can't do that directly. I can open or switch to an app, click a named button, type text, press "
                "a key, scroll, search the web, calculate, close a window, or read the window.")

    # ---- body actions with the safety rules -------------------------------------------------
    def windows(self):
        self.screen.layout()
        return self.screen.windows

    def find_window(self, name):
        name = name.lower()
        for w in self.windows():
            text = f"{w.get('class', '')} {w.get('title', '')}".lower()
            if name in text or any(part in text for part in name.split() if len(part) > 3):
                return w
        return None

    def open_app(self, name, switch=False):
        window = self.find_window(name)
        if window:
            self.body.call("window", address=window["address"], action="focus")
            return f"Switched to {window.get('title') or name}."
        if switch:
            pass
        match = best_app(name, self.apps)
        if not match:
            return f"Couldn't find an app called {name}."
        self.body.call("open", app=match)
        for _ in range(20):
            time.sleep(0.4)
            if self.find_window(match.split()[-1]):
                break
        return f"Opened {match}."

    def guard_typing(self, what):
        """The window-targeting rule: never terminals or password fields; chat, mail and password apps only when named."""
        window = next((w for w in self.windows() if w.get("focused")), None)
        if window is None:
            return "Not done: no window is focused."
        cls = (window.get("class") or "").lower()
        title = (window.get("title") or "").lower()
        if "terminal" in cls or "console" in cls:
            return "Not done: hands-free never types into a terminal."
        try:
            self.screen.tree(window, limit=120)
            focused = next((e for e in self.screen.elements.values() if "focused" in e["flags"]), None)
        except Exception:
            focused = None
        if focused and focused["role"] == "password text":
            return "Not done: hands-free never types into a password field."
        if H.SENSITIVE.search(cls + " " + title):
            words = self.recent_words()
            app = cls.rsplit(".", 1)[-1]
            if app not in words and not any(w in words for w in title.split() if len(w) > 3):
                return f"Not done: the user did not name {window.get('title') or app}, so I won't {what} there."
        return None

    def ask_first(self, verb, what):
        """Confirmation before sending, deleting, paying or closing work: the pill asks, the user answers."""
        while not self.confirm.empty():
            self.confirm.get_nowait()
        self.rec.write("confirm_asked", verb=verb, what=what)
        self.show("confirm", f"{verb.capitalize()} {what}?", "Say yes or no", confirm_verb=verb.capitalize())
        try:
            yes = self.confirm.get(timeout=30)
        except queue.Empty:
            yes = False
        self.rec.write("confirm_answer", yes=yes)
        self.show("working", "")
        return yes

    def type_text(self, text):
        refused = self.guard_typing("type")
        if refused:
            return refused
        text = text.translate(H.PLAIN)
        for start in range(0, len(text), 40):
            self.body.call("input", tool="computer_type", arguments={"text": text[start:start + 40]})
        return f"Typed “{H.short(text, 60)}”."

    def press(self, keys):
        combo = H.normalize_key(keys.replace(" ", "+"))
        if not combo:
            return f"Couldn't press {keys}."
        refused = self.guard_typing("press keys")
        if refused:
            return refused
        window = next((w for w in self.screen.windows if w.get("focused")), {}) or {}
        place = f"{window.get('class', '')} {window.get('title', '')}"
        if combo.lower() in ("enter", "ctrl+enter") and H.SENSITIVE.search(place):
            if not self.ask_first("send", "this message"):
                return "Declined by the user: nothing was sent."
        if combo.lower() in ("delete", "shift+delete") and "files" in place.lower():
            if not self.ask_first("delete", "the selected files"):
                return "Declined by the user: nothing was deleted."
        self.body.call("input", tool="computer_key", arguments={"key": combo})
        return f"Pressed {combo}."

    def scroll(self, direction, amount):
        window = next((w for w in self.windows() if w.get("focused")), None)
        if window:
            (x, y), (w, h) = window["at"], window["size"]
            nx, ny = self.screen.normalized(x + w * 0.6, y + h / 2)
            self.body.call("input", tool="computer_move", arguments={"x": nx, "y": ny})
        self.body.call("input", tool="computer_scroll", arguments={"x": 0, "y": amount if direction == "down" else -amount})
        return f"Scrolled {direction}."

    def click(self, name):
        window = next((w for w in self.windows() if w.get("focused")), None)
        if window is None:
            return "Not done: no window is focused."
        self.screen.tree(window, limit=200)
        element = best_element(name, self.screen.elements.values())
        if element is None or element["box"] is None:
            names = sorted({e["name"] for e in self.screen.elements.values() if e["name"]})[:25]
            return f"Couldn't find “{name}” in {window.get('title')}. Visible items: {', '.join(names)}."
        label = element["name"] or name
        if H.RISKY.search(label) or re.fullmatch(r"(close|close window|quit)", label.lower()):
            verb = (H.RISKY.search(label).group(0) if H.RISKY.search(label) else "close").lower()
            if not self.ask_first(verb, f"“{label}”"):
                return f"Declined by the user: did not click {label}."
        bx, by, bw, bh = element["box"]
        nx, ny = self.screen.normalized(bx + bw / 2, by + bh / 2)
        self.body.call("input", tool="computer_click", arguments={"x": nx, "y": ny})
        return f"Clicked {label}."

    def close(self, name):
        window = self.find_window(name) or next((w for w in self.windows() if w.get("focused")), None)
        if window is None:
            return f"Couldn't find {name}."
        if not self.ask_first("close", window.get("title") or name):
            return "Declined by the user: the window stays open."
        self.body.call("window", address=window["address"], action="close")
        return f"Closed {window.get('title') or name}."

    def search(self, terms):
        opened = self.open_app("browser")
        time.sleep(1.0)
        self.body.call("input", tool="computer_key", arguments={"key": "Ctrl+l"})
        time.sleep(0.2)
        self.body.call("input", tool="computer_type", arguments={"text": terms.translate(H.PLAIN)[:200]})
        self.body.call("input", tool="computer_key", arguments={"key": "Enter"})
        time.sleep(2.5)
        return f"{opened} Searched the web for “{H.short(terms, 60)}”. " + self.read(limit=900)

    def calculate(self, expression):
        expr = expression.lower()
        for pattern, op in MATH:
            expr = re.sub(pattern, f" {op} ", expr)
        expr = re.sub(r"[^0-9+\-*/%. ()]", " ", expr)
        expr = re.sub(r"\s+", "", expr)
        if not re.search(r"\d", expr):
            return f"Couldn't read a calculation in “{expression}”."
        opened = self.open_app("calculator")
        time.sleep(0.8)
        self.body.call("input", tool="computer_key", arguments={"key": "Escape"})
        self.body.call("input", tool="computer_type", arguments={"text": expr})
        self.body.call("input", tool="computer_key", arguments={"key": "Enter"})
        time.sleep(0.6)
        window = self.find_window("calculator")
        shown = H.short(self.screen.text(window), 300) if window else ""
        return f"{opened} Entered {expr} in the Calculator. The Calculator shows: {shown}"

    def read(self, limit=1500):
        window = next((w for w in self.windows() if w.get("focused")), None)
        if window is None:
            return "No window is focused."
        text = self.screen.text(window)
        text = re.sub(r"\s+", " ", text).strip()
        return f"The window “{window.get('title')}” shows: {text[:limit] or '(no readable text)'}"


def split_steps(query):
    """A handed-off task as single steps ("open the calculator and type 12 times 3")."""
    if re.match(r"\s*(type|write|enter|input)\b", query, re.I):
        return [query]
    parts = re.split(r",?\s+(?:and then|then|and)\s+(?=(?:open|launch|start|switch|go to|click|tap|select|type|write|"
                     r"enter|press|hit|scroll|search|calculate|close|read)\b)|;\s*", query, flags=re.I)
    return [p for p in (x.strip() for x in parts) if p]


def best_app(name, apps):
    name = re.sub(r"\b(the|app|application)\b", "", name.lower()).strip()
    aliases = {"calculator": "calc", "browser": "browser", "web browser": "browser", "internet": "browser",
               "text editor": "text", "editor": "text", "notes": "text", "files": "files", "file manager": "files",
               "settings": "settings", "calendar": "calendar", "terminal": "terminal", "clock": "clock",
               "weather": "weather", "music": "music", "photos": "photos", "mail": "mail", "email": "mail"}
    want = aliases.get(name, name)
    scored = []
    for app in apps:
        low = app.lower()
        if want == low:
            return app
        if want in low or low in name:
            scored.append((len(low), app))
    return min(scored)[1] if scored else None


def best_element(name, elements):
    name = name.lower().strip(" '\"“”")
    best, score = None, 0
    for e in elements:
        label = (e.get("name") or "").lower().strip()
        if not label:
            continue
        if label == name:
            s = 100
        elif label.startswith(name) or name.startswith(label):
            s = 70
        elif name in label:
            s = 50
        else:
            words = set(re.findall(r"\w+", name))
            s = 30 * len(words & set(re.findall(r"\w+", label))) / max(1, len(words))
        if s > score:
            best, score = e, s
    return best if score >= 30 else None


def rms(pcm):
    if not pcm:
        return 0
    import array
    samples = array.array("h", pcm[: len(pcm) // 2 * 2])
    return int((sum(s * s for s in samples) / len(samples)) ** 0.5)


def main():
    duplex = Duplex()
    try:
        duplex.run()
    finally:
        duplex.stop("exit")


if __name__ == "__main__":
    main()
