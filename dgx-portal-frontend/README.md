# dgx-portal-frontend

The web UI of the DGX Spark self-service LLM platform. Built with
**Next.js 16** (App Router) and Meta's **Astryx** design system (React +
StyleX). It owns the platform's public port (`:5000`) and covers every page:
home, playground, OCR, video, image, voice, memory, keys, search,
ranking, request, support, users, admin, login.

The Rust portal (`../portal-rs/`) is the authority for everything that matters —
LDAP/OIDC auth, sessions, CSRF, the database, budgets, model launching. This
app is a client-rendered UI on top of that JSON API; it holds no business
logic of its own. (The Flask backend was removed; see docs/rust-migration.md.)

## How it talks to portal-rs

Three different mechanisms, depending on what's being called, because a
naive one-size-fits-all proxy doesn't work here:

- **`proxy.ts`** (Next.js 16's `middleware.ts` replacement) routes by METHOD,
  not by path: every non-GET/HEAD request is rewritten straight to portal-rs
  *before* Next's own router runs — except the four SSE paths below, which
  have their own Route Handlers. Without this, a POST to a path that is also
  a page (`/login`, `/keys`, `/request`) would silently hit Next's own cached
  page markup instead of ever reaching portal-rs — the bug that motivated this
  file existing at all. `proxy.ts` also denies `/internal/*` outright (404) —
  that prefix is Traefik's forwardAuth channel and is never called through
  the public frontend — and sets the security headers on Next-served pages:
  a per-request nonce CSP (`script-src 'nonce-...' 'strict-dynamic'`, which
  is why every page here is forced to render dynamically, see
  `app/layout.tsx`'s `export const dynamic`), plus HSTS,
  `X-Content-Type-Options`, `X-Frame-Options: DENY` and `Referrer-Policy`,
  matching what portal-rs sets on its own responses.
- **`next.config.ts`**'s `rewrites().fallback` catches everything else that
  isn't a known Next.js route — the `/api/*` JSON endpoints, admin action
  routes, etc. — and forwards it to portal-rs as-is.
- **Dedicated Route Handlers** (`app/playground/chat/route.ts`,
  `app/support/chat/route.ts`, `app/admin/runner/stream/route.ts`,
  `app/api/ocr/extract/route.ts`) exist
  because both mechanisms above were confirmed — by timing actual SSE chunk
  arrivals — to buffer a streamed response entirely before forwarding it,
  even though portal streams token-by-token correctly. These manually pipe
  `upstream.body` through a `Response`, which Next.js genuinely streams. See
  `lib/sseProxy.ts` for the shared connect-timeout / idle-timeout logic.
  The OCR page (`app/(app)/ocr/`) uses the same SSE-over-POST pattern for
  its multipart upload (`lib/api.ts`'s `streamOcr`) — it's a `fetch()` with a
  `FormData` body read manually via `readSSE`, not `EventSource` (which can't
  send a body), rendered live with `@astryxdesign/core/Markdown`'s
  `isStreaming` mode.

`BACKEND_URL` (env var) is the only place the backend's address is configured.
Docker-compose sets it to the `portal-rs` service; the fallback default is
`http://portal-rs:<PORTAL_RUST_PORT or 5100>`, and local dev can point it at a
portal-rs instance running outside Docker.

## Auth model

There's no session state on the Next.js side. Every authenticated fetch goes
out with `credentials: "include"` (see `lib/api.ts`'s `authFetch`) so the
browser attaches the portal's session cookie directly. A `401` means "not logged
in" and redirects to `/login`; a `403` means "logged in, not allowed"
(`ForbiddenError`) and the calling page is expected to render its own
"access denied" state instead — see `app/(app)/admin/page.tsx` for the
pattern. CSRF tokens are fetched once per page load (`lib/useCsrf.ts`) and
sent back as `X-CSRFToken` on every mutating request.

## Development

```bash
npm install
npm run dev          # http://localhost:3000, Turbopack
```

For real data during local dev, either point `BACKEND_URL` at a reachable
portal-rs instance, or run the whole stack via `docker compose up` from the repo
root and hit the container directly.

```bash
npm run lint          # eslint
npx tsc --noEmit       # typecheck (no bundled `tsc` script)
npm run build          # production build; also type-checks
```

> This Next.js version has real breaking changes from what you might expect
> (`middleware.ts` → `proxy.ts`, CSP nonce plumbing, etc.) — see
> `node_modules/next/dist/docs/` for the version actually installed before
> assuming familiar behavior.

## UI conventions (Astryx)

This app has no StyleX/Tailwind compiler wired in — styling is component
props first, then plain `style={{}}`/`className` with CSS custom properties
(`var(--color-*)`, `var(--spacing-*)`), never raw hex/px. Layout is built
entirely from Astryx components (`AppShell`, `SideNav`, `Layout`, `Stack`,
`Grid`, …) — no bare `<div>` for structure. Before adding UI, `npx astryx
build "<idea>"` finds the closest existing template/block instead of
hand-rolling it. Full conventions are in `AGENTS.md`.

The UI supports **English and French**, toggled from Settings → Appearance
(persisted to `localStorage` and synced to the account's saved preference via
`/api/whoami` / `/settings/appearance`). English is the default for any
account with no saved preference. Translation is deliberately low-tech:
`lib/i18n.tsx`'s `useT()` hook takes the French string used in the JSX as its
own dictionary key (`t("Chercher un modèle")`), and looks it up in a flat
`EN` dictionary; a key with no English entry silently falls back to the
French original instead of showing a broken key name. A handful of dynamic,
backend-generated strings with a small fixed set of possible values (ranking
period labels, usage-limit labels) are translated the same way — the backend
stays French-only and the frontend maps the known literal values it can send.

## Structure

```
app/
├── layout.tsx                    # root layout; force-dynamic (required for CSP nonces)
├── theme-provider.tsx             # light/dark + language, follows the browser/localStorage by default
├── login/page.tsx                 # LDAP + SSO, both shown directly (no toggle)
├── (app)/                         # authenticated pages, shared AppShell + SideNav
│   ├── layout.tsx                 # nav, theme toggle, logout
│   ├── page.tsx                   # home: server stats, active model, usage chart
│   ├── playground/                # streaming chat against the active model
│   ├── ocr/                       # OCR: upload/extract, streamed, bounding-box zone view
│   ├── video/                     # video generation (MiniMax H3, text- or image-driven)
│   ├── voice/                     # voice cloning (Qwen3-TTS default, Chatterbox fallback);
│   │                              #   mic recording or file upload; page adapts to the loaded
│   │                              #   engine; audio served by portal at /voice/audio/<job id>
│   ├── support/                   # streaming chat with the Support assistant (tool-calling)
│   ├── image/, memory/      # generation pages + the memory graph
│   ├── keys/, search/, ranking/, request/, users/, admin/
│   └── _components/
│       ├── SettingsDialog.tsx     # account/usage/keys/appearance/MCP/skills, incl. the language toggle
│       └── DictateButton.tsx      # mic → transcription button, shown on Playground/Voice/Video
├── api/ocr/extract/route.ts       # SSE proxy for the OCR multipart upload (see above)
├── playground/chat/route.ts       # SSE proxy (see above)
├── support/chat/route.ts          # SSE proxy
└── admin/runner/stream/route.ts   # SSE proxy (live vLLM launch logs)
lib/
├── api.ts        # authFetch, getJSON, postForm, streamChat, streamSupportChat, streamOcr
├── sseProxy.ts   # shared proxySSE/proxySSEGet used by the route handlers above
├── i18n.tsx      # useT()/useLang() — see "UI conventions" above
├── audioRecorder.ts   # mic capture: MediaRecorder emits WebM/Opus, which neither the
│                      #   voice models nor Whisper accept, so it decodes and re-encodes a
│                      #   24 kHz mono WAV in-browser (no added dependency)
├── useDictation.ts    # shared live-dictation hook (Playground/Voice/Video): polls the ASR
│                      #   sidecar, re-transcribes the whole buffer, cancellable on send
├── useCsrf.ts
├── conversations.ts   # server-persisted Playground chat history (portal-rs /api/conversations,
│                       #   /conversations); one-time migration from the old localStorage version
├── notices.ts       # dgx_notice server notices → translated UI text
├── integrationSnippets.ts   # ready-to-paste client configs for the keys panel
├── webauthn.ts      # browser-side passkey ceremony (Settings ▸ Security)
├── whoami.tsx       # authenticated-identity context (sidebar, home, admin gating)
├── skills.ts        # Claude-style skills: a /alias that preps a prompt (+ system prompt)
├── astryx-fr.json   # French strings for Astryx's own components
├── csrf.tsx · themes.ts · settings-dialog.tsx · useIsNarrow.ts ·
│   useStickToBottom.ts   # small shared utilities (CSRF context, palettes, layout hooks)
└── types.ts
proxy.ts           # method-based routing to portal-rs + nonce CSP + security headers (see above)
next.config.ts      # fallback rewrite + proxy limits, output: standalone (CSP lives in proxy.ts)
```

## Deployment

Built and run as its own Docker service (`dgx-portal-frontend` in the repo
root's `compose.minimal.yaml`), non-root, `output: "standalone"`. It owns the
platform's public port; `portal-rs` publishes only on loopback
(`127.0.0.1:5100`) and is otherwise reachable from this container over the
internal docker network.
