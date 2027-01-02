# Architecture

How the platform is wired: the request path, the components, and the shape of
the code. For how to run it, see [deployment](deployment.md); for the
day-to-day runbook, [operations](operations.md).

## Request path

```mermaid
flowchart LR
  U[Users] -->|https://dgx.example.org| CF[Cloudflare]
  CF --> T[Traefik]
  U -->|https://api.example.org/v1 · direct| T
  T -->|forwardAuth: maintenance gate| AC[/internal/authcheck/]
  AC -->|checked against| P
  T -->|:3000| F[dgx-portal-frontend]
  T -->|:4001 · API host| L[LiteLLM]
  F -->|internal docker network| P[portal-rs]
  P -->|LDAP / OIDC auth| IDP[Authentik · LDAP outpost + OIDC]
  P -->|issues keys + budgets| L
  P -->|:8001 · Bearer token| R[vllm-runner]
  R -->|launch / stop| V[vLLM · :8000]
  R -->|sudo, scoped: docker start/stop/recreate| S[Media sidecars]
  R -->|sudo, scoped: systemctl start/stop| CU[ComfyUI · MiniMax H3]
  L -->|:8000| V
  L --> PG[(Postgres)]
  P -->|streamed, per-sidecar network| S
  P -->|/prompt, /history, /view| CU
```

> **The backend is `portal-rs/` (Rust).** It serves every route and job; the
> Flask backend it replaced was removed on 2026-10-17. See [Repository layout](#repository-layout).

Compose ships in two layers: `compose.minimal.yaml` runs the portal, the API
gateway and the database; `compose.yaml` (the full stack) includes it and adds
web search and the decisions service. The GPU runtime (chat engine,
`vllm-runner`, ComfyUI, on-demand media sidecars) stays host-managed. Edge
integration is documented in [traefik](traefik.md).

### Components

| Component | Role | Port | Runs as |
|---|---|---|---|
| **litellm** | OpenAI-compatible gateway: per-user keys, budgets, token accounting | `4001` | Docker container |
| **postgres** (container `dgx-litellm-postgres`) | LiteLLM database (keys, spend logs) | `5432` (internal) | Docker container |
| **dgx-portal-frontend** | The UI (Next.js + Astryx): login, home, playground, media pages, support, find-a-model, leaderboard, admin, users (keys and memory live in the Settings dialog) | `5000` | Docker container (non-root) |
| **portal-rs** | Backend (Rust): LDAP/OIDC auth, sessions, JSON API, business logic, jobs | `5100` (loopback only) | Docker container (non-root) |
| **vllm-runner** | Daemon driving **one** chat model process (start/stop/logs and engines `vllm`, `vllm-docker`, `llamacpp`, `ds4`, `exllamav3`, `edge0` (one list, shared with the console: `models::ENGINES`)) with auto-resume, plus scoped start/stop/recreate of every media sidecar | `8001` | systemd service on the host |
| **vLLM** | OpenAI-compatible inference server (the main chat engine) | `8000` | process spawned by the runner |
| **Decision engine** | `LiquidAI/d1-3B` behind the System One API (`d1-decisions` Compose service in the full stack, container `dgx-d1-decisions`): **bf16** weights from the models directory, serving `/v1/systemone` and nothing else. It is no longer spawned by the runner and never replaces the chat model | `8002`, docker bridge only | Docker container (Compose, `decisions-d1/`) |
| **OCR container** | vLLM serving an OCR-capable VLM (baidu/Unlimited-OCR by default, chandra-ocr-2 also supported), swappable via an admin catalog | internal only | Docker container, own network + GPU slice |
| **ComfyUI** | Video generation graph engine (MiniMax H3 in **NVFP4** — the Blackwell-native 4-bit format the GB10 supports. Measured on disk: 11.7 GiB ≈ 12.5 GB per UNET, two UNET variants) | `8188`, host-restricted | systemd service on the host |
| **Image container** | Text-to-image (diffusers). FLUX.2 Klein 4B by default; steps/guidance come from the per-model `image_configs` row (4 steps, guidance 1.0), passed by `image-recreate.sh` | internal only | Docker container, own network + GPU slice |
| **ASR container** | Whisper (`large-v3-turbo` by default) for Playground dictation | internal only | Docker container, own network + GPU slice |
| **Voice container** | Zero-shot voice cloning. Two interchangeable engines: **Qwen3-TTS** (default, Apache 2.0, 10 languages, 3 s cloning) or **Chatterbox** (MIT) | internal only | Docker container, own network + GPU slice |
| **SearXNG + crawl4ai** | Web search for the playground: SearXNG finds links, crawl4ai reads the pages | internal only | Docker containers, shared `web_net` |

> Only one **chat** model runs on the GPU at a time (launching another replaces the
> current one). The decision engine is the one exception to "one model": a small,
> always-warm container (5.9 GiB of bf16 weights) on its own port, started by the
> full Compose stack — it never replaces the chat model. The media sidecars are
> **on-demand**: they start at first use (or from Admin), are absent from memory
> when idle, and carry no container `--memory` limit (on unified memory that would
> also cap GPU memory). On a single 128 GB unified-memory box the budget is
> genuinely shared: if a launch fails with an out-of-memory error, stop a sidecar
> from **Admin** rather than shrinking the chat model.

The UI used to be server-rendered Jinja templates served directly by Flask on
`:5000`. It's now a separate Next.js/Astryx frontend that owns `:5000` and
talks to `portal-rs` over the internal docker network for everything — auth, data
and the streaming chat endpoints (proxied through dedicated Next.js
Route Handlers so token-by-token streaming isn't buffered). The Flask backend that
used to sit behind it was removed on 2026-10-17.

## Repository layout

```
.
├── install.sh                 # one-shot host bootstrap (packages + systemd + .env)
├── setup.sh                   # generates .env with random secrets
├── compose.yaml               # full stack (includes compose.minimal.yaml + search + decisions)
├── compose.minimal.yaml       # minimal stack: postgres + litellm + portal-rs + frontend
├── images.yaml                # canonical image catalogue
├── Makefile                   # up / up-minimal / stop / logs / smoke / doctor
├── .env.example               # placeholders (no real secrets)
├── README.md · SECURITY.md
├── litellm/config.yaml        # proxy, router and callback settings (the model
│                              #   catalog itself lives in the LiteLLM database)
├── portal-rs/                 # Rust backend (every route and job) — see the module list below
├── dgx-portal-frontend/       # Next.js + Astryx UI (owns the public port 5000)
├── vllm-runner-rs/            # model lifecycle daemon (Rust) + scoped sidecar control
├── monitoring/                # host monitors: health alerts (systemd timers); backups live in scripts/backup.sh + portal-rs/src/backups.rs
├── needrestart/               # needrestart policy (keeps vllm-runner out of its restarts)
├── ocr/ · voice/ · voice-qwen/ · asr/ · image-gen/   # sidecar images and host wrappers
├── searxng/settings.yml.example  # web-search config template (setup.sh writes the real one)
├── deploy/traefik/            # sanitized platform route fragment + README
└── systemd/                   # host units (runner, firewalls, ComfyUI, recreate scripts)
```

### Backend (`portal-rs/`)

One Rust crate: `portal-rs/src/` holds one module per concern (auth, sessions,
the LiteLLM and vLLM clients, the sidecars, media jobs, admin) and `handlers/` the
HTTP routes. The ComfyUI video graphs are compiled in from `portal-rs/workflows/`.
Tests run with `cargo test --locked` in `portal-rs/`.

### Frontend (`dgx-portal-frontend/`)

Next.js 16 + Astryx. `app/(app)/` holds the pages, `lib/` the data helpers and the
i18n dictionary, `proxy.ts` the per-request nonce CSP and method-based routing, and
`lib/sseProxy.ts` the streaming relay to `portal-rs`. It has its own `README.md` and
`AGENTS.md` — start there for UI work.

> The `/usr/local/sbin/*-recreate.sh` wrappers and `/etc/sudoers.d/vllmrunner-*`
> live on the host (root-owned). Their tracked sources are `ocr/ocr-recreate.sh`,
> `voice/voice-recreate.sh`, `asr/asr-recreate.sh`, `voice-qwen/voice-qwen-recreate.sh`,
> `voice-kyutai/voice-kyutai-recreate.sh`,
> `systemd/image-recreate.sh` and `systemd/ocr-restrict.sh`. Install with e.g.
> `install -o root -g root -m 0755 ocr/ocr-recreate.sh /usr/local/sbin/`.
