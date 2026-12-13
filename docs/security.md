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
CSP, and a test fails the build if any route loses its authentication guard.

In detail: [`SECURITY.md`](../SECURITY.md) §2 covers model launching (a strict
allowlist, not a denylist), sidecar control, network isolation, the integrity of
sessions and requests, input validation, resource abuse, maintenance mode,
container hardening, and why admin actions report what actually happened.
Authentication itself is described in [authentication](authentication.md).

## Exposing the API publicly

Path: `api.example.org` (**Cloudflare, proxied**) → **Traefik** →
`http://litellm:4001`. LiteLLM listens on **4001 inside the Docker network** and
publishes only on loopback; Traefik is attached to the same compose network
and reaches it by service name (the portal does the same, via `LITELLM_URL`). The
host name `dgx.lan:4001` that this page used to give answers nothing — do
not route to the host.
Keep the route on `4001`, never to the runner (`8001`) or the engine (`8000`).
Consider a per-key rate limit (rpm/tpm) in
LiteLLM and a Cloudflare rate rule before opening to the internet — budgets cap
tokens/day, not request rate on a single GPU.

API clients must send a real `User-Agent` (Cloudflare's browser-integrity check
rejects the default `Python-urllib/*` agent before the request reaches the
platform) — see [api](api.md).

## Accepted risks

- **OCR executes third-party code by design** ([`SECURITY.md`](../SECURITY.md)
  §3.1), which is why it sits on its own network with no route to the rest and
  `dgx-ocr-restrict.service` keeps it from opening connections to the portal.
- **"Admin-only means safe" is not assumed** (§3.2): sensitive actions run
  through an out-of-band confirmation, never on the model's word (see
  [features → Support](features.md#support-assistant)).
- **Known open items** (§3.3), starting with the third-party edge agent above.
- **Host services accepted, not vulnerabilities**: the box is LAN/netbird-only
  (no public IP; the internet path is Cloudflare → Traefik on 80/443). A few host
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
  middleware on the `dgx` and `api` routers: only Cloudflare's published ranges
  plus the operator's own networks (LAN, Netbird, loopback) may reach the vhosts.
  Before it, a client hitting the ORIGIN IP with the right `Host` skipped every
  Cloudflare control and read `/metrics` (pen test M3).
- **`ip6tables` DOCKER-USER** mirrors the IPv4 allowlist of every filtered
  published port (DROP, loopback only): `docker-proxy` publishes the same ports
  on `[::]` and userland-proxy forwarding never passes the IPv4 chain (pen test
  M4). `dgx-docker-restrict.service` applies both at boot.
- **`comfyui-relay.service`** (socat 172.19.0.1:8188 → 127.0.0.1:8188) exists so
  the portal can reach ComfyUI, which deliberately listens on loopback; the
  firewall accepts 8188 from the PORTAL's address only (pen test H1). If the
  portal container is recreated its IP may change — update the rule in
  `vllm-restrict.service`.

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
`openssl rand -base64 32`. Without it the portal starts and logs one warning:
writes stay in clear. With a malformed key it also starts, logs an error, and
keeps clear — a typo must not brick the platform, but it must be visible.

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
| **AES-256-GCM** (at rest) | `portal-rs/src/secretbox.rs`, backups | safe: Grover halves the key to 128 bits | none |
| **scrypt** (passwords) | `portal-rs/src/auth.rs` | safe (memory-hard, Grover only halves) | none |
| **SHA-256 / HMAC-SHA256** | sessions, CSRF, digests, `hf` | safe at 128 bits post-Grover | none |
| **TLS 1.3 key exchange** | Traefik 3.8 (Go 1.27) → containers, and Cloudflare at the edge | **Shor breaks X25519/ECDHE**; Go 1.24+ and current browsers negotiate the hybrid **X25519MLKEM768** by default | verify the negotiated group end to end; Cloudflare's edge is already hybrid, the origin leg is Traefik's |
| **RSA/ECDSA signatures** | OIDC `id_token` verification (`portal-rs/src/sso.rs`), WebAuthn passkeys (`webauthn.rs`) | **Shor breaks both** | provider-side: the IdP must publish ML-DSA keys and browsers must sign with them; nothing this repository can do alone |
| **SSH keys** (operator) | not in the repository | Shor breaks Ed25519/RSA | operator-side, and out of scope here |

`scripts/check-tls-pq.sh` reports what the public endpoint and the local OpenSSL
actually negotiate, so the TLS row can be checked instead of assumed. Measured on
2026-11-29: the host's OpenSSL is 3.0.13, which cannot even *offer* ML-KEM, so the
handshake it negotiates is X25519 whatever the server supports — the script now
says "inconclusive" instead of blaming the server. Traefik 3.8 is built with Go
1.27, which enables the X25519MLKEM768 hybrid by default for TLS 1.3: the origin
leg is ready, and the browser leg depends on Cloudflare, which has offered the
hybrid since 2023. The check that means something is the one made from a browser. The
signature rows are the real long-term work: they belong to the identity provider
and to the WebAuthn stack, and a portal cannot outrun them.
