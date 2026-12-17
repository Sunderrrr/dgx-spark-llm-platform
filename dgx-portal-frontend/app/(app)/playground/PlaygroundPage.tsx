"use client";

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { useSeed, type Seed } from "@/lib/seed";
import { Layout, LayoutHeader, LayoutContent } from "@astryxdesign/core/Layout";
import { useToast } from "@astryxdesign/core/Toast";
import { VStack, HStack, StackItem } from "@astryxdesign/core/Stack";
import { useResizable } from "@astryxdesign/core/Resizable";
import { Heading } from "@astryxdesign/core/Heading";
import { useT, tServer } from "@/lib/i18n";
import { useWhoami } from "@/lib/whoami";
import { useCsrf } from "@/lib/useCsrf";
import { useSettingsDialog } from "@/lib/settings-dialog";
import { useDictation } from "@/lib/useDictation";
import { useIsNarrow } from "@/lib/useIsNarrow";
import { useStickToBottom } from "@/lib/useStickToBottom";
import { useThemeMode } from "../../theme-provider";

import type { Attachment, ChatMsg, Conversation, EditedFile, PlaygroundData, Settings } from "@/lib/types";
import { type WebStep, fetchPlaygroundData, sendJSON, streamChat } from "@/lib/api";
// System notices (dgx_notice) are shared with the Support assistant,
// which also runs on the user's key: see lib/notices.ts.
import { noticeText } from "@/lib/notices";
import {
  convAsJson, convAsMarkdown, convTitleFallback, downloadText, type ExportConversation,
} from "@/lib/export";
// Pure model-output parsers, extracted for unit tests (tests/playground-parsers.test.ts).
import { parseAsk, closedContent, splitInlineThink } from "@/lib/playground-parsers";
import {
  CHECKPOINT_MS, beginLiveTurn, endLiveTurn, forSave, fromSaved, getLiveTurn, isLooping,
  recentImages, usePendingFollow, withoutImages,
} from "@/lib/playground-messages";
// Thread/artifact helpers shared with the extracted child components
// (message bubbles, document panel): moved out verbatim, behaviour unchanged.
import {
  type Artifact,
  type QueuedMsg,
  type Snippet,
  type Tab,
  MAX_AUTO_RESUMES,
  FULL_PROMPT,
  FULL_RESUME_PROMPT,
  RESUME_INSTRUCTION,
  abandonDeclare,
  isResume,
  fileLeftOpen,
  filesUntil,
  fileVersions,
  isDocTask,
  parseArtifacts,
  slugify,
  abortedTurn,
  trimAfterAsk,
  langFromName,
} from "@/lib/playground-thread";

import {
  fetchConversation,
  fetchConversations,
  persistConversation,
  removeConversation,
  migrateLegacyConversations,
} from "@/lib/conversations";
import { PlaygroundActions } from "./_components/PlaygroundActions";
import { PlaygroundComposer } from "./_components/PlaygroundComposer";
import { useSkillPackages } from "./useSkillPackages";
import { ContextDialog } from "./_components/ContextDialog";
import { DocumentPanel, type DocumentPanelProps } from "./_components/DocumentPanel";
import { FilesDialog } from "./_components/FilesDialog";
import { VoiceMode } from "./_components/VoiceMode";
import { diffLines, hunks } from "@/lib/diff";
import { SettingsOverlay } from "./_components/SettingsOverlay";
import { SnippetsDialog } from "./_components/SnippetsDialog";
import { SummaryDialog } from "./_components/SummaryDialog";
import { DocumentPanelFullscreen } from "./_components/DocumentPanelFullscreen";
import { PlaygroundChat } from "./_components/PlaygroundChat";
import { PlaygroundEmptyState } from "./_components/PlaygroundEmptyState";
import { PlaygroundHistoryPanel } from "./_components/PlaygroundHistoryPanel";
import { ThreadTabs } from "./_components/ThreadTabs";
import { SkillCreator } from "./_components/SkillCreator";
import { BASE_SKILLS, type Skill, loadCustomSkills, saveCustomSkills, skillMatches } from "@/lib/skills";
import { VOICE_INSTRUCTION, VOICE_NUDGE } from "@/lib/voice-text";
import {
  ATTACH_ACCEPT, ATTACH_EXTENSIONS, IMAGE_ACCEPT, IMAGE_EXTENSIONS, IMAGE_SOURCE_MAX_BYTES,
  IMAGE_WEIGHT_CHARS, IMAGES_PER_MESSAGE, MAX_ATTACHMENT_BYTES, MAX_IMAGES_PER_REQUEST, prepareImage,
} from "./_lib/playground-attachments";
import {
  ASK_INSTRUCTION, COMPLETENESS_INSTRUCTION, NAME_INSTRUCTION, REWRITE_INSTRUCTION,
} from "./_lib/playground-prompts";
import {
  type Provenance, type StoredSettings, DEFAULT_SETTINGS, artifactRenameKey, loadArtifactRenames,
  loadPinnedIds, loadSettings, loadSnippets, saveArtifactRenames, savePinnedIds, saveSettings, saveSnippets,
} from "./_lib/playground-preferences";
import { derivePanel } from "./_lib/playground-panel";


// Input placeholder: we rotate a few texts (including the « / » trick
// to call a skill). Each entry is an i18n key (FR-as-msgid).
const PLACEHOLDER_TEXTS = [
  "Comment puis-je vous aider aujourd'hui ?",
  "Tapez / pour appeler une compétence",
  "Résumez un document, générez une image, écrivez du code…",
];

// « / » commands that open the skill creator.
const SLASH_CREATE_COMMANDS = ["skill-creator", "create", "new", "creer", "competence", "compétence"];


// Math/LaTeX: rendering now lives in `lib/maths.tsx`, called by
// `SafeMarkdown` (see `lib/markdown.tsx`). It could not stay here: an
// `inlinePlugins` applies PER text node, and the parser splits text at
// every backslash — so the formula was never recognized. Protecting
// LaTeX now happens BEFORE the parser.

// Tabs: several conversations open in parallel. The generation logic
// stays intact (the live state `messages`/`model`/… belongs to the ACTIVE
// tab); we only save/restore each tab's snapshot on
// switch. Switching is disabled during a stream so as not to cut a
// answer in progress.
let tabSeq = 0;
function newTabId() {
  tabSeq += 1;
  return `tab-${Date.now()}-${tabSeq}`;
}


// Playground settings panel: target width, and safety margin to the
// window edge (= --spacing-2). See toggleSettings for the clamping.
const SETTINGS_PANEL_WIDTH = 480;
const SETTINGS_PANEL_MARGIN = 8;

export type PlaygroundSeed = { data: PlaygroundData; conversations: Conversation[] };

const noSubscription = () => () => {};

/** « Bonsoir » from 18h to 5h, on THIS runtime's clock. */
export function isEvening(): boolean {
  const h = new Date().getHours();
  return h >= 18 || h < 5;
}

export default function PlaygroundPage({
  seed,
  serverEvening,
}: {
  seed?: Seed<{ [K in keyof PlaygroundSeed]: PlaygroundSeed[K] | null }> | null;
  /** The server's greeting choice, so hydration renders the same text. */
  serverEvening?: boolean;
}) {
  const { data: initial, fresh } = useSeed<PlaygroundSeed>(seed);
  const t = useT();
  // The composer's two effects (border beam, voice halo) paint
  // according to the background: we give them the APPLICATION mode, not `auto`,
  // because Astryx only sets `data-theme` for dark (see ThinkingIndicator).
  const { mode } = useThemeMode();
  const { open: openSettings } = useSettingsDialog();
  const csrf = useCsrf();
  const [runningModels, setRunningModels] = useState<string[]>(initial.data?.running_models ?? []);
  const [modelLimits, setModelLimits] = useState<Record<string, number>>(initial.data?.model_limits ?? {});
  const [modelOutputs, setModelOutputs] = useState<Record<string, number>>(initial.data?.model_outputs ?? {});
  const [modelVision, setModelVision] = useState<Record<string, boolean>>(initial.data?.model_vision ?? {});
  // Image opened large from a bubble (null = closed).
  const [viewedImage, setViewedImage] = useState<{ srcs: string[]; index: number } | null>(null);
  // null = not known yet. We only show the warning once the answer is received,
  // so as not to flash a warning on load.
  const [hasKey, setHasKey] = useState<boolean | null>(initial.data ? initial.data.has_key : null);
  const [model, setModel] = useState(initial.data?.running_models[0] ?? "");
  const [messages, setMessages] = useState<ChatMsg[]>([]);
  const [input, setInput] = useState("");
  // Index of the user message being edited (inline edit). The
  // conversation stays displayed; on resend, we rebranch from that index.
  const [editingIdx, setEditingIdx] = useState<number | null>(null);
  const [attachments, setAttachments] = useState<Attachment[]>([]);
  // Playground settings, restored from the browser (see `loadSettings`):
  // « je dois le sélectionner à chaque fois » — nothing was kept, so every
  // reload threw the panel back to the defaults. Both states read the SAME
  // stored object (parsed once), and every change writes it back.
  // Server-rendered page: the first render uses the defaults (the server has no
  // localStorage, and a different first render is a hydration mismatch that
  // throws the server HTML away). The stored values are applied by the
  // layout effect below, after hydration and before the first paint.
  const [settings, setSettings] = useState<Settings>(DEFAULT_SETTINGS);
  // Origin of the system prompt: a persona, a skill, or manual input.
  // Allows flagging that a skill overwrote a persona's system prompt.
  const [systemProvenance, setSystemProvenance] = useState<Provenance>("manual");
  // The restored settings, for the first tab's snapshot (its init effect runs
  // in the same commit, before the restored state re-renders).
  const restoredSettings = useRef<StoredSettings | null>(null);
  useEffect(() => {
    saveSettings(settings, systemProvenance);
  }, [settings, systemProvenance]);
  const [isSettingsOpen, setIsSettingsOpen] = useState(false);
  // Position of the settings panel: captured on the button click (button rect →
  // bottom-left corner of the panel under the gear). FIXED overlay:
  // it never touches the flow, so the page does not move a pixel.
  const [settingsPos, setSettingsPos] = useState<{ top: number; right: number; maxH: number; width: number } | null>(null);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [filesOpen, setFilesOpen] = useState(false);
  const [voiceOpen, setVoiceOpen] = useState(false);
  // Engine occupancy sent while the answer has not started (dgx_queue).
  const [queueInfo, setQueueInfo] = useState<{ busy: number; total: number } | null>(null);
  // The panel's version picker and « Changements » view, tied to the artifact
  // they were chosen on (see `pinnedVersions`).
  const [panelChoice, setPanelChoice] = useState<{ of: Artifact | null; idx: number; changes: boolean }>(
    { of: null, idx: 0, changes: false });
  // Closing the settings panel: outside click or Escape. NO focus move
  // on open — the Popover component's focus trap used to
  // scroll the page (sr-only close button revealed under the panel),
  // hence a chat "yanked back down" on every click of the gear.
  const toggleSettings = (el: HTMLElement | null) => {
    if (!isSettingsOpen && el) {
      const r = el.getBoundingClientRect();
      // The panel is anchored to the gear, but its width cannot exceed the
      // window: under 768 px the sidebar is folded, the gear moves down to
      // ~250 px from the left edge, and a 480 px panel anchored there started 201 px
      // OFF SCREEN — with no way out, a `position: fixed` does not scroll. So we clamp
      // the width to the window, then the right offset so the left
      // edge stays visible. Beyond ~1024 px the gear is far enough right:
      // both bounds are inactive and the panel keeps its nominal size.
      const width = Math.min(SETTINGS_PANEL_WIDTH, window.innerWidth - 2 * SETTINGS_PANEL_MARGIN);
      setSettingsPos({
        top: r.bottom + 8,
        right: Math.max(SETTINGS_PANEL_MARGIN,
          Math.min(window.innerWidth - r.right, window.innerWidth - width - SETTINGS_PANEL_MARGIN)),
        maxH: window.innerHeight - r.bottom - 48,
        width,
      });
    }
    setIsSettingsOpen((v) => !v);
  };
  useEffect(() => {
    if (!isSettingsOpen) return;
    const onDown = (e: PointerEvent) => {
      const target = e.target as HTMLElement | null;
      // Clicking the gear itself goes through the button's toggle: do not
      // close here, otherwise pointerdown closes then click reopens (net zero).
      if (target?.closest(".playground-settings-panel")) return;
      setIsSettingsOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setIsSettingsOpen(false);
    };
    document.addEventListener("pointerdown", onDown);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("pointerdown", onDown);
      document.removeEventListener("keydown", onKey);
    };
  }, [isSettingsOpen]);
  // Search in history + pinned (starred) conversations.
  const [histQuery, setHistQuery] = useState("");
  const [pinnedIds, setPinnedIds] = useState<string[]>([]);
  // Renaming a conversation from the history.
  const [renamingId, setRenamingId] = useState<string | null>(null);
  const [renameValue, setRenameValue] = useState("");
  const [streaming, setStreaming] = useState(false);

  // Tabs: several conversations open. The live state above is
  // the active tab; each `tabs` entry keeps a snapshot of it.
  const [tabs, setTabs] = useState<Tab[]>([]);
  const [activeTabId, setActiveTabId] = useState<string>("");
  const activeTabIdRef = useRef<string>("");
  useEffect(() => { activeTabIdRef.current = activeTabId; }, [activeTabId]);
  const tabsRef = useRef<Tab[]>([]);
  useEffect(() => { tabsRef.current = tabs; }, [tabs]);
  const tabsInitRef = useRef(false);
  useEffect(() => {
    if (tabsInitRef.current) return;
    tabsInitRef.current = true;
    const id = newTabId();
    activeTabIdRef.current = id;
    setActiveTabId(id);
    setTabs([{
      id, title: "", currentId: null, model,
      settings: restoredSettings.current?.settings ?? settings,
      attachments: [], messages: [],
    }]);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Queue: messages submitted while an answer is generating. Instead
  // of being lost (the old « if (streaming) return »), they pile up in a
  // panel above the composer and go out ALL BY THEMSELVES as soon as the current
  // answer ends. Each row's buttons only short-circuit
  // this wait: « Envoyer » interrupts the current answer (its already
  // written part is kept, as with Stop) to move to this message right away.
  // Chained resumes without intervention: beyond that, we hand back rather
  // than let a looping model consume the account's budget.
  const resumesRef = useRef(0);
  const [resume, setResume] = useState(0);
  const [queued, setQueued] = useState<QueuedMsg[]>([]);
  const queuedRef = useRef<QueuedMsg[]>([]);
  // runStream closes the conversation from its own closure: to start again from
  // the up-to-date list (partial answer kept, etc.) we read via ref.
  const messagesRef = useRef(messages);
  useEffect(() => { messagesRef.current = messages; });

  // ── Thread auto-scroll during generation ───────────────────────────────────
  // Follow the bottom of the stream while it pushes — and STOP as soon as the
  // reader scrolls up. The old mechanism attached its listener at page MOUNT
  // (deps []) on `.astryx-chat-layout`: but ChatLayout does not exist yet at
  // that point — it only shows up at the first conversation (the
  // `isFirstEmpty` ternary) — so the listener was NEVER attached,
  // `suitLeBas` stayed stuck at true and pinning pulled back to the bottom
  // on EVERY render: « je ne peux plus monter quand il réfléchit ». The
  // home-made hook (useStickToBottom, already in service for the live panel
  // and the admin logs) attaches by REF: it lands when the element appears,
  // and re-arms on the real distance to the bottom (48 px), not on a scroll
  // delta.
  const last = messages[messages.length - 1];
  const streamDep = `${last?.content?.length ?? 0}:${last?.reasoning?.length ?? 0}`;
  const {
    setRef: followBottomSetRef,
    showButton: showScrollDown,
    scrollToBottom: scrollToBottom,
  } = useStickToBottom(streamDep, streaming);
  // The scroll container is the ROOT of ChatLayout, and it alone.
  // Root cause of « la scrollbar ne marche pas » (2026-10-04): we passed
  // `scrollRef` to ChatLayout with a ref NEVER attached to an element —
  // ChatLayout then stops being self-scrolling (`isSelfScrolling = !scrollRef`)
  // and renders its root as `overflow: visible`: NO scroll container existed
  // in the chat column, neither the wheel nor the bar did anything (measured:
  // `scrollHeight` 1278 for `clientHeight` 817 and `scrollTop` always 0).
  // Here `followBottomSetRef` IS the root's callback ref: it attaches when the
  // conversation appears (ChatLayout does not exist on the empty page), and
  // it serves the bottom-following as well as the « Descendre » button.

  const updateQueue = (q: QueuedMsg[]) => {
    queuedRef.current = q;
    setQueued(q);
  };
  // The queue panel grows/shrinks the dock, which is sticky at the BOTTOM of the
  // scroller: its height adds to the content, and if we were following the bottom,
  // the last line ends up hidden underneath. Astryx only observes the message
  // content, not the dock — hence this explicit re-stick. We only do it if
  // we were already stuck to the bottom, so as not to yank someone re-reading
  // further up. The scroller is ChatLayout itself (no scrollRef provided),
  // and the page contains only one.
  useEffect(() => {
    const el = document.querySelector<HTMLElement>(".astryx-chat-layout");
    if (!el) return;
    // Wide margin: the gap just GREW by the panel's height.
    if (el.scrollHeight - el.scrollTop - el.clientHeight < 200) {
      el.scrollTo({ top: el.scrollHeight });
    }
  }, [queued.length]);
  // Live rate: `usage.completion_tokens` only arrives at the END of the stream. We
  // therefore estimate the token count from the received CHARACTERS — counting
  // SSE deltas would be wrong (measured: with MTP speculative decoding, vLLM sends
  // several tokens per delta, hence ~2,7x underestimation). The
  // characters/token ratio is auto-calibrated at the end of each generation on the
  // exact `usage`, so it adapts to the model and the language (measured: ~4,5 in
  // French, ~5,0 in English). Refs: updated on every delta without re-render.
  const charsPerTokenRef = useRef(4.8);
  const [liveStats, setLiveStats] = useState<{ tokens: number; tps: number } | null>(null);

  // Refreshes the displayed counter 4x/s during the stream — smooth enough to the eye,
  // without adding a re-render per token (updateLast already does one).
  useEffect(() => {
    if (!streaming) return;
    const id = setInterval(() => {
      // The turn lives outside the page: a page that adopted this stream shows it too.
      const turn = getLiveTurn();
      if (!turn?.start || !turn.chars) return;
      const secs = (performance.now() - turn.start) / 1000;
      const tokens = Math.round(turn.chars / turn.charsPerToken);
      if (secs > 0 && tokens > 0) setLiveStats({ tokens, tps: Number((tokens / secs).toFixed(1)) });
    }, 250);
    return () => clearInterval(id);
  }, [streaming]);
  // Web-search steps of the IN-PROGRESS generation. Without this display,
  // the wait is silent: several tens of seconds during which the
  // model searches and reads, with nothing indicating it.
  const [webSteps, setWebSteps] = useState<WebStep[]>([]);
  // First runtime error reported by the preview (empty = the page runs).
  const [previewError, setPreviewError] = useState("");
  const [currentId, setCurrentId] = useState<string | null>(null);
  // Mirror of `currentId`: the end of a stream runs in its own closure and
  // must know whether the user is STILL looking at the same conversation (see
  // below, "did the thread change during the generation").
  const currentIdRef = useRef<string | null>(null);
  useEffect(() => { currentIdRef.current = currentId; }, [currentId]);

  // The server sends the list's METADATA only (titles for the sidebar, at
  // once). A fresh seed is enough to fill the sidebar; full conversations are
  // fetched on demand when one is opened (see selectConversation).
  const [conversations, setConversations] = useState<Conversation[]>(initial.conversations ?? []);
  const [listLoaded, setListLoaded] = useState(Array.isArray(initial.conversations));
  const [ctxUsed, setCtxUsed] = useState(0);
  // Input/output split of the LAST generation (exact measurement reported
  // by LiteLLM via `usage`): prompt_tokens = what fills the window,
  // completion_tokens = the produced answer. null until a generation happens.
  const [ioTokens, setIoTokens] = useState<{ prompt: number; completion: number } | null>(null);
  // Cumulated tokens of the current conversation (real cost: each request
  // bills prompt + completion, so the sum of `total_tokens` = what is
  // deducted from the budget). Per message, `m.tokens` is the already existing display.
  const [convTokens, setConvTokens] = useState(0);
  useWhoami();
  // Artifact/canvas side-panel: when the assistant writes a file (a substantial
  // code block), it opens on the side automatically instead of being dumped
  // inline — inspired by the Astryx ai-chat template.
  const [artifact, setArtifact] = useState<Artifact | null>(null);
  const artifactResize = useResizable({ defaultSize: 560, minSize: 420, maxSize: 900, autoSaveId: "playground-artifact" });
  // On phones the resizable side panel would crush the chat, so the artifact
  // opens as a fullscreen dialog instead.
  const isNarrow = useIsNarrow();
  // "Watch the document being written live": set when the user clicks the
  // in-progress document card during a document stream. A ref mirrors it so the
  // stream-completion closure can read the current value.
  const [liveDocOpen, setLiveDocOpen] = useState(false);
  // Rendered preview of a generated HTML page, rather than its source code.
  const [htmlPreview, setHtmlPreview] = useState(true);
  // URL of the preview served by the backend. A `srcdoc` iframe inherits the
  // portal's CSP and its inline scripts are blocked: the page displays but
  // nothing responds in it. So we go through a response that carries its own sandbox.
  const [previewUrl, setPreviewUrl] = useState("");
  // Full screen for the panel: essential to watch a generated HTML page,
  // unreadable in a 400 px column.
  const [full, setFull] = useState(false);
  const liveDocOpenRef = useRef(false);
  /** Panel close: leaving full screen returns to the side panel, we only
   *  close the file if we were not in it. */
  const closePanel = () => {
    if (full) { setFull(false); return; }
    setArtifact(null);
    setLiveDocOpen(false);
    // A closed panel stays closed: an in-progress draft must not reopen it
    // behind the user (the ref serves the end-of-stream summary).
    liveDocOpenRef.current = false;
  };
  const openLiveDoc = () => { setLiveDocOpen(true); liveDocOpenRef.current = true; };

  const abortRef = useRef<AbortController | null>(null);
  usePendingFollow(messages, streaming, currentId, currentIdRef, setMessages, setStreaming, abortRef);
  // « Répondre maintenant »: the stop of a long reasoning, then the same turn
  // again WITHOUT thinking (set by answerNow, consumed at the end of runStream).
  const answerNowRef = useRef(false);

  // Dictation: same hook as the Voice and Video pages.
  const dictation = useDictation({ value: input, onChange: setInput, csrf });
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  // Radius of the composer card, in pixels, for the two effects that
  // wrap it (voice halo, border beam).
  //
  // Both libraries can detect it on their own — but on their
  // FIRST CHILD, and `border-beam`'s first child is its OWN
  // `<style>` tag (0 px): measured on 2026-10-01, the beam was therefore drawn with
  // the 16 px fallback in a 28 card, corners visibly squarer than
  // the composer. We read the token rather than hardcoding « 28 » here: it is the
  // same source of truth as the card (`--radius-chat`, `:root` in
  // astryx.css), so a theme that changes radii follows.
  const [composerRadius, setComposerRadius] = useState<number | undefined>(undefined);
  useEffect(() => {
    const px = parseFloat(getComputedStyle(document.documentElement)
      .getPropertyValue("--radius-chat"));
    // DOM read on mount: `getComputedStyle` does not exist at server
    // render, so the value cannot be derived during render. A single
    // setState, once, no cascade — this is the "sync
    // from an external system" case the rule aims to distinguish from render
    // loops. (The directive must IMMEDIATELY precede the code: placed before the
    // comments, it only disabled the first comment line.)
    // eslint-disable-next-line react-hooks/set-state-in-effect
    if (Number.isFinite(px) && px > 0) setComposerRadius(px);
  }, []);

  useEffect(() => {
    // A WAITING guard, not a dead button: the effect replays as soon as the token
    // arrives (`csrf` dependency), so nothing to report to the user.
    if (!csrf) return;
    let cancelled = false;
    (async () => {
      // Old browser-stored history still migrates once. A fresh server seed
      // already carries the titles, so the full list is NOT fetched again on
      // arrival: it only feeds the sidebar and its messages load on demand.
      const migrated = await migrateLegacyConversations(csrf);
      if (fresh.conversations && !migrated) {
        if (!cancelled) setListLoaded(true);
        return;
      }
      const convs = await fetchConversations();
      if (!cancelled) {
        setConversations(convs);
        setListLoaded(true);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [csrf, fresh.conversations]);

  useEffect(() => {
    if (fresh.data) return;
    fetchPlaygroundData()
      .then((data) => {
        setRunningModels(data.running_models);
        setModelLimits(data.model_limits);
        setModelOutputs(data.model_outputs ?? {});
        setModelVision(data.model_vision ?? {});
        setHasKey(data.has_key);
        if (data.running_models.length) setModel(data.running_models[0]);
      })
      .catch(() => {});
  }, [fresh.data]);

  // Targeted open from the home page: ?conv=<id> opens a specific
  // conversation, ?model=<name> preselects the current model. Applied once,
  // once the conversations AND the current models are loaded (the two
  // fetches are in separate effects, the order is not guaranteed).
  const initFromUrlRef = useRef(false);
  const urlListFetchRef = useRef(false);
  /* eslint-disable react-hooks/set-state-in-effect, react-hooks/exhaustive-deps -- one-shot init from the URL */
  useEffect(() => {
    if (initFromUrlRef.current) return;
    const params = new URLSearchParams(window.location.search);
    const convId = params.get("conv");
    const modelName = params.get("model");
    if (!convId && !modelName) return;
    if (runningModels.length === 0) return; // waiting for the models
    if (convId && !listLoaded) return; // waiting for the full conversations
    const conv = convId ? conversations.find((c) => c.id === convId) : undefined;
    // A stale or metadata-only seed may miss the target (e.g. just-migrated
    // conversation): fetch the real list once before giving up, and let the
    // replacement of `conversations` re-run this effect.
    if (convId && !conv && !urlListFetchRef.current) {
      urlListFetchRef.current = true;
      void fetchConversations().then((convs) => {
        setConversations(convs);
        setListLoaded(true);
      }).catch(() => {});
      return;
    }
    initFromUrlRef.current = true;
    if (modelName && runningModels.includes(modelName)) setModel(modelName);
    // `selectConversation` fetches the content when the seed carried only the
    // title (omittedMessages): a deep link must not open an empty thread.
    if (conv) selectConversation(conv);
  }, [conversations, runningModels, listLoaded]);
  /* eslint-enable react-hooks/set-state-in-effect, react-hooks/exhaustive-deps */

  // persist()/runStream() only ever run from event handlers (send/regenerate/edit),
  // never during render, so Date.now()/performance.now() here are safe despite the
  // purity lint rule's conservative render-reachability analysis.
  function persist(msgs: ChatMsg[], convId: string | null, activeModel: string) {
    if (!msgs.length) return convId;
    const title = (msgs.find((m) => m.role === "user")?.content || t("Conversation")).slice(0, 80);
    const item: Conversation = {
       
      id: convId ?? String(Date.now()),
      title,
       
      ts: Date.now(),
      model: activeModel,
      // `hidden` is part of the message: without it, an answer to questions
      // became an ordinary message again on reload, shifting indexes and
      // changing the rendering of the conversation.
      // `truncated` and `isError` travel too, and the server keeps them:
      // without them, an answer cut mid-file passed for COMPLETE
      // after a reload — no more banner, no more « Continuer » button,
      // while the file remained unfinished on screen.
      messages: forSave(msgs),
    };
    // Optimistic on the UI side, then server save in the background: the
    // list must not wait for the network round-trip to update.
    setConversations((prev) => {
      const rest = prev.filter((c) => c.id !== item.id);
      return [item, ...rest];
    });
    // A refused save (413, database unavailable) must not turn into
    // a silently emptied history: we SAY it.
    if (csrf) {
      void persistConversation(csrf, item).then((ok) => {
        if (!ok) showToast({ body: t("Conversation non enregistrée — elle disparaîtra au rechargement."), type: "error" });
      });
    }
    return item.id;
  }

  // Close any open document/file panel — it belongs to the conversation we're
  // leaving, not the one we're opening.
  function closeArtifact() {
    setArtifact(null);
    setLiveDocOpen(false);
  }

  function newConversation() {
    // No re-save here: each generation already saves at its end.
    // Re-saving used to move the conversation to the top of the list on the mere
    // fact of changing it, while the order must reflect the last ACTIVITY.
    // With tabs, « nouvelle conversation » opens a clean tab.
    newTab();
  }

  // Switch to a tab: we freeze the active tab's snapshot then
  // restore the target's. Disabled during a stream (the live state then
  // belongs to the ongoing generation).
  function switchTab(id: string) {
    if (streaming || id === activeTabId || !id) return;
    setTabs((prev) => prev.map((t) =>
      t.id === activeTabId ? { ...t, messages, currentId, model, settings, attachments } : t));
    const target = tabsRef.current.find((t) => t.id === id);
    if (!target) return;
    setMessages(target.messages);
    setCurrentId(target.currentId);
    if (target.model && runningModels.includes(target.model)) setModel(target.model);
    setSettings(target.settings);
    setAttachments(target.attachments);
    setCtxUsed(0);
    setConvTokens(0);
    setEditingIdx(null);
    setIoTokens(null);
    updateQueue([]);
    closeArtifact();
    setActiveTabId(id);
  }

  function newTab() {
    if (streaming) return;
    const id = newTabId();
    setTabs((prev) => [
      ...prev.map((t) => (t.id === activeTabId ? { ...t, messages, currentId, model, settings, attachments } : t)),
      { id, title: "", currentId: null, model, settings, attachments: [], messages: [] },
    ]);
    setActiveTabId(id);
    setMessages([]);
    setCurrentId(null);
    setAttachments([]);
    setEditingIdx(null);
    setCtxUsed(0);
    setConvTokens(0);
    setIoTokens(null);
    updateQueue([]);
    closeArtifact();
  }

  function closeTab(id: string) {
    if (streaming) return;
    const idx = tabsRef.current.findIndex((t) => t.id === id);
    if (idx < 0) return;
    // Title generated on close: we analyze the WHOLE conversation we
    // close (not just its first exchange) to set a reliable title
    // in the history. Silent if the conversation has neither messages nor id.
    const closingTab = tabsRef.current[idx];
    if (closingTab && closingTab.messages.length > 0 && closingTab.currentId) {
      void autoTitle(closingTab.currentId, closingTab.messages, id, closingTab.model);
    }
    const next = tabsRef.current.filter((t) => t.id !== id);
    setTabs(next);
    if (activeTabId !== id) return;
    const fallback = next[Math.min(idx, next.length - 1)];
    if (fallback) {
      setMessages(fallback.messages);
      setCurrentId(fallback.currentId);
      if (fallback.model && runningModels.includes(fallback.model)) setModel(fallback.model);
      setSettings(fallback.settings);
      setAttachments(fallback.attachments);
      setCtxUsed(0);
      setConvTokens(0);
      setEditingIdx(null);
      setIoTokens(null);
      updateQueue([]);
      closeArtifact();
      setActiveTabId(fallback.id);
    } else {
      const nest = newTabId();
      setTabs([{ id: nest, title: "", currentId: null, model, settings, attachments: [], messages: [] }]);
      setActiveTabId(nest);
      setMessages([]);
      setCurrentId(null);
      setAttachments([]);
      setEditingIdx(null);
      setCtxUsed(0);
      setConvTokens(0);
      setIoTokens(null);
      updateQueue([]);
      closeArtifact();
    }
  }

  function selectConversation(conv: Conversation) {
    // The history list is BOUNDED: beyond a byte budget, the
    // server only carried the metadata (`omitted_messages`). We fetch
    // the content when we really open it — without this detour, the
    // conversation would open on an empty thread, which is worse than the latency
    // we save.
    if (conv.omittedMessages) {
      void fetchConversation(conv.id).then((complete) => {
        if (complete) {
          setConversations((prev) => prev.map((c) => (c.id === complete.id ? complete : c)));
          applyConversation(complete);
        } else {
          showToast({ body: t("Cette conversation n'a pas pu être chargée."), type: "error" });
        }
      });
      return;
    }
    applyConversation(conv);
  }

  /** Applies a conversation to the displayed thread (open from the history). */
  function applyConversation(conv: Conversation) {
    // Same: opening a conversation does not modify it, so it must not
    // move it up nor rewrite the one we leave.
    setMessages(conv.messages.map(fromSaved));
    setCurrentId(conv.id);
    setEditingIdx(null);
    // The active tab carries this conversation (title in the tab bar).
    // Read from a ref: a deep link opened from a fresh seed resolves while the
    // first-render closure still sees the empty `activeTabId`.
    const tabId = activeTabIdRef.current;
    setTabs((prev) => prev.map((t) => (t.id === tabId ? { ...t, title: conv.title, currentId: conv.id } : t)));
    if (conv.model && runningModels.includes(conv.model)) setModel(conv.model);
    setCtxUsed(0);
    setConvTokens(0);
    setIoTokens(null);
    updateQueue([]);
    closeArtifact();
  }

  function deleteConversation(id: string) {
    setConversations((prev) => prev.filter((c) => c.id !== id));
    if (csrf) {
      // Deletion is optimistic on screen, but a server refusal is
      // SAID: otherwise the conversation came back on reload, as if the click
      // had done nothing.
      void removeConversation(csrf, id).then((ok) => {
        if (!ok) {
          showToast({
            body: t("Suppression impossible — la conversation est conservée."),
            type: "error",
          });
        }
      });
    }
    if (id === currentId) setCurrentId(null);
  }

  // Star/pin a conversation (browser preference, sorted first).
  function togglePinned(id: string) {
    setPinnedIds((prev) => {
      const next = prev.includes(id) ? prev.filter((p) => p !== id) : [...prev, id];
      savePinnedIds(next);
      return next;
    });
  }

  // Snippets: saves the current prompt, inserts, deletes.
  function saveSnippet() {
    const content = input.trim();
    if (!content) return;
     
    const snip: Snippet = { id: String(Date.now()), label: content.slice(0, 60), content };
    setSnippets((prev) => { const next = [...prev, snip]; saveSnippets(next); return next; });
  }
  function deleteSnippet(id: string) {
    setSnippets((prev) => { const next = prev.filter((s) => s.id !== id); saveSnippets(next); return next; });
  }
  function insertSnippet(content: string) {
    setInput(content);
    setSnippetsOpen(false);
  }

  // Auto-title: asks the model for a short title, then renames the conversation.
  async function genTitle() {
    if (busyTitle || !messages.length || !currentId) return;
    setBusyTitle(true);
    try {
      const res = await sendJSON<{ title?: string; error?: string }>("/api/playground/title", csrf, { model, messages: withoutImages(messages) });
      const title = res?.title;
      const conv = conversations.find((c) => c.id === currentId);
      if (title && conv) {
        setConversations((prev) => prev.map((c) => (c.id === currentId ? { ...c, title } : c)));
        setTabs((prev) => prev.map((t) => (t.currentId === currentId || t.id === activeTabId ? { ...t, title } : t)));
        void persistConversation(csrf, { ...conv, title });
      }
    } finally {
      setBusyTitle(false);
    }
  }

  // Summary: condenses the conversation, displayed in a copyable dialog.
  async function genSummary() {
    if (!messages.length) return;
    setSummary(t("Génération en cours…"));
    setSummaryOpen(true);
    try {
      const res = await sendJSON<{ summary?: string; error?: string }>("/api/playground/summarize", csrf, { model, messages: withoutImages(messages) });
      if (res.summary) setSummary(res.summary);
      else setSummary(res.error ? tServer(res.error, t) : t("Impossible de générer le résumé."));
    } catch {
      setSummary(t("Impossible de générer le résumé."));
    }
  }

  // Auto-title triggered on the first answer: short summary generated by the
  // model, propagated live to the history + the tab, without a reload.
  async function autoTitle(convId: string, msgs: ChatMsg[], tabId: string, modelForTitle?: string) {
    if (!csrf) {
      showToast({ body: t("Session incomplète — recharge la page."), type: "error" });
      return;
    }
    const titleModel = modelForTitle || model;
    try {
      const res = await sendJSON<{ title?: string; error?: string }>("/api/playground/title", csrf, { model: titleModel, messages: withoutImages(msgs) });
      const title = res?.title;
      if (!title) return;
      setConversations((prev) => prev.map((c) => (c.id === convId ? { ...c, title } : c)));
      setTabs((prev) => prev.map((t) => (t.id === tabId || t.currentId === convId ? { ...t, title, currentId: convId } : t)));
      const item: Conversation = {
        id: convId, title,
         
        ts: Date.now(), model: titleModel,
        messages: forSave(msgs),
      };
      void persistConversation(csrf, item);
    } catch {
      // silent: we keep the provisional title (start of the prompt)
    }
  }

  // Renaming a generated file: applies the new name (persisted per
  // conversation) and closes the edit. The title updates in the chat card,
  // the panel and the download name.
  function renamedTitle(a: Artifact): string {
    return artifactRenames[artifactRenameKey(currentId, a)] ?? a.title;
  }
  function commitArtifactRename(a: Artifact, title: string) {
    const clean = title.trim();
    if (clean) {
      const key = artifactRenameKey(currentId, a);
      setArtifactRenames((prev) => {
        const next = { ...prev, [key]: clean };
        saveArtifactRenames(next);
        return next;
      });
    }
    setRenamingArtifact(false);
  }

  const [shared, setShared] = useState(false);
  // Snippets / reusable prompts (browser library).
  const [snippetsOpen, setSnippetsOpen] = useState(false);
  const [snippets, setSnippets] = useState<Snippet[]>([]);
  // Skills: base skills + those created by the user.
  const [skills, setSkills] = useState<Skill[]>(BASE_SKILLS);
  const [skillCreatorOpen, setSkillCreatorOpen] = useState(false);
  const [editingSkill, setEditingSkill] = useState<Skill | null>(null);
  const customSkills = skills.filter((s) => !s.builtin);
  // The package skill attached to the next message (sent as `skill`).
  const [invokedSkill, setInvokedSkill] = useState<string | null>(null);

  // Opens the creator (edit if an existing skill is provided) and
  // closes the « / » menu so as not to stack modal + menu.
  function openSkillCreator(skill?: Skill) {
    setEditingSkill(skill ?? null);
    setSkillCreatorOpen(true);
    setInput("");
  }

  function addCustomSkill(s: Skill) {
    const custom = [...customSkills, s];
    saveCustomSkills(custom);
    setSkills([...BASE_SKILLS, ...custom]);
  }

  // Edit: we replace the skill with the same id (the others stay).
  function updateCustomSkill(s: Skill) {
    const custom = customSkills.map((c) => (c.id === s.id ? s : c));
    saveCustomSkills(custom);
    setSkills([...BASE_SKILLS, ...custom]);
  }

  function deleteCustomSkill(id: string) {
    const custom = customSkills.filter((s) => s.id !== id);
    saveCustomSkills(custom);
    setSkills([...BASE_SKILLS, ...custom]);
  }

  // Selecting a skill: we put its (localized) prompt into the input
  // and, if it has one, apply its system prompt to the model (flagging
  // that the provenance becomes « compétence »).
  function selectSkill(s: Skill) {
    if (s.pkg) {
      setInvokedSkill(s.alias);
      setInput("");
      return;
    }
    setInput(t(s.prompt));
    const sp = s.systemPrompt;
    if (sp) {
      setSettings((prev) => ({ ...prev, system: sp }));
      setSystemProvenance("skill");
    }
  }

  // Auto-title + summary (generated by the model, billed to the budget).
  const [summaryOpen, setSummaryOpen] = useState(false);
  const [summary, setSummary] = useState("");
  const [busyTitle, setBusyTitle] = useState(false);
  // « contexte » panel: what the model sees (system, files, tokens).
  const [ctxOpen, setCtxOpen] = useState(false);
  // Renaming generated files: persisted map (convId::kind::titre → name).
  const [artifactRenames, setArtifactRenames] = useState<Record<string, string>>({});

  // Browser-stored preferences (settings, pinned conversations, snippets,
  // custom skills, file renames), applied once hydrated: a layout effect runs
  // before the first paint, so nothing flashes back from the defaults.
  /* eslint-disable react-hooks/set-state-in-effect -- one-shot sync from localStorage */
  useLayoutEffect(() => {
    const r = loadSettings();
    restoredSettings.current = r;
    setSettings(r.settings);
    setSystemProvenance(r.provenance);
    setPinnedIds(loadPinnedIds());
    setSnippets(loadSnippets());
    setSkills([...BASE_SKILLS, ...loadCustomSkills()]);
    setArtifactRenames(loadArtifactRenames());
  }, []);
  /* eslint-enable react-hooks/set-state-in-effect */
  const [renamingArtifact, setRenamingArtifact] = useState(false);
  const [renameArtifactValue, setRenameArtifactValue] = useState("");

  // Export (Markdown/JSON) of the loaded conversation.
  async function exportConversation(conv: ExportConversation, fmt: "md" | "json") {
    let full = conv;
    // Sidebar rows from a fresh seed carry metadata only: exporting them
    // without hydrating would write an empty conversation.
    if (conv.omittedMessages && conv.id) {
      const complete = await fetchConversation(conv.id);
      if (!complete) {
        showToast({ body: t("Cette conversation n'a pas pu être chargée."), type: "error" });
        return;
      }
      full = { title: conv.title, model: complete.model || conv.model, messages: complete.messages };
    }
    const name = slugify(convTitleFallback(full.messages, t("Conversation")));
    if (fmt === "json") downloadText(`${name}.json`, convAsJson(full), "application/json");
    else downloadText(`${name}.md`, convAsMarkdown(full, t), "text/markdown");
  }

  // Read-only share link: we create the snapshot then copy the URL.
  // Renaming a conversation (title derived from the 1st message by default).
  function startRename(id: string, title: string) {
    setRenamingId(id);
    setRenameValue(title || t("Conversation"));
  }
  function commitRename(id: string) {
    const title = (renameValue.trim().slice(0, 120) || t("Conversation"));
    setConversations((prev) => prev.map((c) => (c.id === id ? { ...c, title } : c)));
    const conv = conversations.find((c) => c.id === id);
    setRenamingId(null);
    if (!csrf || !conv) return;
    // Renaming an unopened row from a metadata-only seed must not POST
    // messages=[] and wipe the stored conversation: hydrate first.
    if (conv.omittedMessages) {
      void fetchConversation(id).then((complete) => {
        if (!complete) {
          showToast({ body: t("Cette conversation n'a pas pu être chargée."), type: "error" });
          return;
        }
        setConversations((prev) => prev.map((c) => (c.id === id ? { ...complete, title } : c)));
        void persistConversation(csrf, { ...complete, title });
      });
      return;
    }
    void persistConversation(csrf, { ...conv, title });
  }

  const showToast = useToast();

  async function shareConversation(id: string) {
    if (!csrf) {
      showToast({ body: t("Session incomplète — recharge la page."), type: "error" });
      return;
    }
    try {
      const res = await sendJSON<{ ok: boolean; token: string; error?: string }>("/conversations/share", csrf, { client_id: id });
      if (!res?.ok || !res.token) {
        showToast({ body: t("Partage impossible :") + " " + tServer(res?.error || "erreur", t), type: "error" });
        return;
      }
      const url = `${window.location.origin}/c/${res.token}`;
      // navigator.clipboard requires a secure context (HTTPS): on the LAN over
      // HTTP it does not exist — we fall back to execCommand, and as a last
      // resort we DISPLAY the link rather than fail silently.
      try {
        await navigator.clipboard.writeText(url);
      } catch {
        const ta = document.createElement("textarea");
        ta.value = url;
        ta.style.position = "fixed";
        ta.style.opacity = "0";
        document.body.appendChild(ta);
        ta.select();
        const ok = document.execCommand("copy");
        document.body.removeChild(ta);
        if (!ok) {
          window.prompt(t("Copiez le lien de partage :"), url);
          setShared(true);
          setTimeout(() => setShared(false), 2500);
          return;
        }
      }
      setShared(true);
      showToast({ body: t("Lien de partage copié (lecture seule, réservé aux connectés).") });
      setTimeout(() => setShared(false), 2500);
    } catch {
      showToast({ body: t("Partage impossible : le serveur n'a pas répondu."), type: "error" });
    }
  }

  /** Reads a TEXT file as an attachment (content inlined into the message).
   *
   *  Three explicit refusals, because all three were silent:
   *  a binary (image, PDF, archive) went to the model as mojibake; a
   *  too large file was announced by a blocking native `alert()`; and a
   *  read failure (`FileReader.onerror`, vanished file, disk) said
   *  nothing at all. The refusal is a message in the UI, not a console.
   */
  function handleFiles(files: FileList | null) {
    if (!files) return;
    let nbImages = attachments.filter((a) => a.image).length;
    for (const file of Array.from(files)) {
      const ext = file.name.slice(file.name.lastIndexOf(".")).toLowerCase();
      if (IMAGE_EXTENSIONS.includes(ext) || file.type.startsWith("image/")) {
        if (!modelVision[model]) {
          showToast({ body: t("« {name} » : ce modèle ne lit pas les images.").replace("{name}", file.name), type: "error" });
          continue;
        }
        if (nbImages >= IMAGES_PER_MESSAGE) {
          showToast({ body: t("4 images au plus par message."), type: "error" });
          continue;
        }
        if (file.size > IMAGE_SOURCE_MAX_BYTES) {
          showToast({ body: t("« {name} » dépasse 25 Mo.").replace("{name}", file.name), type: "error" });
          continue;
        }
        nbImages++;
        prepareImage(file)
          .then((url) => setAttachments((prev) => [...prev, { name: file.name, content: "", image: url }]))
          .catch((e: unknown) => showToast({
            body: (e instanceof Error && e.message === "canevas"
              ? t("« {name} » est trop grande (plus de 2 Mo) et ce navigateur bloque sa réduction : réduis-la avant de la joindre.")
              : t("« {name} » n'a pas pu être lu.")).replace("{name}", file.name),
            type: "error",
          }));
        continue;
      }
      if (!ATTACH_EXTENSIONS.includes(ext)) {
        showToast({ body: t("« {name} » : seuls les fichiers texte sont acceptés.").replace("{name}", file.name), type: "error" });
        continue;
      }
      if (file.size > MAX_ATTACHMENT_BYTES) {
        showToast({ body: t("« {name} » dépasse 96 Ko — trop gros pour le contexte.").replace("{name}", file.name), type: "error" });
        continue;
      }
      const reader = new FileReader();
      reader.onload = () => {
        setAttachments((prev) => [...prev, { name: file.name, content: String(reader.result) }]);
      };
      reader.onerror = () => {
        showToast({ body: t("« {name} » n'a pas pu être lu.").replace("{name}", file.name), type: "error" });
      };
      reader.readAsText(file);
    }
    if (fileInputRef.current) fileInputRef.current.value = "";
  }

  // Drag-and-drop on the PAGE: without a handler, the browser navigates to the
  // dropped file and the thread disappears. We accept the drop
  // anywhere in the conversation. The ref avoids re-subscribing on every render.
  const handleFilesRef = useRef<(f: FileList | null) => void>(() => {});
  useEffect(() => { handleFilesRef.current = handleFiles; });
  useEffect(() => {
    function onDropFiles(e: DragEvent) {
      if (!e.dataTransfer?.files?.length) return;
      e.preventDefault();
      handleFilesRef.current(e.dataTransfer.files);
    }
    function onHover(e: DragEvent) {
      if (e.dataTransfer?.types?.includes("Files")) e.preventDefault();
    }
    window.addEventListener("dragover", onHover);
    window.addEventListener("drop", onDropFiles);
    return () => {
      window.removeEventListener("dragover", onHover);
      window.removeEventListener("drop", onDropFiles);
    };
  }, []);

  async function runStream(nextMessages: ChatMsg[], override?: { reasoning?: boolean; voice?: boolean; retried?: boolean }) {
    if (!model) {
      setMessages([...nextMessages, { role: "assistant", content: t("Aucun modèle actif.") }]);
      return;
    }
    setStreaming(true);
    setWebSteps([]);
    setQueueInfo(null);
    // New send: the reader wants to see the answer arrive, we rearm the tracking.
    scrollToBottom();
    // « quand un texte est lancé je veux garder la barre latérale, là il la fait
    // disparaitre »: a DOCUMENT draft shows up in the panel from the very first
    // word, the way writing a code file already does — before, `liveDocOpen`
    // only became true on a click on the chat card, and for the whole draft the
    // panel stayed absent (or stuck on the previous file). The state remains
    // that of the user's WILL: « Fermer » during the draft sets it back to false
    // and nothing reopens it, the « Ouvrir le document en cours de rédaction »
    // card sets it back to true. On phones there is no panel: the text then
    // scrolls in the chat.
    const docWriting =
      isDocTask(nextMessages[nextMessages.length - 1]?.content ?? "") && !isNarrow;
    setLiveDocOpen(docWriting);
    liveDocOpenRef.current = docWriting;
    const controller = new AbortController();
    abortRef.current = controller;
    const turnLive = beginLiveTurn(currentId, controller, charsPerTokenRef.current);
     
    const startTs = Date.now();
    const withPlaceholder = [...nextMessages, { role: "assistant", content: "", ts: startTs } as ChatMsg];
    setMessages(withPlaceholder);

     
    const t0 = performance.now();
    setLiveStats(null);
    let tf: number | null = null;
    let acc = "";
    let reason = "";
    // The content as the model streamed it: a thought it WROTE into it
    // (« <think>… ») is moved to the reasoning block (splitInlineThink).
    let rawContent = "";
    let inlineThought = "";
    let beforeContent: string | null = null;   // notices received before the content
    const allReasoning = () => [reason, inlineThought].filter(Boolean).join("\n\n");
    let reasoningStart: number | null = null;   // 1er fragment de pensée
    let thoughtEnd: number | null = null;     // 1er fragment de réponse
    let usage: { total_tokens?: number; completion_tokens?: number; prompt_tokens?: number } | undefined;

    // Files the server's edit tools changed during this turn (one entry per
    // file, last version wins).
    const fileEdits: EditedFile[] = [];
    // A skill package attached from the « / » menu applies to THIS turn only.
    const skillForTurn = invokedSkill;
    setInvokedSkill(null);
    const updateLast = () => {
      // Published for a page that adopts this stream (see usePendingFollow).
      turnLive.text = acc;
      turnLive.reasoning = allReasoning();
      setMessages((prev) => {
        const copy = [...prev];
        copy[copy.length - 1] = { role: "assistant", content: acc, reasoning: allReasoning(), ts: copy[copy.length - 1]?.ts , reasoningMs: reasoningStart ? Math.round((thoughtEnd ?? performance.now()) - reasoningStart) : undefined, fileEdits: fileEdits.length ? [...fileEdits] : undefined };
        return copy;
      });
    };

    let isError = false;
    let truncated = false;
    let wasAborted = false;
    // Set when the answer falls into a loop: we stop the stream ourselves.
    let loopHit = false;
    // The conversation's id as soon as the checkpoint creates it (see below).
    let liveId: string | null = currentId;
    let checkpoint: number | undefined;
    try {
      // We remove the "asking questions" capability ONLY on the turn that
      // immediately follows answers — where the model would be tempted to chain
      // question upon question instead of answering.
      // Before, this test swept the WHOLE conversation (`some`): as soon as we had
      // answered once, the model could never ask for details again,
      // even much later on an unrelated request. Hence the impression
      // that it "charged ahead" while it was still asking questions at the start of
      // the conversation (measured: 16 vague requests out of 18 lead to a
      // question, and 0 out of 9 precise requests).
      const last = nextMessages[nextMessages.length - 1];
    // Is this turn a resume (« Continuer » button or automatic resume)?
    const resuming = isResume(last);
      const alreadyAsked = !!last?.hidden;
      const askSettings = {
        ...settings,
        ...override,
        // The output ceiling cannot exceed the loaded model's window.
        // The backend already lowers it to what remains; here we avoid sending a
        // value that makes sense for no current model.
        // Bounded by the OUTPUT reserve, not the window (see model_outputs).
        maxTokens: modelOutputs[model]
          ? Math.min(settings.maxTokens, modelOutputs[model])
          : settings.maxTokens,
        // Order and VOLUME matter: measured on 12 vague requests, the model
        // asks a question 11 times out of 12 with the questions instruction alone,
        // 7 times out of 12 when adding naming and editing, and 3 times out of 12 if
        // the questions instruction goes last. So we keep the questions
        // AT THE TOP, a naming reduced to one sentence, and the edit instruction
        // only when a file already exists — before that, it is useless.
        // On a RESUME turn, neither questions nor edit protocol: the model
        // had precisely answered with a truncated ```edit block instead of finishing
        // the file, leaving the user with nothing.
        system: (override?.voice
          ? [settings.system.trim(), VOICE_INSTRUCTION]
          : resuming
          ? [settings.system.trim(), RESUME_INSTRUCTION]
          : [
              settings.system.trim(),
              alreadyAsked ? "" : ASK_INSTRUCTION,
              NAME_INSTRUCTION,
              filesUntil(nextMessages, nextMessages.length - 1, t).size ? REWRITE_INSTRUCTION : "",
              COMPLETENESS_INSTRUCTION,
            ]
        ).filter(Boolean).join("\n\n"),
      };
      // Checkpoint: the answer so far is saved while it streams, flagged
      // `pending`. Leaving the page does not stop the stream, but the page
      // would otherwise come back empty until the end — a visit elsewhere
      // and back finds the text where it was, and follows it (see the poll).
      checkpoint = window.setInterval(() => {
        if (!csrf || (!acc && !allReasoning())) return;
        const live: ChatMsg[] = [...nextMessages, {
          role: "assistant", content: acc, reasoning: allReasoning() || undefined,
          ts: startTs, pending: true,
        }];
        void persistConversation(csrf, {
          id: liveId ?? String(startTs),
          title: (nextMessages.find((m) => m.role === "user")?.content || t("Conversation")).slice(0, 80),
          ts: Date.now(),
          model,
          messages: forSave(live),
        });
        liveId = liveId ?? String(startTs);
        turnLive.convId = liveId;
      }, CHECKPOINT_MS);
      await streamChat(
        csrf,
        model,
        recentImages(nextMessages, MAX_IMAGES_PER_REQUEST).map((m, k, all) => ({
          role: m.role,
          content: override?.retried && k === all.length - 1 && m.role === "user" ? m.content + VOICE_NUDGE : m.content,
          images: m.images,
        })),
        askSettings,
        controller.signal,
        (delta) => {
          if (delta.usage) usage = delta.usage;
          if (delta.truncated) truncated = true;
          if (delta.notice) {
            // System notice (quota exceeded…): translated HERE according to the
            // interface language, not server-side.
            acc += (acc ? "\n\n" : "") + noticeText(delta.notice, t);
            updateLast();
          }
          if (delta.queue) setQueueInfo(delta.queue);
          if (delta.fileEdit) {
            const { name, content } = delta.fileEdit;
            const k = fileEdits.findIndex((f) => f.name === name);
            if (k >= 0) fileEdits[k] = { name, content };
            else fileEdits.push({ name, content });
            updateLast();
          }
          if (delta.webStep) {
            const e = delta.webStep;
            // A "finished" step replaces its announcement, it is not added.
            // The portail can send an EMPTY frame ({}) when a tool refused
            // before doing anything: no step, therefore nothing to replace —
            // without this guard `etape.endsWith` threw and the answer was
            // lost as a network error.
            setWebSteps((previousSteps) => {
              const base = (e.step ?? "").endsWith("_done") ? previousSteps.slice(0, -1) : previousSteps;
              return [...base, e].slice(-6);
            });
          }
          if (delta.reasoningChunk) {
            if (tf === null) tf = performance.now();
            if (reasoningStart === null) reasoningStart = performance.now();
            if (turnLive.start === null) turnLive.start = tf;
            turnLive.chars += delta.reasoningChunk.length;
            reason += delta.reasoningChunk;
            updateLast();
          }
          if (delta.contentChunk) {
            if (tf === null) tf = performance.now();
            if (thoughtEnd === null) thoughtEnd = performance.now();
            if (turnLive.start === null) turnLive.start = tf;
            turnLive.chars += delta.contentChunk.length;
            if (beforeContent === null) beforeContent = acc;
            rawContent += delta.contentChunk;
            const split = splitInlineThink(rawContent);
            inlineThought = split.thought;
            acc = beforeContent + split.answer;
            if (!loopHit && isLooping(acc)) {
              loopHit = true;
              controller.abort();
            }
            updateLast();
          }
        },
        // A spoken turn edits no file: no files, no edit tools.
        override?.voice ? [] : [...filesUntil(nextMessages, nextMessages.length - 1, t)].map(([name, f]) => ({ name, content: f.content })),
        skillForTurn ?? undefined,
      );
    } catch (e) {
      if ((e as Error)?.name === "AbortError") {
        wasAborted = true; // Deliberate stop (Stop button): not an error.
      } else {
        isError = true;
        if (!acc) acc = t("Erreur réseau.");
      }
    }
    if (!isError && !wasAborted && !acc && !allReasoning()) {
      isError = true;
      acc = t("Le modèle n'a renvoyé aucune réponse.");
    }

     
    window.clearInterval(checkpoint);
    if (loopHit) acc += "\n\n" + t("⚠ Réponse arrêtée : le modèle répétait les mêmes lignes en boucle.");
    const te = performance.now();
    const finalMessages = [...nextMessages];
    if (acc || reason) {
      const gen = tf ? (te - tf) / 1000 : 0;
      const tokens = usage?.completion_tokens;
      // Auto-calibration: the true token count is known here, we derive the
      // real characters/token ratio of this model/language so the estimate
      // of the NEXT generation is right. Bounded so that a degenerate
      // answer (1 token, 500 characters) does not skew the display for good.
      const producedChars = acc.length + reason.length;
      if (tokens && producedChars > 0) {
        charsPerTokenRef.current = Math.min(12, Math.max(1.5, producedChars / tokens));
      }
      finalMessages.push({
        role: "assistant",
        content: trimAfterAsk(acc),
        truncated: truncated,
        reasoning: allReasoning(),
        reasoningMs: reasoningStart ? Math.round((thoughtEnd ?? te) - reasoningStart) : undefined,
        tokens,
        tokensPerSec: tokens && gen > 0 ? Number((tokens / gen).toFixed(1)) : undefined,
        ttft: tf ? Number(((tf - t0) / 1000).toFixed(2)) : undefined,
        ts: startTs,
        isError,
        fileEdits: fileEdits.length ? fileEdits : undefined,
      });
    }
    // Did the THREAD change during the generation? Loading another conversation
    // from the history (or switching tab) is not blocked — it is
    // legitimate — but the end of the stream then rewrote `messages` AND `currentId`
    // with the values captured at START: we brutally jumped back to the old
    // conversation, the partial answer added on top, and the active tab
    // kept the other one's title. We always save the answer in the right
    // place (no loss), we only repaint the screen if we are still there.
    const sameThread = currentIdRef.current === currentId;
    if (sameThread) setMessages(finalMessages);
    // If the assistant wrote a file, or wrote a document in reply to a document
    // task, surface the last one in the side panel automatically.
    const lastUser = [...nextMessages].reverse().find((mm) => mm.role === "user");
    // A clarifying question is never a document/file artifact — leave the panel closed.
    const produced = parseAsk(acc)
      ? []
      : parseArtifacts(closedContent(acc), isDocTask(lastUser?.content ?? ""), t, lastUser?.content ?? "",
          (name) => filesUntil(nextMessages, nextMessages.length - 1, t).get(name)?.content).artifacts;
    if (produced.length && sameThread) {
      const lastArt = produced[produced.length - 1];
      // A code file opens on its own; a document opens automatically only if the
      // user was already watching it being written live (otherwise it stays a
      // card in the chat that they can click open).
      if (lastArt.kind === "code" || liveDocOpenRef.current) setArtifact(lastArt);
    }
    // A file edited by the tools shows its NEW version in the panel: the
    // panel kept the version it had opened before the edit, so the change was
    // invisible unless the file was reopened from its card.
    if (!produced.length && fileEdits.length && sameThread) {
      const last = fileEdits[fileEdits.length - 1];
      setArtifact({ kind: "code", title: last.name, lang: langFromName(last.name), content: last.content });
    }
    liveDocOpenRef.current = false;
    const total = usage?.total_tokens;
    if (total && sameThread) {
      setCtxUsed(total);
      setConvTokens((p) => p + total);
    }
    if (sameThread && (typeof usage?.prompt_tokens === "number" || typeof usage?.completion_tokens === "number")) {
      setIoTokens({ prompt: usage?.prompt_tokens ?? 0, completion: usage?.completion_tokens ?? 0 });
    }
    const savedId = persist(finalMessages, liveId, model);
    if (sameThread) {
      setCurrentId(savedId ?? null);
      // The active tab immediately carries this conversation (even before
      // the auto-title answers), so that closing/switching stays consistent.
      setTabs((prev) => prev.map((t) => (t.id === activeTabId ? { ...t, currentId: savedId ?? null } : t)));
    }
    // (Auto-title on close only — we analyze the full conversation
    // for a reliable history title; see closeTab.)
    setStreaming(false);
    setQueueInfo(null);
    setLiveStats(null);
    abortRef.current = null;
    endLiveTurn(turnLive);
    if (answerNowRef.current) {
      answerNowRef.current = false;
      void runStream(nextMessages, { reasoning: false });
      return;
    }
    // A spoken turn that came back EMPTY is asked once more on its own: in a
    // conversation, « Le modèle n'a renvoyé aucune réponse » read aloud is a
    // dead end (seen on qwen38-27b, 2026-10-13).
    if (override?.voice && !override.retried && isError && !wasAborted && !rawContent.trim() && !reason) {
      void runStream(nextMessages, { ...override, retried: true });
      return;
    }
    // The model dropped mid-file: we chain on our own. Seen in
    // production — a large HTML file stopped mid-expression without
    // anything indicating it, and everything had to be asked again. The token
    // ceiling had nothing to do with it: the model hands back too early.
    // `isError` does NOT rule out a resume: the most frequent cut is precisely
    // an error — the stream breaks along the way on a generation of several
    // minutes, and the text already received stops mid-word. This is exactly the
    // case where resuming on our own is most valuable. Only a REQUESTED stop (Stop
    // button) forbids the resume.
    // Aborted turn (announcement without the follow-up): we REDO the turn instead of
    // resuming it — there is nothing to extend, the answer never started.
    if (!wasAborted && abortedTurn(finalMessages[finalMessages.length - 1])) {
      if (resumesRef.current < MAX_AUTO_RESUMES) {
        resumesRef.current += 1;
        setResume(resumesRef.current);
        void runStream(nextMessages);
        return;
      }
    }
    // `incompleteMessage` below already evaluates `fileLeftOpen`: we keep
    // its result instead of recomputing it two lines below (each call
    // re-reads the whole message, resumes included).
    const lastIdx = finalMessages.length - 1;
    const leftOpen = !wasAborted
      && fileLeftOpen(finalMessages, lastIdx, t);
    if (!wasAborted
        && (leftOpen || abandonDeclare(finalMessages[lastIdx]?.content ?? ""))) {
      if (resumesRef.current < MAX_AUTO_RESUMES) {
        resumesRef.current += 1;
        setResume(resumesRef.current);
        // File left OPEN: we extend it to the next character. File
        // CLOSED but abbreviated by the model's own admission: extending it would
        // produce content after the last line of an already closed file — what is
        // needed is a full rewrite request.
        const continuation = leftOpen ? FULL_RESUME_PROMPT : FULL_PROMPT;
        void runStream([...finalMessages, {
          role: "user", content: continuation,
           
          ts: Date.now(), hidden: true,
        }]);
        return;
      }
      // Too many resumes in a row: the banner and the button take over.
    }
    resumesRef.current = 0;
    setResume(0);
    // Messages were queued during this generation: they go out
    // now, with no manual validation. Explicit base (finalMessages):
    // messagesRef is not yet resynchronized in this same tick.
    if (queuedRef.current.length) dispatchQueued(finalMessages);
  }

  // A turn spoken in the voice mode: an ordinary message of this
  // conversation, answered without thinking (it would keep the user waiting
  // in silence) and with the spoken-answer instruction.
  function sendVoice(text: string) {
    if (streaming || !text.trim()) return;
    const nextMessages: ChatMsg[] = [...messages, { role: "user", content: text.trim(), ts: Date.now() }];
    setMessages(nextMessages);
    void runStream(nextMessages, { reasoning: false, voice: true });
  }

  function send(value: string) {
    const text = value.trim();
    if (!text && !attachments.length) return;
    // The key may meanwhile have been created from the settings box: we
    // re-check here rather than leave the banner (and the failure) lingering.
    // One extra request, and only in the broken state.
    if (hasKey === false) {
      void fetchPlaygroundData().then((d) => setHasKey(d.has_key)).catch(() => {});
    }
    // Sending ends dictation: the message goes out with what has been
    // transcribed so far, and no still-in-flight pass will rewrite the
    // field once it's been cleared.
    dictation.cancel();
    const files = attachments.filter((f) => !f.image);
    let images: string[] | undefined = attachments.flatMap((f) => (f.image ? [f.image] : []));
    // The model may have changed since the attachment: we do not send images
    // it would not read (the server would drop them anyway).
    if (images.length && !modelVision[model]) {
      showToast({ body: t("Ce modèle ne lit pas les images : elles n'ont pas été envoyées."), type: "error" });
      images = [];
    }
    if (!images.length) images = undefined;
    if (!text && !files.length && !images) return;
    let full = text;
    if (files.length) {
      full =
        (text ? text + "\n\n" : "") +
        files.map((f) => "```" + f.name + "\n" + f.content + "\n```").join("\n\n");
    }
    const attachmentCount = files.length || undefined;
    // Mid-generation, the message goes to the queue (validated by the
    // « Envoyer » button of its bubble) instead of being silently lost.
    if (streaming) {
       
      updateQueue([...queuedRef.current, { content: full, text, attachmentCount, images, ts: Date.now() }]);
      setInput("");
      setAttachments([]);
      return;
    }
    const nextMessages: ChatMsg[] = [
      // In inline edit: we rebranch from the edited message — we keep
      // everything that precedes it, we replace this message + the rest with the
      // new version.
      ...(editingIdx !== null ? messages.slice(0, editingIdx) : messages),
       
      { role: "user", content: full, ts: Date.now(), attachmentCount, images },
    ];
    setMessages(nextMessages);
    setInput("");
    setAttachments([]);
    setEditingIdx(null);
    void runStream(nextMessages);
  }

  // « Envoyer » on a row: do not wait for the current answer to end.
  // We move this message to the head of the queue then interrupt the generation —
  // its start is kept, exactly as with Stop. The send itself is done by
  // the end of runStream (the abort is asynchronous: reading state here would
  // lose the partial answer).
  function sendQueuedNow(idx: number) {
    const q = queuedRef.current;
    if (!q[idx]) return;
    updateQueue([q[idx], ...q.filter((_, i) => i !== idx)]);
    if (streaming) {
      abortRef.current?.abort();
      return;
    }
    dispatchQueued();
  }

  // « Modifier »: the message comes out of the queue and goes back into the composer.
  // We put back `content` (not the raw text) so as not to silently lose the
  // attached files that were inlined into it.
  function editQueued(idx: number) {
    const m = queuedRef.current[idx];
    if (!m) return;
    updateQueue(queuedRef.current.filter((_, i) => i !== idx));
    setInput(m.content);
  }

  function dispatchQueued(base?: ChatMsg[]) {
    const q = queuedRef.current;
    if (!q.length) return;
    updateQueue([]);
    const msgs: ChatMsg[] = q.map((m) => ({ role: "user", content: m.content, ts: m.ts, attachmentCount: m.attachmentCount, images: m.images }));
    const nextMessages = [...(base ?? messagesRef.current), ...msgs];
    setMessages(nextMessages);
    void runStream(nextMessages);
  }

  function discardQueued(idx: number) {
    updateQueue(queuedRef.current.filter((_, i) => i !== idx));
  }

  // Answer a clarifying question the model asked (clicking an option, or the
  // free-text "Other"): send the chosen answer as a user message and continue.
  function answer(text: string) {
    if (streaming) return;
    const t2 = text.trim();
    if (!t2) return;
    // `hidden`: the answers go to the model but are not shown in the chat — the
    // user's choices already live in the (now locked) question card.
     
    const nextMessages: ChatMsg[] = [...messages, { role: "user", content: t2, ts: Date.now(), hidden: true }];
    setMessages(nextMessages);
    void runStream(nextMessages);
  }

  /** Asks again for the WHOLE file when the model only returned a snippet. */
  function requestFullFile(name: string) {
    if (streaming) return;
    const nextMessages: ChatMsg[] = [
      ...messages,
      { role: "user",
        content: `Renvoie le fichier ${name} EN ENTIER, du début à la fin, `
          + "avec la correction intégrée. Un seul bloc de code, aucun extrait, "
          + "aucune ligne omise, pas de « ... » ni de commentaire du type "
          + "« reste inchangé ».",
         
        ts: Date.now(), hidden: true },
    ];
    setMessages(nextMessages);
    void runStream(nextMessages);
  }

  /** Resumes an answer cut by the token ceiling, without redoing it. */
  function continueTurn() {
    if (streaming || !messages.length) return;
    const nextMessages: ChatMsg[] = [
      ...messages,
      { role: "user",
        content: FULL_RESUME_PROMPT,
         
        ts: Date.now(), hidden: true },
    ];
    setMessages(nextMessages);
    void runStream(nextMessages);
  }

  /** The delivered file does not run: we ask again for a complete version.
   *
   * Definitely NOT a resume: the cut is not at the end, it is in the middle
   * (a never-closed block). Adding text after it would change nothing.
   */
  function redoFile(name: string) {
    if (streaming || !messages.length) return;
    const nextMessages: ChatMsg[] = [
      ...messages,
      { role: "user",
        content: `Le fichier \`${name}\` ne fonctionne pas : son JavaScript ne compile pas `
          + "(« Unexpected end of input » — un bloc n'est jamais refermé), donc la page reste "
          + "vide. Renvoie le fichier COMPLET et corrigé, en entier, du début à la fin, "
          + "sous le même nom. Vérifie que chaque accolade et chaque parenthèse est refermée.",
         
        ts: Date.now(), hidden: true },
    ];
    setMessages(nextMessages);
    void runStream(nextMessages);
  }

  /** The preview raised an error: we ask again for the fixed file, in full. */
  function fixError(name: string, message: string) {
    if (streaming || !messages.length) return;
    const nextMessages: ChatMsg[] = [
      ...messages,
      { role: "user",
        content: `Le fichier \`${name}\` s'ouvre mais ne fonctionne pas. Le navigateur `
          + `signale : « ${message} ». Corrige la cause exacte de cette erreur `
          + "(vérifie notamment que les fonctions appelées existent bien dans la version "
          + "de bibliothèque que tu utilises) et renvoie le fichier COMPLET corrigé, "
          + "en entier, sous le même nom.",
         
        ts: Date.now(), hidden: true },
    ];
    setMessages(nextMessages);
    void runStream(nextMessages);
  }

  function stop() {
    abortRef.current?.abort();
  }

  // A reasoning that drags on (784 s for a compose, 2026-10-12): stop it and
  // answer the same question straight away, without thinking. The partial
  // reasoning is dropped — the template cannot resume a cut thought.
  function answerNow() {
    if (!streaming || answerNowRef.current) return;
    answerNowRef.current = true;
    abortRef.current?.abort();
  }

  function regenerate() {
    if (streaming || !messages.length) return;
    const last = messages[messages.length - 1];
    const base = last.role === "assistant" ? messages.slice(0, -1) : messages;
    if (base.length && base[base.length - 1].role === "user") void runStream(base);
  }

  // Editing a PAST message, in place: the conversation stays displayed, the
  // content goes back into the input, and sending will rebranch from that point
  // (the edited message + the rest are replaced, not truncated on display).
  function editMessage(i: number) {
    if (streaming) return;
    const m = messages[i];
    if (!m || m.role !== "user") return;
    setEditingIdx(i);
    setInput(m.content);
    setAttachments((m.images ?? []).map((u, k) => ({ name: `image-${k + 1}.jpg`, content: "", image: u })));
  }


  const max = modelLimits[model] || 32768;
  // A single character sum and a single estimate per render:
  // `estimateTokens` was called TWICE with the same arguments, and the
  // breakdown below redid the same sum a third time.
  let contentChars = input.length;
  for (const m of messages) contentChars += m.content.length;
  for (const a of attachments) contentChars += a.image ? IMAGE_WEIGHT_CHARS : a.content.length;
  for (const m of messages) contentChars += (m.images?.length ?? 0) * IMAGE_WEIGHT_CHARS;
  const isTokens = Math.round((settings.system.length + contentChars) / 4);
  // Input / output: the window fills with INPUT tokens (prompt: system
  // + history + message + files) and OUTPUT tokens (the generated
  // answer). Exact measurement of the last generation (LiteLLM usage) when it
  // exists; otherwise a chars/4 estimate of the current input.
  const used = Math.max(ctxUsed, isTokens);
  const inTokens = ioTokens?.prompt ?? isTokens;
  const outTokens = ioTokens?.completion ?? 0;
  // Content breakdown for « Fenêtre de contexte »: system prompt vs
  // messages/files (same chars/4 estimate). The backend does not provide the
  // per-segment count, so we estimate the relative share — faithful enough to
  // visualize what occupies the window.
  const systemTokens = Math.round(settings.system.length / 4);
  const contentTokens = Math.round(contentChars / 4);
  const totalEstimate = Math.max(1, systemTokens + contentTokens);
  const sysPct = Math.round((systemTokens / totalEstimate) * 100);
  const msgPct = 100 - sysPct;
  const ctxLevel: "accent" | "warning" | "error" =
    used / max >= 0.95 ? "error" : used / max >= 0.8 ? "warning" : "accent";

  // Every version of every file (cards « v2 », the panel's tabs and version
  // picker). Keyed on the message COUNT while streaming: the answer being
  // written is left out, so the thread is not re-walked for every token.
  const settledKey = streaming ? messages.length : messages;
  const versions = useMemo(
    () => fileVersions(streaming ? messages.slice(0, -1) : messages, t),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [settledKey, t],
  );
  // « Silent » waits read as a hang (TTFT 36-50 s behind other sessions):
  // when the model is shared, the indicator says so. One session busy is
  // usually our own request — nothing to explain then.
  const waitLabel = queueInfo && queueInfo.busy >= 2
    ? (queueInfo.busy >= queueInfo.total
        ? t("Toutes les sessions du modèle sont occupées ({busy}/{total}) : ta demande attend une place…")
        : t("Le modèle répond aussi à d'autres conversations ({busy}/{total} sessions) : la réponse peut tarder…"))
        .replace("{busy}", String(queueInfo.busy)).replace("{total}", String(queueInfo.total))
    : undefined;
  // The document panel: file being written, last finished file, live
  // document, else the pinned artifact. Pure derivation, kept in
  // `_lib/playground-panel`; the preview effect below reads two of its
  // values, so the effect itself stays here and its order is unchanged.
  const {
    liveCode, lastFinished, showLive, panelIsCode, panelTitle, panelSubtitle, panelContent,
    panelLang, panelIsHtml, panelDownloadName, panelDownloadMime, canRenamePanel,
    pinned, chosen, pinnedVersions, versionIdx, showChanges,
  } = derivePanel({
    messages, streaming, isNarrow, artifact, liveDocOpen, panelChoice, versions, t, renamedTitle,
  });
  const changeLines = useMemo(
    () => (showChanges && pinnedVersions
      ? hunks(diffLines(pinnedVersions[versionIdx - 1].content, pinnedVersions[versionIdx].content))
      : null),
    [showChanges, pinnedVersions, versionIdx],
  );
  // Publishes the page to preview as soon as its content changes. External write
  // (network) followed by a state update AFTER the await: no cascading
  // render. Nothing is published while no preview is being watched.
  useEffect(() => {
    let cancelled = false;
    if (!panelIsHtml || !htmlPreview || !panelContent) {
      // Deferred reset: updating state in the BODY of the effect
      // would trigger a cascading render.
      void Promise.resolve().then(() => { if (!cancelled) setPreviewUrl(""); });
      return () => { cancelled = true; };
    }
    void sendJSON<{ ok: boolean; id?: string }>("/playground/preview", csrf, { html: panelContent })
      .then((r) => {
        if (cancelled || !r.ok || !r.id) return;
        setPreviewError("");            // new page: we start from a clean state
        setPreviewUrl(`/playground/preview/${r.id}`);
      })
      .catch(() => {});
    return () => { cancelled = true; };
  }, [panelIsHtml, htmlPreview, panelContent, csrf]);

  // The preview reports its runtime errors. A page can be perfectly
  // well-formed and do nothing — wrong library version, non-existent
  // method — and no text analysis can see it. Only execution
  // says so, and the preview is what executes.
  // Legitimate preview windows. The iframe has an OPAQUE origin (sandbox without
  // allow-same-origin), so `e.origin` is « null » and proves nothing: without
  // checking `e.source`, any window holding a reference to
  // this page (frame, `window.opener`) could inject a fake error
  // message — displayed in a Banner, then sent back to the model via « Corriger ».
  // A WeakSet covers BOTH preview iframes (they are not necessarily
  // mounted exclusively depending on the layout) and retains nothing.
  const windowsPreview = useRef(new WeakSet<Window>());
  const previewRef = useCallback((el: HTMLIFrameElement | null) => {
    const w = el?.contentWindow;
    if (w) windowsPreview.current.add(w);
  }, []);

  useEffect(() => {
    function onMessageEvent(e: MessageEvent) {
      if (!e.source || !windowsPreview.current.has(e.source as Window)) return;
      const d = e.data as { dgxPreviewError?: unknown } | null;
      const msg = d && typeof d.dgxPreviewError === "string" ? d.dgxPreviewError : null;
      if (!msg) return;
      // Content produced by the generated page: never interpreted, only displayed.
      setPreviewError((previousSteps) => previousSteps || msg.slice(0, 300));
    }
    window.addEventListener("message", onMessageEvent);
    return () => window.removeEventListener("message", onMessageEvent);
  }, []);
  // Auto-follow the document while it streams into the panel; show a "jump to
  // bottom" button when the reader scrolls up and leaves the live tail.
  const {
    setRef: panelScrollRef,
    showButton: showPanelJump,
    onScroll: onPanelScroll,
    scrollToBottom: panelJumpDown,
  } = useStickToBottom(panelContent, showLive);
  // Time-of-day greeting for the first message (Claude-style). « soir » from 18h.
  // Hydration-safe: the server's choice is used while hydrating, then the
  // visitor's own clock (another time zone than the server's must not be a
  // hydration mismatch).
  const evening = useSyncExternalStore(noSubscription, isEvening, () => serverEvening ?? isEvening());
  const greeting = evening ? t("Bonsoir, comment allez-vous ?") : t("Bonjour, comment allez-vous ?");
  // First message: we center the composer with the greeting above.
  const isFirstEmpty = messages.length === 0 && !isSettingsOpen && !streaming;

  // Rotating placeholder: a few texts that rotate (including the « / » trick
  // to call a skill). The timer is independent of rendering: it simply
  // advances the index in PLACEHOLDER_TEXTS.
  const [placeholderIdx, setPlaceholderIdx] = useState(0);
  useEffect(() => {
    const id = setInterval(() => setPlaceholderIdx((i) => (i + 1) % PLACEHOLDER_TEXTS.length), 5000);
    return () => clearInterval(id);
  }, []);
  const placeholderText = t(PLACEHOLDER_TEXTS[placeholderIdx] ?? PLACEHOLDER_TEXTS[0]);

  // « /compétence » mode: as soon as the input starts with a « / », we show
  // the skills menu. The text after « / » acts as a filter.
  const slashQuery = input.startsWith("/") ? input.slice(1).trim().toLowerCase() : null;

  // Special « / » commands: /skill-creator (or /create, /new) opens the
  // skill creator and clears the input. Detected on typing (onChange),
  // not in an effect, to respect the react-hooks/set-state-in-effect rule.
  function handleInput(v: string) {
    const cmd = v.startsWith("/") ? v.slice(1).trim().toLowerCase() : null;
    if (cmd && SLASH_CREATE_COMMANDS.includes(cmd)) {
      openSkillCreator();
      return;
    }
    setInput(v);
  }

  // Filtered skills (for keyboard navigation + the menu): base then created.
  // The packages are fetched the first time « / » opens the menu.
  const pkgSkills = useSkillPackages(slashQuery !== null);
  const baseHits = useMemo(
    () => (slashQuery !== null ? skills.filter((s) => s.builtin && skillMatches(s, slashQuery)) : []),
    [skills, slashQuery],
  );
  const customHits = useMemo(
    () => (slashQuery !== null
      ? [...skills.filter((s) => !s.builtin && skillMatches(s, slashQuery)),
         ...pkgSkills.filter((s) => skillMatches(s, slashQuery))]
      : []),
    [skills, pkgSkills, slashQuery],
  );
  // Row 0 = « créer » card, rows 1..n = skills (base then created).
  const skillHits = useMemo(() => [...baseHits, ...customHits], [baseHits, customHits]);
  const menuRows = 1 + skillHits.length;

  // Highlighted row in the menu (0 = « Créer un skill », 1..n = skills).
  const [skillSel, setSkillSel] = useState(1);
  useEffect(() => {
    // We move the highlight back to the first skill on every filter
    // change (sync from the input state, legitimate case allowed by the lint).
    if (slashQuery !== null) {
      /* eslint-disable react-hooks/set-state-in-effect */
      setSkillSel(1);
      /* eslint-enable react-hooks/set-state-in-effect */
    }
  }, [slashQuery]);

  // Keyboard navigation handler, kept up to date on every render via a ref:
  // the listener effect only depends on the menu being open, with no unstable
  // dependencies (recreated functions / arrays), hence 0 exhaustive-deps warnings.
  const onMenuKeyRef = useRef<(e: KeyboardEvent) => void>(() => {});
  useEffect(() => {
    onMenuKeyRef.current = (e: KeyboardEvent) => {
      // No skill matches the filter: this is not a command,
      // it is a message that STARTS with « / » (a file path, a
      // command from another tool…). The menu is then just a « créer un
      // skill » row, and Enter opened the creator WHILE CLEARING THE INPUT: the
      // written message was destroyed without a word. We no longer touch the
      // keyboard in this case — Enter sends, as for any message.
      if (!skillHits.length) return;
      if (e.key === "ArrowDown") {
        e.preventDefault();
        e.stopPropagation();
        setSkillSel((s) => Math.min(s + 1, menuRows - 1));
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        e.stopPropagation();
        setSkillSel((s) => Math.max(s - 1, 0));
      } else if (e.key === "Escape") {
        // Escape NEVER clears the input: it used to "close" the menu, but
        // the menu has no state of its own (it follows the input text), so the
        // key erased everything that was typed. We leave it to the composer.
        e.stopPropagation();
      } else if (e.key === "Enter") {
        const sel = Math.min(skillSel, menuRows - 1);
        if (sel === 0) {
          // The « créer un skill » row is only reachable by keyboard with ↑/↓
          // when skills exist: we no longer open it by accident.
          e.preventDefault();
          e.stopPropagation();
          openSkillCreator();
        } else {
          const s = skillHits[sel - 1];
          if (!s) return;
          e.preventDefault();
          e.stopPropagation();
          selectSkill(s);
        }
      }
    };
  });

  useEffect(() => {
    if (slashQuery === null) return;
    function onMenuKey(e: KeyboardEvent) {
      onMenuKeyRef.current(e);
    }
    // CAPTURE-PHASE listener on the window to beat the input (otherwise
    // ↑/↓ re-reads the history and Enter sends the message).
    window.addEventListener("keydown", onMenuKey, true);
    return () => window.removeEventListener("keydown", onMenuKey, true);
  }, [slashQuery]);
  const effectiveSel = Math.min(skillSel, menuRows - 1);

  // « composer » node reused both in the bottom-anchored layout (ongoing
  // conversation) and centered on the first message. Bottom bar: Attacher (left),
  // model selector + mic/send button (right).
  const composerNode = (
    <PlaygroundComposer
      input={input}
      handleInput={handleInput}
      send={send}
      stop={stop}
      streaming={streaming}
      editingIdx={editingIdx}
      setEditingIdx={setEditingIdx}
      setInput={setInput}
      hasKey={hasKey}
      openSettings={openSettings}
      queued={queued}
      editQueued={editQueued}
      sendQueuedNow={sendQueuedNow}
      discardQueued={discardQueued}
      mode={mode}
      dictation={dictation}
      openVoice={() => setVoiceOpen(true)}
      composerRadius={composerRadius}
      placeholderText={placeholderText}
      attachments={attachments}
      setAttachments={setAttachments}
      handleFiles={handleFiles}
      fileInputRef={fileInputRef}
      fileAccept={modelVision[model] ? `${ATTACH_ACCEPT},${IMAGE_ACCEPT}` : ATTACH_ACCEPT}
      modelVision={modelVision}
      model={model}
      setModel={setModel}
      runningModels={runningModels}
      slashQuery={slashQuery}
      invokedSkill={invokedSkill}
      setInvokedSkill={setInvokedSkill}
      baseHits={baseHits}
      customHits={customHits}
      effectiveSel={effectiveSel}
      selectSkill={selectSkill}
      openSkillCreator={openSkillCreator}
      deleteCustomSkill={deleteCustomSkill}
      viewedImage={viewedImage}
      setViewedImage={setViewedImage}
      isNarrow={isNarrow}
      setSnippetsOpen={setSnippetsOpen}
      setSkillCreatorOpen={setSkillCreatorOpen}
      setCtxOpen={setCtxOpen}
      used={used}
      max={max}
      hasMessages={messages.length > 0}
    />
  );

  // Everything the two document-panel layouts need, gathered in one plain
  // object (same values as before the extraction — see the derivations above).
  const panelProps: DocumentPanelProps = {
    panelIsCode,
    panelTitle,
    panelSubtitle,
    panelContent,
    panelLang,
    panelIsHtml,
    panelDownloadName,
    panelDownloadMime,
    showLive,
    canRenamePanel,
    renamingArtifact,
    renameArtifactValue,
    setRenamingArtifact,
    setRenameArtifactValue,
    pinned,
    commitArtifactRename,
    htmlPreview,
    setHtmlPreview,
    previewUrl,
    previewError,
    streaming,
    fixError,
    previewRef,
    panelScrollRef,
    onPanelScroll,
    showPanelJump,
    panelJumpDown,
    onClose: () => {
      setArtifact(null);
      setLiveDocOpen(false);
      liveDocOpenRef.current = false;
    },
    artifactResize,
    setFull,
    closePanel,
    // One tab per file of the conversation, once there are several.
    fileTabs: !showLive && pinned?.kind === "code" && versions.size > 1
      ? [...versions.keys()].map((name) => ({ name, label: renamedTitle({ kind: "code", title: name, lang: "", content: "" }) }))
      : [],
    activeFile: pinned?.kind === "code" ? pinned.title : null,
    onSelectFile: (name: string) => {
      const list = versions.get(name);
      const last = list?.[list.length - 1];
      if (last) setArtifact({ kind: "code", title: name, lang: last.lang, content: last.content });
    },
    versionCount: pinnedVersions?.length ?? 0,
    versionIdx,
    onSelectVersion: (idx: number) => setPanelChoice({ of: pinned, idx, changes: chosen?.changes ?? false }),
    showChanges,
    setShowChanges: (v: boolean) => setPanelChoice({ of: pinned, idx: Math.max(versionIdx, 0), changes: v }),
    changeLines,
  };

  return (
    <Layout
      height="fill"
      padding={6}
      // The voice mode covers THIS area, not the window: the app's sidebar
      // stays reachable (2026-10-13).
      className="playground-root"
      header={
        <LayoutHeader hasDivider>
          <HStack hAlign="between" vAlign="center" wrap="wrap" gap={3}>
            {/* Title only: the one-line pitch under it repeated what the page
                shows and cost a header row on every visit. */}
            <Heading level={2}>{t("Playground")}</Heading>
            <PlaygroundActions
              streaming={streaming}
              newConversation={newConversation}
              setHistoryOpen={setHistoryOpen}
              exportConversation={exportConversation}
              messages={messages}
              model={model}
              shared={shared}
              currentId={currentId}
              shareConversation={shareConversation}
              toggleSettings={toggleSettings}
              busyTitle={busyTitle}
              genTitle={genTitle}
              genSummary={genSummary}
              setCtxOpen={setCtxOpen}
              fileCount={versions.size}
              setFilesOpen={setFilesOpen}
            />
          </HStack>
        </LayoutHeader>
      }
      content={
        <LayoutContent padding={0} isScrollable={false}>
          {/* VStack (flex column) gives ChatLayout the flex parent its own flex:1
              needs to fill the remaining height — LayoutContent renders display:block,
              so without this wrapper ChatLayout's flex:1 is a no-op.
              No scrollRef → ChatLayout is self-scrolling: its OWN root becomes the
              overflow:auto container and its dock uses position:sticky. Sticky is
              what actually keeps the composer pinned to the bottom during scroll —
              fixed-via-transform (tried earlier) turns out to behave like absolute
              positioning for descendants inside the same scrolling flow, so it drifts
              upward as the container scrolls (confirmed by instrumenting the DOM
              mid-stream). Since ChatLayout's own root is now full width (no
              `contentWidth` on the outer Layout — that's what narrowed it before and
              pushed the scrollbar to the middle of the page), its native scrollbar
              lands at the true right edge; density="spacious" narrows just the
              message column and composer to a shared 800px reading width. */}
          <HStack height="100%">
          <StackItem size="fill">
          <VStack height="100%">
          <ThreadTabs
            tabs={tabs}
            activeTabId={activeTabId}
            streaming={streaming}
            switchTab={switchTab}
            closeTab={closeTab}
            newTab={newTab}
          />
          {isFirstEmpty ? (
            <PlaygroundEmptyState greeting={greeting} composer={composerNode} />
          ) : (
            <PlaygroundChat
              composer={composerNode}
              followBottomSetRef={followBottomSetRef}
              showScrollDown={showScrollDown}
              scrollToBottom={scrollToBottom}
              greeting={greeting}
              messages={messages}
              streaming={streaming}
              liveCode={liveCode}
              isNarrow={isNarrow}
              webSteps={webSteps}
              editingIdx={editingIdx}
              liveStats={liveStats}
              resume={resume}
              model={model}
              renamedTitle={renamedTitle}
              versions={versions}
              waitLabel={waitLabel}
              onAnswerNow={answerNow}
              onAnswer={answer}
              onRequestFullFile={requestFullFile}
              onRedoFile={redoFile}
              onContinue={continueTurn}
              onRegenerate={regenerate}
              onEditMessage={editMessage}
              onOpenImage={setViewedImage}
              setArtifact={setArtifact}
              setRenamingArtifact={setRenamingArtifact}
              onOpenLiveDoc={openLiveDoc}
            />
          )}
          </VStack>
          </StackItem>
          {(artifact || showLive || lastFinished) && !isNarrow && (
            <DocumentPanel {...panelProps} />
          )}
          {/* Playground settings: a FIXED overlay anchored under the gear. No
              focus trap, no hidden element to reveal: opening triggers NO
              scrolling — the chat stays exactly where it is. */}
          {isSettingsOpen && settingsPos && (
            <SettingsOverlay
              settingsPos={settingsPos}
              setIsSettingsOpen={setIsSettingsOpen}
              settings={settings}
              setSettings={setSettings}
              context={modelOutputs[model]}
              systemProvenance={systemProvenance}
              setSystemProvenance={setSystemProvenance}
            />
          )}
          {voiceOpen && (
            <VoiceMode
              messages={messages}
              streaming={streaming}
              model={model}
              csrf={csrf}
              onSend={sendVoice}
              onInterrupt={stop}
              onClose={() => setVoiceOpen(false)}
            />
          )}
          <FilesDialog
            isOpen={filesOpen}
            onClose={() => setFilesOpen(false)}
            versions={versions}
            title={(name) => renamedTitle({ kind: "code", title: name, lang: "", content: "" })}
            archiveName={convTitleFallback(messages, t("Conversation"))}
            onOpen={(a) => { setArtifact(a); setRenamingArtifact(false); }}
          />
          <PlaygroundHistoryPanel
            historyOpen={historyOpen}
            setHistoryOpen={setHistoryOpen}
            conversations={conversations}
            histQuery={histQuery}
            setHistQuery={setHistQuery}
            currentId={currentId}
            renamingId={renamingId}
            setRenamingId={setRenamingId}
            renameValue={renameValue}
            setRenameValue={setRenameValue}
            commitRename={commitRename}
            pinnedIds={pinnedIds}
            togglePinned={togglePinned}
            startRename={startRename}
            selectConversation={selectConversation}
            exportConversation={exportConversation}
            shareConversation={shareConversation}
            deleteConversation={deleteConversation}
          />
          <SnippetsDialog
            snippetsOpen={snippetsOpen}
            setSnippetsOpen={setSnippetsOpen}
            input={input}
            saveSnippet={saveSnippet}
            snippets={snippets}
            insertSnippet={insertSnippet}
            deleteSnippet={deleteSnippet}
          />
          <SkillCreator
            open={skillCreatorOpen}
            onOpenChange={(o) => {
              setSkillCreatorOpen(o);
              if (!o) setEditingSkill(null);
            }}
            initial={editingSkill}
            customSkills={customSkills}
            onSave={(s) => (editingSkill ? updateCustomSkill(s) : addCustomSkill(s))}
            onDelete={deleteCustomSkill}
          />
          <SummaryDialog summaryOpen={summaryOpen} setSummaryOpen={setSummaryOpen} summary={summary} />
          <ContextDialog
            ctxOpen={ctxOpen}
            setCtxOpen={setCtxOpen}
            used={used}
            max={max}
            inTokens={inTokens}
            outTokens={outTokens}
            hasIo={!!ioTokens}
            sysPct={sysPct}
            msgPct={msgPct}
            ctxLevel={ctxLevel}
            model={model}
            convTokens={convTokens}
            systemPrompt={settings.system}
            attachments={attachments}
          />
          {(artifact || showLive) && (isNarrow || full) && (
            <DocumentPanelFullscreen {...panelProps} />
          )}
          </HStack>
        </LayoutContent>
      }
    />
  );
}
