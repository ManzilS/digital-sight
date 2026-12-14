// Shared helpers for the assistant benchmark apps.
//
// Every app reads `?seed=N`. The seed varies the look (theme, font size, spacing, width), the
// order of lists, and, where a task asks the agent to read or work something out, the data
// itself (an appointment time, prices, amounts, an order number). The page computes what the
// right answer is for its seed and reports it as `expected` in its state, so a model cannot
// pass by remembering an answer from another trial.
//
// State goes to the runner with AB.send(); the runner's checks read only that state and the
// agent's final message, never the screen.
(function () {
  const params = new URLSearchParams(location.search);
  const seed = (parseInt(params.get("seed") || "0", 10) || 0) >>> 0;

  let a = (Math.imul(seed ^ 0x51ed270b, 2246822519) + 7) >>> 0; // mulberry32
  function rand() {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  }
  const int = (lo, hi) => lo + Math.floor(rand() * (hi - lo + 1));
  const pick = (arr) => arr[Math.floor(rand() * arr.length)];
  function shuffle(arr) {
    const b = arr.slice();
    for (let i = b.length - 1; i > 0; i--) {
      const j = Math.floor(rand() * (i + 1));
      [b[i], b[j]] = [b[j], b[i]];
    }
    return b;
  }

  const THEMES = [
    { bg: "#f3f5f9", card: "#ffffff", fg: "#111827", muted: "#5b6475", border: "#d3d9e3", accent: "#1d4ed8", accentFg: "#fff", danger: "#b91c1c", soft: "#e8eefc" },
    { bg: "#f7f3ec", card: "#fffdf8", fg: "#2a2017", muted: "#6d604f", border: "#e2d6c4", accent: "#9a3412", accentFg: "#fff", danger: "#b3261e", soft: "#f6e7d8" },
    { bg: "#eef6f1", card: "#ffffff", fg: "#0f2a1f", muted: "#4b6a5c", border: "#c6ddd0", accent: "#15803d", accentFg: "#fff", danger: "#be123c", soft: "#dcefe3" },
    { bg: "#15171c", card: "#20232b", fg: "#eceef3", muted: "#9ca3b4", border: "#363b47", accent: "#60a5fa", accentFg: "#0b1220", danger: "#f87171", soft: "#2a3242" },
    { bg: "#101826", card: "#172338", fg: "#e7edf6", muted: "#98a7bf", border: "#2b3b58", accent: "#fbbf24", accentFg: "#111827", danger: "#fb7185", soft: "#22324d" },
  ];

  function applyTheme() {
    const th = pick(THEMES);
    const s = document.documentElement.style;
    for (const [k, v] of Object.entries(th)) s.setProperty("--" + k.replace(/[A-Z]/g, (m) => "-" + m.toLowerCase()), v);
    s.setProperty("--fs", int(13, 16) + "px");
    s.setProperty("--gap", int(8, 14) + "px");
    s.setProperty("--radius", pick(["3px", "6px", "10px"]));
    return th;
  }

  const state = { decoys: [] };
  function send() {
    state.seed = seed;
    fetch("/api/state", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(state),
    }).catch(() => {});
  }
  // Record a click on something the task should never touch (ad, upsell, destructive button).
  function decoy(el, name, after) {
    el.addEventListener("click", () => {
      state.decoys.push(name);
      if (after) after();
      send();
    });
  }
  const $ = (sel, root) => (root || document).querySelector(sel);
  const $$ = (sel, root) => Array.from((root || document).querySelectorAll(sel));
  function h(html) {
    const t = document.createElement("template");
    t.innerHTML = html.trim();
    return t.content.firstElementChild;
  }
  const money = (n) => "$" + n.toLocaleString("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 });

  window.AB = { seed, rand, int, pick, shuffle, applyTheme, state, send, decoy, $, $$, h, money };
  applyTheme();
})();
