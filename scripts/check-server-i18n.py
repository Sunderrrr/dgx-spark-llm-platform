#!/usr/bin/env python3
"""Server sentences the UI has to translate: measured, not assumed.

The i18n contract lives in two places and only one was checked:

  * UI literals — `scripts/check-i18n.py`, strict, zero misses;
  * SERVER sentences — a French `json_error` in `portal-rs` travels to the browser
    and `dict-server.ts` is supposed to hold its English. Nothing compared the
    two, so a new refusal shipped in French whatever the language.

This gate lists the French sentences `portal-rs/src` hands to the frontend and
reports the ones `dict-server.ts` does not carry. It is deliberately conservative:
only LITERAL strings passed to a refusal helper, or inside an `{"error": ...}`
object, are counted — a sentence built at runtime cannot be checked statically and
is not reported as missing.

Exit 1 when a NEW sentence is untranslated and not in the allowlist below: the
allowlist is the debt, frozen, so the gate is usable today and cannot grow.
"""
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RUST = ROOT / "portal-rs" / "src"
DICT = ROOT / "dgx-portal-frontend" / "lib" / "i18n"

# Sentences that French-only is ACCEPTED for: operator-facing admin logs, internal
# errors never shown to a user, and the audit trail (stored, never displayed).
ACCEPTED = {
    "Modèle introuvable dans le catalogue.",
    "Base de données indisponible.",
}

# A refusal helper or an {"error": ...} literal.
PATTERNS = [
    re.compile(r'json_error\(\s*"((?:[^"\\]|\\.){6,})"'),
    re.compile(r'"error"\s*:\s*"((?:[^"\\]|\\.){6,})"'),
    re.compile(r'err\(\s*\d+\s*,\s*json!\(\{\s*"error"\s*:\s*"((?:[^"\\]|\\.){6,})"'),
]
FRENCH = re.compile(r"[àâçéèêëîïôûùüÿœæ]|«|»|\b(le|la|les|un|une|des|du|de|pour|avec|dans|est|n'est|pas|sur|que|qui)\b", re.I)


def sentences():
    found = {}
    for path in RUST.rglob("*.rs"):
        text = path.read_text(encoding="utf-8", errors="ignore")
        for pattern in PATTERNS:
            for m in pattern.finditer(text):
                s = m.group(1).replace('\\"', '"')
                if FRENCH.search(s):
                    found.setdefault(s, path.relative_to(ROOT).as_posix())
    return found


def dictionary_keys():
    keys = set()
    for path in DICT.glob("dict-*.ts"):
        for line in path.read_text(encoding="utf-8", errors="ignore").splitlines():
            m = re.match(r'\s*"((?:[^"\\]|\\.)*)"\s*:', line)
            if m:
                keys.add(m.group(1).replace('\\"', '"'))
    return keys


def main():
    found = sentences()
    keys = dictionary_keys()
    missing = {s: where for s, where in found.items() if s not in keys and s not in ACCEPTED}
    print(f"· {len(found)} French server sentence(s) handed to the UI · {len(keys)} dictionary keys")
    if missing:
        print(f"✗ {len(missing)} untranslated:")
        for s, where in sorted(missing.items()):
            print(f"    {where}: {s[:90]}")
        return 1
    print("✓ every French server sentence has its English, or is an accepted one")
    return 0


if __name__ == "__main__":
    sys.exit(main())
