/* Geometry, pointer mapping, keyboard stepping, ticks and localized labels
 * for the home usage chart. Pure (no DOM, no React) so `node --test` can cover
 * the interaction rules without a browser: the component only draws what
 * these functions return. */

export type UsagePoint = { hour: number; tokens: number };

/** The SVG height is fixed; only its measured width follows the card. */
export const USAGE_CHART_HEIGHT = 228; // 340 * 0.67 — keeps the original chart height

const PAD_LEFT = 44;
const PAD_RIGHT = 14;
const PAD_TOP = 12;
const PAD_BOTTOM = 28;

export type ChartGeometry = {
  width: number;
  height: number;
  padLeft: number;
  padRight: number;
  padTop: number;
  padBottom: number;
  plotWidth: number;
  plotHeight: number;
};

/** Resolve the viewBox coordinates for a measured container width. */
export function chartGeometry(width: number): ChartGeometry {
  const safeWidth = Number.isFinite(width) && width > 0 ? width : 0;
  return {
    width: safeWidth,
    height: USAGE_CHART_HEIGHT,
    padLeft: PAD_LEFT,
    padRight: PAD_RIGHT,
    padTop: PAD_TOP,
    padBottom: PAD_BOTTOM,
    plotWidth: Math.max(0, safeWidth - PAD_LEFT - PAD_RIGHT),
    plotHeight: USAGE_CHART_HEIGHT - PAD_TOP - PAD_BOTTOM,
  };
}

/** Top of the value scale: an all-zero series still gets a readable axis. */
export function chartMax(points: UsagePoint[]): number {
  let max = 1;
  for (const point of points) {
    if (Number.isFinite(point.tokens) && point.tokens > max) max = point.tokens;
  }
  return max;
}

/** X coordinate of a point. A lone value is centred instead of sitting on
 *  the left edge, where it would look clipped. */
export function pointX(index: number, count: number, geometry: ChartGeometry): number {
  if (count <= 1) return geometry.padLeft + geometry.plotWidth / 2;
  return geometry.padLeft + (index / (count - 1)) * geometry.plotWidth;
}

/** Y coordinate of a value; non-finite values sit on the baseline. */
export function pointY(tokens: number, max: number, geometry: ChartGeometry): number {
  const safeTokens = Number.isFinite(tokens) ? tokens : 0;
  const safeMax = Number.isFinite(max) && max > 0 ? max : 1;
  return geometry.padTop + geometry.plotHeight * (1 - safeTokens / safeMax);
}

/** Nearest data index for a pointer's X position in viewBox units. Outside
 *  the plot the first/last point wins, so the whole SVG stays interactive. */
export function nearestPointIndex(
  svgX: number,
  count: number,
  geometry: ChartGeometry,
): number | null {
  if (count <= 0 || !Number.isFinite(svgX)) return null;
  if (count === 1) return 0;
  if (geometry.plotWidth <= 0) return 0;
  const ratio = Math.min(1, Math.max(0, (svgX - geometry.padLeft) / geometry.plotWidth));
  return Math.round(ratio * (count - 1));
}

/** Keep a stored cursor index valid when the series length changes. */
export function clampIndex(index: number | null, count: number): number | null {
  if (index == null || count <= 0 || !Number.isFinite(index)) return null;
  return Math.min(Math.max(Math.trunc(index), 0), count - 1);
}

/** Index of the point whose hour is closest to `hour`. Used as the keyboard
 *  cursor's landing spot: the current hour of the day, not a future one. */
export function indexForHour(points: UsagePoint[], hour: number): number | null {
  if (points.length === 0) return null;
  if (!Number.isFinite(hour)) return 0;
  let best = 0;
  let bestDistance = Number.POSITIVE_INFINITY;
  points.forEach((point, index) => {
    const distance = Number.isFinite(point.hour)
      ? Math.abs(point.hour - hour)
      : Number.POSITIVE_INFINITY;
    if (distance < bestDistance) {
      best = index;
      bestDistance = distance;
    }
  });
  return best;
}

export type ChartNavKey = "ArrowLeft" | "ArrowRight" | "Home" | "End" | "Escape";

const NAV_KEYS: readonly string[] = ["ArrowLeft", "ArrowRight", "Home", "End", "Escape"];

export function isChartNavKey(key: string): key is ChartNavKey {
  return NAV_KEYS.includes(key);
}

/** Next cursor index for a keyboard event. Arrows clamp at the ends, Home and
 *  End jump to the extremes, Escape dismisses the cursor. With no cursor yet,
 *  ArrowRight starts at the first point and ArrowLeft at the last. */
export function stepActiveIndex(
  current: number | null,
  key: ChartNavKey,
  count: number,
): number | null {
  if (count <= 0) return null;
  if (key === "Escape") return null;
  if (key === "Home") return 0;
  if (key === "End") return count - 1;
  const index = clampIndex(current, count);
  if (key === "ArrowLeft") return index == null ? count - 1 : Math.max(0, index - 1);
  return index == null ? 0 : Math.min(count - 1, index + 1);
}

/** Four horizontal grid lines: zero, thirds and the maximum. */
export function valueTicks(max: number): number[] {
  const safeMax = Number.isFinite(max) && max > 0 ? max : 1;
  return [0, 1, 2, 3].map((step) => (safeMax * step) / 3);
}

/** One X label every three hours (`0h`, `3h`, …, `21h`), as before. */
export function hourTickIndexes(points: UsagePoint[]): number[] {
  return points.flatMap((point, index) => (point.hour % 3 === 0 ? [index] : []));
}

/** Localized hour label: 24-hour in French (`14 h`), 12-hour in English
 *  (`2 PM`). UTC keeps server and browser output identical (no hydration
 *  drift, no dependence on the machine's time zone). */
export function formatHourLabel(hour: number, locale: string): string {
  const safeHour = Number.isFinite(hour) ? ((Math.trunc(hour) % 24) + 24) % 24 : 0;
  const hour12 = !locale.toLowerCase().startsWith("fr");
  // Normalize ICU whitespace (NBSP/narrow NBSP depending on the engine) so the
  // server-rendered table and the hydrated client agree character for character.
  return new Intl.DateTimeFormat(locale, { hour: "numeric", hour12, timeZone: "UTC" })
    .format(new Date(Date.UTC(2000, 0, 1, safeHour)))
    .replace(/\s+/g, " ");
}

/** Localized token count, rounded for display; invalid input reads as zero. */
export function formatTokens(tokens: number, locale: string): string {
  const safeTokens = Number.isFinite(tokens) ? Math.round(tokens) : 0;
  return safeTokens.toLocaleString(locale);
}

export type TooltipPlacement = {
  align: "start" | "center" | "end";
  side: "above" | "below";
};

/** Where the HTML tooltip sits relative to the active point. The one-third
 *  bands keep it inside a 320 px viewport: the tooltip is capped at 10 rem,
 *  so centred placement only happens where half of it still fits. Near the
 *  top, placing it above would leave the chart, so it flips below the point. */
export function tooltipPlacement(
  x: number,
  y: number,
  geometry: ChartGeometry,
): TooltipPlacement {
  const safeX = Number.isFinite(x) ? x : geometry.width / 2;
  const safeY = Number.isFinite(y) ? y : geometry.height;
  const align: TooltipPlacement["align"] =
    geometry.width > 0 && safeX < geometry.width / 3
      ? "start"
      : geometry.width > 0 && safeX > (geometry.width * 2) / 3
        ? "end"
        : "center";
  const side =
    safeY < geometry.padTop + geometry.plotHeight * 0.4 ? "below" : "above";
  return { align, side };
}

export type ChartSummaryStats = {
  total: number;
  peakIndex: number | null;
  peakTokens: number;
};

/** Totals for the screen-reader summary. No peak when nothing was used, so
 *  the summary says "no tokens" instead of pointing at an empty hour. */
export function chartSummaryStats(points: UsagePoint[]): ChartSummaryStats {
  let total = 0;
  let peakIndex: number | null = null;
  let peakTokens = 0;
  points.forEach((point, index) => {
    const tokens = Number.isFinite(point.tokens) ? Math.max(0, point.tokens) : 0;
    total += tokens;
    if (peakIndex == null || tokens > peakTokens) {
      peakIndex = index;
      peakTokens = tokens;
    }
  });
  if (peakTokens <= 0) return { total, peakIndex: null, peakTokens: 0 };
  return { total, peakIndex, peakTokens };
}
