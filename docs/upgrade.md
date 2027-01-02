# Upgrade and rollback

How to move a running platform to a new release without losing data or taking
the served chat model down with it. For installing, see [deployment](deployment.md);
for what a release contains, [release](release.md).

## Before upgrading

1. **Read the release notes** (`CHANGELOG.md` + the GitHub Release). Check for
   manual steps (new `.env` keys, unit changes, image changes).
2. **Back up.** The nightly `dgx-backup` archive is not a substitute for a
   backup taken right before a schema change:
   ```bash
   ./scripts/backup.sh        # Postgres dump, portal SQLite snapshot, .env, secrets, compose files
   ```
   Confirm the archive and its `.sha256` exist in the configured destination.
   The `portal.db` snapshot uses SQLite's online backup API; never `cp` a live
   database.
3. **Note the current versions:** `docker compose images` (or `docker ps
   --format '{{.Names}} {{.Image}}'`) and `git rev-parse HEAD`. The deployed
   image digests are your rollback targets.
4. **Do not restart the chat model.** Compose upgrades touch the portal, API
   gateway, database and optional services; the host runner and its served
   engine have a separate lifecycle. If a release changes `vllm-runner` or a
   sidecar wrapper, schedule the model-relaunch window explicitly.

## Get the new code and images

```bash
git fetch --tags
git checkout vX.Y.Z              # or the release commit on master
./scripts/validate.sh            # after code changes, before/after deploying (see below)
```

With published images (`compose.release.yaml`):

```bash
export DGX_IMAGE_NAMESPACE=<dockerhub-account>
export DGX_IMAGE_TAG=vX.Y.Z
docker compose -f compose.yaml -f compose.release.yaml pull --ignore-buildable
```

`--ignore-buildable` skips `dgx-d1-decisions`, which has no published image yet
and is built locally; the pull otherwise fails on it.

Or build locally (source installs):

```bash
docker compose build            # portal, frontend, decisions (heavy; memory-capped builds)
```

## Apply

Keep the release override on the `up` command too — dropping it makes Compose
use the local `build:` sections and the local image names instead of the pulled
references:

```bash
# Full stack (or `-f compose.minimal.yaml` for the minimal one)
docker compose -f compose.yaml -f compose.release.yaml up -d --wait
./scripts/smoke.sh
./scripts/doctor.sh
```

For a local build, drop the override:

```bash
docker compose up -d --wait
./scripts/smoke.sh
./scripts/doctor.sh
```

`up -d --wait` waits for the declared healthchecks (LiteLLM, portal, frontend,
Postgres, gateway; search/decisions when present) instead of a fixed sleep.
`scripts/deploy.sh` does build + replace + wait + smoke for the local build
workflow; use it when you changed code rather than a published tag.

The chat model keeps serving while the portal/gateway containers are recreated;
in-flight generations through LiteLLM are interrupted briefly, as with any
gateway restart. Schedule the upgrade outside long-running generations.

### Schema changes

- **LiteLLM (PostgreSQL)** runs its Prisma migrations at startup. They are
  usually backward-compatible, but not guaranteed reversible.
- **portal-rs (SQLite)** applies its embedded migrations at startup.
- **An image rollback does not roll back a schema migration.** If a release
  migrated the database and you must return to the previous version, restore the
  backup (Postgres + portal SQLite) first, then roll the images back.

## Verify

- `docker compose ps` — all expected services `running` / `healthy`.
- `./scripts/doctor.sh` — configuration, network, containers, optional runner and
  Traefik drift.
- `./scripts/smoke.sh` — login, unauthenticated API refusal, runner reachability,
  a real generation, web search, LiteLLM liveliness.
- `./scripts/validate.sh` — full code + running-service gate.
- `./scripts/check-traefik-drift.sh` — when an external Traefik/TMA manages the
  edge.

## Rollback

1. **Check whether the schema must be restored first.** An image rollback does
   not roll back a migration. If the release migrated the database incompatibly,
   stop the services that write to it and restore the pre-upgrade archive
   **before** starting any previous image:
   ```bash
   # Stop the writers, not postgres: pg_restore/psql need the server up.
   docker compose stop dgx-portal-frontend portal-rs litellm
   # restore the Postgres dump into the running postgres, then the portal SQLite
   # file (scripts/backup.sh writes the archive and its digest; restore drills
   # are described in operations.md). Never write the SQLite file under a
   # running portal-rs, and never start the previous images before the restore
   # is done.
   ```
   A compatible migration needs no restore; the next step keeps its data.
2. **Images/compose:** check out the previous tag, point `DGX_IMAGE_TAG` at it
   (it still holds the tag being rolled back otherwise) and bring the previous
   images back:
   ```bash
   git checkout vX.Y.Z-1
   export DGX_IMAGE_TAG=vX.Y.Z-1   # the version being restored, not the new one
   docker compose -f compose.yaml -f compose.release.yaml pull --ignore-buildable
   docker compose -f compose.yaml -f compose.release.yaml up -d --wait
   ```
   Or, for a local build, `git checkout <previous-commit> && ./scripts/deploy.sh`.
3. **Host units / wrappers:** if `install.sh` or the unit set changed, re-run
   `sudo ./install.sh` from the previous checkout to reinstall the old units.
   Moving `systemd/` sources (repository layout) requires a reinstall; installed
   units are only refreshed by `install.sh`.
4. **Re-verify** with `smoke.sh` and `doctor.sh`.

## Notes for this host

- `d1-decisions` moved from a systemd unit into the full Compose stack. An
  upgrade from a version that still ships `systemd/d1-decisions.service`:
  `install.sh` disables and removes the old unit, and `docker compose up -d d1-decisions`
  starts the Compose service. The old container was on port `172.19.0.1:8002`
  too; do not run both.
- Traefik is external. Compose never restarts it; route changes are hot-reloaded
  and Traefik Manager owns the live file on the reference host (see
  [traefik](traefik.md)).
