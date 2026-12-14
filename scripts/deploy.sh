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
# 0755/0644 on the in-flight database: the gateway (65532) writes it and the
# portal (10001) READS it, so the directory has to be traversable by both. The
# validation directory below stays closed — that is the point of the split.
install -d -m 0755 -o 65532 -g 65532 runtime/litellm 2>/dev/null || true
touch runtime/litellm/litellm.log runtime/litellm/inflight.db
chown 65532:65532 runtime/litellm/litellm.log runtime/litellm/inflight.db 2>/dev/null || true
chmod 644 runtime/litellm/inflight.db 2>/dev/null || true
chmod 664 runtime/litellm/litellm.log 2>/dev/null || true
install -d -m 0770 runtime/validation 2>/dev/null || true
chown -R root:10001 runtime/validation 2>/dev/null || true
chmod 0770 runtime/validation 2>/dev/null || true


echo "· build: $SERVICES"
# The heap is capped in the Dockerfile: a build must never push the served
# model into swap (CLAUDE.md, « Any heavy build is memory-capped »).
# shellcheck disable=SC2086
docker compose build $SERVICES

echo "· replace"
# shellcheck disable=SC2086
docker compose up -d $SERVICES

echo "· waiting for it to come back"
sleep 10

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
