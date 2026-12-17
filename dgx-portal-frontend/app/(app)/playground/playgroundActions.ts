import {
  convAsJson, convAsMarkdown, convTitleFallback, downloadText, type ExportConversation,
} from "@/lib/export";
import { fetchConversation, persistConversation } from "@/lib/conversations";
import { slugify } from "@/lib/playground-thread";
import type { Conversation } from "@/lib/types";

/**
 * Download a conversation; metadata-only rows (fresh seed) are hydrated first
 * so the export never writes an empty thread. Returns false on load failure.
 */
export async function exportConversationFile(
  conv: ExportConversation,
  fmt: "md" | "json",
  t: (fr: string) => string,
): Promise<boolean> {
  let full = conv;
  if (conv.omittedMessages && conv.id) {
    let complete: Conversation | null = null;
    try {
      complete = await fetchConversation(conv.id);
    } catch {
      return false;
    }
    if (!complete) return false;
    full = { title: conv.title, model: complete.model || conv.model, messages: complete.messages };
  }
  const name = slugify(convTitleFallback(full.messages, t("Conversation")));
  if (fmt === "json") downloadText(`${name}.json`, convAsJson(full), "application/json");
  else downloadText(`${name}.md`, convAsMarkdown(full, t), "text/markdown");
  return true;
}

/**
 * Persist a rename, hydrating metadata-only rows first so a rename from the
 * sidebar seed cannot POST `messages=[]` and wipe the stored thread. Returns
 * the saved conversation, or null when the hydration fetch failed.
 */
export async function persistRenamedConversation(
  csrf: string,
  conv: Conversation,
  title: string,
): Promise<Conversation | null> {
  let full = conv;
  if (conv.omittedMessages) {
    let complete: Conversation | null = null;
    try {
      complete = await fetchConversation(conv.id);
    } catch {
      return null;
    }
    if (!complete) return null;
    full = complete;
  }
  const saved = { ...full, title };
  try {
    if (!(await persistConversation(csrf, saved))) return null;
  } catch {
    return null;
  }
  return saved;
}
