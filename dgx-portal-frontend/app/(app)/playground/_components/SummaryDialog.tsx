"use client";

// The generated conversation summary dialog. Extracted VERBATIM from
// app/(app)/playground/page.tsx (plain props, no behaviour change).

import { Dialog, DialogHeader } from "@astryxdesign/core/Dialog";
import { VStack, HStack } from "@astryxdesign/core/Stack";
import { Text } from "@astryxdesign/core/Text";
import { useT } from "@/lib/i18n";
import { CopyButton } from "../../_components/CopyButton";

export type SummaryDialogProps = {
  summaryOpen: boolean;
  setSummaryOpen: (v: boolean) => void;
  summary: string;
};

export function SummaryDialog({ summaryOpen, setSummaryOpen, summary }: SummaryDialogProps) {
  const t = useT();
  return (
          <Dialog isOpen={summaryOpen} onOpenChange={(o) => { if (!o) setSummaryOpen(false); }} width={560}>
            <DialogHeader
              title={t("Résumé de la conversation")}
              hasDivider
              onOpenChange={(o) => { if (!o) setSummaryOpen(false); }}
            />
            <VStack padding={3} gap={3}>
              <Text type="supporting" color="secondary">{summary}</Text>
              <HStack hAlign="end" gap={2}>
                <CopyButton text={summary} variant="secondary" size="sm" />
              </HStack>
            </VStack>
          </Dialog>
  );
}
