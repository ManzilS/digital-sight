"""Tests for llm_providers: model references, key handling, retries, and Cue's cloud routing."""

from __future__ import annotations

import http.server
import json
import os
import sys
import threading
import unittest
import unittest.mock
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
REPO_ROOT = HERE.parents[2]
for p in (str(HERE), str(REPO_ROOT)):
    if p not in sys.path:
        sys.path.insert(0, p)

import llm_providers as lp  # noqa: E402

FAKE_KEY = "sk-or-v1-test-0123456789abcdef"


class FakeProvider:
    """OpenAI-compatible server on loopback. `script` is a list of (status, body, headers)
    returned in order; every request is recorded."""

    def __init__(self) -> None:
        self.requests: list[dict] = []
        self.script: list[tuple[int, dict, dict]] = []
        parent = self

        class H(http.server.BaseHTTPRequestHandler):
            def _reply(self, status: int, body: dict, headers: dict) -> None:
                raw = json.dumps(body).encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                for k, v in headers.items():
                    self.send_header(k, v)
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            def do_POST(self) -> None:
                n = int(self.headers.get("Content-Length", "0"))
                parent.requests.append({
                    "path": self.path,
                    "auth": self.headers.get("Authorization"),
                    "body": json.loads(self.rfile.read(n) or b"{}"),
                })
                status, body, headers = parent.script.pop(0) if parent.script else (200, ok_body("{}"), {})
                self._reply(status, body, headers)

            def do_GET(self) -> None:
                parent.requests.append({"path": self.path, "auth": self.headers.get("Authorization")})
                self._reply(200, {"data": [{"id": "m1"}, {"id": "m2"}]}, {})

            def log_message(self, *a) -> None:
                pass

        self.httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
        self.url = f"http://127.0.0.1:{self.httpd.server_address[1]}/api/v1"
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()

    def close(self) -> None:
        self.httpd.shutdown()


def ok_body(content: str) -> dict:
    return {
        "choices": [{"message": {"content": content}}],
        "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15, "cost": 0.00012},
    }


class TestModelRefs(unittest.TestCase):
    def test_parse(self) -> None:
        self.assertEqual(lp.parse_model_ref("google/gemma-4-e4b"), ("local", "google/gemma-4-e4b"))
        self.assertEqual(lp.parse_model_ref("local:google/gemma-4-e4b"), ("local", "google/gemma-4-e4b"))
        self.assertEqual(lp.parse_model_ref("openrouter:google/gemini-2.5-flash"), ("openrouter", "google/gemini-2.5-flash"))
        self.assertEqual(lp.parse_model_ref("OpenRouter:x/y"), ("openrouter", "x/y"))
        self.assertEqual(lp.parse_model_ref("qwen3:8b"), ("local", "qwen3:8b"))  # Ollama-style id
        self.assertEqual(lp.parse_model_ref("openrouter:openai/gpt-4o:free"), ("openrouter", "openai/gpt-4o:free"))
        with self.assertRaises(lp.ProviderConfigError):
            lp.parse_model_ref("openrouter:")
        with self.assertRaises(lp.ProviderConfigError):
            lp.parse_model_ref("")

    def test_cloud_and_filenames(self) -> None:
        self.assertTrue(lp.is_cloud_ref("openrouter:a/b"))
        self.assertFalse(lp.is_cloud_ref("a/b"))
        self.assertEqual(lp.safe_filename("openrouter:google/gemini-2.5-flash"), "openrouter--google__gemini-2.5-flash")


class TestKeyHandling(unittest.TestCase):
    def test_missing_key_names_the_variable(self) -> None:
        with mock.patch.dict(os.environ, {"OPENROUTER_API_KEY": ""}):
            ep = lp.LlmEndpoint("openrouter")
            with self.assertRaises(lp.ProviderConfigError) as cm:
                ep.check_ready()
            self.assertIn("OPENROUTER_API_KEY", str(cm.exception))

    def test_plain_http_to_remote_host_refused(self) -> None:
        with mock.patch.dict(os.environ, {"OPENROUTER_BASE_URL": "http://openrouter.example/api/v1"}):
            with self.assertRaises(lp.ProviderConfigError):
                lp.LlmEndpoint("openrouter")

    def test_repr_hides_key(self) -> None:
        with mock.patch.dict(os.environ, {"OPENROUTER_API_KEY": FAKE_KEY}):
            self.assertNotIn(FAKE_KEY, repr(lp.LlmEndpoint("openrouter")))

    def test_key_is_not_committed_anywhere(self) -> None:
        # The variable names are documented; no value that looks like a real key is in the repo.
        import subprocess
        out = subprocess.run(["git", "grep", "-nE", r"sk-or-v1-[0-9a-f]{20,}|sk-proj-[A-Za-z0-9_-]{20,}"],
                             cwd=REPO_ROOT, capture_output=True, text=True)
        hits = [ln for ln in out.stdout.splitlines() if "test_llm_providers.py" not in ln]
        self.assertEqual(hits, [])


class TestChat(unittest.TestCase):
    def setUp(self) -> None:
        self.fake = FakeProvider()
        self.env = mock.patch.dict(os.environ, {"OPENROUTER_API_KEY": FAKE_KEY, "OPENROUTER_BASE_URL": self.fake.url})
        self.env.start()
        self.sleep = mock.patch.object(lp.time, "sleep")
        self.sleep.start()

    def tearDown(self) -> None:
        self.sleep.stop()
        self.env.stop()
        self.fake.close()

    def test_routes_with_key_and_model_id(self) -> None:
        ep, model = lp.resolve("openrouter:google/gemini-2.5-flash")
        self.assertEqual(model, "google/gemini-2.5-flash")
        self.fake.script = [(200, ok_body('{"thought":"x","actions":[]}'), {})]
        status, resp = ep.chat({"model": model, "messages": []})
        self.assertEqual(status, 200)
        self.assertEqual(lp.response_text(resp), '{"thought":"x","actions":[]}')
        self.assertEqual(lp.response_usage(resp)["cost"], 0.00012)
        req = self.fake.requests[0]
        self.assertEqual(req["path"], "/api/v1/chat/completions")
        self.assertEqual(req["auth"], f"Bearer {FAKE_KEY}")
        self.assertEqual(req["body"]["model"], "google/gemini-2.5-flash")

    def test_retries_rate_limits_and_upstream_errors(self) -> None:
        ep, model = lp.resolve("openrouter:x/y")
        self.fake.script = [
            (429, {"error": {"message": "rate limited"}}, {"Retry-After": "1"}),
            (200, {"error": {"code": 502, "message": "upstream down"}}, {}),
            (200, ok_body("hi"), {}),
        ]
        status, resp = ep.chat({"model": model, "messages": []})
        self.assertEqual(status, 200)
        self.assertEqual(lp.response_text(resp), "hi")
        self.assertEqual(len(self.fake.requests), 3)

    def test_client_errors_are_not_retried_and_key_is_scrubbed(self) -> None:
        ep, model = lp.resolve("openrouter:x/y")
        self.fake.script = [(401, {"error": {"message": f"bad key {FAKE_KEY}"}}, {})]
        status, resp = ep.chat({"model": model, "messages": []})
        self.assertEqual(status, 401)
        self.assertEqual(len(self.fake.requests), 1)
        self.assertNotIn(FAKE_KEY, json.dumps(resp))

    def test_local_models_get_no_key(self) -> None:
        ep, model = lp.resolve("google/gemma-4-e4b", local_base_url=self.fake.url)
        self.assertEqual(model, "google/gemma-4-e4b")
        ep.chat({"model": model, "messages": []})
        self.assertIsNone(self.fake.requests[0]["auth"])


class TestCueCloudRouting(unittest.TestCase):
    def setUp(self) -> None:
        self.fake = FakeProvider()

    def tearDown(self) -> None:
        self.fake.close()

    def test_allow_list_and_routing(self) -> None:
        from cue.server.clients import LlmClient

        env = {
            "OPENROUTER_API_KEY": FAKE_KEY,
            "OPENROUTER_BASE_URL": self.fake.url,
            "CUE_CLOUD_MODELS": "openrouter:google/gemini-2.5-flash, openai:gpt-4.1-mini, not-a-cloud-model",
            "OPENAI_API_KEY": "",
        }
        with mock.patch.dict(os.environ, env):
            llm = LlmClient(base_url=self.fake.url)
            # openai: has no key set, so it isn't offered; plain names aren't cloud models.
            self.assertEqual(llm.cloud_models, ["openrouter:google/gemini-2.5-flash"])
            ok, models, _ = llm.list_models()
            self.assertTrue(ok)
            self.assertEqual(models, ["m1", "m2", "openrouter:google/gemini-2.5-flash"])

            status, _ = llm.chat_completions({"model": "openrouter:google/gemini-2.5-flash", "messages": []})
            self.assertEqual(status, 200)
            self.assertEqual(self.fake.requests[-1]["body"]["model"], "google/gemini-2.5-flash")
            self.assertEqual(self.fake.requests[-1]["auth"], f"Bearer {FAKE_KEY}")

            n = len(self.fake.requests)
            status, body = llm.chat_completions({"model": "openrouter:some/other-model", "messages": []})
            self.assertEqual(status, 400)
            self.assertEqual(body["error"], "model_not_allowed")
            self.assertEqual(len(self.fake.requests), n)  # nothing was sent

            llm.chat_completions({"model": "m1", "messages": []})
            self.assertIsNone(self.fake.requests[-1]["auth"])  # local: no key


class ThinkLess(unittest.TestCase):
    def fields(self, setting: str, provider: str, model: str) -> dict:
        with unittest.mock.patch.dict(os.environ, {"SIGHT_THINKING": setting}):
            return lp.thinking_fields(provider, model)

    def test_unless_told_otherwise_and_only_for_models_that_think_first(self):
        low = {"reasoning_effort": "low"}
        self.assertEqual(self.fields("low", "nanogpt", "minimax/minimax-m3.1-flash"), low)
        self.assertEqual(self.fields("low", "nanogpt", "mistralai/mistral-5-flash"), low)
        self.assertEqual(self.fields("", "nanogpt", "minimax/minimax-m3.1-flash"), low)
        self.assertEqual(self.fields("full", "nanogpt", "minimax/minimax-m3.1-flash"), {})
        self.assertEqual(self.fields("low", "nanogpt", "qwen/qwen3.8-27b"), {})  # it would begin to think
        self.assertEqual(self.fields("low", "local", "google/gemma-4-e4b"), {"reasoning_effort": "none"})  # E132
        self.assertEqual(self.fields("full", "local", "google/gemma-4-e4b"), {})
        self.assertEqual(self.fields("low", "local", "openai/gpt-oss-20b"), {})

    def test_only_the_model_that_forgot_the_object_is_asked_for_one(self):
        self.assertEqual(lp.request_fields("nanogpt", "mistralai/mistral-5-flash")["response_format"], {"type": "json_object"})
        self.assertNotIn("response_format", lp.request_fields("nanogpt", "minimax/minimax-m3.1-flash"))
        self.assertEqual(lp.request_fields("local", "google/gemma-4-e4b"), {"reasoning_effort": "none"})

    def test_a_local_model_told_not_to_think_may_when_it_is_stuck(self):
        body = {"model": "m", "max_tokens": 1500, "reasoning_effort": "none"}
        self.assertEqual(lp.thinking_body("local", "google/gemma-4-12b-qat", body), {"model": "m", "max_tokens": lp.THINK_TOKENS})
        self.assertIsNone(lp.thinking_body("local", "openai/gpt-oss-20b", body))
        self.assertIsNone(lp.thinking_body("nanogpt", "mistralai/mistral-5-flash", body))

    def test_the_tokens_it_thought_are_counted(self):
        usage = {"completion_tokens": 90, "completion_tokens_details": {"reasoning_tokens": 40}}
        self.assertEqual(lp.response_usage({"usage": usage})["reasoning_tokens"], 40)


if __name__ == "__main__":
    unittest.main()
