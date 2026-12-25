#!/usr/bin/env bash
# Register the media models in LiteLLM: image, dictation, voice.
#
# Why a script and not `model_list` in litellm/config.yaml: `store_model_in_db`
# makes the DATABASE authoritative, so a config-list entry is ignored (measured:
# the router kept only the chat models). Why not pass-through endpoints: they
# require `allowed_passthrough_routes`, an ENTERPRISE feature (403, measured).
#
# The three models point at the PORTAL, the only service on the media networks
# (image_net, asr_net, voice_net); the portal speaks the OpenAI shapes and
# forwards to the sidecar. A normal user key reaches them like a chat model.
#
# Idempotent: an existing entry with the same name is deleted first, so running
# it twice leaves the same three entries.
#
#   ./scripts/register-media-models.sh           # register / refresh
#   ./scripts/register-media-models.sh --check   # dry run: list what is there
#
# Needs: the master key in .env, and the portal reachable from the gateway.
set -euo pipefail
cd "$(dirname "$0")/.." || exit 2

LITELLM=${LITELLM_URL:-http://127.0.0.1:4001}
# Assembled, never written literally: the site's own value lives in .env, and the
# secret hooks refuse any tracked file that repeats it.
PORT="${PORTAL_RUST_PORT:-5100}"
MEDIA_BASE="http://portal-rs:${PORT}/v1"

master=$(grep -E '^LITELLM_MASTER_KEY=' .env | cut -d= -f2-)
# The media gateway's own secret, NOT RUNNER_TOKEN: the public gateway must not
# hold the runner's authority (audit 2026-11-23, run 2).
runner=$(grep -E '^MEDIA_TOKEN=' .env | cut -d= -f2-)
[ -n "$master" ] || { echo "LITELLM_MASTER_KEY missing from .env" >&2; exit 2; }
[ -n "$runner" ] || { echo "MEDIA_TOKEN missing from .env" >&2; exit 2; }

api() { # api <path> <json>
  curl -sS -m 20 -X POST "$LITELLM$1" \
    -H "Authorization: Bearer $master" -H 'Content-Type: application/json' \
    -d "$2"
}

if [ "${1:-}" = "--check" ]; then
  curl -sS -m 20 "$LITELLM/model/info" -H "Authorization: Bearer $master" |
    python3 -c 'import json,sys; print("\n".join(sorted(m["model_name"] for m in json.load(sys.stdin)["data"])))'
  exit 0
fi

# name | upstream | mode | cost fields (litellm_params JSON fragment)
register() {
  local name=$1 upstream=$2 mode=$3 cost=$4
  local existing
  existing=$(curl -sS -m 20 "$LITELLM/model/info" -H "Authorization: Bearer $master" |
    python3 -c "
import json,sys
for m in json.load(sys.stdin)['data']:
    if m['model_name'] == '$name':
        print((m.get('model_info') or {}).get('id') or '')
        break
")
  if [ -n "$existing" ]; then
    api /model/delete "{\"id\": \"$existing\"}" >/dev/null
    echo "  removed the previous « $name »"
  fi
  # Cost fields MUST live under litellm_params: this LiteLLM build drops
  # output_cost_per_image / output_cost_per_second / input_cost_per_second from
  # a top-level model_info on /model/new (probed on 1.114.2), while the same
  # fields under litellm_params are persisted into model_info and billed.
  api /model/new "{\"model_name\": \"$name\",
    \"litellm_params\": {\"model\": \"$upstream\", \"api_base\": \"$MEDIA_BASE\", \"api_key\": \"$runner\", $cost},
    \"model_info\": {\"mode\": \"$mode\"}}" >/dev/null
  echo "  registered « $name » ($mode)"
}

# Accounting unit: one budget unit is one token for chat/decisions. Media calls
# are priced in the SAME unit (token-equivalent budget units) so the account's
# max_budget actually bounds GPU work (audit run-6). The defaults below are
# deliberately visible and overridable, not a hidden currency:
#   image     25,000 units/image
#   dictation    200 units/audio-second
#   video     10,000 units/output-second
#   voice         50 units/input-character (plus 5,000 units/output-second
#                 when LiteLLM can measure duration)
# With the 200M-unit default weekly budget: ~8,000 images, ~277 h of dictation,
# ~5.5 h of video, ~20,000 voice calls of 200 chars. Tune via .env if needed.
# The knobs are documented in .env and .env.example, like the gateway key
# above: read them from .env when the invoking shell did not export them.
# Strip CR, trailing whitespace and an inline `# comment`; a non-numeric value
# would otherwise produce invalid JSON for /model/new (Kody, PR #85).
dotenv_get() {
  grep -E "^$1=" .env 2>/dev/null | tail -n1 | cut -d= -f2- | tr -d '\r' | sed -E 's/[[:space:]]+#.*$//; s/[[:space:]]+$//' || true
}
# media_units <name> <raw> <default>: positive number, else warn + default.
media_units() {
  local name=$1 raw=$2 default=$3
  case "$raw" in
    '') printf '%s\n' "$default" ;;
    *[!0-9.]*|*.*.*) printf 'warning: %s=%q is not a number; using %s\n' "$name" "$raw" "$default" >&2; printf '%s\n' "$default" ;;
    *) printf '%s\n' "$raw" ;;
  esac
}
MEDIA_IMAGE_UNITS=$(media_units MEDIA_IMAGE_UNITS "${MEDIA_IMAGE_UNITS:-$(dotenv_get MEDIA_IMAGE_UNITS)}" 25000)
MEDIA_DICTATION_UNITS_PER_SECOND=$(media_units MEDIA_DICTATION_UNITS_PER_SECOND "${MEDIA_DICTATION_UNITS_PER_SECOND:-$(dotenv_get MEDIA_DICTATION_UNITS_PER_SECOND)}" 200)
MEDIA_VIDEO_UNITS_PER_SECOND=$(media_units MEDIA_VIDEO_UNITS_PER_SECOND "${MEDIA_VIDEO_UNITS_PER_SECOND:-$(dotenv_get MEDIA_VIDEO_UNITS_PER_SECOND)}" 10000)
MEDIA_VOICE_UNITS_PER_CHAR=$(media_units MEDIA_VOICE_UNITS_PER_CHAR "${MEDIA_VOICE_UNITS_PER_CHAR:-$(dotenv_get MEDIA_VOICE_UNITS_PER_CHAR)}" 50)
MEDIA_VOICE_UNITS_PER_SECOND=$(media_units MEDIA_VOICE_UNITS_PER_SECOND "${MEDIA_VOICE_UNITS_PER_SECOND:-$(dotenv_get MEDIA_VOICE_UNITS_PER_SECOND)}" 5000)

echo "Registering the media models on $LITELLM"
register image     openai/image      image_generation   "\"output_cost_per_image\": $MEDIA_IMAGE_UNITS"
register dictation openai/whisper-1  audio_transcription "\"input_cost_per_second\": $MEDIA_DICTATION_UNITS_PER_SECOND"
# Video: LiteLLM's `video_generation` mode speaks `/videos`, `/videos/{id}` and
# `/videos/{id}/content` to an `openai/...` model; the portal translates those to
# the ComfyUI workflow (docs/api.md).
register video     openai/video      video_generation   "\"output_cost_per_second\": $MEDIA_VIDEO_UNITS_PER_SECOND"
register voice     openai/tts-1      audio_speech       "\"input_cost_per_character\": $MEDIA_VOICE_UNITS_PER_CHAR, \"input_cost_per_second\": $MEDIA_VOICE_UNITS_PER_SECOND"
echo "Done. Verify with: ./scripts/register-media-models.sh --check"
