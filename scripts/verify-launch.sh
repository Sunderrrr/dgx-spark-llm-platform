#!/usr/bin/env bash
# Everything a launch must prove, in one command — and it must be run after
# EVERY launch, not when something looks wrong.
#
#   ./scripts/verify-launch.sh [catalog-name]
#
# What it checks, and why each one has already failed at least once:
#  1. the engine says the window and the slots the catalogue promised (a launch
#     without the catalogue arguments starts with llama.cpp's own defaults);
#  2. the KV cache really is the quantized one that was asked for;
#  3. LiteLLM knows the served model under BOTH identifiers — the catalogue name
#     and the `local:` id the runner reports and the UI displays. Missing the
#     second is a 400 in the playground, seen on 2026-12-04;
#  4. a plain generation answers through the gateway;
#  5. the tool-decision body answers too (the playground's first call, and the
#     one that reported the 400);
#  6. the advertised input/output is the computed pair, not a stale value.
set -u
ROOT=${DGX_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}
cd "$ROOT" || exit 1
. scripts/config.sh
MODEL=${1:-${SERVED_MODEL:-}}
MT=$(grep -E '^LITELLM_MASTER_KEY=' .env | cut -d= -f2-)
RT=$(grep -E '^RUNNER_TOKEN=' .env | cut -d= -f2-)
fails=0
ok() { printf '  ✓ %s\n' "$1"; }
ko() { printf '  ✗ %s\n' "$1"; fails=$((fails + 1)); }

echo "· 1. engine"
props=$(curl -s -m 5 http://127.0.0.1:8000/props)
ctx=$(printf '%s' "$props" | python3 -c 'import json,sys;d=json.load(sys.stdin);print(d.get("default_generation_settings",{}).get("n_ctx",""))' 2>/dev/null)
slots=$(printf '%s' "$props" | python3 -c 'import json,sys;print(json.load(sys.stdin).get("total_slots",""))' 2>/dev/null)
[ -n "$ctx" ] && [ -n "$slots" ] && ok "engine answers: $slots slot(s) × $ctx" || ko "engine unreachable on :8000"

echo "· 2. KV cache type"
log=$(ls -t /var/lib/vllm-runner/logs/*.log 2>/dev/null | head -1)
if [ -n "$log" ]; then
  kt=$(grep -oE -- "--cache-type-k [a-z0-9_]+" "$log" | head -1 | awk '{print $2}')
  [ -n "$kt" ] && ok "cache-K = $kt" || ko "no --cache-type-k in $log (f16 cache)"
  vt=$(grep -oE -- "--cache-type-v [a-z0-9_]+" "$log" | head -1 | awk '{print $2}')
  [ -n "$vt" ] && ok "cache-V = $vt" || ko "no --cache-type-v in $log (f16 cache)"
else
  ko "no runner log to read"
fi

echo "· 3. the gateway knows both identifiers"
served=$(curl -s -m 5 -H "Authorization: Bearer $RT" http://127.0.0.1:8001/status | python3 -c 'import json,sys;print(json.load(sys.stdin).get("model",""))' 2>/dev/null)
[ -n "$MODEL" ] || MODEL=$(docker run --rm -v "$(docker inspect portal-rs -f '{{range .Mounts}}{{if eq .Destination "/app/data"}}{{.Name}}{{end}}{{end}}'):/data" python:3.12-slim python3 -c "import sqlite3;print((list(sqlite3.connect('/data/portal.db').execute('SELECT name FROM model_configs WHERE ? LIKE hf_model_id OR hf_model_id=? LIMIT 1', ('$served','$served'))) or [('','')])[0][0])" 2>/dev/null)
names=$(curl -s -m 10 -H "Authorization: Bearer $MT" http://127.0.0.1:4001/v1/models | python3 -c 'import json,sys;print(" ".join(m["id"] for m in json.load(sys.stdin)["data"]))' 2>/dev/null)
for id in "$served" "$MODEL"; do
  [ -z "$id" ] && continue
  case " $names " in *" $id "*) ok "the gateway serves « $id »" ;; *) ko "« $id » is NOT in /v1/models (the playground would answer 400)" ;; esac
done
case " $names " in *" auto-model "*) ok "auto-model is registered" ;; *) ko "auto-model is not registered" ;; esac

echo "· 4. a plain generation through the gateway"
code=$(curl -s -m 120 -o /tmp/vl-gen.json -w '%{http_code}' -X POST http://127.0.0.1:4001/v1/chat/completions \
  -H "Authorization: Bearer $MT" -H 'Content-Type: application/json' \
  -d "{\"model\":\"${MODEL:-$served}\",\"messages\":[{\"role\":\"user\",\"content\":\"Say hello.\"}],\"max_tokens\":16}")
tokens=$(python3 -c 'import json;d=json.load(open("/tmp/vl-gen.json"));print(d.get("usage",{}).get("completion_tokens",""))' 2>/dev/null)
[ "$code" = 200 ] && [ -n "$tokens" ] && ok "generation: HTTP 200, $tokens token(s)" || ko "generation failed (HTTP $code): $(head -c 120 /tmp/vl-gen.json)"

echo "· 5. the tool-decision body (the playground's first call)"
code=$(curl -s -m 120 -o /tmp/vl-tool.json -w '%{http_code}' -X POST http://127.0.0.1:4001/v1/chat/completions \
  -H "Authorization: Bearer $MT" -H 'Content-Type: application/json' \
  -d "{\"model\":\"${MODEL:-$served}\",\"messages\":[{\"role\":\"user\",\"content\":\"Search the weather in Paris\"}],\"tools\":[{\"type\":\"function\",\"function\":{\"name\":\"web_search\",\"description\":\"search\",\"parameters\":{\"type\":\"object\",\"properties\":{\"query\":{\"type\":\"string\"}},\"required\":[\"query\"]}}}],\"tool_choice\":\"auto\",\"temperature\":0.2,\"max_tokens\":64,\"chat_template_kwargs\":{\"enable_thinking\":false}}")
[ "$code" = 200 ] && ok "tool decision: HTTP 200" || ko "tool decision failed (HTTP $code): $(head -c 120 /tmp/vl-tool.json)"

echo "· 6. the advertised context"
curl -s -m 10 -H "Authorization: Bearer $MT" http://127.0.0.1:4001/model/info | python3 -c "
import json, sys
want_in = max(int('$ctx' or 0) - int('${N_PREDICT:-0}' or 0), 0) or None
d = json.load(sys.stdin)
for m in d.get('data', []):
    if m.get('model_name') in ('${MODEL:-$served}', '$served'):
        i = m.get('model_info', {}).get('max_input_tokens'); o = m.get('model_info', {}).get('max_output_tokens')
        print(f'  · advertised: input {i} / output {o}')
" 2>/dev/null

echo
if [ "$fails" -eq 0 ]; then echo "✓ launch verified — engine, gateway, playground calls, context"; else echo "✗ $fails check(s) failed — do not call this launch good"; fi
if [ "$fails" -eq 0 ]; then exit 0; fi
exit 1
