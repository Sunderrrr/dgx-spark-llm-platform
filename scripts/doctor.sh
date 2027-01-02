#!/usr/bin/env bash
# Read-only preflight / health check: is this checkout ready to run, and is
# the running stack healthy? Never writes, never restarts, never prints secrets.
#
#   ./scripts/doctor.sh
#   make doctor
#
# Exit status: 0 when every REQUIRED check passes, 1 otherwise. Optional
# components (web search, decisions, runner, Traefik, sidecars) are reported as
# warnings when absent, because the minimal stack does not include them.
set -u
cd "$(dirname "$0")/.." || exit 2

ok()   { printf '  \033[32m✓\033[0m %s\n' "$*"; }
warn() { printf '  \033[33m!\033[0m %s\n' "$*"; }
bad()  { printf '  \033[31m✗\033[0m %s\n' "$*"; FAILED=1; }
FAILED=0

echo "== environment =="
if [ -f .env ]; then ok ".env present"; else bad ".env missing (run ./setup.sh or ./install.sh)"; fi
if command -v docker >/dev/null 2>&1; then ok "docker CLI present"; else bad "docker CLI missing"; fi
if docker compose version >/dev/null 2>&1; then ok "docker compose present"; else bad "docker compose plugin missing"; fi

echo "== configuration =="
if [ -f .env ]; then
  for key in DGX_WEB DGX_API POSTGRES_PASSWORD LITELLM_MASTER_KEY RUNNER_TOKEN SEARXNG_SECRET; do
    val=$(sed -n "s/^${key}=//p" .env | tail -1)
    case "$val" in
      ''|*changeme*) bad "$key is empty or still the sample value" ;;
      *) ok "$key is set" ;;
    esac
  done
  for f in searxng/settings.yml secrets/crawl4ai_token; do
    if [ -s "$f" ]; then ok "$f present"; else warn "$f missing (needed by web search / setup.sh)"; fi
  done
  if [ -s secrets/hf_token ]; then ok "secrets/hf_token present (gated model search)"; else warn "secrets/hf_token absent (anonymous Hugging Face search only)"; fi
fi

echo "== compose =="
if [ -f compose.yaml ] && [ -f compose.minimal.yaml ]; then ok "compose.yaml + compose.minimal.yaml present"; else bad "compose files missing"; fi
if docker compose config -q 2>/dev/null; then ok "full compose configuration valid"; else bad "docker compose config failed"; fi
if docker compose -f compose.minimal.yaml config -q 2>/dev/null; then ok "minimal compose configuration valid"; else bad "minimal compose config failed"; fi
project=$(docker compose config 2>/dev/null | sed -n 's/^name: //p' | head -1)
if [ "$project" = "ai-platform" ]; then ok "compose project pinned to ai-platform"; else warn "compose project name is '${project:-unknown}' (expected ai-platform)"; fi

echo "== network and state =="
sub=$(docker network inspect ai-platform_default -f '{{range .IPAM.Config}}{{.Subnet}}{{end}}' 2>/dev/null || true)
case "$sub" in
  *172.19.0.0/16*) ok "ai-platform_default present with 172.19.0.0/16" ;;
  '') warn "ai-platform_default absent (fresh install: start the stack once)" ;;
  *) bad "ai-platform_default subnet is $sub, expected 172.19.0.0/16 (portal cannot reach the host runner)" ;;
esac
for v in ai-platform_portal_data ai-platform_postgres_data; do
  if docker volume inspect "$v" >/dev/null 2>&1; then ok "volume $v present"; else warn "volume $v absent (fresh install)"; fi
done

echo "== core containers =="
check_container() {
  local name="$1" required="$2" status health
  status=$(docker inspect -f '{{.State.Status}}' "$name" 2>/dev/null || true)
  if [ -z "$status" ]; then
    if [ "$required" = 1 ]; then bad "$name missing"; else warn "$name not running (optional)"; fi
    return
  fi
  health=$(docker inspect -f '{{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}' "$name" 2>/dev/null || true)
  if [ "$status" = running ] && { [ "$health" = healthy ] || [ "$health" = none ]; }; then
    ok "$name running ($health)"
  elif [ "$required" = 1 ]; then
    bad "$name status=$status health=$health"
  else
    warn "$name status=$status health=$health (optional)"
  fi
}
check_container dgx-litellm-postgres 1
check_container dgx-litellm 1
check_container dgx-portal-rs 1
check_container dgx-portal-frontend 1
check_container dgx-searxng 0
check_container dgx-crawl4ai 0
check_container dgx-d1-decisions 0

echo "== host runner (optional for the minimal stack) =="
code=$(curl -s -o /dev/null -w '%{http_code}' -m 5 http://127.0.0.1:8001/status 2>/dev/null || echo 000)
case "$code" in
  200|401) ok "vllm-runner answers on :8001 (HTTP $code)" ;;
  *) warn "vllm-runner does not answer on :8001 (HTTP $code) — no chat model can be launched" ;;
esac
if systemctl is-active --quiet vllm-runner 2>/dev/null; then ok "vllm-runner.service active"; else warn "vllm-runner.service not active (or systemd unavailable)" ; fi

echo "== Traefik routes (optional) =="
routes="${TRAEFIK_ROUTES_YML:-/opt/traefik/dynamic/routes.yml}"
if [ -f "$routes" ] && [ -x scripts/check-traefik-drift.sh ]; then
  if out=$(./scripts/check-traefik-drift.sh 2>&1); then ok "$out"; else bad "$out"; fi
elif [ -f "$routes" ]; then
  warn "Traefik route file present but scripts/check-traefik-drift.sh is not executable"
else
  warn "no Traefik route file at $routes (external edge not checked)"
fi

echo
if [ "$FAILED" -eq 0 ]; then
  printf '\033[32m✓ doctor: required checks passed.\033[0m\n'
  exit 0
fi
printf '\033[31m✗ doctor: at least one required check failed.\033[0m\n'
exit 1
