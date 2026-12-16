/* Effective reference rates of a model card: the same fallback chain as
 * portal-rs/src/ranking/prices.rs. Run with `npm test`. */
import { test } from "node:test";
import assert from "node:assert/strict";
import { effectiveRates } from "../lib/pricing.ts";

const DEFAULTS = { input: 2.5, output: 10, cache_read: 0.25, cache_creation: 5 };

test("a model without its own prices keeps the Config defaults", () => {
  assert.deepEqual(effectiveRates({}, DEFAULTS), DEFAULTS);
});

test("a hand-priced model keeps its input rate for cache unless it sets one", () => {
  assert.deepEqual(effectiveRates({ price_input: 0.3, price_output: 1.2 }, DEFAULTS), {
    input: 0.3, output: 1.2, cache_read: 0.3, cache_creation: 0.3,
  });
});

test("explicit cache rates win, including zero (free cache)", () => {
  assert.deepEqual(
    effectiveRates({ price_input: 2.5, price_cache_read: 0, price_cache_creation: 5 }, DEFAULTS),
    { input: 2.5, output: 10, cache_read: 0, cache_creation: 5 },
  );
});

test("an output-only price keeps the default input and cache rates", () => {
  assert.deepEqual(effectiveRates({ price_output: 4 }, DEFAULTS), {
    input: 2.5, output: 4, cache_read: 0.25, cache_creation: 5,
  });
});

test("an older backend without cache defaults falls back to the input rate", () => {
  assert.deepEqual(effectiveRates({}, { input: 2.5, output: 10 }), {
    input: 2.5, output: 10, cache_read: 2.5, cache_creation: 2.5,
  });
});
