# Development

The engineering loop, the validation pipeline, the tests, and the conventions
that keep a live service alive while the code moves.

## The engineering loop

For any non-trivial change, work like a small, disciplined engineering team:
don't jump from request to code. Move through these phases and make each one
visible in what you write:

1. **Need** — state the actual problem in one or two sentences. What breaks, for
   whom, and how we'll know it's fixed. If the request is ambiguous, resolve it
   before designing.
2. **Options** — enumerate the real candidate solutions (usually 2–4), including
   "do nothing." One line each on the trade-off.
3. **Test the options** — when the choice isn't obvious, *prototype or benchmark*
   the top candidates cheaply before committing. On this box that often means a
   throwaway launch, a `curl`, or a tiny script — measure, don't guess.
4. **Choose** — pick one, say why in a sentence, and note what would make you
   revisit it.
5. **Implement** — build it to match the surrounding code (idiom, comment
   density, French-first UI strings). Small, reviewable commits.
6. **Document** — update the docs the change touches **only if it helps a future
   reader**. Don't document for its own sake.
7. **Verify, then open a pull request** — run `./scripts/validate.sh` and the pre-push
   gate (tests + secret scan). Green → branch, push the BRANCH, open a PR: `master`
   takes no direct push, and a PR waits for the reviewer (see [agent-guide](agent-guide.md#1--how-to-work-here)).
   Red → stop and report. Never push around a red gate.

The loop is a default, not a ritual: a one-line fix doesn't need a formal options
table. Scale the ceremony to the risk.

## The validation pipeline — `./scripts/validate.sh`

**`./scripts/validate.sh` runs after EVERY modification**, before anything is
called done. It is the whole thing: code gates (the full backend suite, frontend,
types, lint, i18n, secrets, static analysis, English-only code, module size,
vulnerable dependencies), the running service, 14 journeys (login/SSO, chat,
reasoning, image, web search, skills, conversations, export, admin, API keys,
page sweep, page actions, security, route coverage), and health.

It exists because a green test suite and a broken service cohabited twice: once
when LiteLLM's entrypoint died on its own test while 724 tests passed, and once
when a refactor broke SSO while the code was clean. Both were found by a user,
not by the process. If a run fails, the fix is not « push anyway »: it is to fix,
or to say out loud what is broken and why it is acceptable. A run takes 7–8
minutes — that is the price of not being surprised.

Four groups, each with its own verdict:

1. **Code gates** (15 checks, ~2 min — the script prints the count it actually ran):
   - backend suite, frontend tests, `tsc`, eslint with **zero warnings** (a
     deliberate exception is an `eslint-disable-next-line` with its reason).
   - i18n coverage (`scripts/check-i18n.py`).
   - secrets over the **whole tracked tree** — the range scan of the pre-push
     gate inspects nothing once the work is pushed.
   - Python static analysis (`ruff`, rules in `ruff.toml`) and shell
     (`shellcheck`), with pinned tools in their own venv
     (`scripts/check-tools.sh`).
   - dependencies: fails on a high/critical advisory that **has a fix**,
     reports the others (`scripts/check-deps.py`).
   - config files: `docker compose config`, `visudo -c` on every sudoers rule.
   - **code is English** (`scripts/check-english.py`): comments, docstrings,
     logs and identifiers — the UI msgids, server messages and prompts stay
     French by design.
   - **no monolith** (`scripts/check-structure.py`): a source file stays under
     1200 lines. The few above are frozen at their size and may only shrink.
2. **Service in operation** — `scripts/smoke.sh` against the DEPLOYED service.
3. **User journeys** in `tests/e2e/`: Playwright journeys that do what a user
   does (chat, reasoning, image, web search, skills, conversations, export,
   admin, API keys + API domain, pages, actions, security — every protected
   route refuses an anonymous visitor, session cookies are Secure/HttpOnly/
   SameSite) plus the coverage of every route.
4. **Health & resources** — memory, served model, disk, backup.

Guarantees: safe to run **at any moment**, even while someone uses the platform
(no destructive action, no restart, no `--force-recreate`). The journeys use only
the demo account and clean up after themselves: on exit, failure included, the
run revokes the demo-account sessions it opened (`tests/e2e/close_sessions.py`).
Every check is time-bounded. A failure speaks (« ✗ <check> » + the tail of the
log + the full log path), readable by a human AND by a git hook / CI (no TTY
required, `NO_COLOR` respected). Non-zero exit if ANYTHING fails.

The served model is protected and failures are not counted twice:

- memory-heavy journeys (web search starts a browser, the image tool loads a
  model) are **not run** when `MemAvailable` is under
  `VALIDATE_HEAVY_MEM_MIN_GIB` (default 8): on unified memory, earlyoom would
  pick the model server — a validation run once killed it that way.
- a check that needs the model first waits (up to `VALIDATE_MODEL_WAIT_S`,
  default 420 s) for it to be `running`, instead of failing in cascade.
- when the model goes down while the suite runs, the run says so, with the
  matching earlyoom lines.

```bash
./scripts/validate.sh                       # everything
VALIDATE_GROUPS=1,2 ./scripts/validate.sh   # only these groups
VALIDATE_VERBOSE=1 ./scripts/validate.sh    # show the checks' output
```

Full logs stay in `runtime/validation/<timestamp>/`. The probed origins come
from `.env` (`DGX_WEB`, `DGX_API` — see `.env.example`). `DGX_SSO_DOMAIN`
optionally pins the SSO redirect's host. The script refuses to run on the
example values.

## Tests and the pre-push gate

- **Backend tests** run in a throwaway Docker image (never touches real data):
  `cd portal-rs && cargo test --locked` (all) or `cargo test <name>` (one test).
  `asr/server.py` is mounted READ-ONLY as `tests.asr_sidecar` (the script's "no
  volume" promise is "no DATA volume").
- **Frontend**: `cd dgx-portal-frontend && npm test` (the playground parser unit
  tests), `npx tsc --noEmit && npx eslint .` before committing UI changes.
  Recurring foot-guns: duplicate i18n keys (`TS1117`), invalid Astryx `Badge`
  variants, `wrap="wrap"` is a *string* not a boolean.
- **Pre-push gate**: `./scripts/pre-push-check.sh` — scans the diff for secrets,
  runs the test suite, then `scripts/check-i18n.py` (translations + frozen
  locales). **Green is required before any push.** It's also wired as a git
  `pre-push` hook. Run it with **`< /dev/null`**: as a hook it reads the ref lines
  from stdin, so with stdin left open it blocks forever on `read` instead of
  running anything.
- **CI** (`.github/workflows/ci.yml`) runs the backend tests + frontend
  `tsc --noEmit` + eslint on every push/PR. A green check is the merge bar.

Shell traps that cost real time:

- **`$HOME` can be EMPTY in an agent shell**, and then `git`/`gh` look in
  `/.config` instead of `/root` (symptom: `gh auth status` says "not logged in"
  and `git push` fails `could not read Username` **while the operator is logged
  in**, verified 2026-09-14). Fix: prefix with `HOME=/root`, or run
  `HOME=/root gh auth setup-git` once. The GitHub helper is scoped to the URL, so
  check `git config --get-all 'credential.https://github.com.helper'`.
- **`docker exec` heredoc gotcha**: `docker exec ... python3 - << 'PY'` produces
  no output in this harness. Write the script to a file, `docker cp` it in, run
  it. Manual edits to the portal data volume must be done **as the portal user
  (uid 10001)** — the container is hardened (`cap_drop ALL`, no-new-privileges),
  so even `docker exec -u 0` can't override file perms.
- **Test trap (cost two false diagnoses)**: the composer ALWAYS sends
  `ASK_INSTRUCTION` + `NAME_INSTRUCTION` + `INTEGRALITE_INSTRUCTION` in the
  `system`. A test calling `/playground/chat` with `system: ''` measures a
  different behaviour: file naming "does not work" while it does, and questions
  come out as a free list. Copy the frontend constants into the test's `system`,
  otherwise you fix what is not broken.
- Long-lived threads (budget reaper, ASR reaper, `suivi-lancement`) must stay
  behind the `DGX_NO_REAPER` seam — the suite sets it. A test must not depend
  on nobody else in the process making an HTTP call.

## Code conventions

- **i18n contract**: UI strings are **French-as-msgid**. English lives in
  `lib/i18n/dict-*.ts` (the dictionary moved out of `lib/i18n.tsx` in the cleanup, and the entry re-exports the same surface). A missing EN key silently falls back to French. When you add a
  `t("…")` string, add its EN translation in the same commit. Don't add a
  duplicate key (TS error). Formatting follows the language, not just the text
  (`useLocale()` → `fr-FR` / `en-US`. In a helper outside a component the locale
  is a parameter). A displayed label is a French msgid — labels written in
  English in the code were untranslatable. `python3 scripts/check-i18n.py` (run
  by CI) fails on a `t("…")` without translation and on a frozen locale. It
  *reports* keys it never sees used (`t(variable)`), and that list holds false
  positives — **do not use it to delete keys**. Server messages are in French,
  including in English mode (the platform is FR-first); a stable refusal carries
  a `code` the UI translates, `error` is only a fallback.
- **The admin action contract**: every admin action answers JSON with an honest
  status — `{"ok": true}` (200) or `{"ok": false, "error": "phrase en français"}`
  with **400** (refusal), **404**, **409** (`needs_confirm`, or the "last admin"
  guard), **503** (upstream unreachable: never 502/504, Cloudflare replaces
  those bodies), **507** (memory), **403**. A `warning` accompanies a partial
  success, never instead of an error. **Doubt is not a failure**: a runner
  timeout gives **202** + `incertain: true` and **no infra alert** — alerting
  would make people click again, thus killing a model still loading. The contract
  holds for user routes too. `log_audit` must not be silent: a write failure goes
  to the error output.
- **Pages are server-rendered with their data.** Each `app/(app)/**/page.tsx`
  is a server component: it reads Flask as the visitor (`lib/server-api.ts`
  `pageSeed`, cookie and client IP forwarded, 1.5 s budget) and hands a `Seed`
  to the client component next to it (`XxxPage.tsx`), which shows it at once
  and skips its own mount fetch (`lib/seed.ts` `useSeed` — a seed replayed by
  the router cache is shown, then refreshed). The root layout does the same for
  identity, branding, palette and language. Rules learned the hard way:
  - a value exported from a `"use client"` module is only a *reference* on the
    server — calling a function or reading a constant from one breaks the page
    (500). Shared helpers live in neutral modules (`lib/branding-shape.ts`,
    `lib/theme-cookie.ts`, `ranking/defaults.ts`);
  - the first client render must equal the server's, or React throws #418,
    discards the server HTML and refetches everything. Never read
    `localStorage`, `window`, `matchMedia` or the clock during render: apply
    stored values in a `useLayoutEffect`, use `useResolvedMode`
    (`lib/use-system-dark.ts`) for light/dark, `ClientTimestamp` instead of
    Astryx's `Timestamp` (it formats with the runtime's locale);
  - large lists are not seeded whole: the HTML would carry them twice (the
    playground seeds conversation titles only);
  - to read an unminified hydration error, run `next dev` on the host against
    the portal's compose address (`BACKEND_URL=http://<portal-rs IP>:5100`)
    and listen to `pageerror` — `next dev` rewrites `AGENTS.md`, restore it.
  `j11_page_sweep` fails on any hydration error.
- **Chat SSE errors are structured notices** (`dgx_notice` ids, FR msgids in
  `lib/notices.ts`, EN in `lib/i18n/dict-*.ts`): the server writes no sentence.
- **Conventions for commits and pull requests** are in
  [`CONTRIBUTING.md`](../CONTRIBUTING.md). Participation is covered by the
  [Code of Conduct](../CODE_OF_CONDUCT.md).

## Screenshots

| Playground — streaming chat with dictation and web search | Support — the budget- and status-aware assistant |
|---|---|
| ![Playground](../assets/playground.png) | ![Support](../assets/support.png) |

| OCR — text extracted live from a scanned document | Video generation — text- or image-driven, MiniMax H3 |
|---|---|
| ![OCR](../assets/ocr.png) | ![Video](../assets/video.png) |

| Voice — zero-shot cloning from a recorded sample | Admin — the console (tabbed since 2026-10-29) and its platform status |
|---|---|
| ![Voice](../assets/voice.png) | ![Admin](../assets/admin.png) |

| Image generation — FLUX.2 Klein | Memory — the knowledge graph the assistant keeps about you |
|---|---|
| ![Image](../assets/image.png) | ![Memory](../assets/memory.png) |

| Find a model — Hugging Face catalog search | Request a model |
|---|---|
| ![Find a model](../assets/search.png) | ![Request a model](../assets/request.png) |

> **Refreshing these screenshots** — nothing here is hand-made: the whole set is
> captured by `scripts/screenshots.py`, in **English** and in the **dark theme**,
> with the dedicated **`demo`** account (a plain, non-admin account created by
> `docker exec -u 10001 -e DEMO_PW="$(cat "$DEMO_CREDENTIALS_FILE")" portal-rs portal create-demo-account`
> — a screenshot must never expose a real person's dashboard). One command per step:
>
> ```bash
> python scripts/screenshots.py            # capture (1600×1000 at 2× → 3200×2000)
> python scripts/screenshots.py --verify   # size, dark theme, expected content, privacy
> python scripts/screenshots.py --install  # copy the fresh files into assets/
> ```
>
> Run them from the repository root. Beyond Python 3 they need `playwright`
> (plus `playwright install chromium`), `pillow` and `tesseract`, which `--verify`
> uses to read the text of each PNG.
>
> The verification is not decorative: it OCRs each final PNG and **fails** if an
> email address, an API key or another account's name is visible (private IPs are
> not searched for in the text — they are blurred *before* the capture, by the
> same pass that blurs the text, so they never reach the pixel grid at all).
> `/admin` carries the notification address near the top and the per-user budget
> requests further down, so that page is captured at a fixed scroll position —
> and `/admin`, like `/users`, needs `is_admin` granted to the demo account for
> the few minutes of the shoot (the script refuses and deletes the file rather
> than publishing an "Administrators only" page). The five media pages are the
> one exception: they are only worth shooting **while one of those models is
> loaded**, since an idle page just says "no model is available" — the script
> skips them by default and keeps the published image. Two ways round that:
> name the page (`python scripts/screenshots.py ocr`), or use `--media`, which
> shoots every media page whose backend is currently up — it asks `/api/health`
> first, so it can never capture an idle page. Start a sidecar from Admin, run
> `--media`, then `--verify --install`.
>
> **Voice cloning used to be absent from this gallery.** Its published image
> showed nothing but the empty state (« Ask an admin to start a voice model »),
> which 2026-08-29 shipped while a caption promised otherwise; the file was
> withdrawn. It is back **with a real model loaded** (2026-10-30): the capture
> needed the chatterbox image built *and* a permission fix on the HF token
> (`docs/troubleshooting.md`), so the empty state could never be mistaken for the
> feature again. `--verify` refuses that state by name — it is what found the
> problem, and it is what keeps OCR, video, image, voice honest.
>
> | Page | Route | File |
> |---|---|---|
> | Home dashboard | `/` | `assets/dashboard.png` |
> | Playground | `/playground` | `assets/playground.png` |
> | Support assistant | `/support` | `assets/support.png` |
> | OCR | `/ocr` | `assets/ocr.png` |
> | Voice cloning | `/voice` | `assets/voice.png` |
> | Video generation | `/video` | `assets/video.png` |
> | Image generation | `/image` | `assets/image.png` |
> | Memory | Settings ▸ Memory (or `/memory`) | `assets/memory.png` |
> | Find a model | `/search` | `assets/search.png` |
> | Request a model | `/request` | `assets/request.png` |
> | Admin | `/admin` | `assets/admin.png` |
>
> The **Users** page (`/users`) and the **Leaderboard** (`/ranking`) are deliberately
> *not* published here — they list internal usernames (and, for the leaderboard,
> per-user consumption), so `assets/users.png` and `assets/ranking.png` are
> gitignored (they are still refreshed locally, for the operator's own use).

## Versioning

Versions are the **tags of this repository**, and [`CHANGELOG.md`](../CHANGELOG.md) is
the human-readable half of the same promise. Both follow
[Semantic Versioning](https://semver.org/). CI (`./scripts/release.sh --check`, job
`version`) compares the changelog with
[`dgx-portal-frontend/package.json`](../dgx-portal-frontend/package.json), so a tag
that does not match its entry cannot be published.

While the major version is `0`, the **minor** carries breaking changes: anything
that forces an operator to act (a service or volume in `docker-compose.yml`, a
key in `.env`, an HTTP contract, the model/sidecar catalog format) bumps minor
(`0.1.0` → `0.2.0`). Everything else bumps patch. The major stays `0` while the
deployment contract is still moving.

```bash
./scripts/release.sh --check      # what CI runs: version ↔ changelog
./scripts/release.sh 0.2.0        # the changelog section must already exist
```

The second command bumps `package.json`, commits `chore(version): 0.2.0`, creates
an **annotated** tag carrying that changelog section, and pushes branch + tag.
Pushing the tag runs `.github/workflows/release.yml`, which publishes the GitHub
release from the same section. Notes are written *before* the tag, never after: a
release nobody can read is worse than no release.

## Contributing

Bug reports, feature requests and pull requests are welcome —
[`CONTRIBUTING.md`](../CONTRIBUTING.md) covers the setup, the checks that must be green
before a push (`./scripts/pre-push-check.sh`), the commit conventions, and the
handful of platform rules that are easy to break from a distance (never restart a
served model, never cap a sidecar's memory, deploy by rebuilding the image rather
than restarting the container). Participation is covered by the
[Code of Conduct](../CODE_OF_CONDUCT.md).

License: MIT — see [`LICENSE`](../LICENSE).

## Companion documents

| Document | For |
|---|---|
| [`SECURITY.md`](../SECURITY.md) | threat model, controls, accepted risks — operators and auditors |
| [`CHANGELOG.md`](../CHANGELOG.md) | what changed in each released version |
| [`CONTRIBUTING.md`](../CONTRIBUTING.md) | how to work in this repository without breaking a live service |
| [`CODE_OF_CONDUCT.md`](../CODE_OF_CONDUCT.md) | the behaviour expected in issues and pull requests |
| [`LICENSE`](../LICENSE) | MIT |

## The operating guide

The **enforceable rules** are published in [`agent-guide.md`](agent-guide.md): the
PR loop, the validation gate, the golden rules, the traps that cost incidents, and
how to prove a change. Read that first.

A longer **measurement log** named `CLAUDE.md` is kept on the machine (golden rules
in prose, GB10 measurements, per-model notes, the reboot runbook). It is
deliberately **not published** (git-ignored) and it is **truncated when injected**
into an agent's context, which is exactly why the obligations moved to the tracked
guide above. A bare `CLAUDE.md` in a comment points at a file that exists on the
box, not in this repository.
