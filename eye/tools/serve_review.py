"""Serve the bench review page to other computers on the network.

Only bench/ (review.html, the label files, results) and test-set/ (the images) are
served, read-only, so the rest of the repo isn't exposed.

Usage (from the repo root):
    python tools/serve_review.py [--host 127.0.0.1] [--port 8000]
(Loopback by default; pass --host 0.0.0.0 to share it with other computers.)
Then open http://<this-pc-ip>:8000/bench/review.html?labels=labels_auto.json
"""
import argparse
import functools
import http.server
import os

ALLOWED = ("/bench/", "/test-set/")


class Handler(http.server.SimpleHTTPRequestHandler):
    def _allowed(self):
        path = self.path.split("?", 1)[0].split("#", 1)[0]
        return path.startswith(ALLOWED) and ".." not in path

    def do_GET(self):
        if self.path in ("/", ""):
            self.send_response(302)
            self.send_header("Location", "/bench/review.html?labels=labels_auto.json")
            self.end_headers()
            return
        if not self._allowed():
            self.send_error(404)
            return
        super().do_GET()

    def do_HEAD(self):
        if not self._allowed():
            self.send_error(404)
            return
        super().do_HEAD()

    def list_directory(self, path):
        self.send_error(404)  # no folder listings

    def end_headers(self):
        self.send_header("Cache-Control", "no-store")
        super().end_headers()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--host", default="127.0.0.1")
    ap.add_argument("--port", type=int, default=8000)
    args = ap.parse_args()
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    handler = functools.partial(Handler, directory=root)
    with http.server.ThreadingHTTPServer((args.host, args.port), handler) as srv:
        print(f"Serving bench/ and test-set/ from {root} on http://{args.host}:{args.port}/")
        srv.serve_forever()


if __name__ == "__main__":
    main()
