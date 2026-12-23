/* Unit tests for the CopyButton feedback state machine (lib/copy-feedback.ts). `npm test`. */
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  COPY_FEEDBACK_MS,
  INITIAL_COPY_FEEDBACK,
  copyButtonAccessibleName,
  isCopyFeedbackActive,
  reduceCopyFeedback,
  type CopyFeedbackState,
} from "../lib/copy-feedback.ts";

test("a copy shows its check on success and clears after the feedback window", () => {
  let state: CopyFeedbackState = INITIAL_COPY_FEEDBACK;
  assert.equal(isCopyFeedbackActive(state), false);

  state = reduceCopyFeedback(state, { type: "start", requestId: 1 });
  assert.equal(isCopyFeedbackActive(state), false, "pending write does not flip the icon yet");

  state = reduceCopyFeedback(state, { type: "succeeded", requestId: 1 });
  assert.equal(isCopyFeedbackActive(state), true);
  assert.equal(COPY_FEEDBACK_MS, 1400);

  state = reduceCopyFeedback(state, { type: "expired", requestId: 1 });
  assert.equal(isCopyFeedbackActive(state), false);
});

test("a second click restarts the confirmation without an early reset from the first timer", () => {
  let state = reduceCopyFeedback(INITIAL_COPY_FEEDBACK, { type: "start", requestId: 1 });
  state = reduceCopyFeedback(state, { type: "succeeded", requestId: 1 });

  // Re-copy while the check is showing: keep it on screen until the new write settles.
  state = reduceCopyFeedback(state, { type: "start", requestId: 2 });
  assert.equal(isCopyFeedbackActive(state), true);
  state = reduceCopyFeedback(state, { type: "succeeded", requestId: 2 });

  // The first copy's expiry timer is stale now.
  state = reduceCopyFeedback(state, { type: "expired", requestId: 1 });
  assert.equal(isCopyFeedbackActive(state), true);
  state = reduceCopyFeedback(state, { type: "expired", requestId: 2 });
  assert.equal(isCopyFeedbackActive(state), false);
});

test("answers from an older request are ignored", () => {
  let state = reduceCopyFeedback(INITIAL_COPY_FEEDBACK, { type: "start", requestId: 1 });
  state = reduceCopyFeedback(state, { type: "start", requestId: 2 });
  state = reduceCopyFeedback(state, { type: "succeeded", requestId: 1 });
  assert.equal(isCopyFeedbackActive(state), false);
  state = reduceCopyFeedback(state, { type: "succeeded", requestId: 2 });
  assert.equal(isCopyFeedbackActive(state), true);
  // A stale failure must not remove the newer confirmation either.
  state = reduceCopyFeedback(state, { type: "failed", requestId: 1 });
  assert.equal(isCopyFeedbackActive(state), true);
});

test("a failure clears the check and a stale expiry cannot revive it", () => {
  let state = reduceCopyFeedback(INITIAL_COPY_FEEDBACK, { type: "start", requestId: 1 });
  state = reduceCopyFeedback(state, { type: "succeeded", requestId: 1 });
  state = reduceCopyFeedback(state, { type: "failed", requestId: 1 });
  assert.equal(isCopyFeedbackActive(state), false);
  state = reduceCopyFeedback(state, { type: "expired", requestId: 1 });
  assert.equal(isCopyFeedbackActive(state), false);
});

test("a copy button with visible text keeps its accessible name while copied", () => {
  const base = { restLabel: "Copier", doneLabel: "Copié" };
  // showIcon button: the text stays « Copier » on screen, so the accessible
  // name must stay « Copier » too (WCAG 2.5.3); the live region announces.
  assert.equal(copyButtonAccessibleName({ ...base, keepsVisibleLabel: true, copied: false }), "Copier");
  assert.equal(copyButtonAccessibleName({ ...base, keepsVisibleLabel: true, copied: true }), "Copier");
  // Icon-only and text-only controls show no conflicting word: they expose
  // « Copié » while the check is up.
  assert.equal(copyButtonAccessibleName({ ...base, keepsVisibleLabel: false, copied: false }), "Copier");
  assert.equal(copyButtonAccessibleName({ ...base, keepsVisibleLabel: false, copied: true }), "Copié");
});
