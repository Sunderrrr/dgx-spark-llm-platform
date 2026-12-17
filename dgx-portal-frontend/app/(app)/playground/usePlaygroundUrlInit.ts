"use client";

import { useEffect, useRef } from "react";
import type { Dispatch, SetStateAction } from "react";
import { fetchConversations } from "@/lib/conversations";
import type { Conversation } from "@/lib/types";

type InitOptions = {
  conversations: Conversation[];
  runningModels: string[];
  listLoaded: boolean;
  setConversations: Dispatch<SetStateAction<Conversation[]>>;
  setListLoaded: Dispatch<SetStateAction<boolean>>;
  setModel: Dispatch<SetStateAction<string>>;
  selectConversation: (conv: Conversation) => void;
  onLoadError?: () => void;
};

/**
 * One-shot `?conv=<id>` / `?model=<name>` init from the home page.
 *
 * Applied once the conversations AND the current models are loaded (the two
 * fetches are separate effects, their order is not guaranteed). A stale or
 * metadata-only seed may miss the target (e.g. a just-migrated conversation):
 * fetch the real list once before giving up, and let the replaced list re-run
 * the effect. Normal arrivals without `?conv=` fetch no list.
 */
export function usePlaygroundUrlInit({
  conversations,
  runningModels,
  listLoaded,
  setConversations,
  setListLoaded,
  setModel,
  selectConversation,
  onLoadError,
}: InitOptions) {
  const initRef = useRef(false);
  const listFetchRef = useRef(false);
  useEffect(() => {
    if (initRef.current) return;
    const params = new URLSearchParams(window.location.search);
    const convId = params.get("conv");
    const modelName = params.get("model");
    if (!convId && !modelName) return;
    if (runningModels.length === 0) return; // waiting for the models
    if (convId && !listLoaded) return; // waiting for the full conversations
    const conv = convId ? conversations.find((c) => c.id === convId) : undefined;
    if (convId && !conv && !listFetchRef.current) {
      listFetchRef.current = true;
      const fail = () => {
        // Advance the one-shot init so a later `?model=` is not stuck behind
        // a failed conversation lookup, and tell the page.
        initRef.current = true;
        if (modelName && runningModels.includes(modelName)) setModel(modelName);
        onLoadError?.();
      };
      void fetchConversations().then((convs) => {
        // `fetchConversations` resolves [] on failure: a target absent from
        // the fetched list is either a real miss or a failed lookup.
        if (!convs.some((c) => c.id === convId)) {
          fail();
          return;
        }
        // Never overwrite a newer list that landed while this fallback fetch
        // was in flight: merge by id and keep the current rows first.
        setConversations((prev) => {
          const seen = new Set(prev.map((c) => c.id));
          const missing = convs.filter((c) => !seen.has(c.id));
          return missing.length ? [...prev, ...missing] : prev;
        });
        setListLoaded(true);
      }).catch(fail);
      return;
    }
    initRef.current = true;
    if (modelName && runningModels.includes(modelName)) setModel(modelName);
    // `selectConversation` fetches the content when the seed carried only the
    // title (omittedMessages): a deep link must not open an empty thread.
    if (conv) selectConversation(conv);
  }, [conversations, runningModels, listLoaded, setConversations, setListLoaded, setModel, selectConversation, onLoadError]);
}
