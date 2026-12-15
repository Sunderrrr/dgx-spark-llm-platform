/* The reference-price formatters: a per-million rate keeps its cents, a total
 * rounds above 10, and a payload missing the field never crashes the page. */
import { test } from "node:test";
import assert from "node:assert/strict";
import { money, rate } from "../lib/money.ts";

test("a per-million rate keeps two decimals, even above 10", () => {
  assert.match(rate(10.5, "USD", "en-US"), /10\.50/);
  assert.match(rate(12.75, "USD", "en-US"), /12\.75/);
  assert.match(rate(2.5, "USD", "en-US"), /2\.50/);
});

test("a reference cost keeps cents below 10 and rounds above", () => {
  assert.match(money(5.84, "USD", "en-US"), /5\.84/);
  assert.match(money(1261.25, "USD", "en-US"), /1,261/);
});

test("a missing or non-finite value renders as zero instead of throwing", () => {
  assert.match(money(undefined as unknown as number, "USD", "en-US"), /\$0/);
  assert.match(rate(null as unknown as number, "USD", "en-US"), /0\.00/);
  assert.match(money(Number.NaN, "USD", "en-US"), /\$0/);
});
