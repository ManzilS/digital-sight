# `cue/` — Operator & Developer Control Interface for AgentDigitalSight

`cue/` is the third top-level component of AgentDigitalSight, sitting alongside `eye/` (`sight-server`, `:48721`) and `hand/` (`sight-hand`, `:48722`).

- **Network Model (Tailscale-First):** `sight-server` and `sight-hand` stay strictly loopback-only (`127.0.0.1`) for security. `cue` binds to `127.0.0.1:48720` by default (configurable via `CUE_HOST` / `CUE_PORT`; see Security below) and serves both the mobile-friendly Web UI and `/api/*` from one origin, proxying to Eye, Hand, and LM Studio strictly over `127.0.0.1` (bypassing any system HTTP proxy). Open `http://<tailscale-ip>:48720` on any phone or laptop on your Tailnet—no public server required.
- **Auth:** Without `CUE_PIN`, Cue answers loopback clients only. Listening on any other address requires a PIN of 6+ characters (`start-cue.ps1 -Listen tailscale` generates one). See [Security](#security).

---

## 1. Modes & Feature Map

### Mode A: **User Mode** (Mobile-First, Zero-Clutter)
Designed for phone (`390×844`) and desktop daily use:
1. **Goal Composer & Quick Presets:** Plain-English instruction input, editable one-tap preset chips, live LM Studio model dropdown, and `Run` / `Stop` action.
2. **Live Screen & Step Feed:** Live frame preview (tap to expand), plain-English step feed (`Closing popup...`, `Typing email...`, `Clicking Submit...`), live status pill (`Idle`, `Running`, `Paused`, `Needs Approval`, `Done`, `Stopped`, `Error`).
3. **Safety & Emergency Controls:**
   - Read-only **Gate Mode badge** (`strict` / `guarded` / `risky` from `sight-hand /health`).
   - **Pending Approvals drawer** whenever `NeedsUser` fires (`approval_id`, reason, target), with **Allow once** and **Refuse** for the step the current run waits for.
   - Thumb-accessible **Pause / Resume** and **EMERGENCY STOP** button.
4. **Run History:** Recent runs list with status, duration, step count, and expandable summary.

### Mode B: **Dev Mode** (Full Observability & Debugging Workbench)
Designed for debugging `eye`, `hand`, and local LLM planners:
1. **Interactive Live Frame + Bounding-Box Canvas Inspector:**
   - Live `/api/eye/frame.jpg` with toggleable overlays: **Elements** (color-coded by `ElementRole`), **Regions / Dialogs**, **Dirty Regions**, **Safe Points**, and **Query Matches**.
   - Click/tap any box to inspect full `UiElement` JSON (`id`, `role`, `label`, `confidence`, `provenance`, `bounds`, `safe_point`, `state`, `region`).
2. **Eye Query & Perception Debugger:**
   - Run `POST /api/eye/query` with `target`, `role_hint`, `max_tier` (`0`/`1`/`2`), `min_confidence` -> inspect `QueryStatus`, ranked candidates, `route_trace`, and highlight matches on canvas.
   - **Scene Text Inspector:** Exact formatted `scene_text.py` text + `Changes since previous step:` diff + estimated token count.
   - **Source & Session Manager:** Switch monitors/windows/cameras/push, load built-in `/api/eye/test-set` images.
   - **Visual Memory Manager:** List persistent icons (`/api/eye/memory`), teach from selected box (`/api/eye/memory/teach`), or delete entries.
3. **Manual Hand Action Tester:**
   - Fire any `POST /api/hand/act` (`click`, `double_click`, `right_click`, `hover`, `drag`, `type`, `key`, `scroll`) on the selected element (or manual target) and inspect the full `ActResult` JSON (`status`, `elapsed_ms`, `point`, `to_point`, `bypassed_gate`, `changed_areas`).
4. **LLM Transcript, Audit Log & Service Health:**
   - Per-step inspector: exact prompt, raw LLM output (including `<think>`), parsed action batch, latency breakdown (`eye_ms`, `llm_ms`, `hand_ms`).
   - Live `hand_audit.jsonl` viewer.
   - Service Health panel: Eye (`tier1`, `tier2`), Hand (`backend`, `gate_mode`, `killed`), LM Studio loaded models, and one-tap **Tailscale URL** copy.

---

## 2. Backend HTTP & SSE API Contract (`cue/server/`, port `48720`)

All JSON responses are `application/json`. Static SPA built in `cue/web/dist/` is served at `/` with fallback to `index.html`.

### System & Auth
- `GET /api/status` -> `{ ok, mock_mode, tailscale_urls: string[], pin_required: bool, eye: { ok, detail, health }, hand: { ok, detail, health }, llm: { ok, models: string[], url }, active_session: string | null, runner: { state, run_id, goal, step, max_steps } }`
- `POST /api/auth/unlock` `{ pin }` -> `{ ok: true }` (sets a random `cue_session` HttpOnly cookie when `CUE_PIN` is configured; rate limited)

### Eye Proxy (`/api/eye/*`)
- `GET /api/eye/sources` -> Eye `/sources`
- `GET /api/eye/test-set` -> Eye `/test-set`
- `GET /api/eye/sessions` -> Eye `/sessions`
- `POST /api/eye/sessions` `{ mode, target?, monitor_id? }` -> creates session and sets `active_session`
- `POST /api/eye/session/select` `{ session_id }` -> sets `active_session`
- `DELETE /api/eye/sessions/{id}` -> deletes session
- `GET /api/eye/observe` (`?session_id=&include_coords=0|1`) -> `{ observation, elements, scene_text, token_estimate, eye_ms }`
- `GET /api/eye/frame.jpg` (`?session_id=`) -> `image/jpeg` (live frame or mock synthetic frame in `CUE_MOCK=1`)
- `POST /api/eye/query` `{ target, role_hint?, max_tier?, min_confidence?, session_id? }` -> Eye `/sessions/{id}/query`
- `POST /api/eye/test-image` `{ name, session_id? }` -> Eye `/sessions/{id}/test-image`
- `GET /api/eye/memory` -> Eye `/memory`
- `POST /api/eye/memory/teach` `{ label, bounds, role?, session_id? }` -> Eye `/memory/teach`
- `DELETE /api/eye/memory/{label}` -> Eye `/memory/{label}`

### Hand Proxy (`/api/hand/*`)
- `GET /api/hand/health` -> Hand `/health`
- `GET /api/hand/approvals` -> Hand `/approvals`
- `POST /api/hand/approvals/{id}` `{ approve: true|false }` -> a person's answer; 409 unless the current run waits for exactly this step
- `POST /api/hand/act` `<ActRequest>` -> Hand `/act`
- `GET /api/hand/audit` (`?limit=100`) -> `{ entries: [...] }` parsed from `HAND_AUDIT_LOG` (or `cue/data/hand_audit.jsonl`)

### Autonomous Goal Runner & Events (`/api/runs/*`, `/api/events`)
- `POST /api/runs` `{ goal, model, max_steps?, max_tokens?, window? }` -> starts background autonomous run, returns `{ run_id, status: "running" }`
- `GET /api/runs` -> `{ runs: [...] }` (most recent first, persisted in `cue/data/runs.jsonl`)
- `GET /api/runs/{run_id}` -> full run record including all step transcripts (`prompt`, `raw_llm`, `thought`, `actions`, `results`, `timings`)
- `POST /api/runs/pause` -> pauses active run before next step
- `POST /api/runs/resume` -> resumes paused run
- `POST /api/runs/stop` -> stops active run immediately (emergency stop)
- `GET /api/events` -> Server-Sent Events (`text/event-stream`) emitting `status`, `step`, `log`, `done`, `error` events in real time.

---

## 3. Running Locally & Over Tailscale

```sh
# 1. Build frontend
cd cue/web && npm install && npm run build

# 2. Start Cue server (binds 127.0.0.1:48720; set CUE_MOCK=1 for offline UI demo)
python cue/server/app.py
```
Then open `http://127.0.0.1:48720` locally or `http://<your-tailscale-ip>:48720` from your phone.

## Security

Cue can move the real mouse and type on the real keyboard, so reaching its API is the same as
sitting at the computer. Rules (code in [`cue/server/security.py`](../server/security.py),
tests in [`cue/server/test_security.py`](../server/test_security.py)):

| Threat | Defence |
|---|---|
| Someone on the same Wi-Fi/LAN | Cue binds `127.0.0.1` by default. `start-cue.ps1 -Listen tailscale` binds only the Tailscale address. Every-interface binds (`0.0.0.0`, `::`) need `-Listen lan` / `CUE_ALLOW_ALL_INTERFACES=1`. |
| Reaching Cue without a PIN | Cue refuses to start on a non-loopback address without a PIN of 6+ characters. Without a PIN it serves loopback clients only, whatever address it is bound to. The launcher generates an 8-digit PIN when needed. |
| Guessing the PIN | 5 free attempts per client, then a 30 s lockout that doubles per further failure (max 15 min); at most 30 failures per minute across all clients. Header PINs share the counter. |
| Stolen cookie revealing the PIN | Unlocking issues a random 256-bit session token (HttpOnly, SameSite=Strict, 12 h); the PIN is never stored in the browser. Sessions live in memory; restarting Cue signs everyone out. `POST /api/auth/logout` revokes one. |
| A web page you visit attacking Cue (DNS rebinding) | The `Host` header must be an IP literal, `localhost`, or a name in `CUE_ALLOWED_HOSTS` (the launcher adds your Tailscale MagicDNS name). |
| A web page you visit attacking Cue (CSRF) | POST/PUT/PATCH/DELETE with a foreign `Origin` or `Sec-Fetch-Site: cross-site` are refused. |
| Clickjacking | `X-Frame-Options: DENY`, `frame-ancestors 'none'`, plus `nosniff` and `no-referrer`. |
| Other programs on this computer driving the eye/hand directly | The launcher gives the eye and hand fresh random bearer tokens on every start (it used to turn auth off). Both only listen on loopback and refuse browser-origin and non-loopback `Host` requests. |
| Leaking machine details before unlock | `/api/status` returns only `pin_required`/`authenticated` until unlocked. |
| Unattended destructive actions | The hand starts in `guarded`. `risky` must be passed explicitly and the launcher prints a warning. |

Not covered: Cue speaks plain HTTP. Over Tailscale the link is already encrypted by WireGuard;
on `-Listen lan` it is not, so the PIN and session cookie cross the network in the clear.
Use Tailscale.

