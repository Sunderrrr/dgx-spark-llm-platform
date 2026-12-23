/* Copy feedback — the pure state machine behind CopyButton.
 *
 * A copy button briefly shows its check (COPY_FEEDBACK_MS) after a successful
 * write and then returns to its copy icon. `copyText` is asynchronous, so a
 * second click can land before the first write resolves: every click gets a
 * request id, and answers or timers from an older request are ignored. That
 * keeps a slow first write from clearing the feedback of a newer one.
 *
 * No React and no DOM here: the reducer is unit-tested by `npm test`. */

/** How long the copy → check confirmation stays on screen. */
export const COPY_FEEDBACK_MS = 1400;

export type CopyFeedbackStatus = "idle" | "copied";

export type CopyFeedbackState = {
  status: CopyFeedbackStatus;
  /** Id of the latest click; older answers/timers must not touch the state. */
  requestId: number;
};

export const INITIAL_COPY_FEEDBACK: CopyFeedbackState = { status: "idle", requestId: 0 };

export type CopyFeedbackEvent =
  | { type: "start"; requestId: number }
  | { type: "succeeded"; requestId: number }
  | { type: "failed"; requestId: number }
  | { type: "expired"; requestId: number };

/** Apply one event to the feedback state.
 *
 *  - `start` only records the newest request, so a second click during the
 *    check does not flash the icon back to "copy" while the write is pending.
 *  - `succeeded` / `failed` / `expired` apply only when they belong to the
 *    latest request.
 */
export function reduceCopyFeedback(state: CopyFeedbackState, event: CopyFeedbackEvent): CopyFeedbackState {
  switch (event.type) {
    case "start":
      return { ...state, requestId: event.requestId };
    case "succeeded":
      if (event.requestId !== state.requestId) return state;
      return { status: "copied", requestId: state.requestId };
    case "failed":
      if (event.requestId !== state.requestId) return state;
      return { status: "idle", requestId: state.requestId };
    case "expired":
      if (event.requestId !== state.requestId || state.status !== "copied") return state;
      return { status: "idle", requestId: state.requestId };
    default:
      return state;
  }
}

export function isCopyFeedbackActive(state: CopyFeedbackState): boolean {
  return state.status === "copied";
}
