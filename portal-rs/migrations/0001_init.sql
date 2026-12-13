-- 0001_init — the schema the portal expects, as the live database has it.
--
-- WHY THIS FILE EXISTS: the Rust portal shipped without any migration, so a fresh
-- volume produced a portal that could not create an owner, a session or a model
-- (the live database predates it and still carries the Flask-era tables). This is
-- the whole schema, captured on 2026-12-13 and made IDEMPOTENT so the same file
-- applies to an empty volume and to the live one, where every table already
-- exists: `IF NOT EXISTS` everywhere, and no `sqlite_sequence` — SQLite creates
-- that one itself and refuses to let anyone else declare it.
--
-- Rules for later migrations: one file per change, never edit this one (its
-- checksum is recorded in `_sqlx_migrations`), and a new column goes through
-- ALTER TABLE in its own file.
--
CREATE TABLE IF NOT EXISTS announcement_state (
            username     TEXT PRIMARY KEY,
            last_seen_id INTEGER NOT NULL DEFAULT 0
        );
CREATE TABLE IF NOT EXISTS announcements (
            id         INTEGER PRIMARY KEY AUTOINCREMENT,
            kind       TEXT NOT NULL,
            a          TEXT DEFAULT '',
            b          TEXT DEFAULT '',
            created_at TEXT NOT NULL
        );
CREATE TABLE IF NOT EXISTS "api_keys" (
                id INTEGER PRIMARY KEY AUTOINCREMENT, username TEXT NOT NULL,
                key_alias TEXT NOT NULL, key_value TEXT NOT NULL, created_at TEXT NOT NULL,
                UNIQUE(username, key_alias)
            );
CREATE TABLE IF NOT EXISTS audit_log (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            username TEXT NOT NULL,
            action TEXT NOT NULL,
            detail TEXT NOT NULL,
            created_at TEXT NOT NULL
        );
CREATE TABLE IF NOT EXISTS audit_log_archive (
            id INTEGER PRIMARY KEY, username TEXT, action TEXT,
            detail TEXT, created_at TEXT);
CREATE TABLE IF NOT EXISTS blocked_users (
            username   TEXT PRIMARY KEY,
            reason     TEXT,
            blocked_by TEXT,
            blocked_at TEXT NOT NULL
        );
CREATE TABLE IF NOT EXISTS budget_grants (
            id             INTEGER PRIMARY KEY AUTOINCREMENT,
            username       TEXT NOT NULL,
            base_budget    REAL NOT NULL,
            current_budget REAL NOT NULL,
            expires_at     TEXT NOT NULL,
            created_at     TEXT NOT NULL,
            updated_at     TEXT NOT NULL
        );
CREATE TABLE IF NOT EXISTS budget_requests (
            id              INTEGER PRIMARY KEY AUTOINCREMENT,
            username        TEXT NOT NULL,
            fullname        TEXT NOT NULL,
            key_alias       TEXT NOT NULL,
            current_budget  REAL,
            reason          TEXT,
            status          TEXT DEFAULT 'pending',
            granted_amount  REAL,
            created_at      TEXT NOT NULL,
            updated_at      TEXT
        );
CREATE TABLE IF NOT EXISTS conversation_shares (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            token TEXT NOT NULL UNIQUE,
            title TEXT NOT NULL,
            model TEXT NOT NULL,
            messages TEXT NOT NULL,
            created_at TEXT NOT NULL,
            views INTEGER NOT NULL DEFAULT 0
        , username TEXT);
CREATE TABLE IF NOT EXISTS conversations (
            id         INTEGER PRIMARY KEY AUTOINCREMENT,
            username   TEXT NOT NULL,
            client_id  TEXT NOT NULL,       -- id généré côté client (idempotence)
            title      TEXT NOT NULL,
            model      TEXT DEFAULT '',
            messages   TEXT NOT NULL,       -- JSON [{role, content}]
            updated_at TEXT NOT NULL,
            UNIQUE(username, client_id)
        );
CREATE TABLE IF NOT EXISTS decisions_configs (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL UNIQUE, hf_model_id TEXT NOT NULL, args TEXT NOT NULL DEFAULT '', added_at TEXT NOT NULL DEFAULT '');
CREATE TABLE IF NOT EXISTS discord_links (
            username     TEXT PRIMARY KEY,
            discord_id   TEXT NOT NULL,
            discord_name TEXT DEFAULT '',
            linked_at    TEXT NOT NULL
        );
CREATE TABLE IF NOT EXISTS image_configs (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL UNIQUE, hf_model_id TEXT NOT NULL, slug TEXT NOT NULL, steps INTEGER NOT NULL DEFAULT 28, guidance REAL NOT NULL DEFAULT 4.0, added_at TEXT NOT NULL DEFAULT '');
CREATE TABLE IF NOT EXISTS image_jobs (
            id              INTEGER PRIMARY KEY AUTOINCREMENT,
            username        TEXT NOT NULL,
            prompt_id       TEXT NOT NULL,
            prompt          TEXT NOT NULL,
            status          TEXT NOT NULL DEFAULT 'pending',
            image_path      TEXT,
            image_subfolder TEXT,
            image_type      TEXT,
            duration_ms     INTEGER,
            created_at      TEXT NOT NULL
        , count INTEGER NOT NULL DEFAULT 1, done_count INTEGER NOT NULL DEFAULT 0, format TEXT NOT NULL DEFAULT 'png');
CREATE TABLE IF NOT EXISTS inflight_requests (
            id         TEXT PRIMARY KEY,
            username   TEXT NOT NULL,
            started_at REAL NOT NULL
        , tokens INTEGER NOT NULL DEFAULT 0, decode_since REAL);
CREATE TABLE IF NOT EXISTS local_users (
            id            INTEGER PRIMARY KEY AUTOINCREMENT,
            username      TEXT NOT NULL UNIQUE,
            password_hash TEXT NOT NULL,
            fullname      TEXT,
            is_admin      INTEGER NOT NULL DEFAULT 0,
            group_name    TEXT,
            max_budget    INTEGER,
            enabled       INTEGER NOT NULL DEFAULT 1,
            created_at    TEXT NOT NULL
        );
CREATE TABLE IF NOT EXISTS login_attempts (
            key          TEXT PRIMARY KEY,   -- "ip|user" ou "ip"
            fails        INTEGER NOT NULL DEFAULT 0,
            first_at     REAL NOT NULL,
            locked_until REAL NOT NULL DEFAULT 0
        );
CREATE TABLE IF NOT EXISTS mcp_servers (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            username    TEXT NOT NULL,
            name        TEXT NOT NULL,
            url         TEXT NOT NULL,
            auth_header TEXT,
            created_at  TEXT NOT NULL, description TEXT DEFAULT '', allowed_tools TEXT DEFAULT '', enabled INTEGER NOT NULL DEFAULT 1,
            UNIQUE(username, name)
        );
CREATE TABLE IF NOT EXISTS media_request_cooldown (
            username   TEXT NOT NULL,
            category   TEXT NOT NULL,
            created_at REAL NOT NULL,
            PRIMARY KEY (username, category)
        );
CREATE TABLE IF NOT EXISTS memory_aliases (
            node_id    INTEGER NOT NULL REFERENCES memory_nodes(id) ON DELETE CASCADE,
            username   TEXT NOT NULL,
            alias_norm TEXT NOT NULL,
            PRIMARY KEY (username, alias_norm)
        );
CREATE TABLE IF NOT EXISTS memory_edges (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            username    TEXT NOT NULL,
            src_id      INTEGER NOT NULL REFERENCES memory_nodes(id) ON DELETE CASCADE,
            relation    TEXT NOT NULL,
            dst_id      INTEGER REFERENCES memory_nodes(id) ON DELETE CASCADE,
            fact        TEXT NOT NULL,      -- le fait en clair, tel qu'injecté
            source      TEXT NOT NULL DEFAULT 'model',  -- model | user
            confidence  REAL NOT NULL DEFAULT 1.0,
            created_at  TEXT NOT NULL,
            valid_until TEXT
        );
CREATE TABLE IF NOT EXISTS memory_nodes (
            id         INTEGER PRIMARY KEY AUTOINCREMENT,
            username   TEXT NOT NULL,
            name       TEXT NOT NULL,       -- libellé affiché, tel qu'écrit
            name_norm  TEXT NOT NULL,       -- clé de rapprochement (voir _mem_norm)
            kind       TEXT NOT NULL DEFAULT 'sujet',  -- sujet | personne | outil | préférence
            created_at TEXT NOT NULL,
            UNIQUE(username, name_norm)
        );
CREATE TABLE IF NOT EXISTS model_configs (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            name        TEXT NOT NULL UNIQUE,
            hf_model_id TEXT NOT NULL,
            vllm_args   TEXT DEFAULT '',
            added_at    TEXT NOT NULL
        , engine TEXT NOT NULL DEFAULT 'vllm');
CREATE TABLE IF NOT EXISTS model_counters (
            model   TEXT PRIMARY KEY,
            base    INTEGER NOT NULL DEFAULT 0,
            last_value INTEGER NOT NULL DEFAULT 0,
            updated_at     REAL
        );
CREATE TABLE IF NOT EXISTS model_requests (
            id         INTEGER PRIMARY KEY AUTOINCREMENT,
            username   TEXT NOT NULL,
            fullname   TEXT NOT NULL,
            model_id   TEXT NOT NULL,
            reason     TEXT,
            status     TEXT DEFAULT 'pending',
            created_at TEXT NOT NULL,
            updated_at TEXT
        );
CREATE TABLE IF NOT EXISTS notifications (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            username TEXT NOT NULL,
            kind TEXT NOT NULL,
            title TEXT NOT NULL,
            seen INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL
        );
CREATE TABLE IF NOT EXISTS ocr_configs (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            name        TEXT NOT NULL UNIQUE,
            hf_model_id TEXT NOT NULL,
            vllm_args   TEXT DEFAULT '',
            added_at    TEXT NOT NULL
        );
CREATE TABLE IF NOT EXISTS ocr_jobs (
            id         INTEGER PRIMARY KEY AUTOINCREMENT,
            username   TEXT NOT NULL,
            text       TEXT NOT NULL,
            created_at TEXT NOT NULL
        , image_path TEXT, duration_ms INTEGER);
CREATE TABLE IF NOT EXISTS pending_actions (
            token       TEXT PRIMARY KEY,
            username    TEXT NOT NULL,
            tool        TEXT NOT NULL,
            args        TEXT NOT NULL,
            label       TEXT,
            target      TEXT,
            created_at  REAL NOT NULL,
            status      TEXT NOT NULL DEFAULT 'pending'   -- pending | done | cancelled
        );
CREATE TABLE IF NOT EXISTS pending_webauthn (
            nonce      TEXT PRIMARY KEY,
            username   TEXT NOT NULL,
            kind       TEXT NOT NULL,             -- 'register' | 'login' | 'reverify'
            challenge  BLOB NOT NULL,
            fullname   TEXT,
            is_admin   INTEGER,
            source     TEXT,
            created_at REAL NOT NULL,
            expires_at REAL NOT NULL
        );
CREATE TABLE IF NOT EXISTS previews (
            id         TEXT PRIMARY KEY,
            username   TEXT NOT NULL,
            html       TEXT NOT NULL,
            created_at REAL NOT NULL
        );
CREATE TABLE IF NOT EXISTS settings (
            key   TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );
CREATE TABLE IF NOT EXISTS skill_files (
        skill_id INTEGER NOT NULL REFERENCES skills(id) ON DELETE CASCADE,
        username TEXT NOT NULL,
        path     TEXT NOT NULL,
        content  TEXT NOT NULL,
        PRIMARY KEY (skill_id, path));
CREATE TABLE IF NOT EXISTS skills (
            id           INTEGER PRIMARY KEY AUTOINCREMENT,
            username     TEXT NOT NULL,
            name         TEXT NOT NULL,
            description  TEXT NOT NULL,
            instructions TEXT NOT NULL,
            created_at   TEXT NOT NULL, source TEXT NOT NULL DEFAULT 'manual', source_url TEXT, source_ref TEXT, source_path TEXT, version TEXT, synced_at TEXT, enabled INTEGER NOT NULL DEFAULT 1,
            UNIQUE(username, name)
        );
CREATE TABLE IF NOT EXISTS sso_identities (sub TEXT PRIMARY KEY, username TEXT NOT NULL, is_admin INTEGER NOT NULL, fullname TEXT NOT NULL DEFAULT '', groups TEXT NOT NULL DEFAULT '[]', checked_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS support_feedback (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            username    TEXT NOT NULL,
            vote        INTEGER NOT NULL,                 -- 1 = utile, -1 = pas utile
            comment     TEXT,
            question    TEXT,
            answer      TEXT,
            model       TEXT,
            created_at  TEXT NOT NULL
        );
CREATE TABLE IF NOT EXISTS support_thread (
            username    TEXT PRIMARY KEY,
            messages    TEXT NOT NULL,
            updated_at  REAL NOT NULL
        );
CREATE TABLE IF NOT EXISTS user_directory_groups (
            username   TEXT NOT NULL,
            group_name TEXT NOT NULL,
            source     TEXT NOT NULL,      -- 'ldap' | 'sso'
            seen_at    TEXT NOT NULL,
            PRIMARY KEY (username, source, group_name)
        );
CREATE TABLE IF NOT EXISTS user_groups (
            name       TEXT PRIMARY KEY,
            max_budget INTEGER,
            is_admin   INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL
        , sources TEXT NOT NULL DEFAULT 'local');
CREATE TABLE IF NOT EXISTS "user_prefs" (
                username  TEXT PRIMARY KEY,
                avatar_id TEXT,
                theme_id  TEXT,
                lang      TEXT,
                onboarded INTEGER NOT NULL DEFAULT 0,
                memory_enabled    INTEGER NOT NULL DEFAULT 1,
                websearch_enabled INTEGER NOT NULL DEFAULT 1
            , memory_search_chats INTEGER NOT NULL DEFAULT 1, memory_sensitive INTEGER NOT NULL DEFAULT 1, ranking_anonymous INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS user_security (
            username   TEXT PRIMARY KEY,
            enabled    INTEGER NOT NULL DEFAULT 0,
            created_at REAL NOT NULL,
            updated_at REAL NOT NULL
        );
CREATE TABLE IF NOT EXISTS user_sessions (
            sid        TEXT PRIMARY KEY,
            username   TEXT NOT NULL,
            auth_at    REAL NOT NULL,
            expires_at REAL NOT NULL,
            revoked    INTEGER NOT NULL DEFAULT 0,
            created_at REAL NOT NULL
        , ip TEXT, user_agent TEXT);
CREATE TABLE IF NOT EXISTS user_sources (
            username   TEXT PRIMARY KEY,
            sources    TEXT NOT NULL DEFAULT '',
            fullname   TEXT,
            last_source TEXT,
            last_seen  TEXT
        , last_is_admin INTEGER, budget_manual INTEGER NOT NULL DEFAULT 0, budget_auto REAL);
CREATE TABLE IF NOT EXISTS video_configs (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL UNIQUE, hf_model_id TEXT NOT NULL DEFAULT '', unet_file TEXT NOT NULL, vae_file TEXT NOT NULL, audio_vae_file TEXT NOT NULL DEFAULT '', added_at TEXT NOT NULL DEFAULT '');
CREATE TABLE IF NOT EXISTS video_jobs (
            id              INTEGER PRIMARY KEY AUTOINCREMENT,
            username        TEXT NOT NULL,
            prompt_id       TEXT NOT NULL,
            prompt          TEXT NOT NULL,
            status          TEXT NOT NULL DEFAULT 'pending',
            video_path      TEXT,
            video_subfolder TEXT,
            video_type      TEXT,
            created_at      TEXT NOT NULL
        , duration_ms INTEGER, req_duration_s INTEGER);
CREATE TABLE IF NOT EXISTS voice_configs (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            name        TEXT NOT NULL UNIQUE,
            repo_id     TEXT NOT NULL,   -- chatterbox | chatterbox-turbo | chatterbox-multilingual
            added_at    TEXT NOT NULL
        );
CREATE TABLE IF NOT EXISTS voice_jobs (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            username    TEXT NOT NULL,
            text        TEXT NOT NULL,
            audio_path  TEXT NOT NULL,
            created_at  TEXT NOT NULL
        , duration_ms INTEGER, audio_ms INTEGER);
CREATE TABLE IF NOT EXISTS web_sessions (
            token_hash TEXT PRIMARY KEY,   -- sha256 of the cookie token (session_store.py)
            data       TEXT NOT NULL,
            expires_at REAL NOT NULL,
            updated_at REAL NOT NULL
        );
CREATE TABLE IF NOT EXISTS webauthn_credentials (
            id            INTEGER PRIMARY KEY AUTOINCREMENT,
            username      TEXT NOT NULL,
            credential_id TEXT NOT NULL UNIQUE,  -- base64url (toujours normalisé)
            public_key    BLOB NOT NULL,          -- clé publique brute (RAW)
            sign_count    INTEGER NOT NULL DEFAULT 0,
            transports    TEXT,                   -- JSON array
            label         TEXT NOT NULL DEFAULT '',
            created_at    REAL NOT NULL
        );
CREATE INDEX IF NOT EXISTS idx_audit_log_user ON audit_log(username, id);
CREATE INDEX IF NOT EXISTS idx_budget_req_status ON budget_requests(username, status);
CREATE INDEX IF NOT EXISTS idx_conversations_user ON conversations(username, updated_at);
CREATE INDEX IF NOT EXISTS idx_image_jobs_user   ON image_jobs(username, id);
CREATE INDEX IF NOT EXISTS idx_mem_edges_user ON memory_edges(username, src_id);
CREATE INDEX IF NOT EXISTS idx_mem_nodes_user ON memory_nodes(username, name_norm);
CREATE INDEX IF NOT EXISTS idx_model_req_status  ON model_requests(username, status);
CREATE INDEX IF NOT EXISTS idx_model_req_user    ON model_requests(username, created_at);
CREATE INDEX IF NOT EXISTS idx_notifications_user ON notifications(username, id);
CREATE INDEX IF NOT EXISTS idx_ocr_jobs_user     ON ocr_jobs(username, id);
CREATE INDEX IF NOT EXISTS idx_pending_user ON pending_actions(username, created_at);
CREATE INDEX IF NOT EXISTS idx_previews_created ON previews(created_at);
CREATE INDEX IF NOT EXISTS idx_support_feedback_user ON support_feedback(username, id);
CREATE INDEX IF NOT EXISTS idx_udg_group ON user_directory_groups(group_name);
CREATE INDEX IF NOT EXISTS idx_user_sessions_username ON user_sessions(username);
CREATE INDEX IF NOT EXISTS idx_video_jobs_user   ON video_jobs(username, id);
CREATE INDEX IF NOT EXISTS idx_voice_jobs_user   ON voice_jobs(username, id);
CREATE INDEX IF NOT EXISTS idx_web_sessions_expires ON web_sessions(expires_at);
CREATE INDEX IF NOT EXISTS idx_webauthn_cred_username ON webauthn_credentials(username);;
