# Configuration

`.env` only starts the stack: its two public origins and the generated
infrastructure secrets. Everything an operator tunes (LDAP, SSO, SMTP, the alert
recipient, the security contact) is set from the web interface, **Admin →
Config**, and stored in the portal database. For the install itself, see
[deployment](deployment.md).

## First start: the owner account

A fresh instance has no account. Open `DGX_WEB`: the login page offers to create
the **owner** — a local administrator the other admins cannot delete, demote,
disable or block. It asks for the **setup token** printed in the portal's log
(and written to `data/setup-token` in the portal volume):

```
docker logs portal-rs 2>&1 | grep setup
```

The page is public, and a fresh instance can be reachable from the internet
before its operator opens it: the token is what stops the first visitor from
owning the platform. It is single-use, and setup is only offered while nothing
administers the instance (no enabled local admin, no directory account with the
admin right). Then Admin → Config for the rest.

## Secrets first

> `.env` is **gitignored** — no secret is committed. `.env.example` holds only placeholders.
>
> A secret never goes in git — messages included. Three guards cover it:
> `scripts/pre-commit-check.sh` (installed as `.git/hooks/pre-commit`, refuses the
> commit — message, staged diff, forbidden filenames, and any LIVE value of
> `.env`), `scripts/pre-push-check.sh` (same on the pushed range) and the CI
> `secrets` job. Real credentials go only in `.env` and local-account passwords
> (hashed in `local_users`) — never print a password to output, never write one
> into a tracked file.

## `.env` keys

`docker-compose.yml` injects these into `portal-rs` / `litellm`. `install.sh`
(via `setup.sh`) generates the random secrets. Fill in the rest. See [`.env.example`](../.env.example).
The backend (`portal-rs`) reads each setting where it is used (`std::env::var` in
`portal-rs/src/`), with two exceptions worth knowing: `WEBUI_SECRET_KEY` is read by
nothing since the Flask backend was removed (it was Flask's `SECRET_KEY`, and sessions
are random server-side ids), and `POSTGRES_PASSWORD` is never read by the backend at all —
it belongs to Postgres and LiteLLM.

| Variable | Purpose |
|---|---|
| `DGX_WEB` / `DGX_API` | **required** — the public web origin and API origin of this deployment. `docker compose` refuses to start without them. E-mail links, the passkey origin, the API URL shown to users and the validation pipeline all derive from them |
| `WEBUI_SECRET_KEY` | Unused since the Flask backend was removed (still written by `setup.sh`) |
| `LITELLM_MASTER_KEY` | LiteLLM master key (gateway admin) |
| `POSTGRES_PASSWORD` | LiteLLM database password |
| `RUNNER_TOKEN` | Bearer token between `portal-rs` and `vllm-runner` (also used for the sidecar control routes) |
| `OCR_URL` | Internal URL of the OCR vLLM container (default `http://ocr:8000/v1`) |
| `VOICE_URL` | Internal URL of the voice container (default `http://voice:8004`) |
| `ASR_URL` | Internal URL of the Whisper transcription container (default `http://asr:8006`) |
| `IMAGE_URL` | Internal URL of the text-to-image container (default `http://image:8007`) |
| `COMFYUI_URL` | Internal URL of the ComfyUI video backend (default `http://host.docker.internal:8188`) |
| `PUBLIC_API_URL` | Public API URL shown to users (default `https://api.example.org/v1`) |
| `DECISIONS_API_BASE` | Where **LiteLLM** and the portal reach the decision engine (default `http://172.19.0.1:8002/v1`), i.e. the `d1-decisions` container. Used as the route's `api_base` when the LiteLLM route is (re)registered (`hosted_vllm`, `mode: decisions`), and by the page's direct call for image requests. **This is the setting that matters** for the served model: the container takes its weights, port, behaviour from `systemd/d1-decisions.service`, not from here |
| `DECISIONS_NAME` | Public name of the decision route in LiteLLM and in the page. **It must be the name LiteLLM actually knows** — the default is the legacy catalog name `clef-q4km`, while the route served here is `d1-3b`. On a mismatch the page's requests are refused with `Invalid model name`. Never `auto-model`: that alias follows the *chat* model |
| `DECISIONS_MODEL`, `DECISIONS_PORT`, `DECISIONS_ARGS`, `LLAMA_BIN_DECISIONS` | **Legacy runner-process settings.** They configure the old on-demand `llama-server` path still present in `vllm-runner-rs/src/decisions.rs` (and the portal's status fallback). The d1 container ignores them — its weights path, port and request handling are fixed by the unit and `decisions-d1/server.py`. `DECISIONS_MODEL` empty (the default) disables that runner path, not d1 |

| `SESSION_COOKIE_SECURE` | `1` behind an HTTPS proxy (Traefik), `0` for plain-HTTP LAN |
| `KEY_MAX_BUDGET` / `KEY_BUDGET_DURATION` | Default per-account budget (default 200 M tokens / week) |

> The frontend (`lib/backend.ts`) reads `BACKEND_URL` to reach the portal. The default
> (`http://portal-rs:` plus the port) matches the compose service name
> and rarely needs changing.
> Note that `host.docker.internal` is **pinned to a fixed address** there rather than
> using `host-gateway` — see [troubleshooting → Docker networking](troubleshooting.md#docker-networking).

### The rest of `.env.example`

The keys above are the ones most deployments touch. `.env.example` carries the
full annotated list. The remainder, by group:

| Variable | Purpose |
|---|---|
| `LITELLM_MASTER_KEY`, `POSTGRES_PASSWORD` | generated by `setup.sh`. `WEBUI_SECRET_KEY` is generated too, but nothing reads it any more: the portal no longer checks its length, and sessions are random server-side ids |
| `MAX_JOBS` | simultaneous launches allowed on the runner side (downloads included) |
| `LLAMA_BIN` / `VLLM_BIN` / `DS4_BIN` / `MODELS_DIR` / `HF_HOME` | engine binaries and model/cache locations. `LLAMA_BIN` points at your llama-server build, a symlink resolved at **every launch** — so the binary is changeable without restarting the runner |
| `SESSION_MAX_AGE` | session lifetime in seconds (43 200 = 12 h) |
| `SEARXNG_SECRET` | web-search sidecar secret |
| `WEBAUTHN_ORIGIN` / `WEBAUTHN_RP_ID` / `WEBAUTHN_RP_NAME` / `WEBAUTHN_REQUIRE_UV` | passkeys: the origin a key is bound to, and whether a PIN/biometrics is required (`0` accepts touch-only keys) |
| `HF_TOKEN` | only required for **gated** repos (some GGUFs are): without an authorized token the download fails with « Access denied » |
| `VLLM_RUNNER_URL` / `VLLM_API_URL` / `VLLM_API_BASE` | runner and engine endpoints, through the pinned `host.docker.internal:172.19.0.1` — **do not** replace it with `host-gateway` |
| `LITELLM_URL` | `http://litellm:4001` — the port THIS stack runs LiteLLM on and the one Traefik uses. The code fallback (4000) does not answer here |
| `SEARXNG_URL` / `CRAWL4AI_URL` | web-search sidecars on `web_net` |
| `AUTO_MODEL_NAME` | the LiteLLM alias that always follows the current model (default `auto-model`) |
| `TZ_DISPLAY` | timezone displayed by the portal (the server can stay on UTC) |
| `IMAGE_STEPS` | diffusion steps per image on the Image page (default 35) |
| `MEDIA_REQUEST_COOLDOWN_S` | anti-spam window for the « demander un modèle » button (default 1800 s → 429 beyond) |

## Admin → Config: LDAP, SSO, e-mail

Set from the web, read live — a change applies on the next request, no restart.
Secrets (the LDAP service-account password, the SSO client secret, the SMTP
password) are write-only: their field is never filled, an empty field keeps the
current value, « Effacer » removes it.

| Group | Fields |
|---|---|
| LDAP | URI, base DN, accounts RDN, login attribute, **service account DN and password** (used to look users and groups up) |
| SSO | metadata URL, client ID and secret, admin group (matched in the token's `groups` claim and in LDAP `memberOf`), redirect and post-logout URIs |
| SMTP / e-mail | host, port, user, password, sender address, **alert recipient** (requests, maintenance, infrastructure alerts — the host monitor uses it too) |
| Discord | admin-alert webhook, bot token (announcement DMs), a client ID/secret and redirect URI for the OAuth2 account linking — each part is off while empty |
| Other | security contact (`/.well-known/security.txt`) |

The portal sends e-mail with STARTTLS on submission. Without SMTP settings every
notification is a no-op. The « Open the Admin dashboard » button of the e-mails
points at `DGX_WEB/admin`.

**Upgrading from a version that read these from `.env`:** at the first start of
this version, the portal copies the `.env` values (`LDAP_*`, `OIDC_*`, `SMTP_*`,
`ADMIN_EMAIL`, `DISCORD_*`) into the database once, then never reads them again — the lines
can be removed from `.env`.

Channels: model/budget requests, the maintenance toggle, the media-page
« Demander un modèle » button, the Admin email test, and infrastructure alerts
(launch failure of a model). **A notification never delays the action it
reports** (2026-09-16: a password change took 3.2 s against a dead LDAP
directory — the send now goes out in a daemon thread).

## Token budget model

Budgets are enforced **per account** (a LiteLLM *user*), shared across all of that
user's keys — creating extra keys does not raise the cap. Pricing is set at model
registration time by by the portal (`portal-rs/src/litellm_models.rs`), not in
`litellm/config.yaml`: prompt, generated, cache-read and cache-creation tokens each
count 1 budget unit. The cache costs are declared explicitly at 1/token (in both
`litellm_params` and `model_info`) so a cached prompt token counts once, neither 0
nor twice, and LiteLLM's warning about uncosted cache fields stays silent.

Default on a running deployment: **200,000,000 tokens/week** per account
(`KEY_MAX_BUDGET` / `KEY_BUDGET_DURATION`, editable in **Admin → token limit**, no
restart). `docker-compose.yml` deliberately overrides both for a **fresh install**
(`0.002` / `1d`, i.e. a nearly exhausted test account) so a new box cannot be
drained by accident before someone sets the real policy. Admins are uncapped:
the quota guard skips them and their LiteLLM envelope is kept at
`max_budget: null` (the admin list's `unlimited` state), never the
default/rights-group quota, even when the admin also belongs to a quota group
(the owner and directory admins usually belong to `default_right`). Promoting
an account to admin clears a manual cap and any active grant as well; demoting
it resyncs the member through the normal quota path. The budget page refuses to
set a cap on an admin — remove the admin role first. Over
budget, LiteLLM answers **HTTP 429** and the playground turns it into a
`quota_exceeded` notice. The portal shows a banner once an account passes 85%.
Approving a token request grants a preset or custom amount as a time-limited boost
that stacks and reverts to the exact base cap at expiry.

Enforcement details not to get wrong: the blocking envelope is the LiteLLM *user*
object (`max_budget` + `budget_duration`), so a quota write **always sends the
duration** — an omitted duration turns the cap into a lifelong one. `max_budget: 0`
really caps at zero (it does not lift the limit), so the budget route refuses 0 or
negative and points to account blocking. Grant amounts above 1e12 tokens are
refused (a typo'd approval once set 6.7e12 = de-facto unlimited). Accounts created
before the budget feature had no envelope at all and are repaired on read.

The token budget and the leaderboard's reference cost are **separate**. LiteLLM
bills the quota from the per-token cost fields the portal registers (1 per token),
so `spend` reads as tokens and `max_budget` is a token count; never put a currency
price there. The reference prices — `ranking_price_input`, `ranking_price_output`
`ranking_price_cache_read`, `ranking_price_cache_creation` and
`ranking_price_currency` in **Admin → Config → « Classement »**, plus the optional
per-model input/output/cache-read/cache-creation prices in **Admin → Models →
« Modifier »** — only feed the portal's computed « ce que ça aurait coûté »: a
price per million tokens, rounded to cents, shown as an indication (an unknown
model, or a model without its own price, keeps the Config default). The cost is
split the way LiteLLM's own custom pricing does: regular input tokens at the input
rate, cached prompt tokens at the cache-read rate and cache-creation tokens at the
cache-creation rate (cached counts come from each SpendLogs row's `metadata`
usage block). A cache price left empty keeps the model's input price; when the
model has no input price either, it keeps the global cache rate, which itself
falls back to the global input rate. Leaving both cache fields empty therefore
preserves « every prompt token at the input price ». LiteLLM's own cost tracking
stays in budget units and it cannot display the reference prices; see
[features → leaderboard](features.md#leaderboard).

## The Admin configuration tab

Runtime-adjustable settings, no restart needed:

| Setting | Where | Notes |
|---|---|---|
| Default token limit | **Admin → token limit** | writes `KEY_MAX_BUDGET` / `KEY_BUDGET_DURATION` for new and existing accounts |
| Per-user / per-group quotas | **Users** | precedence: user override → group → global default |
| Model catalog | **Admin** | add/edit/remove chat, OCR and voice models. Launch and stop the served model; each chat model can carry its own reference prices (per million tokens: input, output, cache read, cache creation) for the leaderboard's computed cost |
| Leaderboard reference price | **Admin → Config → « Classement »** | default input/output/cache-read/cache-creation prices per million tokens and currency of « ce que ça aurait coûté »; a model's own prices (Admin → Models) override them. Separate from the token budget |
| Media sidecars | **Admin** | start/stop each sidecar independently of the chat model |
| Maintenance mode | **Admin** | blocks non-admin traffic everywhere without stopping any backend — see [operations](operations.md#maintenance-mode) |
| Email config & test | **Admin** | `GET /admin/email/config` (never returns the password) and `POST /admin/email/test` |
| Platform status card | **Admin** | free disk, backup age, monitor incidents, served model and the portal's counters |

Admin actions answer JSON with an honest status (`ok/error`, `warning` on partial
success, an HTTP code that matches what happened) — see
[development → the admin action contract](development.md#code-conventions).
