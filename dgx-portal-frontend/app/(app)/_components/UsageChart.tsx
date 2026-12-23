"use client";

import {
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
  type CSSProperties,
  type FocusEvent as ReactFocusEvent,
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { Card } from "@astryxdesign/core/Card";
import { VStack } from "@astryxdesign/core/Stack";
import { Text } from "@astryxdesign/core/Text";
import { VisuallyHidden } from "@astryxdesign/core/VisuallyHidden";
import { useAnnounce } from "@astryxdesign/core/hooks";
import { useLocale, useT } from "@/lib/i18n";
import {
  chartGeometry,
  chartMax,
  chartSummaryStats,
  clampIndex,
  formatHourLabel,
  formatTokens,
  hourTickIndexes,
  indexForHour,
  isChartNavKey,
  nearestPointIndex,
  pointX,
  pointY,
  stepActiveIndex,
  tooltipPlacement,
  valueTicks,
  type UsagePoint,
} from "@/lib/usage-chart";

/** CSS custom properties carried by the HTML tooltip layer. */
type TipStyle = CSSProperties & {
  "--usage-tip-x": string;
  "--usage-tip-y": string;
};

/** Hourly token usage, as a line + area chart.
 *
 *  The SVG stays the resting drawing it always was (area, line, ticks); the
 *  interaction is added around it: one cursor index drives a crosshair and a
 *  positioned HTML tooltip, for both pointer and keyboard. The tooltip is an
 *  HTML layer because Astryx `Tooltip` inserts HTML, which is invalid inside
 *  an `<svg>` — the browser strips it (see ActivityHeatmap's note). Screen
 *  readers get a summary plus a visually-hidden table, and keyboard moves
 *  through the chart's shared live region; the 24 points never become 24 tab
 *  stops. */
export function UsageChart({ points }: { points: UsagePoint[] }) {
  const svgRef = useRef<SVGSVGElement>(null);
  const wrapperRef = useRef<HTMLElement>(null);
  // True between pointerdown and pointerup, so a pointer-initiated focus does
  // not overwrite the point the pointer selected with the keyboard cursor.
  const pointerDownRef = useRef(false);

  // Measured live: the viewBox must match the container's real width
  // so the plot fills the whole card — otherwise the SVG (fixed ratio,
  // "meet" by default) ends up letterboxed with empty space on each side.
  const [W, setW] = useState(760);
  const [hoverIndex, setHoverIndex] = useState<number | null>(null);
  // True when the current hover cursor was opened by a touch tap; that kind
  // of tooltip has no hover-out and needs the outside-tap listener below.
  const [touchCursor, setTouchCursor] = useState(false);
  const [keyIndex, setKeyIndex] = useState<number | null>(null);
  const t = useT();
  const numLocale = useLocale();
  const announce = useAnnounce({ hasReplace: true });
  const summaryId = useId();
  const helpId = useId();

  useEffect(() => {
    const el = svgRef.current;
    if (!el) return;
    const ro = new ResizeObserver((entries) => {
      const w = entries[0]?.contentRect.width;
      if (w) setW(w);
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const count = points.length;
  const geometry = chartGeometry(W);
  const H = geometry.height;
  const max = chartMax(points);
  // Highlight from the keyboard cursor, or from the last pointer position.
  // Kept as one index so a 5 s data refresh leaves the cursor where it was.
  const activeIndex = clampIndex(hoverIndex ?? keyIndex, count);
  const activePoint = activeIndex == null ? undefined : points[activeIndex];
  const activeX = activeIndex == null ? 0 : pointX(activeIndex, count, geometry);
  const activeY = activePoint ? pointY(activePoint.tokens, max, geometry) : 0;
  const placement = activePoint ? tooltipPlacement(activeX, activeY, geometry) : null;

  // Keep the existing drawing verbatim (same coordinates, same tokens) and
  // only guard the empty/single-value cases the old path builder assumed away.
  const line =
    count > 1
      ? points
          .map(
            (p, i) =>
              `${i === 0 ? "M" : "L"}${pointX(i, count, geometry)},${pointY(p.tokens, max, geometry)}`,
          )
          .join(" ")
      : "";
  const baseline = geometry.padTop + geometry.plotHeight;
  const area =
    count > 1
      ? `${line} L${pointX(count - 1, count, geometry)},${baseline} L${pointX(0, count, geometry)},${baseline} Z`
      : "";
  const ticks = valueTicks(max);
  const hourTicks = hourTickIndexes(points);

  const stats = chartSummaryStats(points);
  const peakPoint = stats.peakIndex == null ? undefined : points[stats.peakIndex];
  const summary =
    count === 0
      ? t("Aucune donnée d'utilisation pour l'instant.")
      : peakPoint == null
        ? t("Aucun token utilisé aujourd'hui.")
        : t("Aujourd'hui : {total} tokens au total, pic à {hour} avec {tokens} tokens.")
            .replace("{total}", formatTokens(stats.total, numLocale))
            .replace("{hour}", formatHourLabel(peakPoint.hour, numLocale))
            .replace("{tokens}", formatTokens(stats.peakTokens, numLocale));

  const hourLine = activePoint
    ? t("Aujourd'hui, {hour}").replace("{hour}", formatHourLabel(activePoint.hour, numLocale))
    : "";
  const valueLine = activePoint
    ? `${formatTokens(activePoint.tokens, numLocale)} ${t("tokens")}`
    : "";

  // Localized "today, 14 h: 1 234 tokens", used only for SR announcements.
  // A full msgid (rather than joining pieces with a hardcoded " : ") keeps
  // the English announcement's punctuation correct.
  const describePoint = useCallback(
    (point: UsagePoint) => {
      const hour = formatHourLabel(point.hour, numLocale);
      return t("Aujourd'hui, {hour} : {tokens} tokens")
        .replace("{hour}", hour)
        .replace("{tokens}", formatTokens(point.tokens, numLocale));
    },
    [numLocale, t],
  );

  // Pointer events only read layout when they fire (never during render or
  // SSR). The viewBox width equals the measured CSS width, so clientX maps
  // back to viewBox units before snapping to the nearest hour.
  const indexFromClientX = (clientX: number): number | null => {
    const el = svgRef.current;
    if (!el) return null;
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0) return null;
    return nearestPointIndex(((clientX - rect.left) / rect.width) * W, count, geometry);
  };
  const movePointer = (clientX: number) => {
    const index = indexFromClientX(clientX);
    if (index != null) setHoverIndex(index);
  };

  const onPointerDown = (e: ReactPointerEvent<SVGSVGElement>) => {
    if (e.pointerType === "mouse" && e.button !== 0) return;
    pointerDownRef.current = true;
    setTouchCursor(e.pointerType === "touch");
    movePointer(e.clientX);
  };
  const onPointerMove = (e: ReactPointerEvent<SVGSVGElement>) => {
    if (e.pointerType === "touch") {
      // Touch only moves the cursor while the finger is down.
      if (!pointerDownRef.current) return;
      setTouchCursor(true);
    } else {
      setTouchCursor(false);
    }
    movePointer(e.clientX);
  };
  const onPointerUp = () => {
    pointerDownRef.current = false;
  };
  const onPointerCancel = () => {
    pointerDownRef.current = false;
    setHoverIndex(null);
    setTouchCursor(false);
  };
  const onPointerLeave = (e: ReactPointerEvent<SVGSVGElement>) => {
    pointerDownRef.current = false;
    // A touch keeps its tooltip readable after the finger lifts; a tap
    // outside dismisses it (see the document listener below).
    if (e.pointerType === "touch") return;
    setHoverIndex(null);
    setTouchCursor(false);
  };

  // Touch has no hover-out: dismiss the tooltip on the next tap outside the
  // chart. Only installed while a touch-opened tooltip is showing.
  const touchOpen = activeIndex != null && touchCursor;
  useEffect(() => {
    if (!touchOpen) return;
    const onDocumentPointerDown = (event: PointerEvent) => {
      const wrapper = wrapperRef.current;
      if (wrapper && event.target instanceof Node && wrapper.contains(event.target)) return;
      setHoverIndex(null);
      setTouchCursor(false);
    };
    document.addEventListener("pointerdown", onDocumentPointerDown);
    return () => document.removeEventListener("pointerdown", onDocumentPointerDown);
  }, [touchOpen]);

  const onKeyDown = (e: ReactKeyboardEvent<SVGSVGElement>) => {
    if (!isChartNavKey(e.key)) return;
    // Arrows and Home/End would scroll the page; Escape only needs to be
    // consumed when there is a detail to dismiss.
    if (e.key !== "Escape" || activeIndex != null) e.preventDefault();
    const next = stepActiveIndex(hoverIndex ?? keyIndex, e.key, count);
    setHoverIndex(null);
    setTouchCursor(false);
    setKeyIndex(next);
    if (next == null) {
      announce("");
      return;
    }
    const point = points[next];
    if (point) announce(describePoint(point));
  };

  const onFocus = (e: ReactFocusEvent<SVGSVGElement>) => {
    // Pointer focus is already driven by hoverIndex; only keyboard focus opens
    // the cursor on the current hour (and announces it) so Tab shows a value.
    if (pointerDownRef.current) return;
    let keyboardFocus = true;
    try {
      keyboardFocus = e.currentTarget.matches(":focus-visible");
    } catch {
      // A browser without :focus-visible is assumed keyboard-driven.
    }
    if (!keyboardFocus || count === 0) return;
    setHoverIndex(null);
    setTouchCursor(false);
    // The clock is read here, in a client event, never during render/SSR.
    const next = clampIndex(keyIndex, count) ?? indexForHour(points, new Date().getHours()) ?? 0;
    setKeyIndex(next);
    const point = points[next];
    if (point) announce(describePoint(point));
  };

  const onBlur = () => {
    pointerDownRef.current = false;
    setHoverIndex(null);
    setTouchCursor(false);
    setKeyIndex(null);
    announce("");
  };

  const tipStyle: TipStyle | undefined =
    activePoint && geometry.width > 0
      ? {
          "--usage-tip-x": `${(activeX / geometry.width) * 100}%`,
          "--usage-tip-y": `${(activeY / geometry.height) * 100}%`,
        }
      : undefined;

  return (
    <VStack ref={wrapperRef} gap={0} className="usage-chart">
      {/* The SVG is one tab stop; this summary and the table below expose the
          data without turning 24 points into 24 keyboard stops. */}
      <VisuallyHidden id={summaryId}>{summary}</VisuallyHidden>
      <VisuallyHidden id={helpId}>
        {t(
          "Utilise les flèches gauche et droite pour parcourir les heures ; Home et End pour aller aux extrêmes ; Échap pour masquer le détail.",
        )}
      </VisuallyHidden>
      <svg
        ref={svgRef}
        className="usage-chart-svg"
        viewBox={`0 0 ${W} ${H}`}
        style={{ width: "100%", height: H, display: "block" }}
        tabIndex={0}
        role="application"
        aria-roledescription={t("Graphique interactif")}
        aria-label={t("Graphique de l'utilisation horaire des tokens")}
        aria-describedby={`${summaryId} ${helpId}`}
        onKeyDown={onKeyDown}
        onFocus={onFocus}
        onBlur={onBlur}
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={onPointerUp}
        onPointerCancel={onPointerCancel}
        onPointerLeave={onPointerLeave}>
        {/* Full-size transparent hit area: the pointer reaches the chart even
            where the plot has no painted shape (padding, empty hours). */}
        <rect
          x={0}
          y={0}
          width={W}
          height={H}
          fill="transparent"
          style={{ pointerEvents: "all" }}
          aria-hidden="true"
        />
        {ticks.map((v, g) => {
          const yy = pointY(v, max, geometry);
          return (
            <g key={g}>
              <line
                x1={geometry.padLeft}
                y1={yy}
                x2={geometry.width - geometry.padRight}
                y2={yy}
                style={{ stroke: "var(--color-border)", strokeWidth: 1 }}
              />
              <text
                x={geometry.padLeft - 6}
                y={yy + 3}
                textAnchor="end"
                style={{ fill: "var(--color-text-secondary)", fontSize: 10 }}>
                {Math.round(v)}
              </text>
            </g>
          );
        })}
        {count > 1 && <path d={area} style={{ fill: "var(--color-accent-muted)" }} />}
        {count > 1 && (
          <path
            d={line}
            style={{
              fill: "none",
              stroke: "var(--color-accent)",
              strokeWidth: 2,
              strokeLinejoin: "round",
              strokeLinecap: "round",
            }}
          />
        )}
        {count === 1 && (
          <circle
            cx={pointX(0, 1, geometry)}
            cy={pointY(points[0].tokens, max, geometry)}
            r={3.5}
            style={{ fill: "var(--color-accent)" }}
          />
        )}
        {hourTicks.map((index) => {
          const p = points[index];
          return (
            <text
              key={index}
              x={pointX(index, count, geometry)}
              y={H - geometry.padBottom + 16}
              textAnchor="middle"
              style={{ fill: "var(--color-text-secondary)", fontSize: 10 }}>
              {p.hour}h
            </text>
          );
        })}
        {activePoint && activeIndex != null && (
          <g aria-hidden="true" style={{ pointerEvents: "none" }}>
            <line
              x1={activeX}
              y1={geometry.padTop}
              x2={activeX}
              y2={baseline}
              style={{
                stroke: "var(--color-text-secondary)",
                strokeWidth: 1,
                strokeDasharray: "3 3",
                opacity: 0.6,
              }}
            />
            <circle
              cx={activeX}
              cy={activeY}
              r={4.5}
              style={{
                fill: "var(--color-accent)",
                stroke: "var(--color-background-card)",
                strokeWidth: 2,
              }}
            />
          </g>
        )}
      </svg>
      {/* HTML layer, not SVG <foreignObject> or Astryx Tooltip: the surface
          and text follow the theme tokens and wrap in a narrow card. */}
      {activePoint && placement && (
        <Card
          className="usage-chart-tip"
          data-align={placement.align}
          data-side={placement.side}
          padding={2}
          elevation="med"
          aria-hidden="true"
          style={tipStyle}>
          <VStack gap={0.5}>
            <Text size="sm" weight="semibold">
              {hourLine}
            </Text>
            <Text type="supporting" color="secondary" hasTabularNumbers>
              {valueLine}
            </Text>
          </VStack>
        </Card>
      )}
      {count > 0 && (
        <VisuallyHidden as="div">
          <table>
            <caption>{t("Utilisation horaire des tokens aujourd'hui")}</caption>
            <thead>
              <tr>
                <th scope="col">{t("Heure")}</th>
                <th scope="col">{t("Tokens")}</th>
              </tr>
            </thead>
            <tbody>
              {points.map((p, index) => (
                <tr key={index}>
                  <th scope="row">{formatHourLabel(p.hour, numLocale)}</th>
                  <td>{formatTokens(p.tokens, numLocale)}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </VisuallyHidden>
      )}
    </VStack>
  );
}
