# Security

The posture in one page, what is knowingly accepted, and where the full audit
lives. The complete threat model, the complete list of controls, and the risks
knowingly accepted (starting with OCR, the one sidecar allowed to execute
third-party code) are in [`SECURITY.md`](../SECURITY.md).

## Posture

The gateway refuses any call without a valid key and enforces budgets. vLLM and
the runner are firewalled to localhost plus the docker bridge, and the runner
allowlists every launch flag, requires a Bearer token and runs non-root. No
`docker.sock` is mounted by any sidecar **in this stack** — they are driven through
scoped `sudo` on root-owned wrapper scripts, each on its own docker network with no
route to LiteLLM, Postgres or Traefik. Privileged host access does exist *around* the
stack, and it is the operator's to review rather than something this repository
grants: a third-party control-plane agent the runner is designed for (socket + a
bearer token + an IP allowlist; currently stopped), and one third-party edge
agent outside compose with root, a writable socket and part of the host
filesystem. The second is the heaviest open item of the last audit — see
[`SECURITY.md`](../SECURITY.md) §2.2 and §3.3. The portal adds LDAP/SSO auth,
hardened cookies, CSRF, a persisted brute-force lockout and a per-request nonce
CSP. No automatic route-guard test survived the Flask removal: the `security`
journey checks the public refusals, and route guards are reviewed by hand.

In detail: [`SECURITY.md`](../SECURITY.md) §2 covers model launching (a strict
allowlist, not a denylist), sidecar control, network isolation, the integrity of
sessions and requests, input validation, resource abuse, maintenance mode,
container hardening, and why admin actions report what actually happened.
Authentication itself is described in [authentication](authentication.md).

## Exposing the API publicly

Path: `api.example.org` (DNS to the origin, TLS at **Traefik**) → **Traefik** →
`http://litellm:4001`. The API hostname is deliberately reachable directly
because API clients hit the origin; it has its own authentication (the keys).
LiteLLM listens on **4001 inside the Docker network** and publishes only on
loopback; Traefik is attached to the same compose network and reaches it by
service name (the portal does the same, via `LITELLM_URL`). `/metrics` stays
behind an IP allowlist (Cloudflare + operator networks). The host name
`dgx.lan:4001` that this page used to give answers nothing — do not route to
the host.
Keep the route on `4001`, never to the runner (`8001`) or the engine (`8000`).
Consider a per-key rate limit (rpm/tpm) in
LiteLLM and an edge request-rate limit before opening to the internet — budgets
cap tokens/day, not request rate on a single GPU.

The API hostname is **not** behind Cloudflare: there is no browser-integrity
check on it, and API clients do not need a browser `User-Agent` (the portal
hostname, `dgx.example.org`, is Cloudflare-proxied and keeps its own checks).

Only the API itself (`/v1/*`, `/models`, health checks) is exposed to the
internet. The unused LiteLLM surfaces — admin UI/login/SSO, OAuth/OIDC and MCP
discovery, Swagger/Scalar/OpenAPI, `/routes`, `/public/*` metadata and cost map
— are restricted to operator LAN/VPN networks by the host-local Traefik
`api-ops`/`ipallowlist-private` edge rules and must not be reopened publicly.
`PROXY_BASE_URL` is set to the public HTTPS origin
(`DGX_API`) so any discovery metadata that remains reachable internally still
advertises `https://` endpoints, never the reverse proxy's internal `http://`
URL. LiteLLM itself sets `Strict-Transport-Security` (`LITELLM_ENABLE_HSTS=true`
in compose), `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY` and CSP
`frame-ancestors 'none'`; the edge `api-headers` middleware adds
`Referrer-Policy` and `Permissions-Policy`. The edge rules live in
`/opt/traefik/dynamic/routes.yml`, which `traefik-manager-agent` rewrites: they
must be kept in Traefik Manager's source, as noted in
[`SECURITY.md`](../SECURITY.md) §3.3 — a hand-edited routes file is not durable,
while the LiteLLM headers above survive a routing sync.

## Accepted risks

- **OCR executes third-party code by design** ([`SECURITY.md`](../SECURITY.md)
  §3.1), which is why it sits on its own network with no route to the rest and
  `dgx-ocr-restrict.service` keeps it from opening connections to the portal.
- **"Admin-only means safe" is not assumed** (§3.2): sensitive actions run
  through an out-of-band confirmation, never on the model's word (see
  [features → Support](features.md#support-assistant)).
- **Known open items** (§3.3), starting with the third-party edge agent above.
- **Host services accepted, not vulnerabilities**: the portal hostname is
  Cloudflare-proxied, while the API hostname is served directly by Traefik with
  TLS at the edge (see [api](api.md) and [traefik](traefik.md)). A few host
  services are **deliberately** exposed on `0.0.0.0` with no firewall DROP and
  are used by the operator. The specifics are operator-private and live in a
  machine-local, git-ignored note — do not copy that inventory into any public
  document. Only flag an *unexpected* new port or an internet-reachable one.

## Pen test and perimeter hardening (2026-10-06 / 2026-10-07)

The pen test of **2026-10-06** (three audits, two HIGH closed) is written up in
[`SECURITY.md`](../SECURITY.md) §3.5, with the 2026-10-02 audit in §3.4. Three
holes it named were closed at the **infrastructure** level on **2026-10-07**, not
in this repository's code — they live in systemd and Traefik on the host, and
must not be undone:

- **`/opt/traefik/dynamic/routes.yml`** carries an `ipallowlist-public`
  middleware on the `dgx` router and on the API's `/metrics` router: only
  Cloudflare's published ranges plus the operator's own networks (LAN, Netbird,
  loopback) may reach them. The API hostname itself is direct-to-origin by
  design (API clients hit it directly; its authentication is the API keys);
  the unused LiteLLM admin/UI/login/docs/OAuth/MCP/public-metadata paths are
  private-only (`ipallowlist-private`). Before the `/metrics` guard, a client
  hitting the origin IP with the right `Host` skipped every Cloudflare control
  and read `/metrics` (pen test M3).
- **`ip6tables` DOCKER-USER** mirrors the IPv4 allowlist of every filtered
  published port (DROP, loopback only): `docker-proxy` publishes the same ports
  on `[::]` and userland-proxy forwarding never passes the IPv4 chain (pen test
  M4). `dgx-docker-restrict.service` applies both at boot.
- **`comfyui-relay.service`** (socat 172.19.0.1:8188 → 127.0.0.1:8188) exists so
  the portal can reach ComfyUI, which deliberately listens on loopback. The
  firewall accepts 8188 from loopback and the stack's default network
  (172.19.0.0/16, where the relay lives), not from a sidecar network; it is not
  tied to one portal address, so recreating the portal needs no rule change
  (verified 2026-10-14, pen test H1).

The remaining operator actions are NOT code: rotating the Authentik→LiteLLM
OAuth secret and the SMTP mailbox identity (both were scrubbed from the git
history on 2026-10-07, and purging history does not make readers forget).

## Secret handling

A secret never goes in git — messages included. The incident of 2026-10-06: an
OAuth client secret was written into a *commit message*, and no hook looked at
messages. Three guards now cover it: `scripts/pre-commit-check.sh` (installed as
`.git/hooks/pre-commit`), `scripts/pre-push-check.sh` (same on the pushed range),
and the CI `secrets` job (the net for a `--no-verify` push). If one fires: the fix
is `git commit --amend` (or a history rewrite) **and** a rotation — purging
history does not make readers forget. Real credentials go only in `.env`
(git-ignored, protected by a hook — hand edits to the user) and local-account
passwords (hashed in `local_users`). See
[configuration](configuration.md#secrets-first).

## Reporting a vulnerability

See [`SECURITY.md`](../SECURITY.md) §4.

## Encryption at rest, and the post-quantum question

The SQLite file holds values that must never be readable by whoever gets a copy
of it: API keys (they are live bearer credentials to the gateway), MCP auth
headers (third-party tokens), and the configuration secrets (LDAP bind password,
OIDC client secret, SMTP password, S3 secret).

Sealing is a property of the **key**, not of the column: `settings` stores the
SMTP port (`cfg_smtp_port`) next to the SMTP password, so the boundary is
`portal-rs/src/config_store.rs`, which names the seven credential keys
(`CONFIG_STORE::SECRET_KEYS`) and is the only way in and out — the panel's writer
seals, and the six readers (LDAP, SSO, SMTP, S3, Discord, the panel) open through
it. `portal seal-secrets --only settings` migrates the rows, and
`scripts/check-at-rest.sh` fails while any of the seven is in clear. Sealing the
whole column instead would encrypt the port and break every reader that does not
decrypt: that mistake is why the list is explicit.

Those values go through `portal-rs/src/secretbox.rs`: **AES-256-GCM**, one
random 96-bit nonce per value, associated data set to the column name so a
ciphertext cannot be moved to another column, and a versioned envelope
(`v1:<base64(nonce||ciphertext||tag)>`). Plaintext rows written before the key
existed still read, which is what makes the migration a matter of re-writing the
rows rather than a cut-over.

The key lives in `PORTAL_DB_KEY` (base64, exactly 32 bytes) and is generated with
`openssl rand -base64 32`. **Absent** is the documented legacy mode: the portal
starts and logs one warning, and writes stay in clear. **Present but malformed**
is a hard error: `main` refuses to start, and every seal returns an error instead
of silently storing its input in clear (RNG/AEAD failures included). A typo must
be visible, not become a quiet plaintext mode.

The at-rest gate (`scripts/check-at-rest.sh`, validation check 1.8) inspects
`api_keys`, `mcp_servers.auth_header` and the seven secret settings. MCP server
updates seal a new auth header and probe with the decrypted stored value; the
Support `create_api_key` tool stores `keys::seal_key` like `POST /keys`.

**Media budget.** Media models are registered with token-equivalent costs in
`litellm_params` (image 25k/image, dictation 200/s, video 10k/s, voice 50/char +
5k/s; `MEDIA_*_UNITS*` overrides), so the account `max_budget` bounds media GPU
work. Run `scripts/register-media-models.sh` after upgrading.

**S3 destination binding.** The admin config form requires re-entering a
write-only secret when its destination changes: LDAP URI/bind password, OIDC
metadata/client secret, SMTP host/password, and the S3 endpoint, bucket and
access key paired with `cfg_s3_secret_key`. Moving `s3_endpoint` alone while
the secret stays stored is refused (run-6), and an S3 endpoint must be HTTPS
(localhost excepted) while a secret is stored.

**Validation unit.** `dgx-validation.service` runs repository code with root's
read access to `/root` and `.env`; the sandbox limits writes, not reads. Its
cargo target now lives in systemd's `CacheDirectory` (`/var/cache/dgx-validation`,
XDG_CACHE_HOME), which fixes the 226/NAMESPACE failure caused by the absent
`<repo>/.cache`. Removing root from the code-gate path requires
splitting groups 2–4 (Docker/host probes) from the repository code gates; until
then, treat validation code as untrusted and review merges accordingly. The
validation control directory is `3770 root:10001` (sticky + setgid): the portal
can create `demande.txt` but cannot unlink or replace the root-owned
`courante.log`; a per-run token in `demande.txt`/`courante.log` prevents a stale
verdict from being reported for a new run.

**Is it quantum-safe?** For data at rest the only primitive involved is the
symmetric cipher: there is no key exchange and no signature to break, so
Shor's algorithm does not apply. Grover's algorithm gives a quadratic speed-up
on brute force, which turns the 256-bit key into 128 bits of classical
equivalent security — still out of reach, and the reason AES-256 rather than
AES-128 is used here. What *is* quantum-vulnerable in this platform is the
transport (the TLS key exchange) and the signature schemes, and neither is
in this repository: Cloudflare and Traefik terminate TLS, and the OIDC
`id_token` signatures are verified with the provider's RSA/EC keys. A move to
post-quantum there means ML-KEM in the handshake and ML-DSA/SLH-DSA signatures,
which is a deployment decision (TLS 1.3 hybrid groups are already the default in
current browsers), not a change to this file.

Two limits worth knowing: an attacker who holds the database *and* the key reads
everything (the key is in `.env`, root-only, and the portal reads it at startup);
and the encryption does not cover the conversation text, the memory facts or the
ranking data — those are personal but not credentials, and encrypting them would
break the SQL that filters and ranks on them without protecting a secret.

## Quantum readiness, primitive by primitive

"Post-quantum" is not one switch. This is the inventory of every primitive the
repository actually uses, and what each needs:

| primitive | where | quantum status | action |
|---|---|---|---|
| **AES-256-GCM** (at rest) | `portal-rs/src/secretbox.rs` | safe: Grover halves the key to 128 bits | none |
| **AES-256** symmetric (backups) | `scripts/backup.sh`: GPG AES-256, iterated SHA-512 S2K, SHA-256 sidecar digest | safe: Grover halves the key to 128 bits | none |
| **scrypt** (passwords) | `portal-rs/src/auth.rs` | safe (memory-hard, Grover only halves) | none |
| **SHA-256 / HMAC-SHA256** | sessions, CSRF, digests, `hf` | safe at 128 bits post-Grover | none |
| **TLS 1.3 key exchange** | Traefik 3.8 (Go 1.27) → containers, and Cloudflare at the edge | **Shor breaks X25519/ECDHE**; Go 1.24+ and current browsers negotiate the hybrid **X25519MLKEM768** by default | verified end to end on 2026-12-23; no Traefik change needed, keep the classical fallback for old clients |
| **RSA/ECDSA signatures** | OIDC `id_token` verification (`portal-rs/src/sso.rs`), WebAuthn passkeys (`webauthn.rs`) | **Shor breaks both** | provider-side: the IdP must publish ML-DSA keys and browsers must sign with them; public PQ certificates are not available yet (see below) |
| **SSH keys** (operator) | not in the repository | Shor breaks Ed25519/RSA | operator-side, and out of scope here |

`scripts/check-tls-pq.sh` reports what the public endpoint and the local OpenSSL
actually negotiate, so the TLS row can be checked instead of assumed. The host
OpenSSL 3.0.13 cannot *offer* ML-KEM (it reports "inconclusive"); the decisive
measurement uses a client with ML-KEM (OpenSSL ≥ 3.5 or Node ≥ 24.5). Measured
on 2026-12-23 with Node 26.15.1 / OpenSSL 3.5.10:

- visitor → Cloudflare edge: TLS 1.3 + `X25519MLKEM768`;
- Cloudflare → Traefik origin: TLS 1.3 + `X25519MLKEM768` (Traefik 3.8.3 logs
  `TLSCurve`; all sampled proxied-host requests were hybrid);
- direct client → Traefik: TLS 1.3 + `X25519MLKEM768` when the client offers it,
  classical `X25519` fallback otherwise (old clients keep working).

No Traefik or Go change is needed: Traefik 3.8.3 is built with Go 1.27.5 and
its defaults already include the hybrid groups. Setting `curvePreferences` or
`minVersion: VersionTLS13` would *replace* those defaults and cut off TLS 1.2
or clients without ML-KEM; do not do it while direct API clients may be old.

**Post-quantum certificates** are the next step, separate from the key
exchange: hybrid KEX protects confidentiality against harvest-now-decrypt-later,
while authentication still uses RSA/ECDSA. As of 2026-12-23 no public PQ PKI is
trusted by browsers and operating systems: Let's Encrypt exposes an MTC
(Merkle Tree Certificate) profile only in staging, with a GA target of early
February 2027 and no firm date; Cloudflare announced private ML-DSA Origin CA
certificates for January 2027 and will reissue managed edge chains that contain
P-256 CA keys as P-384 by 2027-01-15. Traefik 3.8.3 can serve a file-based
X.509 ML-DSA certificate, but its ACME `keyType` has no ML-DSA option and
neither Traefik nor Go 1.27 supports the MTC format yet. Plan: keep public
certificates classical for now; re-check the edge chain after 2027-01-15; pilot
a Cloudflare Origin CA ML-DSA certificate on the proxied portal host in January
2027 — never on a directly accessed API host, since Origin CA is not publicly
trusted; wait for Let's Encrypt MTC GA and Traefik/Go MTC support before
expecting public PQ certificates.
