/* Unit tests for the UI feedback state helpers (lib/feedback-state.ts). `npm test`. */
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  LABEL_SWAP_MS,
  THINKING_VERBS,
  advanceLabelSwap,
  initialLabelSwap,
  longestLabel,
  nextThinkingVerb,
  reasoningHeaderLabel,
  reasoningHeaderPhase,
  reasoningSeconds,
  retireLabelSwap,
  shouldPulseBadge,
} from "../lib/feedback-state.ts";

test("thinking verbs rotate without repeating the current one", () => {
  for (const verb of THINKING_VERBS) {
    for (const r of [0, 0.25, 0.5, 0.75, 0.999]) {
      const next = nextThinkingVerb(verb, () => r);
      assert.notEqual(next, verb);
      assert.ok(THINKING_VERBS.includes(next as (typeof THINKING_VERBS)[number]));
    }
  }
  // The draw is clamped to the candidate list (never undefined).
  assert.equal(nextThinkingVerb("Réflexion", () => 0), "Cogitation");
});

test("the sizer is the longest translated verb", () => {
  assert.equal(longestLabel(["Réflexion", "Tergiversation", "Mijotage"]), "Tergiversation");
  assert.equal(longestLabel(["Thinking", "Percolating", "Musing"]), "Percolating");
  assert.equal(longestLabel([]), "");
});

test("reasoning seconds appear from one second on and round to whole seconds", () => {
  assert.equal(reasoningSeconds(0), null);
  assert.equal(reasoningSeconds(999), null);
  assert.equal(reasoningSeconds(1000), 1);
  assert.equal(reasoningSeconds(1499), 1);
  assert.equal(reasoningSeconds(1500), 2);
  assert.equal(reasoningSeconds(61000), 61);
});

test("the reasoning header moves from thinking to a finished duration", () => {
  const fr = (msgid: string) => msgid;
  const en = (msgid: string) =>
    ({
      "Réflexion en cours…": "Thinking…",
      "A réfléchi {n} s": "Thought for {n} s",
      "Réflexion terminée": "Thought",
      "Réflexion": "Thinking",
    })[msgid] ?? msgid;

  assert.equal(reasoningHeaderLabel(true, null, fr), "Réflexion en cours…");
  assert.equal(reasoningHeaderLabel(true, 12, fr), "Réflexion en cours… 12 s");
  assert.equal(reasoningHeaderLabel(false, 12, fr), "A réfléchi 12 s");
  // Unknown duration (a reloaded conversation saved before reasoningMs):
  // finished wording, never the running « Thinking ».
  assert.equal(reasoningHeaderLabel(false, null, fr), "Réflexion terminée");
  assert.equal(reasoningHeaderLabel(true, 12, en), "Thinking… 12 s");
  assert.equal(reasoningHeaderLabel(false, 12, en), "Thought for 12 s");
  assert.equal(reasoningHeaderLabel(false, null, en), "Thought");

  // The phase drives the swap; ticking seconds or a known/unknown duration
  // never changes it.
  assert.equal(reasoningHeaderPhase(true), "streaming");
  assert.equal(reasoningHeaderPhase(false), "done");
});

test("a count badge pulses only when its counter rises, never on the baseline", () => {
  assert.equal(shouldPulseBadge(null, 3), false, "initial state");
  assert.equal(shouldPulseBadge(null, 0), false);
  assert.equal(shouldPulseBadge(0, 1), true, "0 → 1");
  assert.equal(shouldPulseBadge(0, 2), true, "0 → 2");
  assert.equal(shouldPulseBadge(2, 3), true, "increase");
  assert.equal(shouldPulseBadge(2, 2), false, "unchanged poll");
  assert.equal(shouldPulseBadge(3, 2), false, "decrease");
  assert.equal(shouldPulseBadge(3, 0), false);
  assert.equal(shouldPulseBadge(0, 0), false);
});

test("label swaps keep the previous label only for the outgoing layer", () => {
  let state = initialLabelSwap("Réflexion");
  // Same text or same phase: update in place, no outgoing layer.
  assert.equal(advanceLabelSwap(state, "Réflexion", true), state);
  state = advanceLabelSwap(state, "Réflexion 2 s", false);
  assert.deepEqual(state, { current: "Réflexion 2 s", previous: null, swapId: 0 });

  // A phase change animates: previous is kept for the crossfade.
  state = advanceLabelSwap(state, "A réfléchi 2 s", true);
  assert.deepEqual(state, { current: "A réfléchi 2 s", previous: "Réflexion 2 s", swapId: 1 });
  assert.equal(LABEL_SWAP_MS, 220);

  // A stale timer from an older swap cannot clear the newer outgoing layer.
  let rapid = advanceLabelSwap(state, "A réfléchi 3 s", true);
  assert.deepEqual(rapid, { current: "A réfléchi 3 s", previous: "A réfléchi 2 s", swapId: 2 });
  assert.equal(retireLabelSwap(rapid, 1), rapid);
  rapid = retireLabelSwap(rapid, 2);
  assert.deepEqual(rapid, { current: "A réfléchi 3 s", previous: null, swapId: 2 });
  assert.equal(retireLabelSwap(rapid, 2), rapid);
});
