# Hands-free: brain and body

Hands-free has two halves. The **body** is the Shell
(`shell/src/desktop_control/handsfree.rs`). It owns everything that needs
trust: starting the agent, the desktop-control lease, input injection, window
operations, screen capture, the status pill, and connections to the AI
gateway. The **brain** is the agent (`handsfree/agent.py`, packaged as
`/usr/lib/enzimos-handsfree/agent`). It listens, plans, and asks the body to
act. The brain holds no privileges of its own: it has no input devices, no
compositor socket and no network.

This file describes the boundary between them, so the brain can be replaced
(for example by a Rust port inside the agent harness) without touching the
body.

## Start

The Shell starts the agent when the person presses Super+Shift+H, and only
when `enabled` is true in `$XDG_CONFIG_HOME/enzimos/handsfree.json`
(Settings › Hands-free). The executable is the root-owned packaged agent. A
developer copy at `~/.local/share/enzimos-handsfree/agent` is used only when
no packaged agent is installed, and only if it is a regular executable file
owned by the user that neither the group nor others can write.

The agent inherits:

| Descriptor | Purpose |
|---|---|
| stdin, stdout | One end of a Unix stream socketpair: the **body channel** (below). |
| `ENZIMOS_HANDSFREE_AI_FD` | The number of an inherited descriptor: the **AI channel** (below). |

When the person stops hands-free (Super+Esc, the pill, or turning off desktop
control), the Shell sends `{"event":"stop"}` and then ends the process.

## Body channel

The channel carries newline-delimited JSON in both directions.

**Requests** from the brain look like `{"id": N, "op": "...", ...}`. Each one
gets a reply with the same `id`: `{"id": N, "ok": true, "result": ...}` or
`{"id": N, "ok": false, "error": "text"}`. Requests are handled one at a time,
in order.

| `op` | Fields | Result |
|---|---|---|
| `status` | `phase` (`starting`, `listening`, `heard`, `working`, `done`, `held`, `confirm`), `text`, `detail`, `request`, `partial`, `step`, `steps_total`, `plan_next` (≤ 2 strings), `steer`, `confirm_verb`, `recoverable` | `null`. Updates the pill. The body caps the length of each string and strips control characters. |
| `lease` | — | `{"active": true}` once the person allows desktop control. The body shows the consent prompt; the error is "Desktop control wasn't allowed". |
| `input` | `tool` (`computer_move`, `computer_click`, `computer_double_click`, `computer_right_click`, `computer_drag`, `computer_scroll`, `computer_key`, `computer_type`), `arguments` (the desktop-control tool arguments) | `null`. Needs an active lease. Keys and typing are refused when no app window is focused or the focused window is a terminal. |
| `windows` | — | A list of `{address, pid, class, title, at, size, workspace, floating, fullscreen, stable_id, focus_history, focused}`. |
| `window` | `address`, `action` (`focus`, `close`, `fullscreen`, `maximize`, `float`, `move` with `x`/`y`, `resize` with `width`/`height`, at least 120 × 80) | `null`. |
| `pill` | `x`, `y` | `null`. Moves the pill out of the way of the window being worked in. |
| `apps` | — | The installed app names that `open` accepts. |
| `open` | `app` | `null`. Launches the app by its listed name. |
| `capture` | `scale` (0.1–1, default 0.5); either `stable_id` (one window) or `output` (default: the focused output) | `{path, scale, source, captured_ms, unix_ms}`. The frame is a JPEG at `path`, in a private 0700 runtime folder. The body reuses 8 frame files in turn. |

**Events** from the body look like `{"event": "..."}`:

| `event` | Meaning |
|---|---|
| `stop` | The person stopped hands-free. Abort at once. |
| `lease_ended` | Desktop control was turned off or revoked. |
| `confirm` (`yes`: bool) | The person answered a confirmation from the pill. |
| `say` (`text`) | Text the person typed into the pill instead of speaking. |

## AI channel

The brain reaches models only through the AI gateway
(`enzimos-ai-gateway`), and only through the Shell:

1. The brain writes one byte (`c`) to the AI channel.
2. The Shell connects to `$XDG_RUNTIME_DIR/enzimos-ai-gateway/service.sock`.
   It answers with `c` and the connected descriptor (SCM_RIGHTS), or with `n`
   and no descriptor when the gateway can't be reached.
3. The brain sends exactly one HTTP/1.1 request on that connection:
   `POST /v1/chat/completions` with the header `X-Enzimos-Caller: handsfree`.

The gateway sees the Shell as the peer of each connection (SO_PEERCRED, then
the executable path). It trusts the `X-Enzimos-Caller` header only from the
Shell. For a hands-free request the gateway:

- routes to the provider chosen as `handsfree_provider` (Settings ›
  Hands-free › Model source). It never uses the default provider. With no
  choice the request is refused.
- requires that provider to advertise the `vision` capability.
- refuses a cloud provider unless `handsfree_cloud_consent` is true. That
  consent is separate from the general AI consent.
- answers a refusal with a non-200 status and `{"error": "text"}`. The brain
  shows that text to the person.

The brain sends no API key and holds no network address; the gateway adds
the credential for the chosen provider.

## Preferences the brain reads

`$XDG_CONFIG_HOME/enzimos/handsfree.json`, written by Settings:

| Key | Default | Meaning |
|---|---|---|
| `enabled` | `false` | Read by the Shell: hands-free may start. |
| `act_while_speaking` | `true` | Start on the first words instead of the end of the sentence. |
| `verify_thinking` | `true` | The final check reasons before answering. |
| `voice` | `false` | Speak questions, confirmations and results. |
| `diagnostics` | `false` | Keep step logs and frames under `$XDG_STATE_HOME/enzimos-handsfree/sessions` for 7 days. When this is off, nothing is written and earlier sessions are removed. |

Settings keeps keys it does not know, so test-only keys (`speech_socket`,
`listen_microphone`) survive a change made in Settings.
