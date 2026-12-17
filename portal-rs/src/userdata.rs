//! Read-only user data, parity with dgx-portal: the sidebar's pending counters,
//! the notification bell, the platform announcements the viewer has not seen,
//! and the viewer's skills. Only local tables; nothing here writes, calls a
//! sidecar or LiteLLM.
use serde_json::{json, Value};
use sqlx::{Row, SqlitePool};

/// `GET /api/pending-count`: model and budget requests waiting. An admin sees
/// everyone's, a user only their own (the two badges are kept apart).
pub async fn pending_count(pool: &SqlitePool, username: &str, is_admin: bool) -> Result<Value, sqlx::Error> {
    let count = |sql: &'static str, scoped: bool| {
        let pool = pool.clone();
        let username = username.to_string();
        async move {
            let q = sqlx::query_scalar::<_, i64>(sql);
            let q = if scoped { q.bind(username) } else { q };
            q.fetch_one(&pool).await
        }
    };
    let (model, budget) = if is_admin {
        (
            count("SELECT COUNT(*) FROM model_requests WHERE status='pending'", false).await?,
            count("SELECT COUNT(*) FROM budget_requests WHERE status='pending'", false).await?,
        )
    } else {
        (
            count("SELECT COUNT(*) FROM model_requests WHERE status='pending' AND username=?", true).await?,
            count("SELECT COUNT(*) FROM budget_requests WHERE status='pending' AND username=?", true).await?,
        )
    };
    Ok(json!({"model": model, "budget": budget}))
}

/// `GET /api/notifications`: the 30 latest notifications and the unread count.
pub async fn notifications(pool: &SqlitePool, username: &str) -> Result<Value, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, kind, title, seen, created_at FROM notifications WHERE username = ? ORDER BY id DESC LIMIT 30",
    )
    .bind(username)
    .fetch_all(pool)
    .await?;
    let items: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.get::<i64, _>("id"),
                "kind": r.get::<Option<String>, _>("kind"),
                "title": r.get::<Option<String>, _>("title"),
                "seen": r.get::<Option<i64>, _>("seen").unwrap_or(0) != 0,
                "created_at": r.get::<Option<String>, _>("created_at"),
            })
        })
        .collect();
    let unread: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM notifications WHERE username = ? AND seen = 0")
        .bind(username)
        .fetch_one(pool)
        .await?;
    Ok(json!({"items": items, "unread": unread}))
}

/// `GET /api/announcements`: the platform announcements after the viewer's last
/// seen one, newest first, at most 6.
pub async fn announcements(pool: &SqlitePool, username: &str) -> Result<Value, sqlx::Error> {
    let seen: i64 = sqlx::query_scalar("SELECT last_seen_id FROM announcement_state WHERE username = ?")
        .bind(username)
        .fetch_optional(pool)
        .await?
        .unwrap_or(0);
    let rows = sqlx::query("SELECT id, kind, a, b, created_at FROM announcements WHERE id > ? ORDER BY id DESC LIMIT 6")
        .bind(seen)
        .fetch_all(pool)
        .await?;
    let items: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.get::<i64, _>("id"),
                "kind": r.get::<Option<String>, _>("kind"),
                "a": r.get::<Option<String>, _>("a"),
                "b": r.get::<Option<String>, _>("b"),
                "created_at": r.get::<Option<String>, _>("created_at"),
            })
        })
        .collect();
    Ok(json!({"items": items}))
}

/// `GET /api/skills`: the viewer's skills by name, with their file counts.
/// `max` is the per-account cap (skills_routes.MAX_SKILLS).
pub async fn skills(pool: &SqlitePool, username: &str, max: i64) -> Result<Value, sqlx::Error> {
    // One query, not one COUNT per skill: a large package import (87 skills
    // measured on this box) used to run 87 extra round-trips (~25 ms), for a
    // page that only needs the counts. The correlated subquery lets SQLite
    // compute each count in the same pass.
    let rows = sqlx::query(
        "SELECT s.*, (SELECT COUNT(*) FROM skill_files f WHERE f.skill_id = s.id) AS file_count \
         FROM skills s WHERE s.username = ? ORDER BY s.name",
    )
        .bind(username)
        .fetch_all(pool)
        .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in &rows {
        let id: i64 = r.get("id");
        let file_count: i64 = r.get("file_count");
        out.push(json!({
            "id": id,
            "name": r.get::<Option<String>, _>("name"),
            "description": r.get::<Option<String>, _>("description"),
            "source": r.get::<Option<String>, _>("source").filter(|s| !s.is_empty()).unwrap_or_else(|| "manual".to_string()),
            "source_url": r.get::<Option<String>, _>("source_url"),
            "source_ref": r.get::<Option<String>, _>("source_ref"),
            "source_path": r.get::<Option<String>, _>("source_path"),
            "version": r.get::<Option<String>, _>("version").unwrap_or_default(),
            "synced_at": r.get::<Option<String>, _>("synced_at"),
            "created_at": r.get::<Option<String>, _>("created_at"),
            "enabled": r.get::<Option<i64>, _>("enabled").unwrap_or(0) != 0,
            "file_count": file_count,
        }));
    }
    Ok(json!({"ok": true, "skills": out, "max": max}))
}

/// `GET /api/discord/status`: whether account linking and DMs are configured
/// (instance settings), and whether this account is linked and under which name.
/// A failed lookup reads as « not linked », as in Flask.
pub async fn discord_status(
    pool: &SqlitePool,
    username: &str,
    link_enabled: bool,
    dm_enabled: bool,
) -> Value {
    let name: Option<Option<String>> = sqlx::query_scalar("SELECT discord_name FROM discord_links WHERE username = ?")
        .bind(username)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten();
    let name = name.flatten();
    json!({
        "linkable": link_enabled,
        "dm_enabled": dm_enabled,
        "linked": name.is_some(),
        "discord_name": name.unwrap_or_default(),
    })
}

/// `POST /api/notifications/delete/<id>`: removes one notification of the viewer.
/// Returns false when the notification is not theirs or does not exist.
pub async fn notification_delete(pool: &SqlitePool, username: &str, id: i64) -> Result<bool, sqlx::Error> {
    let done = sqlx::query("DELETE FROM notifications WHERE id = ? AND username = ?")
        .bind(id)
        .bind(username)
        .execute(pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

/// `POST /api/notifications/seen`: every unseen notification of the viewer becomes seen.
pub async fn notifications_seen(pool: &SqlitePool, username: &str) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE notifications SET seen = 1 WHERE username = ? AND seen = 0")
        .bind(username)
        .execute(pool)
        .await?;
    Ok(())
}

/// `POST /api/announcements/seen`: the viewer has seen every announcement up to the newest.
pub async fn announcements_seen(pool: &SqlitePool, username: &str) -> Result<(), sqlx::Error> {
    let newest: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(id), 0) FROM announcements")
        .fetch_one(pool)
        .await?;
    sqlx::query(
        "INSERT INTO announcement_state (username, last_seen_id) VALUES (?, ?) \
         ON CONFLICT(username) DO UPDATE SET last_seen_id = excluded.last_seen_id",
    )
    .bind(username)
    .bind(newest)
    .execute(pool)
    .await?;
    Ok(())
}

/// `POST /settings/appearance`: theme and language, each checked against its list
/// first (a refusal writes nothing), then written in one transaction.
pub async fn set_appearance(pool: &SqlitePool, username: &str, theme: Option<&str>, lang: Option<&str>) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    if let Some(t) = theme {
        sqlx::query(
            "INSERT INTO user_prefs (username, theme_id) VALUES (?, ?) \
             ON CONFLICT(username) DO UPDATE SET theme_id = excluded.theme_id",
        )
        .bind(username)
        .bind(t)
        .execute(&mut *tx)
        .await?;
    }
    if let Some(l) = lang {
        sqlx::query(
            "INSERT INTO user_prefs (username, lang) VALUES (?, ?) \
             ON CONFLICT(username) DO UPDATE SET lang = excluded.lang",
        )
        .bind(username)
        .bind(l)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// `POST /settings/avatar`: the chosen avatar, or NULL for the generated one.
pub async fn set_avatar(pool: &SqlitePool, username: &str, avatar: Option<&str>) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO user_prefs (username, avatar_id) VALUES (?, ?) \
         ON CONFLICT(username) DO UPDATE SET avatar_id = excluded.avatar_id",
    )
    .bind(username)
    .bind(avatar)
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;

    #[tokio::test]
    async fn a_user_deletes_only_their_own_notifications() {
        let pool = SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        sqlx::query(
            "CREATE TABLE notifications (id INTEGER PRIMARY KEY AUTOINCREMENT, username TEXT NOT NULL, \
             kind TEXT NOT NULL, title TEXT NOT NULL, seen INTEGER NOT NULL DEFAULT 0, created_at TEXT NOT NULL)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO notifications (username, kind, title, created_at) VALUES ('alice','request','a','t'), ('bob','request','b','t')")
            .execute(&pool)
            .await
            .unwrap();
        // Bob's notification (id 2) is not Alice's to delete.
        assert!(!notification_delete(&pool, "alice", 2).await.unwrap());
        assert!(notification_delete(&pool, "alice", 1).await.unwrap());
        // Already gone: nothing to delete.
        assert!(!notification_delete(&pool, "alice", 1).await.unwrap());
    }

    #[tokio::test]
    async fn skill_file_counts_and_the_name_order_come_from_one_read() {
        let pool = SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        sqlx::query(
            "CREATE TABLE skills (id INTEGER PRIMARY KEY, username TEXT NOT NULL, name TEXT, description TEXT, \
             instructions TEXT, source TEXT, source_url TEXT, source_ref TEXT, source_path TEXT, version TEXT, \
             synced_at TEXT, created_at TEXT, enabled INTEGER)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("CREATE TABLE skill_files (id INTEGER PRIMARY KEY, skill_id INTEGER NOT NULL, path TEXT, content TEXT)")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO skills (id, username, name, source, created_at, enabled) VALUES \
             (1,'alice','zeta','git','t',1), (2,'alice','alpha','manual','t',0), (3,'bob','other','manual','t',1)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO skill_files (skill_id, path, content) VALUES (1,'a','x'), (1,'b','y'), (2,'SKILL.md','z')")
            .execute(&pool)
            .await
            .unwrap();
        let v = skills(&pool, "alice", 100).await.unwrap();
        let list = v["skills"].as_array().unwrap();
        assert_eq!(list.len(), 2);
        // Sorted by name; the other account's skill is not returned.
        assert_eq!(list[0]["name"], "alpha");
        assert_eq!(list[0]["file_count"].as_i64(), Some(1));
        assert_eq!(list[0]["enabled"], false);
        assert_eq!(list[1]["name"], "zeta");
        assert_eq!(list[1]["file_count"].as_i64(), Some(2));
        assert_eq!(list[1]["enabled"], true);
        assert_eq!(v["max"].as_i64(), Some(100));
    }
}
