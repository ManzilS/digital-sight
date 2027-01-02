"""HTTP clients for Eye and Hand (loopback only), the LLM (local, or allow-listed cloud
models), and Tailscale IP discovery.

All outbound HTTP requests strictly bypass system/environment proxies using
`urllib.request.ProxyHandler({})` so loopback traffic to `127.0.0.1` never gets
routed through corporate/local HTTP proxies.
"""

from __future__ import annotations

import ipaddress
import json
import os
import socket
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any

_AGENT_DIR = str(Path(__file__).resolve().parents[2] / "hand" / "tools" / "sight_agent")
if _AGENT_DIR not in sys.path:
    sys.path.insert(0, _AGENT_DIR)

from llm_providers import (  # noqa: E402
    PROVIDERS,
    LlmEndpoint,
    ProviderConfigError,
    is_cloud_ref,
    parse_model_ref,
    request_fields,
)

NO_PROXY_OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))

DEFAULT_EYE_URL = "http://127.0.0.1:48721"
DEFAULT_HAND_URL = "http://127.0.0.1:48722"
DEFAULT_LLM_URL = "http://127.0.0.1:1234/v1"


class UpstreamError(RuntimeError):
    """Raised when a loopback service returns a network or HTTP error."""

    def __init__(self, message: str, status_code: int = 502, payload: Any = None) -> None:
        super().__init__(message)
        self.status_code = status_code
        self.payload = payload


def _clean_token(raw: str | None) -> str | None:
    if not raw:
        return None
    val = raw.strip()
    if not val or val.lower() == "none":
        return None
    return val


def _assert_loopback_url(url: str, name: str) -> str:
    parsed = urllib.parse.urlparse(url)
    host = (parsed.hostname or "").lower()
    if host not in ("127.0.0.1", "localhost", "::1"):
        raise ValueError(
            f"{name} URL must be loopback-only (127.0.0.1 / localhost / ::1), got {url!r}"
        )
    return url.rstrip("/")


def http_json(
    method: str,
    url: str,
    body: dict[str, Any] | None = None,
    token: str | None = None,
    timeout: float = 30.0,
) -> tuple[int, Any]:
    """Perform a proxy-free HTTP JSON request, returning `(status_code, parsed_body)`."""
    headers: dict[str, str] = {"Accept": "application/json"}
    data: bytes | None = None
    if body is not None:
        data = json.dumps(body).encode("utf-8")
        headers["Content-Type"] = "application/json"
    if token:
        headers["Authorization"] = f"Bearer {token}"

    req = urllib.request.Request(url, data=data, headers=headers, method=method.upper())
    try:
        with NO_PROXY_OPENER.open(req, timeout=timeout) as resp:
            raw = resp.read().decode("utf-8", errors="replace")
            if not raw.strip():
                return resp.status, {}
            try:
                return resp.status, json.loads(raw)
            except json.JSONDecodeError:
                return resp.status, raw
    except urllib.error.HTTPError as exc:
        raw = exc.read().decode("utf-8", errors="replace")
        try:
            return exc.code, json.loads(raw)
        except json.JSONDecodeError:
            return exc.code, {"error": f"http_{exc.code}", "detail": raw or str(exc)}
    except (urllib.error.URLError, TimeoutError, OSError) as exc:
        raise UpstreamError(f"Connection failed to {url}: {exc}", status_code=503) from exc


def http_bytes(
    method: str,
    url: str,
    token: str | None = None,
    timeout: float = 30.0,
) -> tuple[int, bytes, str]:
    """Perform a proxy-free HTTP request returning `(status_code, raw_bytes, content_type)`."""
    headers: dict[str, str] = {}
    if token:
        headers["Authorization"] = f"Bearer {token}"

    req = urllib.request.Request(url, headers=headers, method=method.upper())
    try:
        with NO_PROXY_OPENER.open(req, timeout=timeout) as resp:
            ctype = resp.headers.get("Content-Type", "application/octet-stream")
            return resp.status, resp.read(), ctype
    except urllib.error.HTTPError as exc:
        return exc.code, exc.read(), exc.headers.get("Content-Type", "application/json")
    except (urllib.error.URLError, TimeoutError, OSError) as exc:
        raise UpstreamError(f"Connection failed to {url}: {exc}", status_code=503) from exc


class EyeClient:
    """Loopback HTTP client for `sight-server` (default `http://127.0.0.1:48721`)."""

    def __init__(self, base_url: str | None = None, token: str | None = None) -> None:
        raw_url = base_url or os.environ.get("SIGHT_EYE_URL") or DEFAULT_EYE_URL
        self.base_url = _assert_loopback_url(raw_url, "Eye")
        self.token = _clean_token(token if token is not None else os.environ.get("SIGHT_TOKEN"))

    def _req(
        self,
        method: str,
        path: str,
        body: dict[str, Any] | None = None,
        timeout: float = 30.0,
    ) -> tuple[int, Any]:
        return http_json(method, f"{self.base_url}{path}", body=body, token=self.token, timeout=timeout)

    def health(self) -> tuple[bool, Any]:
        try:
            code, body = self._req("GET", "/health", timeout=3.0)
            return code == 200, body
        except UpstreamError as exc:
            return False, {"ok": False, "detail": str(exc)}

    def sources(self) -> tuple[int, Any]:
        return self._req("GET", "/sources", timeout=10.0)

    def test_set(self) -> tuple[int, Any]:
        return self._req("GET", "/test-set", timeout=10.0)

    def list_sessions(self) -> tuple[int, Any]:
        return self._req("GET", "/sessions", timeout=10.0)

    def create_session(self, payload: dict[str, Any]) -> tuple[int, Any]:
        return self._req("POST", "/sessions", body=payload, timeout=15.0)

    def delete_session(self, session_id: str) -> tuple[int, Any]:
        return self._req("DELETE", f"/sessions/{urllib.parse.quote(session_id, safe='')}", timeout=10.0)

    def observe(self, session_id: str) -> tuple[int, Any]:
        return self._req(
            "GET", f"/sessions/{urllib.parse.quote(session_id, safe='')}/observe", timeout=30.0
        )

    def peek(self, path: str) -> tuple[int, Any]:
        return self._req("GET", path, timeout=30.0)

    def frame_jpg(self, session_id: str) -> tuple[int, bytes, str]:
        return http_bytes(
            "GET",
            f"{self.base_url}/sessions/{urllib.parse.quote(session_id, safe='')}/frame.jpg",
            token=self.token,
            timeout=15.0,
        )

    def query(self, session_id: str, payload: dict[str, Any]) -> tuple[int, Any]:
        return self._req(
            "POST",
            f"/sessions/{urllib.parse.quote(session_id, safe='')}/query",
            body=payload,
            timeout=30.0,
        )

    def load_test_image(self, session_id: str, name: str) -> tuple[int, Any]:
        return self._req(
            "POST",
            f"/sessions/{urllib.parse.quote(session_id, safe='')}/test-image",
            body={"name": name},
            timeout=15.0,
        )

    def list_memory(self) -> tuple[int, Any]:
        return self._req("GET", "/memory", timeout=10.0)

    def teach_memory(self, payload: dict[str, Any]) -> tuple[int, Any]:
        return self._req("POST", "/memory/teach", body=payload, timeout=15.0)

    def delete_memory(self, label: str) -> tuple[int, Any]:
        return self._req("DELETE", f"/memory/{urllib.parse.quote(label, safe='')}", timeout=10.0)


class HandClient:
    """Loopback HTTP client for `sight-hand` (default `http://127.0.0.1:48722`)."""

    def __init__(self, base_url: str | None = None, token: str | None = None) -> None:
        raw_url = base_url or os.environ.get("SIGHT_HAND_URL") or DEFAULT_HAND_URL
        self.base_url = _assert_loopback_url(raw_url, "Hand")
        self.token = _clean_token(token if token is not None else os.environ.get("HAND_TOKEN"))
        self.approval_token = _clean_token(os.environ.get("HAND_APPROVAL_TOKEN"))  # only for a person's answer, never for acting

    def _req(
        self,
        method: str,
        path: str,
        body: dict[str, Any] | None = None,
        timeout: float = 35.0,
    ) -> tuple[int, Any]:
        return http_json(method, f"{self.base_url}{path}", body=body, token=self.token, timeout=timeout)

    def health(self) -> tuple[bool, Any]:
        try:
            code, body = self._req("GET", "/health", timeout=3.0)
            return code == 200, body
        except UpstreamError as exc:
            return False, {"ok": False, "detail": str(exc)}

    def approvals(self) -> tuple[int, Any]:
        return self._req("GET", "/approvals", timeout=10.0)

    def answer(self, approval_id: str, approve: bool) -> tuple[int, Any]:
        """A person's yes or no to one gated step."""
        if not self.approval_token:
            return 403, {"error": "forbidden", "detail": "Cue has no HAND_APPROVAL_TOKEN; answer at the hand's console."}
        return http_json("POST", f"{self.base_url}/approvals/{urllib.parse.quote(approval_id, safe='')}", body={"approve": approve},
                         token=self.approval_token, timeout=10.0)

    def act(self, payload: dict[str, Any]) -> tuple[int, Any]:
        return self._req("POST", "/act", body=payload, timeout=40.0)


def _cloud_models_from_env(raw: str | None) -> list[str]:
    """`CUE_CLOUD_MODELS=openrouter:google/gemini-2.5-flash,openrouter:openai/gpt-4.1-mini`.
    Only models whose provider key is set are offered."""
    out: list[str] = []
    for ref in (raw or "").split(","):
        ref = ref.strip()
        if not ref or not is_cloud_ref(ref):
            continue
        key_env = PROVIDERS[parse_model_ref(ref)[0]].key_env
        if key_env and (os.environ.get(key_env) or "").strip() and ref not in out:
            out.append(ref)
    return out


class LlmClient:
    """Local OpenAI-compatible server (LM Studio, loopback only) plus any cloud models
    allow-listed in `CUE_CLOUD_MODELS`. A run's model picks the route: `provider:model`
    references go to that provider, anything else to the local server."""

    def __init__(self, base_url: str | None = None, cloud_models: list[str] | None = None) -> None:
        raw_url = base_url or os.environ.get("SIGHT_LLM_URL") or DEFAULT_LLM_URL
        self.base_url = _assert_loopback_url(raw_url, "LLM")
        self.cloud_models = (
            cloud_models if cloud_models is not None else _cloud_models_from_env(os.environ.get("CUE_CLOUD_MODELS"))
        )

    def list_models(self) -> tuple[bool, list[str], str | None]:
        ok, local, err = self._list_local_models()
        if self.cloud_models:
            return True, local + self.cloud_models, None if ok else f"local server: {err}"
        return ok, local, err

    def _list_local_models(self) -> tuple[bool, list[str], str | None]:
        try:
            code, body = http_json("GET", f"{self.base_url}/models", timeout=3.0)
            if code != 200 or not isinstance(body, dict):
                return False, [], f"HTTP {code}"
            items = body.get("data") or []
            all_models = [str(m["id"]) for m in items if isinstance(m, dict) and m.get("id")]
            chat_models = [
                mid for mid in all_models if "embed" not in mid.lower()
            ]
            return True, (chat_models or all_models), None
        except UpstreamError as exc:
            return False, [], str(exc)

    def chat_completions(self, payload: dict[str, Any], timeout: float = 300.0) -> tuple[int, Any]:
        ref = str(payload.get("model") or "")
        if not is_cloud_ref(ref):
            return http_json("POST", f"{self.base_url}/chat/completions", body=payload, timeout=timeout)
        if ref not in self.cloud_models:
            return 400, {
                "error": "model_not_allowed",
                "detail": f"{ref!r} is not in CUE_CLOUD_MODELS (or its API key is not set).",
            }
        provider, model_id = parse_model_ref(ref)
        try:
            endpoint = LlmEndpoint(provider)
        except ProviderConfigError as exc:
            return 400, {"error": "provider_config", "detail": str(exc)}
        return endpoint.chat({**request_fields(provider, model_id), **payload, "model": model_id}, timeout=timeout)


def _is_tailscale_ipv4(ip_str: str) -> bool:
    """Check if an IPv4 address belongs to the Tailscale CGNAT range 100.64.0.0/10."""
    try:
        addr = ipaddress.IPv4Address(ip_str)
        return addr in ipaddress.IPv4Network("100.64.0.0/10")
    except ValueError:
        return False


def discover_tailscale_urls(port: int = 48720) -> list[str]:
    """Discover reachable Tailscale and LAN URLs for opening Cue on a phone or laptop.

    Priority:
      1. `tailscale ip -4` output (CGNAT 100.64.0.0/10)
      2. Local interface IPv4 addresses in 100.64.0.0/10
      3. Non-loopback private LAN IPv4 addresses as fallback
    """
    tailscale_ips: list[str] = []
    lan_ips: list[str] = []

    # 1. Try `tailscale ip -4` CLI
    try:
        proc = subprocess.run(
            ["tailscale", "ip", "-4"],
            capture_output=True,
            text=True,
            timeout=2.0,
            check=False,
        )
        if proc.returncode == 0:
            for line in proc.stdout.splitlines():
                candidate = line.strip()
                if candidate and _is_tailscale_ipv4(candidate) and candidate not in tailscale_ips:
                    tailscale_ips.append(candidate)
    except (OSError, subprocess.SubprocessError):
        pass

    # 2. Inspect local socket addresses
    candidates: set[str] = set()
    try:
        hostname = socket.gethostname()
        for info in socket.getaddrinfo(hostname, None, socket.AF_INET):
            ip_str = info[4][0]
            if ip_str and not ip_str.startswith("127.") and not ip_str.startswith("169.254."):
                candidates.add(ip_str)
    except OSError:
        pass

    # 3. Also check primary outbound interface via UDP connect trick (no packet sent)
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
            s.connect(("100.100.100.100", 80))
            ip_str = s.getsockname()[0]
            if ip_str and not ip_str.startswith("127."):
                candidates.add(ip_str)
    except OSError:
        pass

    for ip_str in sorted(candidates):
        if _is_tailscale_ipv4(ip_str):
            if ip_str not in tailscale_ips:
                tailscale_ips.append(ip_str)
        elif ip_str not in lan_ips:
            lan_ips.append(ip_str)

    ordered = tailscale_ips + lan_ips
    urls = [f"http://{ip}:{port}" for ip in ordered]
    if not urls:
        urls.append(f"http://127.0.0.1:{port}")
    return urls
