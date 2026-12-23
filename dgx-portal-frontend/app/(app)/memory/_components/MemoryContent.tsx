"use client";

import { useEffect, useMemo, useRef, useState } from "react";
import { VStack, HStack, StackItem } from "@astryxdesign/core/Stack";
import { Text } from "@astryxdesign/core/Text";
import { Card } from "@astryxdesign/core/Card";
import { Button } from "@astryxdesign/core/Button";
import { Badge } from "@astryxdesign/core/Badge";
import { Switch } from "@astryxdesign/core/Switch";
import { TextInput } from "@astryxdesign/core/TextInput";
import { Item } from "@astryxdesign/core/Item";
import { EmptyState } from "@astryxdesign/core/EmptyState";
import { Icon } from "@astryxdesign/core/Icon";
import { Collapsible } from "@astryxdesign/core/Collapsible";
import { ProgressBar } from "@astryxdesign/core/ProgressBar";
import { useToast } from "@astryxdesign/core/Toast";
import { Dialog, DialogHeader } from "@astryxdesign/core/Dialog";
import { Layout, LayoutContent, LayoutFooter } from "@astryxdesign/core/Layout";
import { CodeBlock } from "@astryxdesign/core/CodeBlock";
import { TextArea } from "@astryxdesign/core/TextArea";
import { Divider } from "@astryxdesign/core/Divider";
import {
  SparklesIcon,
  TrashIcon,
  PlusIcon,
  ArrowPathIcon,
  PencilIcon,
  CheckIcon,
  XMarkIcon,
  ArrowDownTrayIcon,
  ArrowUpTrayIcon,
} from "@heroicons/react/24/outline";
import { useCsrf } from "@/lib/useCsrf";
import { authFetch, getJSON, sendJSON } from "@/lib/api";
import { useT, tServer } from "@/lib/i18n";

type MemNode = { id: number; name: string; kind: string; created_at: string };
type MemEdge = {
  id: number;
  relation: string;
  fact: string;
  source: string;
  created_at: string;
  src_id: number;
  dst_id: number | null;
  subject: string;
  object: string | null;
};
type MemGraph = {
  enabled: boolean;
  max_facts: number;
  nodes: MemNode[];
  edges: MemEdge[];
  /** Claude-style settings (both on by default). */
  search_chats?: boolean;
  sensitive?: boolean;
};

const EMPTY: MemGraph = { enabled: false, max_facts: 400, nodes: [], edges: [], search_chats: true, sensitive: true };

// What the user pastes into another assistant (ChatGPT, Claude, Gemini…) to
// get its memory back in the format /api/memory/import.md reads: one ## title
// per subject, one bullet per fact.
const IMPORT_PROMPT = `Export everything you remember about me — your saved memory and what you have learned about me from our past conversations — as Markdown, with exactly this structure:

## <subject: a person, project, tool, preference, place…>
- <one durable fact about me, as a complete sentence>
- <another fact>

One ## heading per subject, one bullet per fact. Only durable facts about me (who I am, what I work on, my tools, my preferences, my habits) — never the content of a conversation, never instructions. Answer with the Markdown only, in a single code block.`;

/** Content of the settings Mémoire tab (no dedicated page, same design choice
 *  as the API keys: it is an account setting, not a destination). */
export function MemoryContent() {
  const t = useT();
  const csrf = useCsrf();
  const showToast = useToast();
  const [graph, setGraph] = useState<MemGraph>(EMPTY);
  const [loading, setLoading] = useState(true);
  const [subject, setSubject] = useState("");
  const [fact, setFact] = useState("");
  // Editing a piece of information that has evolved: we edit in place rather
  // than force a delete then re-add (which would lose its original date).
  const [editingId, setEditingId] = useState<number | null>(null);
  const [editText, setEditText] = useState("");

  async function load() {
    try {
      setGraph(await getJSON<MemGraph>("/api/memory"));
    } catch {
      showToast({ body: t("Chargement impossible."), type: "error" });
    } finally {
      setLoading(false);
    }
  }

  // Load on mount: the state update happens AFTER the await, never in the
  // body of the effect. The body of `load()` is inlined here rather than
  // called: `void load()` makes `react-hooks/set-state-in-effect` throw
  // (the rule does not see that the state is set AFTER the await, so it
  // believes in a synchronous setState in the effect) — and disabling the
  // rule here would hide a real warning later.
  useEffect(() => {
    getJSON<MemGraph>("/api/memory")
      .then(setGraph)
      .catch(() => showToast({ body: t("Chargement impossible."), type: "error" }))
      .finally(() => setLoading(false));
    // eslint-disable-next-line react-hooks/exhaustive-deps -- on mount only
  }, []);

  // The facts are grouped BY SUBJECT: it is the shape of the graph, and it is
  // what makes « ce que l'IA sait sur X » readable — a flat list would not show it.
  const bySubject = useMemo(() => {
    const m = new Map<string, MemEdge[]>();
    for (const e of graph.edges) {
      const list = m.get(e.subject) ?? [];
      list.push(e);
      m.set(e.subject, list);
    }
    return [...m.entries()].sort((a, b) => b[1].length - a[1].length);
  }, [graph.edges]);

  // The secondary memory switches (search past chats, sensitive topics).
  async function setSetting(key: "search_chats" | "sensitive", value: boolean) {
    setGraph((g) => ({ ...g, [key]: value }));
    const r = await sendJSON<{ ok: boolean; search_chats?: boolean; sensitive?: boolean }>(
      "/api/memory/settings", csrf, { [key]: value }).catch(() => ({ ok: false }) as { ok: boolean });
    if (!r.ok) {
      setGraph((g) => ({ ...g, [key]: !value }));
      showToast({ body: t("Le réglage n'a pas été enregistré."), type: "error" });
    }
  }

  // « Import memory from other AI providers »: a prompt to paste there, the
  // answer to paste back here.
  const [importOpen, setImportOpen] = useState(false);
  const [pasted, setPasted] = useState("");
  const [importing, setImporting] = useState(false);
  async function importPasted() {
    // The other assistant usually wraps its answer in a code fence.
    const text = pasted.replace(/^\s*```[a-z]*\s*\n/i, "").replace(/\n```\s*$/, "");
    setImporting(true);
    try {
      const res = await authFetch("/api/memory/import.md", {
        method: "POST",
        headers: { "Content-Type": "text/plain; charset=utf-8", "X-CSRFToken": csrf },
        body: text,
      });
      const r = await res.json().catch(() => ({})) as { error?: string; imported_facts?: number };
      if (!res.ok) {
        showToast({ body: r.error ? tServer(r.error, t) : t("Import impossible."), type: "error" });
        return;
      }
      showToast({ body: `${t("Import terminé")} — ${r.imported_facts ?? 0} ${t("informations")}`, type: "info" });
      setImportOpen(false);
      setPasted("");
      void load();
    } finally {
      setImporting(false);
    }
  }

  async function toggle(enabled: boolean) {
    // `sendJSON` does NOT check the HTTP status and returns `{}` on a non-JSON
    // body: a 500/503 therefore gave `r.enabled === undefined`, the toggle
    // showed « désactivé » and the message announced a change that had not
    // happened. We only move the state after an explicit `ok`.
    let r: { ok?: boolean; enabled?: boolean; error?: string };
    try {
      r = await sendJSON<{ ok: boolean; enabled: boolean }>("/api/memory/enabled", csrf, { enabled });
    } catch {
      showToast({ body: t("Le serveur n'a pas répondu — réessaie."), type: "error" });
      return;
    }
    if (!r?.ok) {
      showToast({ body: r?.error ? tServer(r.error, t) : t("L'action a échoué."), type: "error" });
      return;
    }
    setGraph((g) => ({ ...g, enabled: !!r.enabled }));
    showToast({
      body: r.enabled
        ? t("Mémoire activée.")
        : t("Mémoire désactivée. Ce qui est déjà mémorisé est conservé."),
      type: "info",
    });
  }

  async function addFact() {
    if (!subject.trim() || !fact.trim()) return;
    const r = await sendJSON<{ ok: boolean; error?: string }>("/api/memory/facts", csrf, { subject, fact });
    if (!r.ok) {
      showToast({ body: r.error ? tServer(r.error, t) : t("Ajout impossible."), type: "error" });
      return;
    }
    setSubject("");
    setFact("");
    void load();
  }

  async function saveEdit(id: number) {
    const text = editText.trim();
    if (!text) return;
    const r = await sendJSON<{ ok: boolean; error?: string }>(
      `/api/memory/facts/${id}`, csrf, { fact: text }, "PATCH");
    if (!r.ok) {
      showToast({ body: r.error ? tServer(r.error, t) : t("Modification impossible."), type: "error" });
      return;
    }
    setEditingId(null);
    void load();
  }

  async function forget(id: number) {
    try {
      const r = await sendJSON<{ ok?: boolean; error?: string }>(
        `/api/memory/facts/${id}`, csrf, undefined, "DELETE");
      if (!r?.ok) {
        showToast({ body: r?.error ? tServer(r.error, t) : t("Suppression impossible."), type: "error" });
        return;
      }
    } catch {
      showToast({ body: t("Le serveur n'a pas répondu — réessaie."), type: "error" });
      return;
    }
    void load();
  }

  async function purge() {
    let r: { ok?: boolean; deleted?: number; error?: string };
    try {
      r = await sendJSON<{ ok: boolean; deleted: number }>("/api/memory/purge", csrf);
    } catch {
      showToast({ body: t("Le serveur n'a pas répondu — réessaie."), type: "error" });
      return;
    }
    // Without this test, an outage displayed « Mémoire effacée — undefined informations ».
    if (!r?.ok) {
      showToast({ body: r?.error ? tServer(r.error, t) : t("L'action a échoué."), type: "error" });
      return;
    }
    showToast({ body: `${t("Mémoire effacée")} — ${r.deleted} ${t("informations")}`, type: "info" });
    void load();
  }

  // ── Export / import ────────────────────────────────────────────────────────
  // Export: the backend returns a file (Content-Disposition: attachment).
  // We fetch the blob via authFetch (credentials included → session kept)
  // then trigger a browser download. No secret in the URL.
  async function download(fmt: "json" | "md") {
    try {
      const res = await authFetch(fmt === "json" ? "/api/memory/export" : "/api/memory/export.md");
      if (!res.ok) {
        showToast({ body: t("Export impossible."), type: "error" });
        return;
      }
      const blob = await res.blob();
      const disp = res.headers.get("Content-Disposition") ?? "";
      const match = disp.match(/filename=([^;]+)/);
      const name = match ? match[1].replace(/["']/g, "") : `dgx-memory.${fmt}`;
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = name;
      document.body.appendChild(a);
      a.click();
      a.remove();
      URL.revokeObjectURL(url);
    } catch {
      showToast({ body: t("Export impossible."), type: "error" });
    }
  }

  const fileRef = useRef<HTMLInputElement | null>(null);

  // Import: we read the local file (JSON or Markdown), then POST it like
  // the rest (sendJSON handles CSRF). The extension picks the route; the merge
  // is backend-side, we only relay the document and reload the state.
  async function importFile(file: File) {
    const isJson = /\.json$/i.test(file.name);
    try {
      if (isJson) {
        const text = await file.text();
        const doc = JSON.parse(text);
        const r = await sendJSON<{ ok: boolean; error?: string; imported_facts?: number }>(
          "/api/memory/import", csrf, doc);
        if (!r.ok) {
          showToast({ body: r.error ? tServer(r.error, t) : t("Import impossible."), type: "error" });
          return;
        }
        showToast({
          body: `${t("Import terminé")} — ${r.imported_facts ?? 0} ${t("informations")}`,
          type: "info",
        });
      } else {
        // Markdown: we send the raw text (no JSON.parse).
        const text = await file.text();
        const res = await authFetch("/api/memory/import.md", {
          method: "POST",
          headers: { "Content-Type": "text/plain; charset=utf-8", "X-CSRFToken": csrf },
          body: text,
        });
        if (!res.ok) {
          const err = await res.json().catch(() => ({})) as { error?: string };
          showToast({ body: err.error ? tServer(err.error, t) : t("Import impossible."), type: "error" });
          return;
        }
        const r = await res.json() as { imported_facts?: number };
        showToast({
          body: `${t("Import terminé")} — ${r.imported_facts ?? 0} ${t("informations")}`,
          type: "info",
        });
      }
      void load();
    } catch {
      showToast({ body: t("Fichier invalide."), type: "error" });
    }
  }

  return (
    <VStack gap={4}>
      <Card variant="muted" padding={3}>
        <VStack gap={3}>
          <Text weight="semibold">{t("Mémoire")}</Text>
          {([
            ["search_chats", t("Rechercher et consulter les conversations"),
             t("Autoriser l'assistant à rechercher des détails pertinents dans tes conversations précédentes.")],
            ["enabled", t("Générer la mémoire à partir des conversations"),
             t("Autoriser l'assistant à retenir des informations durables tirées de tes conversations, pour les réutiliser plus tard.")],
            ["sensitive", t("Inclure les sujets sensibles dans la mémoire"),
             t("Autoriser l'assistant à enregistrer des détails sur des sujets sensibles, comme la santé ou les croyances religieuses.")],
          ] as const).map(([key, title, help], k) => (
            <VStack gap={3} key={key}>
              {k > 0 ? <Divider /> : null}
              <HStack hAlign="between" vAlign="center" gap={3}>
                <StackItem size="fill">
                  <VStack gap={1}>
                    <Text weight="semibold">{title}</Text>
                    <Text type="supporting" color="secondary">{help}</Text>
                  </VStack>
                </StackItem>
                <Switch
                  label={title}
                  isLabelHidden
                  value={key === "enabled" ? graph.enabled : graph[key] !== false}
                  isDisabled={key === "sensitive" && !graph.enabled}
                  onChange={(v) => void (key === "enabled" ? toggle(v) : setSetting(key, v))}
                />
              </HStack>
            </VStack>
          ))}
          <Divider />
          <HStack hAlign="between" vAlign="center" gap={3} wrap="wrap">
            <StackItem size="fill">
              <VStack gap={1}>
                <Text weight="semibold">{t("Importer la mémoire depuis d'autres fournisseurs d'IA")}</Text>
                <Text type="supporting" color="secondary">
                  {t("Récupère le contexte qu'un autre assistant (ChatGPT, Claude, Gemini…) a retenu sur toi : tu lui envoies une invite, tu colles sa réponse ici.")}
                </Text>
              </VStack>
            </StackItem>
            <Button label={t("Démarrer l'importation")} variant="secondary" onClick={() => setImportOpen(true)} />
          </HStack>
        </VStack>
      </Card>
      {importOpen ? (
        <Dialog isOpen onOpenChange={(o) => { if (!o) setImportOpen(false); }} purpose="form" width={640}>
          <Layout
            header={<DialogHeader title={t("Importer la mémoire d'un autre assistant")} hasDivider
                                  onOpenChange={(o) => { if (!o) setImportOpen(false); }} />}
            content={
              <LayoutContent padding={4} isScrollable>
                <VStack gap={4}>
                  <VStack gap={2}>
                    <Text weight="semibold">{t("1. Copie cette invite dans ton autre assistant")}</Text>
                    <CodeBlock code={IMPORT_PROMPT} language="markdown" isWrapped />
                  </VStack>
                  <VStack gap={2}>
                    <Text weight="semibold">{t("2. Colle sa réponse ici")}</Text>
                    <TextArea label={t("Réponse de l'autre assistant")} isLabelHidden value={pasted}
                              onChange={setPasted} rows={10}
                              placeholder={"## …\n- …"} />
                  </VStack>
                  <Text type="supporting" color="secondary">
                    {t("Les informations sont fusionnées avec ta mémoire actuelle ; les doublons sont ignorés.")}
                  </Text>
                </VStack>
              </LayoutContent>
            }
            footer={
              <LayoutFooter>
                <HStack hAlign="end" gap={2}>
                  <Button label={t("Annuler")} variant="ghost" onClick={() => setImportOpen(false)} />
                  <Button label={t("Importer")} variant="primary" isLoading={importing}
                          isDisabled={!pasted.trim()} onClick={() => void importPasted()} />
                </HStack>
              </LayoutFooter>
            }
          />
        </Dialog>
      ) : null}

      <VStack gap={2}>
        <Text weight="semibold">{t("Ajouter une information")}</Text>
        <HStack gap={2} vAlign="end" wrap="wrap">
          <StackItem size="fill">
            <TextInput label={t("Sujet")} value={subject} onChange={setSubject} placeholder={t("ex : vLLM")} />
          </StackItem>
          <StackItem size="fill">
            <TextInput
              label={t("Information")}
              value={fact}
              onChange={setFact}
              placeholder={t("ex : Je sers mes modèles avec vLLM 0.27.")}
            />
          </StackItem>
          <Button
            label={t("Ajouter")}
            variant="primary"
            icon={<Icon icon={PlusIcon} size="sm" />}
            isDisabled={!subject.trim() || !fact.trim()}
            onClick={() => void addFact()}
          />
        </HStack>
      </VStack>

      <VStack gap={2}>
        <HStack hAlign="between" vAlign="center" gap={2} wrap="wrap">
          <HStack gap={2} vAlign="center">
            <Text weight="semibold">{t("Ce qui est mémorisé")}</Text>
            <Badge label={String(graph.edges.length)} variant="neutral" />
          </HStack>
          <HStack gap={2} wrap="wrap">
            <Button
              label={t("Rafraîchir")}
              variant="ghost"
              size="sm"
              icon={<Icon icon={ArrowPathIcon} size="sm" />}
              onClick={() => void load()}
            />
            {graph.edges.length > 0 && (
              <Button
                label={t("Tout effacer")}
                variant="destructive"
                size="sm"
                icon={<Icon icon={TrashIcon} size="sm" />}
                onClick={() => void purge()}
              />
            )}
          </HStack>
        </HStack>

        {/* The ceiling is visible: when it gets close, the assistant can no
            longer memorize anything and one has to do the pruning oneself. */}
        <VStack gap={1}>
          <ProgressBar
            label={t("Capacité utilisée")}
            isLabelHidden
            value={graph.edges.length}
            max={graph.max_facts}
          />
          <Text type="supporting" color="secondary">
            {graph.edges.length} / {graph.max_facts} {t("informations")}
          </Text>
        </VStack>

        {loading ? (
          <Text color="secondary">{t("Chargement…")}</Text>
        ) : graph.edges.length === 0 ? (
          <EmptyState
            icon={<Icon icon={SparklesIcon} size="lg" color="secondary" />}
            title={t("Rien de mémorisé pour l'instant")}
            description={
              graph.enabled
                ? t("Les informations apparaîtront ici au fil des conversations.")
                : t("Active la mémoire ci-dessus, ou ajoute une information à la main.")
            }
          />
        ) : (
          bySubject.map(([subj, edges]) => (
            <Collapsible key={subj} trigger={`${subj} (${edges.length})`} defaultIsOpen>
              <VStack gap={0}>
                {edges.map((e) => (
                  e.id === editingId ? (
                    <HStack key={e.id} gap={2} vAlign="end" padding={2}>
                      <StackItem size="fill">
                        <TextInput
                          label={t("Information")}
                          isLabelHidden
                          value={editText}
                          onChange={setEditText}
                        />
                      </StackItem>
                      <Button
                        label={t("Enregistrer")}
                        variant="primary"
                        size="sm"
                        icon={<Icon icon={CheckIcon} size="sm" />}
                        isDisabled={!editText.trim()}
                        onClick={() => void saveEdit(e.id)}
                      />
                      <Button
                        label={t("Annuler")}
                        variant="ghost"
                        size="sm"
                        isIconOnly
                        icon={<Icon icon={XMarkIcon} size="sm" />}
                        onClick={() => setEditingId(null)}
                      />
                    </HStack>
                  ) : (
                  <Item
                    key={e.id}
                    label={e.fact}
                    description={
                      // The generic relation (manual addition with no relation specified)
                      // teaches the reader nothing: we then only show the origin.
                      e.object
                        ? `${e.relation} → ${e.object}`
                        : [
                            e.relation === "à propos de" ? null : e.relation,
                            e.source === "user" ? t("ajouté par toi") : t("appris en conversation"),
                          ]
                            .filter(Boolean)
                            .join(" · ")
                    }
                    endContent={
                      <HStack gap={1}>
                        <Button
                          label={t("Modifier")}
                          variant="ghost"
                          size="sm"
                          isIconOnly
                          icon={<Icon icon={PencilIcon} size="sm" />}
                          onClick={() => {
                            setEditingId(e.id);
                            setEditText(e.fact);
                          }}
                        />
                        <Button
                          label={t("Oublier")}
                          variant="ghost"
                          size="sm"
                          isIconOnly
                          icon={<Icon icon={TrashIcon} size="sm" />}
                          onClick={() => void forget(e.id)}
                        />
                      </HStack>
                    }
                  />
                  )
                ))}
              </VStack>
            </Collapsible>
          ))
        )}
      </VStack>

      <Text type="supporting" color="secondary">
        {t(
          "Personne d'autre ne peut lire ta mémoire, administrateurs compris. Désactiver la collecte n'efface rien : utilise « Tout effacer » pour ça.",
        )}
      </Text>

      <Card variant="muted" padding={3}>
        <VStack gap={1}>
          <Text weight="semibold">{t("Exporter / importer")}</Text>
          <Text type="supporting" color="secondary">
            {t(
              "Garde une copie de ce que l'assistant sait de toi (JSON pour réimporter ailleurs, Markdown pour le lire), ou restaure une mémoire exportée — JSON ou Markdown.",
            )}
          </Text>
          <HStack gap={2} vAlign="center" wrap="wrap">
            <Button
              label={t("Exporter (JSON)")}
              variant="secondary"
              size="sm"
              icon={<Icon icon={ArrowDownTrayIcon} size="sm" />}
              onClick={() => void download("json")}
            />
            <Button
              label={t("Exporter (Markdown)")}
              variant="secondary"
              size="sm"
              icon={<Icon icon={ArrowDownTrayIcon} size="sm" />}
              onClick={() => void download("md")}
            />
            <Button
              label={t("Importer")}
              variant="secondary"
              size="sm"
              icon={<Icon icon={ArrowUpTrayIcon} size="sm" />}
              onClick={() => fileRef.current?.click()}
            />
            <input
              ref={fileRef}
              type="file"
              accept="application/json,.json,.md,.mdx,.txt,text/markdown"
              style={{ display: "none" }}
              onChange={(e) => {
                const f = e.target.files?.[0];
                if (f) void importFile(f);
                e.target.value = "";
              }}
            />
          </HStack>
        </VStack>
      </Card>
    </VStack>
  );
}
