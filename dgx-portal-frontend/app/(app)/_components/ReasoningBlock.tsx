"use client";

/**
 * ReasoningBlock — the reasoning block, rendered LM Studio-style.
 *
 * The target rendering (reference screenshots kept outside the repository)
 * comes in two states, and the DIFFERENCE between the two is what makes the
 * style:
 *
 *   - collapsed: a single line laid on the page background — chevron,
 *     dimmed label, duration — without the slightest box around it. Exactly
 *     the « › Thought for 7.04 seconds » line from LM Studio;
 *   - expanded: the same line, and UNDER it a bubble (subtle background,
 *     border, corners) carrying the thought text. The bubble only exists
 *     expanded: « la réflexion dans une bulle si tu développes ».
 *
 * The reasoning → writing boundary can be SEEN too: while thinking, the
 * line carries a pulsing dot and a running timer (« Réflexion en
 * cours… 12 s »); at the first word of the answer the timer stops on the
 * real duration and the block collapses on its own. It is that collapse,
 * timer frozen, that says « he is writing now ». A reloaded conversation
 * that predates the stored duration keeps a finished label without a
 * number (« Réflexion terminée » / « Thought »), never the running one.
 */
import { useEffect, useRef, useState } from "react";
import { Collapsible } from "@astryxdesign/core/Collapsible";
import { HStack } from "@astryxdesign/core/HStack";
import { VStack } from "@astryxdesign/core/VStack";
import { Text } from "@astryxdesign/core/Text";
import { StatusDot } from "@astryxdesign/core/StatusDot";
import { Button } from "@astryxdesign/core/Button";
import { SafeMarkdown as Markdown } from "@/lib/markdown";
import {
  reasoningHeaderLabel,
  reasoningHeaderPhase,
  reasoningSeconds,
} from "@/lib/feedback-state";
import { useT } from "@/lib/i18n";
import { SwapLabel } from "./SwapLabel";

/** « Répondre maintenant » shows after this long a reasoning: a short one
 *  ends before anyone would reach for it. */
const ANSWER_NOW_AFTER_S = 20;

export function ReasoningBlock({
  reasoning,
  ms,
  streaming,
  onAnswerNow,
}: {
  reasoning: string;
  /** Thinking duration in ms (first reasoning chunk → first content chunk). */
  ms?: number;
  /** The thinking phase is running: no answer text yet. */
  streaming?: boolean;
  /** Stops the reasoning and answers without it (playground only). */
  onAnswerNow?: () => void;
}) {
  const t = useT();
  // Controlled so the fold follows the phase change (thinking → writing),
  // while a manual toggle still wins until the next phase change.
  const [open, setOpen] = useState(!!streaming);
  const phaseRef = useRef(!!streaming);
  useEffect(() => {
    if (phaseRef.current === !!streaming) return;
    phaseRef.current = !!streaming;
    setOpen(!!streaming);
  }, [streaming]);
  // Live clock while the model thinks: the final duration is only known when
  // the first answer word arrives. Until then the counter keeps moving — and
  // its STOP is exactly the thinking → writing boundary. The start time is
  // taken in the effect, never during render (`Date.now()` is impure there).
  const start = useRef<number>(0);
  const [elapsed, setElapsed] = useState(0);
  useEffect(() => {
    if (!streaming) return;
    start.current = Date.now();
    const id = setInterval(() => setElapsed(Date.now() - start.current), 500);
    return () => clearInterval(id);
  }, [streaming]);
  if (!reasoning) return null;
  const isStreaming = !!streaming;
  const duration = isStreaming ? elapsed : (ms ?? 0);
  const seconds = reasoningSeconds(duration);
  const label = reasoningHeaderLabel(isStreaming, seconds, t);
  const labelPhase = reasoningHeaderPhase(isStreaming);
  const block = (
    <Collapsible
      isOpen={open}
      onOpenChange={setOpen}
      trigger={
        <HStack gap={0} vAlign="center" className="reasoning-header">
          {/* The dot's slot collapses in place (CSS width/opacity transition)
              when thinking ends, so the label slides left with the swap
              instead of jumping. Kept in the DOM, hidden from the a11y tree
              and not pulsing, once the phase is over. */}
          <Text
            as="span"
            type="inherit"
            className={`uif-reasoning-dot${isStreaming ? "" : " is-hidden"}`}
            aria-hidden={isStreaming ? undefined : true}
          >
            <StatusDot variant="accent" isPulsing={isStreaming} label={t("Réflexion en cours…")} />
          </Text>
          {/* One phrase, not two labels side by side (« Réflexion  pensé 14 s »
              read as a stutter). The swap animates only when the phrase changes;
              the ticking seconds update in place. */}
          <SwapLabel text={label} swapKey={labelPhase} hasTabularNumbers />
        </HStack>
      }
    >
      {/* The bubble wraps the THOUGHT, never the header. */}
      <VStack className="reasoning-panel">
        <VStack className="reasoning-body">
          <Markdown isStreaming={streaming}>{reasoning}</Markdown>
        </VStack>
      </VStack>
    </Collapsible>
  );
  if (!(streaming && onAnswerNow && (seconds ?? 0) >= ANSWER_NOW_AFTER_S)) return block;
  return (
    <VStack gap={2}>
      {block}
      <HStack>
        <Button label={t("Répondre maintenant")} variant="secondary" size="sm" onClick={onAnswerNow} />
      </HStack>
    </VStack>
  );
}
