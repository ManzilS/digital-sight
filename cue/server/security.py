"""Access control for Cue: who may reach it, how they prove it, and what the browser may do.

Cue drives the real mouse and keyboard through the hand, so anyone who can call its API can
use the computer. The rules here:

* Cue binds to 127.0.0.1 unless told otherwise. Binding anywhere else needs a PIN, and
  binding every interface (0.0.0.0 / ::) also needs ``CUE_ALLOW_ALL_INTERFACES=1``.
* Without a PIN, only loopback clients are served, whatever address Cue is bound to.
* A PIN is at least ``MIN_PIN_LENGTH`` characters. Unlocking gives a random session token in
  an HttpOnly cookie; the PIN itself is never stored in the browser.
* Failed unlocks are rate limited per client and in total, so a PIN cannot be guessed quickly.
* The Host header must be an IP literal, ``localhost``, or a name in ``CUE_ALLOWED_HOSTS``
  (stops DNS rebinding), and state-changing requests from another site's page are refused
  (stops cross-site request forgery).
"""

from __future__ import annotations

import ipaddress
import secrets
import threading
import time
from dataclasses import dataclass, field

MIN_PIN_LENGTH = 6
SESSION_TTL_S = 12 * 60 * 60
SESSION_COOKIE = "cue_session"

# Unlock throttling: after FREE_ATTEMPTS failures a client waits BASE_LOCKOUT_S, doubling
# with each further failure up to MAX_LOCKOUT_S. GLOBAL_MAX_FAILURES_PER_MIN caps guesses
# spread across many client addresses.
FREE_ATTEMPTS = 5
BASE_LOCKOUT_S = 30.0
MAX_LOCKOUT_S = 15 * 60.0
GLOBAL_MAX_FAILURES_PER_MIN = 30

SECURITY_HEADERS = {
    "X-Content-Type-Options": "nosniff",
    "X-Frame-Options": "DENY",
    "Referrer-Policy": "no-referrer",
    "Content-Security-Policy": "frame-ancestors 'none'",
    "Cross-Origin-Opener-Policy": "same-origin",
}


class ConfigError(ValueError):
    """Cue was asked to start in a configuration that would expose it."""


def split_host_port(authority: str) -> str:
    """Return the host part of a Host header / URL authority, without brackets or port."""
    a = (authority or "").strip()
    if a.startswith("["):
        end = a.find("]")
        return a[1:end] if end != -1 else ""
    if a.count(":") == 1:
        return a.rsplit(":", 1)[0]
    return a  # bare host, or a bare IPv6 address without brackets


def is_loopback_host(host: str) -> bool:
    h = (host or "").strip().strip("[]").lower()
    if h == "localhost" or h.endswith(".localhost"):
        return True
    try:
        return ipaddress.ip_address(h).is_loopback
    except ValueError:
        return False


def is_ip_literal(host: str) -> bool:
    try:
        ipaddress.ip_address((host or "").strip().strip("[]"))
        return True
    except ValueError:
        return False


def is_wildcard_host(host: str) -> bool:
    return (host or "").strip().strip("[]") in ("0.0.0.0", "::", "")


def validate_bind(host: str, pin: str | None, allow_all_interfaces: bool) -> None:
    """Raise ConfigError if binding ``host`` with this PIN would expose Cue."""
    if is_loopback_host(host):
        if pin is not None and len(pin) < MIN_PIN_LENGTH:
            raise ConfigError(f"CUE_PIN must be at least {MIN_PIN_LENGTH} characters.")
        return
    if not pin:
        raise ConfigError(
            f"Refusing to listen on {host!r} without a PIN: anyone who can reach that address "
            "could control this computer. Set CUE_PIN (or use start-cue.ps1, which makes one), "
            "or listen on 127.0.0.1."
        )
    if len(pin) < MIN_PIN_LENGTH:
        raise ConfigError(f"CUE_PIN must be at least {MIN_PIN_LENGTH} characters.")
    if is_wildcard_host(host) and not allow_all_interfaces:
        raise ConfigError(
            f"Refusing to listen on every interface ({host!r}): that includes Wi-Fi and LAN. "
            "Bind your Tailscale address instead (start-cue.ps1 -Listen tailscale), or set "
            "CUE_ALLOW_ALL_INTERFACES=1 if you really mean every network."
        )


def host_allowed(host_header: str, extra_hosts: frozenset[str]) -> bool:
    """DNS-rebinding guard: a page on attacker.example that rebinds to us still sends
    ``Host: attacker.example``. IP literals and localhost can't be rebound."""
    host = split_host_port(host_header).lower()
    if not host:
        return False
    return is_ip_literal(host) or is_loopback_host(host) or host in extra_hosts


def origin_allowed(origin: str | None, host_header: str) -> bool:
    """CSRF guard for state-changing requests: the Origin, when sent, must be this server
    (or both must be loopback, which covers the Vite dev proxy)."""
    if not origin:
        return True
    if origin == "null":
        return False
    o = origin.split("://", 1)[-1].split("/", 1)[0]
    if o.lower() == (host_header or "").lower():
        return True
    return is_loopback_host(split_host_port(o)) and is_loopback_host(split_host_port(host_header))


@dataclass
class _ClientFailures:
    count: int = 0
    locked_until: float = 0.0


@dataclass
class UnlockThrottle:
    """Counts failed unlocks per client and overall. Thread-safe."""

    clock: object = time.monotonic
    _clients: dict[str, _ClientFailures] = field(default_factory=dict)
    _global: list[float] = field(default_factory=list)
    _lock: threading.Lock = field(default_factory=threading.Lock)

    def _now(self) -> float:
        return self.clock()  # type: ignore[operator]

    def retry_after(self, client: str) -> float:
        """Seconds the client must wait before trying again (0 = may try now)."""
        now = self._now()
        with self._lock:
            self._global = [t for t in self._global if now - t < 60.0]
            wait = 0.0
            if len(self._global) >= GLOBAL_MAX_FAILURES_PER_MIN:
                wait = 60.0 - (now - self._global[0])
            st = self._clients.get(client)
            if st and st.locked_until > now:
                wait = max(wait, st.locked_until - now)
            return max(0.0, wait)

    def record_failure(self, client: str) -> None:
        now = self._now()
        with self._lock:
            self._global.append(now)
            st = self._clients.setdefault(client, _ClientFailures())
            st.count += 1
            if st.count >= FREE_ATTEMPTS:
                extra = st.count - FREE_ATTEMPTS
                st.locked_until = now + min(MAX_LOCKOUT_S, BASE_LOCKOUT_S * (2**extra))

    def record_success(self, client: str) -> None:
        with self._lock:
            self._clients.pop(client, None)


@dataclass
class SessionStore:
    """Random session tokens issued after a correct PIN. Thread-safe, in memory only, so
    restarting Cue signs everyone out."""

    ttl_s: float = SESSION_TTL_S
    clock: object = time.monotonic
    _tokens: dict[str, float] = field(default_factory=dict)
    _lock: threading.Lock = field(default_factory=threading.Lock)

    def issue(self) -> str:
        token = secrets.token_urlsafe(32)
        now = self.clock()  # type: ignore[operator]
        with self._lock:
            self._tokens = {t: exp for t, exp in self._tokens.items() if exp > now}
            self._tokens[token] = now + self.ttl_s
        return token

    def valid(self, token: str | None) -> bool:
        if not token:
            return False
        now = self.clock()  # type: ignore[operator]
        with self._lock:
            exp = self._tokens.get(token)
            if exp is None:
                return False
            if exp <= now:
                self._tokens.pop(token, None)
                return False
            return True

    def revoke(self, token: str | None) -> None:
        if token:
            with self._lock:
                self._tokens.pop(token, None)
