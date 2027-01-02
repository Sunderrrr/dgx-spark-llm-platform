# Operations

Day-to-day runbook: launching and stopping the model, the sidecars, what the
dashboard numbers mean, and the host services around the stack. Traps and
symptoms are in [troubleshooting](troubleshooting.md). The operator's longer
measurement history is kept privately outside this repository.

> **Golden rule: never stop or restart the served chat model without explicit
> go-ahead.** A restart kills whatever is loading/serving with no warning.
> Auto-resume on boot is fine (it *restores*). Deliberately restarting a running
> model is not. Restarting `vllm-runner` KILLS the served model too — the unit
> has no `KillMode`, so the `llama-server` it spawned lives in the
> `vllm-runner.service` cgroup (verified via `/proc/<pid>/cgroup`). Any change to
> the runner daemon that must take effect therefore needs the same downtime window as a
> model relaunch.

## Launch a model

Via the portal (**Admin → Launch**) or the runner API directly:

```bash
curl -H "Authorization: Bearer $RUNNER_TOKEN" -H "Content-Type: application/json" \
  -d '{"hf_model_id":"deepreinforce-ai/Ornith-1.0-35B-FP8","model_name":"ornith-35b-fp8",
       "vllm_args":"--enable-auto-tool-choice --tool-call-parser qwen3_coder --dtype bfloat16 --max-model-len 262144 --gpu-memory-utilization 0.7 --max-num-seqs 8"}' \
  http://127.0.0.1:8001/launch
```

`vllm_args` is validated against a strict allowlist — see [`SECURITY.md`](../SECURITY.md#21-model-launching--a-strict-allowlist-not-a-denylist).
A flag absent from the allow-list is refused **before** the spawn.
`--trust-remote-code` and overrides of critical flags are blocked for chat models
(only OCR may pass trust-remote-code). The catalog carries the launch arguments
(`model_configs.vllm_args`), so an Admin → Launch always sends the line that was
validated — update it when the arguments change, or a relaunch sends back the old
configuration.

## Auto-resume

The runner persists the last successful launch (`/var/lib/vllm-runner/last_model.json`)
and **relaunches it** after a process crash, a service restart or a reboot. A manual
`/stop` clears that state (no resume). Capped at 3 consecutive attempts.

The resume machinery is memory-aware on purpose (the 2026-10-01 crash loop — see
[troubleshooting → memory safety](troubleshooting.md#memory-safety-why-the-box-froze-and-rebooted-on-2026-10-01)):
a **persisted** failure counter (`resume_failures` next to `last_model.json`),
reset only after 600 s of uninterrupted running. A **memory floor** before any
launch (`MIN_FREE_TO_LAUNCH_GIB`, 30) refuses to start when the previous
model's memory has not been returned. A **runtime guard** kills its own
llama-server under `CRITICAL_FREE_GIB` (2) before the kernel's blind OOM. All
resumes go through the watchdog. The unit sets `RestartSec=30`, `OOMPolicy=continue`.

## Engines and model notes

The runner serves one chat model at a time on one of the engines `vllm`,
`llamacpp`, `ds4`, `exllamav3`. `local:<name>` resolves a local GGUF via `-m`. A
bare repo id uses `-hf` (which can pick the wrong shard).

- **Engine versions are opt-in pseudo-flags**, never a default swap:
  `--llama-v080`, `--llama-v100`, **`--llama-master`**, `--vllm-032`,
  `--vllm-034` and **`--vllm-035`** pick a specific binary for THAT launch
  (flag table in [`vllm-runner-rs/src/flags.rs`](../vllm-runner-rs/src/flags.rs),
  split per engine into `LLAMA_BOOL_FLAGS` / `BOOL_FLAGS` (+ `BIN_FLAG_PATHS`), so a llama.cpp
  launch cannot be pointed at a vLLM binary).
  The **superseded builds were deleted on 2026-10-29** (37 GB back):
  `atomic-llama`, `llama-cpp-upstream`, `llama-cpp-k2horizon`, `llama-prism`,
  `venvs/vllm025`, `venvs/vllm-028`, `venvs/vllm-next`, `venvs/vllm-nightly`.
  **Since 2026-12-22 the default `LLAMA_BIN` is
  `/root/llama-cpp-new/build/bin/llama-server`** — upstream `e251ff1f`
  (1.2.0-dev, build 661), refreshed weekly from upstream master; the tree knows
  `inkling2_loop`, `nemochonk` (plus the DFlash2 speculative path) and the
  current CUDA/ggml fixes. The previous default build (upstream `cecd421`,
  build 508) is kept at `llama-cpp-new/build-cecd421-bin/`; **NemoChonk was
  relaunched on 2026-12-22 at 21:15 CET and now runs `e251ff1f`** (4 × 512k,
  60 s load, pid 2749736). The older `59b7165` stays at
  `llama-cpp-new/build-old-59b7165-bin/`; `/root/llama-cpp-master` (`87f816e`)
  stays reachable with `--llama-master`, and `llama-cpp-v100` with
  `--llama-v100`. vLLM **0.34.0** is installed in `/root/venvs/vllm-034`
  (`--vllm-034`) and **0.35.0** in `/root/venvs/vllm-035` (`--vllm-035`,
  torch 2.14.0); the runner was rebuilt from master and restarted on
  2026-12-22 (explicit go-ahead), so both flags are now accepted. **GB10
  caveat for vLLM 0.35**: with driver 580.178.04 / CUDA 13.0 its default
  FlashAttention-2 kernel dies during warmup with `CUDA error: the provided PTX
  was compiled with an unsupported toolchain`; adding
  `--attention-backend TRITON_ATTN` works (validated with `Qwen/Qwen3-0.6B`:
  engine started, `/v1/models` and a chat completion answered — test model
  deleted afterwards). 0.32 stays the default; binary-selection pseudo-flags are
  refused for `vllm-docker` and `ocr`, which never resolve `BIN_FLAG_PATHS`.

  Their pseudo-flags (`--llama-k2`, `--llama-next`, `--llama-prism`,
  `--llama-atomic`, `--vllm-025/027/028/nightly`) were removed **from the runner
  and from the parity fixture**: a flag whose binary is gone fails a launch with
  a misleading message, so it must not exist. The Clef build and its `--mmproj`
  have no home here either: Clef was retired on 2026-11-25 and the decision
  model is the d1 container now (see
  [the decision model](#the-decision-model)).
- **`llamacpp`** uses `LLAMA_BIN` from the runner's own environment file
  (`/etc/vllm-runner/paths.env`, loaded by the unit), not from `.env` or the code
  default. On this box it points at the upstream build
  (`/root/llama-cpp-new/build/bin/llama-server`); the TurboQuant fork
  (`bailingmoe3`/`deepseek4`) is still kept in its own `build*/bin/` folder for
  those architectures. Both builds are dynamic wrappers and each folder is
  self-contained, so you switch by the symlink alone — the path is resolved at
  each spawn, the environment file only at import.
- **Ling-3.0-flash (BailingMoeV3)**: custom arch, served via the TurboQuant
  fork. GGUF tensors are `ssm_f`/`ssm_a` (AtomicChat quant), not the upstream
  PR's `ssm_f_a`. Native 256k context. The GGUF under-declares `n_ctx_train`, so
  pass `--rope-scaling none` (the rope-scaling warning is cosmetic).
- **DeepSeek-V4-Flash-0731**: `deepseek4` arch (hybrid sliding-window + MLA), 1M
  native context, **thinking model** → pass
  `--chat-template-kwargs '{"enable_thinking":false}'`. In general, always
  disable thinking in the chat template unless the user wants visible reasoning.
- **NemoChonk Nano 95B A7B (Mistral 5) — Uncensored Q4_K_M, vision, 4 × 512k
  (384k in / 128k out) (2026-12-18).** Catalog name
  `nemochonk-nano-95b-a7b-unc-q4km` (`local:nemochonk-nano-95b-a7b-unc-q4km`),
  engine `llamacpp`; weights from
  `AtomicChat/NemoChonk-Nano-95B-A7B-Uncensored-GGUF`, Q4_K_M in two shards
  (32,013,086,016 + 27,039,804,640 bytes) plus the BF16 projector
  (`mmproj-NemoChonk-Nano-95B-A7B-Preview-BF16.gguf`, 3,375,478,720 bytes) in
  `MODELS_DIR/nemochonk-nano-95b-a7b-unc-q4km/`; SHA-256 checked against the
  repo's `.sha256` files (shards, projector, LICENSE). Run with
  `--ctx-size 2097152 --parallel 4 --n-predict 131072 --n-gpu-layers 999
  --flash-attn on --rope-scaling none --jinja --chat-template-file
  mistralai-NemoChonk.jinja --mmproj mmproj-NemoChonk-Nano-95B-A7B-Preview-BF16.gguf`.
  The official template lives in `MODELS_DIR/templates/mistralai-NemoChonk.jinja`
  (copied from the llama.cpp tree); without it the reasoning and final answer
  arrive mixed. `/props` reports 4 slots of 524 288 (`n_slots = 4, n_ctx_slot =
  524288, kv_unified = false`), **393 216 input / 131 072 output** advertised
  (`ctx_split`), vision + video modalities, and reasoning levels
  `low | high | max` (the template rejects `minimal`, `medium`, `xhigh` with a
  500; the portal retries a playground request without `reasoning_effort`).
  The configuration started at 4 × 256k (192k in / 64k out) earlier the same
  day and was raised to **4 × 512k with a 128k output reserve** on operator
  request — the remaining 384k is input. **Context memory costs 10 KiB per token
  per session** (8 MQA attention layers: 8 KiB; 8 indexer layers: 2 KiB), so
  4 × 512k reserves ~20 GiB of KV/indexer cache on top of the 55 GiB of weights
  and 3.15 GiB projector, and the memory is reserved for the full window at
  launch. Measured after the 512k relaunch: load ~56 s; **21.5 GiB available**
  right after the engine reports running, **16.0 GiB** with live sessions and
  ~4.6 GiB of host/prompt-cache RSS; because llama-server's RAM prompt cache
  may grow up to its 8 GiB default budget, plan for **~10.5–11.5 GiB available**
  in the worst case — the requested 10 GB margin holds, with only ~1–2 GB of
  slack. Four parallel short requests: 1.38–1.54 s each, 17.3–21.4 tok/s per
  slot, all 4 slots busy; text 1.09 s (22.7 tok/s) and vision 2.16 s (« Red and
  blue. ») measured while a long request was generating; a live 120k-token
  request generated at ~27.8 tok/s. **Long prompts are prefill-bound:**
  ~550–720 tok/s prefill; the advertised 384k-token input takes roughly 9–12
  minutes of prefill alone (the earlier 256k sessions had already ingested
  253k-token prompts before client cancellation). While 2–3 huge prefills run, a short
  answer can drop below 1 tok/s (GPU prefill-bound) — capacity, not a fault.
  **Going higher with 4 sessions would break the 10 GB margin** (576k would add
  ~2.5 GiB); for more headroom use 448k/384k or fewer sessions. The mmproj
  graph hits unsupported CUDA `IM2COL` ops and logs a performance warning;
  vision still works. Default `--image-max-tokens` is capped at 2116 (the model
  supports 3025; the flag is not allow-listed).
  **No MTP head and no DFlash drafter for NemoChonk:** the AtomicChat weights
  carry no `nextn_predict_layers` (README: « these weights do not include an
  MTP head »), and no `*-DFlash*` draft for NemoChonk was published on HF as of
  2026-12-18 (DFlash2 covers Qwen3.8-27B, Qwen4-35B-A3B, Muse-Glimmer-30B… but
  not NemoChonk). llama.cpp has the DFlash2 path (`--spec-type draft-dflash2
  --spec-draft-model <gguf> --spec-draft-n-max N`, PR #27342), but the runner's
  llama.cpp allow-list does not expose the speculative flags yet: enabling a
  future drafter means adding `--spec-type / --spec-draft-model /
  --spec-draft-n-max` to `LLAMA_VALUE_FLAGS`, resolving the draft GGUF next to
  the weights like `--mmproj`, putting the drafter beside the shards, and
  rebuilding + restarting the runner (which kills the served model).
- **Qwen3.8-Flash-Next IS multimodal, but served without vision.** Without
  `--mmproj`, `llama-server` announces `{"vision": false}` and answers HTTP 500
  `image input is not supported`. The projector exists (`mmproj-…-F16.gguf`,
  907 MB) but its HF repo is gated. `--mmproj` is on the allow-list with the same
  rule as `--chat-template-file`: FILE NAME ONLY, resolved next to the weights —
  no absolute path, no `..`, no sub-folder.
- **Qwen3.8-27B-Uncensored: GGUF + vision.** Arch `qwen35` (known to the three
  llama.cpp builds), `Q8_0` from `local:qwen38-27b-turbo-fable-cold-fusion-q8`
  (DavidAU *TURBO-Fable-Cold-Fusion-735-882-Heretic-Uncensored-NEO-CODER-MAX*),
  native context 262 144 over 4 slots, **52 GB resident out of 121** (hybrid
  attention keeps a small KV cache). With `--mmproj` (`mmproj-F16.gguf`, 931 MB,
  same repo) the server announces a multimodal model and describes a base64 image
  through LiteLLM correctly (measured on this box: it reads a screenshot of the
  decisions page as « une configuration de décision avec trois questions »).
- **Flash Next IQ3_S oversubscribes memory at 3 × 262 144, and it costs 3.5×.**
  Measured on 2026-10-28, same prompt, same binary: with
  `--ctx-size 786432 --parallel 3 --kv-unified --kv-unified-per-slot 262144`
  the engine allocates 83.6 GiB on the GPU, leaves 21 GiB free and decodes at
  **5.5 tok/s** (893 tokens in 2 min 41) — the 786 432-token KV pool (~30 GiB at
  ~39 KiB/token) does not fit next to the 83.86 GiB of weights, so it spills to
  host memory and every decoded token reads it back. With **2 slots**
  (`--ctx-size 524288 --parallel 2`, same 262 144 per-slot window) the GPU holds
  73 GiB, 38 GiB stay free and it decodes at **19.1 tok/s**. The advertised
  contract is unchanged (196 608 input / 65 536 output per session); the price
  is one session fewer. Symptom before the fix: the `reasoning`, `web search` and
  `image tool` journeys all failed the same way — the stream never ended within
  their timeout.
- **`-MTP` GGUFs load but their MTP block is ignored by llama.cpp.** The repo
  offers both plain and `-MTP` quants; the MTP file declares
  `qwen35.nextn_predict_layers = 1` and `block_count = 65`, and the engine warns
  `unused tensor blk.64.nextn.* -- ignoring` — no speculative decoding, no
  speedup, 15 dead tensors. The measured facts, not a guess: the file loads and
  answers, but the 65th block is unused. `nextn` exists in the binary only for
  `bailingmoe3`.
- **DFlash2 is no longer vLLM-only, but a DFlash draft is target-specific.**
  llama.cpp merged the DFlash/DFlash2 speculative path (PR #27342) and GGUF
  drafts exist for several targets (e.g. `z-lab/Qwen3.8-27B-DFlash2-GGUF`,
  `incoai/Qwen4-35B-A3B-DFlash2`). The draft must match the target model and
  share its tokenizer: a Qwen draft cannot draft a Mistral/NemoChonk model.
  The 27B's move to GGUF (2026-11) predates the wiring and still has no draft in
  its launch args; NemoChonk has no DFlash drafter at all (see its bullet). When
  a matching GGUF draft is published, the runner first needs the speculative
  flags allow-listed, then the catalog adds `--spec-type draft-dflash2
  --spec-draft-model <draft.gguf> --spec-draft-n-max N`.
- **Ternary-Bonsai-2-27B (Q2 + vision)** is the first model that requires a
  third-party binary: **402 of its 851 tensors carry a ggml type our builds do
  not know** (id 142), so loading it fails and a "just to see" attempt costs the
  memory of the served model. Know it BEFORE loading: HTTP `Range` request on the
  GGUF (32 MiB is enough) + read the header (`general.architecture`, type
  projection), then `strings`/`nm` on the candidate binary's `.so` files. It used
  to run on the Prism ML fork build (`ubuntu-vulkan-arm64`, `b10743`,
  `/root/llama-prism/…`) through the `--llama-prism` pseudo-flag; **that path is
  gone** — the fork and the flag were deleted on 2026-10-29, so the model cannot
  be launched today. Three pitfalls if it comes back: that build is older and
  ignores `--kv-unified-per-slot` (use `--ctx-size 1048576 --parallel 4` without
  `--kv-unified` for 4 private 256k slots); its projector is the same as the
  Qwen3.8-27B one; and restoring the flag means a new entry in
  [`vllm-runner-rs/src/flags.rs`](../vllm-runner-rs/src/flags.rs) plus a rebuild
  and a runner restart — which kills the served model.
- **K2-Horizon**: entry **removed from the catalog** and `Q8_0` weights (37.1 GiB)
  **deleted** on 2026-09-13. Serving it again requires re-downloading them, and
  the `k2_horizon` arch is in no llama.cpp build of this repository (fork only,
  opt-in `--llama-k2`). Its reasoning is separate (`reasoning_content`) despite
  the home-made `<ifm|think>` tags, but a per-request `reasoning_effort` leaks
  `</ifm|think_faster>`: only use the Reasoning button.
- **`exllamav3` (TabbyAPI), added 2026-10-01 for MiMo-V2.6-Flash-RL.** The model
  (309B) only exists in a complete version that fits on the GB10 as EXL3 2.27 bpw
  (`benthecarman/MiMo-V2.6-Flash-RL-exl3`, 85.28 GiB). No aarch64 wheel:
  exllamav3 1.5.3 is COMPILED in `/root/venvs/exl3` (torch 2.13+cu130,
  `TORCH_CUDA_ARCH_LIST=12.1`), TabbyAPI in `/root/tabbyAPI`. Pitfalls: TabbyAPI
  writes `logs/` in its own folder (must belong to `vllmrunner`). `/v1/models`
  lists FOLDER NAMES, so the runner republishes a folder of links
  `~/exl3/model/<catalog name>` at every launch. The DFlash drafter returns 3–4
  tokens per SSE fragment (count fragments and you divide throughput by 3 —
  measure on `usage.completion_tokens`). Two flags are pinned by the runner,
  out of reach of `vllm_args`: `--disable-fetch-requests` (otherwise TabbyAPI
  fetches images by URL itself = SSRF) and `--allowed-origins
  https://no-browser.invalid` (auth disabled + CORS `*`). LOCAL PATCH to
  TabbyAPI (`patches/tabbyapi-tool-calls-only-when-declared.patch`,
  to reapply after any `git pull` in `/root/tabbyAPI`): TabbyAPI parsed
  `<tool_call>` even with no declared tool. Limits: no `/metrics` (404), 6
  sessions sharing `--cache-size 262144`, ~10 GB available once loaded. A single
  session runs 17–40 tok/s depending on the DFlash acceptance rate (8 % → 17,
  41 % → 40). 6 simultaneous ~5 tok/s each, ~28 total.
- **`auto-model` alias**: a virtual LiteLLM model (`AUTO_MODEL_NAME`, default
  `auto-model`) that always routes to the **currently-running** chat model.
  Re-pointed on every successful launch (`_point_auto_model()`). The real model
  names stay registered and keep working in parallel. It follows only *launches*,
  not catalog adds. Persisted in the LiteLLM DB, so it survives restarts/reboots.

### Model context — how the advertised window is computed

**What the portal DISPLAYS as "input / output context" is computed, and the
formula decides everything** (`ctx_split`, single source shared with LiteLLM):
`input = --ctx-size − --n-predict` and `output = --n-predict`. Consequence:
**changing `--ctx-size` alone is not enough** to get the advertised pair.

**Current configuration (2026-12-23, `nemochonk-nano-95b-a7b-unc-q4km`)**:
`--ctx-size 2097152 --parallel 4 --n-predict 131072 --n-gpu-layers 999
--flash-attn on --rope-scaling none --jinja --chat-template-file … --mmproj …`
→ engine log `n_slots = 4, n_ctx_slot = 524288, kv_unified = 'false'`, f16 KV
cache, vision enabled, **~111 GiB used, ~10 GiB free**, ~27 tok/s average on
short prompts. Advertised pair: **393216 input / 131072 output**; clients see
`max_input_tokens = 393216`, the REAL limit of a prompt.

Historical reference — **2026-09-14, "path D"** on Qwen3.8-Flash-Next (4 private
256k slots, advertised 196608 / 65536): `--ctx-size 1048576 --parallel 4
--n-predict 65536 --n-gpu-layers 999 --flash-attn on --rope-scaling none` →
`n_slots = 4, n_ctx_slot = 262144, kv_unified = 'false'`, 109 GiB used, ~3 free,
25.6 tok/s solo; 4 simultaneous requests kept 4 slots busy (~13.7 tok/s each,
~55 combined). The same arithmetic applies to the current 512k slots.

A session's window is **shared** between its prompt and its generation
(llama.cpp): announcing "X input + Y output" describes a convention, not two
independent budgets — you need X + Y ≤ the slot window. The memory knobs and the
pitfalls behind these numbers (`--kv-unified`, YaRN, KV-cache quantization, the
v0.5.0 binary A/B) are in
[troubleshooting → the runner](troubleshooting.md#the-runner).


### `--lazy-mode on`: what it fixes, and why it is not optional here

`qwen4exp` pins `per_layer_token_embd.weight` (iq4_nl, ~27 GiB) OUTSIDE the GPU:
its CUDA `get_rows` kernel requires `ne[0] % QK_K == 0`, and that tensor does not
match — so the loader puts it in **anonymous host memory** (RSS 28 GiB, 18 GiB
free). Forcing it onto CUDA0 with `--override-tensor` was measured twice: 74 GiB
of weights + a 20 GiB KV pool do not fit, and earlyoom kills `llama-server`.

The upstream answer (issue **ggml-org/llama.cpp#29932**, still open) is
`-lzm on` / **`--lazy-mode on`**: the tensor's rows are read **on demand from the
mapped file** instead of being kept resident. Measured on this box, same
arguments otherwise:

| | v0.8.0 | + `--lazy-mode on` |
|---|---|---|
| anonymous RSS | 27.2 GiB | **0.4 GiB** |
| free memory | 18 GiB | **42 GiB** |
| load time | 72 s | 16 s |
| decode | 18.3 tok/s | 17.2 tok/s |

~10 % of throughput for 26 GiB back. It is part of the served model's arguments
(`model_configs.vllm_args`); without it the box runs with 27 GiB of pageable
memory that the kernel OOM killer CAN see (unlike GPU allocations).

## The decision model

A decision model is not a chat model: LiquidAI **d1-3B** reads a state and a
schema of typed questions and returns probabilities in **one forward pass**. It
has no chat endpoint, so it cannot be served on `:8000` without replacing the
chat model — and it must not. It runs in its **own container**, started by
the full Compose stack (`d1-decisions` service, container `dgx-d1-decisions`),
published on the docker bridge at `172.19.0.1:8002`:

| Piece | Value |
|---|---|
| Service | `d1-decisions` in `compose.yaml` (part of the full stack; `docker compose up -d d1-decisions`) |
| Image | `dgx-d1-decisions:3b-cu130`, built from `decisions-d1/Dockerfile` (CUDA 13 runtime, torch cu130, `transformers>=5.14`) |
| Weights | mounted read-only at `/app/model`, in **bf16** (`config.json` → `"dtype": "bfloat16"`, loaded in bf16 on the GPU) |
| HTTP | `POST /v1/systemone` served by `decisions-d1/server.py` (FastAPI), plus `GET /health` and `GET /v1/models` |
| Publish | `172.19.0.1:8002:8002` — docker bridge only, never host-wide |

The System One contract (`state`, typed `questions`, `answers`, `usage`) is
[api → decisions](api.md#decisions); the engine answers it itself — there is no
llama.cpp and no GGUF in this path any more. The admin catalog still carries a
legacy `clef-q4km` row; it is a catalog name, not the served model.

Rules, all of them structural or measured:

- **It is a service, not an on-demand process.** Clef was spawned on request by
  the runner; that path was retired with Clef on 2026-11-25. d1 is small (5.9 GiB
  of bf16 weights) and stays warm next to the chat model, so a decision costs
  milliseconds instead of a load on the first one. In the full stack it starts
  with the other services (`restart: unless-stopped`), so it comes up at boot.
- **It never replaces the chat model.** Starting or stopping this service
  touches only its own container.
- **No memory limit on the container.** Compose sets no `mem_limit`: on the GB10
  a container memory cap also caps GPU memory and breaks CUDA loading.
- **The port is on the docker bridge only.** `vllm-restrict.service` admits
  `8002` from loopback and `172.19.0.0/16` and drops it from the VPN — that is
  how LiteLLM and the portal reach it. Nothing is published beyond the bridge.
- **No streaming.** A decision is one pass; `usage.output_tokens` is 0.
- **One decision at a time.** `server.py` serialises calls with a lock; there is
  no slot pool to tune.
- **The runner's `/decisions/*` routes are legacy.** `vllm-runner-rs/src/decisions.rs`
  still answers `/decisions/status|start|stop|logs`, and Admin → Modèles still
  has buttons wired to them, but they do **not** manage this container (a start
  there would try to bind a port the container already holds). Use Compose.

### Running it

1. **Start / stop / inspect** (full stack):
   ```bash
   docker compose up -d d1-decisions      # or restart, stop
   docker compose ps d1-decisions
   docker compose logs -f d1-decisions     # the container's output
   ```
2. **Build the image** if it is absent (compose builds it from
   `decisions-d1/`, or reuses the tagged local image):
   ```bash
   docker compose build d1-decisions
   ```
   The weights live in the directory Compose mounts read-only at `/app/model`
   (`${MODELS_DIR:-/root/models}/d1-3b`). The model ships its own code, loaded
   with `trust_remote_code` from that read-only directory.
3. **Check that it answers**:
   ```bash
   curl -fsS http://172.19.0.1:8002/health
   # {"status":"ok","model":"d1-3B","error":null}
   ```
   `503` with `"status":"loading"` means the weights are still loading; a
   connection refused means the service is down (`docker compose ps d1-decisions`). `GET /v1/models`
   answers `d1-3b`.
4. **Verify end to end**, with a user key:
   ```bash
   curl https://api.example.org/v1/systemone \
     -H "Authorization: Bearer sk-…" -H "Content-Type: application/json" \
     -d '{"model":"d1-3b","state":"test","questions":{"ok":{"type":"noul","instructions":"Is this a test?"}}}'
   ```
   `noul` must come back as a probability. A 400 naming the model means the
   LiteLLM route is not registered; a 503 means the container is loading or down.

**Attachments are refused before any GPU work.** LiteLLM carries no image input
on the System One routes, and the old bypass that relayed them directly to the
engine was closed (it had no key, no spend row and no budget check). Any
non-empty `files` or `images` field now answers **400**; the served decision
model is **text-only** (see [api.md](api.md#decisions)).

## Concurrent sessions (the served chat model)

The advertised contract is **per session**: `input = --ctx-size − --n-predict`,
`output = --n-predict`. How many sessions coexist is `--parallel`: with
`--kv-unified` + `--kv-unified-per-slot N` they share one pool; without
`--kv-unified`, `--ctx-size` is the TOTAL divided among the private slots.

**Current configuration (2026-12-23, `nemochonk-nano-95b-a7b-unc-q4km`)**:
`--ctx-size 2097152 --parallel 4 --n-predict 131072` → **4 private sessions of
524 288**, 393 216 in / 131 072 out each, f16 KV cache, vision enabled, ~10 GiB
free. That is below every media memory threshold (image 40 GiB, video 28, OCR
20, voice 15, ASR 5): no media sidecar can start while the chat model holds the
card, and the validation image journey reports NOT VALIDATED until memory is
freed (stop the chat model or its sidecars first).

Historical measurement — **qwen38-40b, 2026-11-14**: `--ctx-size 1572864
--parallel 6 --kv-unified --kv-unified-per-slot 262144 --cache-type-k q4_0
--cache-type-v q4_0` gave 6 sessions of 262 144, 196 608 in / 65 536 out, ~35 GiB
free, 7.0 tok/s. That model was a dense 40B whose KV cache costs ~125 KiB/token:
six 256k sessions needed 192 GiB of f16 cache, while q4_0 divided it by four.
On Flash-Next the same quantization had collapsed throughput to 0.2 tok/s; on
that 40B it did not. Re-measure before copying either choice to another model.

**Historical limit (qwen38-40b, 2026-10-29)**: three sessions and the image/video
sidecars did not fit together on 121.6 GiB; with `--parallel 3` the FLUX sidecar
(~15 GB) drove the driver into `NV_ERR_NO_MEMORY` and killed the served model.
The memory guard now refuses to start a sidecar rather than let that happen, and
the portal answers `image_service_off` with the free memory. At today's 4×512k
NemoChonk (~10 GiB free), that guard refuses **every** media backend (image
needs 40 GiB, video 28, OCR 20, voice 15, ASR 5); starting one requires freeing
memory first, and stopping the chat model is a maintenance window, never silent.

## Media sidecars

OCR, image, voice and dictation run in dedicated containers, each with its own
docker network and GPU slice; **video** is served by ComfyUI on the host
(systemd, with a relay socket for the portal). They start on first use or from
Admin and are **absent from memory when idle** (one GPU cannot hold the chat
model and several media models at once). They are **never exposed as separate
public UIs**: everything is streamed into the portal, and an unloaded page says
so instead of failing.

- **Never put a `--memory` limit on a sidecar.** On unified memory a container
  memory cap *also caps GPU memory* and breaks CUDA model loading.
- The **dictation ASR sidecar is on-demand**: auto-start on first use (memory
  guard ≥ 8 GiB on `MemAvailable`), 60 s start throttle, idle reaper stops it
  after 10 min. The ASR service is a single FastAPI/uvicorn process; the reaper
  is the portal's background job (`portal-rs/src/asr_reaper.rs`), sharing state
  through `/tmp/dgx-asr-ondemand`. An admin start pins it for 1 h. After a
  reboot, an `asr` brought back by `restart: unless-stopped` lives until the
  first dictation + 10 min idle.
- If a model launch OOMs, **stop a sidecar from Admin** — don't shrink the chat
  model's context. Media errors carry the actual free memory plus « arrête le
  modèle depuis Admin » for the same reason (MiMo holds ~100 of the 121.6 GiB,
  and even a STARTED sidecar may not find the memory to load).
- Host wrappers (`/usr/local/sbin/*-recreate.sh`, `sudoers` fragments) are
  root-owned on the host. Their tracked sources live in the sidecar folders —
  see [architecture](architecture.md#frontend-dgx-portal-frontend).

## Web search (SearXNG + crawl4ai)

Two sidecars on the dedicated `web_net`, neither published: **SearXNG** (`:8080`)
turns a question into links, **crawl4ai** (`:11235`) reads the pages (it cannot
search — it only extracts URLs it is given). Rules that are not obvious:

- The SearXNG `settings.yml` lives in `./searxng/` (git-ignored, holds a
  generated secret) and **must** keep `formats: [html, json]`: JSON is off by
  default.
- crawl4ai refuses to listen beyond loopback without a credential. The token is
  generated once into `./secrets/` and mounted at `/run/secrets/api_token`. The
  file must be world-readable (0644) — the container runs unprivileged and cannot
  read a 0600 root-owned mount.
- **crawl4ai is the most exposed component on this box** — it drives a browser
  over pages entirely controlled by third parties. It has no route to litellm,
  postgres or traefik, and `dgx-web-restrict.service` drops every new
  connection from `web_net` to the host. Never attach it to `default`.
- **Every URL is resolved and checked public before it reaches the crawler**
  (`websearch.public_url`). The network cannot do this: a hostile page can
  redirect anywhere.
- Extraction settings were chosen by measurement (`test_websearch.py`):
  `ignore_links` + `excluded_tags` cut 61–75 % of volume without losing substance.
  `PruningContentFilter` was tried and **rejected** — it strips code blocks.
  **Banners are cleaned line by line, pages are not discarded.**
- The tool phase runs **inside** the SSE generator and emits progress events.
  Running it before the response starts left the client with no bytes for tens of
  seconds and the frontend proxy gave up.

## Weekly dependency pass

Dependabot alerts stay active, but its automatic PRs are on hold (one branch,
`master`) — see [`.github/dependabot.yml`](../.github/dependabot.yml). A weekly
pass, run by the operator from their own tooling (the portal no longer schedules
it), reviews and updates the inventory by hand in one readable batch per
ecosystem:

- **npm** (`dgx-portal-frontend`): `npm outdated`, `npm audit`; minors and
  patches only, with `npm ci`, `tsc`, `eslint`, tests and a production build.
  `@astryxdesign/*` minor/patch bumps stay manual (`npx astryx upgrade`, visual
  check); TypeScript 7 and ESLint 10 mains remain blocked upstream by policy.
- **Rust** (`portal-rs`, `vllm-runner-rs`): `cargo update --dry-run`, then
  `cargo update`, `cargo test --locked`, `cargo clippy --locked --all-targets`.
  The Dependabot alerts (and `cargo audit` in the dependency-audit CI job) decide
  what must not wait for the next batch. The `rsa` 0.9.10 alert
  (RUSTSEC-2023-0071) closed on 2026-12-23: it required **both** `sqlx` 0.9.1
  (its optional MySQL feature no longer pins `rsa` 0.9) and `jsonwebtoken` 12
  with `rust_crypto` (`rsa` 0.10); neither alone removed it from the lockfile.
  `sqlx` 0.9.1 also moved `libsqlite3-sys` to 0.40.0, closing RUSTSEC-2026-0459.
  The documented ignores left are WebAuthn's direct `p256 0.13`
  (crypto-bigint 0.5.5, RUSTSEC-2026-0387) and `ed25519-dalek` 2
  (curve25519-dalek 4.1.3, RUSTSEC-2026-0620 — AVX-512 only, unreachable on
  aarch64); both lift when WebAuthn's stack moves. `chrono`/`chrono-tz` stay
  reported as unmaintained, not blocking.
- **Static-analysis tools**: the pins in `scripts/check-tools.sh` (ruff,
  shellcheck-py, pip-audit, bandit); a new shellcheck can introduce warnings —
  they are fixed in the same batch because CI treats warnings as errors.
- **GitHub Actions**: SHA pins and versions in `.github/workflows/`, checked
  against upstream tags; only a SHA bump when a newer release exists.
- **LiteLLM image**: pull `ghcr.io/berriai/litellm:main-stable`, check the
  embedded version, compare the Prisma migrations (`litellm_proxy_extras/migrations`)
  and probe on a throwaway database before replacing the digest in
  `compose.yaml`; then recreate only the `litellm` service (never the
  chat model) and re-check `runtime/inflight.db` (1 row during, 0 after),
  budgets and SpendLogs.
- **Engines and sidecars** (checked weekly, applied only in a maintenance
  window): llama.cpp upstream commits (the default build can be rebuilt while a
  model is running — the running process keeps its binary; the next launch uses
  the new one), vLLM/ExLlamaV3/TabbyAPI versions (a new engine or flag needs a
  runner restart, which kills the served model — never done without an explicit
  go-ahead), Dockerfiles/base images and the digest-pinned compose images
  (`postgres`, `searxng`, `crawl4ai`). Engine updates are installed and
  documented; activation is deferred to the next launch window.
- **Dependabot alerts**: `gh api repos/.../dependabot/alerts?state=open`; a
  medium/high alert is fixed in the same pass or explicitly justified.

Every batch goes through a branch and a PR (pre-push gate, CI, Kody review,
squash merge), then `./scripts/validate.sh`; no secrets, real names or site
values in commits or PR bodies. Deliberately deferred items (major bumps,
engine activations awaiting a relaunch, sidecar rebuilds) are reported with
their available versions and why they were not applied yet.

## Maintenance mode

An admin toggle that blocks non-admin API/portal traffic **without stopping any
model**, enforced both in the portal and at the edge (Traefik forwardAuth on
`/internal/authcheck/`). Every toggle notifies the alert recipient (Admin →
Config). Destructive actions ask for confirmation first.

## Counters and the dashboard

What the home page and the admin panel actually show — the display conventions
are contracts, not decoration:

- **`/api/modelhealth`** exists for the **1 s** dashboard refresh (throughput +
  TTFT). `/api/home` stays at 5 s (it aggregates spend and probes the sidecars).
  The `vllm_health()` cache is at 1 s.
- **The llama.cpp throughput is read from `n_decode_total`, and from nothing
  else**: during a generation `predicted_tokens_seconds` is 0 and
  `tokens_predicted_total` does not advance (llama.cpp updates them only at the
  END of each request). The displayed value is `Δn_decode_total / Δt ×
  requests_processing` — the factor is NOT optional: one decode step produces one
  token PER active slot, and without it the dashboard divided the real throughput
  by the number of sessions (measurement of 2026-09-11: **17.4 displayed for 69.5
  tok/s actually delivered** with 4 sessions). Pitfall:
  `n_busy_slots_per_decode` looks made for this but is an average since startup —
  unusable.
- **llama.cpp has no request counter**: displaying `n_decode_total` as "served
  requests" announced 39 303 requests for 39 303 tokens. `'requests'` is `None`
  for this engine and the UI shows « — ».
- **LiteLLM strips llama.cpp's `timings`** (verified on a real stream) — the TTFT
  shown is measured by the portal (request start → first token), which is in any
  case the delay actually endured.
- **A throughput of 0 does NOT mean "engine idle": most often it is PREFILL**
  (2026-09-14: 4 requests in flight, `n_decode_total` advancing by a single step
  in 6 s, prefill at 248 tok/s). Hence the input counters (`tokens_prompt`,
  `tps_prefill`) on the home page.
- **Cumulative counters and their exact averages**: `tokens_predicted_total /
  tokens_predicted_seconds_total` is a RATIO of two engine counters (158 729 /
  11 921.9 = **13.3 tok/s** on this server), insensitive to probe frequency. vLLM
  publishes no generation seconds: `tps_moyen` stays `None`, we invent nothing.
  `prompt_tokens_seconds` is a gauge of the **LAST** prefill (0 when idle) — so
  `tps_prefill` is `None` when nothing has just been ingested. The decode average
  is hidden below 300 s of cumulative generation: after a counter reset it would
  read 47 tokens / 192 s = 0.2 tok/s, worse than nothing.
- **The "generated tokens" total survives engine counter resets**
  (`model_counters`, SQLite): the last seen value is archived when the counter
  moves backwards. Measurement of 2026-09-14: a drop is **NOT necessarily a
  relaunch** — `tokens_predicted_total` went from 158 864 to 47 with the same pid
  (7 h 56, `NRestarts=0`): a KV cache reset gives the same signature. For an
  accounting figure, the reference is LiteLLM (`SUM(completion_tokens)`).
- **The admin live-supervision card (`GET /api/admin/live`) carries AGES,
  identities and per-user token counts.** It replaced the 30-minute badge list
  on the home page (26/12/2026): per account it merges the `dgx_inflight`
  callback (observed in-flight requests, now with live decoded-token progress),
  portal `inflight_requests` (live token estimate and decode clock, fallback),
  and today's `LiteLLM_SpendLogs` (generated/input/cache tokens, requests, wall
  time, local day; cached 5 s). `max(callback, portal)` sessions — never the
  sum, they see the same portal request; the callback estimate wins for live
  decoded tokens, the portal gauge is the fallback. Engine slots come from
  `vllm_health()`; `/health/backlog` (LiteLLM docs `proxy/health`) adds the
  gateway in-flight/queued/rejected counters. The card polls every 2 s and is
  admin-only. The legacy `active_users` (ages, 30-minute window, `live` under
  15 s) stays on `/system/stats` only; `/api/home` no longer computes it.
- **Per-user decoded tokens come from the callback's streaming iterator hook**
  (28/12/2026): `async_post_call_streaming_iterator_hook` observes each streamed
  chunk (content, reasoning, tool-call arguments) and estimates decoded tokens
  as `ceil(chars / 4)` — the proxy exposes no token ids — with an exact count
  when a final `usage` chunk carries `completion_tokens`. It writes
  `inflight.tokens`/`decode_since` at most once per second, yields chunks
  unchanged and swallows every observation error. Overriding that hook takes
  the proxy off its no-override streaming fast path; verify streaming/TTFT
  after a LiteLLM restart. Non-streaming requests show no live estimate until
  they finish (SpendLogs is then exact). The completed reference remains
  `SUM(completion_tokens)` in SpendLogs; the per-user `Débit moy.` divides
  generated tokens by the wall time of finished requests (prefill and queueing
  included — an approximate supervision figure, not the engine decode speed).
- **The served model is the engine's, not the requested alias.** All registered
  model groups point at the same engine; a client can request a stale group
  (e.g. `qwen4-…`) while a different model is loaded. The card displays
  `modelhealth.model` (engine truth) and adds `requested: …` only when the
  callback/portal's requested models differ (`auto-model` ignored).
- **A request IN FLIGHT has NO identity in LiteLLM or the engine**: SpendLogs
  rows land at request END (44 minutes without a single write while two sessions
  worked), LiteLLM exposes no in-flight endpoint, and `requester_ip_address` is
  Traefik. The only OBSERVED attribution is the **`dgx_inflight` callback**
  (`litellm/litellm_inflight.py`, mounted into the proxy): it records request
  openings/closings in `./runtime/inflight.db`, mounted read-only on the portal
  side (`DGX_INFLIGHT_DB`). Rules not to "simplify": on the pinned LiteLLM
  1.114.2, **opening** uses the synchronous `log_pre_api_call`, while
  **closing** uses `async_log_success_event` / `async_log_failure_event` (the
  async twins of the pre-call hook are still never called; measure on a
  throwaway container before trusting a new pin — see the operator notes).
  `docker compose up -d` does not reload a modified
  mounted file (use `restart`). It is SQLite because the proxy image has no
  PostgreSQL driver. A write error never surfaces (it goes to the proxy's error
  output). The **oldest** request of an account gives the displayed age. Expired
  rows are swept after 2 h. A missing file falls back to the previous behaviour.
- **`vllm_health()` exposes `slots`** (llama.cpp `/slots`): busy sessions, age of
  the oldest one, and ingestion progress — the only description available DURING
  a request. `/slots` does not exist on vLLM (→ `None`, never 0). The age restarts
  from zero when the portal restarts.
- **Engines without `/metrics` (TabbyAPI)** get their dashboard back from
  LiteLLM's SpendLogs, plus a live decode gauge: `chat_routes` counts the
  streamed characters (`tokens ≈ chars/4`, calibrated later on the exact
  `usage.completion_tokens` of each finished request — measured 3.44 chars/token
  on MiMo) and `stats.live_decode_rate()` divides by the **decode time**, not
  the request age. The prefill rate = `usage.prompt_tokens / measured TTFT`.
- **LiteLLM does not throttle throughput** (verified 2026-09-11: 33.0 tok/s
  non-stream and 33.3 streaming through the proxy against 32.2 direct). A lower
  perceived throughput comes from elsewhere: the playground measures FROM THE
  FIRST TOKEN (TTFT excluded), and concurrency (4 sessions drop to ~18 tok/s each
  for 70 combined).

## systemd services

| Unit | Role |
|---|---|
| `vllm-runner.service` | The runner daemon (non-root `vllmrunner` user) |
| `vllm-restrict.service` | iptables: host ports **8000**/**8001**/**8188** limited to localhost + Docker bridge, and dropped on the VPN interface in the `raw` table (where the VPN's own ACCEPT cannot pre-empt it) |
| `dgx-docker-restrict.service` | DOCKER-USER rules: each Docker-published port listed in `/etc/default/dgx-firewall` (site file, template `systemd/dgx-firewall.example`) only accepts the sources listed there; IPv6 keeps loopback only. Lists the CONTAINER port (the web UI published 5000→3000 is **3000**) |
| `dgx-web-restrict.service` | Drops new connections from the web-search network to the host |
| `dgx-ocr-restrict.service` | Prevents the OCR container from opening a connection to the portal |
| `dgx-traefik-boot.service` | One-shot at boot: waits for DNS, then restarts Traefik once (avoids the plugin/ACME race that 404s the site after a reboot) |

## Monitoring and backups (host, systemd)

Systemd timers + scripts (in [`monitoring/`](../monitoring/) and [`scripts/`](../scripts/)), running **as
root** on the host (access to the docker socket + the 600 `.env`).

- **`dgx-monitor.timer`/`.service`** (every 5 min) → `monitoring/monitor.py`:
  probes the always-up **core** (`vllm-runner` `:8001`, containers `traefik` /
  `dgx-litellm` / `dgx-litellm-postgres` / `dgx-portal-rs` / `dgx-portal-frontend`) and sends an
  alert email to the alert recipient (Admin → Config) when a service goes down,
  then a recovery email. The SMTP settings are read through the portal
  container and kept in a root-only copy (`/var/lib/dgx-monitor/smtp.json`), so
  the alert still goes out when the portal itself is down.
  **Data integrity**: a conversations/media-jobs watermark is stored in the sticky
  state. A drop below 40 % of the watermark (database reset — happened on
  04/09/2026, stayed invisible for 3 days) triggers the same alert. **Sticky**
  state in `/var/lib/dgx-monitor/state.json` (1 alert per incident). The media
  sidecars are **on-demand**: not probed, to avoid false positives. The monitor
  also probes the **freshness of the last backup** (`/var/backups/dgx/state.json`,
  < 26 h): a missing/old backup counts as a service down.
- **`dgx-backup.timer`/`.service`** (daily 03:00) → `scripts/backup.sh`:
  consistent SQLite copy of the portal database, `pg_dump` of the LiteLLM
  database, `compose.yaml`, `.env` and `secrets/`, archived. **Admin →
  Stockage** chooses where it goes (local `/var/backups/dgx/archives`, 0700,
  the S3 bucket of Admin → Config, or both) and how many archives each keeps
  (default 7). The upload runs inside the portal (`portal-rs/src/backups.rs`: the
  bucket keys never leave it) and the archive is **read back from the bucket**
  before the run counts as a success; a failed upload keeps the archive locally
  and the run reports the failure. It writes `/var/backups/dgx/state.json`,
  which the monitor and the Admin panel read, and runs the **orphan sweep** of
  the generated files (`portal-rs/src/media_store.rs`). **The archive contains `.env`
  and the databases — the bucket must be private.**
  The portal also writes a `.db_initialized` marker: marker present + empty
  database at startup → infra alert. Restoration: download the archive, then
  `docker cp` of the `.db`/SQL dump and `pg_restore`/`psql`.

The nightly archive is **encrypted** (AES-256 symmetric, GPG with iterated
SHA-512 S2K and a sidecar SHA-256 digest; it holds `.env` and `secrets/`, so it
never leaves the box in clear). Use `./scripts/restore-drill.sh [archive]` to
decrypt and verify it: the script passes the passphrase to `gpg` without a TTY
(`--pinentry-mode loopback --passphrase-fd 3`), checks the digest, untars the
archive and runs `PRAGMA integrity_check` on the database copy. If you must
decrypt by hand, use the same flags; the passphrase is `BACKUP_PASSPHRASE` in
`.env`.

Losing `BACKUP_PASSPHRASE` makes every archived secret unreadable; keep a copy
with the database key, outside the machine.
  **Timeout trap, measured 2026-10-29**: the client used ONE 60 s timeout for every call to S3,
  uploads included. The archive grew from 38 to 65 MB, the
  upload took longer than a minute, and the backup failed with the useless
  message « error sending request ». Transfers now get **900 s**, metadata calls
  keep 60 s, and the error names the cause (timeout with its budget, unreachable
  endpoint, or a plain failure). If a backup fails again, read the message before
  suspecting the network.
- **`dgx-logs.timer`/`.service`** (daily 03:30) → `scripts/logs-to-s3.sh`:
  ships the platform logs to `DGX_S3_LOGS`.
- **`dgx-validation.path`/`.service`** → `scripts/validate.sh`, started when the
  Admin's « run the validation » button writes `runtime/validation/demande.txt`
  (a per-run token that the service echoes; a stale verdict cannot be replayed).
  Cargo's target directory is `XDG_CACHE_HOME=/var/cache/dgx-validation`
  (`CacheDirectory=dgx-validation`), not `<repo>/.cache`; the old
  ReadWritePaths on the absent directory made systemd fail with 226/NAMESPACE.
  `runtime/validation` is `3770 root:10001` (sticky + setgid): the portal writes
  the trigger and reads the log, but cannot replace the root-owned log.

Health endpoints (portal side): `GET /healthz` gives minimal **public** liveness
`{ok, time}` (healthcheck / probe). `GET /api/health` gives aggregated
**connected** state (`runner`, `litellm`, `chat`, `video/ocr/voice/image` as
`ready`/`on_demand`).

## After a reboot

See [troubleshooting → reboot recovery](troubleshooting.md#after-an-unexpected-reboot):
auto-resume restores the model, `dgx-traefik-boot.service` handles the
Traefik/DNS race, and a short checklist covers the rest.

## Updating a sidecar image (the tag is not obvious)

The recreate scripts are what the runner calls, and they name the image the
container will run — not the tag you may have built by hand (`images.yaml` is
the single catalogue):

- `asr-recreate.sh` → **`dgx-asr:cu130`** (`docker build -f asr/Dockerfile -t dgx-asr:cu130 asr/`)
- `image-recreate.sh` → **`dgx-image-gen:flux2-klein-4b`** (`docker build -f image-gen/Dockerfile -t dgx-image-gen:flux2-klein-4b image-gen/`)
- `voice-recreate.sh` → **`dgx-voice-chatterbox:2.0.0-cu130`** (`voice/Dockerfile`)
- `voice-qwen-recreate.sh` / `voice-qwen-custom-recreate.sh` → **`dgx-voice-qwen:cu130`** (`voice-qwen/Dockerfile`)
- `voice-kyutai-recreate.sh` → **`dgx-voice-kyutai:1.6b-cu130`** (`voice-kyutai/Dockerfile`)

A rebuild under another tag changes nothing: the running container keeps the old
image, and the version check (`docker exec asr python3 -c
'import torch; print(torch.__version__)'`) is the only way to know. Measured on
2026-10-29: the ASR test passed on a container still running torch 2.10 while the
new image (2.14.1) sat unused, because the container had not been recreated.
After building, recreate with the script (`HOME=/root bash
asr/asr-recreate.sh openai/whisper-large-v3-turbo`,
`sudo /usr/local/sbin/image-recreate.sh black-forest-labs/FLUX.2-klein-4B flux2-klein-4b 'FLUX.2 Klein 4B' 4 1.0`). The five arguments are
model id, local slug, display name, steps and guidance — the image catalog
(`image_configs`) carries them, and launching from Admin sends the same.

## Edge0 145B — removed on 2026-11-23

The model (106 GB under `/root/models/Edge0-145B-NVFP4`), its `strata` engine
(`/root/Edge0`, 1.1 GB) and its catalog entry were **deleted** on 2026-11-23 to
make room for Inkling-2-Mini. Its place is taken by:

```
inkling-2-mini-abliterated   local:inkling-2-mini-abliterated   llamacpp
  --ctx-size 2097152 --parallel 4 --n-predict 393216 --n-gpu-layers 999
  --flash-attn on --jinja --rope-scaling none
  --cache-type-k q4_0 --cache-type-v q4_0
```

4 sessions of 512k (advertised 128k in / 384k out), q4 KV cache, ~19-21 GiB free.
Measured: 19.4 tok/s at 512k/session, 29.3 tok/s at 384k/session.

Nothing to rebuild: the engine is gone with it. `edge0` remains a recognised
engine name in the runner's allow-list so an old catalog row cannot crash it, but
it answers "engine not installed".

## Web search as an MCP server (for agents outside the portal)

The playground searches for itself when the request is explicit (see the chat
section), which is what a model without function calling needs. Outside the
portal (OpenCode, the harness, any MCP client), the same two sidecars are
exposed by a small stdio server:

```sh
python3 scripts/mcp-websearch.py     # JSON-RPC per line on stdin/stdout
```

Two tools: `web_search(question, count)` and `read_pages(urls)`. It reaches
SearXNG and crawl4ai **through their containers** (`docker exec`), so nothing is
published and `web_net` keeps its isolation.

OpenCode cannot search the web on its own without a paid provider (Exa,
Firecrawl, Parallel, Tavily, TinyFish — all API keys). It speaks MCP, so:

```sh
opencode mcp add websearch -- python3 <repo>/scripts/mcp-websearch.py
opencode mcp list          # expect: ✓ websearch   connected
```

or by hand in `opencode.jsonc`:

```jsonc
{ "mcp": { "servers": { "websearch": {
  "type": "local", "command": ["python3", "<repo>/scripts/mcp-websearch.py"] } } } }
```

The tool description tells the model to call it **whenever the user explicitly
asks for a web search** — the same rule the portal applies on its own side.

## Adding a model from the console

Admin → Models → « Add a model » starts with a **live Hugging Face search**,
filtered on the category's task. Picking a result calls
`POST /admin/model/preset`, which reports what the repository actually contains:

- a `.gguf` means **llama.cpp**; a safetensors checkpoint means **vLLM**;
- the context comes from the **GGUF header** (`<arch>.context_length`, read with a
  512 KiB HTTP `Range` request — the tensors are gigabytes away) or from
  `config.json` (`max_position_embeddings`);
- the engine arguments follow from both, and the file sizes give the download.

Adding then downloads the weights: a catalog row alone would be refused at launch
with « not in HF cache — download it first ».

**Gotcha that costs an afternoon**: the download runs as `vllmrunner` with
`HF_HOME=/root/.cache/huggingface`, so the Hugging Face token there must be
readable by that account — `0640 root:vllmrunner`, not `0600 root:root`.
Otherwise every download dies on `PermissionError: … /token`.

Voice sidecars no longer mount that cache (run-6): each engine uses its own
`~/.cache/huggingface-voice*` directory and `HF_TOKEN_PATH=/app/no-hf-token`, so
the host token is not exposed and the runner's cached weights cannot be altered
from a voice workload. Only the runner and the read-only decisions container
share the runner cache now.
