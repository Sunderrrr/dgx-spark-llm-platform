# Contributing

Thanks for looking. This is a **self-hosted, single-box platform** (one DGX
Spark serving models to a small group of people), so the rules below are less
about process and more about not breaking a live service while improving it.

The architecture, the feature tour and the deployment steps live in
[`README.md`](README.md). The security posture lives in
[`SECURITY.md`](SECURITY.md). Read the README once for the map, then come back
here for how we work.

---

## The one rule that matters most

**A running chat model is production traffic.** Never stop, restart or
reconfigure the served model to test something: on this box a restart kills
whatever is being generated with no warning, and the model is the product.
If your change touches `vllm-runner-rs/`, the units under `systemd/`, or
the model catalogue, say so explicitly in your pull request — the change only
takes effect at the next legitimate launch, and **nobody should trigger one just
to see the diff land**.

Two more that follow from the same principle:

- **Never add a `--memory` limit to a sidecar container.** Memory is unified
  (system RAM and GPU memory are one pool), so a container limit also caps GPU
  memory and makes CUDA model loading fail.
- **Deploy by rebuilding the image** (`docker compose build <svc> &&
  docker compose up -d <svc>`). `docker compose restart` does **not** pick up new
  code: it restarts the same container with the same image, and it hides the
  mistake behind a service that looks like it reloaded.

---

## Before you push or open a PR: nothing personal, nothing site-specific

The repository is **public**. Before any push, and in the PR title, its body, its
screenshots and the commit messages, re-read the diff and ask *who or what does this
identify?* The answer must be nobody:

- no real name, mail, phone, street, account id, avatar, voice sample, photo, or a path
  carrying a first name (`/home/<name>/…`).
- no site value: real domain, VPN/LAN IP, hostname, SSID, token, database name, NFS
  mount, port map, firewall rule.
- no screenshot or log paste containing any of it.

Use the neutral placeholders the repo already uses (`DGX_` prefix, `example.org`,
`api.example.org`, `alice`/`bob`). The secret scanners catch known credential values,
not personal data: they are a backstop, not the rule.

---

## Every change lands through a pull request

`master` takes **no direct push**. A change goes:

1. **Branch** (`git switch -c <topic>`) → commit → push the branch → open a pull
   request. One topic per PR.
2. **Wait for the reviewer.** The Kodus bot (**Kody**) analyses the PR itself. A merge
   before its review defeats the point.
3. **Fix what it reports**, or answer on the thread why a point does not apply.
4. **Ask for the re-check** by commenting on the PR:
   ```
   @kody review --force
   ```
5. **Merge** when the re-check is clean and CI is green (squash, delete the branch).

The same bar as the local gate: nothing is « good enough to push anyway ».

---

## Repository history (rewritten 2026-12-23)

The public history was rewritten once to remove personal identifiers (e-mail
addresses in authors and trailers, personal paths, voice-sample names). If you
cloned before that date, re-clone or rebase onto the new `master`: the old
commit hashes are no longer part of the project. GitHub's own pull-request
records may still display pre-rewrite commit objects from before the rewrite.

---

## Set up

```bash
git clone https://github.com/Sunderrrr/dgx-spark-llm-platform.git
cd dgx-spark-llm-platform
./scripts/install-git-hooks.sh     # wires the pre-push gate into .git/hooks
sudo ./install.sh                  # Docker, Python/pipx, vLLM, Rust check, units, generated .env
#   → fill the remaining secrets in .env, then: docker compose up -d
```

Do not copy `.env.example` to `.env` before running `install.sh`: that skips
`setup.sh` and leaves the sample `changeme` secrets in place. The Compose project
is pinned to `ai-platform` (`COMPOSE_PROJECT_NAME`), so the checkout directory
name does not matter.

`.env` is git-ignored and holds real credentials: never commit it, never paste
its contents into an issue, a log or a commit message.

## Run the checks

```bash
./scripts/pre-push-check.sh        # everything the hook runs: tests + i18n + secret scan
cd portal-rs && cargo test --locked  # backend suite (Rust portal)
cd portal-rs && cargo test <name>   # tests whose name matches
```

Frontend:

```bash
cd dgx-portal-frontend
npm ci
npx tsc --noEmit
npx eslint .
```

The backend suite runs directly on the host/CI (`cargo test --locked` in
`portal-rs/`), against a throwaway SQLite database. The pre-push gate adds the
frontend checks, an i18n coverage check and a secret scan of the commits about to
be pushed. **A red gate is a stop, not an obstacle**: fix the cause, or say in the
pull request why the check itself is wrong.

## Conventions

- **Commits** — [Conventional Commits](https://www.conventionalcommits.org/), in
  **English** (the log is public and read by deployers who do not speak French),
  scoped to the area: `fix(portail): …`, `fix(frontend): …`,
  `fix(runner): …`, `docs(security): …`, `chore(infra): …`. The subject line says
  what changed. The body says **why**, and includes the measurement that proves it
  when the change is a fix. Small, reviewable commits beat one large one.
- **Comments and code identifiers** — **English**: the repository is public and
  deployer-neutral, so identifiers, comments, docstrings, logs and test names are
  English even next to legacy French code. Only what a user READS is bilingual.
  Gate: `scripts/check-english.py`. Comments explain the *why* and the non-obvious
  measurement, not the *what*.
- **UI strings** — French first, then the English translation. A user-visible
  string goes through the translation layer. `scripts/check-i18n.py` (run by the
  CI) fails when a `t()` key has no English entry, because a missing key silently
  falls back to French for English users.
- **Components** — the frontend is built on Astryx Design. Use its components and
  design tokens. A raw `<div>` with hand-written styles where a component exists,
  or a hard-coded colour where a token exists, will be asked to change.
- **Measure, don't guess** — for anything non-obvious (a performance fix, a
  rendering bug, a memory tradeoff), run the experiment and put the number in the
  commit message or the pull request. Several comments in this repository exist
  only to record a measurement that contradicts the obvious fix. Please do not
  "simplify" those away without re-measuring.

## Repository layout

Top level: `portal-rs/` (Rust API), `dgx-portal-frontend/` (Next.js app),
`vllm-runner-rs/` (host model-lifecycle daemon), `systemd/` (units),
`monitoring/` (host-side checks and backups), one directory per media sidecar
(`ocr/`, `voice/`, `voice-kyutai/`, `voice-qwen/`, `asr/`, `image-gen/`,
`decisions-d1/`), `scripts/` (developer tooling), `assets/` (README screenshots).
The per-file module map is in [`docs/architecture.md`](docs/architecture.md#repository-layout).

## Screenshots

The images in `assets/` are **generated, never hand-captured**:

```bash
python scripts/screenshots.py            # capture (dark theme, English, demo account)
python scripts/screenshots.py --verify   # size, dark theme, expected content, privacy
python scripts/screenshots.py --install  # copy the validated files into assets/
```

If your change alters a page's layout, refresh the gallery in the same pull
request. `--verify` reads the text back out of each PNG and fails on an email
address, an API key or another account's name. That check is the only thing
standing between a careless capture and a public repository, so never install a
file it rejected.

## Reporting a problem

Bugs and feature requests: use the issue templates. Anything that looks like a
vulnerability: [`SECURITY.md`](SECURITY.md) first — please do not open a public
issue for it.

By taking part you agree to the [Code of Conduct](CODE_OF_CONDUCT.md).
