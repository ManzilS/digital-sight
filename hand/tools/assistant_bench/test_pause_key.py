import pathlib
import sys
import threading
import time

sys.path.insert(0, str(pathlib.Path(__file__).parent))
import pause_key
import pytest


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


def marks(tmp_path, monkeypatch):
    monkeypatch.setattr(pause_key, "FLAG", tmp_path / "flag")
    monkeypatch.setattr(pause_key, "WAITING", tmp_path / "waiting")
    return tmp_path / "flag"


def test_the_end_ends_a_run_also_out_of_a_pause(tmp_path, monkeypatch):
    flag = marks(tmp_path, monkeypatch)
    flag.write_text("paused")
    threading.Timer(0.3, lambda: flag.write_text(f"end {time.time()}")).start()
    with pytest.raises(pause_key.Ended):
        pause_key.hold(poll=0.05)
    assert not issubclass(pause_key.Ended, Exception)  # `except Exception` around one task must not go on with the next


def test_the_end_of_one_run_ends_its_script_but_not_the_run_after(tmp_path, monkeypatch):
    flag = marks(tmp_path, monkeypatch)
    flag.write_text(f"end {time.time() - 30}")
    for _ in range(2):  # every further run of the script
        with pytest.raises(pause_key.Ended):
            pause_key.refuse_after_end()
    flag.write_text(f"end {time.time() - 500}")
    pause_key.refuse_after_end()
    assert flag.read_text() == "running"
