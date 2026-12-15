/** A reference cost in a currency: « 12,40 $US » in French, « $12.40 » in English.
 *  Shared by the leaderboard and the model catalog, which both show prices in the
 *  reference currency; an unknown currency code never breaks the screen. Totals
 *  above 10 are rounded to the unit (the cost is an indication, not an invoice).
 *  A missing value renders as 0 rather than crashing the page. */
export function money(v: number, currency: string, locale: string) {
  const n = Number.isFinite(v) ? v : 0;
  try {
    return n.toLocaleString(locale, { style: "currency", currency, maximumFractionDigits: n < 10 ? 2 : 0 });
  } catch {
    return `${n.toLocaleString(locale)} ${currency}`;
  }
}

/** A per-million reference rate: always two decimals, so a rate of 10.50 never
 *  shows as « 11 » and the catalog card agrees with the edit dialog. */
export function rate(v: number, currency: string, locale: string) {
  const n = Number.isFinite(v) ? v : 0;
  const digits = { minimumFractionDigits: 2, maximumFractionDigits: 2 };
  try {
    return n.toLocaleString(locale, { style: "currency", currency, ...digits });
  } catch {
    return `${n.toLocaleString(locale, digits)} ${currency}`;
  }
}
