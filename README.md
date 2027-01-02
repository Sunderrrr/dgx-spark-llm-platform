# Self-Hosted LLM Platform

[![CI](https://github.com/Sunderrrr/dgx-spark-llm-platform/actions/workflows/ci.yml/badge.svg)](https://github.com/Sunderrrr/dgx-spark-llm-platform/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Sunderrrr/dgx-spark-llm-platform?sort=semver)](https://github.com/Sunderrrr/dgx-spark-llm-platform/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
[![Changelog](https://img.shields.io/badge/changelog-keep%20a%20changelog-informational)](CHANGELOG.md)

A self-hosted LLM platform running on a single **NVIDIA DGX Spark** (GB10 Grace
Blackwell, 128 GB unified memory, aarch64): one GPU box, many users, production.
It turns the machine into a small AI service for several users. The API speaks
the OpenAI protocol and carries keys and budgets for each account. The web
portal is self-service; its UI is **French-first** (English available per
account). A Support assistant can act on your behalf.

![the platform's portal — home dashboard](assets/dashboard.png)

## What it does for a user

- **Chat + reasoning** — streaming playground with adaptive thinking (visible
  collapsible reasoning), attachments, a live document panel, dictation.
- **Image, video, OCR, voice** — generated from dedicated pages; image, video and
  document reading are also callable by the model as tools (`generate_image`,
  `generate_video`, `lire_document`), while dictation is a playground input. Each
  service is an on-demand sidecar that says so when it isn't loaded instead of
  failing. The media **API models** behind the user's own key are `image`,
  `video`, `dictation` and `voice` (OCR is page/tool only, not an API model), so
  an OpenAI-compatible client generates pictures, speech and video through the
  same gateway as the chat (see [api.md](docs/api.md)).
- **Web search** — on explicit request: SearXNG finds the links, crawl4ai reads
  the pages, every step shown live.
- **Decisions** — a decision model (**LiquidAI d1-3B**, run as the `d1-decisions`
  service) answers closed questions about a text or a JSON document (yes/no, one
  option out of a list, a score) with probabilities instead of prose, from its own
  page *and* on the API (`/v1/systemone`, `/v1/decisions`) with the same keys and
  budgets. The admin catalog still lists the legacy `clef-q4km` entry.
- **Skills** — `/summarize`, `/code`, `/email`, `/slides`… prepared prompts that
  shape the model, plus your own.
- **Conversations** — history, pinning, sharing by read-only link, export as
  Markdown, and a personal knowledge-graph memory you can switch off.
- **API keys** — per-user keys with token budgets, a virtual **`auto-model`**
  that follows whatever chat model is loaded, and ready-to-paste snippets for
  Claude Code, Codex, Cursor, the Python SDK, cURL…
- **The Support assistant** — answers questions and acts on your account
  (create/revoke a key, request budget, request a model), with a confirmation
  button for anything impactful.
- **Find or request a model** — live Hugging Face search with an optional GB10
  filter and badges,
  admin-launched catalog, and a form to ask for a model or more tokens.
- **Accounts and quotas** — sign in with SSO, LDAP or a local account (optional
  passkey 2FA); per-account token budgets, groups, blocking, and the session and
  password settings you manage yourself.
- **See what is happening** — a home dashboard with the running backends, live
  server state (throughput, sessions, TTFT) and your own token usage, plus a
  spend leaderboard. Admins also get a **live supervision** card on the home
  page: who is using the DGX right now, sessions occupied per account, live
  tokens and today's generated tokens per user, with avatars.

## How it works

The UI is a **Next.js shell** (`dgx-portal-frontend`, port 5000) talking to a
**Rust portal** (`portal-rs`, loopback-published on `127.0.0.1:5100`) over the
internal docker network. The portal owns authentication (LDAP/OIDC, sessions,
per-request account checks) and business logic; it issues per-user keys and
budgets to **LiteLLM**, the OpenAI-compatible gateway that serves the public API
(`https://api.example.org/v1`) **directly through Traefik** (TLS at the edge; the
portal hostname is the Cloudflare-proxied one). LiteLLM listens on `:4001` inside
the stack and is published on loopback by default; an operator can open it on the
VPN with `DGX_LITELLM_PUBLISH` and the host firewall. It keeps keys and spend logs
in **PostgreSQL**.
On the GPU, a systemd daemon (`vllm-runner`) starts and stops **one chat model**
at a time (vLLM host or Docker, llama.cpp, ds4, exllamav3, or the legacy `edge0`
identifier) and auto-resumes it after a crash
or reboot. OCR, image, voice and dictation run in **on-demand Docker sidecars**,
each on its own network; video runs an on-demand ComfyUI service on the host.
One 128 GB GPU cannot hold the chat model and several media models at once, so
they start at first use and leave memory when idle. Full diagram and component
map: [docs/architecture.md](docs/architecture.md).

## How to deploy it

Prerequisites: a DGX Spark (or any CUDA host) with NVIDIA drivers, outbound
internet for pulling images and model weights, and — for a source checkout —
Docker with Compose, Python 3/pipx, and a Rust toolchain (`cargo`, used to build
the host runner). No account exists yet: the first visit to the portal creates
the owner account; LDAP and OIDC are optional integrations.

One-shot bootstrap — installs Docker, Python/pipx, vLLM, clones the repo,
generates `.env`, installs the systemd units + firewall rules + media sidecar
wrappers, then prints the next steps (it does not start the stack itself):

```bash
curl -fsSL https://raw.githubusercontent.com/Sunderrrr/dgx-spark-llm-platform/master/install.sh | sudo bash
```

Or manually:

```bash
git clone https://github.com/Sunderrrr/dgx-spark-llm-platform.git
cd dgx-spark-llm-platform
sudo ./install.sh        # packages + systemd units + a generated .env
#   → set DGX_WEB / DGX_API in .env (LDAP/OIDC/SMTP are configured in Admin)
docker compose up -d     # portal + API gateway + database + web search + decisions
./scripts/deploy.sh      # build + replace + verify the running service
```

The Compose project is pinned to `ai-platform` (`COMPOSE_PROJECT_NAME`), so the
checkout directory name does not change the networks or the volumes.

Two Compose files ship with the repository:

- `compose.yaml` — the **full** stack: portal, API gateway, database, web search
  and the decisions service (`d1-decisions`). `docker compose up -d --wait` or
  `make up` starts it.
- `compose.minimal.yaml` — the **minimal** stack: portal + API gateway +
  database only. `docker compose -f compose.minimal.yaml up -d --wait` or
  `make up-minimal` starts it.

The GPU runtime (chat engine, `vllm-runner`, ComfyUI video and the on-demand
media sidecars) stays host-managed; see [architecture](docs/architecture.md) and
[traefik](docs/traefik.md) for the edge integration.

**Published images** (linux/arm64, released on GitHub tags): use
`compose.release.yaml` to pull the portal images instead of building them:

```bash
export DGX_IMAGE_NAMESPACE=<dockerhub-account> DGX_IMAGE_TAG=v1.0.0
docker compose -f compose.yaml -f compose.release.yaml pull --ignore-buildable
docker compose -f compose.yaml -f compose.release.yaml up -d --wait
```

See [release](docs/release.md) for the image catalogue, the automated
publication workflow and the required secrets; [upgrade](docs/upgrade.md) for
upgrading and rolling back safely.

Then open the portal at `http://127.0.0.1:5000` on the host (or your HTTPS
domain behind Traefik; set `DGX_WEB_PUBLISH=5000` only for direct LAN access),
go to **Admin**, and launch a model from the catalog. The detailed guide
(upgrades, host state, shipping a change to a running box):
[docs/deployment.md](docs/deployment.md). The keys to fill in:
[docs/configuration.md](docs/configuration.md).

## How to validate a change

```bash
./scripts/validate.sh     # run after EVERY modification
```

One command, four groups and 35 checks: code gates (16 checks: backend tests,
frontend, types, lint, i18n, secrets, static analysis, English-only code, module
size, vulnerable dependencies, config files), the **running** service (2), the
13 user journeys (login/SSO, chat, reasoning, image, web search, skills,
conversations, export, admin, API keys, page sweep, page actions, security), and
health & resources (4). Safe to run at any moment (no destructive action),
time-bounded, ~10 minutes. A green test suite and a broken service have
cohabited twice — this is the gate that catches it. Details and the engineering
loop:
[docs/development.md](docs/development.md).

## Documentation map

| Document | What it holds |
|---|---|
| [docs/agent-guide.md](docs/agent-guide.md) | **read first if you are an agent**: the enforced rules, the traps, and how to prove a change |
| [docs/architecture.md](docs/architecture.md) | request path, components, repository layout, backend module map |
| [docs/deployment.md](docs/deployment.md) | install, first launch, shipping a change to a running box |
| [docs/traefik.md](docs/traefik.md) | edge integration: portal/API exposure, routers, allowlists, Traefik Manager, streaming |
| [docs/release.md](docs/release.md) | versioning, published images, Docker Hub workflow, required secrets |
| [docs/upgrade.md](docs/upgrade.md) | upgrade, schema/backup rules, rollback |
| [docs/configuration.md](docs/configuration.md) | `.env` keys, the token budget model, the Admin configuration tab |
| [docs/authentication.md](docs/authentication.md) | SSO, LDAP, local accounts, blocking, deletion, sessions |
| [docs/features.md](docs/features.md) | every portal page: playground, media, Support, admin, users |
| [docs/api.md](docs/api.md) | endpoint, `auto-model`, integration snippets, request contract |
| [docs/operations.md](docs/operations.md) | model launch, auto-resume, engines, sidecars, systemd, monitoring |
| [docs/security.md](docs/security.md) | posture, accepted risks, the pen test — points to `SECURITY.md` |
| [docs/development.md](docs/development.md) | engineering loop, tests, `validate.sh`, conventions, screenshots, versioning |
| [docs/security-review-webapp.md](docs/security-review-webapp.md) | what the running application was measured to do: headers, cookies, CSRF, access control |
| [docs/ci.md](docs/ci.md) | what CI runs, what only the box can run, and why each job exists |
| [docs/rust-migration.md](docs/rust-migration.md) | the Flask → Rust migration record (historical): schema and route ownership |
| [docs/troubleshooting.md](docs/troubleshooting.md) | the known traps: GB10 memory, docker networking, the runner |

Companion documents: [SECURITY.md](SECURITY.md) · [CHANGELOG.md](CHANGELOG.md) ·
[CONTRIBUTING.md](CONTRIBUTING.md) · [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).
The enforceable rules are in [`docs/agent-guide.md`](docs/agent-guide.md).

License: MIT — see [LICENSE](LICENSE).
