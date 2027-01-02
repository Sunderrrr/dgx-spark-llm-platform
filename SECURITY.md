# Security — DGX platform

Security posture of the platform: what it trusts, what it enforces, and
what it knowingly accepts. Audience is operators and auditors. It is meant to be
read on its own, without the [README](README.md).

One sentence of context: the platform runs on a **single NVIDIA DGX Spark** (GB10,
128 GB unified memory, aarch64). One box, multi-user, production. There is no
second machine to fall back on, and every sidecar shares the same memory pool —
which is why several controls below are about *resource* abuse, not just access.

- [1. Threat model and trust boundaries](#1-threat-model-and-trust-boundaries)
- [2. Controls in place](#2-controls-in-place)
- [3. Accepted risks](#3-accepted-risks)
- [4. Reporting a vulnerability](#4-reporting-a-vulnerability)

---

## 1. Threat model and trust boundaries

### The request path

```
portal host:  client → Cloudflare → Traefik → dgx-portal-frontend (:3000) → portal-rs (Rust)
API host:     client → (direct HTTPS) → Traefik → LiteLLM (:4001) → Postgres
                                          │
                  Traefik ─ forwardAuth ──┴→ /internal/authcheck (portal-rs :5100)
                  portal-rs ─→ vllm-runner (:8001) → engine (:8000) ; sidecars (OCR, voice, ASR, image, web search)
                  portal-rs ─→ LiteLLM (:4001) → engine (:8000)
```

TLS terminates at Cloudflare for the portal hostname and at Traefik for the API
hostname (the API is served directly by the origin, without Cloudflare). Everything
behind the edge is plain HTTP on docker networks. `portal-rs` is published **only
on loopback** (`127.0.0.1:5100`, for the host healthcheck/probes) — it is not
reachable over LAN/VPN; the Next.js frontend is the portal's web entry and talks
to the portal over the internal network. LiteLLM listens on `:4001` inside the
stack, is published on loopback by default, and is opened on the VPN by the
separate perimeter rule when the operator sets `DGX_LITELLM_PUBLISH`; the host
firewall and Traefik enforce the rest.

### Who is trusted with what

| Boundary | Trusted for | Not trusted for |
|---|---|---|
| Anonymous internet | nothing | — |
| Authenticated user (LDAP / SSO / local) | their own keys, budget, conversations, media jobs | anything scoped to another account, any admin action |
| API key holder | inference within the account budget | portal routes, admin routes |
| **Admin** (the deployment's admin group) | model lifecycle, sidecar lifecycle, accounts, quotas, maintenance | — (see [accepted risks](#3-accepted-risks)) |
| `vllm-runner` (host daemon) | spawning vLLM, scoped `sudo` on sidecar wrappers | arbitrary host commands, docker socket |
| Third-party model code (OCR, HF repos) | nothing | — it is treated as hostile |

### The multi-homing question

`portal-rs` is deliberately attached to **every** sidecar network — it is the
only component that talks to all of them. That makes it the one process whose
compromise matters most: it holds `LITELLM_MASTER_KEY`, and `RUNNER_TOKEN` in its environment, and the LDAP service-account password, the SSO
client secret and the SMTP password in its database (set from Admin → Config).

The sidecars themselves are **not** multi-homed: each sits on its own network
and can reach neither LiteLLM, nor Postgres, nor Traefik — nor each other, with
one deliberate exception: `searxng` and `crawl4ai` share `web_net` (the portal
mediates between them, but at L3 either can open connections to the other).

---

## 2. Controls in place

### 2.1 Model launching — a strict allowlist, not a denylist

`vllm-runner-rs/src/validate.rs` validates every flag of `vllm_args` against a closed
allowlist per engine (`vllm`, `llamacpp`, `ds4`, OCR). Anything not on the list
is refused. The exclusions are deliberate, and each is commented in the source:

| Blocked | Why |
|---|---|
| `--trust-remote-code` | executes arbitrary Python from the HF repo (blocked for chat, see [OCR](#31-ocr-executes-third-party-code-by-design)) |
| `--download-dir`, `--chat-template`, `--tokenizer` | arbitrary file read, and Jinja2 template injection through the chat template |
| `--model`, `--host`, `--port`, `--api-key` | forced by the runner<br>overriding them would move or expose the endpoint |

The daemon runs **non-root** (`vllmrunner`) and compares its Bearer token in
constant time (`runner_rs::token_ok`). Its own port (`:8001`), the served engine
(`:8000`), the decision engine (`:8002`) and ComfyUI (`:8188`) are restricted by
`systemd/vllm-restrict.service` and the `DGX-PERIMETER` raw table. **Verified
2026-12-23: the unit is active and enabled**, and `DGX-PERIMETER` drops those
ports on `wt0` (plus `:4001` for every non-`wt0` ingress). A workstation can no
longer reach the raw engine over the LAN/VPN; `:8188` is not listening while
ComfyUI is stopped.
Spawned engines inherit an **explicit minimal environment** (PATH, HOME,
HF_HOME, PYTHONUNBUFFERED, two vLLM perf knobs) instead of `**os.environ`, so the
root environment's secrets never reach the model process, `/logs` or `/stream`.
`HF_TOKEN` is passed through only when set.

### 2.2 Sidecar control — no docker socket in the path we control

Sidecar lifecycle goes through narrowly scoped `sudo` rules
(`/etc/sudoers.d/vllmrunner-*`) pointing at
**root-owned wrapper scripts** that fix the image, network, mounts, hardening
flags. The admin only ever controls the trailing arguments, revalidated
host-side.

For the **voice** sidecar there is no free-form argv at all: the single variable
(`repo_id`) is checked against a closed allowlist in both `vllm-runner-rs/src/validate.rs` and the
script. The **image** sidecar is the same shape: its per-model steps/guidance
come from the `image_configs` row and travel as fixed arguments to the wrapper
(`image-recreate.sh`). The **ASR** sidecar (dictation) is the same
shape again: its model id must match a closed `case` list in `asr-recreate.sh`
(`whisper-large-v3-turbo`, `-large-v3`, `-medium`, `-small`), and the dictation
route runs on that one shared ASR model — no LiteLLM key, so it is rate-limited
like the other GPU-heavy routes instead of budget-capped.

**`docker.sock` is NOT mounted nowhere on this host — this section said it was,
which was false, and the error is instructive: the claim was about *our* stack
while the machine also runs containers started outside it.** Two third-party
administration agents, both started outside `docker-compose.yml`, mount it
(verified 2026-10-02 with `docker inspect`):

- **A Docker control-plane agent** used to drive the runner. It *does* mount
  `/var/run/docker.sock` (plus host configuration and home directories) —
  deliberate, not a sidecar, and scoped down two ways: its HTTP API is reachable
  on the LAN/overlay but firewalled to exactly two admin hosts, and it requires a
  bearer token. It is **not currently running**.
- **A second, generic container-management agent**, created **2026-09-26** after
  the previous audit, by `docker run` (absent from `docker-compose.yml`, from this
  document and from the accepted-risk note). It mounts `/var/run/docker.sock:rw`
  **and** a host configuration directory read-write, runs as **root** (`uid 0`)
  with no `cap_drop` and no `no-new-privileges`. That directory holds the Traefik
  PKI (the ACME state file, `0600`) and the dynamic routing config: the container
  can therefore reach host root *and* rewrite TLS material and routing. Nothing
  in the stack needs it. See §3.3 — it is the one open item here that is
  an operator decision, not a code fix.

A compromise of either is host-root equivalent, so their tokens stay protected
secrets and their mount lists stay minimal (see §3.2).

### 2.3 Network isolation

Each sidecar has its own docker network (`ocr_net`, `voice_net`, `asr_net`,
`image_net`, `web_net`), shared only with `portal-rs`. Third-party
model code therefore has no L3 route to LiteLLM, Postgres or Traefik.

Two host-level rules complete this, because a docker network does not isolate
the *host*:

- `dgx-web-restrict.service` drops every new connection from `web_net` to the
  host. Before it, the host's SSH port accepted connections from the crawler.
- `dgx-ocr-restrict.service` prevents the OCR container from opening a
  connection to the portal. It uses **ebtables**, not iptables: `br_netfilter` is
  not loaded, so traffic between two containers on the same bridge never
  traverses iptables. Only the portal's listening port is dropped — the filter is
  stateless, and blocking everything would kill the responses of the legitimate
  portal → OCR flow.
  **Caveat (checked 2026-09-13): the filter is not armed right now.** The rule is
  keyed to the OCR container's current address on `ocr_net` and is (re)armed by
  `ocr-recreate.sh` at each OCR launch, while the boot-time service is a silent
  no-op when the container is absent — and an exited container leaves the ebtables
  table empty, as today (OCR down for the last 10 days, all chains empty). While
  the sidecar is down nothing can reach the portal from it anyway, but between
  launches the OCR → portal path is *not* filtered. Documented, not repaired:
  whether re-arming belongs in the service itself or stays launch-scoped is the
  operator's call, to settle at the next OCR launch.

Published ports can be filtered by source in `DOCKER-USER` by
`dgx-docker-restrict.service`. The allowed sources are site configuration,
kept out of the repository in `/etc/default/dgx-firewall` (template:
`systemd/dgx-firewall.example`). The port to list is the CONTAINER port
(`3000` for the web UI published as `5000→3000`): DOCKER-USER sees traffic
after DNAT, so a rule on `5000` would match nothing. **LiteLLM is published on
loopback only by default** (`DGX_LITELLM_PUBLISH`). Public access goes through
`DGX_API`, which keeps the maintenance gate in the path.

`GET /metrics` (Prometheus text: CPU, RAM, GPU, temperature, model online) is
for a LAN/Netbird scrape and is **refused with a 403 as soon as the request
carries `Cf-Connecting-Ip`**, i.e. whenever it came through the public edge —
Cloudflare sets that header on every request that traverses it, while a local
scrape arrives without it. This matters because the frontend's catch-all rewrite
(the catch-all `/:path*` that pointed at `dgx-portal:5000`, since removed) made every Flask route reachable from
`dgx.example.org`, including this one.

### 2.4 Session and request integrity

- Cookies: `HttpOnly` + `SameSite=Lax` + `Secure` behind TLS.
- CSRF token per session, compared in constant time (`auth::constant_time_eq`; an
  exotic token yields a rejection, not a 500). The **session id is regenerated at every
  login**. The CSRF token is deliberately **carried over** (it lives in a signed,
  HttpOnly cookie and is reused so that a session opened by SSO does not break
  every POST of the browser that already holds the old one). This paragraph said
  "session and CSRF token are
  regenerated at login" until 2026-10-02. Only the session is.
- Brute-force lockout persisted in SQLite — one Rust portal process, so every
  request sees the same counters, and they survive a redeploy. Two classic
  bypasses closed at once.
- `Cf-Connecting-Ip` is validated as a real IP address before being used as the
  lockout key, so the counter cannot be poisoned with arbitrary values.
- Per-request nonce CSP on `script-src` (`dgx-portal-frontend/proxy.ts`), plus
  `nosniff`, `X-Frame-Options: DENY` and `Referrer-Policy`.
- **No route-guard test survives the Flask removal.** `RouteGuardTest` walked
  Flask's URL map; it went away with Flask. Today's coverage is behavioural:
  the `security` journey refuses anonymous access to `/metrics`,
  `/internal/authcheck` and CSRF-less POSTs, and `validate.sh`'s page sweep
  signs in as the demo account. A new route must therefore be audited by hand
  or covered by a journey — do not assume an automatic guard check.
- **A session is re-checked against the account on every guarded request**
  (`auth.account_state`, 2026-09-13). The signed cookie only ever carried a name
  and a role copied at sign-in, so before this, deleting, disabling, blocking or
  demoting an account had **no effect until the cookie expired** (12 h): a
  departed user kept portal access, and a demoted admin kept admin rights. A
  stale session is now dropped on its next request and the event is written to
  the audit log. The role is authoritative for a local account (the portal owns
  `local_users`) and follows the last recorded directory login for LDAP/SSO.
  the code deliberately never *infers* a revocation from an absent record,
  because a missing row is not evidence that an account is gone.
- **Blocking an account works whatever its authentication source**
  (`blocked_users`). Local accounts have `enabled`. LDAP/SSO accounts have no
  local row at all, so the only previous option was revoking their sessions —
  which they simply re-established by logging in again. The refusal is evaluated
  *after* the credentials are verified, so a blocked account cannot be used to
  enumerate accounts, and it is also enforced in the WebAuthn second step: a
  passkey proves identity, it does not grant authorisation.
- **Deleting an account revokes its API access, not just its row.** Deleting a
  local user used to run one `DELETE` on `local_users`. The account's LiteLLM
  keys stayed valid (LiteLLM validates them itself, the portal is not in the API
  path) and its browser session survived up to 12 h. Deletion now revokes the
  sessions, revokes every key, deletes the LiteLLM user envelope and purges the
  personal data (memory, conversations, share links, preferences, passkeys),
  requires an explicit `confirm=DELETE`, refuses self-deletion and refuses to
  remove the last local administrator. If LiteLLM is unreachable the deletion
  still completes (a stuck account is worse), but the response and the audit
  entry name the keys that could **not** be revoked: a silent security failure
  was the defect being fixed. `audit_log` itself is retained on purpose. An
  LDAP/SSO account has no local row at all, so that route cannot reach it:
  `POST /admin/users/<username>/purge` erases its data (memories, conversations,
  share links, preferences, keys) without touching its access — for those
  accounts blocking is the offboarding control, and the interface states the
  difference rather than leaving it to be discovered.
- **Sessions carry their origin.** Each `user_sessions` row records the creation
  time, IP and user-agent, and an account can list and revoke its own sessions
  from Settings → Security (`/api/account/sessions*`) — a stolen cookie is
  otherwise indistinguishable from a legitimate one. The session id is never
  returned in full: only a 12-character fingerprint, and revocation is scoped in
  SQL to the calling account, so guessing another user's identifier cannot close
  their session.
- **Local passwords have a policy** (`local_users.password_policy_error`): 8
  characters minimum, the most common passwords refused, the login name refused
  inside the password, and low-diversity strings refused. No forced rotation and
  no character-class requirement — they push users towards predictable passwords
  without adding entropy. Changing a password (self-service, or by an admin)
  closes every **other** session of that account, which is the point of changing
  it after a compromise. A failure of the current-password check is logged, since
  a burst of those on a live session is a signal, not a typo.

### 2.5 Input validation

- `MAX_CONTENT_LENGTH` (16 MB) is enforced **before** multipart parsing, so an
  unauthenticated POST cannot stream gigabytes to disk ahead of the auth checks.
- LDAP: `escape_rdn` + `escape_filter_chars` + a username regex. Empty-password
  binds are rejected (some directories treat them as successful "unauthenticated"
  binds).
- Audio sidecars read the **header before decoding** (`sf.info()`), bounding
  duration, sample rate and channel count. A small deliberately built FLAC can
  otherwise decompress into tens of gigabytes — on a shared unified-memory pool that takes
  down the whole box, not just the sidecar.
- Web search resolves every URL and checks it is public **before** the crawler
  sees it (`websearch.public_url`). The network cannot do this on its own: a
  hostile page can redirect anywhere.
- The playground's HTML preview renders model-generated markup in an iframe
  `sandbox`ed **without** `allow-same-origin` (`playground/page.tsx`), so the
  frame's origin stays opaque: generated scripts can neither read session cookies
  nor call the API with the user's rights. No CSP is layered on top — that
  attribute is the control, and adding `allow-same-origin` would void it.

### 2.6 Resource abuse

GPU-heavy routes do not go through a LiteLLM key, so token budgets do not cap
them. A per-account sliding window does, in separate buckets: `rl-media`
(video / OCR / voice / image), `rl-support` and `rl-playground`.

The Support assistant, however, *does* bill the account: it calls LiteLLM with
the **user's own key**, not the master key, so token budgets do apply to it and
its usage appears in `SpendLogs` like the playground's. A wrong password during
a security-settings re-verification (`/api/security/remove`,
`/api/security/toggle`) feeds the **same** `login_attempts` counter as `/login`
(`user:<name>`), so an attacker holding a stolen session cannot brute-force the
account password at network speed from the settings page, and the lockout is
shared in both directions.

The assistant's **sensitive actions are confirmed out of band.** Revoking an API
key or starting/stopping the model on the shared GPU used to rely on a prompt
instruction ("always ask the user first"), which is not a control — a model could
call the tool on its own. The chat loop now refuses to execute them: it records a
pending action and the interface renders a Confirmer/Annuler button, with
`/support/confirm` as the only execution path. The token is opaque, bound to the
account, single-use (a conditional `UPDATE ... WHERE status='pending'` decides
which of two concurrent clicks wins) and expires after 10 minutes. Critically it is
**never placed in the model's context**, so an indirect prompt injection (an MCP
result, a crawled page, a skill's text) cannot replay it. The pre-existing rule
still stands on top: once third-party tool output has entered a turn, the guarded
tools are refused for the rest of that turn.

Two residual facts about the feedback channel: `support_feedback` has **no
retention** (rows accumulate until someone prunes them), and its only visibility
is the admin-only aggregate `GET /admin/support/feedback` (per-user counts plus
the last 50 entries), so a 👎 comment must be treated as operator-readable data,
not as a private message.

### 2.7 Maintenance mode

A database flag, enforced twice. Inside the portal, chat and media routes check
it and let admins through. For the public API, a Traefik `forwardAuth`
middleware calls `/internal/authcheck` on every request: an immediate 200 when
maintenance is off (no lookup, no cost), and when it is on, only API keys
resolving to an admin account pass — everyone else gets a 503 before the request
reaches LiteLLM.

### 2.8 Container hardening

Sidecars run with `--cap-drop ALL --no-new-privileges`, non-root where the
upstream image allows it, models mounted read-only. `portal-rs` and
`dgx-portal-frontend` are non-root with dropped capabilities. Base images are
digest-pinned.

The frontend's own dependency tree is kept at its patched versions rather than
its original ones: `next` 16.3.5 (16.3.0 carried the AVIF-decoding RCE
advisories), `sharp` 0.35.4 and `js-yaml` 4.3.2 — `npm audit` reports **0
vulnerabilities** (2026-09-13). Those three were proven unreachable in this
deployment anyway (remote image URLs are rejected, local ones are replayed
in-process without visitor cookies, and every file route is `@login_required`.
output is negotiated as `image/webp`), but the upgrade removes the question.

> **Never set `--memory` on a sidecar.** On unified memory a container memory cap
> also caps GPU memory and breaks CUDA loading. This is an availability control
> that looks like a hardening one, and it must not be "fixed".

One host path is mounted into `portal-rs` **read-only**: `/var/lib/dgx-monitor`,
the host monitor's state file, which holds current incidents and the backup figures
the Admin card displays. The backup directory itself (`/var/backups/dgx`, `0700
root`, dumps `0600`) is deliberately **not** mounted, and the monitor (which runs as
root) copies only the file name, age and count into its world-readable state. So the
container can report *that* a backup exists and how old it is without ever being able
to read one. If the mount is missing the API answers `readable: false`, which the
interface renders as "unreadable" — never as "fine".

### 2.9 Admin actions report what actually happened

Every admin action answers JSON (`{ok, error?, warning?}`) with an honest status
code: 400 refusal, 404 unknown, 409 `needs_confirm` or "last administrator", 503
upstream unreachable, 507 memory guard, 403 forbidden. This replaced
`flash(...)` + `redirect(...)`, whose flashed message no template rendered and
whose HTML body made the Next.js client's `res.json()` throw — the `catch` then
treated the failure as a success, so a refused model stop or an unapplied quota
could be shown as done. A `warning` accompanies a partial success (catalogue
updated, LiteLLM deregistration failed) and is never used in place of an error.

An **uncertain** outcome is reported as such: when the runner does not answer
within its timeout, the response is `202` with `incertain: true` and *no*
infrastructure alert, because an alert would invite a retry that kills a model
still loading. Related availability control: the portal refuses to leave itself
without a local administrator (self-demotion/self-disable, and removal of the last
active local admin or of the group carrying its rights). The role is re-read on
every request, so that loss would be immediate and unrecoverable from the UI.

---

## 3. Accepted risks

These are choices, not oversights.

### 3.1 OCR executes third-party code by design

The OCR container is the only place where `--trust-remote-code` is allowed: the
OCR models that need it genuinely require it. It is therefore the one surface
running arbitrary Python from a Hugging Face repository.

Mitigations: only an admin can point the catalogue at a repo. The container is
alone on `ocr_net`. It has a dedicated HF cache isolated from the runner's.
`cap-drop ALL` and `no-new-privileges` apply. `dgx-ocr-restrict.service`
prevents it from opening a connection to the portal.

Residual risk: it still shares a network *segment* with the portal, and the
portal holds the master credentials. The 2026-09-13 route-map audit (153 routes,
11 unauthenticated, none returning account or conversation data) belongs to the
Flask backend; after the Rust migration there is **no automatic route-guard
test** — the `security` journey and the page sweep cover the public refusals,
and new routes must be reviewed by hand (see [§2.4](#24-session-and-request-integrity)).
The control above exists for the day an unguarded route returns real data.

### 3.2 "Admin-only means safe"

Several controls reduce to "only an admin can do this". Since the runner holds
scoped `sudo`, a compromised admin account is effectively host compromise. This
is normal for a platform of this shape, but it means the number of admin
accounts is a security parameter — keep it small.

### 3.3 Known open items

- **LiteLLM logs API keys in clear.** The portal used to call
  `GET /key/info?key=sk-…`, and LiteLLM's access log records the full URL, so
  `docker logs litellm` exposed usable keys. The portal side is fixed — it now
  reads LiteLLM's database directly, keyed by the SHA-256 of the key, and no key
  ever travels in a URL, so there is no ongoing leak. LiteLLM's uvicorn access
  log is baked into the digest-pinned image and has no config/env switch, so
  it is *not* silenced (doing so would mean forgoing digest-pinning). The
  residual risk is only keys that already hit the log — rotate them. The
  portal never puts a key in a URL again.
- **HSTS: in place on the portal and the API (portal re-checked 2026-12-23;
  API verified 2026-12-29).** `dgx.example.org` answers
  `strict-transport-security: max-age=31536000; includeSubDomains` (the portal
  sets 63072000 in `proxy.ts`, but Cloudflare's HSTS setting currently rewrites
  it to 31536000). `api.example.org` is served directly, so the Cloudflare zone
  toggle cannot cover it; it now answers the same header from LiteLLM's
  security-headers middleware (`LITELLM_ENABLE_HSTS=true` in compose), which
  survives edge syncs. The optional Referrer-Policy/Permissions-Policy and the
  path restrictions are added by the host-local `api-headers`/`api-ops` Traefik
  middleware (see the next item).
- **API edge rules vs the Traefik configuration agent.** `/opt/traefik/dynamic/routes.yml`
  is rewritten by `traefik-manager-agent`, so hand edits there are not durable.
  The `api-ops`, `ipallowlist-private` and `api-headers` definitions applied on
  2026-12-29 (backup `routes.yml.avant-hardening-*`) must be ported to Traefik
  Manager's source, otherwise its next push drops the path restrictions and the
  two extra headers. LiteLLM's HSTS, CSP `frame-ancestors`, `X-Frame-Options`
  and `nosniff` are in-process and survive that sync.
- **Two third-party administration containers run from a floating `:latest`
  tag.** Neither is started from `docker-compose.yml` (both are `docker run`,
  `unless-stopped`), so no declarative file pins them. One is a generic
  container-management agent, the other an external Traefik configuration agent.
  A `:latest` tag only moves when someone pulls, so the exposure is not a silent
  auto-update but an unpinned rebuild: pinning means recreating both containers
  by digest, which for the Traefik config agent is a worse trade than the risk
  it removes. Revisit at the next maintenance window.
- **The account-lifecycle gaps, closed on 2026-09-13.** Reviewing user management
  turned up four holes that had been there from the start, all of the same shape —
  a security-relevant action that only *looked* complete: deleting an account left
  its API keys valid and its session alive. An LDAP/SSO account could not be
  blocked at all. Demoting an admin took effect only at cookie expiry. A quota
  that failed to reach LiteLLM was swallowed silently, leaving an uncapped account
  reported as created. §2.4 describes what replaced each. What remains open by
  choice: the lockout stays a fixed 15-minute window on both the IP and the
  account key rather than growing with repeats — a progressive lockout would let
  anyone extend a known account's outage, so the active lockout is surfaced to the
  admin instead.
- **The historical monolith.** `dgx-portal/app.py` (removed in `8ac2109`; pre-rewrite history) was a single 7 200-line file
  holding auth, budgets, admin, media proxying, which made it hard to
  guarantee no route had lost a guard. It was then a wiring facade over a shared
  core and route blueprints. The Rust backend now plays that role (see [architecture → Repository layout](docs/architecture.md#repository-layout));
  the Flask route-guard test did not survive, so the invariant is kept by the
  security journey and manual review rather than by a test.

### 3.4 Audit of 2026-10-02 — fixed, and what is left to decide

A full audit (portal code, runner, sidecars, images, host, live system) produced
the fixes below. They live in the repository, so they take effect on redeploy.
the "to decide" items need operator action and are listed so they do not get
lost.

**Fixed in the portal.** Blocking *or* disabling an account now revokes its API
keys (LiteLLM validates keys itself: one survived offboarding). The quota cap now
has a HIGH bound on *all* routes — accounts, groups and global settings included
(the 6.7e12 typo was rejected only on approvals). Changing an account's **group**
goes through the "last local admin" guard, and a **blocked** account no longer
counts as a fallback administrator. The password re-check in
`/api/account/password` goes through the lock shared with `/login` (it was the
only site without a counter, so testable at network speed). Passkey `DELETE` is
scoped per account (it could carry off another account's key and lock its 2FA).
the SSO fallback to the email address is refused when the IdP declares
`email_verified: false`. Write bounds on `reason`/`model_id` and on memory
import. `lire_pages` now opens only URLs actually returned by a search from the
same turn (exfiltration channel closed). Rate limiter made atomic.
Decompression-bomb guard on images. Video files actually deleted (the table was
purged, not the disk).

**Fixed in the declarative infrastructure.** Docker log rotation on the six
compose services, `.dockerignore` for the portal image, `dgx-web-restrict`
gains a **FORWARD** `DROP` (it only filtered `INPUT`, while the crawler's blind
SSRF goes through forwarding to the LAN).

**Fixed in `vllm-runner`, inert until its next legitimate restart** — which kills
the served model: do not restart it for this. The command is built *before* the
current model is stopped (an invalid relaunch no longer leaves the platform
without a model), an empty or too-short `RUNNER_TOKEN` is refused at startup (an
empty token equalled a request with no header), shape check on the `hf_model_id`
of `/ocr/launch`, `..` refused in absolute paths.

**To decide (operator action, outside the repository):**

1. **A third-party administration agent** — see §2.2: Docker socket **and** a
   host configuration directory writable, `:latest` image, root container outside
   compose. Removing it (or pinning and constraining it) is the heaviest point of
   the audit.
2. ~~**`vllm-restrict` is active but ineffective.**~~ **Resolved 2026-12-23.**
   The unit is active and enabled, and the `DGX-PERIMETER` raw table drops
   `8000/8001/8002/8188` on `wt0`. The historical netbird `INPUT` accept no
   longer exposes the raw engine over the VPN.
3. **Cleartext LDAP** (port 389, no TLS) for portal authentication, combined with
   `sudoers` `NOPASSWD: ALL` rules for administration accounts and groups: the
   directory (or the link) grants root without a password.
4. **No default log rotation on the daemon** (`/etc/docker/daemon.json` absent):
   the compose services are covered, and the sidecar wrappers now pass
   `--log-opt max-size=20m --log-opt max-file=3..5`; any new `docker run`
   invocation must set its own cap. Traefik uses 5 × 100 MB.
5. **The Traefik access log writes the query strings** (an API key observed in
   clear), and the Traefik dashboard shares a single apr1 basicAuth across the
   whole Netbird plane.
6. **`install.sh` runs `get.docker.com` without signature verification.**
7. **No automatic security updates** (`unattended-upgrades` absent, machine up to
   date on 2026-10-02).

---

### 3.5 Pen test of 2026-10-06 — three audits, two HIGH closed

A full white-box + black-box pass in three parallel tracks. Authentication,
sessions, access control. Injection and unsafe input handling. SSRF,
network exposure, secrets, supply chain. **No critical finding.** The core
was already solid — global CSRF with constant-time comparison, scrypt with a
dummy-hash timing equalizer, revocable session ids, parameterized SQL
everywhere, no Jinja. Subprocess calls are argv-only behind per-engine allowlists,
and per-account SQL scoping covers every route that carries an id (the Flask
`tests/test_cross_authorization.py` suite was removed with Flask; the security
journey and review cover the Rust routes).

**Closed the same day (v0.2.0):**

- **HIGH — ComfyUI was reachable by every container on the docker bridge,
  without authentication.** The engine executes workflow graphs as the runner
  user (who owns the HF token) and the relay installed that day exposed it to
  `litellm` (internet-reachable), postgres and the agents. The firewall now
  accepts 8188 from the portal only (verified: `litellm → 8188` refused), and
  the relay unit is the repository one (`BindsTo`/`PartOf` the on-demand
  sidecar, not enabled at boot).
- **HIGH — the relay unit had drifted** from the repository copy and was
  `enabled`, so every boot started ComfyUI (33 GB) and kept that surface open
  24/7. Reinstalled, disabled.
- `/internal/authcheck` (Traefik's forwardAuth) answers only to the proxy
  network and loopback: the 200/503 difference was a key-validity oracle for
  any peer sharing a network with the portal (the OCR sidecar runs third-party
  model code on one).
- The directory is now a DEMOTION CEILING for the admin role — an LDAP/SSO
  demotion takes effect immediately instead of surviving up to 12 h in an open
  session. It can take rights away, never grant them.
  *Withdrawn on 2026-10-11:* the per-request LDAP lookup cost a 3.6–5 s bind
  per account, per worker, per minute and stalled the first page load for up
  to 10 s. The role now comes from the last login only (SSO token group or
  directory entry). A directory demotion lands at the next login, and blocking
  the account in the portal cuts its sessions and API keys immediately.
- `_client_ip` takes the last `X-Forwarded-For` element (ours), not the
  client-controlled first one.
- The HTML preview sends `default-src 'none'` (a generated page could make the
  viewer's browser fetch arbitrary URLs).
- The math renderer no longer crashes on deliberately built markers
  (prompt-injectable, persisted). The Markdown export escapes HTML. Account purge no longer resets
  other accounts' brute-force counters (`_` is a LIKE wildcard). The video
  download no longer splices a ComfyUI-controlled filename into a header.
- `npm audit`: 0 vulnerability.

**Known, open:** the guards that keep a secret OUT of git are in place since the
same day — `pre-commit` hook (message, staged diff, forbidden filenames, and any
live `.env` value), the extended pre-push gate, and a CI `secrets` job. Two
secrets still need ROTATION by the operator (the Authentik → LiteLLM OAuth
client secret lived in a public commit message, and the SMTP mailbox identity
is in the git history — which was rewritten on 2026-12-23, though GitHub's old
PR refs may still serve pre-rewrite commits). Infrastructure items from this
list have since been closed: `/metrics` is refused publicly (403/401), the
IPv6 DOCKER-USER allowlists exist, and `litellm` runs as `65532:65532`.

## 4. Reporting a vulnerability

This is a personal, self-hosted deployment. There is no bug-bounty programme.
Open a GitHub issue for anything non-sensitive, and contact the repository owner
directly for anything that should not be public.
