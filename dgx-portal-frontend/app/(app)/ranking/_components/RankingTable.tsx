"use client";
// The leaderboard rows. Edge-to-edge table, no Card: dense data reads in rows.
import { useEffect, useRef, useState } from "react";
import { VStack, HStack } from "@astryxdesign/core/Stack";
import { Text } from "@astryxdesign/core/Text";
import { Badge } from "@astryxdesign/core/Badge";
import { Button } from "@astryxdesign/core/Button";
import { ProgressBar } from "@astryxdesign/core/ProgressBar";
import { Table, proportional, pixel, useTableStickyColumns } from "@astryxdesign/core/Table";
import type { TableColumn } from "@astryxdesign/core/Table";
import { UserGroupIcon } from "@heroicons/react/24/outline";
import { Icon } from "@astryxdesign/core/Icon";
import { UserAvatar } from "@/lib/user-avatar";
import { useT, useLocale } from "@/lib/i18n";
import { useIsNarrow } from "@/lib/useIsNarrow";
import { countNum } from "@/lib/ranking-format";
import { Trend } from "./Trend";
import { money, pct, type RankingData, type RankRow } from "./types";

const MEDALS: Record<number, string> = { 1: "🥇", 2: "🥈", 3: "🥉" };

export function metricLabel(metric: string): string {
  return ({ completion: "Généré", prompt: "Entrée", requests: "Requêtes", per_request: "Tokens / requête" } as
    Record<string, string>)[metric] ?? "Total";
}

type Props = {
  data: RankingData;
  rows: RankRow[];
  /** Opens one account's detail (itself, or any account for an admin). */
  onOpen: (username: string) => void;
};

export function RankingTable({ data, rows, onOpen }: Props) {
  const t = useT();
  const locale = useLocale();
  const isNarrow = useIsNarrow();
  const isGroup = data.by === "group";
  const perRequest = data.metric === "per_request";

  // Below 1024 px the table scrolls horizontally (six or seven columns do not
  // fit a phone): pin Rank and Account so each row keeps its identity while the
  // other columns scroll under them. Astryx's sticky-columns plugin derives
  // the offsets from the real column widths, pins the header cells too, keeps
  // the hover overlay and row dividers on the pinned cells and adds a shadow
  // only while hidden columns remain to the right. Desktop keeps the plain
  // table: the plugin is a no-op when `startKeys` is undefined.
  const stickyColumns = useTableStickyColumns<RankRow>({
    startKeys: isNarrow ? ["rank", "username"] : undefined,
  });

  // The scroll hint is only rendered when the table really overflows: at
  // 768 px all six columns still fit, and announcing a scroll there would be
  // wrong. The Astryx scroll wrapper is the only box that exposes the
  // comparison; observing it (and the table) covers viewport resizes and
  // column changes without reading layout on every render.
  const tableWrapRef = useRef<HTMLDivElement | null>(null);
  const [hasOverflow, setHasOverflow] = useState(false);
  useEffect(() => {
    // Nothing to observe on desktop: the previous narrow width's value stays
    // but `isNarrow && hasOverflow` hides it, and the next narrow pass
    // measures again. Avoids a synchronous setState in the effect body.
    if (!isNarrow) return;
    const scroller = tableWrapRef.current?.querySelector<HTMLElement>(".astryx-table-scroll-wrapper");
    if (!scroller) return;
    const measure = () => setHasOverflow(scroller.scrollWidth > scroller.clientWidth + 1);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(scroller);
    // The inner wrapper fills the viewport; the table is the box whose width
    // follows the columns, so observe it too.
    const table = scroller.querySelector("table");
    if (table) observer.observe(table);
    return () => observer.disconnect();
  }, [isNarrow, rows.length, data.metric, data.by, data.is_admin, data.model]);

  const name = (r: RankRow) => {
    if (r.username === null) return t(isGroup ? "Groupe masqué" : "Compte anonyme");
    if (r.username === "unknown") return t("Clés non attribuées");
    if (isGroup && r.username === "Sans groupe") return t("Sans groupe");    // the server's label
    return r.username;
  };

  const columns: TableColumn<RankRow>[] = [
    {
      // The pinned header must show its whole label: "Rank"/"Rang" needs
      // 39-40 px at the 16 px phone size (35 px at 14 px on tablets). 68 px
      // leaves 44 px of content once the 24 px container inset is taken off
      // and the end padding is dropped in globals.css; 56 px left 24 px and
      // clipped it to "Ran". Desktop keeps its 76 px column.
      key: "rank", header: t("Rang"), width: pixel(isNarrow ? 68 : 76),
      renderCell: (r) => (
        <Text weight="bold" hasTabularNumbers color={r.is_unattributed ? "secondary" : undefined}>
          {r.rank ? MEDALS[r.rank] ?? String(r.rank) : "—"}
        </Text>
      ),
    },
    {
      key: "username", header: t(isGroup ? "Groupe" : "Compte"),
      // 140 px (`minWidth`, 124 px of content) is the measured floor for a
      // phone row. A 16 px "demo" row naturally needs avatar 24 + button 64 +
      // "you" badge 39 + two 8 px gaps = 143 px; the old 132 px column squeezed
      // the button to 47 px and the badge to 29 px, ellipsising both ("d…" /
      // "y…"). Below 768 px the current account's own avatar is hidden
      // (globals.css): button 64 + badge 39 + one 8 px gap = 111 px in 124 px,
      // so the name and badge stay whole. Other rows keep their avatar and
      // still fit 8-character names (24 + 8 + 90 px).
      // Pinned block: 68 + 140 = 208 px -> 112 px visible at 320 px, enough
      // for the whole 93 px share column (and the whole 112 px metric column
      // when the share column is absent, i.e. Tokens / request).
      width: proportional(3, isNarrow ? { minWidth: 140 } : undefined),
      renderCell: (r) => {
        const canOpen = !isGroup && !r.is_unattributed && r.username !== null && (r.is_me || data.is_admin);
        return (
          <VStack gap={1}>
            <HStack gap={2} vAlign="center"
              className={r.is_me && !isGroup ? "ranking-account-row is-me" : "ranking-account-row"}>
              {/* No face for unassigned keys, anonymous accounts or groups. */}
              {isGroup ? <Icon icon={UserGroupIcon} size="sm" />
                : !r.is_unattributed && <UserAvatar avatarId={r.avatar_id} username={r.username ?? "anonyme"} size="sm" />}
              {canOpen ? (
                <Button label={name(r)} variant="ghost" size="sm" onClick={() => onOpen(r.username!)} />
              ) : (
                <Text weight={r.is_me ? "bold" : undefined}
                  color={r.is_unattributed || r.username === null ? "secondary" : undefined}>{name(r)}</Text>
              )}
              {r.is_me && <Badge label={t("toi")} variant="neutral" />}
              {isGroup && r.members ? (
                <Text type="supporting" color="secondary">
                  {t(r.members > 1 ? "{n} membres" : "{n} membre").replace("{n}", String(r.members))}
                </Text>
              ) : null}
            </HStack>
            {/* Under 0,5 % a model reads « 0 % »: noise, not information. */}
            {r.models.some((m) => m.share_pct >= 0.5) && !data.model ? (
              <Text type="supporting" color="secondary">
                {r.models.filter((m) => m.share_pct >= 0.5)
                  .map((m) => `${m.model} ${pct(m.share_pct, locale, 0)}`).join(" · ")}
              </Text>
            ) : null}
          </VStack>
        );
      },
    },
  ];
  if (!perRequest) {
    columns.push({
      key: "share_pct", header: t("Part du total"),
      width: proportional(2, isNarrow ? { minWidth: 88 } : undefined),
      renderCell: (r) => (
        <VStack gap={1}>
          <Text hasTabularNumbers size="sm" color={r.is_unattributed ? "secondary" : undefined}>
            {pct(r.share_pct ?? 0, locale)}
          </Text>
          <ProgressBar label={t("Part du total")} isLabelHidden value={Math.min(100, r.share_pct ?? 0)} />
        </VStack>
      ),
    });
  }
  columns.push(
    {
      key: "value", header: t(metricLabel(data.metric)),
      // A fixed 112 px below 1024 px (96 px of content) keeps a 9-digit value
      // on one line: "213,523,713" is 89 px at 16 px and 87 px in French.
      // A proportional column with `minWidth: 104` would push its 3:2 ratio
      // onto Account (floor 1.5 x 104 = 156 px), leaving only 92 px visible at
      // 320 px and hiding every whole column. Desktop keeps the proportional
      // column (134.8 px at 1024 px). Ten-digit counts are compacted by
      // `countNum` instead of being clipped by the nowrap rule.
      width: isNarrow ? pixel(112) : proportional(2), align: "end",
      renderCell: (r) => (
        <VStack gap={0} align="end">
          <Text weight="bold" hasTabularNumbers className="ranking-metric-value">{countNum(r.value, locale, isNarrow)}</Text>
          {/* What explains the figure: the generated part of a total, the
              requests behind an average, the size behind a request count. */}
          <Text type="supporting" color="secondary">
            {data.metric === "total"
              ? t("dont {n} générés").replace("{n}", countNum(r.completion, locale, isNarrow))
              : perRequest
                ? t("{n} requêtes").replace("{n}", countNum(r.requests, locale, isNarrow))
                : data.metric === "requests"
                  ? t("{n} tokens").replace("{n}", countNum(r.tokens, locale, isNarrow))
                  : null}
          </Text>
          <Text type="supporting" color="secondary">≈ {money(r.cost, data.prices.currency, locale)}</Text>
        </VStack>
      ),
    },
    {
      key: "trend", header: t("Tendance"), width: pixel(112),
      renderCell: (r) => <Trend points={r.trend} myself={r.is_me} />,
    },
    {
      key: "delta",
      header: data.has_prev ? t("Évolution vs {p}").replace("{p}", t(data.prev_label)) : t("Évolution"),
      width: pixel(104), align: "end",
      renderCell: (r) =>
        r.delta == null ? (
          <Text type="supporting" color="secondary">—</Text>
        ) : (
          <Text type="supporting" color={r.delta >= 0 ? "accent" : "secondary"} hasTabularNumbers>
            {r.delta >= 0 ? "▲" : "▼"} {pct(Math.abs(r.delta), locale, 0)}
          </Text>
        ),
    },
  );
  if (data.is_admin && !isGroup) {
    columns.push({
      key: "quota_pct", header: t("Quota utilisé"), width: pixel(104), align: "end",
      renderCell: (r) =>
        r.quota_pct == null ? (
          <Text type="supporting" color="secondary">{r.is_unattributed ? "—" : t("illimité")}</Text>
        ) : (
          <VStack gap={1}>
            <Text type="supporting" hasTabularNumbers>{pct(r.quota_pct, locale, 0)}</Text>
            <ProgressBar label={t("Quota utilisé")} isLabelHidden value={Math.min(100, r.quota_pct)}
              variant={r.quota_pct >= 90 ? "warning" : "accent"} />
          </VStack>
        ),
    });
  }
  return (
    <VStack gap={1} ref={tableWrapRef}>
      {isNarrow && hasOverflow && (
        <Text type="supporting" color="secondary">
          {t("Faites défiler le tableau horizontalement pour voir toutes les colonnes.")}
        </Text>
      )}
      <Table data={rows} columns={columns} idKey={(r) => r.username ?? r.anon_id ?? String(r.rank)}
        density="compact" hasHover verticalAlign="middle" plugins={{ stickyColumns }} />
    </VStack>
  );
}
