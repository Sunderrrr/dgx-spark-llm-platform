#!/usr/bin/env bash
# Restore drill: prove that an archive restores, instead of assuming it.
#
#   ./scripts/restore-drill.sh [archive.tar.gz.gpg]
#
# Why: the runbook told the operator to verify a dump with `sha256sum -c` on a
# file holding a bare digest — the command failed, so the integrity step was
# never actually run on any archive. Nothing here trusts the backup script: it
# decrypts, unpacks into a scratch directory, opens the SQLite file that comes
# out and runs an integrity check, then counts rows in the tables a recovery
# depends on.
#
# Exit 0 = the archive restores. Anything else = it does not, and that is an
# incident now rather than at 3am.
set -u
ROOT=${DGX_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}
cd "$ROOT" || exit 1
. scripts/config.sh

ARCHIVE=${1:-$(ls -t /var/backups/dgx/archives/*.tar.gz.gpg 2>/dev/null | head -1)}
[ -n "$ARCHIVE" ] && [ -f "$ARCHIVE" ] || { echo "no archive to drill (pass a path)"; exit 2; }
PASS=${BACKUP_PASSPHRASE:-$(grep -E '^BACKUP_PASSPHRASE=' .env 2>/dev/null | cut -d= -f2-)}
[ -n "$PASS" ] || { echo "BACKUP_PASSPHRASE is not set: cannot decrypt"; exit 2; }

echo "· archive: $ARCHIVE ($(du -h "$ARCHIVE" | cut -f1))"
if [ -f "$ARCHIVE.sha256" ]; then
  # Sidecars written before 2026-12-13 hold a BARE digest, which `sha256sum -c`
  # refuses. Compare by hand for those instead of calling a good archive corrupt.
  WANT=$(head -1 "$ARCHIVE.sha256" | awk '{print $1}')
  GOT=$(sha256sum "$ARCHIVE" | awk '{print $1}')
  if [ "$WANT" = "$GOT" ]; then
    echo "  ✓ digest matches the sidecar"
  elif ! grep -qE '[[:space:]][^[:space:]]+$' "$ARCHIVE.sha256"; then
    echo "  ✗ DIGEST MISMATCH (legacy bare-digest sidecar, compared by hand)"; exit 1
  else
    echo "  ✗ DIGEST MISMATCH — the archive is corrupt"; exit 1
  fi
else
  echo "  · no sidecar next to it (S3-only run?): digest not checked"
fi

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
echo "· decrypt"
# The passphrase goes through a file descriptor, never through argv: `gpg
# --passphrase X` is readable by any local user from `ps` or /proc/<pid>/cmdline,
# and the passphrase opens every archive.
gpg --batch --yes --quiet --pinentry-mode loopback --passphrase-fd 3 \
    --output "$WORK/archive.tar.gz" --decrypt "$ARCHIVE" 3<<<"$PASS" 2>/dev/null \
  || { echo "  ✗ decryption failed"; exit 1; }
echo "  ✓ decrypted ($(du -h "$WORK/archive.tar.gz" | cut -f1))"
echo "· unpack"
tar -xzf "$WORK/archive.tar.gz" -C "$WORK" || { echo "  ✗ tar failed"; exit 1; }
DB=$(find "$WORK" -name 'portal.db' -maxdepth 3 | head -1)
[ -n "$DB" ] || { echo "  ✗ no portal.db in the archive"; exit 1; }
echo "· database"
python3 - "$DB" <<'PY'
import sqlite3, sys
db = sqlite3.connect(sys.argv[1])
if db.execute("PRAGMA integrity_check").fetchone()[0] != "ok":
    print("  ✗ PRAGMA integrity_check did not return ok"); sys.exit(1)
tables = [r[0] for r in db.execute("SELECT name FROM sqlite_master WHERE type='table'")]
need = ("local_users", "settings", "model_configs", "api_keys")
missing = [t for t in need if t not in tables]
if missing:
    print(f"  ✗ missing tables: {missing}"); sys.exit(1)
counts = {t: db.execute(f"SELECT count(*) FROM {t}").fetchone()[0] for t in need}
print(f"  ✓ integrity ok · {len(tables)} tables · " + ", ".join(f"{k}={v}" for k, v in counts.items()))
PY
STATUS=$?
[ "$STATUS" -eq 0 ] || exit 1
echo
echo "✓ the archive restores (decrypt, untar, SQLite integrity, expected tables)"
