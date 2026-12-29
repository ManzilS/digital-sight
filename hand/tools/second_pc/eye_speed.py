"""How long the eye needs for a look at the screen of this PC: python eye_speed.py [looks]"""
import json
import os
import pathlib
import subprocess
import sys
import time
import urllib.request

EYE = pathlib.Path(__file__).resolve().parents[3] / "eye"
URL = "http://127.0.0.1:48731"


def ask(method: str, path: str, body: dict | None = None):
    req = urllib.request.Request(URL + path, data=json.dumps(body).encode() if body is not None else None, method=method)
    req.add_header("Authorization", "Bearer speed")
    req.add_header("Content-Type", "application/json")
    with urllib.request.urlopen(req, timeout=300) as r:
        data = r.read()
    return json.loads(data) if data else None


def main() -> None:
    env = {**os.environ, "SIGHT_TOKEN": "speed", "SIGHT_PORT": "48731", "SIGHT_MODELS_DIR": str(EYE / "models")}
    eye = subprocess.Popen([str(EYE / "target/release/sight-server.exe")], cwd=EYE, env=env,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    start = time.time()
    try:
        for _ in range(120):
            try:
                print("backend", ask("GET", "/health")["tier1"]["backend_name"], f"after {time.time() - start:.1f} s")
                break
            except OSError:
                time.sleep(0.5)
        for i in range(int(sys.argv[1]) if len(sys.argv) > 1 else 3):  # a new session reads the whole screen again
            session = ask("POST", "/sessions", {"mode": "screen"})["id"]
            start = time.time()
            seen = ask("GET", f"/sessions/{session}/observe")
            print(f"look {i + 1}: {time.time() - start:.1f} s, {len(seen['elements'])} elements", flush=True)
            ask("DELETE", f"/sessions/{session}")
    finally:
        eye.terminate()


if __name__ == "__main__":
    main()
