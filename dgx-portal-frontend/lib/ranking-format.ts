/** Locale-aware token counts for the leaderboard. */

/** Full count: « 213,523,713 » / « 213 523 713 ». */
export function num(v: number, locale: string) {
  return Math.round(v).toLocaleString(locale);
}

/** Compact count: « 213,5 M » / « 213.5M » — the localized shorthand for a
 *  value that no longer fits the phone's metric column. */
export function compactNum(v: number, locale: string) {
  return Math.round(v).toLocaleString(locale, { notation: "compact", maximumFractionDigits: 1 });
}

/** The metric column's value below 1024 px: full digits while they fit the
 *  fixed 112 px column (up to nine digits, 89 px at 16 px), compact from ten
 *  digits on so a billion-token period never clips under the nowrap rule.
 *  Desktop (`compact` false) always keeps the full count. */
export function countNum(v: number, locale: string, compact: boolean) {
  return compact && Math.abs(v) >= 1_000_000_000 ? compactNum(v, locale) : num(v, locale);
}
