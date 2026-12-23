"use client";

// A short crossfade/slide between two labels sharing one slot.
//
// Used by the thinking indicator (verb rotation) and the reasoning header
// (running duration → finished thought). The outgoing label stays mounted,
// stacked in the same CSS grid cell as the incoming one, while both animate:
// the box keeps its height and never pushes what follows. `prefers-reduced-
// motion` swaps the text instantly (the state helper skips the outgoing layer;
// the CSS also disables the animations as a safety net).
//
// `swapKey` separates "the phrase changed" (animate) from "a number ticked in
// the same phrase" (update in place): the reasoning timer increments every
// second, and only the thinking → finished transition should animate.

import { useEffect, useRef, useState, type ReactNode } from "react";
import { Text } from "@astryxdesign/core/Text";
import {
  LABEL_SWAP_MS,
  advanceLabelSwap,
  initialLabelSwap,
  retireLabelSwap,
  type LabelSwapState,
} from "@/lib/feedback-state";

export type SwapLabelProps = {
  text: string;
  /** A change of this key starts a swap; defaults to the text itself. */
  swapKey?: string | number;
  /** Invisible text that reserves the slot's width (e.g. the longest verb). */
  sizer?: string;
  /** Custom rendering for one label (the per-letter wave); defaults to text. */
  render?: (text: string) => ReactNode;
  hasTabularNumbers?: boolean;
  className?: string;
};

function prefersReducedMotion(): boolean {
  return (
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
}

export function SwapLabel({
  text,
  swapKey = text,
  sizer,
  render,
  hasTabularNumbers,
  className,
}: SwapLabelProps) {
  const [state, setState] = useState<LabelSwapState>(() => initialLabelSwap(text));
  const keyRef = useRef(swapKey);

  useEffect(() => {
    if (keyRef.current === swapKey) {
      // Same phrase, text updated in place (timer ticks, language change).
      setState((prev) => advanceLabelSwap(prev, text, false));
      return;
    }
    keyRef.current = swapKey;
    setState((prev) => advanceLabelSwap(prev, text, !prefersReducedMotion()));
  }, [swapKey, text]);

  // Keep the outgoing layer for the length of the animation, then drop it.
  // A newer swap changes `swapId`, which cancels this timer.
  useEffect(() => {
    if (state.previous === null) return;
    const swapId = state.swapId;
    const id = setTimeout(() => {
      setState((prev) => retireLabelSwap(prev, swapId));
    }, LABEL_SWAP_MS);
    return () => clearTimeout(id);
  }, [state.previous, state.swapId]);

  const swapping = state.previous !== null;
  return (
    <Text as="span" type="inherit" className={className ? `uif-label-swap ${className}` : "uif-label-swap"}>
      {sizer ? (
        <Text
          type="supporting"
          color="secondary"
          className="uif-label-swap-sizer"
          hasTabularNumbers={hasTabularNumbers}
          aria-hidden="true"
        >
          {render ? render(sizer) : sizer}
        </Text>
      ) : null}
      {state.previous !== null ? (
        <Text
          key={`out-${state.swapId}`}
          type="supporting"
          color="secondary"
          className="uif-label-swap-layer uif-label-swap-leaving"
          hasTabularNumbers={hasTabularNumbers}
          aria-hidden="true"
        >
          {render ? render(state.previous) : state.previous}
        </Text>
      ) : null}
      <Text
        key={`in-${state.swapId}`}
        type="supporting"
        color="secondary"
        className={`uif-label-swap-layer${swapping ? " uif-label-swap-current" : ""}`}
        hasTabularNumbers={hasTabularNumbers}
      >
        {render ? render(state.current) : state.current}
      </Text>
    </Text>
  );
}
