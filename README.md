# AgentDigitalSight

Lets AI agents see and use a computer from pixels alone. The eye, hand and Cue all run on the
computer being controlled (the eye and hand listen on loopback only); you reach Cue from other
devices over Tailscale. Each part lives in its own folder:

| Folder | Part | What it does |
|---|---|---|
| [`cue/`](cue/) | The cue (`cue/server` + `cue/web`) | Mobile-friendly Web UI (`127.0.0.1:48720`; `-Listen tailscale` for your phone, PIN required) with **User Mode** (goal composer, live screen, SSE timeline, approvals, emergency stop) and **Dev Mode** (SVG bounding-box canvas inspector, Eye query/trace debugger, scene text, manual Hand tester, Visual Memory manager, audit log). |
| [`eye/`](eye/) | The eye (`sight-server`) | Watches a screen (DXGI/GDI capture, window, camera, or push) and reports what's on it: elements, labels, regions/dialogs, changes. Observation only. |
| [`hand/`](hand/) | The hand (`sight-hand`) | Takes one step from an agent ("click this", "type that") and turns it into mouse and keyboard input, checking with the eye before and after. Supports `strict`, `guarded`, and unattended `risky` gate modes with audit logging and kill-switches. |
| [`hand/tools/sight_agent/`](hand/tools/sight_agent/sight_agent.py) | Standalone agent (`sight-agent`) | Runs a plain-English goal autonomously against `sight-server` + `sight-hand` + any OpenAI-compatible LLM (local, or OpenRouter/OpenAI), adapting automatically to `/health`'s `gate_mode`. |
| [`hand/tools/sight_mcp/`](hand/tools/sight_mcp/server.py) | MCP server (`sight-mcp`) | Zero-dependency JSON-RPC 2.0 stdio MCP server exposing `hand_health`, `observe_screen`, `query_element`, and `act` for Claude, Antigravity, Cursor, or any MCP client. |

The agent decides, the eye perceives, the hand acts, and the cue gives you mobile & desktop control. The hand only talks to the eye over HTTP, and Cue proxies to both over localhost so Eye and Hand remain loopback-only while Cue serves your Tailscale network.

```sh
cd eye  && cargo run --release -p sight-server   # :48721 (loopback)
cd hand && cargo run --release -- --risky        # :48722 (loopback; set HAND_BACKEND=win32 for real input)
cd cue/web && npm install && npm run build       # build mobile-friendly UI once
python cue/server/app.py                         # 127.0.0.1:48720 (CUE_MOCK=1 for demo)
```

Model files are not included; the eye works without them but is much better with them. See
[`eye/MODELS.md`](eye/MODELS.md) for where to get them, and note that the detector is AGPL-3.0.

### Cloud models

The agent runs on local models by default. To use OpenRouter (or OpenAI), set
`OPENROUTER_API_KEY` in your environment and name the model with a prefix, e.g.
`openrouter:google/gemini-2.5-flash`. See [`hand/docs/cloud-models.md`](hand/docs/cloud-models.md),
including what screen information is sent to the provider.

### Security

Cue listens on this computer only by default. To use it from your phone, run
`.\start-cue.ps1 -Listen tailscale`: it binds only the Tailscale address and prints a random PIN.
The eye and hand always get fresh random tokens, and the hand starts in `guarded` mode
(`-GateMode risky` lets the agent submit, send, delete and pay without asking). Details and the
threat model: [`cue/docs/design.md#security`](cue/docs/design.md#security).

### Testing

```sh
python -m pip install -r requirements-dev.txt && python -m playwright install chromium
python -m pytest                            # every Python test (Cue, agent, MCP, scene text, web bench)
cd eye  && cargo test --workspace           # eye crates, incl. sight-server HTTP tests
cd hand && cargo test --workspace           # hand batteries
```

CI ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)) runs all three on Windows for every push to `main` and every PR.
Benchmark output (raw results, transcripts, logs, screenshots) is stored in Git LFS: install `git lfs` before cloning.

### Documentation & Benchmark Changelogs
- Eye perception & compute benchmarks: [`eye/docs/benchmark-changelog.md`](eye/docs/benchmark-changelog.md)
- Hand architecture & gate modes: [`hand/docs/design.md`](hand/docs/design.md)
- Web & autonomous `"risky"` benchmarks (run-by-run changelog, tuning set): [`hand/benchmarks/web/SUMMARY.md`](hand/benchmarks/web/SUMMARY.md)
- Held-out web benchmark (unseen, seeded pages; rules for using it): [`hand/benchmarks/web/HOLDOUT.md`](hand/benchmarks/web/HOLDOUT.md)
- Assistant benchmark (12 everyday chores ranked by difficulty, for comparing local and cloud models): [`hand/benchmarks/assistant/README.md`](hand/benchmarks/assistant/README.md)
- Desktop Notepad agent benchmarks: [`hand/benchmarks/agent/SUMMARY.md`](hand/benchmarks/agent/SUMMARY.md)

### License

MIT, see [`LICENSE`](LICENSE). Third-party model weights are not covered by it; see [`eye/MODELS.md`](eye/MODELS.md).
