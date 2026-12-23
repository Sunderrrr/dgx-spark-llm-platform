"use client";

// The conversation history dialog: one row per conversation, trash at the
// end. Extracted VERBATIM from app/(app)/playground/page.tsx (plain props, no
// behaviour change) — the page keeps the list computation and the mutations.

import { useEffect, useState } from "react";
import { Dialog, DialogHeader } from "@astryxdesign/core/Dialog";
import { VStack, HStack, StackItem } from "@astryxdesign/core/Stack";
import { Text } from "@astryxdesign/core/Text";
import { Button } from "@astryxdesign/core/Button";
import { Icon } from "@astryxdesign/core/Icon";
import { TextInput } from "@astryxdesign/core/TextInput";
import { ClientTimestamp } from "@/lib/client-timestamp";
import { ClickableCard } from "@astryxdesign/core/ClickableCard";
import {
  CheckIcon,
  ClipboardDocumentIcon,
  LinkIcon,
  PencilIcon,
  TrashIcon,
  XMarkIcon,
} from "@heroicons/react/24/outline";
import StarSolidIcon from "@heroicons/react/24/solid/StarIcon";
import { StarIcon } from "@heroicons/react/24/outline";
import { useT } from "@/lib/i18n";
import { useIsNarrow } from "@/lib/useIsNarrow";
import type { Conversation } from "@/lib/types";
import type { ExportConversation } from "@/lib/export";

export type HistoryDialogProps = {
  historyOpen: boolean;
  setHistoryOpen: (v: boolean) => void;
  count: number;
  histQuery: string;
  setHistQuery: (v: string) => void;
  q: string;
  visibleConvs: Conversation[];
  currentId: string | null;
  renamingId: string | null;
  setRenamingId: (v: string | null) => void;
  renameValue: string;
  setRenameValue: (v: string) => void;
  commitRename: (id: string) => void;
  pinnedIds: string[];
  togglePinned: (id: string) => void;
  startRename: (id: string, title: string) => void;
  selectConversation: (conv: Conversation) => void;
  exportConversation: (conv: ExportConversation, fmt: "md" | "json") => void;
  shareConversation: (id: string) => void;
  deleteConversation: (id: string) => void;
};

/** True when the viewport is shorter than 500 px (phone landscape, short
 *  desktop windows). Under that height the dialog's default 75dvh cap leaves
 *  ~1.5 rows of history; the fullscreen variant gives the list the remaining
 *  space instead. SSR-safe like `useIsNarrow`: starts false, corrects on mount. */
const SHORT_VIEWPORT_QUERY = "(height < 500px)";
function useIsShortViewport(): boolean {
  const [short, setShort] = useState(false);
  useEffect(() => {
    const mq = window.matchMedia(SHORT_VIEWPORT_QUERY);
    const update = () => setShort(mq.matches);
    update();
    mq.addEventListener("change", update);
    return () => mq.removeEventListener("change", update);
  }, []);
  return short;
}

export function HistoryDialog({
  historyOpen,
  setHistoryOpen,
  count,
  histQuery,
  setHistQuery,
  q,
  visibleConvs,
  currentId,
  renamingId,
  setRenamingId,
  renameValue,
  setRenameValue,
  commitRename,
  pinnedIds,
  togglePinned,
  startRename,
  selectConversation,
  exportConversation,
  shareConversation,
  deleteConversation,
}: HistoryDialogProps) {
  const t = useT();
  const isNarrow = useIsNarrow();
  const isShort = useIsShortViewport();
  // Fullscreen on phones/tablets (the shell's mobile breakpoint) and on any
  // short viewport: the header and search stay put, the list takes whatever
  // height remains (see `.history-dialog-full` in globals.css). Desktop keeps
  // the 560 px dialog. `isNarrow` still drives the row stacking below.
  const fullscreen = isNarrow || isShort;
  // The audit measured 28 px icon actions in the history rows; 36 px on
  // narrow screens, unchanged on desktop.
  const actionSize = isNarrow ? "lg" : "sm";
  return (
          <Dialog
            isOpen={historyOpen}
            onOpenChange={(o) => { if (!o) setHistoryOpen(false); }}
            variant={fullscreen ? "fullscreen" : "standard"}
            width={fullscreen ? undefined : 560}
            className={fullscreen ? "history-dialog-full" : undefined}
          >
            <DialogHeader
              title={t("Historique")}
              subtitle={`${count} ${t("conversations")}`}
              hasDivider
              onOpenChange={(o) => { if (!o) setHistoryOpen(false); }}
            />
            <VStack padding={3} gap={2} className="history-dialog-body">
              <TextInput
                label={t("Rechercher")}
                isLabelHidden
                size="sm"
                value={histQuery}
                onChange={setHistQuery}
                placeholder={t("Rechercher une conversation")}
              />
              <VStack gap={1} isScrollable className="history-list">
              {visibleConvs.length === 0 ? (
                <Text color="secondary">{q ? t("Aucun résultat") : t("Aucune conversation")}</Text>
              ) : (
                visibleConvs.map((conv) =>
                  renamingId === conv.id ? (
                    <HStack key={conv.id} gap={2} vAlign="center">
                      <StackItem size="fill">
                        <TextInput
                          label={t("Renommer")}
                          isLabelHidden
                          value={renameValue}
                          onChange={setRenameValue}
                          size="sm"
                          hasAutoFocus
                          onEnter={() => commitRename(conv.id)}
                        />
                      </StackItem>
                      <Button label={t("Valider")} variant="ghost" size={actionSize} isIconOnly icon={<Icon icon={CheckIcon} size="sm" />} onClick={() => commitRename(conv.id)} />
                      <Button label={t("Annuler")} variant="ghost" size={actionSize} isIconOnly icon={<Icon icon={XMarkIcon} size="sm" />} onClick={() => setRenamingId(null)} />
                    </HStack>
                  ) : (
                    <HStack key={conv.id} gap={2} vAlign="center" wrap={isNarrow ? "wrap" : "nowrap"}>
                      {/* On a phone the five icon actions left ~120 px for the
                          title (« Generate a… »). Stack them under the card so
                          the title keeps the whole width. */}
                      <StackItem size="fill" className={isNarrow ? "history-card-wrap" : undefined}>
                        <ClickableCard
                          label={conv.title || t("Conversation")}
                          variant={conv.id === currentId ? "default" : "muted"}
                          onClick={() => { selectConversation(conv); setHistoryOpen(false); }}>
                          <VStack gap={0}>
                            <Text maxLines={1}>{conv.title || t("Conversation")}</Text>
                            <Text type="supporting" color="secondary">
                              <ClientTimestamp value={conv.ts} format="date_time" />
                            </Text>
                          </VStack>
                        </ClickableCard>
                      </StackItem>
                      <HStack gap={1} hAlign={isNarrow ? "end" : undefined} width={isNarrow ? "100%" : undefined}>
                      <Button
                        label={pinnedIds.includes(conv.id) ? t("Désépingler") : t("Épingler")}
                        variant="ghost"
                        size={actionSize}
                        isIconOnly
                        icon={<Icon icon={pinnedIds.includes(conv.id) ? StarSolidIcon : StarIcon} size="sm" color={pinnedIds.includes(conv.id) ? "accent" : "inherit"} />}
                        onClick={() => togglePinned(conv.id)}
                      />
                      <Button
                        label={t("Renommer")}
                        variant="ghost"
                        size={actionSize}
                        isIconOnly
                        icon={<Icon icon={PencilIcon} size="sm" />}
                        onClick={() => startRename(conv.id, conv.title)}
                      />
                      <Button
                        label={t("Exporter JSON")}
                        variant="ghost"
                        size={actionSize}
                        isIconOnly
                        icon={<Icon icon={ClipboardDocumentIcon} size="sm" />}
                        onClick={() => exportConversation({ title: conv.title || t("Conversation"), model: conv.model || "", messages: conv.messages, id: conv.id, omittedMessages: conv.omittedMessages }, "json")}
                      />
                      <Button
                        label={t("Partager")}
                        variant="ghost"
                        size={actionSize}
                        isIconOnly
                        icon={<Icon icon={LinkIcon} size="sm" />}
                        onClick={() => shareConversation(conv.id)}
                      />
                      <Button
                        label={t("Supprimer")}
                        variant="ghost"
                        size={actionSize}
                        isIconOnly
                        icon={<Icon icon={TrashIcon} size="sm" />}
                        onClick={() => deleteConversation(conv.id)}
                      />
                      </HStack>
                    </HStack>
                  ),
                )
              )}
              </VStack>
            </VStack>
          </Dialog>
  );
}
