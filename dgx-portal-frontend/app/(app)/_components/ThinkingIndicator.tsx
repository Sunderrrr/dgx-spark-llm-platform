"use client";

import { useEffect, useState } from "react";
import { HStack } from "@astryxdesign/core/Stack";
import { Text } from "@astryxdesign/core/Text";
import { ThinkingOrb, type OrbState } from "thinking-orbs";
import {
  THINKING_VERBS,
  THINKING_WORD_MAX_MS,
  THINKING_WORD_MIN_MS,
  longestLabel,
  nextThinkingVerb,
} from "@/lib/feedback-state";
import { useT } from "@/lib/i18n";
import { useThemeMode } from "../../theme-provider";
import { SwapLabel } from "./SwapLabel";

// The nine states of the `thinking-orbs` package. The orbit was frozen on
// « working »: at each new thinking phase we draw one at random, so two
// answers do not animate the same way. The draw happens in the initializer —
// the indicator only appears after sending, so never in the served HTML, and
// there is no server render to diverge.
const STATES: OrbState[] = [
  "working",
  "searching",
  "solving",
  "listening",
  "connecting",
  "weaving",
  "composing",
  "breathing",
  "shaping",
];

/** The label, letter by letter, with the SAME wave as the generated avatar
 *  grid: each letter breathes out of phase, the wave crosses the word.
 *  Deliberately opacity-only (no translation): a word whose letters go up
 *  and down becomes tedious to read. The letters must be distinct elements
 *  to each carry their own delay — hence the `<span>`s, which stay inline
 *  (the word is not split for the screen). */
function Letters({ text }: { text: string }) {
  return (
    <>
      {Array.from(text).map((character, i) => (
        <span
          key={`${i}-${character}`}
          className="thinking-letter"
          // Negative delay: the wave is already spread out on first render.
          style={{ animationDelay: `-${((i % 12) * 0.11).toFixed(2)}s` }}
        >
          {character === " " ? "\u00a0" : character}
        </span>
      ))}
    </>
  );
}

function AnimatedLabel({ text }: { text: string }) {
  return (
    <Text type="supporting" color="secondary">
      <Letters text={text} />
    </Text>
  );
}

export function ThinkingIndicator({ fixedLabel }: { fixedLabel?: string }) {
  const t = useT();
  const { mode } = useThemeMode();
  const [verb, setVerb] = useState<string>(() => THINKING_VERBS[Math.floor(Math.random() * THINKING_VERBS.length)]);
  const [state] = useState(() => STATES[Math.floor(Math.random() * STATES.length)]);

  useEffect(() => {
    if (fixedLabel) return;
    let id: ReturnType<typeof setTimeout>;
    const scheduleNext = () => {
      id = setTimeout(() => {
        setVerb((prev) => nextThinkingVerb(prev));
        scheduleNext();
      }, THINKING_WORD_MIN_MS + Math.random() * (THINKING_WORD_MAX_MS - THINKING_WORD_MIN_MS));
    };
    scheduleNext();
    return () => clearTimeout(id);
  }, [fixedLabel]);

  const label = fixedLabel ?? t(verb);
  // The rotating verbs share one fixed-width slot, sized by the longest
  // translated verb: a swap then never changes the indicator's width. A fixed
  // label (file read, shared model) keeps its natural width and can wrap.
  const sizer = fixedLabel === undefined
    ? longestLabel(THINKING_VERBS.map((value) => t(value)))
    : undefined;

  return (
    <HStack gap={1} vAlign="center" role="status" aria-label={`${label}…`}>
      {/* `thinking-orbs` (npm package, canvas): particle orb at the 20 px
          « inline » scale, state drawn at random above. The theme is passed
          EXPLICITLY from the application mode: `auto` alone is not enough,
          because Astryx only sets `data-theme` for dark mode — a forced
          light mode on a dark system would fall back to
          `prefers-color-scheme` and draw light ink on a light background.
          « system » stays `auto`, there it is exactly the right source. The
          package handles `prefers-reduced-motion` itself (still image).
          Decorative: the meaning is carried by the role="status" above, we
          remove it from the accessibility tree so it is not announced twice. */}
      <ThinkingOrb
        state={state}
        size={20}
        theme={mode === "system" ? "auto" : mode}
        aria-hidden
      />
      {fixedLabel !== undefined ? (
        <AnimatedLabel text={fixedLabel} />
      ) : (
        <SwapLabel text={label} sizer={sizer} render={(value) => <Letters text={value} />} />
      )}
    </HStack>
  );
}
