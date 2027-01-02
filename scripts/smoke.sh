#!/usr/bin/env bash
# Post-deploy verification: does the RUNNING platform still do its job?
#
# « we should have a verification pipeline whenever we change something »
# (operator, 2026-10-09) — the pre-push gate and the CI prove the CODE is
# sound; nothing proved the PLATFORM still works after the containers moved.
# Measured gap: a change can pass 724 tests and still leave the site serving
# 500s, because the tests run against a throwaway copy, not against what is
# deployed. This closes it: five probes, each one a thing a user does.
#
# Run it by hand (`./scripts/smoke.sh`) or through `scripts/deploy.sh`, which
# refuses to call a deploy done until this returns 0.
# The outside world (paths, domains, bucket) comes from .env — see
# scripts/config.sh: nothing hardcoded in this script.
DGX_CHECK_DOMAINS=1 . "$(dirname "${BASH_SOURCE[0]}")/config.sh"

set -u

BASE=${SMOKE_BASE:-${DGX_WEB}}
API=${SMOKE_API:-${DGX_API}}
FAILED=0

ok()   { printf '  \033[32m✓\033[0m %s\n' "$*"; }
ko()   { printf '  \033[31m✗\033[0m %s\n' "$*"; FAILED=1; }

echo "· the site answers"
code=$(curl -s -o /dev/null -w '%{http_code}' -m 15 "$BASE/login")
[ "$code" = "200" ] && ok "login page (200)" || ko "login page (HTTP $code)"

echo "· the gateway answers"
code=$(curl -s -o /dev/null -w '%{http_code}' -m 15 "$API/v1/models")
# 401 is the RIGHT answer without a key: it proves the gateway is up AND that
# it refuses strangers. Anything else is a problem.
[ "$code" = "401" ] && ok "API without a key (401, as expected)" || ko "API without a key (HTTP $code, expected 401)"

# The probes run from portal-rs, the container that now answers the site: it
# sits on the same networks and carries the same upstream addresses.
# The database is the portal-rs data volume, read on the host.

echo "· the portal reaches the host engines"
# The portal's URLs target 172.19.0.1 (see the subnet note in
# compose.yaml). On another subnet the packets leave with a source the
# firewall drops, and the only symptom is « no model », with nothing logged.
# Any HTTP answer counts (the runner asks for its token): only no answer fails.
code=$(docker exec dgx-portal-rs sh -c 'curl -s -o /dev/null -w "%{http_code}" -m 5 "$VLLM_RUNNER_URL/status"' 2>/dev/null) || code=000
if [ "$code" != "000" ] && [ -n "$code" ]; then
  ok "runner reachable from the portal (HTTP $code)"
else
  gw=$(docker inspect dgx-portal-rs -f '{{range $k, $v := .NetworkSettings.Networks}}{{$k}}={{$v.Gateway}} {{end}}' 2>/dev/null)
  ko "runner unreachable from the portal — its networks: ${gw:-?} (expected a 172.19.0.1 gateway)"
fi

echo "· the model serves an answer"
# The gateway's own master key, not a user key: since the 2026-11-28 audit the
# `api_keys` values are sealed in the database (AES-256-GCM, PORTAL_DB_KEY), so
# reading one from the file no longer yields anything LiteLLM accepts. The check
# asks the gateway to reach the served model, which is the property it claims.
# config.sh exports only the DGX_* names: read the gateway key the same way docker
# compose does, from .env, and never print it.
LITELLM_MASTER_KEY=${LITELLM_MASTER_KEY:-$(grep -E '^LITELLM_MASTER_KEY=' "$DGX_ROOT/.env" 2>/dev/null | cut -d= -f2-)}
BODY='{"model":"auto-model","messages":[{"role":"user","content":"say ok"}],"max_tokens":6}'
code=$(printf 'Authorization: Bearer %s\n' "$LITELLM_MASTER_KEY" | docker exec -i dgx-portal-rs sh -c \
  'IFS= read -r H; curl -s -o /dev/null -w "%{http_code}" -m 90 -H "$H" -H "Content-Type: application/json" -d "$1" "$LITELLM_URL/v1/chat/completions"' \
  sh "$BODY" 2>/dev/null) || code=000
[ "$code" = "200" ] && ok "a real key generates an answer (200)" || ko "generation fails (HTTP $code)"
unset LITELLM_MASTER_KEY

echo "· web search finds something"
# SearXNG, asked the way the portal asks it (websearch.rs). crawl4ai is not probed.
# The minimal stack (compose.minimal.yaml) has no SearXNG; skip the probe there
# instead of failing a healthy minimal deployment.
# Container existence, not running state: a present-but-stopped searxng must
# still fail the probe (a minimal stack has no dgx-searxng container at all).
if docker inspect dgx-searxng >/dev/null 2>&1; then
  if docker exec dgx-portal-rs sh -c 'curl -s -m 15 -G "$SEARXNG_URL/search" --data-urlencode q=test -d format=json -d language=fr' 2>/dev/null \
      | python3 -c 'import json, sys; sys.exit(0 if json.load(sys.stdin).get("results") else 1)' >/dev/null 2>&1; then
    ok "SearXNG returns results"
  else
    ko "web search returns nothing"
  fi
else
  echo "  – searxng not running (minimal stack): web-search probe skipped"
fi

echo "· the services answer"
code=$(docker exec dgx-portal-rs sh -c 'curl -s -o /dev/null -w "%{http_code}" -m 10 "$LITELLM_URL/health/liveliness"' 2>/dev/null) || code=000
[ "$code" = "200" ] && ok "litellm (200)" || ko "litellm does not answer (HTTP $code)"

if [ "$FAILED" -eq 0 ]; then
  echo
  printf '\033[32m✓ The platform answers as expected.\033[0m\n'
else
  echo
  printf '\033[31m✗ One or more checks fail — do not announce the deploy.\033[0m\n'
fi
exit $FAILED
