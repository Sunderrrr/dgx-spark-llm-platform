/** Effective reference rates of a catalog model: its own fields, else the
 *  Admin → Config defaults. Cache rates fall back to the model's own input
 *  price when it has one, else the default cache rate — exactly what
 *  portal-rs/src/ranking/prices.rs computes for the leaderboard's cost. */
export type PriceFields = {
  price_input?: number | null;
  price_output?: number | null;
  price_cache_read?: number | null;
  price_cache_creation?: number | null;
};

export type DefaultRates = {
  input: number;
  output: number;
  cache_read?: number;
  cache_creation?: number;
};

export type EffectiveRates = {
  input: number;
  output: number;
  cache_read: number;
  cache_creation: number;
};

export function effectiveRates(cfg: PriceFields, d: DefaultRates): EffectiveRates {
  return {
    input: cfg.price_input ?? d.input,
    output: cfg.price_output ?? d.output,
    cache_read: cfg.price_cache_read ?? cfg.price_input ?? d.cache_read ?? d.input,
    cache_creation: cfg.price_cache_creation ?? cfg.price_input ?? d.cache_creation ?? d.input,
  };
}
