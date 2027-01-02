# Using the API

OpenAI-compatible endpoint: **`https://api.example.org/v1`**. Every call needs a
key issued from the portal (`Authorization: Bearer sk-…`).

```bash
curl https://api.example.org/v1/chat/completions \
  -H "Authorization: Bearer sk-your-key" \
  -H "Content-Type: application/json" \
  -d '{"model":"auto-model","messages":[{"role":"user","content":"Hello!"}]}'
```

Claude-native clients can use the Anthropic-compatible
**`POST https://api.example.org/v1/messages`** instead, with the same keys and
budgets.

The API hostname is served directly (TLS at the reverse proxy), not through
Cloudflare, so API clients do not need a browser-like `User-Agent`; `curl`,
`requests` and library agents all reach the gateway. The portal hostname is
Cloudflare-proxied and keeps its own browser-integrity check.

Keys, spend and budgets are managed from **Settings ▸ API keys** — see
[features → API keys](features.md#api-keys) and the
[budget model](configuration.md#token-budget-model).

## The `auto-model` alias

Because the admin swaps the running chat model from time to time, hard-coding a
model name means editing every client on each swap. Instead, point clients at the
virtual model **`auto-model`**: it is a LiteLLM alias that always routes to the
chat model currently loaded, re-pointed automatically on every launch. Wire it
once and never touch your config again — the real model names stay registered and
keep working in parallel if you'd rather pin to a specific one.

The alias carries the running model's capabilities through LiteLLM: `/model/info`
and `/model_group/info` report `supports_vision: true` whenever the enabled model
was launched with image input (`--mmproj` for llama.cpp, `--vision true` for
exllamav3, `--limit-mm-per-prompt` for vLLM), and `auto-model` inherits that
flag. Images are therefore accepted as OpenAI `image_url` content parts by
`POST /v1/chat/completions` for `auto-model` or the served model name, exactly as
in the playground — they are not a playground-only feature. The routes of a
model that is already serving are refreshed at portal startup, so a capability
fix reaches `auto-model` without relaunching the model.

The same alias is also registered as **`custom/auto-model`**. Some
OpenAI-compatible clients prepend a `custom/` provider prefix to the model id
they send (for example `CUSTOM_OPENAI_MODEL=auto-model` in Decepticon); both
spellings route to the running chat model, carry the same capabilities and are
re-pointed on every launch.

## Integration snippets

The **Settings → API keys** panel generates ready-to-paste snippets for Claude
Code, OpenCode, Hermes Agent, Codex CLI, Aider, Continue.dev, Cursor, LangChain,
the Python SDK, cURL and env vars — key and endpoint pre-filled, with
**`auto-model` selected by default** while every named model stays selectable.

> For **OpenCode**, the config uses a dedicated `dgx` provider (not `openai`)
> so it won't clash with an official OpenAI account.

## Media — image, dictation, voice

Three of the platform's media services are exposed **through LiteLLM**, on its
own OpenAI-shaped routes, with the caller's **API key** — the same key, the same
budget, the same logs as chat. Nothing is public.

| model | route | service |
|---|---|---|
| `image` | `POST /v1/images/generations` | FLUX.2 Klein 4B (`image-gen`) |
| `dictation` | `POST /v1/audio/transcriptions` | Whisper turbo (`asr`) |
| `voice` | `POST /v1/audio/speech` | Chatterbox / Kyutai (`voice`) |

```bash
# image → base64 PNG
curl -s http://127.0.0.1:4001/v1/images/generations \
  -H "Authorization: Bearer $DGX_API_KEY" -H 'Content-Type: application/json' \
  -d '{"model":"image","prompt":"a red fox in the snow","size":"768x768"}'

# dictation → {"text": "..."}
curl -s http://127.0.0.1:4001/v1/audio/transcriptions \
  -H "Authorization: Bearer $DGX_API_KEY" \
  -F "file=@memo.wav" -F "model=dictation" -F "language=fr"

# voice → mp3 bytes
curl -s http://127.0.0.1:4001/v1/audio/speech \
  -H "Authorization: Bearer $DGX_API_KEY" -H 'Content-Type: application/json' \
  -d '{"model":"voice","input":"Bonjour, ceci est un test."}' -o out.mp3
```

**Why it goes through the portal.** The four media services live on their own
docker networks (`image_net`, `asr_net`, `voice_net`) and behind the loopback
relay for ComfyUI. `litellm` is alone on the default network and can reach none
of them. `portal-rs` is the only process on all of them, so it carries the
OpenAI-shaped routes (`/v1/images/generations`, `/v1/audio/transcriptions`,
`/v1/audio/speech`) and LiteLLM calls it as an `openai/...` model with
`api_base: http://portal-rs:<PORTAL_RUST_PORT>/v1` (`5100` unless `.env` overrides it; the value is never written literally in a tracked file — the secret hooks compare against `.env`).

**Why not pass-through endpoints.** The pinned LiteLLM (1.114.2, see `compose.yaml`) has them, and they
authenticate the caller's key — but they also require
`allowed_passthrough_routes` on the key, which answers *« This feature is only
available for LiteLLM Enterprise users »* (measured). Registered models use the
normal key RBAC instead, so no enterprise feature is needed.

**OpenAI names, not the sidecars'.** Clients send `file`. The ASR service wants
`audio`. The portal rewrites the multipart **field name** in place (the boundary
and the filename are untouched, `tests` covers it) rather than forcing every
client to know our shape.

**Billing, honestly.** Media calls are billed in the same **token-equivalent
budget unit** as chat: `scripts/register-media-models.sh` registers the cost
fields under `litellm_params` (where LiteLLM 1.114.2 keeps them; it drops the
same fields from a top-level `model_info` on `/model/new`) with these defaults,
overridable through `MEDIA_*_UNITS*` in `.env`:

| model | cost field | default units |
|---|---|---:|
| `image` | `output_cost_per_image` | 25,000 / image |
| `dictation` | `input_cost_per_second` | 200 / audio second |
| `video` | `output_cost_per_second` | 10,000 / output second (2–15 s clamped) |
| `voice` | `input_cost_per_character` + `input_cost_per_second` | 50 / character, 5,000 / second |

So the account's `max_budget` (200M units/week by default) bounds media GPU
work too: roughly 8,000 images, 277 h of dictation, 5.5 h of video or ~20,000
200-character voice calls per week. Before run-6 these routes were registered
with fractional per-second prices (or recorded at cost 0), so the token budget
never bound media consumption. Costs remain visible in `LiteLLM_SpendLogs`.

**Costs are the token budget.** Chat and decision routes are registered at one
budget unit per token, cache-read and cache-creation tokens included explicitly at
the same unit, so a key's spend reads as tokens and its `max_budget` is a token
quota; a currency price set there would break quotas (see
[configuration → token budget model](configuration.md#token-budget-model)). The
leaderboard's « ce que ça aurait coûté » is a separate **reference price** computed
by the portal from tokens and manually configured per-million rates — a default in
Admin → Config → « Classement », optionally overridden per model in Admin → Models.
It prices cached prompt tokens at the configured cache-read rate and
cache-creation tokens at the cache-creation rate (regular input at the input rate),
using the counts LiteLLM records in each SpendLogs row's metadata. It is an
indication, not an invoice, and LiteLLM does not display it.

### Video — asynchronous, like OpenAI's

The `video` model speaks LiteLLM's `video_generation` mode: `POST /v1/videos`
returns an id, `GET /v1/videos/{id}` reports `queued` / `in_progress` /
`completed`, and `GET /v1/videos/{id}/content` streams the MP4. The portal
translates those three calls onto the ComfyUI workflow it already owns
(`comfyui_generate` / `comfyui_status` / `/view`).

```bash
curl -s http://127.0.0.1:4001/v1/videos \
  -H "Authorization: Bearer $DGX_API_KEY" -H 'Content-Type: application/json' \
  -d '{"model":"video","prompt":"a wave in slow motion at sunset","seconds":3}'
# → {"id":"video_…","status":"queued", …}

curl -s "http://127.0.0.1:4001/v1/videos/<id>" -H "Authorization: Bearer $DGX_API_KEY"
curl -s "http://127.0.0.1:4001/v1/videos/<id>/content" -H "Authorization: Bearer $DGX_API_KEY" -o out.mp4
```

Three details worth knowing, all found by testing:

- **LiteLLM posts a FORM**, not JSON (`/v1/videos` accepts a reference file), so
  the portal parses both. Answering 415 to the gateway would have been a
  self-inflicted outage.
- **`seconds` is a string** in LiteLLM's `VideoObject`: a float fails its
  validation with « Input should be a valid string ».
- **ComfyUI is only reachable through `comfyui-relay.service`** (socat
  172.19.0.1:8188 → 127.0.0.1:8188). That relay was stopped and DISABLED on
  2026-10-15, which silently broke video for everyone until 2026-10-29. It is
  enabled again. If video answers « service média injoignable », check
  `systemctl status comfyui-relay` first.

## Decisions

A **decision model** answers typed questions about an input instead of writing
text: a yes/no probability, a pick from a fixed list, a score on an ordered
scale. The platform serves one, LiquidAI **d1-3B**, in **bf16** (its
`config.json` declares `"dtype": "bfloat16"`, loaded in bf16 on the GPU),
registered as **`d1-3b`**, on the same gateway and with the same keys and
budgets as chat. It is **not** a chat model: `/v1/chat/completions` does not
exist for it. The engine is the `dgx-d1-decisions` container
(`d1-decisions` Compose service, container `dgx-d1-decisions`), which serves `/v1/systemone` itself — there is
no llama.cpp and no GGUF in this path. The admin catalog still carries a legacy
`clef-q4km` name. It is a catalog label, not the served model.

### Images

The model is multimodal in principle (d1-3B is built on LFM2.5-VL), but the image
path is **closed**, not merely unwired:

- the workbench page offers up to **four images** (4 MB each), and `POST
  /api/decisions/run` now answers **400** as soon as a request carries a non-empty
  `files` or `images` array. Attachments used to be relayed straight to the engine,
  which took them out of the gateway: no API key, no spend row, no budget check —
  the accounting control every other GPU route obeys. That bypass is gone. The
  portal only reaches the engine through LiteLLM, with the caller's key.
- the engine side was never working anyway: the page sends `files` while the d1
  server reads `images`, and it passes raw `data:` URLs where decoded images are
  expected. Measured 2026-11-28: `files` is silently ignored (text-only answer),
  `images` answers **500**.

Treat the served model as **text-only** until the gateway carries image input.
When it does, the two sides must also agree on the field name *and* decode the
data URLs — three changes, which is why the refusal is the honest state today.

Two routes, one model (LiteLLM serves both from the same deployment; the model
is registered with `mode: decisions`):

```bash
# System One — the native shape (state + typed questions)
curl https://api.example.org/v1/systemone \
  -H "Authorization: Bearer sk-your-key" \
  -H "Content-Type: application/json" \
  -d '{
    "model": "d1-3b",
    "state": "Client : facturé deux fois pour la commande 4411, personne n a répondu.",
    "questions": {
      "remboursement": {"type": "noul", "instructions": "Le client demande-t-il un remboursement ?"},
      "equipe": {"type": "choice", "instructions": "Quelle équipe doit traiter ce message ?",
                 "criteria": {"facturation": null, "livraison": null, "technique": null}},
      "urgence": {"type": "score", "instructions": "À quel point est-ce urgent ?",
                  "criteria": ["peut attendre", "cette semaine", "dans la journée", "tout de suite"]}
    }
  }'
```

```bash
# OpenAI Decisions — the same questions in OpenAI's format
curl https://api.example.org/v1/decisions \
  -H "Authorization: Bearer sk-your-key" \
  -H "Content-Type: application/json" \
  -d '{
    "model": "d1-3b",
    "input": "Client : facturé deux fois pour la commande 4411.",
    "questions": [
      {"type": "predicate", "name": "remboursement", "instructions": "Demande-t-il un remboursement ?"},
      {"type": "choice", "name": "equipe", "instructions": "Quelle équipe ?",
       "choices": [{"value": "facturation"}, {"value": "livraison"}]}
    ]
  }'
```

The answer carries, per question, the decision and its probabilities
(`noul` → `noul`, `choice` → `choice` + `probabilities` + `confidence`,
`score` → `score` + `legend` + `probabilities` + `confidence`), plus `usage`.
Facts worth knowing before writing a client:

- **No streaming.** A decision is one forward pass. LiteLLM documents the
  decision routes as non-streamed, and there is no `stream` field to send.
- **`state` may be text or JSON.** JSON is sent to the model as JSON text.
- **`choice` takes 2 to 255 options, `score` 2 to 10 levels, 128 questions at
  most** (the System One API). The portal's own page caps at 32 questions and a
  64 KiB state.
- **Keys, budgets, spend apply**: the call goes through LiteLLM like chat, so
  a spent budget answers **429**. The model has no vendor price. The route is
  stamped at 1 like the other self-hosted models.
- The engine is the **`d1-decisions` service**: it comes up with its systemd
  unit, stays warm (5.9 GiB of bf16 weights) and never replaces the chat model.
  `docker compose ps d1-decisions` or `curl http://172.19.0.1:8002/health` tells
  you whether it answers. A 503 from the API means the container is loading or
  down.

## Thinking over the API

Thinking is **off by default** for API clients and opt-in — pass
`"chat_template_kwargs": {"enable_thinking": true}` (or a `reasoning_effort`) to
ask for it. This default is registered at the LiteLLM model level (plus the
`extra_body` twin for the Anthropic adapter). An explicit request always wins.
Measured: without the default, the reasoning ate the whole output budget (41
tokens against 3, content empty). See
[features → model thinking](features.md#model-thinking-reasoning).

## Request contract notes

A few shapes the API answers, worth knowing before writing a client (they were
all checked against the real routes):

- `/admin/settings`, `/api/memory/facts`, `/api/memory/enabled` are **POST-only**
  (405 is right for a GET).
- `budget/set` takes `budget`. `model/request`
  takes JSON with a **media** category (`image`/`video`/`ocr`/`voice`).
- `account/delete` with a bad confirmation answers **409** « Confirmation
  requise » with the inventory of what would be lost.
- On the Cloudflare-proxied portal hostname, a **502** body is replaced by
  Cloudflare's own error page (503 passes through intact); user-facing errors
  that must reach the browser therefore avoid 502 there. The API hostname is
  served directly (TLS at Traefik, no Cloudflare), so its JSON answers are not
  rewritten by an edge.
- A key is required for everything through the gateway. Budgets are enforced by
  LiteLLM (**429** `ExceededBudget` past the cap).

### `gpt-5-dgx` — the alias that makes Kodus offer thinking

Kodus (`kodustech/kodus-ai`) does **not** ask an endpoint what it can do: it maps the
model id to a known family (`libs/llm/providers/kernel/model-family.ts`) and greys out
its whole thinking selector for anything it does not recognize — its own comment names
`llama`, `mimo` and **`qwen`** as belonging there. A `qwen…` id therefore shows
« This model doesn't support reasoning » however complete our `/model/info` is.

`gpt-5-dgx` is the same model under an id Kodus's `openai` family recognizes, so its
picker offers Off / Medium / High and sends `reasoning_effort` — the vocabulary the
engine accepts. Two facts measured on 2026-11-26:

- LiteLLM forwards `reasoning_effort` **as told when the model_info advertises the exact
  levels of the engine** (`low`, `medium`, `xhigh`, read from
  `/props → chat_template_caps`). Advertising a wider list made the template refuse
  `high` with a 400.
- the whole standard scale works through the alias: `none` → 0 characters of reasoning,
  `low` → 107, `medium` → 140, `high` → 98 (clamped to the nearest supported level).

The clean fix remains upstream (a `qwen` family in that file) — the alias is a shim for
a client that decides by name, and it is named so on purpose: it is NOT an OpenAI model.
```
