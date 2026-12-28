"use client";

// Admin-only live supervision card on the home page. It answers « who is using
// the DGX right now », how many sessions each account occupies, and how many
// tokens each generated today — with the account's avatar.
//
// The data comes from GET /api/admin/live (2 s poll, no 15 s home cache):
// the engine (/metrics + /slots), LiteLLM /health/backlog, the dgx_inflight
// callback (per-request identity), the portal's in-flight rows (live tokens and
// decode clock) and LiteLLM_SpendLogs (today's completed tokens per account).
// A missing source is shown as missing, never turned into « nobody ».

import { useCallback, useEffect, useRef, useState } from "react";
import { VStack, HStack, StackItem } from "@astryxdesign/core/Stack";
import { Grid } from "@astryxdesign/core/Grid";
import { Card } from "@astryxdesign/core/Card";
import { Text } from "@astryxdesign/core/Text";
import { Badge } from "@astryxdesign/core/Badge";
import { StatusDot } from "@astryxdesign/core/StatusDot";
import { Button } from "@astryxdesign/core/Button";
import { Icon } from "@astryxdesign/core/Icon";
import { Divider } from "@astryxdesign/core/Divider";
import { ProgressBar } from "@astryxdesign/core/ProgressBar";
import { SignalIcon, UsersIcon, ChartBarIcon, BoltIcon } from "@heroicons/react/24/outline";
import { getJSON } from "@/lib/api";
import { useT, useLocale } from "@/lib/i18n";
import { UserAvatar } from "@/lib/user-avatar";

type LiveSlots = {
  busy: number;
  total: number;
  oldest_s: number | null;
  prompt_total: number;
  prompt_processed: number;
};

type LiveModelHealth = {
  up?: boolean;
  model?: string | null;
  engine?: string;
  running?: number;
  waiting?: number;
  max_seqs?: number | null;
  tps?: number | null;
  ttft?: number | null;
  slots?: LiveSlots | null;
} | null;

type LiveUser = {
  username: string;
  fullname: string;
  avatar_id: string | null;
  is_admin: boolean;
  blocked: boolean;
  live: boolean;
  sessions: number;
  portal_sessions: number;
  gateway_sessions: number;
  since_s: number | null;
  models: string[];
  live_tokens: number;
  live_tps: number | null;
  generated_today: number;
  prompt_today: number;
  cache_read_today: number;
  total_today: number;
  avg_tps_today: number | null;
  requests_today: number;
  last_s: number | null;
};

type LiveGateway = {
  in_flight: number | null;
  admitted: number | null;
  queued: number | null;
  rejected: number | null;
};

type LiveSummary = {
  active_users: number;
  active_sessions: number;
  users_today: number;
  generated_today: number;
  prompt_today: number;
  cache_today: number;
  total_today: number;
  requests_today: number;
  live_tokens: number;
  engine_busy: number | null;
  engine_total: number | null;
};

export type LiveData = {
  modelhealth: LiveModelHealth;
  gateway: LiveGateway | null;
  chat_aliases?: string[];
  summary: LiveSummary;
  users: LiveUser[];
  sources: { callback: boolean; spend: boolean; gateway: boolean };
  generated_at: number;
};

function fmtInt(n: number, locale: string): string {
  return Math.round(n).toLocaleString(locale);
}

function fmtDecimal(n: number, locale: string): string {
  return n.toLocaleString(locale, { maximumFractionDigits: 2 });
}

function fmtCompact(n: number, locale: string): string {
  if (!Number.isFinite(n) || Math.abs(n) < 1000) return fmtInt(n, locale);
  return new Intl.NumberFormat(locale, { notation: "compact", maximumFractionDigits: 1 }).format(n);
}

// Short duration for « depuis 12 min » / « la plus ancienne depuis 4 s ».
function shortDuration(seconds: number, t: (s: string) => string): string {
  const s = Math.max(0, seconds);
  if (s < 60) return t("{n} s").replace("{n}", String(Math.max(1, Math.round(s))));
  if (s < 3600) return t("{n} min").replace("{n}", String(Math.round(s / 60)));
  return t("{n} h").replace("{n}", String(Math.round(s / 3600)));
}

function sinceText(seconds: number | null | undefined, t: (s: string) => string): string {
  if (seconds == null) return "";
  return t("depuis {d}").replace("{d}", shortDuration(seconds, t));
}

// Age of a completed request; shares the established msgids of the home panel.
function ago(seconds: number | null | undefined, t: (s: string) => string): string {
  if (seconds == null) return t("activité inconnue");
  if (seconds < 5) return t("à l'instant");
  if (seconds < 60) return t("il y a {n} s").replace("{n}", String(Math.round(seconds)));
  if (seconds < 3600) return t("il y a {n} min").replace("{n}", String(Math.round(seconds / 60)));
  return t("il y a {n} h").replace("{n}", String(Math.round(seconds / 3600)));
}

function modelSummary(models: string[]): string {
  if (models.length === 0) return "";
  if (models.length <= 2) return models.join(" · ");
  return `${models.slice(0, 2).join(" · ")} +${models.length - 2}`;
}

// A request can name a stale model group (`qwen4-…`) while the engine serves a
// different model (LiteLLM routes every registered alias to the same engine);
// the engine is the truth. Show what is served, and what the client asked for
// when the two differ (virtual chat aliases such as `auto-model` and
// `custom/auto-model` are deliberately ignored).
function activeModelLine(u: LiveUser, servedModel: string, chatAliases: string[], t: (s: string) => string): string {
  const served = servedModel.trim();
  const ignored = new Set(chatAliases.length > 0 ? chatAliases : ["auto-model", "custom/auto-model"]);
  const requested = u.models.filter((m) => m && m !== served && !ignored.has(m));
  const servedLabel = served ? t("servi : {m}").replace("{m}", served) : "";
  const requestedLabel = requested.length > 0 ? t("demandé : {m}").replace("{m}", modelSummary(requested)) : "";
  if (servedLabel && requestedLabel) return `${servedLabel} · ${requestedLabel}`;
  return servedLabel || requestedLabel || t("modèle en cours d'identification");
}

export function AdminLiveCard() {
  const t = useT();
  const numLocale = useLocale();
  const [data, setData] = useState<LiveData | null>(null);
  const [error, setError] = useState(false);
  const alive = useRef(true);

  const load = useCallback(() => {
    if (document.visibilityState !== "visible") return;
    getJSON<LiveData>("/api/admin/live")
      .then((d) => {
        if (!alive.current) return;
        setData(d);
        setError(false);
      })
      .catch(() => {
        if (!alive.current) return;
        setError(true);
      });
  }, []);

  useEffect(() => {
    alive.current = true;
    load();
    const id = setInterval(load, 2000);
    return () => {
      alive.current = false;
      clearInterval(id);
    };
  }, [load]);

  const mh = data?.modelhealth ?? null;
  const slots = mh?.slots ?? null;
  const busy = slots?.busy ?? mh?.running ?? 0;
  const total = slots?.total ?? mh?.max_seqs ?? null;
  const summary = data?.summary;
  const gateway = data?.gateway ?? null;
  const active = data ? data.users.filter((u) => u.live) : [];
  const activeSessions = summary?.active_sessions ?? 0;
  const today = data
    ? [...data.users]
        .filter((u) => u.requests_today > 0 || u.generated_today > 0)
        .sort((a, b) => b.generated_today - a.generated_today || b.total_today - a.total_today || a.username.localeCompare(b.username))
        .slice(0, 8)
    : [];
  const updatedAt =
    data?.generated_at != null
      ? new Date(data.generated_at * 1000).toLocaleTimeString(numLocale, { hour: "2-digit", minute: "2-digit", second: "2-digit" })
      : null;
  const unattributed = busy > activeSessions ? busy - activeSessions : 0;

  return (
    <Card>
      <VStack gap={4}>
        <HStack hAlign="between" vAlign="center" wrap="wrap" gap={3}>
          <HStack gap={3} vAlign="center">
            <Icon icon={SignalIcon} size="md" />
            <VStack gap={0}>
              <HStack gap={2} vAlign="center" wrap="wrap">
                <Text size="lg" weight="semibold">{t("Supervision DGX en direct")}</Text>
                <Badge label={t("Admin uniquement")} variant="warning" />
                {active.length > 0 && (
                  <HStack gap={1} vAlign="center">
                    <StatusDot variant="success" isPulsing label={t("En direct")} />
                    <Text type="supporting" color="secondary">{t("En direct")}</Text>
                  </HStack>
                )}
              </HStack>
              <Text type="supporting" color="secondary">
                {t("Qui utilise le modèle, sessions occupées et tokens générés aujourd'hui.")}
              </Text>
            </VStack>
          </HStack>
          <HStack gap={2} vAlign="center" wrap="wrap">
            {updatedAt && (
              <Text type="supporting" color="secondary" hasTabularNumbers>
                {t("Mis à jour à {time}").replace("{time}", updatedAt)}
              </Text>
            )}
          </HStack>
        </HStack>

        {error && data && (
          <Text type="supporting" color="secondary">
            {t("Actualisation impossible — dernières données connues.")}
          </Text>
        )}

        {!data ? (
          error ? (
            <Text color="secondary">{t("La supervision en direct est momentanément indisponible.")}</Text>
          ) : (
            <ProgressBar label={t("Chargement de la supervision…")} isIndeterminate isLabelHidden />
          )
        ) : (
          <>
            <Grid columns={{ minWidth: 170, max: 4 }} gap={3}>
              <Card variant="muted" padding={3}>
                <VStack gap={1}>
                  <HStack gap={1} vAlign="center">
                    <Icon icon={BoltIcon} size="sm" />
                    <Text type="supporting" color="secondary">{t("Sessions moteur")}</Text>
                  </HStack>
                  <Text size="xl" weight="bold" hasTabularNumbers>
                    {busy}{total != null ? ` / ${total}` : ""}
                  </Text>
                  {total != null && total > 0 && (
                    <ProgressBar
                      label={t("{n} session(s) occupée(s) sur {total}").replace("{n}", String(busy)).replace("{total}", String(total))}
                      isLabelHidden
                      value={Math.min(busy, total)}
                      max={total}
                    />
                  )}
                  <Text type="supporting" color="secondary" hasTabularNumbers>
                    {mh && mh.up === false
                      ? t("Aucun modèle actif")
                      : busy > 0
                        ? (slots?.oldest_s != null
                            ? t("la plus ancienne depuis {d}").replace("{d}", shortDuration(slots.oldest_s, t))
                            : t("En cours"))
                        : activeSessions > 0
                          ? t("En préparation")
                          : t("Moteur au repos")}
                    {mh?.waiting ? ` · ${t("{n} en attente").replace("{n}", String(mh.waiting))}` : ""}
                  </Text>
                </VStack>
              </Card>

              <Card variant="muted" padding={3}>
                <VStack gap={1}>
                  <HStack gap={1} vAlign="center">
                    <Icon icon={UsersIcon} size="sm" />
                    <Text type="supporting" color="secondary">{t("Utilisateurs actifs")}</Text>
                  </HStack>
                  <Text size="xl" weight="bold" hasTabularNumbers>{summary?.active_users ?? 0}</Text>
                  <Text type="supporting" color="secondary" hasTabularNumbers>
                    {t("sur {n} compte(s) aujourd'hui").replace("{n}", String(summary?.users_today ?? 0))}
                  </Text>
                </VStack>
              </Card>

              <Card variant="muted" padding={3}>
                <VStack gap={1}>
                  <HStack gap={1} vAlign="center">
                    <Icon icon={ChartBarIcon} size="sm" />
                    <Text type="supporting" color="secondary">{t("Tokens générés aujourd'hui")}</Text>
                  </HStack>
                  <Text size="xl" weight="bold" hasTabularNumbers>
                    {data.sources.spend ? fmtCompact(summary?.generated_today ?? 0, numLocale) : "—"}
                  </Text>
                  <Text type="supporting" color="secondary" hasTabularNumbers>
                    {data.sources.spend
                      ? t("{n} requête(s) · {m} tokens d'entrée")
                          .replace("{n}", String(summary?.requests_today ?? 0))
                          .replace("{m}", fmtCompact(summary?.prompt_today ?? 0, numLocale)) +
                        ((summary?.cache_today ?? 0) > 0
                          ? ` · ${t("{n} en cache").replace("{n}", fmtCompact(summary?.cache_today ?? 0, numLocale))}`
                          : "")
                      : t("Base LiteLLM non connectée")}
                  </Text>
                </VStack>
              </Card>

              <Card variant="muted" padding={3}>
                <VStack gap={1}>
                  <HStack gap={1} vAlign="center">
                    <Icon icon={BoltIcon} size="sm" />
                    <Text type="supporting" color="secondary">{t("Débit moteur")}</Text>
                  </HStack>
                  <Text size="xl" weight="bold" hasTabularNumbers>
                    {mh?.tps != null ? `${fmtDecimal(mh.tps, numLocale)} ${t("tok/s")}` : "—"}
                  </Text>
                  <Text type="supporting" color="secondary" hasTabularNumbers>
                    {`TTFT ${mh?.ttft != null ? `${fmtDecimal(mh.ttft, numLocale)} s` : "—"}`}
                    {gateway?.in_flight != null
                      ? ` · ${t("{n} en vol sur la passerelle").replace("{n}", String(gateway.in_flight))}`
                      : ""}
                    {(gateway?.queued ?? 0) > 0
                      ? ` · ${t("{n} en attente").replace("{n}", String(gateway?.queued ?? 0))}`
                      : ""}
                    {(gateway?.rejected ?? 0) > 0
                      ? ` · ${t("{n} rejetée(s)").replace("{n}", String(gateway?.rejected ?? 0))}`
                      : ""}
                  </Text>
                </VStack>
              </Card>
            </Grid>

            <Divider />

            <VStack gap={2}>
              <HStack hAlign="between" vAlign="center" wrap="wrap" gap={2}>
                <HStack gap={2} vAlign="center">
                  <Text weight="semibold">{t("En cours d'utilisation")}</Text>
                  <Badge label={String(active.length)} variant={active.length > 0 ? "success" : "neutral"} />
                </HStack>
                {total != null && total > 0 && (
                  <Text type="supporting" color="secondary" hasTabularNumbers>
                    {t("{n} session(s) occupée(s) sur {total}")
                      .replace("{n}", String(busy))
                      .replace("{total}", String(total))}
                  </Text>
                )}
              </HStack>

              {active.length === 0 ? (
                <HStack gap={2} vAlign="center" padding={2}>
                  <StatusDot variant="neutral" label={t("Aucune session en cours")} />
                  <Text color="secondary">
                    {busy > 0
                      ? t("Le moteur travaille, mais aucune identité n'est disponible pour l'instant.")
                      : t("Personne n'utilise le modèle en ce moment.")}
                  </Text>
                </HStack>
              ) : (
                <VStack gap={0}>
                  {active.map((u, i) => (
                    <VStack key={u.username} gap={0}>
                      {i > 0 && <Divider />}
                      <HStack gap={3} vAlign="center" wrap="wrap" padding={2}>
                        <UserAvatar avatarId={u.avatar_id} username={u.username} name={u.fullname} size="md" />
                        <StackItem size="fill">
                          <VStack gap={0}>
                            <HStack gap={2} vAlign="center" wrap="wrap">
                              <Text weight="semibold" maxLines={1}>{u.fullname}</Text>
                              {u.is_admin && <Badge label={t("Admin")} variant="warning" />}
                              {u.blocked && (
                                <HStack gap={1} vAlign="center">
                                  <StatusDot variant="error" label={t("Bloqué")} />
                                  <Text type="supporting" color="secondary">{t("Bloqué")}</Text>
                                </HStack>
                              )}
                              <HStack gap={1} vAlign="center">
                                <StatusDot variant="success" isPulsing label={t("En cours")} />
                                <Text type="supporting" color="secondary" hasTabularNumbers>
                                  {t("{n} session(s)").replace("{n}", String(u.sessions))}
                                  {u.since_s != null ? ` · ${sinceText(u.since_s, t)}` : ""}
                                </Text>
                              </HStack>
                            </HStack>
                            <Text type="supporting" color="secondary" maxLines={1}>
                              {u.username !== u.fullname ? `@${u.username} · ` : ""}
                              {activeModelLine(u, mh?.model ?? "", data?.chat_aliases ?? [], t)}
                            </Text>
                          </VStack>
                        </StackItem>
                        <HStack gap={4} vAlign="center" wrap="wrap">
                          <VStack gap={0} align="end">
                            <Text type="supporting" color="secondary">{t("Décodés en cours")}</Text>
                            <Text weight="semibold" hasTabularNumbers>
                              {u.live_tokens > 0 ? `≈ ${fmtInt(u.live_tokens, numLocale)}` : "—"}
                              {u.live_tps != null ? ` · ${fmtDecimal(u.live_tps, numLocale)} ${t("tok/s")}` : ""}
                            </Text>
                          </VStack>
                          <VStack gap={0} align="end">
                            <Text type="supporting" color="secondary">{t("Générés aujourd'hui")}</Text>
                            <Text weight="semibold" hasTabularNumbers>
                              {data.sources.spend ? fmtInt(u.generated_today, numLocale) : "—"}
                            </Text>
                          </VStack>
                        </HStack>
                      </HStack>
                    </VStack>
                  ))}
                </VStack>
              )}

              {unattributed > 0 && active.length > 0 && (
                <Text type="supporting" color="secondary">
                  {t("{n} session(s) du moteur ne sont pas encore attribuées.").replace("{n}", String(unattributed))}
                </Text>
              )}
              {!data.sources.callback && (
                <Text type="supporting" color="secondary">
                  {t("Attribution partielle : le callback LiteLLM n'est pas lisible, seules les sessions du portail sont visibles.")}
                </Text>
              )}
              {!data.sources.gateway && (
                <Text type="supporting" color="secondary">
                  {t("Passerelle LiteLLM injoignable : les compteurs en vol ne sont pas disponibles.")}
                </Text>
              )}
            </VStack>

            <Divider />

            <VStack gap={2}>
              <HStack hAlign="between" vAlign="center" wrap="wrap" gap={2}>
                <HStack gap={2} vAlign="center">
                  <Icon icon={ChartBarIcon} size="sm" />
                  <Text weight="semibold">{t("Classement des tokens générés aujourd'hui")}</Text>
                </HStack>
                {data.sources.spend && (
                  <Text type="supporting" color="secondary">{t("Depuis minuit, heure locale")}</Text>
                )}
              </HStack>

              {!data.sources.spend ? (
                <Text color="secondary">{t("Base LiteLLM non connectée : les tokens du jour sont indisponibles.")}</Text>
              ) : today.length === 0 ? (
                <Text color="secondary">{t("Aucun token généré aujourd'hui.")}</Text>
              ) : (
                <VStack gap={0}>
                  {today.map((u, i) => (
                    <VStack key={u.username} gap={0}>
                      {i > 0 && <Divider />}
                      <HStack gap={3} vAlign="center" wrap="wrap" padding={2}>
                        <Text type="supporting" color="secondary" hasTabularNumbers>{i + 1}.</Text>
                        <UserAvatar avatarId={u.avatar_id} username={u.username} name={u.fullname} size="sm" />
                        <StackItem size="fill">
                          <VStack gap={0}>
                            <HStack gap={2} vAlign="center" wrap="wrap">
                              <Text weight="semibold" maxLines={1}>{u.fullname}</Text>
                              {u.is_admin && <Badge label={t("Admin")} variant="warning" />}
                              {u.blocked && (
                                <HStack gap={1} vAlign="center">
                                  <StatusDot variant="error" label={t("Bloqué")} />
                                  <Text type="supporting" color="secondary">{t("Bloqué")}</Text>
                                </HStack>
                              )}
                              {u.live && <StatusDot variant="success" isPulsing label={t("En cours")} />}
                            </HStack>
                            <Text type="supporting" color="secondary" maxLines={1}>
                              @{u.username}
                              {" · "}
                              {u.live ? t("En cours") : ago(u.last_s, t)}
                            </Text>
                          </VStack>
                        </StackItem>
                        <HStack gap={4} vAlign="center" wrap="wrap">
                          <VStack gap={0} align="end">
                            <Text type="supporting" color="secondary">{t("Générés")}</Text>
                            <Text weight="semibold" hasTabularNumbers>{fmtInt(u.generated_today, numLocale)}</Text>
                          </VStack>
                          <VStack gap={0} align="end">
                            <Text type="supporting" color="secondary">{t("Entrée")}</Text>
                            <Text weight="semibold" hasTabularNumbers>{fmtInt(u.prompt_today, numLocale)}</Text>
                          </VStack>
                          <VStack gap={0} align="end">
                            <Text type="supporting" color="secondary">{t("Débit moy.")}</Text>
                            <Text weight="semibold" hasTabularNumbers>
                              {u.avg_tps_today != null ? `≈ ${fmtDecimal(u.avg_tps_today, numLocale)} ${t("tok/s")}` : "—"}
                            </Text>
                          </VStack>
                          <VStack gap={0} align="end">
                            <Text type="supporting" color="secondary">{t("Requêtes")}</Text>
                            <Text weight="semibold" hasTabularNumbers>{fmtInt(u.requests_today, numLocale)}</Text>
                          </VStack>
                        </HStack>
                      </HStack>
                    </VStack>
                  ))}
                </VStack>
              )}
            </VStack>

            <Divider />
            <HStack hAlign="between" vAlign="center" wrap="wrap" gap={2}>
              <Text type="supporting" color="secondary">
                {t("Sources : moteur DGX, callback LiteLLM, SpendLogs · rafraîchi toutes les 2 s.")}
              </Text>
              <Button label={t("Voir les utilisateurs")} variant="ghost" size="sm" href="/admin?tab=users" />
            </HStack>
          </>
        )}
      </VStack>
    </Card>
  );
}
