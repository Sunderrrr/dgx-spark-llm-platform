#!/usr/bin/env bash
# Deploy = build + replace + VERIFY. Never the first two alone.
#
# « we should have a verification pipeline whenever we change something »
# — the gap this closes is simple and it bit us: `docker compose up -d` prints
# « Started » whether the platform works or not. This refuses to call a deploy
# done until `scripts/smoke.sh` says the RUNNING service does its job, and it
# prints the rollback line when it does not.
#
#   ./scripts/deploy.sh                # portal + frontend
#   ./scripts/deploy.sh litellm searxng
# The outside world (paths, domains, bucket) comes from .env — see
# scripts/config.sh: nothing hardcoded in this script.
. "$(dirname "${BASH_SOURCE[0]}")/config.sh"

set -eu
cd ${DGX_ROOT}

SERVICES=${*:-"portal-rs dgx-portal-frontend"}

# The gateway container runs as the image's uid (65532) since 1.110: it must be
# able to write its log and its in-flight database, both on the shared runtime
# directory. Done before recreating the container, so a rebuild cannot bring the
# crash loop back ("can't create /run/dgx/litellm.log").
# Two owners, two purposes: the gateway's state (uid 65532) and the validation
# control directory, which belongs to root and to the portal (uid 10001) — the
# gateway used to mount the whole tree and could therefore write the file that
# starts a ROOT validation run (audit run-6, M3).
# runtime/litellm is 2770 65532:10001: the gateway (uid 65532) writes, the
# portal (uid 10001) reads. Setgid + group 10001 makes new files group-readable
# by the portal; the callback's 0640 keeps aliases/account names out of other
# users' reach. The validation directory below stays separate.
install -d -m 2770 -o 65532 -g 10001 runtime/litellm 2>/dev/null || true
touch runtime/litellm/litellm.log runtime/litellm/inflight.db
chown 65532:10001 runtime/litellm/litellm.log runtime/litellm/inflight.db 2>/dev/null || true
chmod 640 runtime/litellm/inflight.db runtime/litellm/litellm.log 2>/dev/null || true
# 3770 = setgid (new files belong to group 10001 so the portal can read the
# log) + sticky (the portal may create/remove its own demande.txt, but cannot
# unlink or replace the root-owned courante.log). 0770 had no sticky bit and
# the portal could forge the verdict log (audit run-6). The unit's UMask=0027
# keeps the log 0640 root:10001.
install -d -m 3770 -o root -g 10001 runtime/validation 2>/dev/null || true
chown -R root:10001 runtime/validation 2>/dev/null || true
chmod 3770 runtime/validation 2>/dev/null || true
if [ -f runtime/validation/courante.log ]; then
  chown root:10001 runtime/validation/courante.log 2>/dev/null || true
  chmod 0640 runtime/validation/courante.log 2>/dev/null || true
fi


echo "· build: $SERVICES"
# The heap is capped in the Dockerfile: a build must never push the served
# model into swap (docs/deployment.md: any heavy build is memory-capped).
# shellcheck disable=SC2086
docker compose build $SERVICES

echo "· replace and wait for readiness"
# shellcheck disable=SC2086
docker compose up -d --wait --wait-timeout 240 $SERVICES

echo "· verifying the running service"
if ./scripts/smoke.sh; then
  echo
  printf '\033[32m✓ Deploy done and verified.\033[0m\n'
else
  echo
  printf '\033[31m✗ The deploy changed something that breaks.\033[0m\n'
  printf '   Roll back: git checkout <commit> && ./scripts/deploy.sh %s\n' "$SERVICES"
  exit 1
fi
