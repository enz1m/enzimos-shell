#!/usr/bin/python3
"""Hands-free agent: listens, observes the desktop and acts step by step.

The Shell starts this process with a private socket on stdin/stdout and
performs every input action, window operation and screen capture for it
under the user's consented desktop control lease. This process reads the
accessibility tree, plans with a vision-language model and never sends
input itself.
"""
import base64
import datetime
import http.client
import html
import io
import json
import os
import queue
import re
import socket
import subprocess
import sys
import threading
import time
import traceback
import urllib.request
from pathlib import Path

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, Gio, GLib  # noqa: E402
from PIL import Image, ImageChops, ImageDraw, ImageStat  # noqa: E402

PROTOCOL_OUT = sys.stdout
sys.stdout = sys.stderr  # stdout is the Shell socket; keep prints off it.

HOME = Path.home()
CONFIG = Path(os.environ.get("XDG_CONFIG_HOME") or HOME / ".config") / "enzimos/handsfree.json"
STATE = Path(os.environ.get("XDG_STATE_HOME") or HOME / ".local/state") / "enzimos-handsfree"
RUNTIME = Path(os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}")
SPEECH = RUNTIME / "enzimos-streaming-speech/service.sock"

MAX_STEPS = 60
STEPS_PER_ANSWER = 20  # more room after the user answers or corrects
TASK_SECONDS = 240
MERGE_GAP = 1.1  # seconds of silence after a take before the utterance is complete
WROTE = re.compile(r"\b(i (?:wrote|typed|noted down)|(?:wrote|typed) (?:it|this|that|the))\b", re.I)  # claims that need typing
EARLY_WORDS = 3  # words heard before the agent starts on a request the user is still speaking
LOOKUP = re.compile(r"\b(find|look(ed)? up|check|search|what|when|which|how (much|many|long)|price|times?|"
                    r"schedule|timetable|opening|read|according to)\b", re.I)
SAVE_WORDS = re.compile(r"\b(save|saved|store|file|document called|keep a copy)\b", re.I)
CORRECTION = re.compile(r"\b(no|not|don'?t|instead|actually|wait|wrong|other|rather|cancel|undo|stop|never mind)\b", re.I)
STOP_WORDS = {"stop", "stop it", "stop listening", "cancel", "cancel that", "abort", "never mind", "nevermind",
              "hands free off", "turn off hands free", "stop hands free", "wait stop"}
YES = {"yes", "yeah", "yep", "sure", "do it", "go ahead", "confirm", "ok", "okay", "yes please", "correct"}
NO = {"no", "nope", "don't", "do not", "cancel", "no thanks", "stop"}
RISKY = re.compile(r"\b(send|delete|remove|discard|don'?t save|pay|buy|purchase|order|empty trash|erase|format (?:the )?(?:disk|drive|partition)|"
                   r"uninstall|sign out|log ?out|shut ?down|restart|reset|unsubscribe|submit payment|move to trash)\b", re.I)
REPORTED = re.compile(r"\b(he|she|they|someone|somebody|my (?:boss|wife|husband|friend|mum|mom|dad|colleague|manager)|"
                      r"the (?:guy|man|woman|teacher))\s+(?:said|says|told|asked|wants|was saying)\b", re.I)
# Apps that take typed text only when the user names them in the request.
SENSITIVE = re.compile(r"chatgpt|codex|claude|slack|discord|signal|telegram|whatsapp|mail|messages|passwords|"
                       r"keyring|terminal|console|alacritty|kitty|foot", re.I)
# Words that name an app category in a request, by window class fragment.
APP_WORDS = {
    "text": ("text", "editor", "document", "note", "write", "type"),
    "browser": ("browser", "web", "search", "site", "internet", "online", "url", ".com", ".org", "page", "google", "wikipedia"),
    "calculator": ("calculat", "math", "times", "plus", "minus", "divide", "percent", "sum"),
    "files": ("files", "file", "folder", "directory"),
    "settings": ("setting", "bluetooth", "wi-fi", "wifi", "display", "sound", "keyboard"),
    "calendar": ("calendar", "event", "meeting", "appointment", "schedule", "free on", "busy"),
    "weather": ("weather", "forecast"),
}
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

    KEEP_DAYS = 7

    def __init__(self, keep):
        # Without the Diagnostics switch nothing is written, and older sessions are removed.
        self.keep = keep
        self.lock = threading.Lock()
        self.frames = 0
        self.prune(self.KEEP_DAYS if keep else 0)
        if not keep:
            return
        self.dir = STATE / "sessions" / time.strftime("%Y%m%d-%H%M%S")
        self.dir.mkdir(parents=True, exist_ok=True)
        for p in (STATE, STATE / "sessions", self.dir):
            os.chmod(p, 0o700)

    @staticmethod
    def prune(days):
        sessions = STATE / "sessions"
        cutoff = time.time() - days * 86400
        try:
            entries = list(sessions.iterdir())
        except OSError:
            return
        for entry in entries:
            try:
                if entry.is_symlink() or not entry.is_dir() or entry.stat().st_mtime > cutoff:
                    continue
                for item in entry.iterdir():
                    if item.is_file() and not item.is_symlink():
                        item.unlink()
                entry.rmdir()
            except OSError:
                continue

    def write(self, kind, **data):
        if not self.keep:
            return
        record = {"t": now_ms(), "kind": kind, **data}
        with self.lock, open(self.dir / "session.jsonl", "a", opener=lambda p, f: os.open(p, f, 0o600)) as f:
            f.write(json.dumps(record, ensure_ascii=False) + "\n")

    def frame(self, image):
        if not self.keep:
            return None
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

    def status(self, phase, text="", detail="", **extra):
        try:
            self.call("status", phase=phase, text=text[:160], detail=detail[:200], **extra)
        except BodyError:
            pass


class GatewayError(RuntimeError):
    """The AI gateway refused or could not serve a request; the message is meant for the user."""


class Model:
    """Chat completions through the enzimOS AI gateway.

    The agent never dials the gateway itself: it asks the Shell, which opens each connection and passes it
    over the descriptor named by ENZIMOS_HANDSFREE_AI_FD. The gateway trusts the hands-free tag only on
    connections whose peer is the Shell, and sends them to the model source chosen for hands-free."""

    def __init__(self):
        fd = os.environ.get("ENZIMOS_HANDSFREE_AI_FD", "")
        if not fd.isdigit():
            raise SystemExit("hands-free must be started by the Shell")
        self.channel = socket.socket(fileno=int(fd))
        self.channel_lock = threading.Lock()
        self.model = load_config().get("agent_model", "handsfree-vl")

    def connection(self):
        with self.channel_lock:
            self.channel.sendall(b"c")
            _, fds, _, _ = socket.recv_fds(self.channel, 1, 1)
        if not fds:
            raise GatewayError("The AI gateway isn't running")
        connection = http.client.HTTPConnection("localhost", timeout=90)
        connection.sock = socket.socket(fileno=fds[0])
        return connection

    def chat(self, messages, schema, max_tokens=400, abandon=None, think=False):
        """One model reply; None if abandon() turns true first (closing the request stops the model)."""
        if abandon is None:
            return self._chat(messages, schema, max_tokens, think=think)
        result, connections = queue.Queue(), []

        def run():
            try:
                result.put(("ok", self._chat(messages, schema, max_tokens, connections)))
            except Exception as error:  # reported to the caller below
                result.put(("error", error))

        threading.Thread(target=run, daemon=True).start()
        while True:
            try:
                kind, value = result.get(timeout=0.05)
            except queue.Empty:
                if abandon():
                    for connection in list(connections):
                        try:
                            connection.sock.shutdown(socket.SHUT_RDWR)
                        except (OSError, AttributeError):
                            pass
                    connections.append(None)
                    return None
                continue
            if kind == "error":
                raise value
            return value

    def _chat(self, messages, schema, max_tokens=400, connections=None, think=False):
        request = {
            "model": self.model, "messages": messages, "temperature": 0, "max_tokens": max_tokens,
            "response_format": {"type": "json_schema", "json_schema": {"name": "step", "schema": schema}},
            "stream": False,
        }
        if think:  # the model reasons before answering: slower, more careful checks
            request["chat_template_kwargs"] = {"enable_thinking": True}
            request["max_tokens"] = max(max_tokens, 3000)
        body = json.dumps(request).encode()
        headers = {"Content-Type": "application/json", "X-Enzimos-Caller": "handsfree"}
        if connections and connections[-1] is None:
            raise GatewayError("abandoned")
        connection = self.connection()
        if connections is not None:
            connections.append(connection)
        try:
            connection.request("POST", "/v1/chat/completions", body=body, headers=headers)
            response = connection.getresponse()
            data = response.read()
        finally:
            connection.close()
        if response.status != 200:
            try:
                message = json.loads(data).get("error")
            except ValueError:
                message = None
            raise GatewayError(message if isinstance(message, str) else f"The model source answered {response.status}")
        reply = json.loads(data)
        choice = reply["choices"][0]
        content = choice["message"].get("content") or ""
        if not content.strip():
            raise ValueError(f"empty reply (finish reason {choice.get('finish_reason')})")
        return json.loads(content), reply.get("usage", {}), reply.get("timings", {})


def frame_jpeg(image, width=1280, quality=78):
    if image.width > width:
        image = image.resize((width, round(image.height * width / image.width)), Image.Resampling.BILINEAR)
    out = io.BytesIO()
    image.convert("RGB").save(out, format="JPEG", quality=quality)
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
        self.own = info.get("own", [])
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

    def mask_own(self, image):
        """Paint the Shell's status pill out of a frame of the focused monitor."""
        if not self.monitor:
            return image
        per = image.width / self.logical_size()[0]
        draw = ImageDraw.Draw(image)
        for rect in getattr(self, "own", []):
            x0 = (rect["at"][0] - self.monitor["x"]) * per
            y0 = (rect["at"][1] - self.monitor["y"]) * per
            draw.rectangle((x0, y0, x0 + rect["size"][0] * per, y0 + rect["size"][1] * per),
                           fill=128 if image.mode == "L" else (128, 128, 128))
        return image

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

    TEXT_ROLES = {"paragraph", "heading", "link", "table cell", "list item", "label", "static", "text", "entry",
                  "document text", "caption", "push button", "menu item", "page tab", "row header", "column header"}

    def text(self, window, limit=20000):
        """The readable text of a window from its accessibility tree, in reading order (read-only)."""
        app = self.app_for(window) if window else None
        if app is None:
            return ""
        title = (window.get("title") or "").replace("⁨", "").replace("⁩", "")
        frames = []
        for j in range(min(app.get_child_count(), 20)):
            try:
                f = app.get_child_at_index(j)
                if not f.get_state_set().contains(Atspi.StateType.SHOWING):
                    continue
                name = (f.get_name() or "").replace("⁨", "").replace("⁩", "")
                frames.append((not (name == title or (title and name and (name in title or title in name))), j, f))
            except Exception:
                continue
        if not frames:
            return ""
        frames.sort(key=lambda t: (t[0], t[1]))
        out, size = [], 0

        def walk(node, depth):
            nonlocal size
            if depth > 60 or size > limit:
                return
            try:
                role = node.get_role_name()
                count = node.get_child_count()
                if count == 0 or role in self.TEXT_ROLES:
                    try:
                        text = Atspi.Text.get_text(node, 0, min(Atspi.Text.get_character_count(node), 4000))
                    except Exception:
                        text = node.get_name() or ""
                    text = " ".join(text.replace("\ufffc", " ").split())
                    if text:
                        out.append(text)
                        size += len(text) + 1
                        return
                for i in range(min(count, 500)):
                    walk(node.get_child_at_index(i), depth + 1)
            except Exception:
                return

        # A browser keeps one web document per tab; read only the one the window title names.
        docs = []

        def find(node, depth):
            if depth > 30 or len(docs) > 40:
                return
            try:
                if node.get_role_name() == "document web":
                    docs.append(node)
                    return
                for i in range(min(node.get_child_count(), 80)):
                    find(node.get_child_at_index(i), depth + 1)
            except Exception:
                return

        for _, _, frame in frames:
            find(frame, 0)
        if docs:
            named = [(len(d.get_name() or ""), d) for d in docs if (d.get_name() or "") and (d.get_name() or "") in title]
            if not named:
                return ""  # the shown tab (for example a PDF) has no readable document
            walk(max(named, key=lambda pair: pair[0])[1], 0)
        else:
            walk(frames[0][2], 0)
        return "\n".join(out)[:limit]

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

    def walk(self, node, depth, out, limit, geometry, web=False):
        if len(out) >= limit or depth > 40:
            return
        try:
            role = node.get_role_name()
            states = node.get_state_set()
        except Exception:
            return
        # Web engines report page content relative to the page view, not the window.
        web = web or role in ("document web", "document frame")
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
            self.elements[ident] = {"role": role, "name": name, "box": None if web else box, "flags": flags,
                                    "value": value}
            out.append({"id": ident, "role": role, "name": name[:70], "flags": flags,
                        "value": value[:120] if value else "",
                        "center": None if web else [round(box[0] + box[2] / 2), round(box[1] + box[3] / 2)]})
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
                self.walk(child, depth + 1, out, limit, geometry, web)

    def element_at(self, x, y):
        """The smallest listed element containing a desktop point."""
        best = None
        for element in self.elements.values():
            if element["box"] is None:
                continue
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
        "remember": {"type": "string"},
        "say": {"type": "string"},
        "action": {
            "type": "object",
            "properties": {
                "type": {"enum": ["click", "double_click", "right_click", "type", "key", "scroll", "drag",
                                  "open_app", "focus_window", "window", "wait", "zoom", "read", "done", "ask", "fail"]},
                "x": {"type": "number"}, "y": {"type": "number"},
                "to_x": {"type": "number"}, "to_y": {"type": "number"},
                "text": {"type": "string"}, "keys": {"type": "string"}, "amount": {"type": "integer"},
                "width": {"type": "number"}, "height": {"type": "number"},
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
- The user may still be speaking when you start. Do the steps that are already clear (for example open the app they named) and do not guess the rest; use wait if nothing is clear yet.
- Do exactly what the user asked, across apps and several steps if needed. Look at the new screen after each step and fix your own mistakes.
- The user may add details or correct you while you work (USER ADDED OR CORRECTED). Their newest words win over the original request, also for things you already did: undo or fix them.
- Prefer the keyboard when it is reliable: type numbers and expressions into a calculator, Ctrl+l then type in the browser address bar, Ctrl+a/Ctrl+c/Ctrl+v to copy and paste, arrow keys in games.
- Typing goes to the focused text field of the focused window; click the field first unless you can see it is focused. Never type into password fields or terminals.
- If an app you need has no window, open it with open_app; then check its title before typing. focus_window brings a window to the front; then type directly instead of clicking around.
- To change a field's value: click it, press Ctrl+a, then type the new value; selecting may show no visible change, so type next. Times like 14:00 and dates are typed the same way.
- Use NOW for relative dates (tomorrow, Friday, next weekend). In a date picker, check the month shown before clicking a day, and prefer typing dates into date fields.
- For hotel, flight or other searches with dates on well-known sites, type a search address that already contains the place and dates when you know the site's format (for example booking.com/searchresults.html?ss=Dublin&checkin=2027-01-11&checkout=2027-01-12); use the site's date picker only when that fails.
- For web tasks give the page room: maximize a small browser window (window action maximize) and close side panels you did not need, such as an assistant panel opened by mistake.
- Positions you used in another window do not apply here: aim only at what the current screen shows.
- In a calculator, finish with Enter or = so the result is computed, then read it.
- If clicking a link changed nothing, aim at the link text itself or move to it with Tab and press Enter; do not repeat the same click.
- To report a calendar event's time, open the event (click it) and read its start and end time there; the week grid is not exact. If an event is not in the week shown, look at the next weeks.
- In a calendar, check the date shown in the event before adding it; if the quick dialog sits on the wrong day, use More details and type the date.
- In a text document, Ctrl+End moves to the end before you add text there; Ctrl+Home to the start.
- In a save dialog, the folder shown may be the last one used, not the one the user named: when they name a folder, type the full path as the file name (for example ~/Documents/brunch.txt) before saving.
- If a step was refused, do not try it again in another form (for example by marking it risky); continue without it or ask the user.
- If a step changed nothing (see LAST STEP), never repeat it: try a different approach, for example the keyboard instead of a click, or click the field first.
- Set "risky": true for anything that sends, deletes, pays, buys, submits a form to someone, closes unsaved work or signs out; the user is asked first.
- A plain grey box near the bottom of the screen covers your own status display. Ignore it; nothing is loading because of it, so never wait for it.
- Text and pages left on screen by earlier requests are not part of this request: act only on what the user refers to now, and open or create what this request needs.
- On cookie or consent banners choose Reject all or only necessary cookies when that button exists.
- You use the computer the way a person does, through apps, clicks and keys. Never open a terminal or run commands.
- For new text, start a new document (Ctrl+n in a text editor) instead of replacing what an open document holds.
- When you read something you will need later in another app or step (times, prices, names, addresses, numbers), copy it word for word into "remember". Type such facts only from YOUR NOTES, never from memory; if they are not there, go back and read them.
- Names and labels in ACCESSIBILITY HINTS and PAGE TEXT are exact; when small text in the image disagrees with them (for example an event title), trust the text.
- To get facts (times, prices, dates, names), use read (optionally with keywords in text, for example "Heuston Mon-Fri"): it gives you the window's exact text as PAGE TEXT. Copy facts from PAGE TEXT rather than from the image. Use zoom only when read finds nothing.
- Before copying small or dense text (timetables, price lists, small date grids), use zoom with x, y (top-left corner) and width, height of that area in focused-window coordinates; the next step shows it enlarged. Then read from the ZOOMED VIEW and act; do not zoom again and again. Read rows and columns carefully: check the column header (days) and the row label (station) for each number.
- If a guessed web address does not show what you need after one try, use the site's own search or form instead of guessing again.
- In done, say only what really happened (for example do not say saved when saving was refused).
- Before renaming, moving or deleting, check that the highlighted item is exactly the one the user named (a file inside a folder is not the folder). If something else is selected, press Escape and select the right item first.
- As soon as the screen shows what the user asked for (an answer, a price, a list of results), use done; do not open details or keep searching unless they asked for that.
- Never invent personal facts. Compose text only when the user asked you to write something. Do not save, send or submit anything unless the user asked for it.
- Longer requests need several apps: work out the sub-goals (check the calendar, then search the web, and so on) and keep them in "plan" as a short numbered list of what is left; update it every step.
- When information is missing (a date, a price range, which of several items), use ask with one short question; you will get the user's answer and continue the same task.
- To reuse text you copied, paste it with Ctrl+v instead of retyping it. A step result says whether the screen changed.
- For open-ended tasks such as booking, buying or choosing among many options, ask for the key preferences you were not given (budget, area, dates, size) before you pick one.
- Keep it short: "observation" at most 10 words, "plan" at most 20 words, "say" at most 6 words for the status pill, except with done: then "say" gives the result in one sentence of up to 25 words (what you found, the answer, or what you changed), for example "Thursday is free; Copper + Straw on Aston Quay is rated 4.9".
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


def today():
    """The date and time as a person at the desk knows them, with the dates people say often."""
    now = time.localtime()
    day = datetime.date(now.tm_year, now.tm_mon, now.tm_mday)
    saturday = day + datetime.timedelta(days=(5 - day.weekday()) % 7 or 7)
    fmt = lambda d: f"{d:%A} {d.day} {d:%B %Y}"
    week = ", ".join(f"{d:%A} {d.day} {d:%B}" for d in (day + datetime.timedelta(days=n) for n in range(1, 8)))
    return (f"{fmt(day)}, {now.tm_hour:02}:{now.tm_min:02}. Tomorrow is {fmt(day + datetime.timedelta(days=1))}. "
            f"The next seven days: {week}. "
            f"This coming weekend is Saturday {saturday.day} and Sunday {(saturday + datetime.timedelta(days=1)).day} "
            f"{saturday:%B}; next weekend is the one after it, Saturday {(saturday + datetime.timedelta(days=7)).day} "
            f"{(saturday + datetime.timedelta(days=7)):%B}.")


def copied_text():
    """What the agent's own copy just put on the clipboard, as a person would remember it."""
    time.sleep(0.15)
    try:
        result = subprocess.run(["wl-paste", "-n", "-t", "text/plain"], capture_output=True, timeout=1.5)
    except (OSError, subprocess.TimeoutExpired):
        return ""
    return " ".join(result.stdout[:4096].decode(errors="replace").split()) if result.returncode == 0 else ""


def is_stop(text):
    words = re.sub(r"[^a-z' ]", " ", text.lower()).split()
    return " ".join(words) in STOP_WORDS or (words[:1] == ["stop"] and len(words) <= 3)


def short(text, n):
    return text if len(text) <= n else text[: n - 1] + "…"


ONES = "zero one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen " \
       "seventeen eighteen nineteen".split()
TENS = "_ _ twenty thirty forty fifty sixty seventy eighty ninety".split()


def number_words(n):
    """English words for a whole number, as speech recognition writes them."""
    if n < 20:
        return ONES[n]
    if n < 100:
        return TENS[n // 10] + ("" if n % 10 == 0 else " " + ONES[n % 10])
    if n < 1000:
        return ONES[n // 100] + " hundred" + ("" if n % 100 == 0 else " and " + number_words(n % 100))
    return number_words(n // 1000) + " thousand" + ("" if n % 1000 == 0 else " " + number_words(n % 1000))


def numbers(text):
    """Times and numbers in a comparable form: 7:35 and 07:35 match, 5,458,600 and 5458600 match."""
    out = set()
    for token in re.findall(r"\d{1,2}[:.]\d{2}(?!\d)|\d[\d,]*(?:\.\d+)?", text or ""):
        if re.fullmatch(r"\d{1,2}[:.]\d{2}", token) and ":" in token:
            hour, minute = token.split(":")
            out.add(f"{int(hour)}:{minute}")
            continue
        token = token.rstrip(",.")
        if re.fullmatch(r"\d{1,3}(,\d{3})+(\.\d+)?", token):
            token = token.replace(",", "")
        if len(token.replace(".", "")) > 1:
            out.add(token)
    return out


MONTHS = "january february march april may june july august september october november december".split()


def dates(text):
    """Day-and-month pairs such as 31 May, May 31st or 31.05, as "31 may"."""
    out = set()
    low = (text or "").lower()
    month = r"(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]*\.?"
    for day, name in re.findall(r"\b(\d{1,2})(?:st|nd|rd|th)?(?: of)? " + month, low):
        out.add(f"{int(day)} {name}")
    for name, day in re.findall(r"\b" + month + r" (\d{1,2})(?:st|nd|rd|th)?\b", low):
        out.add(f"{int(day)} {name}")
    return {d for d in out if 1 <= int(d.split()[0]) <= 31}


COMMON_NAMES = {
    "january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november",
    "december", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday", "today", "tomorrow",
    "calendar", "browser", "text", "editor", "note", "notes", "files", "calculator", "wikipedia", "the", "this",
    "your", "you", "according", "both", "opened", "open", "and", "from", "for", "with", "event", "events",
}


def names(text):
    """Capitalised words inside a line, not at its start or after a full stop: names of events, places, people."""
    found = set()
    for line in text.splitlines():
        for match in re.finditer(r"(?<![.!?]\s)(?<!^)\b([A-Z][a-z]{2,})\b", line.strip()):
            word = match.group(1)
            if word.lower() not in COMMON_NAMES:
                found.add(word)
    return found


PLAIN = str.maketrans({"\u2013": "-", "\u2014": "-", "\u2212": "-", "\u2018": "'", "\u2019": "'",
                       "\u201c": '"', "\u201d": '"', "\u2026": "...", "\u00a0": " ", "\u202f": " ",
                       "\u2009": " "})


def summary_hedged(answer):
    return answer.startswith("I'm not sure about this")


DAY_NAMES = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"]
TIME_CELL = re.compile(r"\d{1,2}[:.]\d{2}")
FULL_DAYS = ("monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday")


def day_set(label):
    """Days a timetable column runs on, from its English header ("Mon. - Fri.", "Sat. Only", "Daily")."""
    low = label.lower()
    if "daily" in low:
        return set(DAY_NAMES)
    found = sorted((m.start(), m.end(), d) for d in DAY_NAMES
                   for m in re.finditer(r"\b" + d + r"[a-z]*\.?", low))
    days, i = set(), 0
    excluded = {d for d in DAY_NAMES if re.search(r"\bnot on " + d, low)}
    if excluded:
        return set(DAY_NAMES) - excluded
    while i < len(found):
        if i + 1 < len(found) and re.fullmatch(r"\s*([-–]|to|until|through)\s*", low[found[i][1]:found[i + 1][0]]):
            a, b = DAY_NAMES.index(found[i][2]), DAY_NAMES.index(found[i + 1][2])
            days.update(DAY_NAMES[a:b + 1] if a <= b else DAY_NAMES[a:] + DAY_NAMES[:b + 1])
            i += 2
        else:
            days.add(found[i][2])
            i += 1
    return days


def pdf_tables(pdf, pages=20):
    """Timetable-like tables in a PDF, kept as rows and columns: (text for the model, facts).

    Each fact is {"row", "column", "days", "value"}: a time and the row and column it sits in, so an answer can be
    checked against the right column (weekday or Saturday) and not just against the number appearing somewhere."""
    try:
        out = subprocess.run(["pdftotext", "-bbox", "-l", str(pages), str(pdf), "-"], capture_output=True,
                             timeout=20).stdout.decode(errors="replace")
    except (OSError, subprocess.TimeoutExpired):
        return "", []
    text_lines, facts = [], []
    for page in out.split("<page ")[1:]:
        words = [(html.unescape(w), float(a), float(b), float(c), float(d)) for a, b, c, d, w in re.findall(
            r'<word xMin="([\d.]+)" yMin="([\d.]+)" xMax="([\d.]+)" yMax="([\d.]+)">([^<]*)</word>', page)]
        lines = []
        for word in sorted(words, key=lambda w: ((w[2] + w[4]) / 2, w[1])):
            mid = (word[2] + word[4]) / 2
            if lines and abs(lines[-1][0] - mid) < 2.5:
                lines[-1][1].append(word)
            else:
                lines.append([mid, [word]])
        cell = lambda w: TIME_CELL.fullmatch(w[0]) or w[0] in ("..", "…", "-")
        rows = [(y, sorted(ws, key=lambda w: w[1])) for y, ws in lines if sum(1 for w in ws if cell(w)) >= 3
                and any(TIME_CELL.fullmatch(w[0]) for w in ws)]
        if len(rows) < 3:
            continue
        centres = sorted((w[1] + w[3]) / 2 for _, ws in rows for w in ws if cell(w))
        columns = []
        for x in centres:
            if columns and x - columns[-1][-1] < 9:
                columns[-1].append(x)
            else:
                columns.append([x])
        columns = [sum(c) / len(c) for c in columns if len(c) >= 2]
        if len(columns) < 3:
            continue
        left = min(columns) - 12
        nearest = lambda x: min(range(len(columns)), key=lambda i: abs(columns[i] - x))
        # Header lines sit directly above the first row and start within the table; a title starts further left.
        first_y = rows[0][0]
        heading, last = [], first_y
        for y, ws in reversed([(y, ws) for y, ws in lines if y < first_y - 3]):
            if last - y > 14:
                break
            last = y
            if all(w[3] < left for w in ws):
                continue  # a row label on its own line (a second-language station name)
            if min(w[1] for w in ws) < left - 4:
                break  # a title runs from the left margin across the table
            heading.append(sorted(ws, key=lambda w: w[1]))
        header = {i: [] for i in range(len(columns))}
        merged = {}
        for ws in reversed(heading):
            for w in ws:
                i = nearest((w[1] + w[3]) / 2)
                if abs(columns[i] - (w[1] + w[3]) / 2) < 16:
                    header[i].append(w[0])
            # A header written once over several columns ("Monday to Saturday") labels every column beneath it.
            names = [w[0].lower().strip(".,") for w in ws]
            for a in range(len(ws) - 2):
                if names[a] in FULL_DAYS and names[a + 1] in ("to", "-", "–") and names[a + 2] in FULL_DAYS:
                    phrase = " ".join(w[0] for w in ws[a:a + 3])
                    for i in range(nearest((ws[a][1] + ws[a][3]) / 2), nearest((ws[a + 2][1] + ws[a + 2][3]) / 2) + 1):
                        merged[i] = phrase
        labels = [merged.get(i) or " ".join(header[i]) for i in range(len(columns))]
        days = [day_set(label) for label in labels]
        for y, ws in rows:
            name = " ".join(w[0] for w in ws if w[3] < left)
            name = re.sub(r"[^\w&'’ .-]", "", name).strip()
            cells = []
            for w in ws:
                if w[3] >= left and TIME_CELL.fullmatch(w[0]):
                    i = nearest((w[1] + w[3]) / 2)
                    value = w[0].replace(".", ":")
                    short = "-".join([d.capitalize() for d in DAY_NAMES if d in days[i]][::max(1, len(days[i]) - 1)]) \
                        if len(days[i]) > 1 else "".join(d.capitalize() for d in days[i])
                    cells.append(f"{value} ({short or 'column ' + str(i + 1)})")
                    facts.append({"row": name, "column": labels[i], "days": sorted(days[i]), "value": value})
            if cells:
                text_lines.append(f"{name}: " + ", ".join(cells))
    return "\n".join(text_lines), facts

def load_config():
    try:
        return json.loads(CONFIG.read_text())
    except (OSError, ValueError):
        return {}


def speech_sockets():
    """The speech service, plus a stand-in under the runtime directory that streams test speech."""
    try:
        config = json.loads(CONFIG.read_text())
    except (OSError, ValueError):
        config = {}
    sockets = [SPEECH] if config.get("listen_microphone", True) else []
    extra = config.get("speech_socket")
    if extra and Path(extra).resolve().parent == RUNTIME.resolve():
        sockets.append(Path(extra))
    return sockets or [SPEECH]


class Listener:
    """Streaming-speech takes, merged into utterances; partial text goes to the pill."""

    def __init__(self, on_utterance, on_partial, log, path=SPEECH):
        self.path = path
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
        path = self.path
        while self.running:
            try:
                s = socket.socket(socket.AF_UNIX)
                s.connect(str(path))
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
                            heard = " ".join(self.parts)
                        if heard:
                            self.on_partial(heard, final=True)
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
        self.log = Log(load_config().get("diagnostics", False) is True)
        self.model = Model()
        self.screen = Screen(self.body)
        self.utterances = queue.Queue()
        self.steering = queue.Queue()
        self.abort = threading.Event()
        self.confirm = queue.Queue()
        self.running_task = None
        self.live_speaking = False  # words of the running task's request are streaming in right now
        self.live_open = False  # the running task's request may still grow (until the merge gap passes)
        self.voice = load_config().get("voice", False) is True
        self.act_while_speaking = load_config().get("act_while_speaking", True) is not False
        volume = load_config().get("voice_volume", 0)
        self.voice_volume = max(-100, min(100, volume)) if isinstance(volume, int) else 0
        self.voice_lock = threading.Lock()
        self.voice_busy = False
        self.voice_quiet_until = 0.0
        self.voice_text = ""
        self.live_lock = threading.Lock()
        self.history = []
        self.apps = []

    def show(self, phase, text="", detail="", **extra):
        if phase == "held":
            extra.setdefault("recoverable", True)
        self.body.status(phase, text, detail, request=getattr(self, "current_request", "") or "", **extra)

    def speak(self, text):
        """Says a question or result aloud when the spoken voice is turned on (off by default)."""
        text = " ".join((text or "").split())
        if not self.voice or not text:
            return

        def run():
            with self.voice_lock:
                self.voice_busy = True
                try:
                    subprocess.run(["spd-say", "-C"], timeout=5, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                    subprocess.run(["spd-say", "-w", "-i", str(self.voice_volume), "--", short(text, 220)], timeout=40,
                                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                except (OSError, subprocess.TimeoutExpired) as error:
                    self.log.write("voice_error", error=str(error))
                finally:
                    self.voice_busy = False
                    self.voice_quiet_until = time.monotonic() + 0.6

        self.voice_text = text
        self.log.write("voice", text=short(text, 220))
        threading.Thread(target=run, daemon=True).start()

    def echoing(self, text):
        """Whether the microphone is hearing the agent's own voice; the user can still talk over it."""
        if not (self.voice_busy or time.monotonic() < self.voice_quiet_until):
            return False
        words = re.findall(r"[a-z0-9']+", text.lower())
        spoken = set(re.findall(r"[a-z0-9']+", self.voice_text.lower()))
        for number in [w for w in spoken if w.isdigit() and len(w) <= 6]:
            spoken |= set(number_words(int(number)).split())
        if words and not is_stop(text) and sum(w in spoken for w in words) / len(words) >= 0.6:
            self.log.write("ignored_while_speaking", text=text)
            return True
        # The user is talking over the voice: let them have the floor.
        subprocess.run(["spd-say", "-C"], timeout=5, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        return False

    def mic_heard(self, text, ended):
        if not self.echoing(text):
            self.heard(text, ended)

    def mic_partial(self, text, final=False):
        if not self.echoing(text):
            self.partial(text, final)

    def heard(self, text, ended):
        self.log.write("utterance", text=text, speech_end_ms=now_ms() - int((time.monotonic() - ended) * 1000))
        with self.live_lock:
            if self.running_task is not None and self.live_open:
                # The request the running task started on is now complete.
                self.live_open = self.live_speaking = False
                self.set_request(text)
                if REPORTED.search(text):
                    self.log.write("guard", text=text, guard="reported speech")
                    self.abort.set()
                return
        self.utterances.put((text, ended))

    def set_request(self, text):
        if text != self.request:
            self.request = self.current_request = text
            self.log.write("live_request", text=text, speaking=self.live_speaking)

    def partial(self, text, final=False):
        with self.live_lock:
            if self.running_task is not None:
                if is_stop(text):
                    self.abort.set()
                    self.log.write("barge_in", text=text, effect="stop", partial=True)
                elif not self.live_open and not final:
                    self.adding = time.monotonic()
                    if CORRECTION.search(text):
                        self.correcting = time.monotonic()
                elif self.live_open:
                    # Words stream until a take ends; another take may still follow within the merge gap.
                    self.live_speaking = not final
                    self.set_request(text)
                    if REPORTED.search(text):
                        self.log.write("guard", text=text, guard="reported speech")
                        self.abort.set()
                return
            self.show("listening", "", self.listening_detail(), partial=text)
            if (final or (self.act_while_speaking and len(text.split()) >= EARLY_WORDS)) and text.split() and not is_stop(text) and not REPORTED.search(text):
                # Start on what is clear so far; later words update the request as it runs.
                self.live_open, self.live_speaking = True, not final
                self.log.write("early_start", text=text)
                self.start(text, time.monotonic())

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
        for path in speech_sockets():
            Listener(self.mic_heard, self.mic_partial, self.log, path)
        threading.Thread(target=self.events, daemon=True).start()
        while True:
            text, ended = self.utterances.get()
            if text is None:
                return
            self.dispatch(text, ended)

    def listening_detail(self):
        return "Listening · diagnostics are kept" if self.log.keep else "Listening"

    def idle(self, text="Listening", detail=None):
        if detail is None:
            detail = "Say what to do · diagnostics are kept" if self.log.keep else "Say what to do"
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
            self.show("working", getattr(self, "current_step", "Adjusting"), "", steer=text)
            return
        if REPORTED.search(text):
            self.log.write("guard", text=text, guard="reported speech")
            self.show("held", "No action", "That sounded like something someone else said")
            time.sleep(1.2)
            self.idle()
            return
        self.start(text, ended)

    def start(self, text, ended):
        self.abort.clear()
        self.correcting = self.adding = 0.0
        while not self.steering.empty():
            self.steering.get_nowait()
        self.request = text
        self.running_task = threading.Thread(target=self.task, args=(text, ended), daemon=True)
        self.running_task.start()

    awaiting_confirm = False
    clicked_field = False
    verified_once = False
    seen = {}
    page_text = ""
    read_view = ""
    text_ms = 0
    steps_so_far = []
    zoom = None
    zoom_image = None
    notes = []
    address_bar = False
    pill_home = None
    adding = 0.0
    correcting = 0.0
    request = ""
    preexisting = None
    input_class = None
    observed = None

    def task(self, request, ended):
        started = time.monotonic()
        steps = self.steps_so_far = []
        self.said_so_far = []
        self.notes = []
        self.zoom, self.zoom_image = None, None
        self.seen, self.page_text, self.read_view = {}, "", ""
        self.verified_once = False
        self.acted_in = set()  # window classes this task clicked or typed in
        self.save_path_hint = 0
        self.table_facts = []
        self.screen_epoch = 0  # advances whenever a step visibly changes the screen
        self.dead_spots = []  # (epoch, x, y) of clicks that changed nothing
        self.dead_refusals = 0
        try:
            self.screen.layout()
            start = self.screen.focused()
            self.scope = {start["address"]} if start else set()
            self.preexisting = {w["address"] for w in self.screen.windows}
        except BodyError:
            self.scope = set()
            self.preexisting = None
        self.log.write("task_start", request=request)
        self.current_request = request
        self.show("heard", short(request, 90), "Planning…")
        outcome, summary, first_action = "fail", "", None
        try:
            budget = MAX_STEPS
            circles = 0
            done_checks = 0
            fact_checks = 0  # separate budget: early "done"s must not use up the fact checks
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
                    circles = 0
                t_observe = time.monotonic()
                observation, image, frame_name = self.observe()
                observe_ms = int((time.monotonic() - t_observe) * 1000)
                heard_before, speaking = self.request, self.live_speaking
                messages = self.messages(self.request, steps, said, observation, image)
                t0 = time.monotonic()
                try:
                    # A step planned on part of a sentence is dropped once the whole sentence is in.
                    answer = self.model.chat(messages, SCHEMA, abandon=(lambda: self.abort.is_set() or (
                        speaking and not self.live_speaking and self.request != heard_before)))
                except Exception as error:  # network or model failure fails closed
                    self.log.write("model_error", error=str(error))
                    outcome = "fail"
                    summary = str(error) if isinstance(error, GatewayError) else "The model didn't answer"
                    break
                if self.abort.is_set():
                    outcome, summary = "stopped", "Stopped"
                    break
                if answer is None:
                    self.log.write("replan", index=index, reason="the user finished the sentence",
                                   after_ms=int((time.monotonic() - t0) * 1000))
                    continue
                reply, usage, timings = answer
                think_ms = int((time.monotonic() - t0) * 1000)
                action = self.fill_window_op(reply.get("action") or {})
                say = (reply.get("say") or action.get("type", "")).strip()
                note = " ".join((reply.get("remember") or "").split())[:300]
                if note and note not in self.notes:
                    self.notes.append(note)
                    self.log.write("note", text=note)
                self.log.write("step", index=index, said=said, frame=frame_name, think_ms=think_ms,
                               prompt_ms=round(timings.get("prompt_ms", 0)), predict_ms=round(timings.get("predicted_ms", 0)),
                               observe_ms=observe_ms, text_ms=self.text_ms, crop=self.crop,
                               observation=reply.get("observation"), say=say, action=action,
                               prompt_tokens=usage.get("prompt_tokens"), completion_tokens=usage.get("completion_tokens"))
                kind = action.get("type")
                if time.monotonic() - self.correcting < 6:
                    # A correction is being spoken: wait for its full words, then plan again.
                    self.log.write("replan", index=index, dropped=action, reason="correction in progress")
                    for _ in range(60):
                        if not self.steering.empty() or self.abort.is_set():
                            break
                        time.sleep(0.1)
                    self.correcting = 0.0
                    continue
                if time.monotonic() - self.adding < 6 and kind in ("done", "fail", "ask") and self.steering.empty():
                    # The user is adding something; finish only once their words are in.
                    self.log.write("replan", index=index, dropped=action, reason="the user is adding something")
                    for _ in range(60):
                        if not self.steering.empty() or self.abort.is_set():
                            break
                        time.sleep(0.1)
                    self.adding = 0.0
                    continue
                pending = list(self.steering.queue)
                if pending and kind in ("done", "fail", "ask"):
                    # The user said something while this was planned: never finish before reading it.
                    self.log.write("replan", index=index, dropped=action, reason="the user said something")
                    continue
                grown = self.request[len(heard_before):] if self.request.startswith(heard_before) else self.request
                if kind not in ("done", "fail") and (any(CORRECTION.search(p) for p in pending)
                                                    or (self.request != heard_before and CORRECTION.search(grown))):
                    # The user corrected something while this step was being planned: plan again with their words.
                    self.log.write("replan", index=index, dropped=action)
                    continue
                finished = speaking and not self.live_speaking
                if kind == "wait" and (self.request != heard_before or finished):
                    self.log.write("replan", index=index, dropped=action, reason="the user said more")
                    continue
                if finished and kind in ("done", "fail", "ask"):
                    self.log.write("replan", index=index, dropped=action, reason="the user finished the sentence")
                    continue
                if self.live_speaking and kind in ("done", "fail", "ask"):
                    # The user is still talking; the rest of the request may answer this.
                    self.log.write("held_for_speech", index=index, dropped=action)
                    for _ in range(80):
                        if not self.live_speaking or self.abort.is_set():
                            break
                        time.sleep(0.1)
                    continue
                question = (action.get("text") or say or "").strip()
                if kind == "ask" and (len(question.split()) < 3 or "?" not in question):
                    steps.append({"say": say, "action": action, "plan": reply.get("plan", ""),
                                  "result": "not asked: ask needs a real question for the user in text"})
                    self.log.write("result", index=index, result=steps[-1]["result"])
                    continue
                if kind == "ask":
                    answer = self.ask(question)
                    if answer is None:
                        outcome, summary = "ask", say
                        break
                    steps.append({"say": say, "action": action, "result": f"user answered: {answer}",
                                  "signature": "ask", "plan": reply.get("plan", "")})
                    self.said_so_far.append(answer)
                    budget = max(budget, index + STEPS_PER_ANSWER)
                    circles = 0
                    continue
                answer, checked = "", None
                if kind == "fail" and done_checks < 2:
                    # A claimed failure is checked against the screen too: the step may have worked.
                    checked = self.finish_check(messages)
                    if checked[0]:
                        kind = "done"
                        action = dict(action, type="done")
                if kind == "done":
                    finished, missing, answer = checked or self.finish_check(messages)
                    if finished and missing and not re.fullmatch(r"(?i)\W*(none|nothing|n/?a|-)?\W*", missing):
                        # A check that names something still missing is not finished, whatever its flag says.
                        self.log.write("guard", guard="finished but missing", missing=missing)
                        finished = False
                    untraced, noted_only = self.trace(answer)
                    self.log.write("answer_trace", untraced=untraced, noted_only=noted_only)
                    fact_problem = False
                    table_issues = self.table_problems(answer)
                    if table_issues:
                        self.log.write("guard", guard="timetable columns", problems=table_issues)
                    if finished and table_issues and fact_checks < 2:
                        finished, fact_problem = False, True
                        missing = ("check the timetable rows again (TIMETABLE ROWS shows each time with its days): "
                                   + "; ".join(table_issues))
                    elif finished and (untraced or noted_only) and fact_checks < 2:
                        finished, fact_problem = False, True
                        missing = ("check these facts with read where they are shown (read also gets the text of an open PDF) before "
                                   "telling the user: "
                                   + ", ".join(untraced + noted_only))
                    asked = " ".join([self.request] + self.said_so_far).lower()
                    if ("calculator" in asked and not any("calculator" in c for c in self.acted_in)
                            and done_checks < 2):
                        # A result already on the Calculator's display or history is not this task's work.
                        finished, missing = False, ("enter the calculation into the Calculator yourself; a result "
                                                    "already shown there is from earlier")
                    claim = " ".join([say, answer] + [str(v) for v in action.values() if isinstance(v, str)])
                    typed = any(step.get("action", {}).get("type") == "type" for step in steps)
                    if WROTE.search(claim) and not typed and fact_checks < 2:
                        finished, missing, fact_problem = False, "nothing has been typed in this task yet: write it first", True
                    looked_up = bool(LOOKUP.search(" ".join([self.request] + self.said_so_far)))
                    if fact_checks >= 2 and ((untraced and looked_up) or table_issues
                                             or (WROTE.search(claim) and not typed)):
                        # Out of checks: never report an unconfirmed fact, or writing that did not happen, as done.
                        kind = "fail"
                        unsure = (", ".join(untraced) if untraced else
                                  "which timetable column that time is in" if table_issues else "the note")
                        answer = (f"I'm not sure about this, so please check it: I couldn't confirm {unsure} "
                                  f"in text on the screen. {answer}").strip()
                        self.log.write("guard", guard="unconfirmed at finish", untraced=untraced, typed=typed)
                    if not finished and missing and done_checks >= 2 and not fact_problem:
                        # Out of checks and still not finished: report what is missing, never "done".
                        kind = "fail"
                        self.log.write("guard", guard="unfinished at finish", missing=missing)
                    if not finished and missing and (fact_checks < 2 if fact_problem else done_checks < 2):
                        if fact_problem:
                            fact_checks += 1
                        else:
                            done_checks += 1
                        steps.append({"say": say, "action": action, "plan": reply.get("plan", ""),
                                      "result": f"not finished: the request still needs: {missing}"})
                        self.log.write("result", index=index, result=steps[-1]["result"])
                        continue
                if kind in ("done", "fail"):
                    # The model sometimes puts its answer in another field of the action.
                    summary = max([say] + [str(v) for k, v in action.items() if k != "type" and isinstance(v, str)],
                                  key=len).strip() or say
                    outcome = kind
                    if answer and (kind == "done" or summary_hedged(answer)):
                        summary = answer
                    break
                items = [item.strip(" .;") for item in re.split(r"\s*\d+[.)]\s*", reply.get("plan") or "") if item.strip(" .;")]
                self.current_step = short(say[:1].upper() + say[1:], 40) if say else "Working"
                self.show("working", self.current_step, "", step=index,
                          steps_total=index + max(0, len(items) - 1), plan_next=[short(i, 24) for i in items[1:3]])
                if self.abort.is_set():
                    outcome, summary = "stopped", "Stopped"
                    break
                if not self.confirmed(action, say):
                    steps.append({"say": say, "action": action, "result": "user declined"})
                    outcome, summary = "declined", "Cancelled"
                    break
                if kind in ("click", "double_click", "right_click", "drag") and (
                        action.get("x") is None or action.get("y") is None
                        or (kind == "drag" and (action.get("to_x") is None or action.get("to_y") is None))):
                    steps.append({"say": say, "action": action, "plan": reply.get("plan", ""),
                                  "result": "not done: give both x and y (and to_x, to_y for a drag)"})
                    self.log.write("result", index=index, result=steps[-1]["result"])
                    continue
                signed = dict(action, keys=normalize_key(action["keys"]) or action["keys"]) \
                    if kind == "key" and action.get("keys") else action
                # Clicks a few pixels apart hit the same thing: compare them on a coarse grid.
                signed = {k: (round(v / 8) if k in ("x", "y", "to_x", "to_y") and isinstance(v, (int, float)) else v)
                          for k, v in signed.items()}
                signature = json.dumps({k: v for k, v in signed.items() if k != "risky"}, sort_keys=True)
                done_steps = [previous for previous in steps
                              if not previous.get("result", "").startswith(("refused", "not done"))]
                twins = [previous for previous in done_steps[-6:] if previous.get("signature") == signature]
                run = list(__import__("itertools").takewhile(
                    lambda previous: previous.get("signature") == signature, reversed(done_steps)))
                # Pressing the same "next" button again right after it changed the screen is progress (paging).
                paging = bool(run) and len(run) < 6 and all("screen changed" in r.get("result", "") for r in run)
                if len(twins) >= 3 and not (paging and len(twins) == len(run)):
                    circles += 1
                    steps.append({"say": say, "action": action, "signature": signature, "plan": reply.get("plan", ""),
                                  "result": "refused: you are going in circles, this was already tried 3 times; "
                                            "do something different (to change a field: select it, then type the new value)"})
                    self.log.write("result", index=index, result=steps[-1]["result"])
                    if circles >= 3:
                        outcome, summary = "ask", "I'm going in circles. What should I do?"
                        break
                    continue
                repeats = 0
                for previous in reversed(steps):
                    if previous.get("signature") != signature or "screen changed" in previous.get("result", ""):
                        break
                    repeats += 1
                if repeats >= 5:  # leaves room for the escalated hint below to lead somewhere else
                    outcome, summary = "ask", "I'm stuck: that step keeps changing nothing. What should I do?"
                    break
                same = sum(1 for _ in __import__("itertools").takewhile(
                    lambda previous: previous.get("signature") == signature, reversed(done_steps)))
                near_dead = False
                if kind in ("click", "double_click") and action.get("x") is not None:
                    try:
                        cx, cy = self.logical_point(action)
                        near_dead = any(epoch == self.screen_epoch and abs(cx - x) <= 60 and abs(cy - y) <= 12
                                        for epoch, x, y in self.dead_spots)
                    except (TypeError, ValueError):
                        near_dead = False
                if near_dead and not (same >= 1):
                    # A click near one that changed nothing, on an unchanged screen, will not work either.
                    self.dead_refusals = getattr(self, "dead_refusals", 0) + 1
                    in_browser = "browser" in ((self.screen.focused() or {}).get("class") or "").lower()
                    steps.append({"say": say, "action": action, "signature": signature, "plan": reply.get("plan", ""),
                                  "result": "refused: a click right next to this one just changed nothing, so this "
                                            "area is not clickable. Change strategy: "
                                            + ("aim at the blue link text itself (a search result's link is the blue "
                                               "title line, above its grey text), or press Tab until the link is "
                                               "highlighted and then Enter" if in_browser else
                                               "use the keyboard (Tab, then Enter), a different element, or scroll "
                                               "the target into view")})
                    self.log.write("result", index=index, result=steps[-1]["result"])
                    if self.dead_refusals >= 4:
                        outcome, summary = "ask", "I'm stuck: the thing I need to click doesn't respond. What should I do?"
                        break
                    continue
                if same >= 1 and kind not in ("key", "scroll", "wait") and not paging or same >= 6:
                    last_result = done_steps[-1].get("result", "")
                    dead = (kind in ("click", "double_click") and "no visible change" in last_result
                            and "field is focused" not in last_result)
                    refused_already = sum(1 for _ in __import__("itertools").takewhile(
                        lambda previous: previous.get("signature") == signature
                        and previous.get("result", "").startswith("refused"), reversed(steps)))
                    in_browser = "browser" in ((self.screen.focused() or {}).get("class") or "").lower()
                    if dead and refused_already >= 1:
                        # The model keeps insisting: point it at a way out instead of the same spot.
                        hint = ("refused: this spot is blocked and clicking it again will not work. "
                                + ("It is not a link: aim higher or lower at the blue title line itself (a search "
                                   "result's link is the blue line above its grey text). If a pop-up is blocking the "
                                   "page, press Alt+Left to go back and try another result"
                                   if in_browser else "Try another control, a key (Escape, Enter, Tab), or scrolling"))
                    else:
                        hint = ("refused: clicking there changed nothing, so that spot is not a link or button. Click "
                                "the link text itself (for a search result, its blue title); to send a form, click "
                                "into its last field and press Enter; or use read to get the page's text") if dead \
                            else ("refused: you just did exactly this; do the next step instead (after clicking a "
                                  "field, type into it)")
                    steps.append({"say": say, "action": action, "signature": signature, "plan": reply.get("plan", ""),
                                  "result": hint})
                    self.log.write("result", index=index, result=steps[-1]["result"])
                    insisted = sum(1 for _ in __import__("itertools").takewhile(
                        lambda previous: previous.get("signature") == signature, reversed(steps)))
                    if insisted >= 5:
                        outcome, summary = "ask", "I'm stuck repeating one step. What should I do?"
                        break
                    continue
                if first_action is None:
                    first_action = time.monotonic()
                    self.log.write("first_action", speech_end_to_action_ms=int((first_action - ended) * 1000))
                before = self.thumbnail()
                moved = self.moved_since_observed(action, before)
                if moved and not (steps and steps[-1].get("result", "").startswith("not done: that part")):
                    steps.append({"say": say, "action": action, "plan": reply.get("plan", ""),
                                  "result": "not done: that part of the screen changed while you decided "
                                            "(still loading or moving); look at the new screen and pick again"})
                    self.log.write("result", index=index, result=steps[-1]["result"], moved=moved)
                    continue
                t_act = time.monotonic()
                self.input_class = None
                if kind not in ("type", "click", "double_click", "right_click"):
                    self.clicked_field = False
                armed = self.address_bar
                result = self.execute(action)
                if self.address_bar and armed and kind not in ("key", "click"):
                    self.address_bar = False
                t_settle = time.monotonic()
                after = self.settle(action)
                self.log.write("timing", index=index, act_ms=int((t_settle - t_act) * 1000),
                               settle_ms=int((time.monotonic() - t_settle) * 1000))
                if before is not None and after is not None and kind not in ("wait",) and "looks unchanged" not in result:
                    changed = changed_pixels(before, after) >= 6
                    result += " (screen changed)" if changed else " (no visible change)"
                    if changed:
                        self.screen_epoch += 1
                    elif kind in ("click", "double_click") and action.get("x") is not None \
                            and "field is focused" not in result:
                        try:
                            self.dead_spots.append((self.screen_epoch, *self.logical_point(action)))
                        except (TypeError, ValueError):
                            pass
                    if changed and kind not in ("zoom", "read"):
                        self.zoom_image = None  # the enlarged view no longer matches the screen
                        self.read_view = ""
                steps.append({"say": say, "action": action, "result": result, "signature": signature,
                              "plan": reply.get("plan", ""), "observation": reply.get("observation", "")})
                point = None
                if action.get("x") is not None and kind in ("click", "double_click", "right_click", "drag", "scroll"):
                    point = [round(v) for v in self.logical_point(action)]
                self.log.write("result", index=index, result=result, plan=reply.get("plan"), into=self.input_class,
                               point=point)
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
        with self.live_lock:
            self.live_open = self.live_speaking = False
            request = self.request
        try:
            self.screen.layout()
            self.place_pill(None)
        except BodyError:
            pass
        self.log.write("task_end", request=request, outcome=outcome, summary=summary, steps=len(steps),
                       seconds=round(total, 2))
        self.history.append({"request": request, "outcome": outcome, "summary": summary})
        self.history = self.history[-6:]
        if outcome in ("done", "fail", "ask") and summary:
            self.speak(summary)
        phase = {"done": "done", "ask": "held", "stopped": "held"}.get(outcome, "held")
        self.show(phase, short(summary or outcome, 80), "" if phase == "done" else
                  {"stopped": "Say what to do next", "declined": "Nothing was changed"}.get(outcome, "Say what to do next"))
        self.running_task = None
        time.sleep(1.5 if outcome != "ask" else 0.2)
        if self.running_task is None:
            self.idle()

    FINISH = {"type": "object", "properties": {"finished": {"type": "boolean"}, "missing": {"type": "string"},
                                                "answer": {"type": "string"}},
              "required": ["finished", "missing", "answer"]}

    def finish_check(self, messages):
        """At the end of a task: is every part done, and what to tell the user (specific facts, not progress)."""
        content = [c for c in messages[1]["content"]] + [{"type": "text", "text":
            "YOU ARE ABOUT TO FINISH. Compare every part of the REQUEST and every correction or addition the user made "
            + (f"({' / '.join(self.said_so_far)}; newest wins) " if self.said_so_far else "")
            + "with what the images actually show and YOUR NOTES; do not trust the steps' own claims. A note or "
            "document only needs saving if the user asked to save it or named a file. Set finished to "
            "false if a part is not done yet or the screen shows something else (for example the old text, or the "
            "wrong item renamed), with the missing part in missing. In answer, tell the user the result in one or two sentences with the specific facts they asked "
            "for (times, prices, names, numbers), read from the ZOOMED VIEW first if there is one, else the focused "
            "window, the step results (for example what was copied) or YOUR NOTES. EARLIER REQUESTS are other, "
            "finished tasks: never take facts from them. Never describe what you are doing; never invent facts."}]
        messages = [{"role": "system", "content": "You check a computer-use agent's work and report its result to "
                     "the user. Reply with JSON only."}, {"role": "user", "content": content}]
        think = load_config().get("verify_thinking", True) is not False
        reply = None
        # A failed careful check is retried without thinking rather than taking the agent's word for it.
        for careful in ([True, False] if think else [False]):
            try:
                reply, _, _ = self.model.chat(messages, self.FINISH, max_tokens=300, think=careful)
                break
            except Exception as error:
                self.log.write("model_error", error=str(error), check=True, think=careful)
        if reply is None:
            return True, "", ""
        self.log.write("finish_check", **{k: reply.get(k) for k in ("finished", "missing", "answer")})
        return bool(reply.get("finished")), (reply.get("missing") or "").strip(), (reply.get("answer") or "").strip()

    def place_pill(self, focused):
        """Keep the status pill off the window being worked in where the screen allows it."""
        own, m = getattr(self.screen, "own", []), self.screen.monitor
        if not own or not m:
            return False
        (px, py), (pw, ph) = own[0]["at"], own[0]["size"]
        lw, lh = self.screen.logical_size()
        if self.pill_home is None:
            self.pill_home = (px, py)
        hx, hy = self.pill_home
        left, right, top = m["x"] + 16, m["x"] + lw - pw - 16, m["y"] + 48
        spots = [(hx, hy), (right, hy), (left, hy), (right, top), (left, top)]

        def covered(spot):
            if not focused:
                return 0
            (fx, fy), (fw, fh) = focused["at"], focused["size"]
            w = max(0, min(spot[0] + pw, fx + fw) - max(spot[0], fx))
            h = max(0, min(spot[1] + ph, fy + fh) - max(spot[1], fy))
            return w * h

        best = min(spots, key=lambda spot: (covered(spot), spots.index(spot)))
        if abs(best[0] - px) < 2 and abs(best[1] - py) < 2:
            return False
        try:
            self.body.call("pill", x=round(best[0]), y=round(best[1]))
        except BodyError:
            return False
        time.sleep(0.08)
        return True

    def observe(self):
        windows = self.screen.layout()
        focused = self.screen.focused()
        if self.place_pill(focused):
            windows = self.screen.layout()
            focused = self.screen.focused()
        try:
            elements = self.screen.tree(focused, limit=80)
        except Exception as error:
            self.log.write("tree_error", error=str(error))
            elements = []
        if focused:
            t_text = time.monotonic()
            try:
                page = self.screen.text(focused)
            except Exception as error:
                page = ""
                self.log.write("text_error", error=str(error))
            if page:
                self.seen[f"{focused.get('address')} {focused.get('title')}"] = page
            self.page_text = page
            self.text_ms = int((time.monotonic() - t_text) * 1000)
        image, meta = self.screen.capture(scale=1.0)
        lw, lh = self.screen.logical_size()
        per = image.width / lw
        self.screen.mask_own(image)
        self.observed = image.convert("L").resize((480, 300))
        frame_name = self.log.frame(image)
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
            if self.crop and e["center"]:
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
        if self.zoom and crop_image is not None:
            # An enlarged part of the focused window, cut from the full-resolution frame.
            zx, zy, zw, zh = self.zoom
            self.zoom = None
            box = (round(zx / 1000 * crop_image.width), round(zy / 1000 * crop_image.height),
                   round((zx + zw) / 1000 * crop_image.width), round((zy + zh) / 1000 * crop_image.height))
            part = crop_image.crop(box)
            self.zoom_image = part.resize((1152, round(part.height * 1152 / part.width)), Image.Resampling.LANCZOS)
            self.log.write("zoom", box=list(box))
        return text, (crop_image, image), frame_name

    def messages(self, request, steps, said, observation, images):
        crop, screen = images
        history = "\n".join(f"- “{h['request']}” → {h['outcome']}: {h['summary']}" for h in self.history[-4:])
        # What each step saw is kept too: facts seen in one app are needed when writing in another.
        done = "\n".join(f"{i}. saw: {short(s.get('observation') or '', 160)} | did: {s['say']} → "
                         f"{json.dumps(s['action'])} → {s['result']}"
                         for i, s in enumerate(steps[-10:], max(1, len(steps) - 9)))
        plan = steps[-1].get("plan") if steps else ""
        last = steps[-1] if steps else None
        user = ((f"LAST STEP: {json.dumps(last['action'])} → {last['result']}\n\n" if last else "")
                + f"NOW: {today()}\n"
                + f"EARLIER REQUESTS:\n{history or '(none)'}\n\nREQUEST: “{request}”"
                + (" (the user is still speaking, so this may be incomplete)" if self.live_speaking else "") + "\n"
                + (f"YOUR PLAN: {plan}\n" if plan else "")
                + ("YOUR NOTES:\n" + "\n".join(f"- {n}" for n in self.notes[-12:]) + "\n" if self.notes else "")
                + (f"PAGE TEXT (exact text you read from the window; copy facts from here):\n{self.read_view}\n"
                   if self.read_view else "")
                + (f"USER ADDED OR CORRECTED (newest wins, applies to the whole task): "
                   f"{' / '.join('“' + s + '”' for s in self.said_so_far)}\n" if self.said_so_far else "")
                + (f"JUST NOW THE USER SAID: {' / '.join('“' + s + '”' for s in said)}\n" if said else "")
                + f"\nSTEPS SO FAR:\n{done or '(none)'}\n\n{observation}")
        content = []
        if crop is not None:
            # Sized so a step's upload fits in few round trips to the model.
            data, _ = frame_jpeg(crop, 1152, 70)
            content += [{"type": "text", "text": "FOCUSED WINDOW:"},
                        {"type": "image_url", "image_url": {"url": "data:image/jpeg;base64," + base64.b64encode(data).decode()}}]
        else:
            content += [{"type": "text", "text": "FOCUSED WINDOW: (none; use screen coordinates)"}]
        if self.zoom_image is not None:
            zoomed, _ = frame_jpeg(self.zoom_image, 1152, 80)
            content += [{"type": "text", "text": "ZOOMED VIEW (part of the focused window, enlarged to read small text; "
                                                 "click coordinates still refer to the FOCUSED WINDOW image):"},
                        {"type": "image_url", "image_url": {"url": "data:image/jpeg;base64," + base64.b64encode(zoomed).decode()}}]
        data, _ = frame_jpeg(screen, 512, 60)
        content += [{"type": "text", "text": "WHOLE SCREEN:"},
                    {"type": "image_url", "image_url": {"url": "data:image/jpeg;base64," + base64.b64encode(data).decode()}},
                    {"type": "text", "text": user}]
        return [{"role": "system", "content": SYSTEM}, {"role": "user", "content": content}]

    def closes_window(self, action, target):
        """A click on a window's own close control, by its accessible name or its place in the top-right corner."""
        if action.get("type") not in ("click", "double_click") or action.get("x") is None:
            return False
        try:
            lx, ly = self.logical_point(action)
        except (TypeError, ValueError):
            return False
        window = self.window_at(lx, ly)
        corner = False
        if window:
            (wx, wy), (ww, wh) = window["at"], window["size"]
            corner = lx > wx + ww - 60 and ly < wy + 56
        if target and target.get("name"):
            if not re.fullmatch(r"(close|close window|quit)", target["name"].strip().lower()):
                return False
            if corner:
                return True
            # A dialog's own close button inside the window: it can lose work only if something was typed.
            return any(step.get("action", {}).get("type") == "type" for step in self.steps_so_far)
        return corner

    def confirmed(self, action, say):
        target = None
        if action.get("x") is not None and action.get("type") in ("click", "double_click", "type"):
            try:
                _, target = self.point(action)
            except BodyError:
                target = None
        keys = action.get("keys", "")
        if action.get("type") == "key" and re.fullmatch(r"(?i)\s*(delete|backspace)\s*", keys or ""):
            # Delete in a text field removes text; only in a file manager, or with no field focused, does it
            # remove things.
            focused = next((e for e in self.screen.elements.values() if "focused" in e["flags"]), None)
            window = (self.screen.focused() or {}).get("class") or ""
            editable = focused and ("editable" in focused["flags"] or focused["role"] in
                                    ("entry", "text", "document text", "combo box", "spin button"))
            if (editable or self.address_bar) and "files" not in window.lower():
                keys = ""
        names = " ".join(filter(None, [say, action.get("text") if action.get("type") == "key" else "",
                                       target["name"] if target else "", keys]))
        risky = bool(action.get("risky")) or bool(RISKY.search(names)) or \
            (action.get("type") == "window" and action.get("op") == "close") or self.closes_window(action, target)
        if not risky:
            return True
        while not self.confirm.empty():
            self.confirm.get_nowait()
        self.awaiting_confirm = True
        verb = next((v for v in ("Send", "Delete", "Pay", "Buy", "Discard", "Remove", "Close", "Sign out")
                     if v.lower() in names.lower()), "Yes")
        self.speak(f"{say}? Yes or no?")
        self.show("confirm", f"{short(say[:1].upper() + say[1:], 46)}?", "Say “yes” or “no”, or use the buttons",
                  confirm_verb=verb)
        self.log.write("confirm_asked", say=say, action=action)
        try:
            answer = self.confirm.get(timeout=30)
        except queue.Empty:
            answer = False
        finally:
            self.awaiting_confirm = False
        self.log.write("confirm_answer", yes=answer)
        return answer

    def logical_point(self, action, prefix=""):
        x = min(max(float(action.get(prefix + "x")), 0), 999)
        y = min(max(float(action.get(prefix + "y")), 0), 999)
        if action.get("screen") or self.crop is None:
            lw, lh = self.screen.logical_size()
            return self.screen.monitor["x"] + x / 1000 * lw, self.screen.monitor["y"] + y / 1000 * lh
        cx, cy, cw, ch = self.crop
        return cx + x / 1000 * cw, cy + y / 1000 * ch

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
            if kind in ("click", "double_click", "right_click", "drag", "scroll") and action.get("x") is not None:
                self.screen.layout()
                lx, ly = self.logical_point(action)
                target = self.window_at(lx, ly)
                if target is not None and not self.in_scope(target):
                    return (f"refused: that point is in {target.get('class')}, which is not part of this request; "
                            "use a window the user named or that you opened")
            if kind in ("click", "double_click", "right_click"):
                (nx, ny), target = self.point(action)
                self.clicked_field = bool(target) and target.get("role") in (
                    "entry", "text", "combo box", "spin button", "document text")
                asked = " ".join([self.request] + self.said_so_far)
                if target and re.fullmatch(r"save( as)?…?", (target.get("name") or "").strip().lower()) \
                        and not SAVE_WORDS.search(asked):
                    return "refused: the user did not ask to save"
                folder = re.search(r"\b(?:in|to|into) (?:my |the )?(documents|downloads|desktop|pictures|music|videos)\b"
                                   r"(?:(?: folder)?,? ([\w-]+(?: folder)?))?", asked, re.I)
                typed_path = any("/" in str(step.get("action", {}).get("text", "")) for step in self.steps_so_far)
                if target and (target.get("name") or "").strip().lower() == "save" and folder and not typed_path \
                        and self.save_path_hint < 2:
                    # A save dialog opens in the folder used last, which may not be the one the user named.
                    self.save_path_hint += 1
                    sub = (folder.group(2) or "").removesuffix(" folder")
                    if sub.lower() in ("", "folder", "and", "then", "as", "with", "please"):
                        sub = ""
                    path = f"~/{folder.group(1).capitalize()}" + (f"/{sub}" if sub else "")
                    named_file = re.search(r"\b([\w-]+\.[a-z0-9]{1,5})\b", asked, re.I)
                    full = f"{path}/{named_file.group(1) if named_file else '<file name>'}"
                    return (f"refused: the dialog may be in another folder. Click the file name field, press Ctrl+a, "
                            f"then use type with the text {full} (the whole path), then save")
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
                    self.acted_in.add((clicked.get("class") or "").lower())
                    lx, ly = self.logical_point(action)
                    self.address_bar = ("browser" in (clicked.get("class") or "").lower()
                                        and 0 <= ly - clicked["at"][1] < 60)
                if kind == "click" and clicked and not self.clicked_field:
                    # The element under the point can be missed; what took keyboard focus is authoritative.
                    try:
                        self.screen.tree(clicked, limit=120)
                        now = next((e for e in self.screen.elements.values() if "focused" in e["flags"]), None)
                    except Exception:
                        now = None
                    self.clicked_field = bool(now) and (
                        "editable" in now["flags"] or now["role"] in ("entry", "text", "combo box", "spin button",
                                                                      "document text"))
                if self.clicked_field and kind == "click":
                    # A focused field shows only a caret, which can look like nothing happened.
                    return "ok, the text field is focused; type into it next"
                return "ok"
            if kind in ("type", "key"):
                refusal = self.keyboard_scope()
                if refusal:
                    return refusal
                self.acted_in.add((self.input_class or "").lower())
            if kind == "type":
                # Typographic characters the keyboard layout cannot type would make the whole input fail.
                text = (action.get("text") or "").translate(PLAIN)
                if not text:
                    return "nothing to type"
                if self.address_bar and "browser" in (self.input_class or "").lower():
                    # The whole address must be replaced: a click (ours or the model's) can leave the caret at the
                    # end, and the text would be appended. Ctrl+L selects the address again.
                    self.body.call("input", tool="computer_key", arguments={"key": normalize_key("Ctrl+l")})
                    time.sleep(0.1)
                elif action.get("x") is not None:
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
                    # A click on a field counts even when the app does not report the focus yet; whether the
                    # text arrived is checked after typing.
                    last = next((st["action"].get("type") for st in reversed(self.steps_so_far)
                                 if not str(st.get("result", "")).startswith(("refused", "not done"))), None)
                    if self.screen.elements and not editable and not self.recent_focus_key() and not self.clicked_field \
                            and last not in ("click", "double_click"):
                        return "refused: no text field is focused; click one first or pass its id"
                    current = ((focused or {}).get("value") or "").strip()
                    asked = " ".join([self.request] + self.said_so_far).lower()
                    if re.search(r"\brenam", asked) and current:
                        self.log.write("rename_field", value=current)
                        named = re.search(r"\brenam\w*\s+(?:the\s+)?(?:file\s+|folder\s+)?[\"“']?(.+?)[\"”']?"
                                          r"\s+(?:in|inside|from|to|as)\b", asked)
                        # The field must hold the item the user asked to rename, not the folder they mentioned.
                        wrong = (current.lower() != named.group(1).strip().lower()) if named \
                            else current.lower() not in asked
                        if wrong and current.lower() != text.strip().lower():
                            # Renaming the wrong file or folder is hard to notice and to undo.
                            return (f"refused: the item being renamed is “{current}”, which the user did not name; "
                                    "press Escape, open the right folder and select the item they named")
                asked = " ".join([self.request] + self.said_so_far)
                if len(text) >= 12 and "browser" not in (self.input_class or "").lower() and LOOKUP.search(asked):
                    untraced, noted_only = self.trace(text)
                    if untraced:
                        self.log.write("guard", guard="untraced facts", numbers=untraced)
                        return ("refused: these facts appear nowhere you read in this task: " + ", ".join(untraced)
                                + ". Go back to where they are shown, use read, then type them from PAGE TEXT")
                    if noted_only and not self.verified_once:
                        self.verified_once = True
                        self.log.write("guard", guard="facts only seen in the image", numbers=noted_only)
                        return ("refused once: " + ", ".join(noted_only) + " come only from your notes, not from text "
                                "you read. Check them with read where they are shown, or type again if the window has "
                                "no readable text")
                    if noted_only:
                        self.log.write("vision_only_fact", numbers=noted_only)
                # Line breaks and tabs are keys, not characters the keyboard layout can type.
                done = 0
                for number, line in enumerate(text.replace("\r\n", "\n").split("\n")):
                    if self.abort.is_set():
                        return f"stopped while typing, after {done} of {len(text)} characters"
                    if number:
                        self.body.call("input", tool="computer_key", arguments={"key": "Enter"})
                    for part_number, part in enumerate(line.split("\t")):
                        if part_number:
                            self.body.call("input", tool="computer_key", arguments={"key": "Tab"})
                        for start in range(0, len(part), 40):
                            if self.abort.is_set():
                                return f"stopped while typing, after {done} of {len(text)} characters"
                            self.body.call("input", tool="computer_type", arguments={"text": part[start:start + 40]})
                            done += len(part[start:start + 40])
                        done += 1
                landed = self.typed_landed(text)
                if landed is not None and not landed[0] and not action.get("submit"):
                    return (f"typed, but the text did not land in a field (the focused field holds “{landed[1][:60]}”); "
                            "an open list can swallow a click: click the field again, then type")
                if action.get("submit"):
                    self.body.call("input", tool="computer_key", arguments={"key": "Enter"})
                elif self.address_bar and not text.endswith("\n"):
                    # Text in the address bar is always meant to be opened; the model often waits instead of Enter.
                    self.address_bar = False
                    self.body.call("input", tool="computer_key", arguments={"key": "Enter"})
                    return "typed into the address bar and pressed Enter to go there"
                return "typed"
            if kind == "key":
                if (normalize_key(action.get("keys") or "") or "").lower() in ("ctrl+l", "f6", "alt+d", "tab"):
                    self.focus_moved = time.monotonic()
                keys = [normalize_key(k) for k in (action.get("keys") or "").split(",") if k.strip()][:6]
                if not keys or None in keys:
                    return f"error: unknown key in {action.get('keys')!r}"
                asked = " ".join([self.request] + self.said_so_far).lower()
                if any(k.lower() in ("ctrl+s", "ctrl+shift+s") for k in keys) and not SAVE_WORDS.search(asked):
                    return "refused: the user did not ask to save"
                for key in keys:
                    self.body.call("input", tool="computer_key", arguments={"key": key})
                if any(k.lower() in ("enter", "escape", "tab") for k in keys):
                    self.address_bar = False
                if keys and keys[-1].lower() in ("ctrl+l", "alt+d", "f6") and "browser" in (self.input_class or "").lower():
                    self.address_bar = True
                    return "ok, the address bar is selected even if it looks unchanged; type the address or search next"
                if keys and keys[-1].lower() in ("ctrl+c", "ctrl+x"):
                    copied = copied_text()
                    if copied:
                        return f"ok, copied “{short(copied, 80)}”"
                return "ok"
            if kind == "scroll":
                if action.get("x") is not None and action.get("y") is not None:
                    (nx, ny), _ = self.point(action)
                    self.body.call("input", tool="computer_move", arguments={"x": nx, "y": ny})
                elif self.crop is not None:
                    # Without a target, scroll the middle of the window being worked in, not wherever the pointer is.
                    cx, cy, cw, ch = self.crop
                    nx, ny = self.screen.normalized(cx + cw * 0.6, cy + ch / 2)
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
                was = (self.screen.focused() or {}).get("address")
                self.body.call("open", app=action.get("app") or "")
                for _ in range(20):
                    time.sleep(0.25)
                    if self.abort.is_set():
                        break
                    focused = self.screen.focused() if self.screen.layout() else None
                    if focused and (focused["address"] not in before or focused["address"] != was):
                        # A new window, or a single-instance app bringing its window forward.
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
                if SENSITIVE.search((window.get("class") or "").lower()) and not self.named(window):
                    return (f"refused: {window.get('class')} is not part of this request; "
                            "open the app the user asked for instead")
                self.body.call("window", address=window["address"], action="focus")
                self.scope.add(window["address"])
                return "focused"
            if kind == "window":
                return self.window_op(action)
            if kind == "read":
                page = self.page_text or ""
                window = self.screen.focused() or {}
                if not page and "browser" in (window.get("class") or "").lower():
                    page = self.read_pdf(window)
                    if page:
                        self.seen[f"pdf {window.get('title')}"] = page
                if not page:
                    return "no readable text in this window; read it from the image instead"
                words = [w for w in re.findall(r"[\w:.,€$£%-]+", (action.get("text") or "").lower()) if len(w) > 2]
                lines = page.split("\n")
                if words:
                    keep = set()
                    for i, line in enumerate(lines):
                        if any(w in line.lower() for w in words):
                            keep.update(range(max(0, i - 1), min(len(lines), i + 2)))
                    lines = [lines[i] for i in sorted(keep)] or lines
                self.read_view = "\n".join(lines)[:3500]
                return f"read {len(self.read_view)} characters of the window's text; it is shown as PAGE TEXT next step"
            if kind == "zoom":
                if action.get("x") is None or self.crop is None:
                    return "nothing to zoom into; give x and y in the focused window"
                zooms = 0
                for previous in reversed(self.steps_so_far):
                    if (previous.get("action") or {}).get("type") != "zoom":
                        break
                    zooms += 1
                if zooms >= 2:
                    return "refused: you already have the enlarged view; read what you need from it now"
                clamp = lambda v, d: min(max(float(v if v is not None else d), 0), 1000)
                x, y = clamp(action.get("x"), 0), clamp(action.get("y"), 0)
                if action.get("width") is not None or action.get("height") is not None:
                    w, h = clamp(action.get("width"), 450), clamp(action.get("height"), 450)
                else:  # a point: the area around it
                    w = h = 450
                    x, y = x - w / 2, y - h / 2
                w, h = max(w, 250), max(h, 250)
                x, y = min(max(x, 0), 1000 - w), min(max(y, 0), 1000 - h)
                self.zoom = (x, y, w, h)
                return "zoomed: the next step shows that area enlarged"
            if kind == "wait":
                end = time.monotonic() + max(0.2, min(3.0, float(action.get("seconds") or 1)))
                heard = self.request
                while time.monotonic() < end and not self.abort.is_set():
                    if self.live_speaking and self.request != heard:
                        return "waited; the user said more"
                    time.sleep(0.1)
                return "waited"
            return f"unknown action {kind}"
        except BodyError as error:
            return f"error: {error}"

    def named(self, window):
        """Whether the request or the user's later words name this window's app."""
        words = " ".join([self.request] + self.said_so_far).lower()
        cls = (window.get("class") or "").lower()
        parts = [part for part in re.split(r"[.\-_]", cls)
                 if len(part) > 3 and part not in ("enzim", "enzui", "github", "enzimos", "desktop")]
        if any(part in words for part in parts):
            return True
        if SENSITIVE.search(cls):
            return False  # chat, mail, password and terminal apps only by their own name
        return any(key in cls and any(word in words for word in synonyms) for key, synonyms in APP_WORDS.items())

    def in_scope(self, window):
        """Windows this task may type or click in: started in, opened or focused by it, or named.

        A window that first appeared during the task, such as a save dialog, came from the task's own actions."""
        cls = (window.get("class") or "").lower()
        if SENSITIVE.search(cls):
            return self.named(window)
        new = self.preexisting is not None and window.get("address") not in self.preexisting
        return new or window.get("address") in self.scope or self.named(window)

    def window_at(self, x, y):
        """The topmost app window under a desktop point (most recently focused first)."""
        hits = [w for w in self.screen.windows
                if w["at"][0] <= x < w["at"][0] + w["size"][0] and w["at"][1] <= y < w["at"][1] + w["size"][1]
                and w.get("workspace") == (self.screen.monitor or {}).get("workspace")]
        hits.sort(key=lambda w: w.get("focus_history", 99) if w.get("focus_history", -1) >= 0 else 99)
        return hits[0] if hits else None

    def trace(self, text):
        """Sorts the facts (numbers and times) in text by where they came from in this task.

        Returns (untraced, noted_only): facts found nowhere, and facts found only in the model's own notes or
        observations, as opposed to text read from windows, the user's words, copied text or the date."""
        found = numbers(text)
        found_dates = dates(text)
        found_names = names(text)
        if not found and not found_dates and not found_names:
            return [], []
        results = [str(s.get("result", "")) for s in self.steps_so_far
                   if not str(s.get("result", "")).startswith(("refused", "not done", "not finished"))]
        read = numbers(" ".join([self.request, today(), self.read_view] + self.said_so_far + results
                                + list(self.seen.values())))
        noted = numbers(" ".join(self.notes + [str(s.get("observation", "")) for s in self.steps_so_far]))
        sources = " ".join([self.request, today(), self.read_view] + self.said_so_far + results
                           + list(self.seen.values()))
        known_dates = dates(sources)
        noted_dates = dates(" ".join(self.notes + [str(s.get("observation", "")) for s in self.steps_so_far]))
        # A day of the month counts only together with its month: "31 May" is not traced by any 31 on the page.
        days = {d.split()[0] for d in found_dates}
        untraced = sorted(n for n in found if n not in read and n not in noted and n not in days)
        noted_only = sorted(n for n in found if n not in read and n in noted and n not in days)
        unread_dates = sorted(d for d in found_dates if d not in known_dates)
        if any(len(text) > 200 for text in self.seen.values()):
            # Dates are what the model tends to invent; with readable text around, one missing from it is untraced.
            # Times can be shown only graphically (a calendar grid), so they stay checkable from notes.
            untraced += unread_dates
        else:
            untraced += [d for d in unread_dates if d not in noted_dates]
            noted_only += [d for d in unread_dates if d in noted_dates]
        # A name the model saw only in a picture (a clipped calendar label, say) is checked once like a number.
        source_words = set(re.findall(r"[a-z]+", sources.lower()))
        noted_words = set(re.findall(r"[a-z]+", " ".join(self.notes + [str(s.get("observation", ""))
                                                                       for s in self.steps_so_far]).lower()))
        noted_only += sorted(n for n in found_names if n.lower() not in source_words and n.lower() in noted_words)
        # A name found nowhere at all (not in any text read, nor in the notes) was invented, for example a title
        # guessed from a cut-off label.
        untraced += sorted(n for n in found_names if n.lower() not in source_words and n.lower() not in noted_words)
        return untraced[:6], noted_only[:6]

    def table_problems(self, answer):
        """Times in an answer checked against the timetable rows read in this task: the column must run on the
        days asked for, and "first"/"last" must be the earliest/latest such time in that row."""
        if not self.table_facts:
            return []
        asked = " ".join([self.request] + self.said_so_far).lower()
        values = {f"{int(h):02d}:{m}" for h, m in re.findall(r"\b(\d{1,2})[:.](\d{2})\b", answer)}
        weekday = bool(re.search(r"\bweek ?days?\b|monday to friday", asked))
        named = [d[:3] for d in FULL_DAYS if re.search(r"\b" + d + r"s?\b", asked)]

        def fits(days):
            days = set(days)
            if not days:
                return True  # a column whose days could not be read is not held against the answer
            if named:
                return any(d in days for d in named)
            if weekday:
                return bool(days & {"mon", "tue", "wed", "thu", "fri"})
            return True

        def show(fact):
            return f"{fact['value']} ({', '.join(fact['days']) or 'unknown days'})"

        # Only rows the request names (a station, a stop) are compared; other tables may share the same times.
        asked_words = set(re.findall(r"[a-z]{4,}", asked)) - {"train", "first", "last", "time", "from", "with"}
        named_rows = [f for f in self.table_facts if asked_words & set(re.findall(r"[a-z]{4,}", f["row"].lower()))]
        problems = []
        for value in sorted(values):
            seen = [f for f in named_rows if f["value"] == value]
            if not seen:
                continue
            if not any(fits(f["days"]) for f in seen):
                problems.append(f"{value} is only in columns for {', '.join(sorted({d for f in seen for d in f['days']}))}, "
                                f"not the days asked for")
                continue
            rows = {f["row"] for f in seen if fits(f["days"])}
            # "First"/"last" compares departures from the place the request starts from, not arrivals elsewhere.
            origin = re.search(r"\bfrom ([a-z ]+?)(?: to | on |,|$)", asked)
            origin_words = set(re.findall(r"[a-z]{4,}", origin.group(1))) if origin else set()
            if origin_words:
                rows = {row for row in rows if origin_words & set(re.findall(r"[a-z]{4,}", row.lower()))}
            # Only columns whose days are known can show that another time is earlier or later.
            same_row = [f for f in named_rows if f["row"] in rows and f["days"] and fits(f["days"])
                        and (not re.search(r"\bmorning\b", asked) or f["value"] < "12:00")]
            if re.search(r"\b(first|earliest)\b", asked):
                earlier = sorted((f for f in same_row if f["value"] < value), key=lambda f: f["value"])
                if earlier:
                    problems.append(f"{value} is not the first: the same row ({earlier[0]['row']}) has "
                                    f"{show(earlier[0])}")
            if re.search(r"\b(last|latest)\b", asked):
                later = sorted((f for f in same_row if f["value"] > value), key=lambda f: f["value"])
                if later:
                    problems.append(f"{value} is not the last: the same row ({later[-1]['row']}) has {show(later[-1])}")
        return problems

    def typed_landed(self, text):
        """Whether typed text shows up in the focused field, read back from its accessibility value."""
        if "\n" in text or len(text) > 200:
            return None
        time.sleep(0.15)
        try:
            self.screen.layout()
            self.screen.tree(self.screen.focused(), limit=120)
        except Exception:
            return None
        field = next((e for e in self.screen.elements.values() if "focused" in e["flags"]
                      and e["role"] in ("entry", "combo box", "text", "spin button")), None)
        if field is None:
            return None  # nothing readable to check against
        value = field.get("value") or ""
        squash = lambda t: re.sub(r"[^0-9a-z]", "", t.lower())
        tail = squash(text)[-16:]
        return (not tail or tail in squash(value), value)

    def read_pdf(self, window):
        """Text of the document a browser tab shows, when it is a PDF: copy its address as a user would,
        fetch the same file read-only and extract the text. The user's clipboard is put back."""
        if ".pdf" not in (window.get("title") or "").lower():
            return ""
        try:
            before = subprocess.run(["wl-paste", "-n"], capture_output=True, timeout=1.5).stdout
        except (OSError, subprocess.TimeoutExpired):
            before = None
        try:
            for key in ("Ctrl+l", "Ctrl+c", "Escape"):
                self.body.call("input", tool="computer_key", arguments={"key": key})
                time.sleep(0.12)
            url = copied_text()
        finally:
            if before is not None:
                subprocess.run(["wl-copy"], input=before, timeout=2)
        if not re.fullmatch(r"https?://\S{1,2000}", url or ""):
            self.log.write("pdf_read", error="no address")
            return ""
        folder = RUNTIME / "enzimos-handsfree"
        folder.mkdir(mode=0o700, exist_ok=True)
        pdf = folder / "read.pdf"
        try:
            request = urllib.request.Request(url, headers={"User-Agent": "Mozilla/5.0"})
            with urllib.request.urlopen(request, timeout=15) as response:
                data = response.read(20 * 1024 * 1024 + 1)
            if len(data) > 20 * 1024 * 1024 or not data.startswith(b"%PDF"):
                self.log.write("pdf_read", error="not a PDF or too large")
                return ""
            pdf.write_bytes(data)
            os.chmod(pdf, 0o600)
            text = subprocess.run(["pdftotext", "-layout", "-l", "20", str(pdf), "-"], capture_output=True,
                                  timeout=20).stdout.decode(errors="replace")
            tables, facts = pdf_tables(pdf)
        except (OSError, ValueError, subprocess.TimeoutExpired) as error:
            self.log.write("pdf_read", error=str(error)[:200])
            return ""
        finally:
            pdf.unlink(missing_ok=True)
        self.log.write("pdf_read", chars=len(text), table_facts=len(facts))
        self.table_facts.extend(facts)
        plain = "\n".join(line.rstrip() for line in text.splitlines() if line.strip())
        if tables:
            # Rows first, each time with the days of its column: flattened text loses which column a time is in.
            return ("TIMETABLE ROWS (each time with the days its column runs):\n" + tables
                    + "\n\nFULL TEXT:\n" + plain)
        return plain

    def keyboard_scope(self):
        """Typing and keys go only to windows in this task's scope."""
        self.screen.layout()
        window = self.screen.focused()
        if window is None:
            return "refused: no window is focused"
        if not self.in_scope(window):
            return (f"refused: {window.get('class')} is not part of this request; "
                    "use a window the user named or that you opened")
        self.scope.add(window["address"])
        self.input_class = window.get("class")
        return None

    def recent_focus_key(self):
        """True right after Ctrl+L or a click, when the tree may not show the new focus yet."""
        return time.monotonic() - getattr(self, "focus_moved", 0) < 4

    def window(self, action):
        window = self.screen.by_label(action.get("window"))
        if window is None:
            raise BodyError("no such window")
        return window

    def fill_window_op(self, action):
        """A window action without its op: take it from a misplaced field or the request. Runs before the
        safety checks, so an inferred close still asks first."""
        if action.get("type") != "window" or action.get("op") in self.WINDOW_OPS:
            return action
        if action.get("window") in self.WINDOW_OPS:
            # The op was put where the window id belongs: it means the focused window.
            focused = self.screen.focused()
            return dict(action, op=action["window"], window=self.screen.label(focused) if focused else None)
        asked = " ".join([self.request] + self.said_so_far).lower().replace("full screen", "fullscreen")
        named = [op for op, words in (("maximize", ("maximi",)), ("fullscreen", ("fullscreen",)),
                                      ("close", ("close", "shut")))
                 if any(word in asked for word in words)]
        if "half" in asked or "side by side" in asked:
            side = self.side_for(action, asked)
            if side:
                self.log.write("guard", guard="window op from request", op=side)
                return dict(action, op=side)
            # One side named means one window to place.
            named = [op for op, word in (("left_half", "left"), ("right_half", "right")) if word in asked]
        if len(named) == 1:
            self.log.write("guard", guard="window op from request", op=named[0])
            return dict(action, op=named[0])
        return action

    def side_for(self, action, asked):
        """The half the request gives this window: the clause naming its app, or for "side by side" the order
        the apps are named in (first on the left)."""
        window = self.screen.by_label(action.get("window")) or {}
        app = (window.get("class") or "").rsplit(".", 1)[-1].lower()
        words = {"text": ("text", "editor", "note"), "browser": ("browser", "web")}.get(app, (app,) if app else ())
        if not words:
            return None
        clauses = re.split(r"\band\b|,|;", asked)
        for clause in clauses:
            if any(word in clause for word in words):
                if "left" in clause:
                    return "left_half"
                if "right" in clause:
                    return "right_half"
        if "side by side" in asked:
            positions = [(asked.find(w), w) for w in words if w in asked]
            if positions:
                mine = min(positions)[0]
                others = [asked.find(w) for w in ("text", "editor", "browser", "clock", "calendar", "calculator",
                                                  "files", "weather", "music", "photos", "mail")
                          if w in asked and w not in words]
                if others:
                    return "left_half" if mine < min(others) else "right_half"
        return None

    WINDOW_OPS = ("move", "resize", "maximize", "fullscreen", "float", "close", "left_half", "right_half")

    def window_op(self, action):
        op = action.get("op")
        if op not in self.WINDOW_OPS:
            return "error: say which op, one of " + ", ".join(self.WINDOW_OPS)
        window = self.window(action)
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

    def moved_since_observed(self, action, now):
        """Changed thumbnail pixels around a pointer target since the frame the model saw, if many."""
        if action.get("type") not in ("click", "double_click", "right_click", "drag") or action.get("x") is None \
                or now is None or getattr(self, "observed", None) is None:
            return 0
        lx, ly = self.logical_point(action)
        lw, lh = self.screen.logical_size()
        tx = (lx - self.screen.monitor["x"]) / lw * 480
        ty = (ly - self.screen.monitor["y"]) / lh * 300
        box = (max(0, int(tx - 30)), max(0, int(ty - 12)), min(480, int(tx + 30)), min(300, int(ty + 12)))
        changed = changed_pixels(self.observed.crop(box), now.crop(box))
        return changed if changed >= 60 else 0

    def thumbnail(self):
        try:
            image, _ = self.screen.capture(scale=0.25)
        except BodyError:
            return None
        return self.screen.mask_own(image.convert("L")).resize((480, 300))

    def settle(self, action):
        """Wait until the screen stops changing (or a short limit); returns the last thumbnail."""
        kind = action.get("type")
        if kind == "wait":
            return self.thumbnail()
        time.sleep(0.12 if kind in ("key", "type") else 0.25)
        previous = None
        deadline = time.monotonic() + (2.5 if kind in ("open_app", "focus_window") else 1.2)
        while time.monotonic() < deadline and not self.abort.is_set():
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
        self.speak(question)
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
