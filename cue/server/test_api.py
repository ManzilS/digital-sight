"""Automated unittest suite for the Cue FastAPI backend (`cue/server/`)."""

from __future__ import annotations

import json
import sys
import tempfile
import time
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
if str(REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(REPO_ROOT))

from fastapi.testclient import TestClient

from cue.server.app import create_app
from cue.server.clients import EyeClient, HandClient, LlmClient

LOCAL = "http://127.0.0.1:48720"


class TestLoopbackGuards(unittest.TestCase):
    def test_rejects_non_loopback_urls(self) -> None:
        with self.assertRaises(ValueError):
            EyeClient(base_url="http://192.168.1.50:48721")
        with self.assertRaises(ValueError):
            HandClient(base_url="http://100.64.0.10:48722")
        with self.assertRaises(ValueError):
            LlmClient(base_url="http://example.com:1234/v1")

    def test_accepts_loopback_urls(self) -> None:
        eye = EyeClient(base_url="http://127.0.0.1:48721")
        hand = HandClient(base_url="http://localhost:48722")
        llm = LlmClient(base_url="http://127.0.0.1:1234/v1")
        self.assertEqual(eye.base_url, "http://127.0.0.1:48721")
        self.assertEqual(hand.base_url, "http://localhost:48722")
        self.assertEqual(llm.base_url, "http://127.0.0.1:1234/v1")


class TestCueApiMock(unittest.TestCase):
    def setUp(self) -> None:
        self._tmpdir = tempfile.TemporaryDirectory()
        self.runs_path = Path(self._tmpdir.name) / "runs.jsonl"
        self.audit_path = Path(self._tmpdir.name) / "hand_audit.jsonl"
        self.app = create_app(
            mock_mode=True,
            pin="",
            port=48720,
            runs_path=self.runs_path,
            audit_path=self.audit_path,
        )
        self.client = TestClient(self.app, base_url=LOCAL)

    def tearDown(self) -> None:
        self.client.post("/api/runs/stop")
        self._tmpdir.cleanup()

    def test_status_endpoint(self) -> None:
        r = self.client.get("/api/status")
        self.assertEqual(r.status_code, 200)
        data = r.json()
        self.assertTrue(data["ok"])
        self.assertTrue(data["mock_mode"])
        self.assertFalse(data["pin_required"])
        self.assertIsInstance(data["tailscale_urls"], list)
        self.assertGreaterEqual(len(data["tailscale_urls"]), 1)
        self.assertTrue(data["eye"]["ok"])
        self.assertTrue(data["hand"]["ok"])
        self.assertTrue(data["llm"]["ok"])
        self.assertGreaterEqual(len(data["llm"]["models"]), 1)
        self.assertEqual(data["runner"]["state"], "idle")

    def test_pin_auth_cookie_and_header(self) -> None:
        pin_app = create_app(
            mock_mode=True,
            pin="246813",
            runs_path=self.runs_path,
            audit_path=self.audit_path,
        )
        c = TestClient(pin_app, base_url=LOCAL)

        # /api/status is reachable without the PIN so the UI can show the unlock screen,
        # but says nothing about the machine.
        st = c.get("/api/status")
        self.assertEqual(st.status_code, 200)
        self.assertTrue(st.json()["pin_required"])
        self.assertFalse(st.json()["authenticated"])
        self.assertNotIn("tailscale_urls", st.json())
        self.assertNotIn("eye", st.json())

        # Protected endpoints reject without PIN
        self.assertEqual(c.get("/api/eye/observe").status_code, 401)
        self.assertEqual(c.get("/api/events").status_code, 401)
        self.assertEqual(c.post("/api/hand/act", json={"do": "click"}).status_code, 401)

        # Wrong PIN fails
        bad = c.post("/api/auth/unlock", json={"pin": "000000"})
        self.assertEqual(bad.status_code, 401)

        # Header PIN works
        hdr_ok = c.get("/api/eye/observe", headers={"X-Cue-Pin": "246813"})
        self.assertEqual(hdr_ok.status_code, 200)

        # Cookie unlock works, and the cookie is a session token, not the PIN
        ok = c.post("/api/auth/unlock", json={"pin": "246813"})
        self.assertEqual(ok.status_code, 200)
        self.assertTrue(ok.json()["ok"])
        cookie = c.cookies.get("cue_session")
        self.assertTrue(cookie)
        self.assertNotIn("246813", cookie)
        self.assertNotIn("cue_pin", c.cookies)
        self.assertIn("samesite=strict", ok.headers["set-cookie"].lower())
        self.assertIn("httponly", ok.headers["set-cookie"].lower())
        self.assertEqual(c.get("/api/eye/observe").status_code, 200)
        self.assertTrue(c.get("/api/status").json()["authenticated"])

        # Logout revokes the session server-side
        self.assertEqual(c.post("/api/auth/logout").status_code, 200)
        c.cookies.set("cue_session", cookie)
        self.assertEqual(c.get("/api/eye/observe").status_code, 401)

    def test_eye_observe_frame_query_and_memory(self) -> None:
        # Sources & test-set
        self.assertEqual(self.client.get("/api/eye/sources").status_code, 200)
        ts = self.client.get("/api/eye/test-set")
        self.assertEqual(ts.status_code, 200)
        self.assertGreaterEqual(len(ts.json()["images"]), 1)

        # Sessions create / select / list / delete
        created = self.client.post("/api/eye/sessions", json={"mode": "screen"})
        self.assertEqual(created.status_code, 200)
        sid = created.json()["id"]
        sel = self.client.post("/api/eye/session/select", json={"session_id": sid})
        self.assertEqual(sel.status_code, 200)
        self.assertEqual(sel.json()["active_session"], sid)

        # Observe
        obs1 = self.client.get("/api/eye/observe?include_coords=1")
        self.assertEqual(obs1.status_code, 200)
        body1 = obs1.json()
        self.assertEqual(body1["observation"]["frame_width"], 1180)
        self.assertEqual(body1["observation"]["frame_height"], 860)
        self.assertGreater(len(body1["elements"]), 0)
        self.assertGreater(body1["token_estimate"], 0)
        self.assertIn("Dismiss Notice", body1["scene_text"])

        # Second observe includes diff header
        obs2 = self.client.get("/api/eye/observe")
        self.assertEqual(obs2.status_code, 200)
        self.assertIn("Changes since previous step:", obs2.json()["scene_text"])

        # Frame JPEG
        fr = self.client.get("/api/eye/frame.jpg")
        self.assertEqual(fr.status_code, 200)
        self.assertEqual(fr.headers["content-type"], "image/jpeg")
        self.assertTrue(fr.content.startswith(b"\xff\xd8\xff"))

        # Query Found & NotObserved
        q_ok = self.client.post(
            "/api/eye/query",
            json={"target": "Submit Deployment", "role_hint": "Button", "max_tier": 1, "min_confidence": 0.5},
        )
        self.assertEqual(q_ok.status_code, 200)
        qd = q_ok.json()
        self.assertEqual(qd["status"], "Found")
        self.assertGreaterEqual(len(qd["candidates"]), 1)
        self.assertGreaterEqual(len(qd["route_trace"]), 1)

        q_miss = self.client.post("/api/eye/query", json={"target": "NonExistentButtonXYZ", "max_tier": 2})
        self.assertEqual(q_miss.status_code, 200)
        self.assertEqual(q_miss.json()["status"], "NotObserved")

        # Load test image
        ti = self.client.post("/api/eye/test-image", json={"name": "settings_dialog"})
        self.assertEqual(ti.status_code, 200)
        self.assertTrue(ti.json()["ok"])

        # Memory list / teach / delete
        mem0 = self.client.get("/api/eye/memory").json()["icons"]
        self.assertGreaterEqual(len(mem0), 1)
        taught = self.client.post(
            "/api/eye/memory/teach",
            json={
                "label": "Custom Wrench",
                "role": "Icon",
                "bounds": {"x": 100, "y": 100, "width": 32, "height": 32},
            },
        )
        self.assertEqual(taught.status_code, 200)
        mem1 = self.client.get("/api/eye/memory").json()["icons"]
        self.assertTrue(any(m["label"] == "Custom Wrench" for m in mem1))

        deleted = self.client.delete("/api/eye/memory/Custom%20Wrench")
        self.assertEqual(deleted.status_code, 200)
        mem2 = self.client.get("/api/eye/memory").json()["icons"]
        self.assertFalse(any(m["label"] == "Custom Wrench" for m in mem2))

        # Delete created session
        self.assertEqual(self.client.delete(f"/api/eye/sessions/{sid}").status_code, 200)

    def test_hand_act_approvals_and_audit(self) -> None:
        hh = self.client.get("/api/hand/health")
        self.assertEqual(hh.status_code, 200)
        self.assertEqual(hh.json()["gate_mode"], "guarded")

        # Routine submit triggers bypassed_gate
        sub = self.client.post(
            "/api/hand/act",
            json={"do": "click", "target": {"id": "el_submit_btn", "label": "Submit Deployment"}},
        )
        self.assertEqual(sub.status_code, 200)
        self.assertEqual(sub.json()["status"], "Done")
        self.assertEqual(sub.json()["bypassed_gate"], "guarded:routine_submit")

        # Shorthand string-target payload is normalized cleanly (no 500)
        shorthand = self.client.post(
            "/api/hand/act",
            json={
                "action": "click",
                "target": "Deployments",
                "element_id": "el_tab_deploy",
                "role_hint": "Button",
                "key": "",
                "to_target": "",
            },
        )
        self.assertEqual(shorthand.status_code, 200)
        self.assertEqual(shorthand.json()["status"], "Done")
        self.assertEqual(shorthand.json()["element"]["id"], "el_tab_deploy")

        # Destructive delete triggers NeedsUser and creates an approval
        danger = self.client.post(
            "/api/hand/act",
            json={"do": "click", "target": {"id": "el_delete_btn", "label": "Delete Production Cluster"}},
        )
        self.assertEqual(danger.status_code, 200)
        self.assertEqual(danger.json()["status"], "NeedsUser")
        aid = danger.json()["approval_id"]
        self.assertTrue(aid)

        approvals = self.client.get("/api/hand/approvals").json()
        self.assertTrue(any(a["approval_id"] == aid for a in approvals))

        # Mock audit returns recorded actions
        audit = self.client.get("/api/hand/audit?limit=20").json()
        self.assertGreaterEqual(len(audit["entries"]), 2)

        # File-backed audit log overrides mock entries when present
        self.audit_path.write_text(
            json.dumps({"action": "type", "target": "Email", "status": "Done"}) + "\n",
            encoding="utf-8",
        )
        file_audit = self.client.get("/api/hand/audit?limit=10").json()
        self.assertEqual(len(file_audit["entries"]), 1)
        self.assertEqual(file_audit["entries"][0]["target"], "Email")

    def test_mock_run_lifecycle_and_stop(self) -> None:
        start = self.client.post(
            "/api/runs",
            json={
                "goal": "Dismiss notice, fill recipient email, enable receipt, and submit deployment",
                "model": "google/gemma-4-e4b",
                "max_steps": 10,
            },
        )
        self.assertEqual(start.status_code, 200)
        run_id = start.json()["run_id"]
        self.assertEqual(start.json()["status"], "running")

        # Wait for mock multi-step run to finish
        deadline = time.time() + 10.0
        final_state = "running"
        while time.time() < deadline:
            st = self.client.get("/api/status").json()["runner"]
            final_state = st["state"]
            if final_state in ("done", "error", "stopped", "max_steps"):
                break
            time.sleep(0.1)

        self.assertEqual(final_state, "done")

        # Check run list and full transcript
        runs = self.client.get("/api/runs").json()["runs"]
        self.assertGreaterEqual(len(runs), 1)
        self.assertEqual(runs[0]["run_id"], run_id)
        self.assertEqual(runs[0]["status"], "done")

        detail = self.client.get(f"/api/runs/{run_id}").json()
        self.assertEqual(detail["run_id"], run_id)
        self.assertGreaterEqual(len(detail["steps"]), 3)
        first_step = detail["steps"][0]
        self.assertIn("prompt", first_step)
        self.assertIn("raw_llm", first_step)
        self.assertIn("thought", first_step)
        self.assertIn("timings", first_step)

        # Persisted to JSONL
        self.assertTrue(self.runs_path.exists())
        lines = self.runs_path.read_text(encoding="utf-8").strip().splitlines()
        self.assertEqual(len(lines), 1)
        self.assertEqual(json.loads(lines[0])["run_id"], run_id)

        # Start another run and immediately stop it
        start2 = self.client.post(
            "/api/runs",
            json={"goal": "Submit deployment again", "model": "google/gemma-4-e4b", "max_steps": 10},
        )
        self.assertEqual(start2.status_code, 200)
        stop_res = self.client.post("/api/runs/stop")
        self.assertEqual(stop_res.status_code, 200)
        self.assertTrue(stop_res.json()["ok"])


if __name__ == "__main__":
    unittest.main()
