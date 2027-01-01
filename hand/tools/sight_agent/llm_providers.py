"""Where the agent's LLM calls go: a local OpenAI-compatible server, or a cloud provider.

A model reference picks the provider with a prefix:

    google/gemma-4-e4b                     local server (LM Studio, Ollama, ...), no key
    local:google/gemma-4-e4b               the same, explicitly
    openrouter:google/gemini-2.5-flash     OpenRouter, key from OPENROUTER_API_KEY
    openai:gpt-4.1-mini                    OpenAI, key from OPENAI_API_KEY

API keys are read from the environment when a request is made. They are never written to
disk, never printed, and are scrubbed from any error text this module returns. A key is only
ever sent over HTTPS (or to a loopback address).

Cloud calls send what the agent sees (the eye's text description of the screen: labels, text
and layout of on-screen elements) to that provider. Screenshots are not sent.

Stdlib only, so the CLI agent, Cue and the benchmarks can all import it.
"""

from __future__ import annotations

import ipaddress
import json
import os
import random
import time
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass
from typing import Any

NO_PROXY_OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))
DEFAULT_OPENER = urllib.request.build_opener()


@dataclass(frozen=True)
class Provider:
    name: str
    default_base_url: str
    base_url_env: str
    key_env: str | None  # None: no key needed (local servers)
    signup_hint: str = ""


PROVIDERS: dict[str, Provider] = {
    "local": Provider("local", "http://127.0.0.1:1234/v1", "SIGHT_LLM_URL", None),
    "openrouter": Provider(
        "openrouter",
        "https://openrouter.ai/api/v1",
        "OPENROUTER_BASE_URL",
        "OPENROUTER_API_KEY",
        "create a key at https://openrouter.ai/settings/keys",
    ),
    "nanogpt": Provider(
        "nanogpt",
        "https://api.nano-gpt.com/api/v1",
        "NANOGPT_BASE_URL",
        "NANOGPT_API_KEY",
        "create a key at https://nano-gpt.com/api with billing mode 'Subscription only'",
    ),
    "openai": Provider(
        "openai",
        "https://api.openai.com/v1",
        "OPENAI_BASE_URL",
        "OPENAI_API_KEY",
        "create a key at https://platform.openai.com/api-keys",
    ),
}

# Retry transient cloud failures (rate limits, overloaded upstreams).
RETRY_STATUSES = frozenset({408, 409, 425, 429, 500, 502, 503, 504})
MAX_RETRIES = 4


class ProviderConfigError(ValueError):
    """The model reference or provider settings can't be used (unknown provider, no key...)."""


def parse_model_ref(ref: str) -> tuple[str, str]:
    """Split ``provider:model`` into its parts. No known prefix means a local model, so model
    ids that contain ':' (``qwen3:8b`` in Ollama) still work as local names."""
    ref = (ref or "").strip()
    if not ref:
        raise ProviderConfigError("empty model name")
    head, sep, tail = ref.partition(":")
    if sep and head.lower() in PROVIDERS:
        if not tail.strip():
            raise ProviderConfigError(f"no model after '{head}:' in {ref!r}")
        return head.lower(), tail.strip()
    return "local", ref


def is_cloud_ref(ref: str) -> bool:
    try:
        return PROVIDERS[parse_model_ref(ref)[0]].key_env is not None
    except ProviderConfigError:
        return False


def safe_filename(ref: str) -> str:
    """A model reference as a file name (no '/', ':' which Windows forbids)."""
    return ref.replace("/", "__").replace(":", "--")


def _is_loopback_url(url: str) -> bool:
    host = (urllib.parse.urlparse(url).hostname or "").lower()
    if host == "localhost":
        return True
    try:
        return ipaddress.ip_address(host).is_loopback
    except ValueError:
        return False


class LlmEndpoint:
    """One provider + base URL + (optional) key. ``chat`` returns ``(status, body)`` like the
    callers' old ``http_req`` did, so they need no other changes."""

    def __init__(self, provider: str = "local", base_url: str | None = None) -> None:
        if provider not in PROVIDERS:
            raise ProviderConfigError(f"unknown provider {provider!r} (known: {', '.join(PROVIDERS)})")
        self.provider = PROVIDERS[provider]
        self.base_url = (
            base_url or os.environ.get(self.provider.base_url_env) or self.provider.default_base_url
        ).rstrip("/")
        self.is_local = _is_loopback_url(self.base_url)
        if self.provider.key_env and not self.is_local:
            if urllib.parse.urlparse(self.base_url).scheme != "https":
                raise ProviderConfigError(
                    f"{self.provider.name}: refusing to send an API key over plain HTTP to {self.base_url}"
                )
        self._opener = NO_PROXY_OPENER if self.is_local else DEFAULT_OPENER

    def __repr__(self) -> str:  # never shows the key
        return f"LlmEndpoint(provider={self.provider.name!r}, base_url={self.base_url!r})"

    # -- key handling -------------------------------------------------------------------

    def _key(self) -> str | None:
        env = self.provider.key_env
        if not env:
            return None
        key = (os.environ.get(env) or "").strip()
        if not key:
            raise ProviderConfigError(
                f"{self.provider.name} needs an API key in the {env} environment variable"
                + (f" ({self.provider.signup_hint})" if self.provider.signup_hint else "")
                + ". Set it in your shell; never put it in a file in this repository."
            )
        return key

    def check_ready(self) -> None:
        """Raise ProviderConfigError now (not mid-benchmark) if the key is missing."""
        self._key()

    def _scrub(self, text: str) -> str:
        env = self.provider.key_env
        key = (os.environ.get(env) or "").strip() if env else ""
        if key and len(key) >= 8:
            text = text.replace(key, "[REDACTED]")
        return text

    # -- HTTP ---------------------------------------------------------------------------

    def _request(self, method: str, path: str, body: dict | None, timeout: float) -> tuple[int, Any, dict]:
        headers = {"Accept": "application/json"}
        data = None
        if body is not None:
            data = json.dumps(body).encode("utf-8")
            headers["Content-Type"] = "application/json"
        key = self._key()
        if key:
            headers["Authorization"] = f"Bearer {key}"
        req = urllib.request.Request(f"{self.base_url}{path}", data=data, headers=headers, method=method)
        try:
            with self._opener.open(req, timeout=timeout) as r:
                raw = r.read().decode("utf-8", errors="replace")
                return r.status, _json_or_text(raw), dict(r.headers)
        except urllib.error.HTTPError as e:
            raw = e.read().decode("utf-8", errors="replace")
            return e.code, _json_or_text(self._scrub(raw)), dict(e.headers or {})
        except (urllib.error.URLError, TimeoutError, OSError) as e:
            return 0, {"error": "connection_failed", "detail": self._scrub(str(e))}, {}

    def chat(self, body: dict, timeout: float = 600.0) -> tuple[int, Any]:
        """POST /chat/completions. Cloud calls retry rate limits and 5xx with backoff."""
        # Local servers fail for good reasons (model not loaded); cloud ones mostly transiently.
        attempts = 1 if self.provider.key_env is None else MAX_RETRIES + 1
        status, resp = 0, None
        for attempt in range(attempts):
            status, resp, headers = self._request("POST", "/chat/completions", body, timeout)
            # OpenRouter can return HTTP 200 with an error object when the upstream fails.
            if status == 200 and isinstance(resp, dict) and "error" in resp and not resp.get("choices"):
                err = resp.get("error") or {}
                status = int(err.get("code") or 502) if isinstance(err, dict) and str(err.get("code", "")).isdigit() else 502
            if status == 200 and not isinstance(resp, dict):
                # no JSON, so no answer: ask again
                status = 502
            if status not in RETRY_STATUSES and status != 0:
                break
            if attempt + 1 < attempts:
                time.sleep(_backoff_s(attempt, headers))
        return status, resp

    def list_models(self, timeout: float = 5.0) -> tuple[int, list[str]]:
        status, body, _ = self._request("GET", "/models", None, timeout)
        if status != 200 or not isinstance(body, dict):
            return status, []
        return status, [str(m["id"]) for m in body.get("data") or [] if isinstance(m, dict) and m.get("id")]


def _json_or_text(raw: str) -> Any:
    if not raw.strip():
        return {}
    try:
        return json.loads(raw)
    except json.JSONDecodeError:
        return raw


def _backoff_s(attempt: int, headers: dict) -> float:
    retry_after = {k.lower(): v for k, v in headers.items()}.get("retry-after")
    if retry_after:
        try:
            return min(60.0, max(0.5, float(retry_after)))
        except ValueError:
            pass
    return min(30.0, 2.0 * (2**attempt)) + random.uniform(0, 1.0)


def resolve(ref: str, local_base_url: str | None = None) -> tuple[LlmEndpoint, str]:
    """Model reference -> (endpoint, model id to put in the request body)."""
    provider, model = parse_model_ref(ref)
    return LlmEndpoint(provider, local_base_url if provider == "local" else None), model


def response_text(resp: Any) -> str:
    """The assistant message text from a chat completion, or '' if there is none."""
    try:
        return resp["choices"][0]["message"].get("content") or ""
    except (KeyError, IndexError, TypeError, AttributeError):
        return ""


# Cloud models that think before every answer and cannot be told not to, only to do it less. A model that answers at
# once must not be in here: told "low", DeepSeek V4.1 Flash and Qwen 3.8 27B begin to think and get slower (E118).
THINKS_FIRST = ("mistralai/mistral-5-flash", "minimax/minimax-m3.1-flash")


LOCAL_THINKERS = ("google/gemma-4-12b-qat", "google/gemma-4-e4b", "qwen/qwen4-35b-a3b", "prism-ml/bonsai-27b")


def thinking_fields(provider: str, model_id: str) -> dict[str, str]:
    """What to add to a request so that the model thinks less. The default since E118; SIGHT_THINKING=full leaves it as the model comes."""
    low = os.environ.get("SIGHT_THINKING", "").strip().lower() != "full"
    if provider == "local":  # Gemma 4 12B thought for 40 s, used up its 1500 tokens and answered nothing; told not to, it answered in 2 s (E132)
        return {"reasoning_effort": "none"} if low and model_id in LOCAL_THINKERS else {}
    return {"reasoning_effort": "low"} if low and provider == "nanogpt" and model_id in THINKS_FIRST else {}


THINK_TOKENS = 2000  # two of 40 thoughts never came to an end; at 2600 tokens that cost 74 s (E134)


def told_not_to_think(provider: str, model_id: str) -> bool:
    return provider == "local" and "reasoning_effort" in thinking_fields(provider, model_id)


def thinking_body(provider: str, model_id: str, body: dict[str, Any]) -> dict[str, Any] | None:
    """The same request with thinking allowed, for a model that is otherwise told not to; None for any other.
    For the moment it repeats itself: asked again as before, Gemma 4 12B changed 3 of 40 stuck answers, thinking 20 (E134)."""
    if not told_not_to_think(provider, model_id):
        return None
    return {**{k: v for k, v in body.items() if k != "reasoning_effort"}, "max_tokens": max(THINK_TOKENS, body.get("max_tokens") or 0)}


# Models that answered with a bare sentence instead of the JSON object, on 106 of 584 steps with the shortcuts' longer
# instructions (E121). Told to send an object, they did so every time. Not for all: the format with a schema lost elements (E94).
WANTS_JSON_OBJECT = ("mistralai/mistral-5-flash",)


def request_fields(provider: str, model_id: str) -> dict[str, Any]:
    """Everything a cloud model needs in its request besides the messages."""
    fields: dict[str, Any] = dict(thinking_fields(provider, model_id))
    if provider == "nanogpt" and model_id in WANTS_JSON_OBJECT:
        fields["response_format"] = {"type": "json_object"}
    return fields


def response_usage(resp: Any) -> dict[str, Any]:
    """Token counts (and OpenRouter's cost in USD, when reported) from a chat completion."""
    usage = resp.get("usage") if isinstance(resp, dict) else None
    if not isinstance(usage, dict):
        return {}
    out = {k: usage[k] for k in ("prompt_tokens", "completion_tokens", "total_tokens", "cost") if k in usage}
    thought = usage.get("reasoning_tokens") or (usage.get("completion_tokens_details") or {}).get("reasoning_tokens")
    if thought:
        out["reasoning_tokens"] = thought
    return out
