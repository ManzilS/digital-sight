"""Ctrl+Alt+P pauses the desktop tests and gives the PC back; Ctrl+Alt+P again continues them. Ctrl+Alt+E ends them.

    pythonw hand/tools/assistant_bench/pause_key.py

The key only leaves a mark in a file. The tests read it before every click or word and while the model thinks
(`hold`), minimise their own Firefox and wait, so no click or word is cut off halfway. Tests that start during a pause
wait too. If this program is closed during a pause, the tests stay paused: start it again.
"""
from __future__ import annotations

import ctypes
import pathlib
import queue
import tempfile
import threading
import time
from ctypes import wintypes

FLAG = pathlib.Path(tempfile.gettempdir()) / "sight_tests_pause.txt"  # "paused", "running" or "end <time>"; debug_screen.py writes it too
WAITING = pathlib.Path(tempfile.gettempdir()) / "sight_tests_waiting.txt"  # "yes" while a test waits
TEST_RUNS = "sight_desktop_test"  # a mutex every desktop test holds while its process lives
_mutex = None
END_COUNTS = 120.0  # a script with several runs in a row starts the next one well within this time


class Ended(BaseException):
    """The person ended the tests. Not an Exception, so that nothing on the way takes it for a fault of one task and goes on with the next."""

    status = "ended by you"


def _read(path: pathlib.Path) -> str:
    try:
        return path.read_text(encoding="utf-8").strip()
    except OSError:
        return ""


def paused() -> bool:
    return _read(FLAG) == "paused"


def ended() -> bool:
    return _read(FLAG).startswith("end")


def refuse_after_end() -> None:
    """At the start of a run: the end of one run of a script is the end of the script. Later runs start as usual."""
    if not ended():
        return
    try:
        fresh = time.time() - float(_read(FLAG).split()[1]) < END_COUNTS
    except (IndexError, ValueError):
        fresh = False
    FLAG.write_text(f"end {time.time()}" if fresh else "running", encoding="utf-8")
    if fresh:
        raise Ended("ended with Ctrl+Alt+E")


def hold(hwnd: int = 0, poll: float = 0.3) -> float:
    """Called by a test between steps: wait while the tests are paused; returns the seconds waited."""
    global _mutex
    if _mutex is None:
        _mutex = ctypes.windll.kernel32.CreateMutexW(None, False, TEST_RUNS)
    if ended():
        raise Ended("ended with Ctrl+Alt+E")
    if not paused():
        return 0.0
    start = time.time()
    if hwnd:
        ctypes.windll.user32.ShowWindow(wintypes.HWND(hwnd), 6)  # minimise
    WAITING.write_text("yes", encoding="utf-8")
    try:
        while paused():
            time.sleep(poll)
    finally:
        WAITING.write_text("no", encoding="utf-8")
    if ended():
        raise Ended("ended with Ctrl+Alt+E")
    time.sleep(1.0)  # Ctrl and Alt are let go
    user32, pt = ctypes.windll.user32, wintypes.POINT()
    user32.GetCursorPos(ctypes.byref(pt))
    if hwnd and pt.x <= user32.GetSystemMetrics(76) and pt.y <= user32.GetSystemMetrics(77):
        user32.SetCursorPos(400, 400)  # a mouse left in the top left corner is the hand's emergency stop
    return time.time() - start


def test_runs() -> bool:
    k = ctypes.WinDLL("kernel32")
    k.OpenMutexW.restype = wintypes.HANDLE
    h = k.OpenMutexW(0x00100000, False, TEST_RUNS)
    if h:
        k.CloseHandle(wintypes.HANDLE(h))
    return bool(h)


def _listen(presses: queue.Queue) -> None:
    user32 = ctypes.WinDLL("user32")
    if not user32.RegisterHotKey(None, 1, 0x4000 | 0x0002 | 0x0001, 0x50):  # no repeat, Ctrl, Alt, P
        presses.put("taken")
        return
    user32.RegisterHotKey(None, 2, 0x4000 | 0x0002 | 0x0001, 0x45)  # Ctrl, Alt, E
    msg = wintypes.MSG()
    while user32.GetMessageW(ctypes.byref(msg), None, 0, 0) > 0:
        if msg.message == 0x0312:
            presses.put("end" if msg.wParam == 2 else "toggle")


def main() -> None:
    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel32.CreateMutexW(None, False, "sight_pause_key")
    if ctypes.get_last_error() == 183:
        return  # already running
    import tkinter as tk

    root = tk.Tk()
    root.withdraw()
    root.overrideredirect(True)
    root.attributes("-topmost", True)
    label = tk.Label(root, fg="white", font=("Segoe UI", 12), padx=18, pady=10, justify="left")
    label.pack(fill="both")
    presses: queue.Queue = queue.Queue()
    button = tk.Button(root, text="Continue the tests", font=("Segoe UI", 11),
                       command=lambda: presses.put("toggle"))
    root.update_idletasks()
    user32 = ctypes.WinDLL("user32")
    hwnd = wintypes.HWND(user32.GetParent(root.winfo_id()) or root.winfo_id())
    # never takes the focus: the test's last step may still be typing
    user32.SetWindowLongW(hwnd, -20, user32.GetWindowLongW(hwnd, -20) | 0x08000000 | 0x80)
    shown = [""]

    def show(colour: str, words: str, with_button: bool) -> None:
        if shown[0] == words:
            return
        shown[0] = words
        if not words:
            root.withdraw()
            return
        root.configure(bg=colour)
        label.configure(bg=colour, text=words)
        button.pack_forget()
        if with_button:
            button.pack(pady=(0, 12))
        root.update_idletasks()
        w, h = root.winfo_reqwidth(), root.winfo_reqheight()
        root.geometry(f"{w}x{h}+{root.winfo_screenwidth() - w - 24}+{root.winfo_screenheight() - h - 70}")
        root.deiconify()

    def tick() -> None:
        while not presses.empty():
            press = presses.get()
            if press == "end":
                FLAG.write_text(f"end {time.time()}", encoding="utf-8")
                continue
            if press == "taken":
                show("#9b2c2c", "Ctrl+Alt+P is used by another program,\nso the pause key does not work.", False)
                return
            FLAG.write_text("running" if paused() else "paused", encoding="utf-8")
        if ended() and test_runs():
            show("#9b2c2c", "Ending the tests.", False)
        elif not paused():
            show("", "", False)
        elif _read(WAITING) == "yes" or not test_runs():
            show("#276749", "Tests paused. The PC is yours.\nCtrl+Alt+P or this button continues, Ctrl+Alt+E ends them.", True)
        else:
            show("#b7791f", "Pausing: the test finishes its step first.\nPlease wait for the green message.", False)
        root.after(150, tick)

    threading.Thread(target=_listen, args=(presses,), daemon=True).start()
    tick()
    root.mainloop()


if __name__ == "__main__":
    main()
