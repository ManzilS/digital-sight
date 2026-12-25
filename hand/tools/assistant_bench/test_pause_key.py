import pathlib
import sys
import threading
import time

sys.path.insert(0, str(pathlib.Path(__file__).parent))
import pause_key


def test_a_test_waits_until_the_pause_ends(tmp_path, monkeypatch):
    monkeypatch.setattr(pause_key, "FLAG", tmp_path / "flag")
    monkeypatch.setattr(pause_key, "WAITING", tmp_path / "waiting")
    assert pause_key.hold() == 0.0  # no mark yet
    (tmp_path / "flag").write_text("paused")
    seen = []

    def go_on():
        time.sleep(0.6)
        seen.append((tmp_path / "waiting").read_text())
        (tmp_path / "flag").write_text("running")

    threading.Thread(target=go_on).start()
    assert pause_key.hold(poll=0.05) >= 0.5
    assert seen == ["yes"] and (tmp_path / "waiting").read_text() == "no"
    assert pause_key.test_runs()
