# AgentDigitalSight

Lets AI agents see and use a computer from pixels alone. Two parts, each in its own folder and
meant to run on its own machine:

| Folder | Part | What it does |
|---|---|---|
| [`cue/`](cue/) | The cue (`cue/server` + `cue/web`) | Mobile-friendly Tailscale-ready Web UI (`0.0.0.0:48720`) with **User Mode** (goal composer, live screen, SSE timeline, approvals, emergency stop) and **Dev Mode** (SVG bounding-box canvas inspector, Eye query/trace debugger, scene text, manual Hand tester, Visual Memory manager, audit log). |
| [`eye/`](eye/) | The eye (`sight-server`) | Watches a screen (DXGI/GDI capture, window, camera, or push) and reports what's on it: elements, labels, regions/dialogs, changes. Observation only. |
| [`hand/`](hand/) | The hand (`sight-hand`) | Takes one step from an agent ("click this", "type that") and turns it into mouse and keyboard input, checking with the eye before and after. Supports `strict`, `guarded`, and unattended `risky` gate modes with audit logging and kill-switches. |
| [`hand/tools/sight_agent/`](hand/tools/sight_agent/sight_agent.py) | Standalone agent (`sight-agent`) | Runs a plain-English goal autonomously against `sight-server` + `sight-hand` + any OpenAI-compatible local LLM, adapting automatically to `/health`'s `gate_mode`. |
| [`hand/tools/sight_mcp/`](hand/tools/sight_mcp/server.py) | MCP server (`sight-mcp`) | Zero-dependency JSON-RPC 2.0 stdio MCP server exposing `hand_health`, `observe_screen`, `query_element`, and `act` for Claude, Antigravity, Cursor, or any MCP client. |

The agent decides, the eye perceives, the hand acts, and the cue gives you mobile & desktop control. The hand only talks to the eye over HTTP, and Cue proxies to both over localhost so Eye and Hand remain loopback-only while Cue serves your Tailscale network.

```sh
cd eye  && cargo run --release -p sight-server   # :48721 (loopback)
cd hand && cargo run --release -- --risky        # :48722 (loopback; set HAND_BACKEND=win32 for real input)
cd cue/web && npm install && npm run build       # build mobile-friendly UI once
python cue/server/app.py                         # 0.0.0.0:48720 (Tailscale-ready; CUE_MOCK=1 for demo)
```

### Documentation & Benchmark Changelogs
- Eye perception & compute benchmarks: [`eye/docs/benchmark-changelog.md`](eye/docs/benchmark-changelog.md)
- Hand architecture & gate modes: [`hand/docs/design.md`](hand/docs/design.md)
- Web & autonomous `"risky"` benchmarks (run-by-run changelog): [`hand/benchmarks/web/SUMMARY.md`](hand/benchmarks/web/SUMMARY.md)
- Desktop Notepad agent benchmarks: [`hand/benchmarks/agent/SUMMARY.md`](hand/benchmarks/agent/SUMMARY.md)
