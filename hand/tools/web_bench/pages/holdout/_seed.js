// Shared helpers for the held-out benchmark pages.
//
// Every held-out page reads `?seed=N` and uses it to vary what the eye sees
// (color theme, font size, spacing, card width, the order of rows / fields /
// options) without changing what the task asks for. Trial N of a run loads
// seed N, so repeated trials are genuinely different screens rather than
// replays of one deterministic frame.
(function () {
  const params = new URLSearchParams(location.search);
  const seed = (parseInt(params.get("seed") || "0", 10) || 0) >>> 0;

  // mulberry32
  let a = (Math.imul(seed ^ 0x9e3779b9, 2654435761) + 1) >>> 0;
  function rand() {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  }
  function int(lo, hi) { return lo + Math.floor(rand() * (hi - lo + 1)); }
  function pick(arr) { return arr[Math.floor(rand() * arr.length)]; }
  function shuffle(arr) {
    const b = arr.slice();
    for (let i = b.length - 1; i > 0; i--) {
      const j = Math.floor(rand() * (i + 1));
      [b[i], b[j]] = [b[j], b[i]];
    }
    return b;
  }

  const LIGHT = [
    { name: "slate",  bg: "#eef2f7", card: "#ffffff", fg: "#0f172a", muted: "#5b6475", border: "#cfd6e1", accent: "#2563eb", accentFg: "#ffffff", danger: "#c62828" },
    { name: "warm",   bg: "#f6f1ea", card: "#fffdf9", fg: "#2b2118", muted: "#6f6253", border: "#e0d4c3", accent: "#2f7d4f", accentFg: "#ffffff", danger: "#b3261e" },
    { name: "mint",   bg: "#edf7f4", card: "#ffffff", fg: "#10302a", muted: "#4d6b64", border: "#c4ded6", accent: "#0f766e", accentFg: "#ffffff", danger: "#be123c" },
  ];
  const DARK = [
    { name: "graphite", bg: "#16181d", card: "#22252d", fg: "#e8eaf0", muted: "#9aa1b2", border: "#3a3f4b", accent: "#8b5cf6", accentFg: "#ffffff", danger: "#f87171" },
    { name: "navy",     bg: "#0b1426", card: "#14213d", fg: "#e6edf7", muted: "#97a6c0", border: "#2a3a5c", accent: "#f59e0b", accentFg: "#111827", danger: "#fb7185" },
  ];

  function applyTheme(opts) {
    const pool = opts && opts.dark === true ? DARK : opts && opts.dark === false ? LIGHT : LIGHT.concat(DARK);
    const th = pick(pool);
    const s = document.documentElement.style;
    s.setProperty("--bg", th.bg);
    s.setProperty("--card", th.card);
    s.setProperty("--fg", th.fg);
    s.setProperty("--muted", th.muted);
    s.setProperty("--border", th.border);
    s.setProperty("--accent", th.accent);
    s.setProperty("--accent-fg", th.accentFg);
    s.setProperty("--danger", th.danger);
    s.setProperty("--fs", int(13, 16) + "px");
    s.setProperty("--gap", int(8, 16) + "px");
    s.setProperty("--radius", pick(["2px", "6px", "10px"]));
    s.setProperty("--width", int(520, 760) + "px");
    return th;
  }

  // Reorder the children of `container` that carry data-shuffle.
  function shuffleChildren(container) {
    if (!container) return;
    const kids = Array.from(container.children).filter((k) => k.hasAttribute("data-shuffle"));
    const order = shuffle(kids);
    const anchor = kids.length ? kids[kids.length - 1].nextSibling : null;
    order.forEach((k) => container.insertBefore(k, anchor));
  }

  function send(state) {
    state.seed = seed;
    fetch("/api/state", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(state),
    }).catch(() => {});
  }

  window.HO = { seed, rand, int, pick, shuffle, applyTheme, shuffleChildren, send };
})();
