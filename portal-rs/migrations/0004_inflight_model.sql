-- The supervised in-flight row carries the model being generated, so the admin
-- live card can show WHAT each active session is running even when the LiteLLM
-- callback database is unavailable (read-only permission, deploy in progress).
ALTER TABLE inflight_requests ADD COLUMN model TEXT;
