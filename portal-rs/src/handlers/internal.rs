//! `/internal/authcheck` (admin_routes.py): Traefik's forwardAuth on the public
//! API, asked for EVERY external request while maintenance mode is on. Outside
//! maintenance it answers 200 at once; inside, an admin's API key passes and
//! anything else gets the maintenance message. Only the proxy may ask: from any
//! other peer the answer is the same refusal, so the 200/503 difference is no
//! key-validity oracle.
use super::*;
use super::admin_groups::{local_is_admin, Local};
use sqlx::SqlitePool;

fn maintenance_refusal() -> Response {
    let body = json!({"error": {
        "message": "Mode maintenance en cours — l'API est temporairement indisponible, réessaie plus tard.",
        "type": "maintenance_mode",
    }});
    (StatusCode::SERVICE_UNAVAILABLE, Json(body)).into_response()
}

/// The Traefik bridge (172.19.0.0/16) and the loopback.
fn from_proxy(peer: Option<std::net::IpAddr>) -> bool {
    match peer {
        Some(std::net::IpAddr::V4(ip)) => {
            let o = ip.octets();
            (o[0] == 172 && o[1] == 19) || o[0] == 127
        }
        _ => false,
    }
}

/// `is_admin_username(username)`: a managed local account's admin right first,
/// then (not blocked) the owner, else the role of its last directory login.
pub(crate) async fn is_admin_username(pool: &SqlitePool, username: &str) -> bool {
    let local: Option<(Option<i64>, Option<String>, Option<i64>)> =
        sqlx::query_as("SELECT is_admin, group_name, enabled FROM local_users WHERE username=?").bind(username).fetch_optional(pool).await.ok().flatten();
    let blocked = sqlx::query_scalar::<_, i64>("SELECT 1 FROM blocked_users WHERE username=?").bind(username).fetch_optional(pool).await.ok().flatten().is_some();
    if let Some((own, group, enabled)) = local {
        // A local_users row is the SOLE authority for a local account, exactly
        // as auth::account_state reads it. Falling through to the owner or to
        // user_sources.last_is_admin made a demoted local admin keep admin
        // quota/maintenance exemptions through a stale directory flag (run-6).
        if blocked || enabled.unwrap_or(0) == 0 {
            return false;
        }
        let row = Local { username: username.to_string(), is_admin: own.unwrap_or(0) != 0, group, max_budget: None };
        return local_is_admin(pool, &row).await;
    }
    if blocked {
        return false;
    }
    let owner: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key='owner_username'").fetch_optional(pool).await.ok().flatten();
    if owner.filter(|o| !o.is_empty()).as_deref() == Some(username) {
        return true;
    }
    let last: Option<Option<i64>> = sqlx::query_scalar("SELECT last_is_admin FROM user_sources WHERE username=?").bind(username).fetch_optional(pool).await.ok().flatten();
    last.flatten().unwrap_or(0) != 0
}

/// GET /internal/authcheck
pub async fn internal_authcheck(State(state): State<AppState>, connect: Option<axum::extract::ConnectInfo<std::net::SocketAddr>>, headers: HeaderMap) -> Response {
    let pool = state.db.pool();
    if !state.db.maintenance_active().await {
        return (StatusCode::OK, "").into_response();
    }
    if !from_proxy(connect.map(|c| c.0.ip())) {
        return maintenance_refusal();
    }
    let token = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .filter(|a| a.len() > 7 && a[..7].eq_ignore_ascii_case("bearer "))
        .map(|a| a[7..].to_string())
        .unwrap_or_default();
    if !token.is_empty() {
        let owner: Option<String> = crate::keys::find_key(&state.db.pool(), &token)
            .await
            .map(|(u, _)| u);
        if let Some(user) = owner {
            if is_admin_username(pool, &user).await {
                return (StatusCode::OK, "").into_response();
            }
        }
    }
    maintenance_refusal()
}

#[cfg(test)]
mod tests {
    use super::from_proxy;
    use std::net::IpAddr;

    #[test]
    fn only_the_bridge_and_loopback_are_the_proxy() {
        assert!(from_proxy(Some("172.19.0.4".parse::<IpAddr>().unwrap())));
        assert!(from_proxy(Some("127.0.0.1".parse::<IpAddr>().unwrap())));
        assert!(!from_proxy(Some("172.27.0.4".parse::<IpAddr>().unwrap())));
        assert!(!from_proxy(Some("10.0.0.5".parse::<IpAddr>().unwrap())));
        assert!(!from_proxy(None));
    }

    async fn admin_memory_db() -> sqlx::SqlitePool {
        let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.expect("sqlite");
        for sql in [
            "CREATE TABLE local_users (username TEXT PRIMARY KEY, is_admin INTEGER, group_name TEXT, enabled INTEGER)",
            "CREATE TABLE blocked_users (username TEXT PRIMARY KEY)",
            "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT)",
            "CREATE TABLE user_sources (username TEXT PRIMARY KEY, last_is_admin INTEGER)",
            "CREATE TABLE user_groups (name TEXT PRIMARY KEY, max_budget REAL, is_admin INTEGER)",
            "CREATE TABLE user_directory_groups (username TEXT, group_name TEXT, source TEXT, seen_at TEXT)",
        ] {
            sqlx::query(sql).execute(&pool).await.expect("schema");
        }
        pool
    }

    /// The quota guard and the admin list read the same authority: local admin
    /// flag, admin group, owner, or the last directory login. Blocking wins.
    #[tokio::test]
    async fn admin_rights_cover_local_group_owner_and_directory() {
        let pool = admin_memory_db().await;
        sqlx::query("INSERT INTO local_users VALUES ('alice',1,NULL,1),('bob',0,NULL,1),('carol',0,'ops',1)")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO user_groups VALUES ('ops',NULL,1)").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO settings VALUES ('owner_username','dave')").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO user_sources VALUES ('erin',1),('frank',0),('bob',1)").execute(&pool).await.unwrap();
        assert!(super::is_admin_username(&pool, "alice").await);
        assert!(!super::is_admin_username(&pool, "bob").await, "a local non-admin row wins over a stale last_is_admin");
        assert!(super::is_admin_username(&pool, "carol").await);
        assert!(super::is_admin_username(&pool, "dave").await);
        assert!(super::is_admin_username(&pool, "erin").await);
        assert!(!super::is_admin_username(&pool, "frank").await);
        sqlx::query("INSERT INTO blocked_users VALUES ('dave'),('alice')").execute(&pool).await.unwrap();
        assert!(!super::is_admin_username(&pool, "dave").await);
        assert!(!super::is_admin_username(&pool, "alice").await);
        assert!(!super::is_admin_username(&pool, "unknown").await);
    }
}
