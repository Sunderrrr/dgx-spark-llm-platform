# Deployment

How to put the platform on a box and how to ship a change to it. For what the
pieces are, see [architecture](architecture.md). For the keys you fill in,
[configuration](configuration.md).

## Prerequisites

Prerequisites: a DGX Spark (or any CUDA host) with NVIDIA drivers, outbound
internet for pulling images and model weights, and — for a source checkout —
Docker with Compose, Python 3/pipx, and a Rust toolchain (`cargo`, used to build
the host runner). No account exists yet: the first visit to the portal creates
the owner account; LDAP and OIDC are optional integrations.

## One-shot bootstrap

```bash
# One-shot bootstrap: installs Docker, Python/pipx, vLLM, clones the repo,
# generates .env, installs the systemd units + firewall rules + media sidecar
# wrappers, then PRINTS the next steps — it does not start the stack itself,
# because the secrets below the bootstrap line still have to be filled in.
curl -fsSL https://raw.githubusercontent.com/Sunderrrr/dgx-spark-llm-platform/master/install.sh | sudo bash
```

## Manual install

Or manually:

```bash
git clone https://github.com/Sunderrrr/dgx-spark-llm-platform.git
cd dgx-spark-llm-platform
sudo ./install.sh          # installs packages + systemd units, generates .env
#   → then fill the remaining secrets in .env (LDAP/OIDC/SMTP/Discord)
docker compose up -d       # portal + API gateway + database + web search
```

The Compose project is pinned to `ai-platform` (`COMPOSE_PROJECT_NAME`), so the
checkout directory name does not change the networks or the volumes.

Two stacks are provided: `compose.yaml` is the full stack (portal, API gateway,
database, web search, decisions service), started with `docker compose up -d
--wait` or `make up`; `compose.minimal.yaml` is the portal + API + database only,
started with `docker compose -f compose.minimal.yaml up -d --wait` or `make
up-minimal`. The GPU runtime (chat engine, `vllm-runner`, ComfyUI, on-demand
media sidecars) remains host-managed. Edge integration is documented in
[traefik](traefik.md).

To run published images instead of building locally, add the release override
(`docker compose -f compose.yaml -f compose.release.yaml up -d --wait`; see
[release](release.md) and [upgrade](upgrade.md)).

Then open the portal at `http://127.0.0.1:5000` on the host (or your HTTPS
domain behind Traefik; set `DGX_WEB_PUBLISH=5000` only for direct LAN access),
go to **Admin**, and launch a model from the catalog.

`install.sh` (via `setup.sh`) generates the random secrets. The rest of `.env` is
filled in by hand — see [configuration](configuration.md). The install scripts are
**tested, not just syntax-checked** (2026-10-02): `setup.sh` runs for real in a
throwaway copy (fresh / idempotent rerun / artifact repair) and `install.sh` runs
end to end in a throwaway Ubuntu container (real apt + get.docker.com + visudo,
stubbed `systemctl`/`vllm`). The recreate scripts are A/B'd old-vs-new with
logging stubs for `docker`/`iptables` — commands and generated files must match.

## Shipping a change to a running box

```bash
./scripts/deploy.sh                # portal + frontend
./scripts/deploy.sh litellm searxng
```

**Deploy = build + replace + VERIFY — never the first two alone.** The gap this
closes is simple and it bit us: `docker compose up -d` prints « Started » whether
the platform works or not. `deploy.sh` rebuilds the named services, replaces
them, waits for the remount, then runs [`scripts/smoke.sh`](../scripts/smoke.sh)
against the **running** service; on failure it prints the rollback line
(`git checkout <commit> && ./scripts/deploy.sh <services>`) and exits non-zero.

Two rules that are not obvious:

- **Deploying = rebuilding the image**: the portal code is not mounted, so
  `build` then `up -d`, never `restart`. The same holds for the frontend.
- **`docker compose up -d <svc>` does NOT recreate a container whose definition
  has not changed**: a modified mounted file stays invisible, the module having
  been imported at startup. To reload a mounted file, `docker compose restart <svc>`.

Any heavy build is memory-capped while the model is loaded (the frontend image's
`next build` runs while the chat model occupies ~110 GiB of the 121, and an
uncapped build can push the kernel into swapping — the OOM-killer then picking
the biggest RSS, i.e. the SERVED model). The Dockerfile therefore caps the heap
(`ARG NODE_HEAP_MB`, default 2560): a cap turns an unbounded risk into a bounded
build failure. Raise it via `--build-arg NODE_HEAP_MB=…`.

## First launch

Once the stack is up: **Admin → Launch**, pick a model from the catalog. The
runner downloads the weights on first launch and starts the engine — see
[operations](operations.md) for engines, auto-resume and the model notes.

## Where the host state lives

Installed outside the repository by `install.sh` (see
[architecture → Repository layout](architecture.md#repository-layout) for the
tracked sources): the systemd units (`vllm-runner.service`, the firewall units,
the sidecar recreate wrappers in `/usr/local/sbin/`, the `sudoers` fragments in
`/etc/sudoers.d/vllmrunner-*`), and the firewall rules. Upgrading the box means
re-running `install.sh`; the units are idempotent.
