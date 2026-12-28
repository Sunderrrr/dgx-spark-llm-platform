"""Tests of the LiteLLM in-flight activity callback (`litellm/litellm_inflight.py`).

This module runs INSIDE the proxy (mounted as `dgx_inflight`), but its
logic is critical: it is the only source naming a user while they generate.
Two properties to freeze, the first one non-negotiable:

  - a write error must NEVER surface: a request cannot fail because the
    activity tracking could not write;
  - an opened row is removed at the end, on success as on failure, else the
    panel would display ghost sessions indefinitely.
"""
import importlib.util
import os
import sqlite3
import tempfile
import time
import unittest
from unittest import mock

# The module lives in litellm/, next to the proxy config: it is mounted into
# the proxy as `dgx_inflight` — see docker-compose.yml.
import litellm_inflight


def _charge(db_path):
    """Reloads the module with a throwaway tracking file."""
    os.environ['DGX_INFLIGHT_DB'] = db_path
    importlib.reload(litellm_inflight)
    return litellm_inflight


def _kwargs(key='c1', alias='alice-1783330573', user_id='alice', model_name='auto-model'):
    return {'litellm_call_id': key, 'model': model_name,
            'litellm_params': {'metadata': {'litellm_call_id': key,
                                            'user_api_key_alias': alias,
                                            'user_api_key_user_id': user_id}}}


class InflightActivityTest(unittest.TestCase):

    def setUp(self):
        self.folder = tempfile.mkdtemp()
        self.path = os.path.join(self.folder, 'inflight.db')
        self.mod = _charge(self.path)

    def _rows(self):
        conn = sqlite3.connect(self.path)
        try:
            return conn.execute('SELECT request_key, alias, user_id, model FROM inflight').fetchall()
        finally:
            conn.close()

    def test_request_opened_then_closed(self):
        self.assertEqual(self.mod._record(_kwargs()), 1)
        self.assertEqual(self._rows(), [('c1', 'alice-1783330573', 'alice', 'auto-model')])
        self.assertEqual(self.mod._remove(_kwargs()), 1)
        self.assertEqual(self._rows(), [])

    def test_two_concurrent_requests_independent(self):
        """4 sessions on this engine: removing one must not touch the other."""
        self.mod._record(_kwargs('c1', 'alice-1', 'alice'))
        self.mod._record(_kwargs('c2', 'bob-1', 'bob'))
        self.mod._remove(_kwargs('c1', 'alice-1', 'alice'))
        self.assertEqual([l[0] for l in self._rows()], ['c2'])

    def test_stale_row_swept(self):
        """A client killed mid-flight triggers neither success nor failure."""
        self.mod._record(_kwargs('vieux'))
        conn = sqlite3.connect(self.path)
        conn.execute('UPDATE inflight SET started_at=?', (time.time() - 99999,))
        conn.commit()
        conn.close()
        self.mod._record(_kwargs('recent'))
        self.assertEqual([l[0] for l in self._rows()], ['recent'])

    def test_no_identifier_no_write(self):
        self.assertEqual(self.mod._record({'litellm_params': {}}), 0)
        self.assertEqual(self.mod._remove({'litellm_params': {}}), 0)

    def test_unreadable_db_does_not_fail_request(self):
        """First rule: activity tracking is never fatal."""
        with mock.patch.object(self.mod, '_open', side_effect=RuntimeError('disque plein')):
            with self.assertRaises(RuntimeError):
                self.mod._record(_kwargs())
            # The hooks, for their part, swallow the error: this is what protects the request.
            hooks = self.mod.InflightActivity()
            import asyncio
            asyncio.run(hooks.async_log_pre_api_call('m', [], _kwargs()))
            asyncio.run(hooks.async_log_success_event(_kwargs(), None, None, None))
            asyncio.run(hooks.async_log_failure_event(_kwargs(), None, None, None))

    def test_hooks_write_and_remove(self):
        import asyncio
        hooks = self.mod.InflightActivity()
        asyncio.run(hooks.async_log_pre_api_call('auto-model', [], _kwargs()))
        self.assertEqual(len(self._rows()), 1)
        asyncio.run(hooks.async_log_success_event(_kwargs(), None, None, None))
        self.assertEqual(self._rows(), [])

    def test_SYNC_hooks_write_and_remove(self):
        """These are the ones this LiteLLM version really calls.

        Regression of 2026-09-14: the class only implemented the async
        variants. Yet `async_log_pre_api_call` is declared by `CustomLogger`
        but never invoked by the proxy (checked in the installed package):
        the pre-call goes through `litellm.input_callback` and the success
        through `litellm.callbacks`, which call the SYNCHRONOUS methods.
        Observed in production: table created, table empty, no error —
        perfect silence. This test is the missing guard.
        """
        hooks = self.mod.InflightActivity()
        hooks.log_pre_api_call(model='auto-model', messages=[], kwargs=_kwargs())
        self.assertEqual(len(self._rows()), 1)

        # The failure removes too: a refused request must not leave a name
        # displayed as « en cours » until expiry.
        hooks.log_failure_event(kwargs=_kwargs())
        self.assertEqual(self._rows(), [])

        hooks.log_pre_api_call(model='auto-model', messages=[], kwargs=_kwargs())
        hooks.log_success_event(kwargs=_kwargs(), response_obj=None,
                                start_time=None, end_time=None)
        self.assertEqual(self._rows(), [])

    # ── Live decode progress (streaming iterator hook) ─────────────────────
    def _consume(self, hook, chunks, request_data=None):
        import asyncio
        from types import SimpleNamespace

        async def source():
            for chunk in chunks:
                yield chunk

        async def run():
            out = []
            async for chunk in hook.async_post_call_streaming_iterator_hook(
                user_api_key_dict=SimpleNamespace(key_alias='alice-1', user_id='alice'),
                response=source(),
                request_data=request_data or {'litellm_call_id': 'c1', 'model': 'qwen4-35b-a3b-q8'},
            ):
                out.append(chunk)
            return out

        return asyncio.run(run())

    def test_partial_progress_schema_gains_the_missing_column(self):
        conn = sqlite3.connect(self.path)
        conn.execute('CREATE TABLE inflight (request_key TEXT PRIMARY KEY, alias TEXT, '
                     'user_id TEXT, model TEXT, started_at REAL NOT NULL, '
                     'tokens INTEGER NOT NULL DEFAULT 0)')
        conn.commit()
        conn.close()
        self.mod._open().close()
        conn = sqlite3.connect(self.path)
        columns = {row[1] for row in conn.execute('PRAGMA table_info(inflight)')}
        conn.close()
        self.assertIn('decode_since', columns)

    def test_unparsable_sse_chunk_counts_its_raw_characters(self):
        partial = b'data: {"choices": [{"delta": {"content": "bonjour"'
        chars, completion = self.mod._chunk_stats(partial)
        self.assertEqual(chars, len(partial))
        self.assertEqual(completion, 0)
        # A DONE-only SSE frame is not content.
        self.assertEqual(self.mod._chunk_stats(b'data: [DONE]\n\n'), (0, 0))
        # A valid frame still uses the parsed delta, not the raw SSE wrapper.
        chars, _ = self.mod._chunk_stats(b'data: {"choices":[{"delta":{"content":"ok"}}]}\n\n')
        self.assertEqual(chars, 2)

    def test_stream_identity_mirrors_the_user_api_key_fallback(self):
        call_key, fallback_key, _, _, _ = self.mod._stream_identity({'metadata': {'user_api_key': 'keyhash'}}, None)
        self.assertEqual(call_key, '')
        self.assertEqual(fallback_key, 'keyhash')
        self.mod._record({
            'litellm_params': {'metadata': {
                'user_api_key': 'keyhash', 'user_api_key_alias': 'laptop-alice',
                'user_api_key_user_id': 'alice',
            }},
            'model': 'auto-model',
        })
        self._consume(self.mod.InflightActivity(),
                      [{'choices': [{'delta': {'content': 'abcd'}}]}],
                      {'metadata': {'user_api_key': 'keyhash'}, 'model': 'auto-model'})
        conn = sqlite3.connect(self.path)
        tokens = conn.execute("SELECT tokens FROM inflight WHERE request_key='keyhash'").fetchone()[0]
        conn.close()
        self.assertEqual(tokens, 1)

    def test_fallback_key_keeps_actor_fallback_for_call_id_keyed_rows(self):
        # Row opened with a call id (pre-call kwargs), stream only sees the
        # shared user_api_key: keyed lookup misses, actor fallback finds the
        # single open row.
        self.mod._record(_kwargs('c1', 'alice-1', 'alice'))
        self._consume(self.mod.InflightActivity(),
                      [{'choices': [{'delta': {'content': 'abcd'}}]}],
                      {'metadata': {'user_api_key': 'other-hash'}, 'model': 'auto-model'})
        conn = sqlite3.connect(self.path)
        tokens = conn.execute("SELECT tokens FROM inflight WHERE request_key='c1'").fetchone()[0]
        conn.close()
        self.assertEqual(tokens, 1)

    def test_call_id_keyed_rows_never_use_actor_fallback(self):
        # Concurrent rows for the actor: a late flush for a closed call id must
        # not touch the other row.
        self.mod._record(_kwargs('c1', 'alice-1', 'alice'))
        self.mod._record(_kwargs('c2', 'alice-1', 'alice'))
        self.mod._progress('c1', 'alice-1', 'alice', 77, 123.0, allow_fallback=False)
        conn = sqlite3.connect(self.path)
        tokens = conn.execute("SELECT tokens FROM inflight WHERE request_key='c2'").fetchone()[0]
        conn.close()
        self.assertEqual(tokens, 0)

    def test_json_delta_stats_reads_anthropic_style_top_level_delta(self):
        self.assertEqual(self.mod._json_delta_stats({
            'type': 'content_block_delta',
            'delta': {'type': 'text_delta', 'text': 'bonjour'},
        }), (7, 0))

    def test_old_table_gains_progress_columns(self):
        conn = sqlite3.connect(self.path)
        conn.execute('CREATE TABLE inflight (request_key TEXT PRIMARY KEY, alias TEXT, '
                     'user_id TEXT, model TEXT, started_at REAL NOT NULL)')
        conn.commit()
        conn.close()
        self.assertEqual(self.mod._record(_kwargs('c1')), 1)
        conn = sqlite3.connect(self.path)
        columns = {row[1] for row in conn.execute('PRAGMA table_info(inflight)')}
        conn.close()
        self.assertTrue({'tokens', 'decode_since'} <= columns)
        self.assertEqual(self._rows()[0][0], 'c1')

    def test_stream_hook_estimates_and_records_decoded_tokens(self):
        self.mod._record(_kwargs('c1', 'alice-1', 'alice', 'qwen4-35b-a3b-q8'))
        chunks = [
            {'choices': [{'delta': {'content': 'Bonjour '}}]},
            {'choices': [{'delta': {'content': 'le monde'}}]},
            {'choices': [{'delta': {}, 'finish_reason': 'stop'}], 'usage': {'completion_tokens': 5}},
        ]
        out = self._consume(self.mod.InflightActivity(), chunks)
        self.assertEqual(out, chunks, 'chunks are yielded unchanged')
        conn = sqlite3.connect(self.path)
        tokens, decode_since = conn.execute(
            "SELECT tokens, decode_since FROM inflight WHERE request_key='c1'").fetchone()
        conn.close()
        self.assertGreaterEqual(tokens, 5)
        self.assertIsNotNone(decode_since)
        self.assertEqual(self.mod._remove(_kwargs('c1', 'alice-1', 'alice')), 1)

    def test_stream_hook_reads_sse_bytes_and_usage(self):
        self.mod._record(_kwargs('c2', 'bob-1', 'bob', 'auto-model'))
        chunks = [
            b'data: {"choices":[{"delta":{"content":"hello"}}]}\n\n',
            b'data: {"choices":[{"delta":{"content":" world"}}]}\n\n',
            b'data: {"choices":[{"delta":{}}],"usage":{"completion_tokens":2}}\n\ndata: [DONE]\n\n',
        ]
        out = self._consume(self.mod.InflightActivity(), chunks,
                            {'litellm_call_id': 'c2', 'model': 'auto-model'})
        self.assertEqual(out, chunks)
        conn = sqlite3.connect(self.path)
        tokens, decode_since = conn.execute(
            "SELECT tokens, decode_since FROM inflight WHERE request_key='c2'").fetchone()
        conn.close()
        self.assertEqual(tokens, 3)  # 11 chars / 4 -> 3, beats usage 2
        self.assertIsNotNone(decode_since)

    def test_stream_hook_never_breaks_on_bad_chunk(self):
        class BadChunk:
            def model_dump(self, **kwargs):
                raise RuntimeError('boom')

        self.mod._record(_kwargs('c3', 'alice-1', 'alice'))
        chunks = [BadChunk(), {'choices': [{'delta': {'content': 'ok'}}]}]
        out = self._consume(self.mod.InflightActivity(), chunks,
                            {'litellm_call_id': 'c3', 'model': 'auto-model'})
        self.assertEqual(len(out), 2)
        self.assertIs(out[0], chunks[0])
        conn = sqlite3.connect(self.path)
        tokens = conn.execute("SELECT tokens FROM inflight WHERE request_key='c3'").fetchone()[0]
        conn.close()
        self.assertEqual(tokens, 1)

    def test_stream_hook_counts_object_reasoning_and_tool_calls(self):
        class ObjChunk:
            def model_dump(self, **kwargs):
                return {'choices': [{'delta': {
                    'reasoning_content': 'think ',
                    'tool_calls': [{'function': {'arguments': '{\"a\": 1}'}}],
                }}]}

        self.mod._record(_kwargs('c4', 'alice-1', 'alice', 'auto-model'))
        out = self._consume(self.mod.InflightActivity(), [ObjChunk()],
                            {'litellm_call_id': 'c4', 'model': 'auto-model'})
        self.assertEqual(len(out), 1)
        conn = sqlite3.connect(self.path)
        tokens, decode_since = conn.execute(
            "SELECT tokens, decode_since FROM inflight WHERE request_key='c4'").fetchone()
        conn.close()
        # 'think ' (6) + '{"a": 1}' (8) = 14 chars -> ceil(14/4) = 4 tokens.
        self.assertEqual(tokens, 4)
        self.assertIsNotNone(decode_since)

    def test_stream_hook_counts_real_attribute_objects(self):
        from types import SimpleNamespace

        chunk = SimpleNamespace(choices=[SimpleNamespace(
            delta=SimpleNamespace(content='Bonjour', reasoning_content=None, tool_calls=None)
        )])
        self.mod._record(_kwargs('c5', 'alice-1', 'alice', 'auto-model'))
        self._consume(self.mod.InflightActivity(), [chunk],
                      {'litellm_call_id': 'c5', 'model': 'auto-model'})
        conn = sqlite3.connect(self.path)
        tokens = conn.execute("SELECT tokens FROM inflight WHERE request_key='c5'").fetchone()[0]
        conn.close()
        self.assertEqual(tokens, 2)  # 7 chars / 4 -> ceil 2

    def test_stream_hook_counts_list_content_with_other_fields(self):
        from types import SimpleNamespace

        chunk = SimpleNamespace(choices=[SimpleNamespace(
            delta=SimpleNamespace(
                content=[{'type': 'text', 'text': 'hello'}, SimpleNamespace(text=' world')],
                reasoning_content='think ',
                tool_calls=None,
            )
        )])
        self.mod._record(_kwargs('c6', 'alice-1', 'alice', 'auto-model'))
        self._consume(self.mod.InflightActivity(), [chunk],
                      {'litellm_call_id': 'c6', 'model': 'auto-model'})
        conn = sqlite3.connect(self.path)
        tokens = conn.execute("SELECT tokens FROM inflight WHERE request_key='c6'").fetchone()[0]
        conn.close()
        # 'think ' (6) + 'hello' (5) + ' world' (6) = 17 chars -> ceil(17/4) = 5.
        self.assertEqual(tokens, 5)

    def test_progress_falls_back_to_the_newest_row_of_the_actor_only_when_keyless(self):
        self.mod._record(_kwargs('c1', 'alice-1', 'alice'))
        # A real key that matches no row (e.g. already closed) must not touch
        # another concurrent request of the same actor.
        self.mod._progress('unknown-key', 'alice-1', 'alice', 99, 111.0)
        conn = sqlite3.connect(self.path)
        tokens, decode_since = conn.execute(
            "SELECT tokens, decode_since FROM inflight WHERE request_key='c1'").fetchone()
        conn.close()
        self.assertEqual(tokens, 0)
        self.assertIsNone(decode_since)
        # A keyless stream (empty key) uses the newest row of the actor.
        self.mod._progress('', 'alice-1', 'alice', 42, 123.0)
        conn = sqlite3.connect(self.path)
        tokens, decode_since = conn.execute(
            "SELECT tokens, decode_since FROM inflight WHERE request_key='c1'").fetchone()
        conn.close()
        self.assertEqual(tokens, 42)
        self.assertEqual(decode_since, 123.0)

    def test_forced_flush_never_uses_actor_fallback_on_another_row(self):
        # Simulates: a fallback-keyed stream's own row was already removed by
        # the closing hook; one concurrent row remains for the same actor.
        self.mod._record(_kwargs('other', 'alice-1', 'alice'))
        state = {'key': 'stream:test', 'lookup_key': 'fallback-hash', 'resolved_key': '',
                 'allow_fallback': True,
                 'alias': 'alice-1', 'user_id': 'alice', 'model': 'auto-model',
                 'chars': 16, 'exact': 0, 'tokens': 4,
                 'decode_since': 123.0, 'last_write': 0.0}
        with self.mod._STREAMS_LOCK:
            self.mod._STREAMS[state['key']] = state
        try:
            self.mod._flush_stream(state, force=True)
        finally:
            with self.mod._STREAMS_LOCK:
                self.mod._STREAMS.pop(state['key'], None)
        conn = sqlite3.connect(self.path)
        tokens, decode_since = conn.execute(
            "SELECT tokens, decode_since FROM inflight WHERE request_key='other'").fetchone()
        conn.close()
        self.assertEqual(tokens, 0)
        self.assertIsNone(decode_since)

    def test_fallback_resolved_row_gets_the_forced_final_flush(self):
        self.mod._record(_kwargs('c1', 'alice-1', 'alice'))
        state = {'key': 'stream:test', 'lookup_key': 'fallback-hash', 'resolved_key': '',
                 'allow_fallback': True, 'alias': 'alice-1', 'user_id': 'alice',
                 'model': 'auto-model', 'chars': 16, 'exact': 0, 'tokens': 4,
                 'decode_since': 123.0, 'last_write': 0.0}
        with self.mod._STREAMS_LOCK:
            self.mod._STREAMS[state['key']] = state
        try:
            self.mod._flush_stream(state, force=False)
            self.assertEqual(state['resolved_key'], 'c1')
            state['tokens'] = 9
            self.mod._flush_stream(state, force=True)
        finally:
            with self.mod._STREAMS_LOCK:
                self.mod._STREAMS.pop(state['key'], None)
        conn = sqlite3.connect(self.path)
        tokens = conn.execute("SELECT tokens FROM inflight WHERE request_key='c1'").fetchone()[0]
        conn.close()
        self.assertEqual(tokens, 9, 'forced flush targets the resolved row key')

    def test_keyless_concurrent_streams_keep_separate_state(self):
        import asyncio
        from types import SimpleNamespace

        self.mod._record(_kwargs('c1', 'alice-1', 'alice'))
        self.mod._record(_kwargs('c2', 'alice-1', 'alice'))
        gate = asyncio.Event()

        async def source(tag):
            await gate.wait()
            yield {'choices': [{'delta': {'content': tag * 4}}]}

        async def consume(tag):
            hook = self.mod.InflightActivity()
            out = []
            async for chunk in hook.async_post_call_streaming_iterator_hook(
                user_api_key_dict=SimpleNamespace(key_alias='alice-1', user_id='alice'),
                response=source(tag),
                request_data={'model': 'auto-model'},    # no litellm_call_id
            ):
                out.append(chunk)
            return out

        async def run():
            tasks = [asyncio.create_task(consume('a')), asyncio.create_task(consume('b'))]
            for _ in range(50):
                await asyncio.sleep(0.01)
                with self.mod._STREAMS_LOCK:
                    if len(self.mod._STREAMS) == 2:
                        break
            with self.mod._STREAMS_LOCK:
                self.assertEqual(len(self.mod._STREAMS), 2, 'keyless streams need distinct state entries')
            gate.set()
            out = await asyncio.gather(*tasks)
            self.assertEqual(len(out), 2)
            with self.mod._STREAMS_LOCK:
                self.assertEqual(self.mod._STREAMS, {})
            # With two concurrent rows for the actor, the keyless fallback must
            # not pick one and corrupt it.
            conn = sqlite3.connect(self.path)
            progress = conn.execute("SELECT tokens FROM inflight ORDER BY request_key").fetchall()
            conn.close()
            self.assertEqual(progress, [(0,), (0,)])

        asyncio.run(run())

    def test_stream_hook_ignores_unrecorded_request(self):
        chunks = [{'choices': [{'delta': {'content': 'x'}}]}]
        out = self._consume(self.mod.InflightActivity(), chunks,
                            {'litellm_call_id': 'never-opened', 'model': 'auto-model'})
        self.assertEqual(out, chunks)
        self.assertEqual(self._rows(), [])

    def test_sync_hooks_not_fatal(self):
        """Same guarantee as for the async one: never a raised exception."""
        hooks = self.mod.InflightActivity()
        with mock.patch.object(self.mod, '_open', side_effect=RuntimeError('disque plein')):
            hooks.log_pre_api_call(model='m', messages=[], kwargs=_kwargs())
            hooks.log_success_event(kwargs=_kwargs())
            hooks.log_failure_event(kwargs=_kwargs())


class SystemNormalisationTest(unittest.TestCase):
    """`system` must be ONE message, first — llama.cpp's template refuses the rest."""

    def setUp(self):
        import importlib.util, pathlib
        here = pathlib.Path(__file__).with_name("litellm_inflight.py")
        spec = importlib.util.spec_from_file_location("inflight_under_test", here)
        self.mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.mod)

    def test_a_late_system_message_is_moved_first(self):
        msgs = [{"role": "user", "content": "salut"}, {"role": "system", "content": "réponds en français"}]
        out = self.mod._normalise_system(msgs)
        self.assertEqual([m["role"] for m in out], ["system", "user"])
        self.assertIn("français", out[0]["content"])

    def test_two_system_messages_are_merged(self):
        msgs = [{"role": "system", "content": "A"}, {"role": "user", "content": "q"}, {"role": "system", "content": "B"}]
        out = self.mod._normalise_system(msgs)
        self.assertEqual(len([m for m in out if m["role"] == "system"]), 1)
        self.assertIn("A", out[0]["content"])
        self.assertIn("B", out[0]["content"])

    def test_a_correct_request_is_left_alone(self):
        msgs = [{"role": "system", "content": "A"}, {"role": "user", "content": "q"}]
        self.assertIs(self.mod._normalise_system(msgs), msgs)


if __name__ == '__main__':
    unittest.main()
