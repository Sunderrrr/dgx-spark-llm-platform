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
RT=$(grep -E '^RUNNER_TOKEN=' .env | cut -d= -f2-)
VOL=$(docker inspect portal-rs -f '{{range .Mounts}}{{if eq .Destination "/app/data"}}{{.Name}}{{end}}{{end}}')
ROW=$(docker run --rm -v "$VOL":/data -v "$PWD:/src:ro" python:3.12-slim python3 -c "
import sqlite3, json
db = sqlite3.connect('/data/portal.db')
r = list(db.execute('SELECT hf_model_id, vllm_args, engine FROM model_configs WHERE name=?', ('$NAME',)))
print(json.dumps({'hf_model_id': r[0][0], 'vllm_args': r[0][1] or '', 'engine': r[0][2] or 'llamacpp'} if r else {}))
")
[ -n "$ROW" ] && [ "$ROW" != "{}" ] || { echo "« $NAME » is not in the catalogue"; exit 1; }
BODY=$(python3 -c "
import json
row = json.loads('''$ROW''')
print(json.dumps({'model_name': '$NAME', 'hf_model_id': row['hf_model_id'],
                  'engine': row['engine'], 'vllm_args': row['vllm_args']}))")
echo "· stopping the served model"
curl -s -m 120 -X POST -H "Authorization: Bearer $RT" http://127.0.0.1:8001/stop >/dev/null
# The driver releases the previous CUDA pool with a delay: launching immediately
# fails with 'failed to fit params' even when MemAvailable reads 100+ GiB.
for _ in $(seq 1 30); do
  free -g | awk 'NR==2 {exit !($7 >= 60)}' && break
  sleep 1
done
echo "· launching $NAME"
curl -s -m 300 -X POST -H "Authorization: Bearer $RT" -H 'Content-Type: application/json' -d "$BODY" \
  http://127.0.0.1:8001/launch | head -c 200; echo
for _ in $(seq 1 40); do
  s=$(curl -s -m 5 -H "Authorization: Bearer $RT" http://127.0.0.1:8001/status | python3 -c 'import json,sys;print(json.load(sys.stdin).get("status"))' 2>/dev/null)
  [ "$s" = running ] && break
  [ "$s" = error ] && { echo "· the engine reported an error"; break; }
  sleep 15
done
echo "· the runner now reports: $(curl -s -m 5 -H "Authorization: Bearer $RT" http://127.0.0.1:8001/status | head -c 160)"
exec ./scripts/verify-launch.sh "$NAME"
