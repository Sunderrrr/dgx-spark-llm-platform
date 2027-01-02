#!/usr/bin/env bash
# Launch a CATALOGUED model the way the portal does, then prove it.
#
#   ./scripts/launch-catalog.sh <catalogue-name>
#
# Why this script exists: the runner takes its display name from `model_name` and
# falls back to the `local:` id when the field is absent. A hand launch that sends
# `"model"` instead therefore serves the model under its FILE id, and three
# independent consumers — the LiteLLM route, the context map of the dashboard and
# the vision flag of the playground — all key on that name. The result of one
# wrong field: a 400 in the playground, "32k / 16k" in the panel, and no image
# button. Diagnosed on 2026-12-04 after three launches spent repairing the
# symptoms one by one.
#
# It reads the row from the portal database, sends BOTH identifiers and the
# catalogue arguments, waits for `running`, then runs verify-launch.sh.
set -u
ROOT=${DGX_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}
cd "$ROOT" || exit 1
. scripts/config.sh
NAME=${1:-}
[ -n "$NAME" ] || { echo "usage: $0 <catalogue-name>"; exit 2; }
RT=$(grep -E '^RUNNER_TOKEN=' .env 2>/dev/null | cut -d= -f2-)
[ -n "$RT" ] || { echo "✗ RUNNER_TOKEN is missing from .env" >&2; exit 1; }
VOL=$(docker inspect dgx-portal-rs -f '{{range .Mounts}}{{if eq .Destination "/app/data"}}{{.Name}}{{end}}{{end}}' 2>/dev/null)
[ -n "$VOL" ] || { echo "✗ dgx-portal-rs data volume not found" >&2; exit 1; }

# Build the launch body itself in the same Python that reads the row: the name
# travels through the environment, the query is parameterized and json.dumps
# escapes the arguments (a `--chat-template-kwargs` double quote no longer
# breaks the payload). The row is never embedded in a Python string literal.
BODY=$(docker run --rm -e NAME="$NAME" -v "$VOL":/data python:3.12-slim python3 -c '
import json, os, sqlite3
db = sqlite3.connect("/data/portal.db")
row = db.execute("SELECT hf_model_id, vllm_args, engine FROM model_configs WHERE name = ?", (os.environ["NAME"],)).fetchone()
if row is None:
    raise SystemExit(3)
hf_model_id, vllm_args, engine = row
if not hf_model_id:
    raise SystemExit(4)
print(json.dumps({
    "model_name": os.environ["NAME"],
    "hf_model_id": hf_model_id,
    "engine": engine or "vllm",
    "vllm_args": vllm_args or "",
}))
' 2>/dev/null)
body_rc=$?
case "$body_rc" in
  0) ;;
  3) echo "✗ « $NAME » is not in the catalogue" >&2; exit 1 ;;
  4) echo "✗ catalogue row « $NAME » has no hf_model_id" >&2; exit 1 ;;
  *) echo "✗ could not read the catalogue row for « $NAME » (docker rc $body_rc)" >&2; exit 1 ;;
esac
[ -n "$BODY" ] || { echo "✗ empty launch body for « $NAME » — refusing to stop the served model" >&2; exit 1; }

echo "· stopping the served model"
stop_code=$(curl -s -m 120 -o /dev/null -w '%{http_code}' -X POST -H "Authorization: Bearer $RT" http://127.0.0.1:8001/stop)
if [ "$stop_code" != 200 ]; then
  echo "✗ the runner did not accept the stop (HTTP $stop_code) — nothing launched" >&2
  exit 1
fi
# The driver releases the previous CUDA pool with a delay: launching immediately
# fails with 'failed to fit params' even when MemAvailable reads 100+ GiB.
for _ in $(seq 1 30); do
  free -g | awk 'NR==2 {exit !($7 >= 60)}' && break
  sleep 1
done
echo "· launching $NAME"
# Capture the HTTP code separately: a refusal (e.g. a 409 from the memory floor)
# must stop here instead of polling for a model that was never launched.
response=$(curl -s -m 300 -w $'\n%{http_code}' -X POST -H "Authorization: Bearer $RT" -H 'Content-Type: application/json' -d "$BODY" http://127.0.0.1:8001/launch)
launch_code=${response##*$'\n'}
launch_body=${response%$'\n'*}
printf '%s' "$launch_body" | head -c 200; echo
if [ "$launch_code" != 200 ]; then
  echo "✗ the runner refused the launch (HTTP $launch_code)" >&2
  exit 1
fi
s=""
for _ in $(seq 1 40); do
  s=$(curl -s -m 5 -H "Authorization: Bearer $RT" http://127.0.0.1:8001/status | python3 -c 'import json,sys;print(json.load(sys.stdin).get("status") or "")' 2>/dev/null)
  [ "$s" = running ] && break
  [ "$s" = error ] && break
  sleep 15
done
echo "· the runner now reports: $(curl -s -m 5 -H "Authorization: Bearer $RT" http://127.0.0.1:8001/status | head -c 160)"
if [ "$s" != running ]; then
  echo "✗ the model did not reach running (status: ${s:-unknown})" >&2
  exit 1
fi
exec ./scripts/verify-launch.sh "$NAME"
