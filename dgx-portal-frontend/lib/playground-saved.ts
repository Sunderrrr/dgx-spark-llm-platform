// Playground messages as they are SAVED and read back.
//
// Kept free of React and of `@/` imports so `tests/playground-saved.test.ts`
// can exercise the round trip directly with `node --test`: a field the API
// persists but `fromSaved` forgets (or the reverse) would otherwise only show
// up after a reload, on the one conversation nobody thought to reopen.

import type { ChatMsg, Conversation } from "./types";

/** Image budget of a SAVED conversation (characters): the server bounds
 *  the conversation to 2 M and the form field to 4 Mo. Beyond that, the
 *  oldest images are no longer kept (the text, however, is). */
export const IMAGES_SAVE_BUDGET = 1_500_000;

/** Character budget for saved `fileEdits` across the conversation. Images
 *  already take up to 1.5 M of the server's 2 M conversation cap; bounding
 *  edits at 300 k keeps recent edited files while leaving room for the
 *  message text, so a few large edit turns cannot make the server evict the
 *  oldest turns. Older edits beyond the budget are dropped (the next edit
 *  simply re-creates the file). */
export const FILE_EDITS_SAVE_BUDGET = 300_000;

/** Keeps images only on the most recent messages, within `max`
 *  images or `budget` characters. Text is never touched. */
export function recentImages<M extends { images?: string[] }>(msgs: M[], max: number, budget = Infinity): M[] {
  let remaining = max;
  let weight = 0;
  const out = [...msgs];
  for (let i = out.length - 1; i >= 0; i--) {
    const imgs = out[i].images;
    if (!imgs?.length) continue;
    const guard: string[] = [];
    for (let k = imgs.length - 1; k >= 0 && remaining > 0; k--) {
      if (weight + imgs[k].length > budget) { remaining = 0; break; }
      guard.unshift(imgs[k]);
      weight += imgs[k].length;
      remaining--;
    }
    out[i] = { ...out[i], images: guard.length ? guard : undefined };
  }
  return out;
}

type FileEditLike = { name: string; content: string };

/** Keeps the most recent edited files within `budget` characters (name +
 *  content), newest file first; older edits are dropped. Returns new objects,
 *  never mutates the input. */
export function recentFileEdits<
  M extends { fileEdits?: FileEditLike[] },
>(msgs: M[], budget = FILE_EDITS_SAVE_BUDGET): M[] {
  let remaining = budget;
  const out = [...msgs];
  for (let i = out.length - 1; i >= 0; i--) {
    const edits = out[i].fileEdits;
    if (!edits?.length) continue;
    const kept: FileEditLike[] = [];
    for (let k = edits.length - 1; k >= 0; k--) {
      const cost = edits[k].name.length + edits[k].content.length;
      if (cost > remaining) continue;
      kept.unshift(edits[k]);
      remaining -= cost;
    }
    out[i] = { ...out[i], fileEdits: kept.length ? kept : undefined };
  }
  return out;
}

/** A saved message back in the thread. Everything the server keeps comes
 *  back: only `role`/`content`/`hidden` used to, so a reopened conversation
 *  lost its EDITED files (the next edit worked on the old version), and a
 *  cut answer looked finished again. The timestamp and reasoning duration
 *  are optional: rows saved before they were persisted still load, with the
 *  duration-less finished reasoning label and no timestamp. */
export function fromSaved(m: Conversation["messages"][number]): ChatMsg {
  return {
    role: m.role, content: m.content, hidden: m.hidden,
    ...(m.reasoning ? { reasoning: m.reasoning } : {}),
    ...(m.reasoningMs != null ? { reasoningMs: m.reasoningMs } : {}),
    ...(m.ts != null ? { ts: m.ts } : {}),
    ...(m.isError ? { isError: true } : {}),
    ...(m.truncated ? { truncated: true } : {}),
    ...(m.pending ? { pending: true } : {}),
    ...(m.images?.length ? { images: m.images } : {}),
    ...(m.fileEdits?.length ? { fileEdits: m.fileEdits } : {}),
  };
}

/** Messages as they are saved (flags, timings and images within the budget). */
export function forSave(msgs: ChatMsg[]): Conversation["messages"] {
  return recentFileEdits(
    recentImages(
      msgs.map((m) => ({
        role: m.role, content: m.content, hidden: m.hidden, reasoning: m.reasoning,
        reasoningMs: m.reasoningMs, ts: m.ts,
        truncated: m.truncated, isError: m.isError, pending: m.pending, images: m.images,
        fileEdits: m.fileEdits,
      })),
      Infinity, IMAGES_SAVE_BUDGET),
  );
}
