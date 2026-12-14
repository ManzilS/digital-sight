"""Access-control tests for Cue: bind rules, PIN, sessions, throttling, Host and Origin checks."""

from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
if str(REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(REPO_ROOT))

from fastapi.testclient import TestClient

from cue.server.app import create_app
from cue.server.security import (
    FREE_ATTEMPTS,
    ConfigError,
    SessionStore,
    UnlockThrottle,
    host_allowed,
    origin_allowed,
    validate_bind,
)

PIN = "73915264"


class FakeClock:
    def __init__(self) -> None:
        self.t = 1000.0

    def __call__(self) -> float:
        return self.t


class TestBindRules(unittest.TestCase):
    def test_loopback_needs_no_pin(self) -> None:
        validate_bind("127.0.0.1", None, False)
        validate_bind("localhost", None, False)
        validate_bind("::1", None, False)

    def test_network_bind_without_pin_is_refused(self) -> None:
        for host in ("0.0.0.0", "::", "100.101.102.103", "192.168.1.20"):
            with self.assertRaises(ConfigError, msg=host):
                validate_bind(host, None, True)

    def test_short_pin_is_refused(self) -> None:
        with self.assertRaises(ConfigError):
            validate_bind("100.101.102.103", "1234", False)
        with self.assertRaises(ConfigError):
            validate_bind("127.0.0.1", "1234", False)

    def test_all_interfaces_needs_explicit_opt_in(self) -> None:
        with self.assertRaises(ConfigError):
            validate_bind("0.0.0.0", PIN, False)
        validate_bind("0.0.0.0", PIN, True)
        validate_bind("100.101.102.103", PIN, False)

    def test_app_refuses_short_pin(self) -> None:
        with self.assertRaises(ConfigError):
            create_app(mock_mode=True, pin="1234")


class TestHostAndOrigin(unittest.TestCase):
    def test_host_header(self) -> None:
        none: frozenset[str] = frozenset()
        self.assertTrue(host_allowed("127.0.0.1:48720", none))
        self.assertTrue(host_allowed("localhost:48720", none))
        self.assertTrue(host_allowed("[::1]:48720", none))
        self.assertTrue(host_allowed("100.101.102.103:48720", none))
        self.assertFalse(host_allowed("attacker.example:48720", none))
        self.assertFalse(host_allowed("", none))
        self.assertTrue(host_allowed("pc.tail1234.ts.net:48720", frozenset({"pc.tail1234.ts.net"})))

    def test_origin(self) -> None:
        self.assertTrue(origin_allowed(None, "127.0.0.1:48720"))
        self.assertTrue(origin_allowed("http://100.1.2.3:48720", "100.1.2.3:48720"))
        self.assertTrue(origin_allowed("http://localhost:5173", "127.0.0.1:48720"))  # vite dev proxy
        self.assertFalse(origin_allowed("https://evil.example", "100.1.2.3:48720"))
        self.assertFalse(origin_allowed("http://evil.example", "127.0.0.1:48720"))
        self.assertFalse(origin_allowed("null", "127.0.0.1:48720"))


class TestThrottleAndSessions(unittest.TestCase):
    def test_lockout_grows_and_resets(self) -> None:
        clock = FakeClock()
        th = UnlockThrottle(clock=clock)
        for _ in range(FREE_ATTEMPTS - 1):
            th.record_failure("a")
            self.assertEqual(th.retry_after("a"), 0)
        th.record_failure("a")
        first = th.retry_after("a")
        self.assertGreater(first, 0)
        self.assertEqual(th.retry_after("b"), 0)  # other clients unaffected
        clock.t += first + 1
        th.record_failure("a")
        self.assertGreater(th.retry_after("a"), first)  # doubles
        th.record_success("a")
        self.assertEqual(th.retry_after("a"), 0)

    def test_global_cap(self) -> None:
        th = UnlockThrottle(clock=FakeClock())
        for i in range(30):
            th.record_failure(f"10.0.0.{i}")
        self.assertGreater(th.retry_after("10.0.1.1"), 0)

    def test_sessions_expire_and_revoke(self) -> None:
        clock = FakeClock()
        st = SessionStore(ttl_s=10, clock=clock)
        tok = st.issue()
        self.assertTrue(st.valid(tok))
        self.assertFalse(st.valid("forged"))
        clock.t += 11
        self.assertFalse(st.valid(tok))
        tok2 = st.issue()
        st.revoke(tok2)
        self.assertFalse(st.valid(tok2))


class TestAppAccess(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        d = Path(self._tmp.name)
        self.kw = {"mock_mode": True, "runs_path": d / "runs.jsonl", "audit_path": d / "audit.jsonl"}

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def test_no_pin_serves_loopback_only(self) -> None:
        app = create_app(pin="", **self.kw)
        local = TestClient(app, client=("127.0.0.1", 50000), base_url="http://127.0.0.1:48720")
        self.assertEqual(local.get("/api/eye/observe").status_code, 200)
        remote = TestClient(app, client=("192.168.1.50", 50000), base_url="http://192.168.1.20:48720")
        self.assertEqual(remote.get("/api/status").status_code, 403)
        self.assertEqual(remote.post("/api/hand/act", json={"do": "click"}).status_code, 403)
        self.assertEqual(remote.get("/").status_code, 403)

    def test_remote_with_pin(self) -> None:
        app = create_app(pin=PIN, **self.kw)
        c = TestClient(app, client=("100.64.0.9", 50000), base_url="http://100.101.102.103:48720")
        self.assertEqual(c.get("/api/eye/observe").status_code, 401)
        self.assertEqual(c.post("/api/auth/unlock", json={"pin": PIN}).status_code, 200)
        self.assertEqual(c.get("/api/eye/observe").status_code, 200)

    def test_rebinding_host_rejected(self) -> None:
        app = create_app(pin="", **self.kw)
        c = TestClient(app, client=("127.0.0.1", 50000), base_url="http://attacker.example:48720")
        self.assertEqual(c.get("/api/status").status_code, 403)
        self.assertEqual(c.get("/").status_code, 403)

    def test_cross_site_post_rejected(self) -> None:
        app = create_app(pin="", **self.kw)
        c = TestClient(app, client=("127.0.0.1", 50000), base_url="http://127.0.0.1:48720")
        r = c.post("/api/hand/act", json={"do": "click"}, headers={"Origin": "https://evil.example"})
        self.assertEqual(r.status_code, 403)
        r = c.post("/api/runs/stop", headers={"Sec-Fetch-Site": "cross-site"})
        self.assertEqual(r.status_code, 403)
        same = c.post("/api/runs/stop", headers={"Origin": "http://127.0.0.1:48720"})
        self.assertEqual(same.status_code, 200)

    def test_unlock_brute_force_is_throttled(self) -> None:
        app = create_app(pin=PIN, **self.kw)
        c = TestClient(app, client=("100.64.0.9", 50000), base_url="http://100.101.102.103:48720")
        codes = [c.post("/api/auth/unlock", json={"pin": f"{i:08d}"}).status_code for i in range(FREE_ATTEMPTS + 2)]
        self.assertEqual(codes[:FREE_ATTEMPTS], [401] * FREE_ATTEMPTS)
        self.assertEqual(codes[-1], 429)
        # Even the right PIN waits out the lockout, and header guessing shares the counter.
        locked = c.post("/api/auth/unlock", json={"pin": PIN})
        self.assertEqual(locked.status_code, 429)
        self.assertIn("retry-after", locked.headers)
        self.assertEqual(c.get("/api/eye/observe", headers={"X-Cue-Pin": PIN}).status_code, 429)

    def test_header_pin_guessing_is_throttled(self) -> None:
        app = create_app(pin=PIN, **self.kw)
        c = TestClient(app, client=("100.64.0.10", 50000), base_url="http://100.101.102.103:48720")
        for i in range(FREE_ATTEMPTS):
            self.assertEqual(c.get("/api/eye/observe", headers={"X-Cue-Pin": f"{i:08d}"}).status_code, 401)
        self.assertEqual(c.get("/api/eye/observe", headers={"X-Cue-Pin": PIN}).status_code, 429)

    def test_security_headers(self) -> None:
        app = create_app(pin="", **self.kw)
        r = TestClient(app, base_url="http://127.0.0.1:48720").get("/api/status")
        self.assertEqual(r.headers["x-frame-options"], "DENY")
        self.assertEqual(r.headers["x-content-type-options"], "nosniff")


if __name__ == "__main__":
    unittest.main()
