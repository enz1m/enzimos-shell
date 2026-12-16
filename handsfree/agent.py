#!/usr/bin/python3
"""Hands-free agent: listens, observes the desktop and acts step by step.

The Shell starts this process with a private socket on stdin/stdout and
performs every input action, window operation and screen capture for it
under the user's consented desktop control lease. This process reads the
accessibility tree, plans with a vision-language model and never sends
input itself.
"""
import base64
import http.client
import io
import json
import os
import queue
import re
import socket
import sys
import threading
import time
import traceback
from pathlib import Path

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, Gio, GLib  # noqa: E402
from PIL import Image, ImageChops, ImageStat  # noqa: E402

PROTOCOL_OUT = sys.stdout
sys.stdout = sys.stderr  # stdout is the Shell socket; keep prints off it.

HOME = Path.home()
CONFIG = Path(os.environ.get("XDG_CONFIG_HOME") or HOME / ".config") / "enzimos/handsfree.json"
STATE = Path(os.environ.get("XDG_STATE_HOME") or HOME / ".local/state") / "enzimos-handsfree"
RUNTIME = Path(os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}")
SPEECH = RUNTIME / "enzimos-streaming-speech/service.sock"

MAX_STEPS = 40
STEPS_PER_ANSWER = 20  # more room after the user answers or corrects
TASK_SECONDS = 240
MERGE_GAP = 1.1  # seconds of silence after a take before the utterance is complete
STOP_WORDS = {"stop", "stop it", "stop listening", "cancel", "cancel that", "abort", "never mind", "nevermind",
              "hands free off", "turn off hands free", "stop hands free", "wait stop"}
YES = {"yes", "yeah", "yep", "sure", "do it", "go ahead", "confirm", "ok", "okay", "yes please", "correct"}
NO = {"no", "nope", "don't", "do not", "cancel", "no thanks", "stop"}
RISKY = re.compile(r"\b(send|delete|remove|discard|don'?t save|pay|buy|purchase|order|empty trash|erase|format|"
                   r"uninstall|sign out|log ?out|shut ?down|restart|reset|unsubscribe|submit payment|move to trash)\b", re.I)
REPORTED = re.compile(r"\b(he|she|they|someone|somebody|my (?:boss|wife|husband|friend|mum|mom|dad|colleague|manager)|"
                      r"the (?:guy|man|woman|teacher))\s+(?:said|says|told|asked|wants|was saying)\b", re.I)
# Apps that take typed text only when the user names them in the request.
SENSITIVE = re.compile(r"chatgpt|codex|claude|slack|discord|signal|telegram|whatsapp|mail|messages|passwords|"
                       r"keyring|terminal|console|alacritty|kitty|foot", re.I)
INTERACTIVE = {"push button", "toggle button", "check box", "radio button", "menu item", "check menu item",
               "radio menu item", "entry", "text", "password text", "link", "list item", "page tab", "combo box",
               "slider", "spin button", "menu", "tree item", "table cell", "icon", "editbar", "button",
               "toggle", "switch", "search", "terminal", "document text", "paragraph", "heading", "image",
               "label", "static", "section", "tool bar", "dialog", "alert", "notification", "table row"}
ACTIONABLE = {"push button", "toggle button", "check box", "radio button", "menu item", "check menu item",
              "radio menu item", "entry", "text", "password text", "link", "list item", "page tab", "combo box",
              "slider", "spin button", "tree item", "table cell", "button", "switch", "editbar", "document text",
              "paragraph", "table row", "menu", "icon", "image", "heading"}


def now_ms():
    return int(time.time() * 1000)


class Log:
    """Private diagnostics for one hands-free session: transcripts, plans, actions and frames."""

    def __init__(self):
        self.dir = STATE / "sessions" / time.strftime("%Y%m%d-%H%M%S")
        self.dir.mkdir(parents=True, exist_ok=True)
        for p in (STATE, STATE / "sessions", self.dir):
            os.chmod(p, 0o700)
        self.lock = threading.Lock()
        self.frames = 0

    def write(self, kind, **data):
        record = {"t": now_ms(), "kind": kind, **data}
        with self.lock, open(self.dir / "session.jsonl", "a", opener=lambda p, f: os.open(p, f, 0o600)) as f:
            f.write(json.dumps(record, ensure_ascii=False) + "\n")

    def frame(self, image):
        with self.lock:
            self.frames += 1
            name = f"frame-{self.frames:04d}.jpg"
        path = self.dir / name
        image.save(path, quality=70)
        os.chmod(path, 0o600)
        return name


class BodyError(Exception):
    pass


class Body:
    """Requests to the Shell over the private socket; events come back on a queue."""

    def __init__(self):
        self.sock = socket.socket(fileno=0)
        self.reader = self.sock.makefile("rb")
        self.lock = threading.Lock()
        self.waiting = {}
        self.events = queue.Queue()
        self.next = 1
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        for line in self.reader:
            try:
                message = json.loads(line)
            except ValueError:
                continue
            if "event" in message:
                self.events.put(message)
            elif message.get("id") in self.waiting:
                slot = self.waiting.pop(message["id"])
                slot.put(message)
        self.events.put({"event": "stop"})

    def call(self, op, timeout=10, **arguments):
        with self.lock:
            ident = self.next
            self.next += 1
            slot = queue.Queue(1)
            self.waiting[ident] = slot
            self.sock.sendall((json.dumps({"id": ident, "op": op, **arguments}) + "\n").encode())
        try:
            reply = slot.get(timeout=timeout)
        except queue.Empty:
            self.waiting.pop(ident, None)
            raise BodyError(f"{op} timed out")
        if not reply.get("ok"):
            raise BodyError(reply.get("error") or f"{op} failed")
        return reply.get("result")

    def status(self, phase, text="", detail=""):
        try:
            self.call("status", phase=phase, text=text[:160], detail=detail[:200])
        except BodyError:
            pass


class Model:
    def __init__(self):
        config = json.loads(CONFIG.read_text())
        base = config["api_base"]
        match = re.fullmatch(r"http://(\d+\.\d+\.\d+\.\d+):(\d+)/v1/?", base)
        if not match:
            raise SystemExit("api_base must be http://ADDRESS:PORT/v1")
        self.host, self.port = match.group(1), int(match.group(2))
        a, b = (int(x) for x in self.host.split(".")[:2])
        if not (a == 127 or (a == 100 and 64 <= b < 128)):
            raise SystemExit("api_base must be loopback or a private tunnel address")
        bearer = Path(config["bearer_file"])
        st = bearer.lstat()
        if not bearer.is_file() or st.st_uid != os.getuid() or st.st_mode & 0o077:
            raise SystemExit("bearer_file must be your own 0600 file")
        self.bearer = bearer.read_text().strip()
        self.model = config.get("agent_model", "handsfree-vl")

    def chat(self, messages, schema, max_tokens=400):
        body = json.dumps({
            "model": self.model, "messages": messages, "temperature": 0, "max_tokens": max_tokens,
            "response_format": {"type": "json_schema", "json_schema": {"name": "step", "schema": schema}},
            "stream": False,
        }).encode()
        connection = http.client.HTTPConnection(self.host, self.port, timeout=90)
        try:
            connection.request("POST", "/v1/chat/completions", body=body, headers={
                "Authorization": "Bearer " + self.bearer, "Content-Type": "application/json"})
            response = connection.getresponse()
            data = response.read()
        finally:
            connection.close()
        if response.status != 200:
            raise RuntimeError(f"model answered {response.status}")
        reply = json.loads(data)
        content = reply["choices"][0]["message"]["content"]
        return json.loads(content), reply.get("usage", {}), reply.get("timings", {})


def frame_jpeg(image, width=1280):
    if image.width > width:
        image = image.resize((width, round(image.height * width / image.width)), Image.Resampling.BILINEAR)
    out = io.BytesIO()
    image.convert("RGB").save(out, format="JPEG", quality=78)
    return out.getvalue(), image.size


class Screen:
    """Window geometry from the compositor and elements from the accessibility tree."""

    def __init__(self, body):
        self.body = body
        self.elements = {}
        self.windows = []
        self.monitor = None

    def layout(self):
        info = self.body.call("windows")
        self.windows = info["windows"]
        monitors = info["monitors"]
        self.monitor = next((m for m in monitors if m.get("focused")), monitors[0] if monitors else None)
        return self.windows

    def logical_size(self):
        m = self.monitor
        scale = m.get("scale") or 1
        if m.get("transform", 0) % 2:
            return m["height"] / scale, m["width"] / scale
        return m["width"] / scale, m["height"] / scale

    def normalized(self, x, y):
        """Desktop logical coordinates to the input region's 0..1 range."""
        w, h = self.logical_size()
        nx = (x - self.monitor["x"]) / w
        ny = (y - self.monitor["y"]) / h
        return min(max(nx, 0.0), 0.9999), min(max(ny, 0.0), 0.9999)

    def focused(self):
        return next((w for w in self.windows if w.get("focused")), None)

    @staticmethod
    def label(window):
        return "W" + str(window.get("address", "0x0"))[-4:]

    def by_label(self, label):
        return next((w for w in self.windows if self.label(w) == str(label)), None)

    def app_for(self, window):
        desktop = Atspi.get_desktop(0)
        title = (window.get("title") or "").strip()
        best = None
        for i in range(desktop.get_child_count()):
            app = desktop.get_child_at_index(i)
            if app is None:
                continue
            try:
                name = (app.get_name() or "").lower()
                cls = (window.get("class") or "").lower()
                tail = cls.rsplit(".", 1)[-1]
                if app.get_process_id() == window.get("pid") or name == cls or (tail and name == f"{tail}-app"):
                    return app
                for j in range(min(app.get_child_count(), 12)):
                    frame = app.get_child_at_index(j)
                    name = (frame.get_name() or "").replace("⁨", "").replace("⁩", "")
                    if title and name and (name == title or name in title or title in name):
                        best = app
            except Exception:
                continue
        return best

    def tree(self, window, limit=160):
        """Numbered, visible elements of the focused window with desktop coordinates."""
        self.elements = {}
        if window is None:
            return []
        app = self.app_for(window)
        if app is None:
            return []
        title = (window.get("title") or "").replace("⁨", "").replace("⁩", "")
        frames = []
        for j in range(min(app.get_child_count(), 20)):
            f = app.get_child_at_index(j)
            try:
                states = f.get_state_set()
                if not states.contains(Atspi.StateType.SHOWING):
                    continue
                name = (f.get_name() or "").replace("⁨", "").replace("⁩", "")
                frames.append((name == title or (title and name and (name in title or title in name)), f))
            except Exception:
                continue
        frames.sort(key=lambda pair: not pair[0])
        wx, wy = window["at"]
        ww, wh = window["size"]
        out = []
        for _, frame in frames[:3]:
            try:
                fe = frame.get_extents(Atspi.CoordType.WINDOW)
                ratio_x = ww / fe.width if fe.width > 0 else 1.0
                ratio_y = wh / fe.height if fe.height > 0 else 1.0
            except Exception:
                ratio_x = ratio_y = 1.0
            self.walk(frame, 0, out, limit, (wx, wy, ww, wh, ratio_x, ratio_y))
        return out

    def walk(self, node, depth, out, limit, geometry):
        if len(out) >= limit or depth > 40:
            return
        try:
            role = node.get_role_name()
            states = node.get_state_set()
        except Exception:
            return
        if not states.contains(Atspi.StateType.SHOWING) and depth > 0:
            return
        wx, wy, ww, wh, rx, ry = geometry
        try:
            e = node.get_extents(Atspi.CoordType.WINDOW)
            box = (wx + e.x * rx, wy + e.y * ry, e.width * rx, e.height * ry)
        except Exception:
            box = None
        name = (node.get_name() or "").replace("⁨", "").replace("⁩", "").strip()
        visible = box and box[2] > 2 and box[3] > 2 and box[0] + box[2] > wx and box[1] + box[3] > wy \
            and box[0] < wx + ww and box[1] < wy + wh
        useful = role in ACTIONABLE or (name and role in INTERACTIVE)
        if visible and useful and (name or role in {"entry", "text", "document text", "password text", "combo box",
                                                   "check box", "slider", "spin button"}):
            ident = len(self.elements) + 1
            flags = []
            for flag, state in (("focused", Atspi.StateType.FOCUSED), ("checked", Atspi.StateType.CHECKED),
                                ("selected", Atspi.StateType.SELECTED), ("editable", Atspi.StateType.EDITABLE),
                                ("disabled", None), ("expanded", Atspi.StateType.EXPANDED)):
                if state is None:
                    if not states.contains(Atspi.StateType.ENABLED) and role in ACTIONABLE:
                        flags.append("disabled")
                elif states.contains(state):
                    flags.append(flag)
            value = ""
            if role in {"entry", "text", "document text", "password text", "spin button", "combo box"}:
                try:
                    if role != "password text":
                        value = Atspi.Text.get_text(node, 0, min(Atspi.Text.get_character_count(node), 160))
                except Exception:
                    pass
            self.elements[ident] = {"role": role, "name": name, "box": box, "flags": flags, "value": value}
            out.append({"id": ident, "role": role, "name": name[:70], "flags": flags,
                        "value": value[:120] if value else "",
                        "center": [round(box[0] + box[2] / 2), round(box[1] + box[3] / 2)]})
        try:
            count = node.get_child_count()
        except Exception:
            return
        for i in range(min(count, 300)):
            if len(out) >= limit:
                return
            try:
                child = node.get_child_at_index(i)
            except Exception:
                continue
            if child is not None:
                self.walk(child, depth + 1, out, limit, geometry)

    def element_at(self, x, y):
        """The smallest listed element containing a desktop point."""
        best = None
        for element in self.elements.values():
            bx, by, bw, bh = element["box"]
            if bx <= x <= bx + bw and by <= y <= by + bh and (best is None or bw * bh < best["box"][2] * best["box"][3]):
                best = element
        return best

    def capture(self, scale=0.5):
        result = self.body.call("capture", timeout=8, scale=scale)
        image = Image.open(result["path"])
        image.load()
        return image, result


SCHEMA = {
    "type": "object",
    "properties": {
        "observation": {"type": "string"},
        "plan": {"type": "string"},
        "say": {"type": "string"},
        "action": {
            "type": "object",
            "properties": {
                "type": {"enum": ["click", "double_click", "right_click", "type", "key", "scroll", "drag",
                                  "open_app", "focus_window", "window", "wait", "done", "ask", "fail"]},
                "x": {"type": "number"}, "y": {"type": "number"},
                "to_x": {"type": "number"}, "to_y": {"type": "number"},
                "text": {"type": "string"}, "keys": {"type": "string"}, "amount": {"type": "integer"},
                "app": {"type": "string"}, "window": {"type": "string"},
                "op": {"enum": ["move", "resize", "maximize", "fullscreen", "float", "close", "left_half", "right_half"]},
                "width": {"type": "integer"}, "height": {"type": "integer"},
                "seconds": {"type": "number"}, "risky": {"type": "boolean"},
                "submit": {"type": "boolean"}, "screen": {"type": "boolean"},
            },
            "required": ["type"],
        },
    },
    "required": ["observation", "plan", "say", "action"],
}

SYSTEM = """You operate an enzimOS desktop for a user who speaks to you hands-free. Each turn you see the screen and return ONE next action as JSON; then you see the result.

You get two images: first the FOCUSED WINDOW (sharp), then the WHOLE SCREEN (small, for context). Coordinates are 0-1000 on both axes of the image they refer to: by default the focused-window image; set "screen": true to use whole-screen coordinates (for the top bar, dock, or another window). When the app provides them, accessibility hints list named controls with their position in the focused-window image; they can be missing or incomplete, so trust what you see.

Actions (field "type"):
- click / double_click / right_click: {"x","y"} (optionally "screen": true).
- type: {"text"}; optional {"x","y"} to click into first; optional {"submit": true} to press Enter after. Types into the focused text field.
- key: {"keys"} like "Enter", "Escape", "Tab", "Ctrl+a", "Ctrl+c", "Ctrl+v", "Ctrl+s", "Ctrl+l", "Alt+Left", "Up", "Down", "Left", "Right", "PageDown", "F5". Several keys: comma separated, at most 6.
- scroll: {"amount"} steps, positive is down; optional {"x","y"} to scroll over.
- drag: needs all four of {"x","y","to_x","to_y"} (same image).
- open_app: {"app"} with a name from APPS (focus_window instead when the app already has a window).
- focus_window: {"window"} id from WINDOWS such as "W1a2b".
- window: {"window", "op"}: move (x,y desktop px), resize (width,height), maximize, fullscreen, float, close, left_half, right_half.
- wait: {"seconds"} up to 3 while something loads.
- done: the request is complete; "say" summarises what you did.
- ask: you need the user to clarify; "say" is the short question.
- fail: it cannot be done; "say" says why.

Rules:
- Do exactly what the user asked, across apps and several steps if needed. Look at the new screen after each step and fix your own mistakes.
- The user may add details or correct you while you work (USER ADDED OR CORRECTED). Their newest words win over the original request, also for things you already did: undo or fix them.
- Prefer the keyboard when it is reliable: type numbers and expressions into a calculator, Ctrl+l then type in the browser address bar, Ctrl+a/Ctrl+c/Ctrl+v to copy and paste, arrow keys in games.
- Typing goes to the focused text field of the focused window; click the field first unless you can see it is focused. Never type into password fields or terminals.
- If an app you need has no window, open it with open_app; then check its title before typing. focus_window brings a window to the front; then type directly instead of clicking around.
- In a text document, Ctrl+End moves to the end before you add text there; Ctrl+Home to the start.
- If a step changed nothing (see LAST STEP), never repeat it: try a different approach, for example the keyboard instead of a click, or click the field first.
- Set "risky": true for anything that sends, deletes, pays, buys, submits a form to someone, closes unsaved work or signs out; the user is asked first.
- Never invent personal facts. Compose text only when the user asked you to write something. Do not save, send or submit anything unless the user asked for it.
- Longer requests need several apps: work out the sub-goals (check the calendar, then search the web, and so on) and keep them in "plan" as a short numbered list of what is left; update it every step.
- When information is missing (a date, a price range, which of several items), use ask with one short question; you will get the user's answer and continue the same task.
- To reuse text you copied, paste it with Ctrl+v instead of retyping it. A step result says whether the screen changed.
- For open-ended tasks such as booking, buying or choosing among many options, ask for the key preferences you were not given (budget, area, dates, size) before you pick one.
- Keep it short: "observation" at most 15 words, "plan" at most 25 words, "say" at most 8 words for the status pill.
- Return done as soon as the request is satisfied. Ask instead of guessing when the request is ambiguous."""

KEY_NAMES = {"enter": "Enter", "return": "Enter", "esc": "Escape", "escape": "Escape", "tab": "Tab",
             "backspace": "Backspace", "delete": "Delete", "del": "Delete", "space": "Space", "home": "Home",
             "end": "End", "pageup": "PageUp", "pgup": "PageUp", "pagedown": "PageDown", "pgdn": "PageDown",
             "up": "Up", "down": "Down", "left": "Left", "right": "Right", "arrowup": "Up", "arrowdown": "Down",
             "arrowleft": "Left", "arrowright": "Right"}
MODIFIERS = {"ctrl": "Ctrl", "control": "Ctrl", "cmd": "Ctrl", "command": "Ctrl", "meta": "Super", "super": "Super",
             "win": "Super", "alt": "Alt", "option": "Alt", "shift": "Shift"}


def normalize_key(combo):
    parts = [p.strip() for p in re.split(r"[+-](?=.)", combo.strip()) if p.strip()]
    if not parts:
        return None
    *mods, key = parts
    names = []
    for mod in mods:
        name = MODIFIERS.get(mod.lower())
        if name is None:
            return None
        names.append(name)
    lowered = key.lower()
    if lowered in KEY_NAMES:
        key = KEY_NAMES[lowered]
    elif re.fullmatch(r"f([1-9]|1[0-2])", lowered):
        key = lowered.upper()
    elif len(key) == 1 and key.isalnum():
        key = key.lower()
    else:
        return None
    return "+".join(names + [key])


def is_stop(text):
    words = re.sub(r"[^a-z' ]", " ", text.lower()).split()
    return " ".join(words) in STOP_WORDS or (words[:1] == ["stop"] and len(words) <= 3)


def short(text, n):
    return text if len(text) <= n else text[: n - 1] + "…"


class Listener:
    """Streaming-speech takes, merged into utterances; partial text goes to the pill."""

    def __init__(self, on_utterance, on_partial, log):
        self.on_utterance = on_utterance
        self.on_partial = on_partial
        self.log = log
        self.running = True
        self.lock = threading.Lock()
        self.parts = []
        self.last_final = 0.0
        self.speaking = False
        self.ended = None
        threading.Thread(target=self.loop, daemon=True).start()
        threading.Thread(target=self.flusher, daemon=True).start()

    def loop(self):
        while self.running:
            try:
                s = socket.socket(socket.AF_UNIX)
                s.connect(str(SPEECH))
                s.sendall(bytes([ord("a"), 30]))
                f = s.makefile("rb")
                for raw in f:
                    line = raw.decode("utf-8", "replace").rstrip("\n")
                    event, _, payload = line.partition("\t")
                    if event == "partial" and payload.strip():
                        with self.lock:
                            self.speaking = True
                        self.on_partial(" ".join(self.parts + [payload.strip()]))
                    elif event == "transcribing":
                        self.ended = time.monotonic()
                    elif event == "final":
                        text = payload.strip()
                        with self.lock:
                            self.speaking = False
                            if text:
                                self.parts.append(text)
                                self.last_final = time.monotonic()
                                self.log.write("take", text=text)
                        break
                    elif event == "error":
                        self.log.write("take_error", reason=payload.strip())
                        time.sleep(0.3)
                        break
                s.close()
            except OSError as error:
                self.log.write("speech_unavailable", error=str(error))
                time.sleep(2)

    def flusher(self):
        while self.running:
            time.sleep(0.1)
            with self.lock:
                ready = self.parts and not self.speaking and time.monotonic() - self.last_final >= MERGE_GAP
                if ready:
                    text = " ".join(self.parts)
                    self.parts = []
                    ended = self.ended or time.monotonic()
            if ready:
                self.on_utterance(text, ended)


class Agent:
    def __init__(self):
        self.body = Body()
        self.log = Log()
        self.model = Model()
        self.screen = Screen(self.body)
        self.utterances = queue.Queue()
        self.steering = queue.Queue()
        self.abort = threading.Event()
        self.confirm = queue.Queue()
        self.running_task = None
        self.history = []
        self.apps = []

    def show(self, phase, text="", detail=""):
        self.body.status(phase, text, detail)

    def heard(self, text, ended):
        self.log.write("utterance", text=text, speech_end_ms=now_ms() - int((time.monotonic() - ended) * 1000))
        self.utterances.put((text, ended))

    def partial(self, text):
        if self.running_task is None:
            self.show("listening", f"“{short(text, 90)}”", "Listening · diagnostics are recorded")

    def run(self):
        self.show("starting", "Starting hands-free", "")
        enable_accessibility(self.log)
        try:
            self.body.call("lease", timeout=90)
        except BodyError as error:
            self.log.write("lease_refused", error=str(error))
            self.show("held", "Desktop control wasn't allowed", "Hands-free is off")
            time.sleep(3)
            return
        self.log.write("lease_active")
        try:
            self.apps = self.body.call("apps")
        except BodyError:
            self.apps = []
        self.idle()
        Listener(self.heard, self.partial, self.log)
        threading.Thread(target=self.events, daemon=True).start()
        while True:
            text, ended = self.utterances.get()
            if text is None:
                return
            self.dispatch(text, ended)

    def idle(self, text="Listening", detail="Say what to do · diagnostics are recorded"):
        self.show("listening", text, detail)

    def events(self):
        while True:
            event = self.body.events.get()
            kind = event.get("event")
            if kind in ("stop", "lease_ended"):
                self.log.write("end", reason=kind)
                self.abort.set()
                self.utterances.put((None, None))
                os._exit(0)
            elif kind == "confirm":
                self.confirm.put(bool(event.get("yes")))
            elif kind == "say":
                self.heard(event.get("text", ""), time.monotonic())

    def dispatch(self, text, ended):
        if is_stop(text):
            if self.running_task:
                self.abort.set()
                self.log.write("barge_in", text=text, effect="stop")
            else:
                self.idle("Stopped", "Say what to do")
            return
        if self.running_task:
            words = re.sub(r"[^a-z' ]", " ", text.lower()).strip()
            if self.awaiting_confirm and (words in YES or words in NO):
                self.confirm.put(words in YES)
                return
            self.steering.put(text)
            self.log.write("barge_in", text=text, effect="steer")
            self.show("heard", f"“{short(text, 90)}”", "Adjusting the current task")
            return
        if REPORTED.search(text):
            self.log.write("guard", text=text, guard="reported speech")
            self.show("held", "No action", "That sounded like something someone else said")
            time.sleep(1.2)
            self.idle()
            return
        self.abort.clear()
        while not self.steering.empty():
            self.steering.get_nowait()
        self.running_task = threading.Thread(target=self.task, args=(text, ended), daemon=True)
        self.running_task.start()

    awaiting_confirm = False

    def task(self, request, ended):
        started = time.monotonic()
        steps = []
        self.request, self.said_so_far = request, []
        try:
            self.screen.layout()
            start = self.screen.focused()
            self.scope = {start["address"]} if start else set()
        except BodyError:
            self.scope = set()
        self.log.write("task_start", request=request)
        self.show("heard", f"“{short(request, 90)}”", "Working out the first step")
        outcome, summary, first_action = "fail", "", None
        try:
            budget = MAX_STEPS
            index = 0
            while True:
                index += 1
                if index > budget:
                    outcome, summary = "fail", "Too many steps"
                    break
                if self.abort.is_set():
                    outcome, summary = "stopped", "Stopped"
                    break
                if time.monotonic() - started > TASK_SECONDS:
                    outcome, summary = "fail", "That took too long"
                    break
                said = []
                while not self.steering.empty():
                    said.append(self.steering.get_nowait())
                self.said_so_far += said
                if said:
                    budget = max(budget, index + STEPS_PER_ANSWER)
                t_observe = time.monotonic()
                observation, image, frame_name = self.observe()
                observe_ms = int((time.monotonic() - t_observe) * 1000)
                messages = self.messages(request, steps, said, observation, image)
                t0 = time.monotonic()
                try:
                    reply, usage, timings = self.model.chat(messages, SCHEMA)
                except Exception as error:  # network or model failure fails closed
                    self.log.write("model_error", error=str(error))
                    outcome, summary = "fail", "The model didn't answer"
                    break
                think_ms = int((time.monotonic() - t0) * 1000)
                action = reply.get("action") or {}
                say = (reply.get("say") or action.get("type", "")).strip()
                self.log.write("step", index=index, said=said, frame=frame_name, think_ms=think_ms,
                               prompt_ms=round(timings.get("prompt_ms", 0)), predict_ms=round(timings.get("predicted_ms", 0)),
                               observe_ms=observe_ms,
                               observation=reply.get("observation"), say=say, action=action,
                               prompt_tokens=usage.get("prompt_tokens"), completion_tokens=usage.get("completion_tokens"))
                kind = action.get("type")
                if kind == "ask":
                    answer = self.ask(say)
                    if answer is None:
                        outcome, summary = "ask", say
                        break
                    steps.append({"say": say, "action": action, "result": f"user answered: {answer}",
                                  "signature": "ask", "plan": reply.get("plan", "")})
                    self.said_so_far.append(answer)
                    budget = max(budget, index + STEPS_PER_ANSWER)
                    continue
                if kind in ("done", "fail"):
                    outcome, summary = kind, say
                    break
                self.show("working", f"Step {index} · {short(say, 60)}", short(reply.get("observation") or "", 120))
                if self.abort.is_set():
                    outcome, summary = "stopped", "Stopped"
                    break
                if not self.confirmed(action, say):
                    steps.append({"say": say, "action": action, "result": "user declined"})
                    outcome, summary = "declined", "Cancelled"
                    break
                signature = json.dumps(action, sort_keys=True)
                repeats = 0
                for previous in reversed(steps):
                    if previous.get("signature") != signature or "screen changed" in previous.get("result", ""):
                        break
                    repeats += 1
                if repeats >= 3:
                    outcome, summary = "ask", "I'm stuck: that step keeps changing nothing. What should I do?"
                    break
                same = sum(1 for _ in __import__("itertools").takewhile(
                    lambda previous: previous.get("signature") == signature, reversed(steps)))
                if same >= 1 and kind not in ("key", "scroll", "wait") or same >= 4:
                    steps.append({"say": say, "action": action, "signature": signature, "plan": reply.get("plan", ""),
                                  "result": "refused: you just did exactly this; do the next step instead "
                                            "(after clicking a field, type into it)"})
                    self.log.write("result", index=index, result=steps[-1]["result"])
                    if same >= 3:
                        outcome, summary = "ask", "I'm stuck repeating one step. What should I do?"
                        break
                    continue
                if first_action is None:
                    first_action = time.monotonic()
                    self.log.write("first_action", speech_end_to_action_ms=int((first_action - ended) * 1000))
                before = self.thumbnail()
                t_act = time.monotonic()
                result = self.execute(action)
                t_settle = time.monotonic()
                after = self.settle(action)
                self.log.write("timing", index=index, act_ms=int((t_settle - t_act) * 1000),
                               settle_ms=int((time.monotonic() - t_settle) * 1000))
                if before is not None and after is not None and kind not in ("wait",):
                    changed = changed_pixels(before, after) >= 6
                    result += " (screen changed)" if changed else " (no visible change)"
                steps.append({"say": say, "action": action, "result": result, "signature": signature,
                              "plan": reply.get("plan", "")})
                self.log.write("result", index=index, result=result, plan=reply.get("plan"))
        except Exception as error:
            self.log.write("crash", error=str(error), trace=traceback.format_exc())
            outcome, summary = "fail", "Something went wrong"
        total = time.monotonic() - started
        try:
            time.sleep(0.4)
            final, _ = self.screen.capture()
            self.log.write("final_frame", frame=self.log.frame(final))
        except BodyError:
            pass
        self.log.write("task_end", request=request, outcome=outcome, summary=summary, steps=len(steps),
                       seconds=round(total, 2))
        self.history.append({"request": request, "outcome": outcome, "summary": summary})
        self.history = self.history[-6:]
        phase = {"done": "done", "ask": "held", "stopped": "held"}.get(outcome, "held")
        self.show(phase, short(summary or outcome, 80), f"{len(steps)} steps · {total:.1f} s")
        self.running_task = None
        time.sleep(1.5 if outcome != "ask" else 0.2)
        if self.running_task is None:
            self.idle()

    def observe(self):
        windows = self.screen.layout()
        focused = self.screen.focused()
        try:
            elements = self.screen.tree(focused, limit=80)
        except Exception as error:
            self.log.write("tree_error", error=str(error))
            elements = []
        image, meta = self.screen.capture(scale=0.75)
        frame_name = self.log.frame(image)
        lw, lh = self.screen.logical_size()
        per = image.width / lw
        self.crop = None
        crop_image = None
        if focused:
            x, y = focused["at"]
            w, h = focused["size"]
            mx, my = self.screen.monitor["x"], self.screen.monitor["y"]
            left, top = max(0, x - mx), max(0, y - my)
            right, bottom = min(lw, x - mx + w), min(lh, y - my + h)
            if right - left > 40 and bottom - top > 40:
                self.crop = (mx + left, my + top, right - left, bottom - top)
                crop_image = image.crop((round(left * per), round(top * per), round(right * per), round(bottom * per)))
        lines = []
        for w in windows:
            lines.append(f"{self.screen.label(w)} {w.get('class')} — {short(w.get('title') or '', 70)}"
                         f"{' (focused)' if w.get('focused') else ''}")
        hints = []
        for e in elements:
            extra = (" " + ",".join(e["flags"])) if e["flags"] else ""
            value = f" value=“{e['value']}”" if e.get("value") else ""
            where = ""
            if self.crop:
                cx, cy, cw, ch = self.crop
                px = round((e["center"][0] - cx) / cw * 1000)
                py = round((e["center"][1] - cy) / ch * 1000)
                if 0 <= px <= 1000 and 0 <= py <= 1000:
                    where = f" at ({px},{py})"
            hints.append(f"{e['role']} “{e['name']}”{value}{extra}{where}")
        current = (f"FOCUSED: {self.screen.label(focused)} {focused.get('class')} — “{short(focused.get('title') or '', 90)}”"
                   if focused else "FOCUSED: nothing")
        text = (current + "\nWINDOWS:\n" + ("\n".join(lines) or "(none)") +
                "\nACCESSIBILITY HINTS for the focused window:\n" + ("\n".join(hints) or "(none; use the image)") +
                "\nAPPS: " + ", ".join(self.apps[:80]))
        return text, (crop_image, image), frame_name

    def messages(self, request, steps, said, observation, images):
        crop, screen = images
        history = "\n".join(f"- “{h['request']}” → {h['outcome']}: {h['summary']}" for h in self.history[-4:])
        done = "\n".join(f"{i}. {s['say']} → {json.dumps(s['action'])} → {s['result']}"
                         for i, s in enumerate(steps[-10:], max(1, len(steps) - 9)))
        plan = steps[-1].get("plan") if steps else ""
        last = steps[-1] if steps else None
        user = ((f"LAST STEP: {json.dumps(last['action'])} → {last['result']}\n\n" if last else "")
                + f"EARLIER REQUESTS:\n{history or '(none)'}\n\nREQUEST: “{request}”\n"
                + (f"YOUR PLAN: {plan}\n" if plan else "")
                + (f"USER ADDED OR CORRECTED (newest wins, applies to the whole task): "
                   f"{' / '.join('“' + s + '”' for s in self.said_so_far)}\n" if self.said_so_far else "")
                + (f"JUST NOW THE USER SAID: {' / '.join('“' + s + '”' for s in said)}\n" if said else "")
                + f"\nSTEPS SO FAR:\n{done or '(none)'}\n\n{observation}")
        content = []
        if crop is not None:
            data, _ = frame_jpeg(crop, 1280)
            content += [{"type": "text", "text": "FOCUSED WINDOW:"},
                        {"type": "image_url", "image_url": {"url": "data:image/jpeg;base64," + base64.b64encode(data).decode()}}]
        else:
            content += [{"type": "text", "text": "FOCUSED WINDOW: (none; use screen coordinates)"}]
        data, _ = frame_jpeg(screen, 768)
        content += [{"type": "text", "text": "WHOLE SCREEN:"},
                    {"type": "image_url", "image_url": {"url": "data:image/jpeg;base64," + base64.b64encode(data).decode()}},
                    {"type": "text", "text": user}]
        return [{"role": "system", "content": SYSTEM}, {"role": "user", "content": content}]

    def confirmed(self, action, say):
        target = None
        if action.get("x") is not None and action.get("type") in ("click", "double_click", "type"):
            try:
                _, target = self.point(action)
            except BodyError:
                target = None
        names = " ".join(filter(None, [say, action.get("text") if action.get("type") == "key" else "",
                                       target["name"] if target else "", action.get("keys", "")]))
        risky = bool(action.get("risky")) or bool(RISKY.search(names)) or \
            (action.get("type") == "window" and action.get("op") == "close")
        if not risky:
            return True
        while not self.confirm.empty():
            self.confirm.get_nowait()
        self.awaiting_confirm = True
        self.show("confirm", f"{short(say, 60)}?", "Say “yes” or “no”, or use the buttons")
        self.log.write("confirm_asked", say=say, action=action)
        try:
            answer = self.confirm.get(timeout=30)
        except queue.Empty:
            answer = False
        finally:
            self.awaiting_confirm = False
        self.log.write("confirm_answer", yes=answer)
        return answer

    def point(self, action, prefix=""):
        """Normalized input coordinates for an action's target, and the accessible element there."""
        x, y = action.get(prefix + "x"), action.get(prefix + "y")
        if x is None or y is None:
            raise BodyError("missing target")
        x, y = min(max(float(x), 0), 999), min(max(float(y), 0), 999)
        if action.get("screen") or self.crop is None:
            lw, lh = self.screen.logical_size()
            lx, ly = self.screen.monitor["x"] + x / 1000 * lw, self.screen.monitor["y"] + y / 1000 * lh
        else:
            cx, cy, cw, ch = self.crop
            lx, ly = cx + x / 1000 * cw, cy + y / 1000 * ch
        return self.screen.normalized(lx, ly), self.screen.element_at(lx, ly)

    def execute(self, action):
        kind = action.get("type")
        try:
            if kind in ("click", "double_click", "right_click"):
                (nx, ny), _ = self.point(action)
                tool = {"click": "computer_click", "double_click": "computer_double_click",
                        "right_click": "computer_right_click"}[kind]
                self.body.call("input", tool=tool, arguments={"x": nx, "y": ny})
                self.focus_moved = time.monotonic()
                time.sleep(0.15)
                self.screen.layout()
                clicked = self.screen.focused()
                if clicked:
                    # A deliberate click picks the window to work in.
                    self.scope.add(clicked["address"])
                return "ok"
            if kind in ("type", "key"):
                refusal = self.keyboard_scope()
                if refusal:
                    return refusal
            if kind == "type":
                text = action.get("text") or ""
                if not text:
                    return "nothing to type"
                if action.get("x") is not None:
                    (nx, ny), element = self.point(action)
                    if element and element["role"] == "password text":
                        return "refused: password field"
                    self.body.call("input", tool="computer_click", arguments={"x": nx, "y": ny})
                    time.sleep(0.15)
                else:
                    focused = next((e for e in self.screen.elements.values() if "focused" in e["flags"]), None)
                    if focused and focused["role"] == "password text":
                        return "refused: password field"
                    editable = focused and ("editable" in focused["flags"] or focused["role"] in
                                            ("entry", "text", "document text", "combo box", "spin button"))
                    if self.screen.elements and not editable and not self.recent_focus_key():
                        return "refused: no text field is focused; click one first or pass its id"
                for start in range(0, len(text), 200):
                    self.body.call("input", tool="computer_type", arguments={"text": text[start:start + 200]})
                if action.get("submit"):
                    self.body.call("input", tool="computer_key", arguments={"key": "Enter"})
                return "typed"
            if kind == "key":
                if (normalize_key(action.get("keys") or "") or "").lower() in ("ctrl+l", "f6", "alt+d", "tab"):
                    self.focus_moved = time.monotonic()
                keys = [normalize_key(k) for k in (action.get("keys") or "").split(",") if k.strip()][:6]
                if not keys or None in keys:
                    return f"error: unknown key in {action.get('keys')!r}"
                asked = " ".join([self.request] + self.said_so_far).lower()
                if any(k.lower() in ("ctrl+s", "ctrl+shift+s") for k in keys) and "save" not in asked:
                    return "refused: the user did not ask to save"
                for key in keys:
                    self.body.call("input", tool="computer_key", arguments={"key": key})
                return "ok"
            if kind == "scroll":
                if action.get("x") is not None:
                    (nx, ny), _ = self.point(action)
                    self.body.call("input", tool="computer_move", arguments={"x": nx, "y": ny})
                amount = max(-12, min(12, int(action.get("amount") or 3))) or 3
                self.body.call("input", tool="computer_scroll", arguments={"x": 0, "y": amount})
                return "ok"
            if kind == "drag":
                (fx, fy), _ = self.point(action)
                (tx, ty), _ = self.point(action, "to_")
                self.body.call("input", tool="computer_drag", arguments={"x": fx, "y": fy, "to_x": tx, "to_y": ty})
                return "ok"
            if kind == "open_app":
                before = {w["address"] for w in self.screen.layout()}
                self.body.call("open", app=action.get("app") or "")
                for _ in range(20):
                    time.sleep(0.25)
                    focused = self.screen.focused() if self.screen.layout() else None
                    if focused and focused["address"] not in before:
                        self.scope.add(focused["address"])
                        break
                else:
                    focused = self.screen.focused()
                    if focused:
                        # A single-instance app brings its existing window forward.
                        self.scope.add(focused["address"])
                return "opened"
            if kind == "focus_window":
                window = self.window(action)
                self.body.call("window", address=window["address"], action="focus")
                self.scope.add(window["address"])
                return "focused"
            if kind == "window":
                return self.window_op(action)
            if kind == "wait":
                time.sleep(max(0.2, min(3.0, float(action.get("seconds") or 1))))
                return "waited"
            return f"unknown action {kind}"
        except BodyError as error:
            return f"error: {error}"

    def keyboard_scope(self):
        """Typing goes only to windows this task started in, focused or opened, and never to
        chat, mail, password or terminal apps unless the user named them."""
        self.screen.layout()
        window = self.screen.focused()
        if window is None:
            return "refused: no window is focused"
        words = " ".join([self.request] + self.said_so_far).lower()
        cls = (window.get("class") or "").lower()
        if SENSITIVE.search(cls) and not any(part and part in words for part in re.split(r"[.\-_]", cls)
                                              if len(part) > 3 and part not in ("enzim", "enzui", "github", "enzimos")):
            return f"refused: {window.get('class')} is not part of this request"
        if window.get("address") not in self.scope:
            return f"refused: {window.get('class')} was not opened or focused for this task; focus the right window first"
        return None

    def recent_focus_key(self):
        """True right after Ctrl+L or a click, when the tree may not show the new focus yet."""
        return time.monotonic() - getattr(self, "focus_moved", 0) < 4

    def window(self, action):
        window = self.screen.by_label(action.get("window"))
        if window is None:
            raise BodyError("no such window")
        return window

    def window_op(self, action):
        window = self.window(action)
        op = action.get("op")
        address = window["address"]
        lw, lh = self.screen.logical_size()
        mx, my = self.screen.monitor["x"], self.screen.monitor["y"]
        if op in ("left_half", "right_half"):
            if not window.get("floating"):
                self.body.call("window", address=address, action="float")
            x = mx if op == "left_half" else mx + round(lw / 2)
            self.body.call("window", address=address, action="resize", width=round(lw / 2) - 8, height=round(lh) - 60)
            self.body.call("window", address=address, action="move", x=x + 4, y=my + 48)
            return "tiled"
        arguments = {}
        if op == "move":
            arguments = {"x": int(action.get("x") or 0), "y": int(action.get("y") or 0)}
        elif op == "resize":
            arguments = {"width": int(action.get("width") or 800), "height": int(action.get("height") or 600)}
        self.body.call("window", address=address, action=op, **arguments)
        return "ok"

    def thumbnail(self):
        try:
            image, _ = self.screen.capture(scale=0.25)
        except BodyError:
            return None
        return image.convert("L").resize((480, 300))

    def settle(self, action):
        """Wait until the screen stops changing (or a short limit); returns the last thumbnail."""
        kind = action.get("type")
        if kind == "wait":
            return self.thumbnail()
        time.sleep(0.12 if kind in ("key", "type") else 0.25)
        previous = None
        deadline = time.monotonic() + (2.5 if kind in ("open_app", "focus_window") else 1.2)
        while time.monotonic() < deadline:
            current = self.thumbnail()
            if current is None:
                return previous
            if previous is not None and changed_pixels(current, previous) < 6:
                return current
            previous = current
        return previous

    def ask(self, question):
        """Shows a question and waits for the spoken answer; None when nobody answers."""
        self.show("held", short(question, 90), "Answer by voice · or say stop")
        self.log.write("ask", question=question)
        self.asking = True
        try:
            answer = self.steering.get(timeout=60)
        except queue.Empty:
            return None
        finally:
            self.asking = False
        self.log.write("answer", text=answer)
        self.show("heard", f"“{short(answer, 90)}”", "Continuing")
        return answer


def changed_pixels(a, b):
    """How many thumbnail pixels changed noticeably (a digit in a calculator display counts)."""
    difference = ImageChops.difference(a, b).point(lambda v: 255 if v > 28 else 0)
    return difference.histogram()[255]


def enable_accessibility(log):
    """Apps publish their accessibility trees only while assistive technology is on."""
    try:
        bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
        bus.call_sync("org.a11y.Bus", "/org/a11y/bus", "org.freedesktop.DBus.Properties", "Set",
                      GLib.Variant("(ssv)", ("org.a11y.Status", "IsEnabled", GLib.Variant("b", True))),
                      None, Gio.DBusCallFlags.NONE, 2000, None)
    except GLib.Error as error:
        log.write("a11y_unavailable", error=str(error))


def main():
    agent = Agent()
    agent.log.write("start", pid=os.getpid())
    agent.run()


if __name__ == "__main__":
    main()
