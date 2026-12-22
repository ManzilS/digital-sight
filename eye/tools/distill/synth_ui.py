"""Generate random synthetic UI pages (forms, toolbars, dialogs, settings panes, mobile
app screens, desktop-app chrome) as standalone HTML for rendering by capture.py.

    python synth_ui.py --out ~/.cache/adsight-data/synth_html --n 600
"""

import argparse
import random
from pathlib import Path

WORDS = ("file edit view help save open close cancel apply ok search settings profile account "
         "home inbox sent drafts archive delete share export import print refresh sync upload "
         "download next back continue submit login sign register password email name address "
         "city country phone notes tasks calendar photos music video library store cart checkout "
         "filter sort more options advanced general privacy security display sound network "
         "bluetooth battery storage updates about language region keyboard mouse").split()
ICONS = list("☰⚙✎✓✕✖➜←→↑↓⟳⌂★☆♥♡✉☎⌕⏻⏵⏸⏹⏮⏭🔍🏠⚡📁📄📷🎵🔔🔒👤🗑📌🔗💬📊🛒")
FONTS = ["Segoe UI", "Arial", "Roboto", "Helvetica", "Verdana", "Tahoma", "Georgia", "Consolas",
         "system-ui", "Calibri", "Trebuchet MS", "Yu Gothic", "Microsoft YaHei"]


def w(r, n=None):
    n = n or r.randint(1, 3)
    s = " ".join(r.choice(WORDS) for _ in range(n))
    return s.capitalize() if r.random() < 0.7 else s.upper() if r.random() < 0.3 else s


def color(r, dark):
    if dark:
        return "#%02x%02x%02x" % tuple(r.randint(15, 70) for _ in range(3))
    return "#%02x%02x%02x" % tuple(r.randint(200, 255) for _ in range(3))


def accent(r):
    return "#%02x%02x%02x" % tuple(r.randint(0, 220) for _ in range(3))


def button(r):
    kind = r.random()
    if kind < 0.25:
        return f'<button class="ib" title="x">{r.choice(ICONS)}</button>'
    if kind < 0.4:
        return f'<button>{r.choice(ICONS)} {w(r)}</button>'
    if kind < 0.5:
        return f'<a href="#">{w(r)}</a>'
    return f'<button class="{r.choice(["pri", "", "ghost", "pill"])}">{w(r)}</button>'


def field(r):
    # Weighted so the rarer controls (switches, radios, checkboxes, sliders, dropdowns) are
    # common enough for typed_capture.py to teach a detector what they look like.
    k = r.random()
    lab = f"<label>{w(r)}</label>"
    if k < 0.32:
        return f'<div class="f">{lab}<input placeholder="{w(r)}"></div>'
    if k < 0.44:
        return f'<div class="f">{lab}<select><option>{w(r)}</option></select></div>'
    if k < 0.50:
        return (f'<div class="f">{lab}<button role="combobox" aria-haspopup="listbox" class="combo">'
                f'{w(r)} <span>&#9662;</span></button></div>')
    if k < 0.62:
        return f'<div class="f"><label><input type="checkbox" {"checked" if r.random()<.5 else ""}> {w(r,3)}</label></div>'
    if k < 0.72:
        return f'<div class="f"><label><input type="radio" name="r{r.randint(0,3)}"> {w(r,2)}</label></div>'
    if k < 0.79:
        return f'<div class="f">{lab}<input type="range"></div>'
    if k < 0.91:
        return f'<div class="f row"><span>{w(r,2)}</span><span role="switch" class="tog {"on" if r.random()<.5 else ""}"><i></i></span></div>'
    if k < 0.96:
        return (f'<div class="f">{lab}<span class="step"><button class="ib">&minus;</button>'
                f'<input type="number" value="{r.randint(1,9)}" style="min-width:0;width:3.5em"><button class="ib">+</button></span></div>')
    return f'<div class="f">{lab}<textarea rows="3">{w(r,6)}</textarea></div>'


def section(r, depth=0):
    k = r.random()
    if k < 0.15:
        items = "".join(button(r) for _ in range(r.randint(2, 9)))
        return f'<div class="toolbar">{items}</div>'
    if k < 0.50:
        return '<div class="card"><h3>%s</h3>%s<div class="acts">%s</div></div>' % (
            w(r, 2), "".join(field(r) for _ in range(r.randint(1, 6))), "".join(button(r) for _ in range(r.randint(1, 3))))
    if k < 0.60:
        rows = "".join("<tr>%s</tr>" % "".join(f"<td>{w(r)}</td>" for _ in range(4)) + "" for _ in range(r.randint(2, 7)))
        return f'<table><tr><th>{w(r)}</th><th>{w(r)}</th><th>{w(r)}</th><th>{w(r)}</th></tr>{rows}</table>'
    if k < 0.7:
        items = "".join(f'<li><span class="ic">{r.choice(ICONS)}</span>{w(r,2)}<small>{w(r,3)}</small></li>' for _ in range(r.randint(3, 8)))
        return f'<ul class="list">{items}</ul>'
    if k < 0.78:
        tabs = "".join(f'<span role="tab" class="tab {"act" if i==0 else ""}">{w(r)}</span>' for i in range(r.randint(2, 6)))
        return f'<div class="tabs">{tabs}</div>'
    if k < 0.86:
        return f'<p>{" ".join(w(r,1) for _ in range(r.randint(10,40)))} <a href="#">{w(r,2)}</a>.</p>'
    if k < 0.93:
        tiles = "".join(f'<div class="tile"><div class="thumb">{r.choice(ICONS)}</div>{w(r,2)}</div>' for _ in range(r.randint(3, 8)))
        return f'<div class="grid">{tiles}</div>'
    return f'<div class="search"><span>⌕</span><input placeholder="{w(r,2)}"><button class="ib">{r.choice(ICONS)}</button></div>'


def page(r):
    dark = r.random() < 0.35
    bg, fg = color(r, dark), ("#e8e8e8" if dark else "#202020")
    ac = accent(r)
    rad = r.choice([0, 2, 4, 6, 8, 12, 20])
    fs = r.choice([11, 12, 13, 14, 15, 16, 18])
    font = r.choice(FONTS)
    layout = r.choice(["sidebar", "top", "dialog", "mobile", "window"])
    css = f"""
*{{box-sizing:border-box}} body{{margin:0;background:{bg};color:{fg};font:{fs}px '{font}',sans-serif}}
button{{font:inherit;padding:{r.randint(3,10)}px {r.randint(8,18)}px;margin:3px;border-radius:{rad}px;
 border:1px solid {'#555' if dark else '#bbb'};background:{color(r,dark)};color:{fg}}}
button.pri{{background:{ac};color:#fff;border-color:{ac}}} button.ghost{{background:transparent;border-color:transparent;color:{ac}}}
button.pill{{border-radius:99px}} button.ib{{padding:4px 7px;min-width:28px}}
a{{color:{ac};margin:0 6px}} input,select,textarea{{font:inherit;padding:{r.randint(3,9)}px;border-radius:{rad}px;
 border:1px solid {'#666' if dark else '#aaa'};background:{'#1b1b1b' if dark else '#fff'};color:{fg};min-width:{r.randint(80,260)}px}}
.f{{margin:{r.randint(4,12)}px 0;display:flex;gap:8px;align-items:center;flex-wrap:wrap}} .f.row{{justify-content:space-between}}
.f label{{min-width:{r.randint(0,140)}px}} .tog{{width:40px;height:22px;border-radius:11px;background:#888;position:relative;display:inline-block}}
.tog.on{{background:{ac}}} .tog i{{position:absolute;top:3px;left:3px;width:16px;height:16px;border-radius:8px;background:#fff}} .tog.on i{{left:21px}}
.toolbar{{display:flex;flex-wrap:wrap;gap:{r.randint(0,8)}px;padding:6px;background:{color(r,dark)};border-bottom:1px solid #8884}}
.card{{background:{color(r,dark)};margin:{r.randint(6,20)}px;padding:{r.randint(8,24)}px;border-radius:{rad}px;box-shadow:0 1px 4px #0003}}
.acts{{display:flex;justify-content:flex-end}} .combo{{min-width:{r.randint(90,220)}px;text-align:left;display:flex;justify-content:space-between}} .step{{display:inline-flex;align-items:center}} table{{border-collapse:collapse;margin:10px}} td,th{{border-bottom:1px solid #8885;padding:6px 12px;text-align:left}}
.list{{list-style:none;padding:0;margin:0}} .list li{{padding:{r.randint(6,16)}px 12px;border-bottom:1px solid #8883;display:flex;gap:10px;align-items:center}}
.list small{{opacity:.6;margin-left:auto}} .ic{{font-size:1.3em}} .tabs{{display:flex;border-bottom:1px solid #8886}}
.tab{{padding:8px 16px}} .tab.act{{border-bottom:3px solid {ac};color:{ac}}} .grid{{display:grid;grid-template-columns:repeat(auto-fill,minmax({r.randint(80,200)}px,1fr));gap:10px;padding:10px}}
.tile{{text-align:center}} .thumb{{height:{r.randint(50,120)}px;background:{accent(r)}55;border-radius:{rad}px;display:flex;align-items:center;justify-content:center;font-size:28px}}
.search{{display:flex;align-items:center;gap:6px;margin:10px;padding:4px 10px;border:1px solid #8888;border-radius:{rad*2}px}} .search input{{border:0;flex:1}}
.side{{width:{r.randint(160,280)}px;background:{color(r,dark)};padding:8px}} .side div{{padding:8px 10px;border-radius:{rad}px}}
.titlebar{{display:flex;justify-content:space-between;align-items:center;height:32px;padding-left:10px;background:{color(r,dark)}}}
.titlebar span.c{{display:inline-block;width:46px;text-align:center}} .nav{{display:flex;justify-content:space-around;padding:8px;border-top:1px solid #8885;background:{color(r,dark)}}}
.modal{{position:fixed;inset:0;background:#0007;display:flex;align-items:center;justify-content:center}}
.modal .card{{width:{r.randint(320,560)}px}} h3{{margin:4px 0 10px}}
"""
    body_sections = "".join(section(r) for _ in range(r.randint(3, 9)))
    if layout == "sidebar":
        side = "".join(f'<div role="button">{r.choice(ICONS)} {w(r)}</div>' for _ in range(r.randint(4, 12)))
        body = f'<div class="toolbar">{"".join(button(r) for _ in range(r.randint(3,8)))}</div><div style="display:flex"><div class="side">{side}</div><div style="flex:1">{body_sections}</div></div>'
    elif layout == "window":
        body = (f'<div class="titlebar"><span>{r.choice(ICONS)} {w(r,2)}</span><span><span role="button" class="c">—</span><span role="button" class="c">☐</span><span role="button" class="c">✕</span></span></div>'
                f'<div class="toolbar">{"".join(f'<a href="#">{w(r,1)}</a>' for _ in range(r.randint(3,7)))}</div>{body_sections}')
    elif layout == "dialog":
        body = body_sections + f'<div class="modal"><div class="card"><h3>{w(r,3)}</h3>{"".join(field(r) for _ in range(r.randint(1,5)))}<div class="acts">{button(r)}<button class="pri">{w(r)}</button></div></div></div>'
    elif layout == "mobile":
        nav = "".join(f'<span role="button" style="text-align:center">{r.choice(ICONS)}<br><small>{w(r,1)}</small></span>' for _ in range(r.randint(3, 5)))
        body = f'<div class="toolbar"><button class="ib">☰</button><b style="flex:1;align-self:center">{w(r,2)}</b><button class="ib">{r.choice(ICONS)}</button></div>{body_sections}<div class="nav" style="position:fixed;bottom:0;left:0;right:0">{nav}</div>'
    else:
        body = f'<div class="toolbar"><b style="align-self:center;margin-right:20px">{w(r,1)}</b>{"".join(button(r) for _ in range(r.randint(3,8)))}</div>{body_sections}'
    return f"<!doctype html><html><head><meta charset='utf-8'><meta name='viewport' content='width=device-width'><style>{css}</style></head><body>{body}</body></html>"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True)
    ap.add_argument("--n", type=int, default=600)
    ap.add_argument("--seed", type=int, default=7)
    a = ap.parse_args()
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)
    r = random.Random(a.seed)
    for i in range(a.n):
        (out / f"s{i:04d}.html").write_text(page(r), encoding="utf-8")


if __name__ == "__main__":
    main()
