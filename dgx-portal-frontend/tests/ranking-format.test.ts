/* The leaderboard's metric values: nine digits stay exact on the phone, ten
 * digits and more go compact below 1024 px, and desktop always keeps the
 * full count. */
import { test } from "node:test";
import assert from "node:assert/strict";
import { compactNum, countNum, num } from "../lib/ranking-format.ts";

const NINE = 213_523_713;
const TEN = 1_234_567_890;

test("a nine-digit metric stays exact below 1024 px", () => {
  assert.equal(countNum(NINE, "en-US", true), num(NINE, "en-US"));
  assert.equal(countNum(NINE, "en-US", true), "213,523,713");
  assert.equal(countNum(NINE, "fr-FR", true), num(NINE, "fr-FR"));
  assert.match(countNum(NINE, "fr-FR", true), /^213\D523\D713$/);
});

test("ten digits and more go compact below 1024 px", () => {
  assert.equal(countNum(TEN, "en-US", true), "1.2B");
  assert.match(countNum(TEN, "fr-FR", true), /^1,2\s?Md$/);
  assert.equal(compactNum(NINE, "en-US"), "213.5M");
  assert.match(compactNum(NINE, "fr-FR"), /^213,5\s?M$/);
});

test("desktop keeps the full count at any size", () => {
  assert.equal(countNum(TEN, "en-US", false), "1,234,567,890");
  assert.match(countNum(TEN, "fr-FR", false), /^1\D234\D567\D890$/);
});
