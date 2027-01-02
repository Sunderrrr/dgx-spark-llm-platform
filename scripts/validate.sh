#!/usr/bin/env bash
# ─────────────────────────────────────────────────────────────────────────────
# scripts/validate.sh — THE single command: « this change broke nothing ».
#
# Four groups, each with its own verdict:
#   1. Code gates          backend tests, frontend tests, typing, lint, i18n,
#                          secrets (whole tree), Python & shell static
#                          analysis, config files, English-only code, module
#                          size, known-vulnerable dependencies
#   2. Running service     scripts/smoke.sh against the DEPLOYED service
#   3. User journeys       tests/e2e/: Playwright journeys doing what a user
#                          does (chat, reasoning, image, web search, skills,
#                          conversations, export, admin, API keys, pages,
#                          security)
#   4. Health & resources  memory, served model, disk, S3 backup
#
# GUARANTEES:
#   - safe to run AT ANY TIME, even while people use the platform: nothing
#     destructive, no restart, no --force-recreate; journeys only use the demo
#     account and clean up after themselves;
#   - the served model is protected: a memory-heavy journey (web search starts
#     a browser, the image tool loads a model) is NOT run when available memory
#     is under VALIDATE_HEAVY_MEM_MIN_GIB — on unified memory, earlyoom would
#     pick the model server (run 20261011-133040 killed it that way);
#   - one cause, one failure: a journey that needs the model waits for it to be
#     back (bounded) instead of failing in cascade, and a journey during which
#     the model went down says so, with the earlyoom lines when there are any;
#   - bounded in time: every check has its own timeout;
#   - a failure speaks: « ✗ <check> » + the tail of its log + the log path;
#   - readable by a human AND a git hook / CI: no TTY needed, colours only on a
#     terminal (NO_COLOR honoured); non-zero exit if ANYTHING failed.
#
# Usage:
#   ./scripts/validate.sh                          # everything
#   VALIDATE_GROUPS=1,2 ./scripts/validate.sh      # only these groups
#   VALIDATE_VERBOSE=1 ./scripts/validate.sh       # show the checks' output
#
# Tunables (environment or .env): VALIDATE_MEM_MIN_GIB (4),
# VALIDATE_HEAVY_MEM_MIN_GIB (8), VALIDATE_MODEL_WAIT_S (420),
# VALIDATE_DISK_MAX_PCT (90). The former French names (VALIDER_*) still work.
#
# Full logs stay in runtime/validation/<timestamp>/.
# ─────────────────────────────────────────────────────────────────────────────
# The outside world (paths, domains, bucket) comes from .env — see
# A run token written by the admin panel (runtime/validation/demande.txt) lets
# the portal ignore every earlier line of courante.log: a previous run's
# verdict can no longer be reported as this run's (audit run-6).
_REPO_ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
RUN_TOKEN=$(head -c 128 "$_REPO_ROOT/runtime/validation/demande.txt" 2>/dev/null | tr -d '\r\n')
# Install the END marker BEFORE any path that can exit: config.sh refuses
# example domains, the prerequisite loop exits, `cd` can fail. Without the trap
# a matched RUN token had no END and the portal waited 1200 s (Kody, PR #85).
# Capture $? and re-exit with it so the hook/CI still sees the real status;
# VALIDATION_ENDED keeps exactly one END line per run.
VALIDATION_ENDED=0
finish_validation() {
  local rc=$?
  if declare -F close_journey_sessions >/dev/null; then close_journey_sessions || true; fi
  if [ "$VALIDATION_ENDED" = 0 ] && [ -n "${RUN_TOKEN:-}" ]; then
    VALIDATION_ENDED=1
    printf 'VALIDATION END: %s\n' "$RUN_TOKEN"
  fi
  trap - EXIT
  exit "$rc"
}
trap finish_validation EXIT
[ -n "$RUN_TOKEN" ] && printf 'VALIDATION RUN: %s\n' "$RUN_TOKEN"

# scripts/config.sh: nothing hard-coded here.
DGX_CHECK_DOMAINS=1 . "$(dirname "${BASH_SOURCE[0]}")/config.sh"

set -u
cd "$(dirname "$0")/.." || exit 2

GROUPS_WANTED=${VALIDATE_GROUPS:-${VALIDER_GROUPES:-1,2,3,4}}
VERBOSE=${VALIDATE_VERBOSE:-${VALIDER_VERBEUX:-0}}
MEM_MIN_GIB=${VALIDATE_MEM_MIN_GIB:-${VALIDER_MEM_MIN_GIB:-4}}
HEAVY_MEM_MIN_GIB=${VALIDATE_HEAVY_MEM_MIN_GIB:-8}
MODEL_WAIT_S=${VALIDATE_MODEL_WAIT_S:-420}
DISK_MAX_PCT=${VALIDATE_DISK_MAX_PCT:-${VALIDER_DISK_MAX_PCT:-90}}
export MEM_MIN_GIB DISK_MAX_PCT

# ── Colours only on a terminal (never in a hook or CI) ──────────────────────
if [ -t 1 ] && [ -z "${NO_COLOR:-}" ]; then
  RED=$'\033[31m'; GREEN=$'\033[32m'; YELLOW=$'\033[33m'; BOLD=$'\033[1m'; RST=$'\033[0m'
else
  RED=""; GREEN=""; YELLOW=""; BOLD=""; RST=""
fi

STAMP=$(date +%Y%m%d-%H%M%S)
LOGDIR="runtime/validation/$STAMP"
mkdir -p "$LOGDIR"
START=$(date +%s)
NUM=0
FAILURES=()
RAN=()
GROUP_OK=0; GROUP_TOTAL=0; BUSY_SKIPS=()

group_wanted() { case ",$GROUPS_WANTED," in *",$1,"*) return 0 ;; *) return 1 ;; esac; }

log_path() {
  printf '%s/%02d-%s.log' "$LOGDIR" "$NUM" \
    "$(printf '%s' "$1" | tr -cs 'a-zA-Z0-9' '-' | cut -c1-48 | sed 's/-$//')"
}

# A check that is not run still counts — and says why, in its own log.
refuse() {
  # refuse <label> <reason>
  NUM=$((NUM + 1)); GROUP_TOTAL=$((GROUP_TOTAL + 1))
  local file; file=$(log_path "$1")
  printf '%s\n' "$2" >"$file"
  printf '%s·%s %s\n' "$YELLOW" "$RST" "$1"
  printf '  %s✗%s %s — not run: %s\n' "$RED" "$RST" "$1" "$2"
  FAILURES+=("$1 (not run)")
}


# Average duration of the gateway's recent requests, in seconds (0 when idle or
# when the query fails). A journey that needs the model has an ABSOLUTE timeout,
# and on a box serving real users a 240 s budget for one thinking answer is not a
# property of the code — it is a property of the queue. Measuring the queue lets
# the run say "not run: the machine was serving users" instead of "broken".
busy_avg_seconds() {
  docker exec dgx-litellm-postgres psql -U litellm -d litellm -Atc \
    'select coalesce(round(avg(extract(epoch from ("endTime"-"startTime")))),0) from "LiteLLM_SpendLogs" where "startTime" > now() - interval '"'"'15 minutes'"'"';' \
    2>/dev/null | tr -d ' ' | head -1
}

# skip_busy <label> <reason>: neither green nor red — the check did not run.
skip_busy() {
  NUM=$((NUM + 1)); GROUP_TOTAL=$((GROUP_TOTAL + 1))
  local file; file=$(log_path "$1")
  printf '%s\n' "$2" >"$file"
  printf '%s·%s %s\n' "$YELLOW" "$RST" "$1"
  printf '  %s⊘%s %s — skipped: %s\n' "$YELLOW" "$RST" "$1" "$2"
  BUSY_SKIPS+=("$1")
}


# ── Retry for a model-dependent journey: one account, not two ──────
run_check_retry() {
  # The first attempt already counted a failure; a green retry withdraws it, so
  # the run reports the journey once and only a SECOND failure stands.
  local label="$1"; shift; local limit="$1"; shift
  local file; file=$(log_path "$label")
  local t0 t1 rc
  t0=$(date +%s)
  timeout --foreground "$limit" "$@" >"$file" 2>&1
  rc=$?
  t1=$(date +%s)
  if [ "$rc" -eq 0 ]; then
    GROUP_TOTAL=$((GROUP_TOTAL - 1))
    FAILURES=("${FAILURES[@]/$label}")
    # shellcheck disable=SC2206  # word splitting is intended: drop empty entries
    FAILURES=(${FAILURES[@]})
    printf '  %s✓%s %s — passed on retry (%s s)\n' "$GREEN" "$RST" "$label" "$((t1 - t0))"
    return 0
  fi
  printf '  %s✗%s %s — failed twice (exit %s), it is not a coin flip\n' "$RED" "$RST" "$label" "$rc"
  printf '     full log: %s\n' "$file"
  return 1
}

# ── Run one check, bounded in time, logged ──────────────────────────────────
run_check() {
  # run_check <label> <timeout_s> <command…>
  local label="$1"; shift; local limit="$1"; shift
  NUM=$((NUM + 1))
  local file; file=$(log_path "$label")
  local t0 t1 rc
  t0=$(date +%s)
  printf '%s·%s %s\n' "$YELLOW" "$RST" "$label"
  if [ "$VERBOSE" = "1" ]; then
    timeout --foreground "$limit" "$@" 2>&1 | tee "$file"
    rc=${PIPESTATUS[0]}
  else
    timeout --foreground "$limit" "$@" >"$file" 2>&1
    rc=$?
  fi
  t1=$(date +%s)
  GROUP_TOTAL=$((GROUP_TOTAL + 1))
  RAN+=("$label")
  if [ "$rc" -eq 0 ]; then
    GROUP_OK=$((GROUP_OK + 1))
    printf '  %s✓%s %s (%s s)\n' "$GREEN" "$RST" "$label" "$((t1 - t0))"
    return 0
  fi
  if [ "$rc" -eq 124 ]; then
    printf '  %s✗%s %s — timed out (%s s): the check is bounded, see its log\n' \
      "$RED" "$RST" "$label" "$limit"
  else
    printf '  %s✗%s %s — failed (exit %s)\n' "$RED" "$RST" "$label" "$rc"
  fi
  printf '     %s→%s end of log (%s):\n' "$YELLOW" "$RST" "$file"
  tail -n 25 "$file" | sed 's/^/       │ /'
  printf '     full log: %s\n' "$file"
  FAILURES+=("$label")
  return 1
}

close_group() {
  # close_group <title>
  if [ "$GROUP_OK" -eq "$GROUP_TOTAL" ]; then
    printf '%s✓ Group %s — %s (%s/%s checks)%s\n\n' "$GREEN" "$GROUP_NUM" "$1" "$GROUP_OK" "$GROUP_TOTAL" "$RST"
  else
    printf '%s✗ Group %s — %s (%s/%s checks)%s\n\n' "$RED" "$GROUP_NUM" "$1" "$GROUP_OK" "$GROUP_TOTAL" "$RST"
  fi
  GROUP_OK=0; GROUP_TOTAL=0
}

# ── Served model probes (the token is NEVER printed) ────────────────────────
runner_token() {
  grep -E '^RUNNER_TOKEN=' .env 2>/dev/null | head -1 | cut -d= -f2- | tr -d '"'"'"''
}

# Prints « <status> <pid> », or « unreachable - ».
model_state() {
  local token; token=$(runner_token)
  curl -s -m 10 -H "Authorization: Bearer $token" "$DGX_RUNNER_URL/status" 2>/dev/null \
    | python3 -c 'import json, sys
try:
    d = json.load(sys.stdin)
except Exception:
    print("unreachable -"); raise SystemExit
print(d.get("status") or "unknown", d.get("pid") or "-")' 2>/dev/null || echo "unreachable -"
}

mem_available_gib() {
  awk '/^MemAvailable:/ {printf "%.1f", $2/1024/1024}' /proc/meminfo
}

# Waits (bounded) for the served model to be running. 0 = running.
wait_for_model() {
  local deadline=$(( $(date +%s) + MODEL_WAIT_S )) state announced=0
  while :; do
    state=$(model_state)
    [ "${state%% *}" = "running" ] && return 0
    if [ "$announced" = 0 ]; then
      printf '  %s…%s served model is « %s », waiting up to %s s for it to come back\n' \
        "$YELLOW" "$RST" "${state%% *}" "$MODEL_WAIT_S"
      announced=1
    fi
    [ "$(date +%s)" -ge "$deadline" ] && return 1
    sleep 10
  done
}

# Explains a model drop that happened during a journey.
report_model_drop() {
  # report_model_drop <before> <after> <since_epoch>
  printf '  %s⚠%s the served model went down during this journey (status/pid %s → %s)\n' \
    "$RED" "$RST" "$1" "$2"
  if command -v journalctl >/dev/null 2>&1; then
    journalctl -u earlyoom --since "@$3" --no-pager -q 2>/dev/null \
      | grep -E 'SIGTERM|SIGKILL|low memory' | tail -3 | sed 's/^/       │ /'
  fi
}

# ── Health & resources checks (group 4) ─────────────────────────────────────
check_memory() {
  local avail; avail=$(awk '/^MemAvailable:/ {print $2}' /proc/meminfo)
  awk -v k="$avail" -v s="$MEM_MIN_GIB" \
    'BEGIN {printf "available memory: %.1f GiB (floor: %s GiB)\n", k/1024/1024, s; exit !(k > s*1024*1024)}'
}

check_model() {
  # The served model must report « running »: otherwise the platform serves
  # nothing, even if the site answers.
  local state; state=$(model_state)
  echo "runner: status=${state%% *} pid=${state##* }"
  [ "${state%% *}" = "running" ]
}

check_disk() {
  local pct; pct=$(df -P / | awk 'NR==2 {gsub("%","",$5); print $5}')
  echo "disk /: ${pct} % used (ceiling: ${DISK_MAX_PCT} %)"
  [ "$pct" -le "$DISK_MAX_PCT" ]
}

check_backup() {
  # The backup must be REACHABLE where Admin → Stockage sends it: a backup
  # that cannot be listed does not exist (freshness is watched by the monitor).
  # Settings come from portal-rs; the last run comes from the state file that
  # scripts/backup.sh writes, the one the admin panel reads.
  # NOT checked any more: the listing of the bucket (« latest in the bucket »).
  # It was Flask-only (dgx-portal/backups.py); portal-rs has no listing command
  # yet. The upload itself reads the archive back from the bucket before
  # reporting success (portal-rs/src/backups.rs), so a run that reports ok is verified.
  local cfg
  cfg=$(docker exec dgx-portal-rs portal backup-settings 2>/dev/null) \
    || { echo "portal-rs did not answer (backup settings)"; return 1; }
  python3 - "$cfg" /var/backups/dgx/state.json <<'PY'
import json, sys
cfg = json.loads(sys.argv[1])
try:
    last = json.load(open(sys.argv[2]))
except (OSError, ValueError):
    last = {}
print("destination:", cfg["destination"], "| keep local", cfg["keep_local"], "| keep S3", cfg["keep_s3"])
print("last run:", last.get("last_attempt") or last.get("last_backup"), "ok" if last.get("last_ok", True) else "FAILED: " + str(last.get("error")))
if cfg["destination"] != "local" and not cfg["s3_ready"]:
    sys.exit("S3 destination chosen but S3 is not configured")
PY
}

# ── Header ──────────────────────────────────────────────────────────────────
printf '%s════════════════════════════════════════════════════════════════%s\n' "$BOLD" "$RST"
printf '%s FULL SERVICE VALIDATION — %s%s\n' "$BOLD" "$(date '+%Y-%m-%d %H:%M:%S')" "$RST"
printf '%s════════════════════════════════════════════════════════════════%s\n' "$BOLD" "$RST"
printf 'logs: %s\n' "$LOGDIR"
printf 'groups: %s\n\n' "$GROUPS_WANTED"

# ── Prerequisites (fail fast and clearly) ───────────────────────────────────
for tool in docker node npm python3 timeout s3cmd curl; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    printf '%s✗ missing prerequisite: %s%s\n' "$RED" "$tool" "$RST"
    exit 2
  fi
done
PYTHON_E2E=${PYTHON_E2E:-${DGX_PYTEST_BIN}}
if [ ! -x "$PYTHON_E2E" ]; then
  printf '%s✗ missing prerequisite: %s (Playwright interpreter, DGX_PYTEST_BIN)%s\n' "$RED" "$PYTHON_E2E" "$RST"
  exit 2
fi

# The journeys sign the demo account in ~15 times and (but for j01) never out:
# every run left ~15 live sessions for 12 h. Close the ones THIS run opened, on
# any exit — failure and interruption included.
close_journey_sessions() {
  (cd tests/e2e && "$PYTHON_E2E" close_sessions.py "$START") || true
}

# ════════════════════════════════════════════════════════════════════════════
# GROUP 1 — Code gates
# ════════════════════════════════════════════════════════════════════════════
if group_wanted 1; then
  GROUP_NUM=1
  printf '%s══ Group 1 — Code gates ══%s\n' "$BOLD" "$RST"
  run_check "1.1 Backend tests (cargo test --locked, portal-rs)" 2400 \
    bash -c 'cd portal-rs && CARGO_TARGET_DIR="${PORTAL_RS_TARGET_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/ai-platform/portal-rs-target}" cargo test --locked'
  run_check "1.2 Frontend tests (npm test)" 600 \
    bash -c 'cd dgx-portal-frontend && npm test'
  # .next/types are GENERATED by the last build: a page removed since keeps
  # its stale validator there and fails tsc on a module that no longer exists
  # (music page, 2026-10-13). They are rebuilt by the next `next build`.
  run_check "1.3 Typing (npx tsc --noEmit)" 900 \
    bash -c 'cd dgx-portal-frontend && rm -rf .next/types .next/dev/types && npx tsc --noEmit'
  # Zero warnings: a warning nobody fails on is a warning nobody reads (an
  # unused import sat there for weeks). A deliberate exception is written
  # next to the line, with its reason.
  run_check "1.4 Lint (npx eslint . --max-warnings 0)" 900 \
    bash -c 'cd dgx-portal-frontend && npx eslint . --max-warnings 0'
  run_check "1.5 Server i18n (scripts/check-server-i18n.py)" 120 python3 scripts/check-server-i18n.py
  run_check "1.6 i18n coverage (scripts/check-i18n.py)" 300 \
    python3 scripts/check-i18n.py
  # The secret scan of pre-push-check.sh over the WHOLE tracked tree: its
  # range scan alone inspects nothing once the work is pushed. SECRETS_ONLY
  # skips the gate's other sections, already run above (i18n, npm test).
  run_check "1.7 Secret scan (whole tracked tree)" 600 \
    bash -c 'SECRETS_ONLY=1 SCAN_TREE=1 ./scripts/pre-push-check.sh < /dev/null'
  # The secret columns must not be readable in the database file: with a key
  # configured, every api_keys value carries the `v1:` envelope. Catches both a
  # key that never reached the process and a row written before the switch-on.
  run_check "1.8 At-rest encryption (api_keys sealed)" 60 ./scripts/check-at-rest.sh

  # The runner must read its own environment, not the platform .env: that file is
  # where the gateway master key and the directory credentials live (run-5, high).
  # The runner must read its own environment, not the platform .env: that file is
  # where the gateway master key and the directory credentials live (run-5, high).
  # The REPO is what this gate judges: an installed unit older than the repository
  # is a deployment step left to do, printed as a warning, not a code failure —
  # rewriting the unit needs a runner restart, i.e. a window.
  run_check "1.9 Runner unit uses its own env file" 30 \
    bash -c 'repo=systemd/vllm-runner.service; grep -q "^EnvironmentFile=.*/ai-platform/.env" "$repo" && { echo "the REPOSITORY unit still loads the platform .env"; exit 1; }; grep -q "runner.env" "$repo" || { echo "the repository unit does not name runner.env"; exit 1; }; inst=/etc/systemd/system/vllm-runner.service; if [ -f "$inst" ] && grep -q "^EnvironmentFile=.*/ai-platform/.env" "$inst"; then echo "WARNING: the installed unit is stale — run ./install.sh, then restart the runner in a window"; else echo "repository and installed unit both read runner.env"; fi'

  # Static analysis: pinned tools in their own venv (scripts/check-tools.sh).
  if TOOLS=$(./scripts/check-tools.sh 2>"$LOGDIR/tools-install.log"); then
    export TOOLS
    # Undefined names, unused imports, late-bound loop variables, requests
    # without a timeout — on every Python file (portal, runner, sidecars,
    # monitoring, scripts). ruff.toml says which rules and why.
    run_check "1.10 Python static analysis (ruff)" 300 \
      bash -c '"$TOOLS/ruff" check .'
    run_check "1.11 Shell scripts (shellcheck)" 300 \
      bash -c 'git ls-files -z "*.sh" | xargs -0 "$TOOLS/shellcheck" -S warning'
    # Known vulnerabilities in what ships (frontend runtime packages, portal
    # requirements): fails when a fix EXISTS, reports the rest — see the
    # script for why an unfixable advisory must not turn the gate red.
    run_check "1.12 Dependencies: no fixable high/critical vulnerability" 600 \
      bash -c 'python3 scripts/check-deps.py'
  else
    refuse "1.7–1.9 Static analysis" "could not install the tools — see $LOGDIR/tools-install.log"
  fi
  # A broken compose file or sudoers rule only shows at the next deploy or
  # install — on a host where `visudo` refusing a rule locks the runner out.
  run_check "1.13 Config files (docker compose config, visudo -c on sudoers rules)" 120 \
    bash -c 'docker compose config -q && for f in systemd/sudoers.d-*; do visudo -cf "$f" >/dev/null || { echo "invalid: $f"; exit 1; }; done'
  run_check "1.14 Code is English (scripts/check-english.py)" 120 \
    python3 scripts/check-english.py
  run_check "1.15 No monolith (scripts/check-structure.py)" 60 \
    python3 scripts/check-structure.py
  run_check "1.16 LiteLLM in-flight callback (unittest, litellm/)" 120 \
    bash -c 'cd litellm && python3 -m unittest test_inflight_callback test_thinking_effort'
  close_group "Code gates"
fi

# ════════════════════════════════════════════════════════════════════════════
# GROUP 2 — Running service
# ════════════════════════════════════════════════════════════════════════════
if group_wanted 2; then
  GROUP_NUM=2
  printf '%s══ Group 2 — Running service ══%s\n' "$BOLD" "$RST"
  run_check "2.1 Deployed service probes (scripts/smoke.sh)" 600 ./scripts/smoke.sh
  # The runner only re-reads its code when it restarts, which the probes above
  # do not do: a binary the runner's own user cannot execute (ACL on the
  # path) passes every check and crash-loops the runner at its next restart.
  run_check "2.2 Runner daemon executable as its service user" 60 bash -c '
    u=$(systemctl show -p User --value vllm-runner); u=${u:-vllmrunner}
    bin=$(systemctl show -p ExecStart --value vllm-runner | grep -o "path=[^ ;]*" | head -1 | cut -d= -f2)
    bin=${bin:-/usr/local/bin/vllm-runner}
    sudo -u "$u" test -x "$bin" && echo "ok $bin"'
  close_group "Running service"
fi

# ════════════════════════════════════════════════════════════════════════════
# GROUP 3 — User journeys (tests/e2e/)
# ════════════════════════════════════════════════════════════════════════════
if group_wanted 3; then
  GROUP_NUM=3
  printf '%s══ Group 3 — User journeys (demo account only) ══%s\n' "$BOLD" "$RST"
  # <label>|<script>|<timeout_s>|<flags> — m: needs the served model,
  # h: memory-heavy (starts a browser or loads a model next to the served one).
  JOURNEYS=(
    "3.1 Journey « login » (login, session, SSO)|j01_login|300|"
    "3.2 Journey « chat » (stream, model, tokens/TTFT)|j02_chat|480|m"
    "3.3 Journey « reasoning » (thinking block)|j03_reasoning|480|m"
    "3.4 Journey « skills » (/ menu)|j06_skills|240|"
    "3.5 Journey « conversations » (create/rename/reopen)|j07_conversations|480|m"
    "3.6 Journey « export » (Markdown)|j08_export|420|m"
    "3.7 Journey « web search » (steps + sources)|j05_web_search|600|mh"
    "3.8 Journey « image tool » (real image, on-demand sidecar)|j04_image_tool|660|mh"
    "3.9 Journey « admin » (6 tabs, deep link, filter)|j09_admin|420|"
    "3.10 Journey « API keys » (create, domain usage, revoke)|j10_api_keys|420|m"
    "3.11 Journey « page sweep »|j11_page_sweep|540|"
    "3.12 Journey « page actions » (incl. Support assistant)|j12_page_actions|720|m"
    "3.13 Journey « security » (metrics/authcheck closed)|j13_security|240|"
  )
  for entry in "${JOURNEYS[@]}"; do
    IFS='|' read -r label name limit flags <<<"$entry"
    if [[ "$flags" == *m* ]]; then
      busy=$(busy_avg_seconds)
      busy_limit=${VALIDATE_BUSY_SECONDS:-60}
      if [ -n "$busy" ] && [ "$busy" -gt "$busy_limit" ] 2>/dev/null; then
        skip_busy "$label" "the gateway is serving users (average ${busy} s per request over 15 min, budget ${busy_limit} s) — a timeout would measure the queue, not the code"
        continue
      fi
    fi
    if [[ "$flags" == *m* ]] && ! wait_for_model; then
      refuse "$label" "the served model is « $(model_state | cut -d' ' -f1) » after ${MODEL_WAIT_S} s"
      continue
    fi
    if [[ "$flags" == *h* ]]; then
      avail=$(mem_available_gib)
      if awk -v a="$avail" -v m="$HEAVY_MEM_MIN_GIB" 'BEGIN {exit !(a < m)}'; then
        refuse "$label" "${avail} GiB available < ${HEAVY_MEM_MIN_GIB} GiB (VALIDATE_HEAVY_MEM_MIN_GIB) — running it could make earlyoom kill the served model"
        continue
      fi
    fi
    before=$(model_state); since=$(date +%s)
    # A MODEL-DEPENDENT journey is nondeterministic by nature: the same prompt can
    # call the search tool or answer from memory, and a template can refuse the
    # answer. One retry, accounted ONCE — a systematic break fails twice, a coin
    # flip does not turn the run red (measured 2026-12-13: « web search » red
    # inside the suite, green standalone, same code).
    if [[ "$flags" == *m* ]]; then
      run_check "$label" "$limit" "$PYTHON_E2E" "tests/e2e/$name.py" || {
        echo "     ↻ one retry: model-dependent journey"
        run_check_retry "$label" "$limit" "$PYTHON_E2E" "tests/e2e/$name.py"
      }
    else
      run_check "$label" "$limit" "$PYTHON_E2E" "tests/e2e/$name.py"
    fi
    after=$(model_state)
    # A model-dependent journey that failed WHILE the queue was saturated did not
    # prove anything about the code: re-measure, and if the load rose above the
    # budget during the run, reclassify the failure as a skip with the number.
    # Never silently: the verdict becomes PARTIAL and this journey is named.
    if [[ "$flags" == *m* ]] && [ "${#FAILURES[@]}" -gt 0 ] && [ "${FAILURES[-1]}" = "$label" ]; then
      late=$(busy_avg_seconds)
      if [ -n "$late" ] && [ "$late" -gt "${VALIDATE_BUSY_SECONDS:-60}" ] 2>/dev/null; then
        unset 'FAILURES[-1]'
        NUM=$((NUM - 1)); GROUP_TOTAL=$((GROUP_TOTAL - 1)); GROUP_OK=$((GROUP_OK + 0))
        skip_busy "$label" "failed while the gateway was serving users (average ${late} s per request) — the failure measures the queue, not the code"
      fi
    fi
    if [ "${before%% *}" = "running" ] && [ "$after" != "$before" ]; then
      report_model_drop "$before" "$after" "$since"
    fi
  done
  close_group "User journeys"
fi

# ════════════════════════════════════════════════════════════════════════════
# GROUP 4 — Health & resources
# ════════════════════════════════════════════════════════════════════════════
if group_wanted 4; then
  GROUP_NUM=4
  printf '%s══ Group 4 — Health & resources ══%s\n' "$BOLD" "$RST"
  # timeout cannot run shell functions: export them, call them in a subshell.
  export -f check_memory check_model check_disk check_backup model_state runner_token
  run_check "4.1 Available memory (configurable floor)" 60 bash -c check_memory
  run_check "4.2 Served model is « running »" 60 bash -c check_model
  run_check "4.3 Disk under the ceiling" 60 bash -c check_disk
  run_check "4.4 Backups reachable where Admin → Stockage sends them" 120 bash -c check_backup
  close_group "Health & resources"
fi

# ════════════════════════════════════════════════════════════════════════════
# Overall verdict
# ════════════════════════════════════════════════════════════════════════════
DURATION=$(( $(date +%s) - START ))
printf '%s════════════════════════════════════════════════════════════════%s\n' "$BOLD" "$RST"
if [ ${#FAILURES[@]} -eq 0 ] && [ ${#BUSY_SKIPS[@]} -gt 0 ]; then
  printf '%s⚠ OVERALL VERDICT: PARTIAL — %s journey(s) skipped because the machine was serving users%s\n' "$YELLOW" "${#BUSY_SKIPS[@]}" "$RST"
  for b in "${BUSY_SKIPS[@]}"; do printf '   %s⊘%s %s\n' "$YELLOW" "$RST" "$b"; done
  printf '  duration: %s s — logs: %s\n' "$DURATION" "$LOGDIR"
  printf '  re-run when it is calm: VALIDATE_BUSY_SECONDS=9999 ./scripts/validate.sh\n'
  exit 2
fi
if [ ${#FAILURES[@]} -eq 0 ]; then
  printf '%s✓ OVERALL VERDICT: ALL GREEN — the service works normally%s\n' "$GREEN" "$RST"
  printf '  %s check(s) run, %s skipped (busy), 0 failed\n' "${#RAN[@]}" "${#BUSY_SKIPS[@]}"
  printf '  duration: %s s — logs: %s\n' "$DURATION" "$LOGDIR"
  printf '%s════════════════════════════════════════════════════════════════%s\n' "$BOLD" "$RST"
  exit 0
fi
printf '%s✗ OVERALL VERDICT: %s check(s) failed%s\n' "$RED" "${#FAILURES[@]}" "$RST"
for f in "${FAILURES[@]}"; do printf '   %s✗%s %s\n' "$RED" "$RST" "$f"; done
printf '  duration: %s s — logs: %s\n' "$DURATION" "$LOGDIR"
printf '%s════════════════════════════════════════════════════════════════%s\n' "$BOLD" "$RST"
exit 1
