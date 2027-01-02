# AgentDigitalSight

> **Early preview.** It works on many real websites and fails on many others; the scores below show both. It runs on
> Windows only. It has not been installed on a fresh computer by anyone else yet, so expect rough edges, and please open an
> issue when something breaks. It moves the real mouse and types on the real keyboard: start in the default `guarded` mode,
> and do not leave it alone with accounts or payments.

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

### Getting started

**Without building anything:** download the ready-to-run folder from the
[releases](https://github.com/ManzilS/digital-sight/releases), unpack it, and run these in it. You need Windows 11,
[Python 3.13](https://www.python.org/downloads/) and a language model (see below). The programs are not signed, so Windows may
warn you about them; they are built by GitHub from this repository (`.github/workflows/windows-build.yml`).

```powershell
python -m pip install -r requirements.txt
powershell -ExecutionPolicy Bypass -File .\setup-models.ps1     # what the eye reads the screen with, about 90 MB
.\start-cue.bat                                                  # then open http://127.0.0.1:48720
```

**From the source:**

You need Windows 11, [Rust](https://rustup.rs), Python 3.13, Node.js, and a language model: a local one in
[LM Studio](https://lmstudio.ai) (Gemma 4 12B fits on a 12 GB graphics card) or a cloud one (see below).

```powershell
cd eye;     cargo build --release; cd ..
cd hand;    cargo build --release; cd ..
cd cue/web; npm install; npm run build; cd ../..
python -m pip install -r requirements.txt
.\setup-models.ps1       # downloads what the eye reads the screen with, and checks it
.\start-cue.ps1          # starts everything; then open http://127.0.0.1:48720
```

Or start the parts one by one:

```sh
cd eye  && cargo run --release -p sight-server   # :48721 (loopback)
cd hand && cargo run --release -- --risky        # :48722 (loopback; set HAND_BACKEND=win32 for real input)
cd cue/web && npm install && npm run build       # build mobile-friendly UI once
python cue/server/app.py                         # 127.0.0.1:48720 (CUE_MOCK=1 for demo)
```

`setup-models.ps1` gets our own detector. Microsoft's OmniParser is better (84% of the controls on public pages named
rightly, ours 81%, none 57%), and all scores below were measured with it, but it is under the AGPL-3.0:
`.\setup-models.ps1 -Detector omniparser -Replace` asks you to accept that first. See [`eye/MODELS.md`](eye/MODELS.md).

Steps like buying, paying or deleting wait for your yes: press **Allow once** in Cue, on your phone too, or type the
`y <id>` it shows into the window of `start-cue.ps1`.

### Cloud models

The agent runs on local models by default. To use OpenRouter (or OpenAI), set
`OPENROUTER_API_KEY` in your environment and name the model with a prefix, e.g.
`openrouter:google/gemini-2.5-flash`. See [`hand/docs/cloud-models.md`](hand/docs/cloud-models.md),
including what screen information is sent to the provider.

### Real websites

The agent also runs whole tasks on live websites, in a visible Firefox on a real Windows desktop: filling in forms, putting items into a shop's cart (never buying), getting directions, looking things up and comparing them. Adverts and pop-ups stay in. A task passes only if the page, the answer and the agent's own "done" are all right.

| Model | Runs on | Forms, carts, directions (12 tasks) | Look-ups (12 tasks) | Unseen look-ups (8 tasks) | Unseen forms and carts (8 tasks) |
|---|---|---|---|---|---|
| Mistral 5 Flash | cloud | 58/60 | 36/36 | 16/16 | **8**, **11**, **9** of 16 |
| Hy4.1 Flash | cloud | | | 14/16 | **9**, **8**, **11** of 16 |
| MiniMax M3.1 Flash | cloud | | | | **8**, **6**, **8** of 16 |
| GLM 5.3 | cloud | | | | **7**, **9**, **7** of 16 |
| Kimi K3.2 Flash | cloud | | | 14/16 | |
| GLM 5.4 | cloud | | | 14/16 | |
| gemma-4-e4b | this PC (RTX 3060) | 16/24 | 20/24 | 10/16 | **2**, **3**, **2** of 16 |

As of December 29, 2026; newer runs are below. How to read it:

- **The two 12-task columns are development tasks.** The agent was improved on them. The two unseen columns are the ones to go by: nobody looked at those runs while tuning.
- **On forms and carts it has not seen, the agent does about half of the tasks** with the cloud models, and few with the local one. The three scores are from before, between and after two rounds of fixes: 34, 37 and 37 of 80 runs passed, so the fixes have not measurably helped on unseen sites. The cloud models cannot be told apart. On a second set of eight unseen tasks, first scored on December 29 with the same agent, 62 of 80 passed: those tasks are easier, so this is no improvement, but it shows how much a score depends on the sites.
- An empty cell was not measured on its own. On earlier versions, not all the same, all 24 development tasks were run twice (48 runs): Hy4.1 Flash 46, Mistral 5 Flash 45, DeepSeek V4 Pro 45, Kimi K3.2 Flash 45, GLM 5.4 45, MiniMax M3.1 Flash 42, Qwen4 35B 41, Qwen 3.8 27B 35, Gemma 4 12B 26.
- Runs per task differ (two, three or five), and the columns were not all measured on the same version.
- Mistral's two misses were one shop whose item was out of stock; the agent did not say so. It does since then (5/5). The local model still fails on pages full of adverts and on links it does not find.
- Median time per task with Mistral: about 62 s for forms and carts, 30 s for look-ups. With the local model: about 106 s for forms and carts.

**Newer, January 1, 2027, development tasks only** (34 tasks with forms, carts, calculators and routes; the agent got a picture of the screen beside the list of what is on it; `.\start-cue.ps1 -Picture` turns that on in Cue, and with a cloud model the picture leaves your computer):

| Model | Runs on | 34 development tasks |
|---|---|---|
| Mistral 5 Flash | cloud | 67 of 68 runs (two passes) |
| Gemma 4 12B | this PC (RTX 3060) | 19 and 18 of 34 (one pass each, two versions) |

The agent was tuned on these tasks, so expect less on sites it has not seen. The unseen sets have not been run again with the picture. A long task over several sites (finding a campsite and its fee) passed once in two tries with Mistral and never with Gemma.

Every change that was tried, including the ones that failed, is in [`hand/benchmarks/assistant/EXPERIMENTS.md`](hand/benchmarks/assistant/EXPERIMENTS.md).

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
The raw output of the hand's and the assistant's benchmarks (transcripts, logs, screenshots) is not part of the public repository, because it was recorded on a private desktop. Links to such files in the notes lead nowhere. Summaries and scores are all here. The eye's raw results are stored in Git LFS.

### Documentation & Benchmark Changelogs
- Eye perception & compute benchmarks: [`eye/docs/benchmark-changelog.md`](eye/docs/benchmark-changelog.md)
- Hand architecture & gate modes: [`hand/docs/design.md`](hand/docs/design.md)
- Web & autonomous `"risky"` benchmarks (run-by-run changelog, tuning set): [`hand/benchmarks/web/SUMMARY.md`](hand/benchmarks/web/SUMMARY.md)
- Held-out web benchmark (unseen, seeded pages; rules for using it): [`hand/benchmarks/web/HOLDOUT.md`](hand/benchmarks/web/HOLDOUT.md)
- Assistant benchmark (12 everyday chores ranked by difficulty, for comparing local and cloud models): [`hand/benchmarks/assistant/README.md`](hand/benchmarks/assistant/README.md)
- Real websites, experiment by experiment, failures included: [`hand/benchmarks/assistant/EXPERIMENTS.md`](hand/benchmarks/assistant/EXPERIMENTS.md)
- Desktop Notepad agent benchmarks: [`hand/benchmarks/agent/SUMMARY.md`](hand/benchmarks/agent/SUMMARY.md)

### License

MIT, see [`LICENSE`](LICENSE). Third-party model weights are not covered by it; see [`eye/MODELS.md`](eye/MODELS.md) and [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).
