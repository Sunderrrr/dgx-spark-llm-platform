"use client";

// Count-badge pulse bookkeeping for the sidebar (pending requests, unread
// notifications).
//
// The hook returns a token that increments each time the counter RISES above
// the last observed value (0 → n, or n → n+1); rendering the badge with that
// token as its React `key` restarts the CSS pop. The first authoritative value
// — the server seed on mount, or the first fetch when the seed was missing —
// is the baseline and never pulses; an unchanged poll or a drop does not
// either.
//
// Keeping the hook in AppLayout (and not inside the badge element) means the
// badge can stay unmounted at 0 without losing its baseline: 0 → 1 still pops.
// `isReady` says when the first value is authoritative; before that, the 0
// placeholder is not a baseline to rise from.

import { useEffect, useRef, useState } from "react";
import { shouldPulseBadge } from "@/lib/feedback-state";

export function useBadgePulse(value: number, isReady: boolean): number {
  const [pulse, setPulse] = useState(0);
  const previousRef = useRef<number | null>(null);
  const baselineRef = useRef(false);

  useEffect(() => {
    if (!isReady) return;
    if (!baselineRef.current) {
      baselineRef.current = true;
      previousRef.current = value;
      return;
    }
    if (shouldPulseBadge(previousRef.current, value)) {
      setPulse((count) => count + 1);
    }
    previousRef.current = value;
  }, [isReady, value]);

  return pulse;
}
