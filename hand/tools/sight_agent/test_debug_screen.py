import json
import sys
import threading
import urllib.error
import urllib.request
from http.server import ThreadingHTTPServer
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import debug_screen as ds  # noqa: E402

ELS = [{"label": "Add to cart", "role": "Button", "bounds": {"x": 10.4, "y": 20, "width": 80, "height": 24}}, {"label": None, "role": "TextBox", "bounds": None}]


def one_run(home):
    d = ds.Debug("Buy a chair", "m", 40, lambda: b"JPG", home=home)
    d.looked(1, ELS, 0.4)
    d.asked("Goal: Buy a chair")
    d.answered("{}", "Add it", [{"action": "click", "element": 1, "text": None}, {"action": "key", "keys": "esc"}], 2.0)
    d.doing(0)
    d.did(0, "TargetLost", "gone", 0.5)
    d.finished("stuck")
    return d


def test_every_step_is_kept_with_what_each_part_did(tmp_path):
    d = one_run(tmp_path)
    run = json.loads((d.dir / "run.json").read_text(encoding="utf-8"))
    step = json.loads((d.dir / "step_001.json").read_text(encoding="utf-8"))
    assert run["status"] == "stuck" and run["steps"][0]["statuses"] == ["TargetLost", "waiting"]
    assert step["els"][0] == {"n": 1, "label": "Add to cart", "role": "Button", "made_up": False, "x": 10, "y": 20, "width": 80, "height": 24}
    assert step["thought"] == "Add it" and step["told"].startswith("Goal") and step["actions"][0]["detail"] == "gone"
    assert (d.dir / "step_001.jpg").read_bytes() == b"JPG"


def test_nothing_that_goes_wrong_here_reaches_the_run(tmp_path, monkeypatch):
    def no_picture():
        raise OSError("eye gone")
    d = ds.Safe(ds.Debug("g", "m", 5, no_picture, home=tmp_path))
    d.looked(1, [{"bounds": 3}], 0.1)
    d.no_such_call()
    d.finished("done")
    monkeypatch.delenv("SIGHT_DEBUG", raising=False)
    off = ds.start("g", "m", 5, no_picture)
    assert isinstance(off, ds.Off) and off.looked(1, [], 0) is None


def test_the_page_gives_out_runs_and_nothing_else(tmp_path, monkeypatch):
    d = one_run(tmp_path / "runs")
    (tmp_path / "secret.json").write_text("no")
    monkeypatch.setattr(ds.Page, "home", tmp_path / "runs")
    srv = ThreadingHTTPServer(("127.0.0.1", 0), ds.Page)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{srv.server_port}"

    def get(path, **headers):
        return urllib.request.urlopen(urllib.request.Request(base + path, headers=headers), timeout=5).read()
    try:
        assert b"Debug screen" in get("/") and json.loads(get("/runs")) == [d.dir.name]
        assert json.loads(get(f"/run/{d.dir.name}/run.json"))["goal"] == "Buy a chair"
        for path, headers in (("/run/../secret.json", {}), ("/run/x/../../secret.json", {}), ("/runs", {"Host": "evil.example"})):
            with pytest.raises(urllib.error.HTTPError):
                get(path, **headers)
    finally:
        srv.shutdown()
