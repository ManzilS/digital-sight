"""Records the main screen while something works on it, so that two runs can be shown side by side.

The start of the video is known to the clock of the PC (ffmpeg names it), so a moment noted by a program can be found in it.
"""
from __future__ import annotations

import ctypes
import pathlib
import re
import subprocess
import time


def screen_size() -> tuple[int, int]:
    user32 = ctypes.windll.user32
    return user32.GetSystemMetrics(0) // 2 * 2, user32.GetSystemMetrics(1) // 2 * 2


def command(path: pathlib.Path, size: tuple[int, int], fps: int = 30) -> list[str]:
    # The main screen alone: the other screens are not part of any task. Matroska stays readable if the recording breaks off.
    return ["ffmpeg", "-hide_banner", "-y", "-f", "gdigrab", "-framerate", str(fps), "-offset_x", "0", "-offset_y", "0",
            "-video_size", f"{size[0]}x{size[1]}", "-i", "desktop", "-c:v", "h264_nvenc", "-cq", "24", "-pix_fmt", "yuv420p", str(path)]


def began_at(log: str) -> float | None:
    """The clock time of the first picture, from ffmpeg's own words."""
    m = re.search(r"start: (\d{10}\.\d+)", log)
    return float(m[1]) if m else None


class Recorder:
    def __init__(self, path: pathlib.Path):
        self.path, self.log = path, path.with_suffix(".log")
        path.parent.mkdir(parents=True, exist_ok=True)
        self._out = open(self.log, "wb")
        self._p = subprocess.Popen(command(path, screen_size()), stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=self._out)
        until = time.time() + 5
        while time.time() < until and self._p.poll() is None and self.started() is None:
            time.sleep(0.1)
        if self._p.poll() is not None or self.started() is None:
            self.stop()
            raise RuntimeError(f"the screen is not being recorded, see {self.log}")

    def started(self) -> float | None:
        return began_at(self.log.read_text(encoding="utf-8", errors="replace"))

    def stop(self) -> None:
        if self._p.poll() is None:
            try:
                self._p.communicate(b"q", timeout=15)
            except (subprocess.TimeoutExpired, OSError):
                self._p.terminate()  # only the ffmpeg started here
        self._out.close()
