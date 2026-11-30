#!/usr/bin/env bash
# Are the secret columns actually sealed in the database file?
#
# Fails when a key is configured and any `api_keys` value lacks the `v1:`
# envelope — a key that never reached the process, or a row written before the
# switch-on. Exits 0 with a message when no key is configured: that is a
# documented state, not a defect, and the warning at portal startup says so.
set -u
ROOT=${DGX_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}

if ! grep -qE '^PORTAL_DB_KEY=.' "$ROOT/.env" 2>/dev/null; then
  echo "PORTAL_DB_KEY is not set: secrets are stored in clear (documented state)"
  exit 0
fi

docker run --rm -v ai-platform_portal_data:/data python:3.12-slim python3 -c '
import sqlite3, sys
rows = [r[0] for r in sqlite3.connect("/data/portal.db").execute("SELECT key_value FROM api_keys")]
plain = [v for v in rows if not v.startswith("v1:")]
print(f"sealed: {len(rows) - len(plain)} / {len(rows)}")
sys.exit(1 if plain else 0)
'
