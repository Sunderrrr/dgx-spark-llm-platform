# Agent guide

The **tracked, enforceable** subset of the operating rules for AI agents working
in this repository. Read it before your first edit. It is short on purpose: it is
an index of obligations, not a manual.

**Why it exists.** The long form is `CLAUDE.md` at the repo root: **git-ignored**
(so invisible to a clone, a reviewer, CI) and **truncated when injected** into a
context — a recent session received 65 KB of 108 KB, and the cut part held the auth
rules, the admin contract and the i18n contract. The obligations therefore live
here; the measurements stay in `CLAUDE.md` and `docs/`. Where they disagree, this
file and the code win.

## 1 · How to work here

### The pull-request loop — the only door to `master`

`master` takes **no direct push**. One topic per pull request.

1. `git switch -c <topic>` → commit → push the **branch** → open the PR
   (`.github/PULL_REQUEST_TEMPLATE.md`).
2. **Wait for the reviewer.** Kody (the Kodus bot) reviews the PR on its own; do
   not merge before it has posted.
3. **Fix or answer.** Every finding gets a commit, or a reply on the thread saying
   why it does not apply. Silence is not an answer.
4. **Ask for the re-check** with a comment on the PR: `@kody review --force`.
5. **Merge** (squash) only when the re-check is clean **and** CI is green, then
   delete the branch.

A red CI or an unanswered comment blocks the merge, exactly like the local gate.
Full wording: [`CONTRIBUTING.md`](../CONTRIBUTING.md). What CI can and cannot run:
[ci](ci.md).

### Validation — after every change, no exception

```bash
./scripts/validate.sh                     # all four groups
VALIDATE_GROUPS=1 ./scripts/validate.sh   # the code half only (what CI also runs)
```

- **Group 1** is the code gates: **16 checks, `1.1`–`1.16`** (the script prints
  how many it actually ran). Group 2 probes the **deployed** service, group 3 runs
  **13 user journeys**, group 4 checks health and resources.
- Verdicts: green (exit 0), red (exit 1), **PARTIAL (exit 2)** — journeys were
  skipped because the box was serving users. Re-run when calm
  (`VALIDATE_BUSY_SECONDS=9999`).
- **Never merge on a red. Never call a skip a pass.**
- A model-dependent journey gets **one retry, accounted once**: a systematic break
  fails twice, a coin flip does not turn the run red. Safe at any moment (no
  restart, nothing destructive, demo account only); logs in
  `runtime/validation/<timestamp>/`. Details:
  [development](development.md#the-validation-pipeline--scriptsvalidatesh).

### The ten golden rules

Each one is a "never" with the file or command that backs it.

1. **Never stop, restart or reconfigure the served chat model** without explicit
   go-ahead — restarting `vllm-runner` kills it too (systemd's cgroup; it is not a
   zero-downtime operation). → `systemd/vllm-runner.service`,
   [operations](operations.md#launch-a-model)
2. **Never cap memory** (`--memory` on a container, `MemoryMax` on a unit): memory is
   unified, so a container cap also caps GPU memory and CUDA loading fails — and on
   the runner such a cap would be illusory.
   → [troubleshooting](troubleshooting.md#gb10-unified-memory)
3. **A secret never lands in git — commit messages included** (2026-10-06: an OAuth
   client secret was written into a commit message). If a hook fires:
   `git commit --amend` **and** rotate; purging history does not un-read it.
   → `scripts/pre-commit-check.sh`, `scripts/pre-push-check.sh`, CI `secrets`
4. **Nothing personal, nothing site-specific leaves the box** — not in a commit, a
   PR title or body, a screenshot or a log paste. No real name, mail, phone, domain,
   IP, hostname, token, database name, or path carrying a first name: the repo is
   public. Use `DGX_*`, `example.org`, `alice`/`bob`.
   → no gate can catch it, [`CONTRIBUTING.md`](../CONTRIBUTING.md)
5. **Never push or merge around a red gate**: no `--no-verify`, no "push anyway", no
   force-push to a shared branch. → the hooks and CI; honour them
6. **Do not edit `.env`** — git-ignored, hook-protected, holds live credentials.
   Hand the change to the operator. → `scripts/pre-commit-check.sh`
7. **Every admin and user action answers JSON with an honest status**:
   `{"ok":true}`, or `{"ok":false,"error":"…"}` with 400/403/404/409/507 and **503**
   when an upstream refuses. **Never 502 on a user-facing answer** (Cloudflare
   replaces its body). A runner timeout is a **202** with `uncertain: true` and **no
   infra alert** — the load may be under way.
   → [development](development.md#code-conventions), [api](api.md#request-contract-notes)
8. **The code is English**: identifiers, comments, docstrings, logs, test names,
   script output, commit messages. Only what a user *reads* is French: UI msgids,
   server sentences, prompts. → `scripts/check-english.py`,
   `scripts/check-server-i18n.py`, `scripts/check-i18n.py`
9. **One file, one domain**: a source file stays under **1200 lines**; new code goes
   into the module of its domain, never into the biggest file around.
   → `scripts/check-structure.py`
10. **The host perimeter is machine-local and not yours to change**: never re-add
    the removed geoblock / fail2ban / breidablik middlewares, never edit
    `/opt/traefik`, never publish the gateway or the runner.
    → [security](security.md#pen-test-and-perimeter-hardening-2026-10-06--2026-10-07)

### What will refuse you — machine-enforced

The group numbers are `validate.sh`'s. None of these is advisory.

- **1.1 Backend** — `cd portal-rs && cargo test --locked`: a red test.
- **1.2 Frontend** — `cd dgx-portal-frontend && npm test`: a red unit test (15 files, 137 tests).
- **1.3 Typing** — `npx tsc --noEmit`: a type error.
- **1.4 Lint** — `npx eslint . --max-warnings 0`: **any** warning (a deliberate one is an
  `eslint-disable-next-line` with its reason).
- **1.5 Server i18n** — `python3 scripts/check-server-i18n.py`: a French server sentence
  with no English in `lib/i18n/dict-server.ts`.
- **1.6 i18n** — `python3 scripts/check-i18n.py`: a `t("…")` with no English, a frozen locale.
- **1.7 Secrets** — `SECRETS_ONLY=1 SCAN_TREE=1 ./scripts/pre-push-check.sh < /dev/null`:
  a secret value or a forbidden filename in the tree.
- **1.8 At rest** — `./scripts/check-at-rest.sh`: an `api_keys` value, or one of the
  seven sealed settings, in clear.
- **1.9 Runner unit** — a grep in `validate.sh` on `systemd/vllm-runner.service`: a
  unit that loads the platform `.env`.
- **1.10–1.11 Static analysis** — `"$TOOLS/ruff" check .` (pinned venv, `scripts/check-tools.sh`)
  and `shellcheck -S warning` on tracked `*.sh`: a finding either tool reports.
- **1.12 Dependencies** — `python3 scripts/check-deps.py`: a high/critical advisory that **has a fix**.
- **1.13 Config** — `docker compose config -q`, `visudo -cf` on each `systemd/sudoers.d-*`.
- **1.14 English** — `python3 scripts/check-english.py`: French in comments, logs, identifiers.
- **1.15 Structure** — `python3 scripts/check-structure.py`: a source file over 1200 lines.
- **1.16 Callbacks** — `cd litellm && python3 -m unittest test_inflight_callback
  test_thinking_effort`: a proxy callback that would break every chat request.
- **2.1–2.2 Service** — `./scripts/smoke.sh`, and the runner binary must be executable
  by its own service user.
- **3.x Journeys** — `VALIDATE_GROUPS=3 ./scripts/validate.sh` runs the 13 Playwright
  journeys; each is also standalone under `tests/e2e/`.
- **4.x Health** — memory floor, model `running`, disk ceiling, backups reachable.

### What nobody can check — social

- **One topic per PR**, and a PR that touches `vllm-runner-rs/`, the units under
  `systemd/` or the model catalogue **says so in its body**: the change only takes
  effect at the next legitimate launch, and nobody triggers one to see a diff land.
- **Answer the reviewer.** "Does not apply" needs a reason on the thread.
- **Measure before asserting.** A memory, speed or rendering claim comes with the
  number and how it was obtained; several comments exist only to record a
  measurement that contradicts the obvious fix — do not "simplify" them away
  without re-measuring ([development](development.md#code-conventions)).
- **Do not benchmark, compile, run an uncapped build or trigger the `hardware`
  workflow while users are served** — the hardware workflow stops and restarts
  the served model, and the risk is the model, not your job.
- **Do not copy the operator-private accepted-risk inventory** (`.machine/`) into
  any public document.
- **Report honestly.** A green you did not run is a lie, and a skip is not a pass.

## 2 · How the system is shaped

One box, one GPU, production. Users reach a Next.js shell
(`dgx-portal-frontend`) through Cloudflare → Traefik; it talks to `portal-rs`, the
Rust backend that owns authentication (LDAP/OIDC/local, sessions, CSRF), keys,
budgets and every job. Per-user keys and token budgets are **LiteLLM**'s — an
OpenAI-compatible gateway with its own Postgres, reachable on loopback and the
docker network only. On the GPU, a systemd daemon (`vllm-runner`, Bearer token)
starts and stops **one** chat model at a time and auto-resumes it after a crash, a
service restart or a reboot; OCR, video, image, voice and dictation are **on-demand
sidecars**, each on its own network, absent from memory when idle. The portal reads
the gateway's in-flight SQLite **read-only**; the gateway mounts **only** its own
state directory, never all of `runtime/`. The portal's schema is created by SQL
migrations at startup. Request path, components and layout:
[architecture](architecture.md); runtime knobs that need no restart: Admin → Config
([configuration](configuration.md)). Frontend work has its own tracked agent rules:
[`dgx-portal-frontend/AGENTS.md`](../dgx-portal-frontend/AGENTS.md).

---

## 3 · Traps that cost real incidents

Each one is non-obvious and each one bit us on this box. The file named carries the
detail — read it before touching the area.

1. **The memory floor is checked BEFORE the model is stopped — keep that order.** A
   refused launch must not kill the served model (and `stop()` clears the auto-resume
   state, so a 409 used to leave no model *and* no resume).
   `vllm-runner-rs/src/service.rs`.
2. **Back-to-back launches fail with memory free.** The driver returns the previous
   CUDA pool with a delay while `MemAvailable` already reads high; wait on the
   number, not on `sleep`. `scripts/launch-catalog.sh`, `scripts/bench-llamacpp.py`.
3. **Prefill tuning stops at `--ubatch-size 1024`.** `--batch-size 4096
   --ubatch-size 2048` on a big pool drove `MemAvailable` to zero in two minutes —
   global OOM, the desktop with it. The floor cannot catch this: it is the launch's
   own compute buffer, which grows after the check. Every benchmark therefore runs
   under the watchdog in `scripts/bench-llamacpp.py` (12 GiB kill floor, 100 GiB free
   before each launch).
4. **A launch is not "done" until `verify-launch.sh` is green**, and the only launch
   path is `./scripts/launch-catalog.sh <name>` then
   `./scripts/verify-launch.sh <name>`. The runner takes the display name from
   `model_name` and falls back to the `local:` id when it is absent — that fallback
   silently breaks the LiteLLM route, the context meter and the vision flag.
5. **Never mount the whole `runtime/` into the gateway.** It holds the file that
   starts a **root** validation run; the gateway gets `./runtime/litellm` only, runs
   as uid 65532, and writes the in-flight database the portal reads read-only.
   `docker-compose.yml`.
6. **`host.docker.internal` is pinned — do not "fix" it back to `host-gateway`.**
   `host-gateway` follows the network attach order; packets then leave with a source
   the firewall drops and **nothing is logged**. After adding a network to
   `portal-rs`, prove the runner still answers.
   [troubleshooting](troubleshooting.md#docker-networking)
7. **A userspace driver update breaks every `--gpus all` container**: the CDI spec
   keeps naming the previous library, and the symptom looks like a broken image.
   Fix: `nvidia-ctk cdi generate --output=/var/run/cdi/nvidia.yaml`.
   `systemd/nvidia-cdi-refresh.path.d/dgx-driver-libs.conf`.
8. **Deploy = rebuild, never restart**: the portal code is not mounted. And
   `docker compose up -d <svc>` does **not** recreate a container whose definition
   did not change — a modified mounted file needs `docker compose restart <svc>`.
   [deployment](deployment.md#shipping-a-change-to-a-running-box)
9. **Migrations are source, applied by checksum.** `portal-rs/migrations/0001_init.sql`
   is idempotent, runs at startup (`sqlx::migrate!`) and is **fatal on failure**; a
   fresh volume creates its own schema and prints a `setup token:` line. Never edit an
   applied migration — add `0002_…`; the `.gitignore` re-includes them on purpose.
10. **Secrets are sealed by key, not by column.** Seven keys
    (`config_store::SECRET_KEYS`); sealing the whole `settings` column would encrypt
    `cfg_smtp_port` and break every reader. `portal seal-secrets --only settings`
    migrates, `scripts/check-at-rest.sh` gates it, `portal-rs/src/secretbox.rs` is
    the envelope.
11. **The kernel's OOM killer cannot see GPU memory, and cgroups cannot either.**
    `MemAvailable` is the only reliable signal. So **never compile llama.cpp or run an
    uncapped heavy build while a model is loaded** (a `cmake -j20` plus a download
    rebooted the machine): free the model, or throttle. The frontend build is
    heap-capped on purpose (`NODE_HEAP_MB`).
    [troubleshooting](troubleshooting.md#memory-safety-why-the-box-froze-and-rebooted-on-2026-10-01)
12. **A failed probe is not proof of absence**: a busy engine freezes its control
    plane (so "no model" while a model is generating), and a missing row is not a
    deleted account. Keep the last known state; never infer a revocation from absent
    data. [troubleshooting](troubleshooting.md#other-observed-traps)
13. **Never restart the runner to activate a change.** New code or a new argument
    reaches it at the next legitimate model launch; a restart is a model outage.
    [troubleshooting](troubleshooting.md#the-runner)

### Agent-shell traps

- **`$HOME` can be empty**: then `git`/`gh` look in `/.config` and a push fails
  "could not read Username" while the operator *is* logged in. Prefix with `HOME=/root`.
- **`pre-push-check.sh` reads ref lines from stdin** when it runs as a hook: run it
  as `./scripts/pre-push-check.sh < /dev/null` or it blocks forever.
- **`docker exec … python3 - << 'PY'` prints nothing** through this harness: write
  the script to a file, `docker cp` it in, run it. And the portal container is
  hardened (`cap_drop ALL`): even `docker exec -u 0` cannot override file
  permissions — its data volume is edited as the portal user, through its own CLI.

---

## 4 · How to prove a change

A change is proven by a command whose output you can quote, not by reasoning.

- **The code** — `./scripts/validate.sh`: tests, typing, lint at zero warnings, i18n,
  secrets, static analysis, structure, English, config files, journeys, health. One
  test: `cd portal-rs && cargo test <name>`, or `npm test` in the frontend.
- **The deployed service** — `./scripts/deploy.sh`: build + replace + **verify**, and
  it prints the rollback line when the check fails. `./scripts/smoke.sh` alone probes
  the running platform (login page, keyless API call refused, portal → runner route,
  database).
- **A model launch** — `./scripts/launch-catalog.sh <name>` then
  `./scripts/verify-launch.sh <name>`: engine window and slots, KV cache type, both
  gateway identifiers plus `auto-model`, a real generation, the tool-decision call,
  the advertised context.
- **A backup** — `./scripts/restore-drill.sh [archive]`: decrypt, untar,
  `PRAGMA integrity_check`, row counts. Exit 0, or the archive is an incident now.
- **A fresh volume** — `docker logs portal-rs 2>&1 | grep setup`: the schema came
  from the migrations and the `setup token:` line was printed once.

Then say what you did **not** run. A PARTIAL run, a skipped journey or a check you
could not execute is reported as such — never rounded up to green.

---

## 5 · Where the long form lives

| Document | Holds |
|---|---|
| [architecture](architecture.md) | request path, components, repository layout, backend module map |
| [operations](operations.md) | model launch, auto-resume, engines, sidecars, systemd, monitoring, maintenance |
| [troubleshooting](troubleshooting.md) | the traps: unified memory, docker networking, the runner, KV cache |
| [development](development.md) | engineering loop, validation pipeline, tests, conventions, versioning |
| [security](security.md) + [`SECURITY.md`](../SECURITY.md) | posture, accepted risks, perimeter, secret handling, at rest |
| [authentication](authentication.md) | SSO, LDAP, local accounts, blocking, deletion, sessions, avatars |
| [configuration](configuration.md) | `.env` keys, first start, Admin → Config, the token budget model |
| [deployment](deployment.md) | install, first launch, shipping a change, host state |
| [api](api.md) | endpoints, `auto-model`, integration snippets, request contract |
| [features](features.md) | every portal page, the Support assistant's action contract |
| [ci](ci.md) | what CI runs, what only the box can run, why each job exists |
| [rust-migration](rust-migration.md) | the Flask → Rust retirement, phase by phase, with parity evidence |
| [security-review-webapp](security-review-webapp.md) | what the running application was measured to do |

`CLAUDE.md` (untracked) remains the measurement history and the per-model notes;
[development](development.md#the-operating-guide) explains why it is not published.

**Sentences already known to be stale** (checked 2026-12-23 — trust the code and
this guide over them):

- `CLAUDE.md` still describes `vllm-runner/runner.py` (the daemon is
  `vllm-runner-rs/src/*.rs`) and duplicates ~51 lines of
  [troubleshooting](troubleshooting.md) verbatim.
- `CONTRIBUTING.md` and `development.md` now match the enforced rules; the traps in
  `troubleshooting.md` are the ones to read before touching memory or networking.

When you change a rule, change it **here** first, then the doc that carries the
detail. Keep this file under 300 lines — it is what an agent actually receives.
