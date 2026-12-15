/** A reference cost in a currency: « 12,40 $US » in French, « $12.40 » in English.
 *  Shared by the leaderboard and the model catalog, which both show prices in the
 *  reference currency; an unknown currency code never breaks the screen. */
export function money(v: number, currency: string, locale: string) {
  try {
    return v.toLocaleString(locale, { style: "currency", currency, maximumFractionDigits: v < 10 ? 2 : 0 });
  } catch {
    return `${v.toLocaleString(locale)} ${currency}`;
  }
}
