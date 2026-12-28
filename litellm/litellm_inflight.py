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

This callback records the request at START, updates a live decoded-token estimate
while it streams, and removes it at the end. Three rules:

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
  writer (here), and nothing on this side can alter the portal;
- **live decode progress** comes from `async_post_call_streaming_iterator_hook`,
  which the proxy invokes around every streaming response when a callback
  overrides it. It observes each chunk (content, reasoning, tool-call
  arguments) and estimates decoded tokens as `ceil(chars / 4)` — the proxy
  exposes no token ids — with an exact count when a final `usage` chunk carries
  `completion_tokens`. The hook yields chunks unchanged, writes the row at most
  once per second, and never fails a request. Completed totals remain the exact
  reference: they come from LiteLLM_SpendLogs.

**Why a SQLite and not the LiteLLM database**: the proxy image contains no
PostgreSQL driver — neither `psycopg2`, nor `psycopg`, nor `asyncpg` (checked)
— and `prisma` cannot be used directly. The portal already reads
SpendLogs from Postgres; it will read this file as well.

What is stored is deliberately RAW (key alias, user_id, model): it is the
portal that resolves an alias into an account name, with the same rule as for
SpendLogs. A single resolution logic, hence a single place to get it wrong.
"""
import asyncio
import json
import math
import os
import sqlite3
import sys
import threading
import time

PATH = os.environ.get('DGX_INFLIGHT_DB', '/run/dgx/inflight.db')
# Past this point the row is considered orphaned: a client killed mid-flight
# triggers neither success nor failure, so nobody would come and remove it.
EXPIRY_S = float(os.environ.get('DGX_INFLIGHT_TTL', '7200'))
# Live decode progress: estimated from streamed content (the proxy exposes no
# token ids), written at most once per second, exact when a final usage chunk
# arrives. The completed totals still come from LiteLLM_SpendLogs.
PROGRESS_STEP_S = 1.0
CHARS_PER_TOKEN = 4.0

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
    # Columns added for live decode progress. Existing databases (and a portal
    # deployed before the first request) see them added here, best-effort: a
    # failed ALTER never fails the request.
    columns = None
    try:
        columns = {row[1] for row in conn.execute('PRAGMA table_info(inflight)')}
    except sqlite3.Error:
        # Locked database: do NOT fall through to blocking ALTERs (each would
        # wait the 2 s busy timeout on the event loop). Try again next open.
        columns = None
    if columns is not None:
        for name, ddl in (
            ('tokens', 'ALTER TABLE inflight ADD COLUMN tokens INTEGER NOT NULL DEFAULT 0'),
            ('decode_since', 'ALTER TABLE inflight ADD COLUMN decode_since REAL'),
        ):
            if name in columns:
                continue
            # Independent guards: a concurrent open losing the duplicate-column
            # race on one column must not skip the other.
            try:
                conn.execute(ddl)
                conn.commit()
            except sqlite3.Error:
                pass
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


# ── Live decode progress ────────────────────────────────────────────────────
# One stream state per in-flight request, guarded by a lock: the streaming
# iterator hook runs in the proxy event loop, while the DB is a shared SQLite.

_STREAMS = {}
_STREAMS_LOCK = threading.Lock()


def _progress(key, alias, user_id, tokens, decode_since, allow_fallback=False):
    """Update the opened row with the live decode estimate.

    Returns the concrete ``request_key`` actually updated (or ``''``). A real
    call-id key only updates its own row: if the closing hook already removed
    it, a late flush must NOT fall back to another concurrent request of the
    same actor. The actor fallback is reserved for streams that only carry the
    shared fallback identity (``allow_fallback``), still requires exactly one
    open row for that actor, and returns the resolved row key so later flushes
    can target that row strictly even when the fallback is no longer allowed.
    """
    conn = _open()
    try:
        if key:
            cur = conn.execute(
                'UPDATE inflight SET tokens=?, decode_since=COALESCE(decode_since, ?) WHERE request_key=?',
                (int(tokens), decode_since, key))
            if cur.rowcount:
                conn.commit()
                return str(key)
            if not allow_fallback and not str(key).startswith('actor:'):
                return ''
        if (allow_fallback or not key or str(key).startswith('actor:')) and (alias or user_id):
            # Keyless stream: only safe when the actor has exactly ONE open row.
            # With concurrent requests of the same actor, picking the newest
            # would corrupt its live counters; skip instead.
            rows = conn.execute(
                "SELECT request_key FROM inflight WHERE alias=? AND COALESCE(user_id, '')=? "
                "ORDER BY started_at DESC LIMIT 2",
                (alias or '', user_id or '')).fetchall()
            if len(rows) != 1:
                return ''
            row_key = rows[0][0]
            cur = conn.execute(
                'UPDATE inflight SET tokens=?, decode_since=COALESCE(decode_since, ?) WHERE request_key=?',
                (int(tokens), decode_since, row_key))
            conn.commit()
            return str(row_key) if cur.rowcount else ''
        return ''
    finally:
        conn.close()


def _json_delta_stats(obj):
    """(characters, exact completion tokens) carried by one decoded payload."""
    if not isinstance(obj, dict):
        return 0, 0
    chars = 0
    completion = 0
    usage = obj.get('usage')
    if isinstance(usage, dict):
        value = usage.get('completion_tokens')
        if isinstance(value, (int, float)) and value > 0:
            completion = int(value)
    top_delta = obj.get('delta')
    if isinstance(top_delta, str):
        chars += len(top_delta)
    elif isinstance(top_delta, dict):
        # Anthropic-style content_block_delta: {delta: {text: "..."}}.
        for field in ('text', 'content', 'thinking'):
            value = top_delta.get(field)
            if isinstance(value, str):
                chars += len(value)
    choices = obj.get('choices')
    if isinstance(choices, list):
        for choice in choices:
            if not isinstance(choice, dict):
                continue
            part = choice.get('delta')
            if not isinstance(part, dict):
                part = choice.get('message') if isinstance(choice.get('message'), dict) else {}
            for field in ('content', 'reasoning_content', 'reasoning', 'text'):
                value = part.get(field)
                if isinstance(value, str):
                    chars += len(value)
                elif isinstance(value, list):
                    for item in value:
                        if isinstance(item, dict):
                            for key in ('text', 'content', 'thinking'):
                                if isinstance(item.get(key), str):
                                    chars += len(item[key])
            tool_calls = part.get('tool_calls')
            if isinstance(tool_calls, list):
                for call in tool_calls:
                    if not isinstance(call, dict):
                        continue
                    fn = call.get('function')
                    if isinstance(fn, dict) and isinstance(fn.get('arguments'), str):
                        chars += len(fn['arguments'])
                    if isinstance(call.get('arguments'), str):
                        chars += len(call['arguments'])
    return chars, completion


def _text_chunk_stats(text):
    """(characters, exact completion tokens) from a raw/SSE text chunk."""
    chars = 0
    completion = 0
    saw_data = False
    parsed_any = False
    unparsable = False
    for line in text.splitlines():
        line = line.strip()
        if not line.startswith('data:'):
            continue
        saw_data = True
        payload = line[5:].strip()
        if not payload or payload == '[DONE]':
            continue
        try:
            obj = json.loads(payload)
        except Exception:
            unparsable = True
            continue
        parsed_any = True
        c, t = _json_delta_stats(obj)
        chars += c
        completion = max(completion, t)
    # A raw text chunk (no SSE framing), or an SSE chunk whose payload was split
    # across chunk boundaries (nothing parsed yet): count the raw characters
    # instead of silently returning zero. A DONE-only chunk counts nothing.
    if not saw_data or (unparsable and not parsed_any):
        chars = len(text)
    return chars, completion


def _chunk_stats(chunk):
    """Best-effort (characters, exact completion tokens) for any streamed chunk."""
    if chunk is None:
        return 0, 0
    if isinstance(chunk, (bytes, bytearray)):
        try:
            return _text_chunk_stats(bytes(chunk).decode('utf-8', 'replace'))
        except Exception:
            return 0, 0
    if isinstance(chunk, str):
        return _text_chunk_stats(chunk)
    if isinstance(chunk, dict):
        return _json_delta_stats(chunk)
    # Fast path: read attributes directly. Pydantic's model_dump() walks the
    # whole object recursively and is called for every streamed token; the
    # common ModelResponseStream case needs only delta.content/reasoning and
    # the optional usage block. Fall back to model_dump() for any other shape.
    try:
        choices = getattr(chunk, 'choices', None)
        if choices is not None:
            chars = 0
            for choice in choices:
                delta = getattr(choice, 'delta', None)
                if delta is None:
                    delta = getattr(choice, 'message', None)
                if delta is None:
                    continue
                for field in ('content', 'reasoning_content', 'reasoning', 'text'):
                    value = getattr(delta, field, None)
                    if isinstance(value, str):
                        chars += len(value)
                    elif isinstance(value, (list, tuple)):
                        # Multimodal/list-shaped blocks (e.g. [{text: ...}]):
                        # count their text instead of dropping it and falling
                        # back to a potentially heavier model_dump.
                        for item in value:
                            if isinstance(item, dict):
                                for key in ('text', 'content', 'thinking'):
                                    if isinstance(item.get(key), str):
                                        chars += len(item[key])
                            else:
                                for key in ('text', 'content', 'thinking'):
                                    nested = getattr(item, key, None)
                                    if isinstance(nested, str):
                                        chars += len(nested)
                for call in getattr(delta, 'tool_calls', None) or []:
                    fn = getattr(call, 'function', None)
                    value = getattr(fn, 'arguments', None) if fn is not None else getattr(call, 'arguments', None)
                    if isinstance(value, str):
                        chars += len(value)
            usage = getattr(chunk, 'usage', None)
            completion = int(getattr(usage, 'completion_tokens', 0) or 0) if usage is not None else 0
            if chars or completion:
                return chars, completion
    except Exception:
        pass
    try:
        dumped = chunk.model_dump(mode='json', exclude_none=True)
        if isinstance(dumped, dict):
            return _json_delta_stats(dumped)
    except Exception:
        pass
    return 0, 0


def _stream_identity(request_data, user_api_key_dict):
    """(call_key, fallback_key, alias, user_id, model) for a streamed request.

    ``call_key`` comes only from litellm_call_id sources and matches the row
    exactly. ``fallback_key`` (meta['user_api_key']) is the shared key some rows
    were opened with; it is a lookup hint that must keep the actor fallback
    available, because a row may have been keyed by a call id seen only in the
    pre-call hook.
    """
    rd = request_data if hasattr(request_data, 'get') else {}
    raw_meta = rd.get('metadata')
    meta = raw_meta if hasattr(raw_meta, 'get') else {}
    call_key = str(rd.get('litellm_call_id') or meta.get('litellm_call_id') or '')
    if not call_key:
        try:
            call_key = str(getattr(rd.get('litellm_logging_obj'), 'litellm_call_id', '') or '')
        except Exception:
            call_key = ''
    fallback_key = str(meta.get('user_api_key') or '')
    alias = ''
    user_id = ''
    try:
        alias = str(getattr(user_api_key_dict, 'key_alias', '') or '')
    except Exception:
        pass
    if not alias:
        alias = str(meta.get('user_api_key_alias') or '')
    try:
        user_id = str(getattr(user_api_key_dict, 'user_id', '') or '')
    except Exception:
        pass
    if not user_id:
        user_id = str(meta.get('user_api_key_user_id') or meta.get('user_id') or '')
    model = str(rd.get('model') or meta.get('model') or '')
    return call_key, fallback_key, alias, user_id, model


def _observe_stream_chunk(state, chunk):
    if not state or not state.get('key'):
        return
    chars, completion = _chunk_stats(chunk)
    if chars <= 0 and completion <= 0:
        return
    now = time.time()
    with _STREAMS_LOCK:
        st = _STREAMS.get(state['key'])
        if st is None:
            return
        if st['decode_since'] is None:
            st['decode_since'] = now
        st['chars'] += chars
        st['exact'] = max(st['exact'], completion)
        st['tokens'] = max(st['exact'], int(math.ceil(st['chars'] / CHARS_PER_TOKEN)))


def _flush_stream(state, force=False):
    if not state or not state.get('key'):
        return
    now = time.time()
    with _STREAMS_LOCK:
        st = _STREAMS.get(state['key'])
        if not st:
            return
        tokens = int(st['tokens'] or 0)
        if tokens <= 0:
            return
        due = force or st['last_write'] == 0.0 or now - st['last_write'] >= PROGRESS_STEP_S
        if not due:
            return
        # Once a fallback flush resolved the concrete row key, target it
        # strictly from then on. The end-of-stream forced flush may run after
        # log_success_event removed the row: it must never fall back to another
        # concurrent row of the same actor.
        resolved = st['resolved_key']
        snapshot = (resolved or st['lookup_key'], st['alias'], st['user_id'], tokens,
                    st['decode_since'],
                    st['allow_fallback'] and not force and not resolved)
        st['last_write'] = now
    try:
        row_key = _progress(*snapshot)
    except Exception as e:                            # noqa: BLE001 — never fatal
        print('dgx_inflight: progress: %s: %s' % (type(e).__name__, e), file=sys.stderr)
        return
    if row_key and not resolved:
        with _STREAMS_LOCK:
            current = _STREAMS.get(state['key'])
            if current is not None:
                current['resolved_key'] = row_key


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

    async def async_post_call_streaming_iterator_hook(  # pyright: ignore[reportIncompatibleMethodOverride]
        self, user_api_key_dict=None, response=None, request_data=None,
    ):
        """Observe streamed chunks to expose a live per-user decode estimate.

        The hook yields every chunk UNCHANGED. Any observation failure is
        swallowed: the request must never depend on activity tracking.
        """
        state = None
        try:
            call_key, fallback_key, alias, user_id, model = _stream_identity(request_data, user_api_key_dict)
            if call_key or fallback_key or alias or user_id:
                state = {'key': call_key, 'lookup_key': call_key or fallback_key,
                         'resolved_key': '', 'allow_fallback': not call_key,
                         'alias': alias, 'user_id': user_id, 'model': model,
                         'chars': 0, 'exact': 0, 'tokens': 0,
                         'decode_since': None, 'last_write': 0.0}
                if not state['key']:
                    # Every keyless stream gets its own in-memory state; only the
                    # DB lookup uses the shared fallback/actor identity.
                    state['key'] = 'stream:%s' % id(state)
                with _STREAMS_LOCK:
                    _STREAMS[state['key']] = state
        except Exception:
            state = None
        try:
            async for chunk in response:
                try:
                    _observe_stream_chunk(state, chunk)
                except Exception:
                    pass
                yield chunk
                try:
                    _flush_stream(state)
                except Exception:
                    pass
        finally:
            try:
                _flush_stream(state, force=True)
            except Exception:
                pass
            if state and state.get('key'):
                with _STREAMS_LOCK:
                    _STREAMS.pop(state['key'], None)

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
