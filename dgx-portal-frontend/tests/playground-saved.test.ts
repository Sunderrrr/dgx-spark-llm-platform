/* Unit tests for the saved playground message round trip
 * (lib/playground-saved.ts): a reloaded conversation must give back the
 * timestamp and reasoning duration it was saved with, while rows written
 * before those fields existed still load. `npm test`. */
import { test } from "node:test";
import assert from "node:assert/strict";
import { FILE_EDITS_SAVE_BUDGET, forSave, fromSaved, recentFileEdits } from "../lib/playground-saved.ts";

const TS = 1_766_000_000_000;

test("a saved message brings its timestamp and reasoning duration back", () => {
  const msg = fromSaved({
    role: "assistant",
    content: "answer",
    hidden: true,
    isError: true,
    truncated: true,
    pending: true,
    reasoning: "thought",
    reasoningMs: 4200,
    ts: TS,
    images: ["data:image/png;base64,AA=="],
    fileEdits: [{ name: "a.py", content: "x" }],
  });
  assert.equal(msg.role, "assistant");
  assert.equal(msg.content, "answer");
  assert.equal(msg.hidden, true);
  assert.equal(msg.isError, true);
  assert.equal(msg.truncated, true);
  assert.equal(msg.pending, true);
  assert.equal(msg.reasoning, "thought");
  assert.equal(msg.reasoningMs, 4200);
  assert.equal(msg.ts, TS);
  assert.deepEqual(msg.images, ["data:image/png;base64,AA=="]);
  assert.deepEqual(msg.fileEdits, [{ name: "a.py", content: "x" }]);
});

test("rows saved before ts/reasoningMs existed still load without them", () => {
  const old = fromSaved({ role: "user", content: "old question" });
  assert.equal(old.role, "user");
  assert.equal(old.content, "old question");
  assert.equal("reasoningMs" in old, false);
  assert.equal("ts" in old, false);
});

test("forSave keeps ts and reasoningMs, and leaves the live token stats out", () => {
  const saved = forSave([
    { role: "user", content: "q", ts: TS },
    { role: "assistant", content: "a", reasoning: "r", reasoningMs: 4200, ts: TS + 500, tokens: 12 },
  ]);
  assert.equal(saved[0].ts, TS);
  assert.equal(saved[1].reasoningMs, 4200);
  assert.equal(saved[1].ts, TS + 500);
  // tokens/tok/s/TTFT stay live-only for now: a reloaded footer has Copy and
  // Regenerate, without the stats line.
  assert.equal("tokens" in saved[1], false);
});

test("forSave then fromSaved round-trips the reload metadata", () => {
  const back = fromSaved(
    forSave([{ role: "assistant", content: "a", reasoning: "r", reasoningMs: 4200, ts: TS }])[0],
  );
  assert.equal(back.reasoning, "r");
  assert.equal(back.reasoningMs, 4200);
  assert.equal(back.ts, TS);
});

test("forSave preserves edited files across the round trip", () => {
  const edits = [{ name: "a.py", content: "print('v2')" }];
  const saved = forSave([{ role: "assistant", content: "a", fileEdits: edits }]);
  assert.deepEqual(saved[0].fileEdits, edits);
  assert.deepEqual(fromSaved(saved[0]).fileEdits, edits);
});

test("forSave bounds saved file edits, keeping the most recent files", () => {
  const big = "x".repeat(FILE_EDITS_SAVE_BUDGET - 100);
  const messages = [
    { role: "assistant" as const, content: "old", fileEdits: [{ name: "old.py", content: "y".repeat(FILE_EDITS_SAVE_BUDGET) }] },
    { role: "assistant" as const, content: "new", fileEdits: [{ name: "new.py", content: big }] },
  ];
  const saved = forSave(messages);
  assert.equal(saved[0].fileEdits, undefined);
  assert.deepEqual(saved[1].fileEdits, [{ name: "new.py", content: big }]);
  const total = saved.reduce(
    (n, m) => n + (m.fileEdits ?? []).reduce((k, e) => k + e.name.length + e.content.length, 0),
    0,
  );
  assert.ok(total <= FILE_EDITS_SAVE_BUDGET);
});

test("recentFileEdits keeps the newest files within a tight budget", () => {
  const msgs = recentFileEdits(
    [{ fileEdits: [{ name: "a", content: "12345" }, { name: "b", content: "6789" }] }],
    8,
  );
  // "b" costs 5, "a" costs 6; only the newest fits.
  assert.deepEqual(msgs[0].fileEdits, [{ name: "b", content: "6789" }]);
});
