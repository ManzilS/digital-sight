# AgentDigitalSight

Lets AI agents see and use a computer from pixels alone. Two parts, each in its own folder and
meant to run on its own machine:

| Folder | Part | What it does |
|---|---|---|
| [`eye/`](eye/) | The eye (`sight-server`) | Watches a screen (a capture or a camera) and reports what's on it: elements, labels, windows, changes. Observation only. |
| [`hand/`](hand/) | The hand (`sight-hand`) | Takes one step from an agent ("click this", "type that") and turns it into mouse and keyboard input, checking with the eye before and after. Safety gates hold anything irreversible for a person. |

The agent decides, the eye perceives, the hand acts. The hand only talks to the eye over HTTP,
and uses the eye's message types from `eye/crates/sight-core`, so keep both folders side by side.

```sh
cd eye  && cargo run --release -p sight-server   # :48721
cd hand && cargo run --release                   # :48722, dry run until HAND_BACKEND=win32
```
