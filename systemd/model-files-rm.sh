#!/bin/bash
# Erase from disk the files of a chat model removed from the catalog.
# Called by vllm-runner (unprivileged) via scoped sudo, when an admin deletes a
# model from the portal: the weights belong to root, the runner cannot delete
# them itself.
#
# Same guarantees as ocr-recreate.sh / image-recreate.sh: two arguments,
# revalidated HERE (the runner already validated them, but this script is the
# last barrier before a root rm -rf), never interpreted by a shell.
#
#   model-files-rm.sh local <folder>   → ${HOME}/models/<folder>
#   model-files-rm.sh hf <org>/<name>  → <hub>/models--<org>--<name>
#
# Refuses: any `..`, a symlink, a missing folder, and the folders of the OTHER
# services (templates, upscaler, image, voice, transcription) — a chat model
# never references them, but an unlucky input must not be able to take them
# out.
# Output: the number of bytes freed on stdout.
# Codes: 2 invalid argument, 3 missing, 4 protected.
set -euo pipefail

if [ $# -ne 2 ]; then
  echo "usage: model-files-rm.sh local|hf <id>" >&2
  exit 2
fi
KIND="$1"
ID="$2"
case "$ID" in
  *..*) echo "invalid id: $ID" >&2; exit 2 ;;
esac

TARGETS=()
case "$KIND" in
  local)
    if ! [[ "$ID" =~ ^[A-Za-z0-9][A-Za-z0-9._-]{0,60}$ ]]; then
      echo "invalid id: $ID" >&2; exit 2
    fi
    case "$ID" in
      # Folders another SERVICE mounts: deleting one through the chat catalog takes
      # that service down (the weights are not in the chat catalog's gift).
      #   clef-q4km / clef*  legacy decision model still seeded in the catalog
      #   d1-*               reserved prefix of the decision service (d1-3b today,
      #                      the d1-decisions Compose service mounts it); a chat model must not
      #                      take a d1-* folder name
      #   templates/esrgan   image sidecar assets
      templates|esrgan|flux2-klein-4b|clef-q4km|clef*|d1-3b|d1-*)         echo "protected folder: $ID" >&2; exit 4 ;;
    esac
    T="${HOME}/models/$ID"
    if [ -L "$T" ] || [ ! -d "$T" ]; then
      echo "absent: $T" >&2; exit 3
    fi
    TARGETS+=("$T")
    ;;
  hf)
    if ! [[ "$ID" =~ ^[A-Za-z0-9][A-Za-z0-9._-]{0,60}/[A-Za-z0-9][A-Za-z0-9._-]{0,80}$ ]]; then
      echo "invalid id: $ID" >&2; exit 2
    fi
    case "$ID" in
      # kyutai is the Kyutai voice engine's repo (voice-kyutai): it downloads into
      # the same hub cache, so the chat catalog could delete it too.
      # OCR runs its own vLLM (baidu/Unlimited-OCR by default, chandra-ocr-2
      # several); its weights live in the same HF hub cache and must not be
      # deletable through the chat catalog either (run-6).
      openai/whisper-*|ResembleAI/*|Qwen/Qwen3-TTS-*|black-forest-labs/*|kyutai/*|baidu/Unlimited-OCR|*chandra*|*Chandra*|datalab-to/*)
        echo "protected repo (another service): $ID" >&2; exit 4 ;;
    esac
    D="models--${ID/\//--}"
    for H in ${HOME}/.cache/huggingface/hub /var/lib/vllm-runner/.cache/huggingface/hub; do
      if [ -d "$H/$D" ] && [ ! -L "$H/$D" ]; then
        TARGETS+=("$H/$D")
      fi
    done
    if [ ${#TARGETS[@]} -eq 0 ]; then
      echo "absent from the HF cache: $ID" >&2; exit 3
    fi
    ;;
  *)
    echo "invalid type: $KIND" >&2; exit 2 ;;
esac

SIZE_BYTES=$(du -sb -- "${TARGETS[@]}" | awk '{s += $1} END {print s + 0}')
rm -rf --one-file-system -- "${TARGETS[@]}"
echo "$SIZE_BYTES"
