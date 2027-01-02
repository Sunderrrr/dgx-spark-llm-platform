# Traefik integration

The platform does not ship Traefik inside its Compose stack. An existing Traefik
(or another TLS reverse proxy) terminates TLS and forwards to the Compose
services over the shared Docker network. This page documents the contract, the
reference fragment, the Traefik Manager caveat, and the checks to run after an
edge change.

A sanitized platform-only fragment lives in
[`deploy/traefik/routes.platform.example.yml`](../deploy/traefik/routes.platform.example.yml).
The live file (`/opt/traefik/dynamic/routes.yml` on the reference host) is
operator-owned and is **not** in this repository.

## Exposure model

- **Portal hostname** (`DGX_WEB`, e.g. `dgx.example.org`): behind Cloudflare,
  then Traefik, then `dgx-portal-frontend:3000`.
- **API hostname** (`DGX_API`, e.g. `api.example.org`): **direct HTTPS to
  Traefik** (TLS at the edge), then `/v1/*`, `/models` and health probes go to
  `litellm:4001`. The LiteLLM admin UI, login/SSO, OAuth/OIDC/MCP discovery,
  Swagger/Scalar/OpenAPI, `/routes` and `/public/*` are **not** public: the
  `api-ops` router restricts them to operator networks.
- **Metrics** (`/metrics`): public router protected by the IP allowlist and the
  portal maintenance gate; LiteLLM still requires its bearer token.
- **Maintenance gate**: Traefik `forwardAuth` calls
  `http://portal-rs:5100/internal/authcheck`. `portal-rs` only trusts requests
  from the Compose subnet (`172.19.0.0/16`) or loopback; changing the subnet or
  the `portal-rs` DNS name silently breaks the gate.

`DGX_WEB` and `DGX_API` are defined in `.env`. The portal hostname is the only
one that traverses Cloudflare; do not route the API through it.

## Network and DNS contract

Traefik must be attached to the Compose project network **`ai-platform_default`**
(subnet `172.19.0.0/16`, created by `install.sh` on a fresh install). The
platform Compose files pin the project name to `ai-platform`; keep the checkout
directory name independent of it.

Traefik upstreams and the maintenance gate resolve these Compose **service**
names (Docker DNS), not container names:

| Upstream | Service / DNS | Port | Used by |
|---|---|---|---|
| Portal | `dgx-portal-frontend` | 3000 | router `dgx` |
| Gateway | `litellm` | 4001 | routers `api`, `api-ops`, `metrics-guard` |
| Maintenance gate | `portal-rs` | 5100 | middleware `maintenance-authcheck` (`/internal/authcheck`) |

Renaming a **container** (`container_name: dgx-portal-rs` vs `portal-rs`) does
not change these DNS names. Renaming a **service** does: if that ever happens,
add `aliases: [old-name]` on the network and update Traefik in the same change.

The host-local middleware `ipallowlist-public` / `ipallowlist-private`, the
Cloudflare WARP plugin, ACME and TLS settings are operator configuration and
are intentionally absent from the repository fragment.

`portal-rs` listens on **5100** (published on loopback as `127.0.0.1:5100`).
That port is part of the edge/firewall contract: `maintenance-authcheck` targets
`http://portal-rs:5100/internal/authcheck` and `ocr-restrict.sh` drops that
destination from the OCR network. Do not make it configurable without updating
both.

## Required middlewares

The fragment references these middleware names; define them in the operator
Traefik configuration (or Traefik Manager):

| Middleware | Role |
|---|---|
| `api-headers` | HSTS (1 year, includeSubDomains), `Referrer-Policy: no-referrer`, `Permissions-Policy`; LiteLLM also emits HSTS/CSP `frame-ancestors 'none'`/X-Frame-Options/nosniff itself |
| `ipallowlist-public` | Cloudflare ranges + operator LAN/VPN/loopback — portal and `/metrics` |
| `ipallowlist-private` | LAN/VPN/loopback only — `api-ops` (unused LiteLLM surfaces) |
| `cloudflarewarp` | Optional WARP compatibility plugin (remove from router lists if the plugin is not installed) |
| `maintenance-authcheck` | `forwardAuth` → `http://portal-rs:5100/internal/authcheck` |

Do not restore the removed geoblock/fail2ban/operator-specific edge middlewares;
they were deliberately dropped. Do not add compression or buffering in front of
the chat/voice/video streams.

## Integration with an existing Traefik (file provider)

This is the mode used on the reference host.

1. Attach Traefik to `ai-platform_default` (if it is not already). Nothing else
   in the platform needs to be exposed.
2. Merge the four routers and two services from
   `deploy/traefik/routes.platform.example.yml` into the Traefik dynamic
   configuration, replacing `dgx.example.org` / `api.example.org` with the
   values of `DGX_WEB` / `DGX_API` and keeping the middleware names above.
3. **On a host where Traefik Manager owns `routes.yml`, apply the change
   through Traefik Manager.** Hand edits are not durable: the agent rewrites
   the file. Traefik Manager has no Docker socket and cannot restart Traefik.
4. No restart is needed for route/middleware changes (file watch + hot reload).
   Static Traefik settings (provider, entrypoints, plugins, network) require a
   restart/recreate and affect every site behind it — schedule that separately.
5. Run the drift check after every sync:
   ```bash
   ./scripts/check-traefik-drift.sh
   ```
   It compares the live routers/services/middlewares, `api-ops` priority
   (`1000`), the `maintenance-authcheck` target and the upstream URLs; it never
   writes the file. Override the path with `TRAEFIK_ROUTES_YML=…`.

The `api-ops` router **must** keep `priority: 1000` (above `api`), otherwise
the public `api` router can swallow admin/OAuth/MCP paths again.

## Optional: Docker labels (not used on the reference host)

If you run a dedicated Traefik with the Docker provider and **no** file-provider
manager, you may express the same four routers as labels on
`dgx-portal-frontend` and `dgx-litellm`, on a shared network. This mode is not
the default: on the reference host Traefik Manager writes the file, and running
both providers would create two sources of truth (and a Docker socket would be
a new security surface). If you choose labels, keep the same upstream names,
middleware policy and priority rule, and do not enable it alongside Traefik
Manager.

A fresh deployment that wants to test labels should use its own Traefik
project; the platform Compose files stay unchanged. The file-provider fragment
is the supported reference path.

## Streaming, uploads and timeouts

The platform has long-lived SSE streams and large uploads:

- Next.js proxy: **20 MB** body limit, **300 s** timeout.
- `portal-rs`: **16 MB** body limit.
- Chat, voice and video responses are streaming or long-lived HTTP calls.

Traefik defaults are compatible (no request-size cap, no buffering), provided
you do not add a compression middleware or a short `responseHeaderTimeout` on
the platform services. If you add a custom `serversTransport`, keep
`responseHeaderTimeout` at `0s` (or well above 300 s) and leave `flushInterval`
at `auto`/a few milliseconds. Validate before exposing:

```bash
# SSE chat: start a streaming request and confirm tokens arrive over time
curl -N -H "Authorization: Bearer $KEY" -H 'Content-Type: application/json' \
  -d '{"model":"auto-model","stream":true,"messages":[{"role":"user","content":"count to 20"}]}' \
  "https://$API_HOST/v1/chat/completions"

# Upload path (portal, authenticated): a ~20 MB file must go through
# Metrics refusal through the public edge
curl -s -o /dev/null -w '%{http_code}\n' "https://$API_HOST/metrics"   # expect 403
```

## Troubleshooting

| Symptom | Likely cause |
|---|---|
| Maintenance mode returns 403 everywhere | `maintenance-authcheck` cannot reach `portal-rs:5100` (wrong network, renamed service, changed subnet) or the `portal-rs` source is outside `172.19.0.0/16` |
| `/v1/*` returns 404 from Traefik | `api` router missing, wrong host, or `api-ops` rule too broad |
| Admin UI/OAuth paths become public | `api-ops` missing or its priority is not above `api` |
| SSE stalls behind Traefik | compression/buffering middleware, or a short `responseHeaderTimeout` in a custom `serversTransport` |
| `.well-known` / MCP discovery returns 200 publicly | `api-ops` not applied (must be private-only) |
| Route changes disappear | Traefik Manager rewrote `routes.yml` from its own source; port the rule into Traefik Manager |

## Host-local invariants

- `ai-platform_default` on `172.19.0.0/16`; `portal-rs` loopback-only on the host;
  sidecars never attached to `ai-platform_default` or Traefik networks.
- `api-ops` priority `1000`; HSTS/headers; `/metrics` guard; maintenance gate.
- `traefik` / `traefik-manager-agent` are external projects: do not add them to
  the platform Compose stack, and never restart Traefik for a route-only change.
- The platform's `compose.yaml` does not publish Traefik ports; `install.sh`
  does not manage Traefik.
