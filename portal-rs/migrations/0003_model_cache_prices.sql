-- Cache reference prices per model (Admin → Models): price per million tokens
-- read from the prompt cache and per million tokens written to it, in the
-- leaderboard's reference currency (Admin → Config « Classement »). They only
-- feed the computed « ce que ça aurait coûté » of the ranking — LiteLLM's own
-- cache costs stay the token-budget unit (1 per token). NULL = fall back to the
-- model's input price, else the global cache rate (Config « Classement »),
-- itself falling back to the global input rate.
ALTER TABLE model_configs ADD COLUMN price_cache_read REAL;
ALTER TABLE model_configs ADD COLUMN price_cache_creation REAL;
