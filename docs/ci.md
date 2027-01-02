# CI — what runs, where, and why

Four workflows live in `.github/workflows/`. They are split by **what they
need**, not by what they test: GitHub-hosted runners can compile, lint, build
images. Only the box can run the platform.

| Workflow | Trigger | Needs | Cost |
|---|---|---|---|
| `ci.yml` | push/pull request on `master`, manual | nothing but the source | minutes |
| `docker-gpu.yml` | push/PR touching the 5 GPU dirs, weekly, manual | a Docker daemon | long (multi-GB builds) |
| `release.yml` | a `v*` tag | nothing | seconds |
| `hardware.yml` | **manual only** | a self-hosted `dgx-spark` runner | ~7 min of the box |

## The boundary, stated once

`scripts/validate.sh` has four groups. **Group 1** is pure code: it runs in
`ci.yml`, job by job, so a pull request never depends on the box.
**Groups 2–4** are the live platform — `smoke.sh` against the deployed
containers, the Playwright journeys (login, chat, search, image, admin), health
and resources. They need a GPU, the served model, the SSO and the real compose
stack. No GitHub-hosted runner has any of that, so:

- they run **unattended on the box**: `dgx-validation.path` watches
  `runtime/validation/demande.txt`, written when an admin starts a validation
  from the panel, and a change to that file starts `validate.sh`.
- and on demand through `hardware.yml` (manual, self-hosted).
- they are **not** required checks of a pull request. Making them required
  would mean a public GPU runner we do not have, or a permanently red pipeline
  whenever the box is busy — and a permanent red is no longer read.

The same rule explains what CI does **not** do: it never downloads model
weights, never starts a model, never talks to LiteLLM. What ships as *code* is
checked; what ships as *behaviour* is checked where it runs.

## Per-job rationale (ci.yml)

| Job | Why it exists |
|---|---|
| `version` | `package.json` and the newest CHANGELOG entry must agree (`scripts/release.sh --check`); the tag is checked by the release workflow (`release.sh --check "$GITHUB_REF_NAME"`), and the lockfile by `npm ci` in the frontend job. A disagreement breaks no test, it just makes production unidentifiable. |
| `secrets` | Two hooks run locally. This is the net for a `--no-verify` push, including **commit messages** (incident of 2026-10-06). |
| `backend` | `cargo test --locked` + clippy (errors only: the codebase carries accepted warnings, and a gate nobody can pass is not read). |
| `runner-rs` | The second shipped binary — the GPU supervisor. Until 2026-10-24 it had no CI at all. |
| `frontend` | `next typegen` → `tsc` → `eslint --max-warnings 0` → i18n coverage → `node --test`. |
| `python` | The LiteLLM callbacks are mounted **into the proxy** and run on every chat request. 17 stdlib tests + bandit (high-only blocking). |
| `images` | Builds the two portal images (amd64) the deploy builds; recipe rot (a `next build`, a base image) is caught here, not at deploy. The arm64 publication is a separate tag-triggered workflow (`publish-images.yml`). |
| `static` | ruff, shellcheck, **actionlint**, YAML parse, English-only code, no monolith, compose parse (minimal, full, release override), sudoers parse. |
| `publish-images` (separate workflow) | Tag-triggered arm64 publication of the two portal images to Docker Hub, with provenance/SBOM; verifies `release.sh --check` and skips cleanly when the Docker Hub secrets are not configured. |
| `dependencies` | `npm audit` (advisory) + `check-deps.py` (**blocking** on fixable CVEs, npm **and both Rust lockfiles**). |

## Decisions worth their sentence

- **No new third-party action.** Reports go to `$GITHUB_STEP_SUMMARY` and
  `::error::`, not to artefacts: uploading them needs another action in the
  trust surface, for information the run page already shows. `actionlint` and
  `cargo-audit` are installed at pinned versions with the runners' preinstalled
  Go and Cargo instead.
- **`cargo fmt --check` is NOT a gate.** Measured on 2026-10-28: 1722 hunks in
  `portal-rs`, 130 in `vllm-runner-rs`. Enforcing it means a reformat of every
  file, which would rewrite the diff history rather than gate quality, and the project
  keeps a deliberately compact Rust style. clippy covers the lint part. The
  choice is recorded here so nobody re-discovers it as an oversight.
- **bandit blocks on HIGH only.** Today: 0 high, 2 medium (a `torch.load` in
  `image-gen`, try/except/pass in the same server), 10 low. Same reasoning as
  the dependency audit: an unfixable finding that reddens the pipeline teaches
  people to ignore red.
- **Rust advisories: a gate with a justified ignore list.** Measured on
  2026-10-28: `cargo-audit` found 7 in `portal-rs`. Two were fixed outright
  (`rustls-webpki 0.103.16`, `webpki-roots 1.0.11` — both patch-level, tests
  green). Two more closed on 2026-12-23, removing their ignores: `rsa` 0.9.10
  (RUSTSEC-2023-0071, via `jsonwebtoken` 12 + `sqlx` 0.9.1) and
  `libsqlite3-sys` 0.30.1 (RUSTSEC-2026-0459, `sqlx` 0.9.1 now admits 0.40.0).
  Two still cannot be fixed in this tree today, and each says why in
  `check-deps.py`'s `IGNORES`:
  - `crypto-bigint` 0.5.5 is pinned by the direct WebAuthn `p256 0.13`;
    `jsonwebtoken` 12 already uses `p256 0.14` / `crypto-bigint` 0.7.
  - `curve25519-dalek` 4.1.3: AVX-512 backend only, unreachable on aarch64,
    pinned by the direct WebAuthn `ed25519-dalek` 2.
  The gate **fails on any advisory that is not in that list and has a patch**,
  and **also fails when an ignored advisory disappears** (a stale entry must be
  removed) — the list cannot rot silently.
  Note the trap this closed: the patched range lives at
  `vulnerability.versions.patched`, not under `advisory`. Reading the wrong key
  marked everything "no fix", a gate that could never fail.
- **Concurrency** groups cancel superseded runs per ref, except for
  `hardware.yml` (never two at once — its journeys stop and restart the served
  model) and `release.yml` (a tag must not race its own publication).
- **Every job has a `timeout-minutes`.** The default is 6 hours: a hung
  `docker build` or a cargo lock waits silently.

## Adding a check — the checklist

1. Does it need the box, a GPU, a model, or the served platform? → it belongs
   in `hardware.yml` (manual), not in `ci.yml`.
2. Does it need a secret? → it cannot run on a fork. Say so and keep it out of
   the pull-request path.
3. Does it fail on something nobody will fix today? → make it **advisory**
   (summary + `::warning::`) and block only on what has a fix.
4. Does it need a new action? → prefer a pinned binary the runner already has
   (go, cargo, python). A new action must be pinned by SHA with its version in
   a comment, like the three already in use.
