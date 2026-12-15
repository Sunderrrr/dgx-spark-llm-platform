-- Reference price per model, set by the admin in Admin → Models: input and
-- output price per million tokens, in the leaderboard's reference currency
-- (Admin → Config « Classement »). It only feeds the computed « ce que ça
-- aurait coûté » of the ranking — LiteLLM's own costs remain the token-budget
-- unit (1 per token). NULL = the global reference price from Config.
ALTER TABLE model_configs ADD COLUMN price_input REAL;
ALTER TABLE model_configs ADD COLUMN price_output REAL;
