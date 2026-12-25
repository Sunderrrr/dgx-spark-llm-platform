"""In-flight request activity, for the portal's admin panel.

**Why this file exists.** LiteLLM only writes its SpendLogs row at the END of
a request, and exposes no in-flight request endpoint (measured on
2026-09-14: 518 published routes, none lists the active ones; `/metrics`
answers 404, the Prometheus callback being inactive). The portal could thus
only answer « who finished recently », never « who is generating right now »
— while the engine clearly saw 2 to 4 busy sessions. Same-day measurements:
**44 minutes without a single SpendLogs row** while two sessions were
working, one agentic request lasting **3 min 17 s** for 22 281 input
tokens.

This callback records the request at START and removes it at the end. Three rules:

- an error here must **never** fail a request: everything is wrapped, the
  incident goes to stderr and the request continues;
- **the SYNCHRONOUS hooks are the ones that count**: in this version of LiteLLM,
  `async_log_pre_api_call` is indeed declared by `CustomLogger` but **never
  called** (checked in the installed package: the only occurrence is its
  definition). The pre-call comes from `litellm.input_callback`, and the
  success event from `litellm.callbacks` — two lists that invoke
  `log_pre_api_call` / `log_success_event`, the SYNCHRONOUS methods. A class
  that only implements the async variants therefore receives **nothing**, and
  that is exactly what happened on 2026-09-14: the table existed, stayed
  empty, and no error was raised. The synchronous write costs ~1 ms (two
  statements): the price to pay to be called;
- the file is shared with the portal, which mounts it **read-only**: a single
  writer (here), and nothing on this side can alter the portal.

**Why a SQLite and not the LiteLLM database**: the proxy image contains no
PostgreSQL driver — neither `psycopg2`, nor `psycopg`, nor `asyncpg` (checked)
— and `prisma` cannot be used directly. The portal already reads
SpendLogs from Postgres; it will read this file as well.

What is stored is deliberately RAW (key alias, user_id, model): it is the
portal that resolves an alias into an account name, with the same rule as for
SpendLogs. A single resolution logic, hence a single place to get it wrong.
"""
import asyncio
import os
import sqlite3
import sys
import time

PATH = os.environ.get('DGX_INFLIGHT_DB', '/run/dgx/inflight.db')
# Past this point the row is considered orphaned: a client killed mid-flight
# triggers neither success nor failure, so nobody would come and remove it.
EXPIRY_S = float(os.environ.get('DGX_INFLIGHT_TTL', '7200'))

try:
    from litellm.integrations.custom_logger import CustomLogger
except Exception:                                    # hors conteneur LiteLLM
    class CustomLogger:                              # (tests) : hooks inertes
        pass


def _open():
    folder = os.path.dirname(PATH)
    if folder:
        os.makedirs(folder, mode=0o700, exist_ok=True)
    # The portal (uid 10001) reads this DB read-only through a shared group:
    # 0600 kept it unreadable and the admin in-flight panel stayed empty (run-6).
    # The host directory is setgid 10001 by deploy.sh; 0640 gives the portal read
    # access without making aliases/account names world-readable.
    try:
        os.umask(0o027)
    except OSError:
        pass
    conn = sqlite3.connect(PATH, timeout=2)
    try:
        os.chmod(PATH, 0o640)
    except OSError:
        pass
    conn.execute('CREATE TABLE IF NOT EXISTS inflight ('
                 'request_key TEXT PRIMARY KEY, alias TEXT, user_id TEXT, '
                 'model TEXT, started_at REAL NOT NULL)')
    return conn


def _identity(kwargs):
    """(key, alias, user_id, model) as LiteLLM gives them for a request.

    The key is LiteLLM's call identifier: it is what allows removing exactly
    the opened row, without depending on the model or the alias.
    """
    params = (kwargs or {}).get('litellm_params') or {}
    meta = params.get('metadata') or {}
    key = (kwargs.get('litellm_call_id') or meta.get('litellm_call_id')
           or meta.get('user_api_key') or '')
    return (str(key),
            str(meta.get('user_api_key_alias') or ''),
            str(meta.get('user_api_key_user_id') or meta.get('user_id') or ''),
            str(kwargs.get('model') or meta.get('model') or ''))


def _record(kwargs):
    """Records a request opening. Returns 1 if a row was written."""
    key, alias, user_id, model_name = _identity(kwargs)
    if not key:
        return 0
    conn = _open()
    try:
        conn.execute('DELETE FROM inflight WHERE started_at < ?', (time.time() - EXPIRY_S,))
        conn.execute('INSERT OR REPLACE INTO inflight (request_key, alias, user_id, model, started_at) '
                     'VALUES (?,?,?,?,?)', (key, alias, user_id, model_name, time.time()))
        conn.commit()
        return 1
    finally:
        conn.close()


def _remove(kwargs):
    """Removes the row of a finished request, on success as on failure."""
    key, _, _, _ = _identity(kwargs)
    if not key:
        return 0
    conn = _open()
    try:
        cur = conn.execute('DELETE FROM inflight WHERE request_key = ?', (key,))
        conn.commit()
        return cur.rowcount
    finally:
        conn.close()


def _normalise_system(messages):
    """Return `messages` with every `system` entry merged into ONE, placed first.

    Some engines refuse a `system` message that is not the first one — llama.cpp's
    template raises « System message must be at the beginning » (HTTP 500,
    2026-11-16, reproduced with [user, system]). A client that resends its own
    system prompt inside `messages` breaks a request that is valid everywhere
    else; one leading message is the only shape every engine accepts. Everything
    else keeps its order and identity, and a request that is already correct is
    returned untouched.
    """
    if not isinstance(messages, list) or not messages:
        return messages
    systems = [m for m in messages if isinstance(m, dict) and m.get("role") == "system"]
    if not systems or (len(systems) == 1 and messages[0] is systems[0]):
        return messages
    rest = [m for m in messages if not (isinstance(m, dict) and m.get("role") == "system")]
    merged = "\n\n".join(str(m.get("content") or "") for m in systems if m.get("content"))
    return ([{"role": "system", "content": merged}] if merged else []) + rest


class InflightActivity(CustomLogger):
    """LiteLLM hooks: opening at start, removal at the end (success or failure).

    The SYNCHRONOUS methods are the only ones this version calls (see the
    header); the async ones are kept for the paths that still use them, and
    both go through the same `_enregistre` / `_retire` functions, so a single
    write logic.
    """

    # ── Paths actually taken by the proxy ───────────────────────────────────
    async def async_pre_call_hook(self, user_api_key_dict=None, cache=None, data=None, call_type=None):
        """Rewrite the request before it leaves the proxy.

        This is the hook that CAN change what is sent (`log_pre_api_call` sees the
        request too late — measured 2026-11-16: the normalisation there changed
        nothing). Same mechanism as `thinking_effort`.
        """
        try:
            if isinstance(data, dict):
                normalised = _normalise_system(data.get("messages"))
                if normalised is not data.get("messages"):
                    data["messages"] = normalised
        except Exception as exc:                     # never fail the request
            print(f"[inflight] system normalisation ignored: {exc}", flush=True)
        return data

    def log_pre_api_call(self, model=None, messages=None, kwargs=None):
        # System-message normalisation lives in `async_pre_call_hook`: mutating
        # the list HERE changes nothing that is sent (measured 2026-11-16).
        self._safe(_record, kwargs)

    def log_success_event(self, kwargs=None, response_obj=None,
                          start_time=None, end_time=None):
        self._safe(_remove, kwargs)

    def log_failure_event(self, kwargs=None, response_obj=None,
                          start_time=None, end_time=None):
        self._safe(_remove, kwargs)

    # ── Asynchronous variants (other versions / other paths) ───────────────
    async def async_log_pre_api_call(self, model, messages, kwargs):
        await self._off_loop(_record, kwargs)

    async def async_log_success_event(self, kwargs, response_obj, start_time, end_time):
        await self._off_loop(_remove, kwargs)

    async def async_log_failure_event(self, kwargs, response_obj, start_time, end_time):
        await self._off_loop(_remove, kwargs)

    @staticmethod
    def _safe(fn, kwargs):
        """Synchronous call: a write error must never propagate."""
        try:
            fn(kwargs)
        except Exception as e:                        # noqa: BLE001 — never fatal
            print('dgx_inflight: %s: %s' % (type(e).__name__, e), file=sys.stderr)

    @staticmethod
    async def _off_loop(fn, kwargs):
        try:
            await asyncio.to_thread(fn, kwargs)
        except Exception as e:                        # noqa: BLE001 — never fatal
            print('dgx_inflight: %s: %s' % (type(e).__name__, e), file=sys.stderr)


inflight = InflightActivity()
