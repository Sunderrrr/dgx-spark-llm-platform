#!/usr/bin/env bash
# Everything a launch must prove, in one command — and it must be run after
# EVERY launch, not when something looks wrong.
#
#   ./scripts/verify-launch.sh [catalog-name]
#
# What it checks, and why each one has already failed at least once:
#  1. the engine says the window and the slots the catalogue promised (a launch
#     without the catalogue arguments starts with llama.cpp's own defaults);
#  2. the KV cache really is the type the catalogue asked for (absent flags mean
#     f16, which is what an f16 catalogue row asks for);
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
MT=$(grep -E '^LITELLM_MASTER_KEY=' .env 2>/dev/null | cut -d= -f2-)
RT=$(grep -E '^RUNNER_TOKEN=' .env 2>/dev/null | cut -d= -f2-)
VOL=$(docker inspect dgx-portal-rs -f '{{range .Mounts}}{{if eq .Destination "/app/data"}}{{.Name}}{{end}}{{end}}' 2>/dev/null)
fails=0
ok() { printf '  ✓ %s\n' "$1"; }
ko() { printf '  ✗ %s\n' "$1"; fails=$((fails + 1)); }

# Response bodies go to unpredictable 0600 files and are removed on exit: `curl -o`
# follows symlinks, so a fixed /tmp path lets another user aim root's write.
GEN_OUT=$(mktemp) || { echo "✗ cannot create a temporary file" >&2; exit 1; }
TOOL_OUT=$(mktemp) || { rm -f -- "$GEN_OUT"; echo "✗ cannot create a temporary file" >&2; exit 1; }
trap 'rm -f -- "$GEN_OUT" "$TOOL_OUT"' EXIT

# Value of a catalogue flag, with the runner's own whitespace tokenization.
flag_value() {
  ARGS="$1" FLAG="$2" python3 -c '
import os
words = os.environ.get("ARGS", "").split()
flag = os.environ.get("FLAG", "")
for i, word in enumerate(words):
    if word == flag and i + 1 < len(words):
        print(words[i + 1])
        break
'
}

# Catalogue name of the row whose hf_model_id the runner reported, if unique.
# The served id travels in the environment and the query is parameterized: it
# comes from the runner, so it must never become SQL or Python source.
catalogue_name_for() {
  local served=$1
  [ -n "$VOL" ] || return 1
  docker run --rm -e SERVED="$served" -v "$VOL":/data python:3.12-slim python3 -c '
import os, sqlite3
db = sqlite3.connect("/data/portal.db")
served = os.environ["SERVED"]
row = db.execute("SELECT name FROM model_configs WHERE name = ?", (served,)).fetchone()
if row is None:
    rows = db.execute("SELECT name FROM model_configs WHERE hf_model_id = ? LIMIT 2", (served,)).fetchall()
    if len(rows) != 1:
        raise SystemExit(1)
    row = rows[0]
print(row[0])
' 2>/dev/null
}

# vllm_args of a catalogue row, read with a parameterized query (the row name
# travels in the environment, never in the SQL or the Python source).
catalogue_args_for() {
  local model=$1
  [ -n "$VOL" ] || return 1
  docker run --rm -e MODEL="$model" -v "$VOL":/data python:3.12-slim python3 -c '
import os, sqlite3
db = sqlite3.connect("/data/portal.db")
row = db.execute("SELECT vllm_args FROM model_configs WHERE name = ?", (os.environ["MODEL"],)).fetchone()
if row is None:
    raise SystemExit(3)
print(row[0] or "")
' 2>/dev/null
}

# Engine of a catalogue row, with the runner/portal default for a blank field.
catalogue_engine_for() {
  local model=$1
  [ -n "$VOL" ] || return 1
  docker run --rm -e MODEL="$model" -v "$VOL":/data python:3.12-slim python3 -c '
import os, sqlite3
db = sqlite3.connect("/data/portal.db")
row = db.execute("SELECT engine FROM model_configs WHERE name = ?", (os.environ["MODEL"],)).fetchone()
if row is None:
    raise SystemExit(3)
print(row[0] or "vllm")
' 2>/dev/null
}

if [ -z "$MT" ]; then ko "LITELLM_MASTER_KEY is missing from .env"; fi
if [ -z "$RT" ]; then ko "RUNNER_TOKEN is missing from .env"; fi

echo "· 1. engine"
props=$(curl -s -m 5 http://127.0.0.1:8000/props)
ctx=$(printf '%s' "$props" | python3 -c 'import json,sys;d=json.load(sys.stdin);print(d.get("default_generation_settings",{}).get("n_ctx") or "")' 2>/dev/null)
slots=$(printf '%s' "$props" | python3 -c 'import json,sys;print(json.load(sys.stdin).get("total_slots") or "")' 2>/dev/null)
if [ -z "$props" ]; then
  ko "engine unreachable on :8000"
elif [ -n "$ctx" ] && [ -n "$slots" ]; then
  ok "engine answers: $slots slot(s) × $ctx"
else
  ko "engine /props gave no total_slots / default_generation_settings.n_ctx"
fi

# The catalogue row drives checks 2 and 6: resolve it before them. When no name
# was given, the runner's served id is the only way to find the row.
served=$(curl -s -m 5 -H "Authorization: Bearer $RT" http://127.0.0.1:8001/status | python3 -c 'import json,sys;print(json.load(sys.stdin).get("model") or "")' 2>/dev/null)
if [ -z "$MODEL" ] && [ -n "$served" ]; then
  MODEL=$(catalogue_name_for "$served")
fi
args=""
args_rc=1
engine=""
engine_rc=1
if [ -n "$MODEL" ]; then
  args=$(catalogue_args_for "$MODEL")
  args_rc=$?
  if [ "$args_rc" -eq 0 ]; then
    engine=$(catalogue_engine_for "$MODEL")
    engine_rc=$?
  fi
fi

echo "· 2. KV cache type"
log=$(ls -t /var/lib/vllm-runner/logs/*.log 2>/dev/null | head -1)
if [ -z "$log" ]; then
  ko "no runner log to read"
elif [ -z "$MODEL" ]; then
  ko "no catalogue name — the requested KV cache type cannot be checked"
elif [ "$args_rc" -eq 3 ]; then
  ko "catalogue row « $MODEL » not found — the requested KV cache type is unknown"
elif [ "$args_rc" -ne 0 ]; then
  ko "catalogue row « $MODEL » unreadable (rc $args_rc) — the requested KV cache type is unknown"
else
  want_k=$(flag_value "$args" --cache-type-k)
  want_v=$(flag_value "$args" --cache-type-v)
  kt=$(grep -oE -- "--cache-type-k [a-z0-9_]+" "$log" | head -1 | awk '{print $2}')
  vt=$(grep -oE -- "--cache-type-v [a-z0-9_]+" "$log" | head -1 | awk '{print $2}')
  if [ -z "$want_k" ]; then
    if [ -z "$kt" ]; then ok "cache-K = f16 (not requested by the catalogue)"; else ko "cache-K = $kt but the catalogue requests f16"; fi
  else
    if [ "$kt" = "$want_k" ]; then ok "cache-K = $kt (as requested by the catalogue)"; else ko "cache-K = ${kt:-f16} but the catalogue requests $want_k"; fi
  fi
  if [ -z "$want_v" ]; then
    if [ -z "$vt" ]; then ok "cache-V = f16 (not requested by the catalogue)"; else ko "cache-V = $vt but the catalogue requests f16"; fi
  else
    if [ "$vt" = "$want_v" ]; then ok "cache-V = $vt (as requested by the catalogue)"; else ko "cache-V = ${vt:-f16} but the catalogue requests $want_v"; fi
  fi
fi

echo "· 3. the gateway knows both identifiers"
names=$(curl -s -m 10 -H "Authorization: Bearer $MT" http://127.0.0.1:4001/v1/models | python3 -c 'import json,sys;print(" ".join(m["id"] for m in json.load(sys.stdin)["data"]))' 2>/dev/null)
if [ -z "$served" ]; then
  ko "runner /status reported no served model on :8001"
fi
if [ -z "$MODEL" ]; then
  ko "no catalogue name given and none resolved for « ${served:-unknown} »"
fi
# served and MODEL can name the same entry (a catalogue launch reports it under
# the catalogue name); check every distinct non-empty identifier.
checked=" "
for id in "$served" "$MODEL"; do
  [ -n "$id" ] || continue
  case "$checked" in *" $id "*) continue ;; esac
  checked="$checked$id "
  case " $names " in *" $id "*) ok "the gateway serves « $id »" ;; *) ko "« $id » is NOT in /v1/models (the playground would answer 400)" ;; esac
done
AUTO_ALIAS=${AUTO_MODEL_NAME:-$(grep -E '^AUTO_MODEL_NAME=' .env 2>/dev/null | head -1 | cut -d= -f2- | tr -d '\r')}
AUTO_ALIAS=$(printf '%s' "$AUTO_ALIAS" | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')
[ -n "$AUTO_ALIAS" ] || AUTO_ALIAS=auto-model
case "$AUTO_ALIAS" in custom/*) CUSTOM_ALIAS=$AUTO_ALIAS ;; *) CUSTOM_ALIAS="custom/$AUTO_ALIAS" ;; esac
case " $names " in *" $AUTO_ALIAS "*) ok "$AUTO_ALIAS is registered" ;; *) ko "$AUTO_ALIAS is not registered" ;; esac
if [ "$CUSTOM_ALIAS" != "$AUTO_ALIAS" ]; then
  case " $names " in *" $CUSTOM_ALIAS "*) ok "$CUSTOM_ALIAS is registered" ;; *) ko "$CUSTOM_ALIAS is not registered" ;; esac
fi

target_model=${MODEL:-$served}

echo "· 4. a plain generation through the gateway"
gen_body=$(python3 -c 'import json, sys; print(json.dumps({"model": sys.argv[1], "messages": [{"role": "user", "content": "Say hello."}], "max_tokens": 16}))' "$target_model")
code=$(curl -s -m 120 -o "$GEN_OUT" -w '%{http_code}' -X POST http://127.0.0.1:4001/v1/chat/completions \
  -H "Authorization: Bearer $MT" -H 'Content-Type: application/json' \
  -d "$gen_body")
tokens=$(python3 -c 'import json,sys;d=json.load(open(sys.argv[1]));print(d.get("usage",{}).get("completion_tokens",""))' "$GEN_OUT" 2>/dev/null)
if [ "$code" = 200 ] && [ -n "$tokens" ]; then
  ok "generation: HTTP 200, $tokens token(s)"
else
  ko "generation failed (HTTP $code): $(head -c 120 -- "$GEN_OUT")"
fi

echo "· 5. the tool-decision body (the playground's first call)"
tool_body=$(python3 -c 'import json, sys; print(json.dumps({"model": sys.argv[1], "messages": [{"role": "user", "content": "Search the weather in Paris"}], "tools": [{"type": "function", "function": {"name": "web_search", "description": "search", "parameters": {"type": "object", "properties": {"query": {"type": "string"}}, "required": ["query"]}}}], "tool_choice": "auto", "temperature": 0.2, "max_tokens": 64, "chat_template_kwargs": {"enable_thinking": False}}))' "$target_model")
code=$(curl -s -m 120 -o "$TOOL_OUT" -w '%{http_code}' -X POST http://127.0.0.1:4001/v1/chat/completions \
  -H "Authorization: Bearer $MT" -H 'Content-Type: application/json' \
  -d "$tool_body")
if [ "$code" = 200 ]; then
  ok "tool decision: HTTP 200"
else
  ko "tool decision failed (HTTP $code): $(head -c 120 -- "$TOOL_OUT")"
fi

echo "· 6. the advertised context"
# Expected pair follows portal-rs health::ctx_split: the per-slot n_ctx comes
# from the engine /props; llamacpp/ds4/exllamav3 reserve --n-predict (fallback
# 65536.min(n_ctx/3), input clamped to 1024), other engines advertise
# (n_ctx, min(n_ctx/2, 262144)). Missing or stale values are failures, never a pass.
if [ -z "$ctx" ]; then
  ko "engine /props reported no n_ctx — the advertised context cannot be computed"
elif [ -z "$MODEL" ]; then
  ko "no catalogue name — the advertised context cannot be computed"
elif [ "$args_rc" -ne 0 ]; then
  case "$args_rc" in
    3) ko "catalogue row for « $MODEL » not found — the advertised context cannot be computed" ;;
    *) ko "catalogue row for « $MODEL » unreadable (rc $args_rc) — the advertised context cannot be computed" ;;
  esac
elif [ "$engine_rc" -ne 0 ] || [ -z "$engine" ]; then
  ko "catalogue engine for « $MODEL » unreadable (rc $engine_rc) — the advertised context cannot be computed"
else
  info=$(curl -s -m 10 -H "Authorization: Bearer $MT" http://127.0.0.1:4001/model/info)
  if [ -z "$info" ]; then
    ko "gateway /model/info unreachable on :4001 — the advertised context is not verified"
  else
    # Every external value (n_ctx, args, engine, model ids) travels through the
    # environment or stdin, never through the Python source.
    report=$(printf '%s' "$info" | CTX="$ctx" VLLM_ARGS="$args" ENGINE="$engine" MODEL="$MODEL" SERVED="$served" python3 -c '
import json, os, re, sys

def as_int(value):
    if isinstance(value, bool) or value is None:
        return None
    try:
        return int(value)
    except (TypeError, ValueError):
        return None

ctx = as_int(os.environ.get("CTX"))
engine = os.environ.get("ENGINE", "").strip() or "vllm"
words = os.environ.get("VLLM_ARGS", "").split()
n_predict = None
for i, word in enumerate(words):
    if word == "--n-predict" and i + 1 < len(words):
        match = re.match(r"[0-9]+", words[i + 1])
        if match:
            n_predict = int(match.group(0))
        break
if ctx is None or ctx <= 0:
    print("  · no usable n_ctx from the engine props")
    sys.exit(1)
if engine in ("llamacpp", "ds4", "exllamav3"):
    if n_predict is not None and 0 < n_predict < ctx:
        reserve = n_predict
        why = f"n_ctx {ctx} - --n-predict {n_predict}"
    else:
        reserve = min(65536, ctx // 3)
        why = f"n_ctx {ctx}, fallback reserve {reserve}"
    want_in, want_out = max(ctx - reserve, 1024), reserve
else:
    want_in, want_out = ctx, min(ctx // 2, 262144)
    why = f"n_ctx {ctx}, engine {engine}"
print(f"  · expected input {want_in} / output {want_out} ({why})")
targets = []
for name in (os.environ.get("MODEL", ""), os.environ.get("SERVED", "")):
    if name and name not in targets:
        targets.append(name)
if not targets:
    print("  · no model identifier to look up in /model/info")
    sys.exit(1)
try:
    data = json.load(sys.stdin).get("data", [])
except (json.JSONDecodeError, AttributeError):
    print("  · gateway /model/info returned invalid JSON")
    sys.exit(1)
rows = {m.get("model_name"): m.get("model_info", {}) for m in data if isinstance(m, dict)}
bad = False
for name in targets:
    if name not in rows:
        print(f"  · {name}: missing from /model/info")
        bad = True
        continue
    info = rows[name] if isinstance(rows[name], dict) else {}
    got_in = as_int(info.get("max_input_tokens"))
    got_out = as_int(info.get("max_output_tokens"))
    if got_in == want_in and got_out == want_out:
        print(f"  · {name}: advertised input {got_in} / output {got_out}")
    else:
        print(f"  · {name}: advertised input {got_in} / output {got_out}, expected input {want_in} / output {want_out}")
        bad = True
sys.exit(1 if bad else 0)
' 2>&1)
    rc=$?
    [ -n "$report" ] && printf '%s\n' "$report"
    if [ "$rc" -eq 0 ]; then
      ok "advertised context is the computed pair"
    else
      ko "advertised context is missing or stale (see above)"
    fi
  fi
fi

echo
if [ "$fails" -eq 0 ]; then
  echo "✓ launch verified — engine, gateway, playground calls, context"
  exit 0
fi
echo "✗ $fails check(s) failed — do not call this launch good"
exit 1
