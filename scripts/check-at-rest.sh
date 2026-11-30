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

# The volume name depends on the compose project: ask the container where its
# /app/data actually lives instead of assuming `ai-platform_…`.
VOL=$(docker inspect portal-rs -f '{{range .Mounts}}{{if eq .Destination "/app/data"}}{{.Name}}{{end}}{{end}}' 2>/dev/null)
if [ -z "$VOL" ]; then
  echo "cannot find the portal's data volume (is portal-rs running?)"
  exit 2
fi

docker run --rm -v "$VOL":/data python:3.12-slim python3 -c '
import sqlite3, sys
rows = [r[0] for r in sqlite3.connect("/data/portal.db").execute("SELECT key_value FROM api_keys")]
plain = [v for v in rows if not v.startswith("v1:")]
print(f"sealed: {len(rows) - len(plain)} / {len(rows)}")
sys.exit(1 if plain else 0)
'
