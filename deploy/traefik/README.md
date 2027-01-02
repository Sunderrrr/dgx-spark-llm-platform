# Traefik integration

The platform does not run Traefik itself. On a deployment, an existing Traefik
(or another TLS reverse proxy) terminates TLS and forwards to the Compose
services over the `ai-platform_default` network.

- `routes.platform.example.yml` — a sanitized platform-only fragment for a
  Traefik v3 **file provider**: four routers (`dgx`, `api`, `api-ops`,
  `metrics-guard`) and two services (`dgx-portal-frontend:3000`,
  `litellm:4001`).
- `docs/traefik.md` — the full integration guide: exposure model, middlewares,
  maintenance forwardAuth, body/streaming limits, Traefik Manager caveat,
  optional Docker-label mode, and troubleshooting.
- `scripts/check-traefik-drift.sh` — read-only check that the live route file
  still matches the platform contract (router names, upstreams, middlewares,
  priority, forwardAuth target). Run it after every Traefik Manager sync.

Do not enable the Traefik Docker provider on a host where Traefik Manager owns
`/opt/traefik/dynamic/routes.yml`: two providers would become two sources of
truth, and editing that file by hand is not durable.
