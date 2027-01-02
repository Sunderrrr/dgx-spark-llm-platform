#!/usr/bin/env bash
# Are the secret columns actually sealed in the database file?
#
# Fails when a key is configured and any `api_keys` or `mcp_servers.auth_header`
# value lacks the `v1:` envelope — a key that never reached the process, or a
# row written before the switch-on. Exits 0 with a message when no key is
# configured: that is a documented state, not a defect, and the warning at
# portal startup says so.
set -u
ROOT=${DGX_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}

if ! grep -qE '^PORTAL_DB_KEY=.' "$ROOT/.env" 2>/dev/null; then
  echo "PORTAL_DB_KEY is not set: secrets are stored in clear (documented state)"
  exit 0
fi

# The volume name depends on the compose project: ask the container where its
# /app/data actually lives instead of assuming `ai-platform_…`.
VOL=$(docker inspect dgx-portal-rs -f '{{range .Mounts}}{{if eq .Destination "/app/data"}}{{.Name}}{{end}}{{end}}' 2>/dev/null)
if [ -z "$VOL" ]; then
  echo "cannot find the portal's data volume (is portal-rs running?)"
  exit 2
fi

docker run --rm -v "$VOL":/data python:3.12-slim python3 -c '
import sqlite3, sys
# Every api_keys and mcp_servers.auth_header value is a credential. `settings`
# mixes the SMTP port with the SMTP password: sealing the whole column would
# encrypt the port and break the readers, so the gate names the keys the admin
# form marks `secret = true` (config_store::SECRET_KEYS).
SECRET_SETTINGS = (
    "cfg_ldap_bind_pw", "cfg_oidc_client_secret", "cfg_smtp_pass",
    "cfg_discord_webhook_url", "cfg_discord_bot_token",
    "cfg_discord_client_secret", "cfg_s3_secret_key",
)
db = sqlite3.connect("/data/portal.db")
keys = [r[0] for r in db.execute("SELECT key_value FROM api_keys")]
plain_keys = [v for v in keys if not v.startswith("v1:")]
mcp = [r[0] for r in db.execute("SELECT auth_header FROM mcp_servers WHERE auth_header IS NOT NULL AND length(auth_header) > 0")]
plain_mcp = [v for v in mcp if not v.startswith("v1:")]
q = "SELECT key, value FROM settings WHERE key IN (%s)" % ",".join("?" * len(SECRET_SETTINGS))
rows = [(k, v) for k, v in db.execute(q, SECRET_SETTINGS) if v]
plain_settings = [k for k, v in rows if not v.startswith("v1:")]
print(f"api_keys: {len(keys) - len(plain_keys)} / {len(keys)} sealed")
print(f"mcp_servers.auth_header: {len(mcp) - len(plain_mcp)} / {len(mcp)} sealed")
print(f"settings: {len(rows) - len(plain_settings)} / {len(rows)} sealed")
for k in plain_settings:
    print(f"  in clear: {k}")
sys.exit(1 if plain_keys or plain_mcp or plain_settings else 0)
'
