"""Runs on the main PC and gives a second PC in the same network what it needs for the desktop tests.

    python hand/tools/second_pc/serve.py --for 192.168.1.50 --own 192.168.1.20 --inbox <folder>

It answers one address only, under a secret path. It hands out the program (packed anew from this folder on
every request), takes logs and results back, and passes requests to the model on to NanoGPT with the key of
this PC, so the key is never on the second one.
"""
from __future__ import annotations

import argparse
import http.server
import io
import os
import pathlib
import secrets
import subprocess
import urllib.error
import urllib.request
import zipfile

REPO = pathlib.Path(__file__).resolve().parents[3]
UPSTREAM = "https://nano-gpt.com/api/subscription/v1"  # what the subscription covers, never the paid address
TOOLS = ("assistant_bench", "web_bench", "sight_agent", "agent_bench", "second_pc")
SKIP = ("__pycache__", ".original.onnx")


def packed() -> bytes:
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED, compresslevel=1) as z:
        for folder in [REPO / "hand" / "tools" / t for t in TOOLS] + [REPO / "eye" / "models"]:
            for f in sorted(folder.rglob("*")):
                if f.is_file() and not any(s in str(f) for s in SKIP):
                    z.write(f, f.relative_to(REPO).as_posix())
        for f in (REPO / "eye/target/release/sight-server.exe", REPO / "eye/target/release/DirectML.dll",
                  REPO / "hand/target/release/sight-hand.exe"):
            z.write(f.resolve(), f.relative_to(REPO).as_posix())
    return out.getvalue()


def user_key() -> str:
    """From the user's own Windows variable; it stays in this process."""
    return os.environ.get("NANOGPT_API_KEY") or subprocess.run(
        ["powershell", "-NoProfile", "-Command", "[Environment]::GetEnvironmentVariable('NANOGPT_API_KEY','User')"],
        capture_output=True, text=True, timeout=30).stdout.strip()


def handler(peer: str, own: str, seen_as: str, token: str, inbox: pathlib.Path, key: str) -> type:
    class Handler(http.server.BaseHTTPRequestHandler):
        def part(self) -> str | None:
            """What is asked for behind the secret path; None for anyone else."""
            path = self.path.split("?")[0]
            if self.client_address[0] not in (peer, own) or not path.startswith(f"/{token}/"):
                self.send_error(404)
                return None
            return path[len(token) + 2:]

        def answer(self, body: bytes, status: int = 200, kind: str = "application/octet-stream") -> None:
            self.send_response(status)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def forward(self, part: str, body: bytes | None) -> None:
            req = urllib.request.Request(f"{UPSTREAM}/{part[len('llm/'):]}", data=body)
            req.add_header("Authorization", f"Bearer {key}")
            req.add_header("Content-Type", "application/json")
            try:
                with urllib.request.urlopen(req, timeout=300) as r:
                    self.answer(r.read(), r.status, r.headers.get("Content-Type", "application/json"))
            except urllib.error.HTTPError as e:
                self.answer(e.read(), e.code, "application/json")
            except OSError as e:
                self.answer(str(e).encode(), 502, "text/plain")

        def do_GET(self) -> None:
            part = self.part()
            if part == "sight.zip":
                self.answer(packed())
            elif part == "setup.ps1":
                text = pathlib.Path(__file__).with_name("setup.ps1").read_text(encoding="utf-8")
                base = f"http://{seen_as}/{token}"
                self.answer(text.replace("@BASE@", base).encode(), kind="text/plain; charset=utf-8")
            elif part and part.startswith("llm/"):
                self.forward(part, None)
            elif part is not None:
                self.send_error(404)

        def do_POST(self) -> None:
            part = self.part()
            if part is None:
                return
            body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
            if part.startswith("llm/"):
                self.forward(part, body)
            elif part.startswith("in/"):
                name = "".join(c for c in part[3:] if c.isalnum() or c in "-_.").lstrip(".") or "unnamed"
                (inbox / name).write_bytes(body)
                self.answer(b"ok")
            else:
                self.send_error(404)

        def log_message(self, fmt: str, *args) -> None:
            print(self.client_address[0], (fmt % args).replace(token, "..."), flush=True)

    return Handler


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--for", dest="peer", required=True, help="address of the second PC")
    ap.add_argument("--own", required=True, help="address of this PC in the same network")
    ap.add_argument("--seen-as", help="host:port under which the second PC reaches this one, with relay.py 127.0.0.1:48760")
    ap.add_argument("--port", type=int, default=48760)
    ap.add_argument("--inbox", type=pathlib.Path, required=True, help="folder for what comes back")
    args = ap.parse_args()
    args.inbox.mkdir(parents=True, exist_ok=True)
    token = secrets.token_hex(6)
    seen_as = args.seen_as or f"{args.own}:{args.port}"
    (args.inbox / "address.txt").write_text(f"http://{seen_as}/{token}", encoding="utf-8")
    server = http.server.ThreadingHTTPServer((args.own, args.port),
                                             handler(args.peer, args.own, seen_as, token, args.inbox, user_key()))
    print("ready", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
