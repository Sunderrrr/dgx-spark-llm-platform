"use client";

// Modèles — the model lifecycle: which service runs which model, what is in
// the catalog, and how to add to it. One action = one tab: « I want to launch
// or stop something » lands here.

import { useCallback, useEffect, useState } from "react";
import { VStack, HStack } from "@astryxdesign/core/Stack";
import { Grid } from "@astryxdesign/core/Grid";
import { Text } from "@astryxdesign/core/Text";
import { Card } from "@astryxdesign/core/Card";
import { TextInput } from "@astryxdesign/core/TextInput";
import { Selector } from "@astryxdesign/core/Selector";
import { SegmentedControl, SegmentedControlItem } from "@astryxdesign/core/SegmentedControl";
import { Button } from "@astryxdesign/core/Button";
import { Icon } from "@astryxdesign/core/Icon";
import { Badge } from "@astryxdesign/core/Badge";
import { StatusDot } from "@astryxdesign/core/StatusDot";
import { Dialog, DialogHeader } from "@astryxdesign/core/Dialog";
import { useToast } from "@astryxdesign/core/Toast";
import {
  PlayIcon,
  StopIcon,
  TrashIcon,
  PlusIcon,
  MagnifyingGlassIcon,
  ArrowDownTrayIcon,
} from "@heroicons/react/24/outline";
import { useT, useLocale } from "@/lib/i18n";
import { rate } from "@/lib/money";
import { effectiveRates } from "@/lib/pricing";
import { HfModelSearch, PresetSummary, type HfPreset } from "./ModelSearch";
import { AddVoiceDialog } from "./VoiceCatalogDialog";
import { AddImageDialog } from "./ImageCatalogDialog";
import { AddVideoDialog } from "./VideoCatalogDialog";
import { DecisionsCatalogDialog } from "./DecisionsCatalogDialog";
import {
  SIDECAR_LABEL,
  SIDECAR_VARIANT,
  type ActResult,
  type AdminTabProps,
  type CatalogKind,
  type ModelCfg,
} from "./adminTypes";

/** The runner's download state (see vllm-runner-rs/src/download.rs). */
type DownloadStatus = {
  running?: boolean;
  repo?: string | null;
  target?: string | null;
  bytes?: number;
  total?: number | null;
  error?: string | null;
};

/** Bytes, as a human reads them: « 12,3 Go / 83,9 Go ». */
function go(n: number | null | undefined): string {
  const v = n ?? 0;
  const units = ["o", "Ko", "Mo", "Go", "To"];
  let i = 0;
  let x = v;
  while (x >= 1024 && i < units.length - 1) { x /= 1024; i += 1; }
  return `${x.toFixed(x >= 10 || i === 0 ? 0 : 1)} ${units[i]}`;
}

/** The decision engine's states, named as the page names them. */
const DECISIONS_LABEL: Record<string, string> = {
  running: "En ligne",
  starting: "Démarrage…",
  stopped: "Arrêté",
  error: "Erreur",
  unsupported: "Service non déployé",
  unreachable: "Runner inaccessible",
};

export function ModelsTab({ data, act, actionDisabled, setConfirmAction }: AdminTabProps) {
  const t = useT();
  const [newOcr, setNewOcr] = useState({ name: "", hf_model_id: "", vllm_args: "" });
  const [newVoice, setNewVoice] = useState({ name: "", repo_id: "Qwen3-TTS-12Hz-1.7B-Base" });
  const [catalogKind, setCatalogKind] = useState<CatalogKind>("llm");
  // Catalog filter: the catalog grows, so the entries are matched on their
  // name AND on their identifier (hf_model_id / repo_id / image model id),
  // case-insensitively. It covers every kind that holds entries (LLM, OCR,
  // voice, image); the video notice is not a list, so it has nothing to
  // filter.
  const [catalogFilter, setCatalogFilter] = useState("");
  // The weights download (one at a time, on the runner): its state is POLLED
  // while it runs, because a 90 GiB fetch outlives any reasonable request and
  // the console must show progress rather than a spinner that lies.
  const [dl, setDl] = useState<DownloadStatus | null>(null);
  const [dlRepo, setDlRepo] = useState<Record<string, string>>({});

  const refreshDl = useCallback(async () => {
    try {
      const r = await fetch("/api/model/download", { credentials: "include" });
      if (!r.ok) return;
      setDl(await r.json());
    } catch {
      /* the console must not break because the poll failed */
    }
  }, []);

  // Polling only: the FIRST fetch happens when a download is started (and the
  // interval covers the rest), so the effect never sets state synchronously —
  // the lint rule is right, and it keeps the first paint honest.
  useEffect(() => {
    const id = window.setInterval(() => { void refreshDl(); }, 4000);
    return () => window.clearInterval(id);
  }, [refreshDl]);

  const st = data?.v_status.status;
  const q = catalogFilter.trim().toLowerCase();
  const match = (...fields: (string | null | undefined)[]) =>
    !q || fields.some((f) => (f ?? "").toLowerCase().includes(q));
  // The filtered lists, computed once per render (the grid and the « nothing
  // matches » line read the same result).
  const llmCfgs = (data?.model_cfgs ?? []).filter((cfg) => match(cfg.name, cfg.hf_model_id));
  const ocrCfgs = (data?.ocr_cfgs ?? []).filter((cfg) => match(cfg.name, cfg.hf_model_id));
  const voiceCfgs = (data?.voice_cfgs ?? []).filter((cfg) => match(cfg.name, cfg.repo_id));
  const imageCfgs = (data?.image_model_ids ?? []).filter((cfg) => match(cfg.name, cfg.hf_model_id));
  // Two different empty states, told apart on purpose: "nothing matches" is a
  // filter result, "no model yet" is a FRESH INSTALL — and the second one used to
  // say the first, with no way forward. A new install has an empty catalogue
  // (nothing seeds it), so this is the first screen an operator sees.
  const filterActive = q.length > 0;
  const emptyCatalog = filterActive ? (
    <Text type="supporting" color="secondary">{t("Aucun modèle ne correspond.")}</Text>
  ) : (
    <VStack gap={2} vAlign="start">
      <Text type="supporting" color="secondary">{t("Aucun modèle pour l'instant.")}</Text>
      <Text type="supporting" color="secondary">
        {t("Ajoute-en un : bouton « Ajouter », ou onglet « Recherche » pour partir d'un dépôt Hugging Face.")}
      </Text>
    </VStack>
  );

  return (
    <VStack gap={6}>
      <VStack gap={3}>
        {/* A single row for the four backends: their status and
            start/stop were previously split between an isolated vLLM
            card and an OCR/video/voice grid. */}
        <Text weight="semibold">{t("Backends")}</Text>
        {data && (
          <Grid columns={{ minWidth: 200, max: 5 }} gap={3}>
            <Card>
              <VStack gap={2}>
                <HStack hAlign="between" vAlign="center" gap={2}>
                  <HStack gap={2} vAlign="center">
                    <StatusDot
                      variant={st === "running" ? "success" : st === "starting" ? "warning" : st === "error" ? "error" : "neutral"}
                      label={st === "running" ? t("En ligne") : st === "starting" ? t("Démarrage…") : st === "error" ? t("Erreur") : st === "unreachable" ? t("Runner inaccessible") : t("Arrêté")}
                    />
                    <Text weight="semibold">{t("LLM")}</Text>
                  </HStack>
                  {(st === "running" || st === "starting") && (
                    // Stopping the served model cuts ALL generations
                    // in flight: that deserves a dialog, not a direct click.
                    <Button
                      label={t("Arrêter")}
                      variant="secondary"
                      size="sm"
                      isIconOnly
                      icon={<Icon icon={StopIcon} size="sm" />}
                      isDisabled={actionDisabled}
                      onClick={() => setConfirmAction({ kind: "stop-model" })}
                    />
                  )}
                </HStack>
                <Text type="supporting" color="secondary" wordBreak="break-all">
                  {data.v_status.model || t("aucun modèle")}
                </Text>
              </VStack>
            </Card>
            <Card>
              <VStack gap={2}>
                <HStack hAlign="between" vAlign="center" gap={2}>
                  <HStack gap={2} vAlign="center">
                    <StatusDot
                      variant={SIDECAR_VARIANT[data.ocr_status] ?? "error"}
                      label={t(SIDECAR_LABEL[data.ocr_status] ?? "Injoignable")}
                    />
                    <Text weight="semibold">OCR</Text>
                  </HStack>
                  {data.ocr_status === "running" || data.ocr_status === "starting" ? (
                    <Button label={t("Arrêter")} variant="secondary" size="sm" isIconOnly icon={<Icon icon={StopIcon} size="sm" />} isDisabled={actionDisabled} onClick={() => act("/admin/ocr/stop")} />
                  ) : (
                    <Button label={t("Démarrer")} variant="primary" size="sm" isIconOnly icon={<Icon icon={PlayIcon} size="sm" />} isDisabled={actionDisabled} onClick={() => act("/admin/ocr/start")} />
                  )}
                </HStack>
                <Text type="supporting" color="secondary" wordBreak="break-all">
                  {data.ocr_model_name || t("aucun modèle")}
                </Text>
              </VStack>
            </Card>
            <Card>
              <VStack gap={2}>
                <HStack hAlign="between" vAlign="center" gap={2}>
                  <HStack gap={2} vAlign="center">
                    <StatusDot
                      variant={SIDECAR_VARIANT[data.video_status] ?? "error"}
                      label={t(SIDECAR_LABEL[data.video_status] ?? "Injoignable")}
                    />
                    <Text weight="semibold">{t("Vidéo")}</Text>
                  </HStack>
                  {data.video_status === "running" || data.video_status === "starting" ? (
                    <Button label={t("Arrêter")} variant="secondary" size="sm" isIconOnly icon={<Icon icon={StopIcon} size="sm" />} isDisabled={actionDisabled} onClick={() => act("/admin/video/stop")} />
                  ) : (
                    <Button label={t("Démarrer")} variant="primary" size="sm" isIconOnly icon={<Icon icon={PlayIcon} size="sm" />} isDisabled={actionDisabled} onClick={() => act("/admin/video/start")} />
                  )}
                </HStack>
                {/* A frozen ComfyUI workflow exposes no model id, but the
                    pipeline HAS a name. It is shown ONLY while the service is
                    up: a name under a neutral dot reads as "it works", which
                    is exactly what the operator does not want. */}
                <Text type="supporting" color="secondary" wordBreak="break-all">
                  {data.video_status === "running" || data.video_status === "starting"
                    ? data.video_model_name || t("aucun modèle")
                    : t("aucun modèle")}
                </Text>
              </VStack>
            </Card>
            <Card>
              <VStack gap={2}>
                <HStack hAlign="between" vAlign="center" gap={2}>
                  <HStack gap={2} vAlign="center">
                    <StatusDot
                      variant={SIDECAR_VARIANT[data.voice_status] ?? "error"}
                      label={t(SIDECAR_LABEL[data.voice_status] ?? "Injoignable")}
                    />
                    <Text weight="semibold">{t("Voix")}</Text>
                  </HStack>
                  {data.voice_status === "running" || data.voice_status === "starting" ? (
                    <Button label={t("Arrêter")} variant="secondary" size="sm" isIconOnly icon={<Icon icon={StopIcon} size="sm" />} isDisabled={actionDisabled} onClick={() => act("/admin/voice/stop")} />
                  ) : (
                    <Button label={t("Démarrer")} variant="primary" size="sm" isIconOnly icon={<Icon icon={PlayIcon} size="sm" />} isDisabled={actionDisabled} onClick={() => act("/admin/voice/start")} />
                  )}
                </HStack>
                <Text type="supporting" color="secondary" wordBreak="break-all">
                  {data.voice_model_name || t("aucun modèle")}
                </Text>
                {/* Launch the ENGINE, like the LLM cards: the icon button above is a
                    bare `docker start` and cannot choose a model (nor recreate a
                    container that was removed). These rows go through
                    /admin/voice/catalog/launch, which runs the recreate script the
                    catalog entry names — the operator's fine-tune included. */}
                {voiceCfgs.map((cfg) => (
                  <HStack key={cfg.id} gap={2} vAlign="center" hAlign="between">
                    <Text type="supporting" color="secondary" wordBreak="break-all">
                      {cfg.name}
                    </Text>
                    <Button
                      label={t("Lancer")}
                      variant="primary"
                      size="sm"
                      icon={<Icon icon={PlayIcon} size="sm" />}
                      isDisabled={actionDisabled}
                      onClick={() => act("/admin/voice/catalog/launch", { voice_name: cfg.name })}
                    />
                  </HStack>
                ))}
              </VStack>
            </Card>
            <Card>
              <VStack gap={2}>
                <HStack hAlign="between" vAlign="center" gap={2}>
                  <HStack gap={2} vAlign="center">
                    <StatusDot
                      variant={SIDECAR_VARIANT[data.asr_status] ?? "error"}
                      label={t(SIDECAR_LABEL[data.asr_status] ?? "Injoignable")}
                    />
                    <Text weight="semibold">{t("Dictée")}</Text>
                  </HStack>
                  {data.asr_status === "running" || data.asr_status === "starting"
                   || data.asr_status === "failed" ? (
                    <Button label={t("Arrêter")} variant="secondary" size="sm" isIconOnly icon={<Icon icon={StopIcon} size="sm" />} isDisabled={actionDisabled} onClick={() => act("/admin/asr/stop")} />
                  ) : (
                    <Button label={t("Démarrer")} variant="primary" size="sm" isIconOnly icon={<Icon icon={PlayIcon} size="sm" />} isDisabled={actionDisabled} onClick={() => act("/admin/asr/start")} />
                  )}
                </HStack>
                {/* The name comes from the sidecar when it is loaded; stopped,
                    the card says so instead of showing a bare green/neutral
                    dot with no explanation. */}
                <Text type="supporting" color="secondary" wordBreak="break-all">
                  {data.asr_model_name || t("aucun modèle")}
                </Text>
                {/* The container runs WITHOUT a loaded model: it is not a
                    startup in progress but a failure, and the sidecar
                    publishes its cause (not enough unified memory on
                    2026-10-01). The button stays « Arrêter » — the
                    container holds the port — hence the reminder of the
                    order: stop, free, relaunch. */}
                {data.asr_load_error && (
                  <>
                    <Text type="supporting" color="secondary" wordBreak="break-all">
                      {t("Le modèle de dictée n'a pas pu se charger :")} {data.asr_load_error}
                    </Text>
                    <Text type="supporting" color="secondary">
                      {t("La mémoire est partagée avec le modèle de chat : libère de la mémoire, puis relance la dictée.")}
                    </Text>
                  </>
                )}
              </VStack>
            </Card>
            <Card>
              <VStack gap={2}>
                <HStack hAlign="between" vAlign="center" gap={2}>
                  <HStack gap={2} vAlign="center">
                    <StatusDot
                      variant={SIDECAR_VARIANT[data.image_status] ?? "error"}
                      label={t(SIDECAR_LABEL[data.image_status] ?? "Injoignable")}
                    />
                    <Text weight="semibold">{t("Image")}</Text>
                  </HStack>
                  {data.image_status === "running" || data.image_status === "starting" ? (
                    <Button label={t("Arrêter")} variant="secondary" size="sm" isIconOnly icon={<Icon icon={StopIcon} size="sm" />} isDisabled={actionDisabled} onClick={() => act("/admin/image/stop")} />
                  ) : (
                    <Button label={t("Démarrer")} variant="primary" size="sm" isIconOnly icon={<Icon icon={PlayIcon} size="sm" />} isDisabled={actionDisabled} onClick={() => act("/admin/image/start")} />
                  )}
                </HStack>
                <Text type="supporting" color="secondary" wordBreak="break-all">
                  {data.image_model_name || t("aucun modèle")}
                </Text>
              </VStack>
            </Card>
            <Card>
              <VStack gap={2}>
                <HStack hAlign="between" vAlign="center" gap={2}>
                  <HStack gap={2} vAlign="center">
                    <StatusDot
                      variant={
                        data.decisions?.status === "running" ? "success"
                          : data.decisions?.status === "starting" || data.decisions?.status === "unsupported" ? "warning"
                            : data.decisions?.status === "error" ? "error" : "neutral"
                      }
                      label={t(DECISIONS_LABEL[data.decisions?.status ?? ""] ?? "Arrêté")}
                    />
                    <Text weight="semibold">{t("Décisions")}</Text>
                  </HStack>
                  {data.decisions?.status === "running" || data.decisions?.status === "starting" ? (
                    <Button label={t("Arrêter")} variant="secondary" size="sm" isIconOnly icon={<Icon icon={StopIcon} size="sm" />} isDisabled={actionDisabled} onClick={() => act("/api/decisions/stop")} />
                  ) : (
                    <Button
                      label={t("Démarrer")}
                      variant="primary"
                      size="sm"
                      isIconOnly
                      icon={<Icon icon={PlayIcon} size="sm" />}
                      isDisabled={actionDisabled || data.decisions?.enabled === false}
                      onClick={() => act("/api/decisions/start")}
                    />
                  )}
                </HStack>
                <Text type="supporting" color="secondary" wordBreak="break-all">
                  {data.decisions?.status === "unsupported"
                    ? t("Mettre à jour le runner pour l'activer")
                    : data.decisions?.enabled === false
                      ? t("Modèle de décision non installé")
                      : data.decisions?.status === "running" || data.decisions?.status === "starting"
                        ? data.decisions?.model || t("aucun modèle")
                        : t("aucun modèle")}
                </Text>
              </VStack>
            </Card>
          </Grid>
        )}
      </VStack>

      <VStack gap={3}>
        {/* Single catalog: the chosen type drives both the displayed
            list and the add-form fields, instead of the three separate
            sections (vLLM / OCR / voice) from before. */}
        <HStack hAlign="between" vAlign="center" wrap="wrap" gap={3}>
          <HStack gap={3} vAlign="center">
            <Text weight="semibold">{t("Catalogue")}</Text>
            {catalogKind === "decisions" ? (
              <DecisionsCatalogDialog isDisabled={actionDisabled} onSubmit={(params) => act("/admin/decisions/catalog/add", params)} />
            ) : null}
            {CATALOG_NOTE[catalogKind] ? (
              <Text type="supporting" color="secondary">
                {t(CATALOG_NOTE[catalogKind])}
              </Text>
            ) : null}
            {catalogKind === "voice" ? (
              <AddVoiceDialog
                isDisabled={actionDisabled}
                onSubmit={(params) => act("/admin/voice/catalog/add", params)}
              />
            ) : null}
            {CATALOG_SEARCH[catalogKind] ? (
              <AddModelDialog
                isDisabled={actionDisabled}
                task={CATALOG_SEARCH[catalogKind].task}
                title={CATALOG_SEARCH[catalogKind].title}
                onSubmit={(params) => act(CATALOG_SEARCH[catalogKind].addUrl, params)}
                onDownload={
                  // Only the chat catalog has weights the runner downloads.
                  CATALOG_SEARCH[catalogKind].download
                    ? async (name) => {
                        await act("/admin/model/download", { model_name: name, repo: "" });
                        void refreshDl();
                      }
                    : undefined
                }
              />
            ) : null}
          </HStack>
          <SegmentedControl label={t("Type de modèle")} value={catalogKind} onChange={(v) => setCatalogKind(v as CatalogKind)}>
            <SegmentedControlItem value="llm" label={t("LLM")} />
            <SegmentedControlItem value="ocr" label="OCR" />
            <SegmentedControlItem value="voice" label={t("Voix")} />
            <SegmentedControlItem value="image" label={t("Image")} />
            <SegmentedControlItem value="video" label={t("Vidéo")} />
            <SegmentedControlItem value="decisions" label={t("Décisions")} />
          </SegmentedControl>
        </HStack>

        {/* Text filter above the catalog: matches the NAME and the
            identifier (hf_model_id, repo_id, image model id). */}
        {(catalogKind === "llm" || catalogKind === "ocr" || catalogKind === "voice" || catalogKind === "image") && (
          <TextInput
            label={t("Filtrer le catalogue")}
            value={catalogFilter}
            onChange={setCatalogFilter}
            placeholder={t("Nom ou identifiant (ex : llama-3-8b, Qwen)")}
            startIcon={MagnifyingGlassIcon}
            hasClear
            size="sm"
          />
        )}

        {/* The download in progress, named: the console used to require a
            shell and the operator's memory for this step. */}
        {dl && (dl.running || dl.repo) && (
          <Card>
            <VStack gap={1}>
              <HStack gap={2} vAlign="center">
                <Text weight="semibold" size="sm">
                  {dl.running ? t("Téléchargement de {r}") : t("Téléchargement terminé : {r}")}
                </Text>
                {dl.running
                  ? <Badge label={dl.total ? `${Math.min(99, Math.round(((dl.bytes ?? 0) / dl.total) * 100))} %` : t("en cours")} variant="warning" />
                  : dl.error
                    ? <Badge label={t("Échec")} variant="error" />
                    : <Badge label={t("Terminé")} variant="success" />}
              </HStack>
              <Text type="supporting" color="secondary">
                {go(dl.bytes)}{dl.total ? ` / ${go(dl.total)}` : ""}
                {dl.error ? ` — ${dl.error}` : ""}
              </Text>
            </VStack>
          </Card>
        )}

        {data && catalogKind === "llm" && (
          <Grid columns={{ minWidth: 240, max: 4 }} gap={3}>
            {llmCfgs.map((cfg) => (
              <Card key={cfg.id}>
                <VStack gap={2}>
                  <HStack gap={2} vAlign="center">
                    <Text weight="semibold">{cfg.name}</Text>
                    <Badge label={cfg.engine} variant="neutral" />
                  </HStack>
                  <Text type="supporting" color="secondary" wordBreak="break-all">
                    {cfg.hf_model_id}
                  </Text>
                  {/* Effective reference price of the leaderboard's « coût de
                      référence »: the model's own rates, else the Config default. */}
                  {data.ranking_prices && <ModelCardPrice cfg={cfg} prices={data.ranking_prices} />}
                  {/* A `local:<slug>` entry names a DIRECTORY, not a repository:
                      the console must also say where to fetch it from. */}
                  {cfg.hf_model_id.startsWith("local:") && (
                    <TextInput
                      label={t("Dépôt Hugging Face")}
                      isLabelHidden
                      value={dlRepo[cfg.name] ?? ""}
                      onChange={(v) => setDlRepo((s) => ({ ...s, [cfg.name]: v }))}
                      placeholder={t("propriétaire/dépôt (ex. Qwen/Qwen3-8B-GGUF)")}
                      size="sm"
                    />
                  )}
                  <HStack gap={2}>
                    {/* Lancer = load the model into memory (minutes,
                        heavy memory footprint) and Supprimer = remove
                        the entry (from the catalog AND the LiteLLM
                        routing): both go through a confirmation. */}
                    <Button label={t("Lancer")} variant="primary" size="sm" icon={<Icon icon={PlayIcon} size="sm" />} isDisabled={actionDisabled} onClick={() => setConfirmAction({ kind: "launch", name: cfg.name })} />
                    {/* The weights: without them a launch answers « not in HF
                        cache — download it first ». One click, the platform's
                        own token, progress above. */}
                    <Button
                      label={t("Télécharger")}
                      variant="secondary"
                      size="sm"
                      isIconOnly
                      icon={<Icon icon={ArrowDownTrayIcon} size="sm" />}
                      isDisabled={actionDisabled || dl?.running}
                      onClick={async () => {
                        await act("/admin/model/download", {
                          model_name: cfg.name,
                          repo: cfg.hf_model_id.startsWith("local:") ? (dlRepo[cfg.name] ?? "").trim() : "",
                        });
                        void refreshDl();
                      }}
                    />
                    <ArgsEditForm
                      cfg={cfg}
                      isDisabled={actionDisabled}
                      onSubmit={(params) => act(`/admin/model/edit/${cfg.id}`, params)}
                    />
                    <Button label={t("Supprimer")} variant="secondary" size="sm" isIconOnly icon={<Icon icon={TrashIcon} size="sm" />} isDisabled={actionDisabled} onClick={() => setConfirmAction({ kind: "delete-model", id: cfg.id, name: cfg.name })} />
                  </HStack>
                </VStack>
              </Card>
            ))}
            {llmCfgs.length === 0 && emptyCatalog}
          </Grid>
        )}

        {data && catalogKind === "decisions" && (
          <Grid columns={{ minWidth: 240, max: 4 }} gap={3}>
            <Card>
              <VStack gap={2}>
                <HStack gap={2} vAlign="center">
                  <Text weight="semibold">{data.decisions?.name || t("Décisions")}</Text>
                  <Badge label="decisions" variant="neutral" />
                </HStack>
                <Text type="supporting" color="secondary" wordBreak="break-all">
                  {data.decisions?.ref || t("Définir DECISIONS_MODEL dans .env")}
                </Text>
                {/* The arguments come from DECISIONS_ARGS, not from a form: shown
                    as they are, so what runs is what is read. */}
                <Text type="supporting" color="secondary" wordBreak="break-all">
                  {data.decisions?.args || t("Arguments définis par DECISIONS_ARGS")}
                </Text>
                <HStack gap={2}>
                  {data.decisions?.status === "running" || data.decisions?.status === "starting" ? (
                    <Button label={t("Arrêter")} variant="secondary" size="sm" icon={<Icon icon={StopIcon} size="sm" />} isDisabled={actionDisabled} onClick={() => act("/api/decisions/stop")} />
                  ) : (
                    <Button
                      label={t("Lancer")}
                      variant="primary"
                      size="sm"
                      icon={<Icon icon={PlayIcon} size="sm" />}
                      isDisabled={actionDisabled || data.decisions?.enabled === false}
                      onClick={() => act("/api/decisions/start")}
                    />
                  )}
                </HStack>
              </VStack>
            </Card>
          </Grid>
        )}

        {data && catalogKind === "ocr" && (
          <Grid columns={{ minWidth: 240, max: 4 }} gap={3}>
            {ocrCfgs.map((cfg) => (
              <Card key={cfg.id}>
                <VStack gap={2}>
                  <Text weight="semibold">{cfg.name}</Text>
                  <Text type="supporting" color="secondary" wordBreak="break-all">
                    {cfg.hf_model_id}
                  </Text>
                  <HStack gap={2}>
                    <Button label={t("Lancer")} variant="primary" size="sm" icon={<Icon icon={PlayIcon} size="sm" />} isDisabled={actionDisabled} onClick={() => act("/admin/ocr/catalog/launch", { ocr_name: cfg.name })} />
                    <Button label={t("Supprimer")} variant="secondary" size="sm" isIconOnly icon={<Icon icon={TrashIcon} size="sm" />} isDisabled={actionDisabled} onClick={() => act(`/admin/ocr/catalog/delete/${cfg.id}`)} />
                  </HStack>
                </VStack>
              </Card>
            ))}
            {ocrCfgs.length === 0 && emptyCatalog}
            <Card>
              <VStack gap={2}>
                <Text type="supporting" color="secondary">{t("Ajouter un modèle OCR")}</Text>
                <TextInput label={t("Nom")} isLabelHidden value={newOcr.name} onChange={(v) => setNewOcr((s) => ({ ...s, name: v }))} placeholder={t("Nom (ex: unlimited-ocr)")} size="sm" />
                <TextInput label={t("HF ID")} isLabelHidden value={newOcr.hf_model_id} onChange={(v) => setNewOcr((s) => ({ ...s, hf_model_id: v }))} placeholder={t("HF ID")} size="sm" />
                <TextInput label={t("Args")} isLabelHidden value={newOcr.vllm_args} onChange={(v) => setNewOcr((s) => ({ ...s, vllm_args: v }))} placeholder={t("Args du moteur")} size="sm" />
                <Button
                  label={t("Ajouter")}
                  variant="secondary"
                  size="sm"
                  icon={<Icon icon={PlusIcon} size="sm" />}
                  onClick={async () => {
                    await act("/admin/ocr/catalog/add", newOcr);
                    setNewOcr({ name: "", hf_model_id: "", vllm_args: "" });
                  }}
                  isDisabled={actionDisabled}
                />
              </VStack>
            </Card>
          </Grid>
        )}

        {data && catalogKind === "voice" && (
          <Grid columns={{ minWidth: 240, max: 4 }} gap={3}>
            {voiceCfgs.map((cfg) => (
              <Card key={cfg.id}>
                <VStack gap={2}>
                  <Text weight="semibold">{cfg.name}</Text>
                  <Text type="supporting" color="secondary" wordBreak="break-all">
                    {cfg.repo_id}
                  </Text>
                  <HStack gap={2}>
                    <Button label={t("Lancer")} variant="primary" size="sm" icon={<Icon icon={PlayIcon} size="sm" />} isDisabled={actionDisabled} onClick={() => act("/admin/voice/catalog/launch", { voice_name: cfg.name })} />
                    <Button label={t("Supprimer")} variant="secondary" size="sm" isIconOnly icon={<Icon icon={TrashIcon} size="sm" />} isDisabled={actionDisabled} onClick={() => act(`/admin/voice/catalog/delete/${cfg.id}`)} />
                  </HStack>
                </VStack>
              </Card>
            ))}
            {voiceCfgs.length === 0 && emptyCatalog}
            <Card>
              <VStack gap={2}>
                <Text type="supporting" color="secondary">{t("Ajouter un modèle voix")}</Text>
                <TextInput label={t("Nom")} isLabelHidden value={newVoice.name} onChange={(v) => setNewVoice((s) => ({ ...s, name: v }))} placeholder={t("Nom (ex: qwen3-tts)")} size="sm" />
                <Selector
                  label={t("Variante")}
                  isLabelHidden
                  value={newVoice.repo_id}
                  onChange={(v) => setNewVoice((s) => ({ ...s, repo_id: v ?? "Qwen3-TTS-12Hz-1.7B-Base" }))}
                  options={[
                    { value: "kyutai/tts-1.6b-en_fr", label: t("Kyutai TTS 1.6B (FR/EN, mode vocal)") },
                    { value: "custom-qwen-tts", label: t("Voix fine-tunée (Qwen3-TTS 1.7B, mode vocal)") },
                    { value: "Qwen3-TTS-12Hz-1.7B-Base", label: t("Qwen3-TTS 1.7B (10 langues)") },
                    { value: "Qwen3-TTS-12Hz-0.6B-Base", label: t("Qwen3-TTS 0.6B (10 langues)") },
                    { value: "chatterbox-multilingual", label: "Chatterbox Multilingual (0.5B)" },
                    { value: "chatterbox-turbo", label: "Chatterbox Turbo (350M, EN)" },
                    { value: "chatterbox", label: "Chatterbox Original (0.5B, EN)" },
                  ]}
                  size="sm"
                />
                <Button
                  label={t("Ajouter")}
                  variant="secondary"
                  size="sm"
                  icon={<Icon icon={PlusIcon} size="sm" />}
                  onClick={async () => {
                    await act("/admin/voice/catalog/add", newVoice);
                    setNewVoice({ name: "", repo_id: "Qwen3-TTS-12Hz-1.7B-Base" });
                  }}
                  isDisabled={actionDisabled}
                />
              </VStack>
            </Card>
          </Grid>
        )}

        {data && catalogKind === "image" && (
          <VStack gap={3}>
            <AddImageDialog isDisabled={actionDisabled} onSubmit={(params) => act("/admin/image/catalog/add", params)} />
          <Grid columns={{ minWidth: 240, max: 4 }} gap={3}>
            {imageCfgs.map((cfg) => (
              <Card key={cfg.hf_model_id}>
                <VStack gap={2}>
                  <Text weight="semibold" wordBreak="break-all">{cfg.name}</Text>
                  <Text type="supporting" color="secondary">
                    {cfg.hf_model_id}
                  </Text>
                  <Text type="supporting" color="secondary">
                    {t("{s} étapes · guidance {g} · dossier {d}")
                      .replace("{s}", String(cfg.steps))
                      .replace("{g}", String(cfg.guidance))
                      .replace("{d}", cfg.slug)}
                    {cfg.hf_model_id === data.image_model_name ? ` · ${t("Modèle actif")}` : ""}
                  </Text>
                  <HStack gap={2}>
                    <Button label={t("Lancer")} variant="primary" size="sm" icon={<Icon icon={PlayIcon} size="sm" />} isDisabled={actionDisabled}
                      onClick={() => void act("/admin/image/launch", { model_id: cfg.hf_model_id })} />
                    <Button label={t("Supprimer")} variant="secondary" size="sm" isIconOnly icon={<Icon icon={TrashIcon} size="sm" />}
                      isDisabled={actionDisabled}
                      onClick={() => void act(`/admin/image/catalog/delete/${cfg.id}`, {})} />
                  </HStack>
                </VStack>
              </Card>
            ))}
            {imageCfgs.length === 0 && emptyCatalog}
          </Grid>
          </VStack>
        )}

        {data && catalogKind === "decisions" && (
          <Grid columns={{ minWidth: 240, max: 4 }} gap={3}>
            {(data.decisions_cfgs ?? []).map((cfg) => (
              <Card key={cfg.id}>
                <VStack gap={2}>
                  <Text weight="semibold">{cfg.name}</Text>
                  <Text type="supporting" color="secondary" wordBreak="break-all">{cfg.hf_model_id}</Text>
                  <Text type="supporting" color="secondary" wordBreak="break-all">{cfg.args}</Text>
                  <Button
                    label={t("Supprimer")}
                    variant="secondary"
                    size="sm"
                    isIconOnly
                    icon={<Icon icon={TrashIcon} size="sm" />}
                    isDisabled={actionDisabled}
                    onClick={() => void act(`/admin/decisions/catalog/delete/${cfg.id}`, {})}
                  />
                </VStack>
              </Card>
            ))}
            {(data.decisions_cfgs ?? []).length === 0 ? emptyCatalog : null}
          </Grid>
        )}

        {data && catalogKind === "video" && (
          <VStack gap={3}>
            <AddVideoDialog isDisabled={actionDisabled} onSubmit={(params) => act("/admin/video/catalog/add", params)} />
            <Grid columns={{ minWidth: 240, max: 4 }} gap={3}>
              {(data.video_cfgs ?? []).map((cfg) => (
                <Card key={cfg.id}>
                  <VStack gap={2}>
                    <Text weight="semibold">{cfg.name}</Text>
                    <Text type="supporting" color="secondary" wordBreak="break-all">{cfg.unet_file}</Text>
                    <Text type="supporting" color="secondary" wordBreak="break-all">{cfg.vae_file}</Text>
                    <Button
                      label={t("Supprimer")}
                      variant="secondary"
                      size="sm"
                      isIconOnly
                      icon={<Icon icon={TrashIcon} size="sm" />}
                      isDisabled={actionDisabled}
                      onClick={() => void act(`/admin/video/catalog/delete/${cfg.id}`, {})}
                    />
                  </VStack>
                </Card>
              ))}
              {(data.video_cfgs ?? []).length === 0 ? emptyCatalog : null}
            </Grid>
          </VStack>
        )}
      </VStack>
    </VStack>
  );
}

type PriceDefaults = { input: number; output: number; cache_read?: number; cache_creation?: number; currency: string };

/** The catalog card's effective reference rates: the model's own fields, else
 *  the Config defaults (cache falls back to the model's input price when it has
 *  one, matching portal-rs/src/ranking/prices.rs). */
function ModelCardPrice({ cfg, prices }: { cfg: ModelCfg; prices: PriceDefaults }) {
  const t = useT();
  const locale = useLocale();
  const r = effectiveRates(cfg, prices);
  return (
    <Text type="supporting" color="secondary">
      {t("Tarif de référence : {i} en entrée, {o} en sortie, {r} en cache lecture, {w} en cache écriture, par million de tokens")
        .replace("{i}", rate(r.input, prices.currency, locale))
        .replace("{o}", rate(r.output, prices.currency, locale))
        .replace("{r}", rate(r.cache_read, prices.currency, locale))
        .replace("{w}", rate(r.cache_creation, prices.currency, locale))}
    </Text>
  );
}

/** Make the args and the reference prices of a catalog entry editable (POST
 * /admin/model/edit/<id>): they were frozen at creation time. Name, HF ID and
 * engine are displayed read-only — they are what identifies the entry, the
 * route only changes the engine args; the prices only feed the leaderboard's
 * « ce que ça aurait coûté » (empty = the global rate from Config; a cache
 * price left empty keeps the model's input price). The backend `warning` field
 * (LiteLLM routing not refreshed) is shown when present. */
function ArgsEditForm({ cfg, isDisabled, onSubmit }: {
  cfg: ModelCfg;
  isDisabled: boolean;
  onSubmit: (params: Record<string, string>) => Promise<ActResult>;
}) {
  const t = useT();
  const showToast = useToast();
  const [isOpen, setIsOpen] = useState(false);
  const [args, setArgs] = useState(cfg.vllm_args);
  const [priceIn, setPriceIn] = useState(cfg.price_input != null ? String(cfg.price_input) : "");
  const [priceOut, setPriceOut] = useState(cfg.price_output != null ? String(cfg.price_output) : "");
  const [priceCacheRead, setPriceCacheRead] = useState(cfg.price_cache_read != null ? String(cfg.price_cache_read) : "");
  const [priceCacheCreation, setPriceCacheCreation] = useState(cfg.price_cache_creation != null ? String(cfg.price_cache_creation) : "");
  return (
    <>
      <Button
        label={t("Modifier")}
        variant="secondary"
        size="sm"
        isDisabled={isDisabled}
        onClick={() => {
          setArgs(cfg.vllm_args);
          setPriceIn(cfg.price_input != null ? String(cfg.price_input) : "");
          setPriceOut(cfg.price_output != null ? String(cfg.price_output) : "");
          setPriceCacheRead(cfg.price_cache_read != null ? String(cfg.price_cache_read) : "");
          setPriceCacheCreation(cfg.price_cache_creation != null ? String(cfg.price_cache_creation) : "");
          setIsOpen(true);
        }}
      />
      <Dialog isOpen={isOpen} onOpenChange={setIsOpen} purpose="form">
        <DialogHeader title={t("Modifier le modèle")} subtitle={`${cfg.name} · ${cfg.hf_model_id} · ${cfg.engine}`} />
        <VStack gap={3}>
          <Text type="supporting" color="secondary">{t("Args du moteur et tarif de référence ; le nom, le HF ID et le moteur restent inchangés.")}</Text>
          <TextInput label={t("Args du moteur")} value={args} onChange={setArgs} size="sm" />
          <Grid columns={{ minWidth: 180, max: 2 }} gap={3}>
            <TextInput
              label={t("Prix en entrée")}
              description={t("Par million de tokens, dans la devise du Classement. Vide : tarif par défaut (Config → Classement).")}
              value={priceIn}
              onChange={setPriceIn}
              placeholder={t("ex. {v}").replace("{v}", "2.50")}
              size="sm"
            />
            <TextInput
              label={t("Prix en sortie")}
              description={t("Par million de tokens générés. Vide : tarif par défaut (Config → Classement).")}
              value={priceOut}
              onChange={setPriceOut}
              placeholder={t("ex. {v}").replace("{v}", "10.00")}
              size="sm"
            />
            <TextInput
              label={t("Prix cache (lecture)")}
              description={t("Par million de tokens lus dans le cache. Vide : le prix d'entrée du modèle, ou le tarif cache par défaut (Config → Classement).")}
              value={priceCacheRead}
              onChange={setPriceCacheRead}
              placeholder={t("ex. {v}").replace("{v}", "1.25")}
              size="sm"
            />
            <TextInput
              label={t("Prix cache (écriture)")}
              description={t("Par million de tokens écrits dans le cache. Vide : le prix d'entrée du modèle, ou le tarif cache par défaut (Config → Classement).")}
              value={priceCacheCreation}
              onChange={setPriceCacheCreation}
              placeholder={t("ex. {v}").replace("{v}", "2.50")}
              size="sm"
            />
          </Grid>
          <HStack gap={2} hAlign="end">
            <Button label={t("Annuler")} variant="ghost" size="sm" onClick={() => setIsOpen(false)} />
            <Button
              label={t("Enregistrer")}
              variant="primary"
              size="sm"
              isDisabled={isDisabled}
              onClick={async () => {
                const res = await onSubmit({
                  name: cfg.name,
                  hf_model_id: cfg.hf_model_id,
                  vllm_args: args,
                  engine: cfg.engine,
                  price_input: priceIn.trim(),
                  price_output: priceOut.trim(),
                  price_cache_read: priceCacheRead.trim(),
                  price_cache_creation: priceCacheCreation.trim(),
                });
                if (res.ok) {
                  setIsOpen(false);
                  // The args are saved but LiteLLM did not follow:
                  // the entry stays routed with old context limits.
                  if (res.warning) showToast({ body: res.warning, type: "error" });
                }
                // On failure, the dialog stays open (the error is already toasted
                // by act()): the admin can fix and resubmit.
              }}
            />
          </HStack>
        </VStack>
      </Dialog>
    </>
  );
}

/** What each engine expects, shown in the « add a model » dialog: the kind of
 *  identifier and an example of arguments (the runner allow-lists them). */
/// Which Hugging Face task each catalog category searches, and where an entry
/// lands. `download` is false where the platform has no downloader for that
/// catalog (voice engines are a closed list; image/video models are ComfyUI
/// checkpoints, not HF repos with the same layout).
/// Why some categories have no « Add a model » at all: saying it beats a button
/// that cannot work. Sources: the image launch hardcodes FLUX.2-klein-4B, the
/// video pipeline is a frozen ComfyUI workflow (MiniMax-H3), decisions serves one
/// registers-only model.
const CATALOG_NOTE: Record<string, string> = {
  image: "Ce sidecar sert un modèle fixe (black-forest-labs/FLUX.2-klein-4B) : il n'y a pas de catalogue à remplir.",
  video: "Le sidecar vidéo exécute un workflow figé (MiniMax-H3) : il n'expose aucun choix de modèle.",
};

const CATALOG_SEARCH: Record<string, { task: string; title: string; addUrl: string; download: boolean }> = {
  llm: { task: "text-generation", title: "Ajouter un modèle", addUrl: "/admin/model/add", download: true },
  ocr: { task: "image-to-text", title: "Ajouter un modèle OCR", addUrl: "/admin/ocr/catalog/add", download: false },
};

const ENGINES: Record<string, { label: string; id: string; exampleId: string; args: string }> = {
  vllm: {
    label: "vLLM (safetensors)",
    id: "Dépôt Hugging Face (organisation/modèle).",
    exampleId: "Qwen/Qwen3-8B",
    args: "--max-model-len 32768 --gpu-memory-utilization 0.85",
  },
  "vllm-docker": {
    label: "vLLM (conteneur Docker)",
    id: "Dépôt Hugging Face (organisation/modèle).",
    exampleId: "nvidia/NVIDIA-Nemotron-3.5-Super-VL-120B-A12B-NVFP4",
    args: "--max-model-len 1048576 --max-num-seqs 4 --gpu-memory-utilization 0.75",
  },
  llamacpp: {
    label: "llama.cpp (GGUF)",
    id: "Dépôt Hugging Face, ou local:<dossier> pour un GGUF déjà téléchargé.",
    exampleId: "local:qwen38-27b-gguf",
    args: "--ctx-size 262144 --parallel 4 --n-gpu-layers 999 --flash-attn on",
  },
  exllamav3: {
    label: "TabbyAPI (EXL3)",
    id: "Dépôt ou dossier EXL3 (ex. benthecarman/MiMo-V2.6-Flash-RL-exl3).",
    exampleId: "benthecarman/MiMo-V2.6-Flash-RL-exl3",
    args: "--max-seq-len 262144 --cache-size 262144",
  },
  edge0: {
    label: "edge0 (serveur edge dédié)",
    id: "Dépôt ou identifiant attendu par edge0.",
    exampleId: "Qwen/Qwen3-8B",
    args: "--context 32768",
  },
  ds4: {
    label: "ds4 (GGUF NVFP4)",
    id: "Dépôt Hugging Face, ou local:<dossier> pour un GGUF déjà téléchargé.",
    exampleId: "local:deepseek-v4-flash",
    args: "--ctx-size 131072",
  },
};

/** « Ajouter un modèle » (POST /admin/model/add) in a dialog: the inline card
 *  squeezed four unlabelled fields into a catalog tile, with nothing saying
 *  what an « HF ID » or the engine args look like for the chosen engine. */
function AddModelDialog({ isDisabled, task, title, onSubmit, onDownload }: {
  isDisabled: boolean;
  /// The Hugging Face task of the category being edited.
  task: string;
  title: string;
  onSubmit: (params: Record<string, string>) => Promise<ActResult>;
  /// Called with the catalog name once the entry exists: adding a model without
  /// its weights leaves a row that a launch refuses (« not in HF cache »).
  onDownload?: (modelName: string) => Promise<void>;
}) {
  const t = useT();
  const empty = { name: "", hf_model_id: "", engine: "vllm", vllm_args: "" };
  const [isOpen, setIsOpen] = useState(false);
  const [m, setM] = useState(empty);
  const [preset, setPreset] = useState<HfPreset | null>(null);
  const [downloading, setDownloading] = useState(false);
  const engine = ENGINES[m.engine] ?? ENGINES.vllm;
  return (
    <>
      <Button
        label={title}
        variant="secondary"
        size="sm"
        icon={<Icon icon={PlusIcon} size="sm" />}
        isDisabled={isDisabled}
        onClick={() => { setM(empty); setIsOpen(true); }}
      />
      <Dialog isOpen={isOpen} onOpenChange={setIsOpen} purpose="form">
        <DialogHeader title={title} subtitle={t("Le modèle rejoint le catalogue ; il se lance ensuite depuis sa carte.")} />
        <VStack gap={3}>
          <HfModelSearch
            task={task}
            isDisabled={isDisabled || downloading}
            onPick={(p) => {
              setPreset(p);
              setM((s) => ({
                ...s,
                name: p.name ?? s.name,
                hf_model_id: p.hf_model_id ?? s.hf_model_id,
                engine: p.engine ?? s.engine,
                vllm_args: p.vllm_args ?? s.vllm_args,
              }));
            }}
          />
          {preset ? <PresetSummary preset={preset} /> : null}
          <Selector
            label={t("Moteur")}
            value={m.engine}
            onChange={(v) => setM((s) => ({ ...s, engine: v ?? "vllm" }))}
            options={Object.entries(ENGINES).map(([value, e]) => ({ value, label: e.label }))}
          />
          <TextInput
            label={t("Nom")}
            description={t("Nom affiché, et nom du modèle dans l'API.")}
            value={m.name}
            onChange={(v) => setM((s) => ({ ...s, name: v }))}
            placeholder={t("ex. {v}").replace("{v}", "qwen3-8b")}
            size="sm"
          />
          <TextInput
            label={t("Identifiant du modèle")}
            description={t(engine.id)}
            value={m.hf_model_id}
            onChange={(v) => setM((s) => ({ ...s, hf_model_id: v }))}
            placeholder={t("ex. {v}").replace("{v}", engine.exampleId)}
            size="sm"
          />
          <TextInput
            label={t("Args du moteur (optionnels)")}
            description={t("Le runner les vérifie au lancement : une option non autorisée y est refusée.")}
            value={m.vllm_args}
            onChange={(v) => setM((s) => ({ ...s, vllm_args: v }))}
            placeholder={t("ex. {v}").replace("{v}", engine.args)}
            size="sm"
          />
          <HStack gap={2} hAlign="end">
            <Button label={t("Annuler")} variant="ghost" size="sm" onClick={() => setIsOpen(false)} />
            <Button
              label={t("Ajouter")}
              variant="primary"
              size="sm"
              icon={<Icon icon={PlusIcon} size="sm" />}
              isDisabled={isDisabled || !m.name.trim() || !m.hf_model_id.trim()}
              onClick={async () => {
                setDownloading(true);
                const res = await onSubmit({ ...m, name: m.name.trim(), hf_model_id: m.hf_model_id.trim() });
                // On failure the dialog stays open (act() toasts the reason).
                if (res.ok) {
                  // …and the weights come down right away: the entry alone is
                  // useless, a launch would answer « not in HF cache ».
                  if (onDownload) await onDownload(m.name.trim());
                  setIsOpen(false);
                }
                setDownloading(false);
              }}
            />
          </HStack>
        </VStack>
      </Dialog>
    </>
  );
}
