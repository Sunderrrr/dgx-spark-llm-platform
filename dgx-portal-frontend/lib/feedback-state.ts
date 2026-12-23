/* Pure state helpers for the interface's feedback and "working" states.
 *
 * Kept free of React and the DOM so the transitions can be unit-tested with
 * `npm test`: the thinking verb rotation, the reasoning header phrase, the
 * label-swap bookkeeping and the sidebar count badges. Copy feedback has its
 * own module (`copy-feedback.ts`). */

// ── Thinking indicator ──────────────────────────────────────────────────────

// Rotates through the same kind of whimsical status verbs Claude Code shows
// while it works, so an empty streaming bubble doesn't read as broken.
export const THINKING_VERBS = [
  "Réflexion",
  "Cogitation",
  "Rumination",
  "Gamberge",
  "Mijotage",
  "Élucubration",
  "Ébullition",
  "Méditation",
  "Tergiversation",
  "Concoction",
] as const;

// Each word stays on screen 10-15s (randomized so a long chat with several
// concurrent thinking bubbles doesn't visibly sync up) before rotating.
export const THINKING_WORD_MIN_MS = 10000;
export const THINKING_WORD_MAX_MS = 15000;

/** Next verb, never the same one twice in a row. `random` is injectable so a
 *  test can pin the draw. */
export function nextThinkingVerb(previous: string, random: () => number = Math.random): string {
  const options = THINKING_VERBS.filter((verb) => verb !== previous);
  const index = Math.min(options.length - 1, Math.max(0, Math.floor(random() * options.length)));
  return options[index] ?? previous;
}

/** Longest of a set of labels, in character count. ThinkingIndicator uses it
 *  as an invisible sizer so a rotating verb never changes the indicator's
 *  width. */
export function longestLabel(labels: readonly string[]): string {
  return labels.reduce((longest, label) => (label.length > longest.length ? label : longest), "");
}

// ── Reasoning header ────────────────────────────────────────────────────────

/** Whole seconds shown in the reasoning header; null below one second (the
 *  duration is not meaningful yet). */
export function reasoningSeconds(durationMs: number): number | null {
  return durationMs >= 1000 ? Math.round(durationMs / 1000) : null;
}

/** The label of the reasoning header, in the active language. `t` is the
 *  translator from `lib/i18n`: the French msgids are the keys.
 *
 *  A finished block whose duration is unknown — every conversation saved
 *  before `reasoningMs` was persisted, and a thought shorter than one second —
 *  reads « Réflexion terminée » / « Thought », never « Thinking »: the block
 *  is over, so the running wording would be a lie. The duration replaces it
 *  as soon as it is known. */
export function reasoningHeaderLabel(
  streaming: boolean,
  seconds: number | null,
  t: (fr: string) => string,
): string {
  if (streaming) return t("Réflexion en cours…") + (seconds === null ? "" : ` ${seconds} s`);
  if (seconds === null) return t("Réflexion terminée");
  return t("A réfléchi {n} s").replace("{n}", String(seconds));
}

/** The part of the header that changes the PHRASE — not the ticking seconds.
 *  A change of this phase starts the label swap; a new second while thinking
 *  only updates the text in place. Once the block is over it is `done`,
 *  whether its final duration is known or not. */
export type ReasoningPhase = "streaming" | "done";

export function reasoningHeaderPhase(streaming: boolean): ReasoningPhase {
  return streaming ? "streaming" : "done";
}

// ── Sidebar count badges ────────────────────────────────────────────────────

/** Whether a count badge should pop for a transition `previous → next`.
 *
 *  `previous` is null until the first baseline has been observed (mount or
 *  initial fetch): that state never animates, so a page that opens with a
 *  count already set does not flash. Only a rising count pops; an unchanged
 *  poll or a count dropping to zero stays still. */
export function shouldPulseBadge(previous: number | null, next: number): boolean {
  return previous !== null && next > previous && next > 0;
}

// ── Label swap ──────────────────────────────────────────────────────────────

/** How long the outgoing label stays mounted after a swap. The CSS animation
 *  runs for `--duration-fast` (175 ms); the tail keeps the layer from being
 *  removed mid-fade. */
export const LABEL_SWAP_MS = 220;

export type LabelSwapState = {
  current: string;
  /** Outgoing label while the crossfade runs; null when nothing is leaving. */
  previous: string | null;
  /** Increments on every animated swap; stale retire timers compare it. */
  swapId: number;
};

export function initialLabelSwap(text: string): LabelSwapState {
  return { current: text, previous: null, swapId: 0 };
}

/** Apply a new text.
 *
 *  - `animate`: the previous text stays as the outgoing layer for one swap.
 *  - no animation (same phase, or prefers-reduced-motion): the text updates
 *    in place; an outgoing layer already mounted is left to its own timer.
 */
export function advanceLabelSwap(state: LabelSwapState, next: string, animate: boolean): LabelSwapState {
  if (state.current === next) return state;
  if (!animate) return { ...state, current: next };
  return { current: next, previous: state.current, swapId: state.swapId + 1 };
}

/** Drop the outgoing layer once its animation is over. A stale timer — a
 *  newer swap has started in the meantime — is ignored. */
export function retireLabelSwap(state: LabelSwapState, swapId: number): LabelSwapState {
  if (state.swapId !== swapId || state.previous === null) return state;
  return { ...state, previous: null };
}
