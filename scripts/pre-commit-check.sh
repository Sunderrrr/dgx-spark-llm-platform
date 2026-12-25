#!/usr/bin/env bash
# Refuses a COMMIT whose message or staged diff looks like it carries a secret.
#
# Why a second gate, on top of `pre-push-check.sh`: the leak of 2026-10-06 was
# in a COMMIT MESSAGE and no hook looked at messages. The push gate catches it
# at the exit — this one catches it at the entrance, where fixing costs one
# `git commit --amend` and not a history rewrite. Installed as `.git/hooks/pre-commit`.
set -u

# Same patterns as the push gate — keep the two in sync.
SECRET_VALUE_RE='(-----BEGIN [A-Z ]*PRIVATE KEY-----|sk-[A-Za-z0-9]{24,}|AKIA[0-9A-Z]{16}|ghp_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{50,}|xox[baprs]-[A-Za-z0-9-]{10,}|AIza[0-9A-Za-z_-]{30,})'
PLACEHOLDER_RE='(changeme|change-me|placeholder|example|sk-test|sk-changeme|your[-_]?key|xxxxx|<[a-z_]+>)'
FORBIDDEN_FILE_RE='(^|/)(\.env(\..*)?|DEBUG_USERS\.txt|.*\.pem|.*\.key|.*\.p12|id_rsa[^/]*)$'
FORBIDDEN_FILE_ALLOW='(^|/)\.env\.example$'

hit=0
say() { printf '\033[31m✗ %s\033[0m\n' "$*" >&2; }
# Same redaction helper as pre-push-check.sh: never print the matched value.
redacted() {
  local line="$1" hash
  hash=$(printf '%s' "$line" | sha256sum | cut -c1-12)
  printf 'match redacted (sha256:%s, %d chars)' "$hash" "${#line}"
}

# 1. The message about to be committed (the exact hole of 2026-10-06).
# The commit-msg path arrives as \$1; git also keeps the message under
# .git/MERGE_MSG during a merge. Both are optional — never dereference an
# unset parameter under `set -u`.
msg=""
if [ -n "${1:-}" ] && [ -f "${1:-}" ]; then msg=$(cat "$1"); fi
if [ -z "$msg" ] && [ -f .git/MERGE_MSG ]; then msg=$(cat .git/MERGE_MSG); fi
if [ -n "$msg" ]; then
  if printf '%s' "$msg" | grep -qE "$SECRET_VALUE_RE" && ! printf '%s' "$msg" | grep -qEi "$PLACEHOLDER_RE"; then
    say "This commit message contains what looks like a secret: $(redacted "$msg")"
    hit=1
  fi
fi

# 2. A file name that must never enter the repository.
while IFS= read -r f; do
  [ -z "$f" ] && continue
  printf '%s' "$f" | grep -qE "$FORBIDDEN_FILE_ALLOW" && continue
  if printf '%s' "$f" | grep -qE "$FORBIDDEN_FILE_RE"; then
    say "Forbidden file in the commit: $f"; hit=1
  fi
done < <(git diff --cached --name-only --diff-filter=AM 2>/dev/null)

# 3. A secret-looking value in the staged ADDED lines.
while IFS= read -r line; do
  content=${line#+}
  printf '%s' "$content" | grep -qEi "$PLACEHOLDER_RE" && continue
  if printf '%s' "$content" | grep -qE "$SECRET_VALUE_RE"; then
    say "Secret-looking value in an added line: $(redacted "$content")"
    hit=1
  fi
done < <(git diff --cached -U0 --diff-filter=AM 2>/dev/null | grep -E '^\+[^+]')

# 4. The LIVE values of .env must never be staged: a credential does not look
#    like a pattern, it looks like a word. Nothing is echoed, only the key name.
if [ -f .env ]; then
  # ADDED lines only: removing a site value from a tracked file (e.g. making
  # .env.example generic) must not be refused as if it leaked it.
  staged=$(git diff --cached -U0 2>/dev/null | grep -E '^\+[^+]')
  while IFS='=' read -r key val; do
    [ -z "$key" ] && continue
    case "$key" in \#*) continue ;; esac
    [ "${#val}" -lt 8 ] && continue
    if printf '%s' "$staged" | grep -qF -- "$val"; then
      # Already tracked in HEAD → already public: staging it again publishes
      # nothing new. The compose defaults repeat site URLs by design (the
      # DGX_RUST_URL default — first false positive, 2026-10-24). Search
      # HEAD, not the working tree: a value that exists ONLY in the staged
      # diff must still be refused.
      if git grep -I -q -F -e "$val" HEAD 2>/dev/null; then continue; fi
      say "A value from .env ($key) is in the diff."
      hit=1
    fi
  done < .env
fi

if [ "$hit" -ne 0 ]; then
  printf '\n\033[31mCommit refused. A secret does not go in git: put it in .env and try again.\033[0m\n' >&2
  exit 1
fi
exit 0
