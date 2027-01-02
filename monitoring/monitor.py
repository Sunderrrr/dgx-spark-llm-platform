#!/usr/bin/env python3
"""Health probe for the « core » services of DGX — email alert (host).

We probe the always-up core of the platform and send an email to ADMIN_EMAIL
when a service falls and then recovers. Like the maintenance failover, sending
is a no-op if SMTP is not configured.

What is probed (always supposed to be up):
  - vllm-runner          → systemd daemon (port 8001, answers 200/401)
  - traefik              → container (docker inspect)
  - litellm              → container (docker inspect)
  - litellm-postgres     → container (docker inspect)
  - portal-rs            → container (docker inspect)
  - dgx-portal-frontend  → container (docker inspect)

What is NOT probed: vLLM (:8000) and the media sidecars (OCR/voice/
image/ComfyUI/ASR) — they are *on-demand* (started/stopped on request);
alerting on them would produce false positives. Their state stays visible in
/health.

« sticky » state: a state file records the services currently down, so that
only ONE alert per incident is sent (and a recovery email). No sensitive data
is written there.

Usage:
  python3 monitor.py              # probe + send on transition
  python3 monitor.py --init       # only memorize the current state (no email)
  python3 monitor.py --dry-run    # probe + display, send nothing
  python3 monitor.py --list       # list the services and their state
  python3 monitor.py --state PATH # custom state file
"""
import argparse
import html
import json
import os
import smtplib
import sys
import urllib.request
from email.mime.multipart import MIMEMultipart
from email.mime.text import MIMEText

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ENV_FILE = os.path.join(ROOT, ".env")
STATE = "/var/lib/dgx-monitor/state.json"
APP_NAME = "DGX platform"

# Probed services: (key, type, target, expected). « expect » = HTTP codes that
# count as « up » for an HTTP probe.
SERVICES = [
    ("vllm-runner", "http", "http://127.0.0.1:8001/status", (200, 401)),
    ("traefik", "container", "traefik", None),
    ("litellm", "container", "dgx-litellm", None),
    ("litellm-postgres", "container", "dgx-litellm-postgres", None),
    ("portal-rs", "container", "dgx-portal-rs", None),
    ("dgx-portal-frontend", "container", "dgx-portal-frontend", None),
]

# Nightly backup: a dump too old = incident (retention/maintenance).
BACKUP_DIR = "/var/backups/dgx"
BACKUP_MAX_AGE_H = 26  # dgx-backup runs at 03:00 → under 26 h = always fresh

# Data integrity: on 04/09/2026 the contents of portal.db were reset and nobody
# noticed for three days. We keep a WATERMARK of the data volume seen and alert
# if the counter drops below 40 % — a user deleting their own conversations can
# trigger a false positive (one email), a silent reset costs three days.
PORTAL_DB = "/var/lib/docker/volumes/ai-platform_portal_data/_data/portal.db"
# Kept for documentation: this is the REAL path of the database, but the unit
# cannot open it (0700 uid 10001 volume, monitor without CAP_DAC_OVERRIDE).
# Any read must go through PORTAL_READ, below.
DATA_DROP_RATIO = 0.4   # alert below 40 % of the watermark
DATA_FLOOR = 20         # never an alert while the watermark is < 20

# The counters are read INSIDE the portal container, not on this path: since
# the unit was hardened (empty CapabilityBoundingSet) the monitor no longer has
# CAP_DAC_OVERRIDE, and the volume belongs to uid 10001 in 0700. The probe then
# returned « db unreadable » AND `up=True` — so no more alerts at all, which was
# precisely the failure it exists to catch (silent reset of 04/09/2026,
# unnoticed for three days). The container, on the other hand, owns the
# database.
# The portal binary answers these read-only questions itself
# (portal-rs/src/monitor_read.rs) and opens the database read-only.
PORTAL_READ = ["docker", "exec", "dgx-portal-rs", "portal"]


def _data_intact(watermark):
    """(up, detail, counters): conversations + media jobs vs watermark."""
    import subprocess
    try:
        r = subprocess.run(PORTAL_READ + ["monitor-counters"],
                           capture_output=True, text=True, timeout=15)
        if r.returncode != 0:
            raise RuntimeError((r.stderr or "").strip()[:200] or f"docker exec rc={r.returncode}")
        conv, jobs = (int(x) for x in r.stdout.split())
    except Exception as exc:
        # Unreadable: it is the container probes' job to report it.
        return True, f"db unreadable ({exc})", {"conversations": None, "jobs": None}
    wm_conv = max(int(watermark.get("conversations") or 0), conv)
    wm_jobs = max(int(watermark.get("jobs") or 0), jobs)
    losses = []
    if wm_conv >= DATA_FLOOR and conv < wm_conv * DATA_DROP_RATIO:
        losses.append(f"conversations {conv} << watermark {wm_conv}")
    if wm_jobs >= DATA_FLOOR and jobs < wm_jobs * DATA_DROP_RATIO:
        losses.append(f"media jobs {jobs} << watermark {wm_jobs}")
    detail = ("; ".join(losses) if losses
              else f"conversations={conv}, jobs={jobs}")
    return (not losses), detail, {"conversations": conv, "jobs": jobs}


def _backup_fresh():
    """(up, detail, info): the most recent portal dump must be < 26 h old.

    `info` (name, age, number of dumps) is copied into the sticky state so the
    PORTAL can display it: it is the only channel readable by the container,
    where `/var/backups/dgx` is 0700 root and the dumps 0600 — that is on
    purpose, they hold the whole database. The monitor itself runs as root.
    """
    import glob
    from datetime import datetime
    import time
    try:
        # The backups now go to the operator's S3 bucket; the script leaves a
        # STATE FILE here (`state.json`) — reading that is the honest check:
        # a local .db glob went blind the day the destination moved (2026-10-09).
        state = os.path.join(BACKUP_DIR, "state.json")
        if os.path.exists(state):
            with open(state, encoding="utf-8") as f:
                info = json.load(f)
            stamp = info.get("last_backup", "")
            try:
                ts = datetime.fromisoformat(stamp)
                age = (datetime.now(ts.tzinfo) - ts).total_seconds() / 3600
            except Exception:
                age = None
            if age is not None and age <= BACKUP_MAX_AGE_H:
                return True, f"last backup {age:.1f}h ago → {info.get('destination', '?')}", {
                    "latest": info.get("file"), "age_hours": round(age, 1), "count": 1}
            return False, f"last backup {age:.1f}h old (> {BACKUP_MAX_AGE_H}h)", {
                "latest": info.get("file"), "age_hours": round(age, 1) if age else None, "count": 1}
        files = glob.glob(os.path.join(BACKUP_DIR, "portal-*.db"))
    except Exception:
        files = []
    if not files:
        return False, "no portal backup found", {"latest": None, "age_hours": None, "count": 0}
    latest = max(files, key=os.path.getmtime)
    age_h = (time.time() - os.path.getmtime(latest)) / 3600
    info = {"latest": os.path.basename(latest), "age_hours": round(age_h, 1),
            "count": len(files)}
    if age_h > BACKUP_MAX_AGE_H:
        return False, f"last backup {age_h:.0f}h old (> {BACKUP_MAX_AGE_H}h)", info
    return True, os.path.basename(latest), info


def _load_env(path=ENV_FILE):
    """Read KEY=VALUE from a .env file (comments ignored)."""
    env = {}
    with open(path) as fh:
        for line in fh:
            line = line.strip()
            if not line or line.startswith("#") or "=" not in line:
                continue
            key, _, val = line.partition("=")
            env[key.strip()] = val.strip().strip('"').strip("'")
    return env


def _http_up(url, expect):
    import urllib.request
    try:
        with urllib.request.urlopen(url, timeout=5) as resp:
            return resp.status in expect
    except urllib.error.HTTPError as exc:
        # 401/403 (auth required) = the service answers → up.
        return exc.code in expect
    except Exception:
        return False


def _container_up(name):
    import subprocess
    try:
        out = subprocess.run(
            ["docker", "inspect", "--format", "{{.State.Running}}", name],
            capture_output=True, text=True, timeout=10)
        return out.returncode == 0 and out.stdout.strip() == "true"
    except Exception:
        return False



def _runner_token():
    """The Bearer token: the runner's own env file first, then `.env`."""
    for path in ("/etc/vllm-runner/runner.env", ENV_FILE):
        try:
            with open(path, encoding="utf-8") as f:
                for line in f:
                    if line.startswith("RUNNER_TOKEN="):
                        return line.split("=", 1)[1].strip()
        except OSError:
            continue
    return ""


def _model_expected_but_down():
    """Is a model recorded as the last one, but nothing serving it?

    The runner's /status answers 200 whatever the state, so the probe above only
    proves the DAEMON is alive. Three failed auto-resumes, a memory refusal or a
    guard kill leave the platform with no model and every monitored unit green.
    Returns (down: bool, detail: str).
    """
    state_file = "/var/lib/vllm-runner/last_model.json"
    try:
        with open(state_file, encoding="utf-8") as f:
            expected = (json.load(f) or {}).get("hf_model_id")
    except (OSError, ValueError):
        return False, "no launch recorded"
    if not expected:
        return False, "no launch recorded"
    token = _runner_token()
    if not token:
        return False, "runner token unavailable"
    req = urllib.request.Request(
        "http://127.0.0.1:8001/status", headers={"Authorization": "Bearer " + token}
    )
    try:
        with urllib.request.urlopen(req, timeout=5) as r:
            status = (json.loads(r.read().decode() or "{}") or {}).get("status") or "?"
    except Exception as e:  # noqa: BLE001 - an unreachable runner is the next probe's job
        return False, f"runner unreachable ({e.__class__.__name__})"
    if status in ("running", "starting"):
        return False, f"{expected} {status}"
    return True, f"{expected} expected, runner says {status}"


def probe(watermark=None):
    """Return {key: {"up": bool, "detail": str}}."""
    state = {}
    for key, kind, target, expect in SERVICES:
        # `detail` was `target` in BOTH branches of a try/except that wrapped
        # only one assignment: it protected nothing and ran at every probe
        # (every 5 min).
        detail = target
        up = _http_up(target, expect) if kind == "http" else _container_up(target)
        state[key] = {"up": up, "detail": detail}
    # Nightly backup: it must be fresh, otherwise it is an incident — we go
    # through the same sticky mechanism (1 alert per incident, recovery email on
    # return).
    down, mdetail = _model_expected_but_down()
    state["served-model"] = {"up": not down, "detail": mdetail}
    bu, bdetail, binfo = _backup_fresh()
    state["backup"] = {"up": bu, "detail": bdetail, **binfo}
    # Data integrity: the watermark (stored in the state) feeds the massive
    # drop detection — same sticky mechanism as the services.
    du, ddetail, counters = _data_intact(watermark or {})
    state["donnees"] = {"up": du, "detail": ddetail, **counters}
    return state


def _render_html(down):
    rows = "".join(
        f'<tr><td style="padding:8px 12px;border-bottom:1px solid #eee;">'
        f'{html.escape(k)}</td>'
        f'<td style="padding:8px 12px;border-bottom:1px solid #eee;color:#dc2626;">'
        f'<b>DOWN</b> ({html.escape(v.get("detail") or "")})</td></tr>'
        for k, v in down.items())
    return f"""<!doctype html><html lang="en"><body style="margin:0;background:#f6f7f9;">
<div style="max-width:600px;margin:24px auto;background:#ffffff;border-radius:12px;overflow:hidden;font-family:-apple-system,Segoe UI,Roboto,Helvetica,Arial,sans-serif;">
<div style="background:#0f172a;padding:20px 24px;">
<span style="color:#ffffff;font-size:16px;font-weight:700;">{APP_NAME}</span>
<span style="color:#9ca3af;font-size:14px;margin-left:8px;">Service alert</span>
</div>
<div style="padding:24px;">
<h2 style="margin:0 0 8px;font-size:18px;color:#111827;">One or more services are down</h2>
<p style="margin:0 0 16px;font-size:14px;color:#374151;">The monitoring probe could not reach the services below.</p>
<table role="presentation" cellpadding="0" cellspacing="0" style="border-collapse:collapse;width:100%;">{rows}</table>
</div>
<div style="background:#f3f4f6;padding:14px 24px;font-size:12px;color:#9ca3af;">
DGX · {APP_NAME} — automated monitoring message
</div>
</div></body></html>"""


# SMTP lives in the portal database (Admin → Config, keys cfg_*), no longer in
# .env. The monitor cannot open that database itself (0700 volume, no
# CAP_DAC_OVERRIDE — see PORTAL_DB), so it reads it through the container like
# the counters above, and keeps a root-only copy: the alert that matters most is
# sent when the portal is DOWN, precisely when the container cannot answer.
_SMTP_KEYS = {"SMTP_HOST": "cfg_smtp_host", "SMTP_PORT": "cfg_smtp_port",
              "SMTP_USER": "cfg_smtp_user", "SMTP_PASSWORD": "cfg_smtp_pass",
              "SMTP_FROM": "cfg_smtp_from", "ADMIN_EMAIL": "cfg_admin_email"}
SMTP_CACHE = "/var/lib/dgx-monitor/smtp.json"     # 0600, root


def _smtp_settings():
    """The SMTP settings: from the portal (cached), else the last cached copy,
    else .env (an instance that has not started the version that moved them)."""
    import subprocess
    env = _load_env()
    vals = {k: env.get(k, "") for k in _SMTP_KEYS}
    read_count = None
    try:
        r = subprocess.run(PORTAL_READ + ["monitor-smtp"],
                           capture_output=True, text=True, timeout=15)
        if r.returncode == 0:
            read_count = json.loads(r.stdout)
            fd = os.open(SMTP_CACHE, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
            with os.fdopen(fd, "w") as f:
                json.dump(read_count, f)
    except Exception as exc:  # noqa: BLE001
        print(f"portal settings unreadable ({exc})")
    if read_count is None:
        try:
            with open(SMTP_CACHE) as f:
                read_count = json.load(f)
        except (OSError, ValueError):
            read_count = {}
    for k, key in _SMTP_KEYS.items():
        if read_count.get(key):
            vals[k] = read_count[key]
    return vals


def _send(subject, down):
    env = _smtp_settings()
    host, user, passwd = env.get("SMTP_HOST"), env.get("SMTP_USER"), env.get("SMTP_PASSWORD")
    to = env.get("ADMIN_EMAIL")
    if not (host and user and passwd and to):
        print("SMTP not configured — no email sent.")
        return False
    port = int(env.get("SMTP_PORT") or "587")
    sender = env.get("SMTP_FROM") or f'{APP_NAME} <{user}>'
    msg = MIMEMultipart("alternative")
    msg["Subject"] = subject
    msg["From"] = sender
    msg["To"] = to
    text = (f"{APP_NAME} — services down:\n\n"
            + "\n".join(f"- {k}: {v.get('detail')}" for k, v in down.items())
            + "\n\nCheck the Admin dashboard.")
    msg.attach(MIMEText(text, "plain"))
    msg.attach(MIMEText(_render_html(down), "html"))
    try:
        with smtplib.SMTP(host, port, timeout=20) as smtp:
            smtp.starttls()
            smtp.login(user, passwd)
            smtp.sendmail(user, [to], msg.as_string())
        return True
    except Exception as exc:  # noqa: BLE001
        print(f"sendmail error: {exc}")
        return False


def _load_state(path):
    try:
        with open(path) as fh:
            return json.load(fh)
    except Exception:
        return {}


def _save_state(path, state):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as fh:
        json.dump(state, fh)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--list", action="store_true")
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("--init", action="store_true")
    ap.add_argument("--test-email", action="store_true")
    ap.add_argument("--state", default=STATE)
    args = ap.parse_args()

    if args.test_email:
        ok = _send("[DGX platform] Monitor SMTP test",
                   {"monitor": {"up": False, "detail": "smtp configuration works"}})
        print("test email sent" if ok else "test email FAILED")
        return 0 if ok else 1

    state = _load_state(args.state)
    # Refresh the root-only SMTP copy while the portal answers: it is what the
    # alert uses on the day the portal itself is down.
    _smtp_settings()
    prev_down = set(state.get("down", []))
    wm = state.get("data_watermark") or {}

    cur = probe(wm)
    down = {k: v for k, v in cur.items() if not v["up"]}
    # Watermark: never decreasing (max between seen and stored) — a failed read
    # (container stopped) therefore does not reset the reference.
    d = cur.get("donnees", {})
    wm = {
        "conversations": max(int(wm.get("conversations") or 0),
                             int(d.get("conversations") or 0)),
        "jobs": max(int(wm.get("jobs") or 0), int(d.get("jobs") or 0)),
    }

    if args.list:
        for key, v in cur.items():
            print(f"{'UP' if v['up'] else 'DOWN'}  {key}")
        return 0

    if args.dry_run:
        print("DOWN services:", ", ".join(down) if down else "none (all up)")
        return 0

    # --init: memorize the state without sending (avoids a burst at deploy time).
    if args.init:
        _save_state(args.state, {"down": sorted(down), "data_watermark": wm,
                                 "backup": cur.get("backup") or {}})
        print(f"init: {sorted(down) if down else 'all up'}")
        return 0

    newly_down = sorted(set(down) - prev_down)
    recovered = sorted(prev_down - set(down))
    if newly_down:
        _send("[DGX platform] Alert — services down",
              {k: down[k] for k in newly_down})
        print(f"alert sent for: {newly_down}")
    # Recovery email only when the incident is resolved.
    if not down and recovered:
        _send("[DGX platform] Services back up",
              {k: cur[k] for k in recovered})
        print(f"recovery sent for: {recovered}")

    # The state written is rebuilt here, not copied from `cur`: we keep only the
    # sticky (`down`) and the watermark in it. `backup` is added explicitly
    # because it is the ONLY channel through which the portal can show the
    # freshness of the dump — `/var/backups/dgx` is 0700 root, the container
    # sees nothing there.
    _save_state(args.state, {"down": sorted(down), "data_watermark": wm,
                             "backup": cur.get("backup") or {}})
    return 0


if __name__ == "__main__":
    sys.exit(main())
