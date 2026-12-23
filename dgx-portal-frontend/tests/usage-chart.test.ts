/* The home usage chart's interaction rules: a pointer snaps to the nearest
 * hour, one keyboard cursor covers the whole series, the tooltip stays inside
 * a phone viewport, and malformed or empty data never throws. */
import { test } from "node:test";
import assert from "node:assert/strict";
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
} from "../lib/usage-chart.ts";

const series = (count: number): UsagePoint[] =>
  Array.from({ length: count }, (_, hour) => ({ hour, tokens: (hour + 1) * 100 }));

test("geometry keeps the established chart box and derives the plot area", () => {
  const g = chartGeometry(760);
  assert.equal(g.height, 228);
  assert.equal(g.padLeft, 44);
  assert.equal(g.padRight, 14);
  assert.equal(g.padTop, 12);
  assert.equal(g.padBottom, 28);
  assert.equal(g.plotWidth, 702);
  assert.equal(g.plotHeight, 188);
});

test("a zero or negative width never produces a negative plot", () => {
  for (const width of [0, -10, Number.NaN]) {
    const g = chartGeometry(width);
    assert.equal(g.width, 0);
    assert.equal(g.plotWidth, 0);
  }
});

test("points span the plot from the first to the last hour", () => {
  const points = series(24);
  const g = chartGeometry(760);
  assert.equal(pointX(0, points.length, g), 44);
  assert.equal(pointX(23, points.length, g), 746);
  assert.equal(pointX(23, points.length, g), g.width - g.padRight);
  // A single value is centred so it does not look clipped on the left edge.
  assert.equal(pointX(0, 1, g), 44 + 702 / 2);
});

test("values map from the baseline to the top of the plot", () => {
  const g = chartGeometry(760);
  assert.equal(pointY(0, 100, g), 12 + 188);
  assert.equal(pointY(100, 100, g), 12);
  assert.equal(pointY(50, 100, g), 12 + 94);
  // An invalid value falls back to the baseline instead of poisoning the path.
  assert.equal(pointY(Number.NaN, 100, g), 12 + 188);
});

test("the value scale is at least one, even with no or only zero values", () => {
  assert.equal(chartMax([]), 1);
  assert.equal(chartMax(series(24).map((p) => ({ ...p, tokens: 0 }))), 1);
  assert.equal(chartMax(series(24)), 2400);
  assert.equal(chartMax([{ hour: 0, tokens: 5 }, { hour: 1, tokens: 12 }]), 12);
});

test("a pointer snaps to the nearest hour and clamps at both edges", () => {
  const g = chartGeometry(760);
  const count = 24;
  const x = (i: number) => pointX(i, count, g);
  assert.equal(nearestPointIndex(x(0), count, g), 0);
  assert.equal(nearestPointIndex(x(5), count, g), 5);
  assert.equal(nearestPointIndex(x(5) + 1, count, g), 5);
  // Past the midpoint the next hour wins.
  assert.equal(nearestPointIndex((x(5) + x(6)) / 2 + 1, count, g), 6);
  assert.equal(nearestPointIndex(x(23), count, g), 23);
  // Padding and out-of-bounds positions still select the closest edge point.
  assert.equal(nearestPointIndex(0, count, g), 0);
  assert.equal(nearestPointIndex(g.width, count, g), 23);
  assert.equal(nearestPointIndex(0, 1, g), 0);
  assert.equal(nearestPointIndex(Number.NaN, count, g), null);
  assert.equal(nearestPointIndex(100, 0, g), null);
});

test("a stored cursor is clamped when the series shrinks", () => {
  assert.equal(clampIndex(null, 24), null);
  assert.equal(clampIndex(5, 24), 5);
  assert.equal(clampIndex(30, 24), 23);
  assert.equal(clampIndex(-2, 24), 0);
  assert.equal(clampIndex(3, 0), null);
  assert.equal(clampIndex(Number.NaN, 24), null);
});

test("the keyboard cursor lands on the current hour when the series has it", () => {
  assert.equal(indexForHour(series(24), 14), 14);
  assert.equal(indexForHour(series(24), 0), 0);
  assert.equal(indexForHour(series(24), 23), 23);
  // A partial series picks the closest available hour; ties keep the first.
  assert.equal(indexForHour(series(24).slice(14), 2), 0);
  assert.equal(indexForHour(series(24).slice(14), 21), 7);
  assert.equal(indexForHour([{ hour: 10, tokens: 1 }, { hour: 12, tokens: 1 }], 11), 0);
  assert.equal(indexForHour([], 14), null);
  assert.equal(indexForHour(series(24), Number.NaN), 0);
});

test("only the chart's own keys are recognised", () => {
  for (const key of ["ArrowLeft", "ArrowRight", "Home", "End", "Escape"]) {
    assert.equal(isChartNavKey(key), true);
  }
  for (const key of ["Enter", " ", "a", "PageDown", ""]) {
    assert.equal(isChartNavKey(key), false);
  }
});

test("keyboard stepping covers arrows, Home/End and Escape", () => {
  assert.equal(stepActiveIndex(null, "ArrowRight", 24), 0);
  assert.equal(stepActiveIndex(null, "ArrowLeft", 24), 23);
  assert.equal(stepActiveIndex(10, "ArrowRight", 24), 11);
  assert.equal(stepActiveIndex(10, "ArrowLeft", 24), 9);
  assert.equal(stepActiveIndex(0, "ArrowLeft", 24), 0);
  assert.equal(stepActiveIndex(23, "ArrowRight", 24), 23);
  assert.equal(stepActiveIndex(10, "Home", 24), 0);
  assert.equal(stepActiveIndex(10, "End", 24), 23);
  assert.equal(stepActiveIndex(10, "Escape", 24), null);
  assert.equal(stepActiveIndex(null, "Escape", 24), null);
  // One point has nowhere to go; an empty series has nothing to select.
  for (const key of ["ArrowLeft", "ArrowRight", "Home", "End"] as const) {
    assert.equal(stepActiveIndex(null, key, 1), 0);
    assert.equal(stepActiveIndex(null, key, 0), null);
  }
});

test("value ticks span zero to the maximum in four lines", () => {
  assert.deepEqual(valueTicks(300), [0, 100, 200, 300]);
  const ticks = valueTicks(100);
  assert.equal(ticks.length, 4);
  assert.equal(ticks[0], 0);
  assert.equal(ticks[3], 100);
  assert.deepEqual(valueTicks(0), [0, 1 / 3, 2 / 3, 1]);
});

test("hour ticks keep one label every three hours, including partial series", () => {
  assert.deepEqual(hourTickIndexes(series(24)), [0, 3, 6, 9, 12, 15, 18, 21]);
  const late = series(24).slice(14);
  assert.deepEqual(hourTickIndexes(late), [1, 4, 7]);
  assert.deepEqual(hourTickIndexes([]), []);
  assert.deepEqual(hourTickIndexes([{ hour: 1, tokens: 1 }, { hour: 2, tokens: 2 }]), []);
});

test("hour labels follow the displayed language", () => {
  assert.match(formatHourLabel(14, "fr-FR"), /^14\s*h$/);
  assert.match(formatHourLabel(0, "fr-FR"), /^0?0\s*h$/);
  assert.match(formatHourLabel(14, "en-US"), /^2\s*PM$/i);
  assert.match(formatHourLabel(0, "en-US"), /^12\s*AM$/i);
  assert.match(formatHourLabel(12, "en-US"), /^12\s*PM$/i);
  assert.match(formatHourLabel(23, "en-US"), /^11\s*PM$/i);
});

test("token counts use the locale's group separator and never throw", () => {
  assert.equal(formatTokens(1234, "en-US"), "1,234");
  assert.equal(formatTokens(1234, "fr-FR").replace(/[\s\u00a0\u202f]/g, " "), "1 234");
  assert.equal(formatTokens(1234.6, "en-US"), "1,235");
  assert.equal(formatTokens(Number.NaN, "en-US"), "0");
  assert.equal(formatTokens(Number.POSITIVE_INFINITY, "en-US"), "0");
});

test("the tooltip stays inside a narrow chart at both edges", () => {
  const g = chartGeometry(240);
  assert.equal(tooltipPlacement(0, 100, g).align, "start");
  assert.equal(tooltipPlacement(44, 100, g).align, "start");
  // At 240 px, the 10 rem tooltip fits centred from the one-third boundary on.
  assert.equal(tooltipPlacement(79, 100, g).align, "start");
  assert.equal(tooltipPlacement(80, 100, g).align, "center");
  assert.equal(tooltipPlacement(160, 100, g).align, "center");
  assert.equal(tooltipPlacement(161, 100, g).align, "end");
  assert.equal(tooltipPlacement(240, 100, g).align, "end");
});

test("every hour's tooltip stays inside the 320/360/390 px phone layouts", () => {
  // 320/360/390 px viewport minus layout and card padding gives a 248/288/318
  // px chart; a 150 % browser font size shrinks the 320 px case to 212 px.
  // CSS caps the tooltip at min(10 rem, two thirds of the chart minus spacing),
  // which at the 16 px default is at most 160 px.
  for (const width of [212, 248, 288, 318]) {
    const g = chartGeometry(width);
    const tooltipWidth = Math.min(160, ((width - 16) * 2) / 3);
    for (let index = 0; index < 24; index++) {
      const x = pointX(index, 24, g);
      const align = tooltipPlacement(x, 100, g).align;
      const left =
        align === "start" ? x : align === "end" ? x - tooltipWidth : x - tooltipWidth / 2;
      assert.ok(left >= 0, `width ${width}, hour ${index}: left edge ${left}`);
      assert.ok(
        left + tooltipWidth <= width,
        `width ${width}, hour ${index}: right edge ${left + tooltipWidth}`,
      );
    }
  }
});

test("the tooltip flips below a point that sits near the top", () => {
  const g = chartGeometry(760);
  const high = pointY(2400, 2400, g);
  const low = pointY(100, 2400, g);
  assert.equal(tooltipPlacement(pointX(14, 24, g), high, g).side, "below");
  assert.equal(tooltipPlacement(pointX(14, 24, g), low, g).side, "above");
});

test("the summary reports totals, the first peak, and no peak when empty", () => {
  assert.deepEqual(chartSummaryStats([]), { total: 0, peakIndex: null, peakTokens: 0 });
  assert.deepEqual(chartSummaryStats([{ hour: 0, tokens: 0 }, { hour: 1, tokens: 0 }]), {
    total: 0,
    peakIndex: null,
    peakTokens: 0,
  });
  assert.deepEqual(chartSummaryStats([{ hour: 0, tokens: 5 }, { hour: 1, tokens: 12 }]), {
    total: 17,
    peakIndex: 1,
    peakTokens: 12,
  });
  // A tie keeps the earliest hour; invalid values count as zero.
  assert.deepEqual(
    chartSummaryStats([
      { hour: 0, tokens: 10 },
      { hour: 1, tokens: Number.NaN },
      { hour: 2, tokens: 10 },
    ]),
    { total: 20, peakIndex: 0, peakTokens: 10 },
  );
});
