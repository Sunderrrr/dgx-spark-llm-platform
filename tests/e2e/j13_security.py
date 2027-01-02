#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""Journey « security » — closed holes, checked from the outside.

From the outside (the portal hostname goes through Cloudflare; the API hostname
is served directly by Traefik):
  - /metrics is NOT served publicly (an explicit refusal, not a 200);
  - /internal/authcheck (Traefik's forwardAuth) is NOT reachable from outside
    the proxy's network — neither on the web domain nor on the API domain;
  - security.txt (RFC 9116) is published, current and carries a contact;
  - a state-changing POST without a CSRF token is refused (the protected-route
    sweep read the Flask source and went with the Flask backend);
  - the session cookies carry Secure, HttpOnly and SameSite.
"""
import datetime
import sys

import common as c

NAME = "security"
TIME_LIMIT_S = 120

EXPECTED_REFUSALS = (401, 403, 404)



def main() -> int:
    p = c.Journey(NAME)
    c.time_limit(TIME_LIMIT_S)

    # ── 1. /metrics: no public metrics ──────────────────────────────────────
    for domain in (c.BASE, c.API):
        status, _, body = c.http("GET", f"{domain}/metrics", timeout_s=20)
        if status is not None and 200 <= status < 300:
            p.fail(f"{domain}/metrics not served publicly",
                   f"a refusal {EXPECTED_REFUSALS} (403/401 expected)",
                   f"HTTP {status} — metrics are exposed publicly")
        if "prometheus" in body.lower() or "python_info" in body:
            p.fail(f"{domain}/metrics not served publicly",
                   "no metric in the response body",
                   f"Prometheus body received: {body[:120]!r}")
        if status not in EXPECTED_REFUSALS:
            p.fail(f"{domain}/metrics not served publicly",
                   f"an explicit refusal {EXPECTED_REFUSALS}",
                   f"HTTP {status} — ambiguous answer, the closure must be clear")
        p.ok(f"{domain}/metrics", f"refused (HTTP {status})")

    # ── 2. /internal/authcheck: out of reach from the outside ───────────────
    for domain in (c.BASE, c.API):
        status, _, body = c.http("GET", f"{domain}/internal/authcheck", timeout_s=20)
        if status == 200:
            p.fail(f"{domain}/internal/authcheck out of reach",
                   "nothing served on this path from the outside (404)",
                   f"HTTP 200 — the internal auth check answers from the outside: {body[:120]!r}")
        if body and body.strip() and body.strip() not in ("{}", "null"):
            # Even when refused, the answer must reveal nothing.
            if any(word in body for word in ("username", "is_admin", "session")):
                p.fail(f"{domain}/internal/authcheck out of reach",
                       "an empty answer, without identity data",
                       f"revealing body: {body[:120]!r}")
        if status not in EXPECTED_REFUSALS and status is not None:
            p.fail(f"{domain}/internal/authcheck out of reach",
                   f"a refusal {EXPECTED_REFUSALS}", f"HTTP {status}")
        p.ok(f"{domain}/internal/authcheck", f"HTTP {status} — not reachable from the outside")

    # ── 3. RFC 9116: a security contact, published, current and canonical ───
    # The static file it replaced had silently expired (2026-08-29).
    status, _, body = c.http("GET", f"{c.BASE}/.well-known/security.txt", timeout_s=20)
    text = str(body or "")
    if status != 200 or "Contact:" not in text or "Expires:" not in text:
        p.fail("security.txt published", "HTTP 200 with Contact and Expires",
               f"HTTP {status} — {text[:120]!r}")
    expires = text.split("Expires:", 1)[1].split()[0]
    if expires <= datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"):
        p.fail("security.txt current", "an Expires date in the future", expires)
    p.ok("security.txt", f"contact published, expires {expires}")

    # ── 4. Session cookies: Secure, HttpOnly, SameSite ──────────────────────
    with c.start_playwright() as pw:
        browser, ctx = c.new_context(pw)
        try:
            page = ctx.new_page()
            c.login(page, p)
            cookies = [k for k in ctx.cookies() if k.get("name") in ("session", "dgx_session")
                       or "session" in k.get("name", "").lower()]
            if not cookies:
                p.fail("session cookie flags", "a session cookie after sign-in", "none found")
            weak = [f"{k['name']} (secure={k.get('secure')}, httpOnly={k.get('httpOnly')}, "
                    f"sameSite={k.get('sameSite')})" for k in cookies
                    if not k.get("secure") or not k.get("httpOnly")
                    or k.get("sameSite") not in ("Lax", "Strict")]
            if weak:
                p.fail("session cookie flags", "Secure + HttpOnly + SameSite=Lax|Strict",
                       ", ".join(weak))
            p.ok("session cookie flags", ", ".join(k["name"] for k in cookies)
                 + " — Secure, HttpOnly, SameSite")

            # ── 5. A state-changing POST WITHOUT the CSRF token is refused ──
            # The docstring above promised this and the body never did it: the
            # claim went with the Flask backend and nothing replaced it. Two
            # entry points, both real handlers, both behind the admin guard —
            # a POST that forgets the token must NOT change anything.
            # The token the API hands out: the positive control for the two
            # refusals above. Without it, a journey that refuses everything would
            # still look green.
            token = None
            r = ctx.request.get(c.BASE + "/api/csrf", max_redirects=0)
            if r.status == 200:
                try:
                    token = (r.json() or {}).get("token")
                except Exception:  # noqa: BLE001 - a body that is not JSON is no token
                    token = None
            for path in ("/admin/announce", "/settings/appearance"):
                # No redirect following: an unauthenticated POST is answered by
                # the login redirect first, and following it would show a 200 and
                # hide what the handler did.
                r = ctx.request.post(
                    c.BASE + path,
                    form={"title": "e2e-csrf-probe", "theme": "dark"},
                    headers={"Origin": c.BASE},
                    max_redirects=0,
                )
                # 400 is the portal's CSRF refusal (Flask-compatible page), 401/403
                # are the auth refusals: all three mean the write did not happen.
                # A 2xx would mean it did.
                if r.status in (400, 401, 403):
                    p.ok(f"CSRF refused on {path}", f"HTTP {r.status} without a token")
                else:
                    p.fail(f"CSRF refused on {path}",
                           "HTTP 400/401/403 without a CSRF token",
                           f"HTTP {r.status} — a state-changing POST went through")
            if token:
                r = ctx.request.post(
                    c.BASE + "/settings/appearance",
                    form={"theme": "dark", "csrf_token": token},
                    headers={"Origin": c.BASE},
                    max_redirects=0,
                )
                if r.status in (200, 204, 302, 303):
                    p.ok("CSRF accepted WITH the token", f"HTTP {r.status} — the control passes")
                else:
                    p.fail("CSRF accepted WITH the token",
                           "a 2xx/3xx when the token is supplied",
                           f"HTTP {r.status} — the platform may refuse every write")
            else:
                p.fail("CSRF token issued", "GET /api/csrf returns a token",
                       f"HTTP {r.status} without a usable token")
        finally:
            browser.close()

    p.done()
    return 0


if __name__ == "__main__":
    try:
        code = main()
    except BaseException as e:  # noqa: BLE001 — a failure must speak, not propagate
        code = c.journey_failed(NAME, e)
    sys.exit(code)
