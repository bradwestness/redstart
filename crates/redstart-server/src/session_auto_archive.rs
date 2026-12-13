//! Optional age-based auto-archiving for idle, unpinned, disconnected sessions.

use std::collections::HashSet;
use std::path::PathBuf;

use anyhow::Result;
use sqlx::Row;

use crate::db::{ServerDb, now_epoch_secs};
use crate::registry::AgentRegistry;
use crate::session_catalog::CatalogSessionEntry;
use crate::session_omp_disk::{
    collect_omp_live_locked_ids, collect_omp_live_locked_ids_from, is_omp_agent_id,
};

/// Synced preference key storing the age threshold (in days) for auto-archiving idle sessions.
/// `"0"` disables auto-archiving; supported non-zero presets are `"7"`, `"14"`, and `"30"`.
pub const AUTO_ARCHIVE_DAYS_PREF_KEY: &str = "auto_archive_days";

const SECS_PER_DAY: i64 = 86_400;
const MAX_AUTO_ARCHIVE_BATCH: i64 = 500;

/// Normalizes a raw `auto_archive_days` preference string to one of `"0"`, `"7"`, `"14"`, `"30"`.
#[must_use]
pub fn normalize_auto_archive_days(raw: &str) -> Option<&'static str> {
    match raw.trim() {
        "0" | "off" | "Off" | "" => Some("0"),
        "7" => Some("7"),
        "14" => Some("14"),
        "30" => Some("30"),
        _ => None,
    }
}

/// Parses a synced preference string into an integer day threshold (`0` = disabled).
#[must_use]
pub fn parse_auto_archive_days(raw: &str) -> u32 {
    match raw.trim() {
        "7" => 7,
        "14" => 14,
        "30" => 30,
        _ => 0,
    }
}

/// Reads the configured `auto_archive_days` threshold from `fleet_sync_prefs` (`0` when unset).
pub async fn load_auto_archive_days(db: &ServerDb) -> u32 {
    let row: Option<(String,)> =
        sqlx::query_as("SELECT value FROM fleet_sync_prefs WHERE key = ?1")
            .bind(AUTO_ARCHIVE_DAYS_PREF_KEY)
            .fetch_optional(db.pool())
            .await
            .ok()
            .flatten();
    row.map_or(0, |(v,)| parse_auto_archive_days(&v))
}

/// Returns `true` when `entry` is eligible to be auto-archived under `auto_archive_days`.
#[must_use]
pub fn is_entry_auto_archivable(
    pinned: bool,
    archived: bool,
    has_active_turn: bool,
    live_state: Option<&str>,
    updated_at: i64,
    cutoff_secs: i64,
) -> bool {
    if pinned || archived || has_active_turn || updated_at <= 0 || updated_at >= cutoff_secs {
        return false;
    }
    !matches!(
        live_state,
        Some("active_turn" | "live_local" | "live_external")
    )
}

/// Marks idle, unpinned, disconnected catalog entries older than `auto_archive_days` as archived.
///
/// Live (`active_turn` / `live_local` / `live_external`) and pinned sessions are never touched.
/// Explicitly restoring an old session bumps `session_meta.updated_at` to `now`, which refreshes
/// its age window automatically.
pub fn apply_auto_archive_cutoff(
    entries: &mut [CatalogSessionEntry],
    auto_archive_days: u32,
    now_secs: i64,
) {
    if auto_archive_days == 0 {
        return;
    }
    let cutoff = now_secs.saturating_sub(i64::from(auto_archive_days) * SECS_PER_DAY);
    for entry in entries {
        if is_entry_auto_archivable(
            entry.pinned,
            entry.archived,
            entry.active_turn.is_some(),
            entry.live_state.as_deref(),
            entry.updated_at,
            cutoff,
        ) {
            entry.archived = true;
        }
    }
}

/// Persists `archived = 1` on idle, unpinned `session_meta` rows older than `auto_archive_days`,
/// skipping any session in `protected_session_ids` (live/active/scheduled/queued).
#[allow(clippy::implicit_hasher)]
pub async fn auto_archive_idle_db_sessions(
    db: &ServerDb,
    auto_archive_days: u32,
    protected_session_ids: &HashSet<String>,
    now_secs: i64,
) -> Result<u64> {
    if auto_archive_days == 0 {
        return Ok(0);
    }
    let cutoff = now_secs.saturating_sub(i64::from(auto_archive_days) * SECS_PER_DAY);
    let rows = sqlx::query(
        "SELECT session_id FROM session_meta
         WHERE archived = 0 AND pinned = 0 AND updated_at > 0 AND updated_at < ?1
         ORDER BY updated_at ASC
         LIMIT ?2",
    )
    .bind(cutoff)
    .bind(MAX_AUTO_ARCHIVE_BATCH)
    .fetch_all(db.pool())
    .await?;

    let mut archived_count = 0u64;
    for row in rows {
        let sid: String = row.try_get("session_id")?;
        if protected_session_ids.contains(&sid) {
            continue;
        }
        let res = sqlx::query(
            "UPDATE session_meta
             SET archived = 1
             WHERE session_id = ?1 AND archived = 0 AND pinned = 0 AND updated_at < ?2",
        )
        .bind(&sid)
        .bind(cutoff)
        .execute(db.pool())
        .await?;
        archived_count = archived_count.saturating_add(res.rows_affected());
    }
    Ok(archived_count)
}

/// Runs one bounded age-based auto-archive pass using the persisted `auto_archive_days`
/// preference, protecting active turns, loaded sessions, live `omp` OS-locked sessions,
/// pinned sessions, reusable scheduled tasks, queued prompts, and active durable runs.
pub(crate) async fn run_auto_archive_pass(db: &ServerDb, registry: &AgentRegistry) -> u64 {
    run_auto_archive_pass_inner(db, registry, None, now_epoch_secs()).await
}

async fn run_auto_archive_pass_inner(
    db: &ServerDb,
    registry: &AgentRegistry,
    owners_dir_override: Option<PathBuf>,
    now_secs: i64,
) -> u64 {
    let days = load_auto_archive_days(db).await;
    if days == 0 {
        return 0;
    }
    let cutoff = now_secs.saturating_sub(i64::from(days) * SECS_PER_DAY);
    let mut active_ids: HashSet<String> = HashSet::new();
    for (_, _, handle) in registry.running_handles_with_labels() {
        let snap = handle.session_snapshot();
        active_ids.extend(snap.active_turns.iter().map(|t| t.session_id.clone()));
        active_ids.extend(snap.loaded_sessions.iter().cloned());
    }
    let has_omp = registry
        .list_agents()
        .agents
        .iter()
        .any(|a| is_omp_agent_id(&a.id));
    let mut protected = match crate::db_maintenance::collect_protected_sessions(db, &active_ids)
        .await
    {
        Ok(set) => set,
        Err(err) => {
            tracing::warn!(error = %err, "Failed collecting protected sessions for auto-archive");
            return 0;
        }
    };
    if has_omp && let Ok(meta) = db.list_meta().await {
        let candidate_ids: Vec<String> = meta
            .into_iter()
            .filter(|m| {
                !m.archived
                    && !m.pinned
                    && m.updated_at > 0
                    && m.updated_at < cutoff
                    && !protected.contains(&m.session_id)
            })
            .map(|m| m.session_id)
            .collect();
        if !candidate_ids.is_empty()
            && let Ok(live_locked_ids) = tokio::task::spawn_blocking(move || {
                owners_dir_override.map_or_else(
                    || collect_omp_live_locked_ids(&candidate_ids),
                    |dir| collect_omp_live_locked_ids_from(Some(&dir), &candidate_ids),
                )
            })
            .await
        {
            protected.extend(live_locked_ids);
        }
    }
    match auto_archive_idle_db_sessions(db, days, &protected, now_secs).await {
        Ok(n) => {
            if n > 0 {
                tracing::info!(
                    archived_sessions = n,
                    auto_archive_days = days,
                    "Auto-archived idle disconnected sessions"
                );
            }
            n
        }
        Err(err) => {
            tracing::warn!(error = %err, "Auto-archive idle sessions sweep failed");
            0
        }
    }
}

/// Applies an immediate auto-archive pass after `auto_archive_days` is updated and notifies clients.
pub(crate) async fn on_auto_archive_pref_updated(
    db: &ServerDb,
    state: &crate::server::RouterState,
) {
    on_auto_archive_pref_updated_with_tx(db, &state.app.registry, &state.phone_action_tx).await;
}

async fn on_auto_archive_pref_updated_with_tx(
    db: &ServerDb,
    registry: &AgentRegistry,
    phone_action_tx: &tokio::sync::broadcast::Sender<String>,
) {
    let _ = run_auto_archive_pass(db, registry).await;
    let _ = registry.catalog_rev().bump();
    // Always broadcast `refresh_sessions` even when 0 DB rows changed so connected Web and
    // Android clients refresh read-path cutoffs (e.g. external CLI sessions or disabling).
    crate::mcp::broadcast_client_refresh(phone_action_tx, "refresh_sessions");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fleet_prefs_store::upsert_synced_prefs;
    use std::collections::BTreeMap;

    fn make_entry(
        sid: &str,
        updated_at: i64,
        pinned: bool,
        live_state: Option<&str>,
    ) -> CatalogSessionEntry {
        CatalogSessionEntry {
            session_id: sid.to_owned(),
            title: Some(sid.to_owned()),
            cwd: Some("/repo".to_owned()),
            updated_at,
            pinned,
            archived: false,
            active_turn: None,
            session_role: None,
            parent_session_id: None,
            live_state: live_state.map(str::to_owned),
            message_count: None,
            revision_count: None,
        }
    }

    #[test]
    fn cutoff_archives_only_old_idle_unpinned_entries() {
        let now = 2_000_000_000;
        let old = now - 10 * SECS_PER_DAY;
        let fresh = now - 2 * SECS_PER_DAY;
        let mut entries = vec![
            make_entry("old-idle", old, false, None),
            make_entry("old-pinned", old, true, None),
            make_entry("old-live-ext", old, false, Some("live_external")),
            make_entry("old-live-loc", old, false, Some("live_local")),
            make_entry("fresh-idle", fresh, false, None),
        ];

        apply_auto_archive_cutoff(&mut entries, 7, now);

        assert!(entries[0].archived, "old idle unpinned should archive");
        assert!(!entries[1].archived, "pinned session must never archive");
        assert!(!entries[2].archived, "live_external must never archive");
        assert!(!entries[3].archived, "live_local must never archive");
        assert!(!entries[4].archived, "fresh session must not archive");
    }

    #[test]
    fn zero_days_disables_auto_archive() {
        let now = 2_000_000_000;
        let mut entries = vec![make_entry("ancient", now - 365 * SECS_PER_DAY, false, None)];
        apply_auto_archive_cutoff(&mut entries, 0, now);
        assert!(!entries[0].archived);
    }

    #[tokio::test]
    async fn db_sweep_archives_old_unprotected_rows_and_loads_pref() {
        let db = ServerDb::open_in_memory().await.expect("db");
        assert_eq!(load_auto_archive_days(&db).await, 0);

        let mut prefs = BTreeMap::new();
        prefs.insert("auto_archive_days".to_owned(), "14".to_owned());
        upsert_synced_prefs(db.pool(), &prefs, "host-a")
            .await
            .expect("upsert pref");
        assert_eq!(load_auto_archive_days(&db).await, 14);

        let now = 2_000_000_000;
        let old = now - 20 * SECS_PER_DAY;
        for (sid, pinned, ts) in [
            ("s-old", false, old),
            ("s-old-protected", false, old),
            ("s-old-pinned", true, old),
            ("s-fresh", false, now - 3 * SECS_PER_DAY),
        ] {
            sqlx::query(
                "INSERT INTO session_meta (session_id, pinned, archived, updated_at)
                 VALUES (?1, ?2, 0, ?3)",
            )
            .bind(sid)
            .bind(i32::from(pinned))
            .bind(ts)
            .execute(db.pool())
            .await
            .expect("insert meta");
        }

        let protected = HashSet::from(["s-old-protected".to_owned()]);
        let archived = auto_archive_idle_db_sessions(&db, 14, &protected, now)
            .await
            .expect("sweep");
        assert_eq!(archived, 1);

        assert!(db.is_session_archived("s-old").await.expect("old"));
        assert!(
            !db.is_session_archived("s-old-protected")
                .await
                .expect("protected")
        );
        assert!(!db.is_session_archived("s-old-pinned").await.expect("pin"));
        assert!(!db.is_session_archived("s-fresh").await.expect("fresh"));
    }

    #[tokio::test]
    async fn sweep_protects_live_external_omp_session_when_omp_is_unspawned() {
        use crate::registry::AgentSpec;
        use std::fs::{self, OpenOptions};
        use std::time::{SystemTime, UNIX_EPOCH};

        let db = ServerDb::open_in_memory().await.expect("db");
        let mut prefs = BTreeMap::new();
        prefs.insert("auto_archive_days".to_owned(), "7".to_owned());
        upsert_synced_prefs(db.pool(), &prefs, "host-a")
            .await
            .expect("upsert pref");

        let registry = AgentRegistry::from_specs(
            vec![
                AgentSpec {
                    id: "claude".to_owned(),
                    label: "Claude".to_owned(),
                    command: "true".to_owned(),
                    args: Vec::new(),
                    cwd: None,
                },
                AgentSpec {
                    id: "omp".to_owned(),
                    label: "Oh My Pi".to_owned(),
                    command: "true".to_owned(),
                    args: Vec::new(),
                    cwd: None,
                },
            ],
            false,
            None,
        );
        // Verify `omp` is configured but NOT spawned in `running_handles_with_labels()`.
        assert!(registry.get_running("omp").is_none());

        let now = 2_000_000_000;
        let old = now - 10 * SECS_PER_DAY;
        for (sid, ts) in [
            ("s-omp-live-cli", old),
            ("s-omp-idle-old", old),
            ("s-omp-fresh", now - 2 * SECS_PER_DAY),
        ] {
            sqlx::query(
                "INSERT INTO session_meta (session_id, pinned, archived, updated_at)
                 VALUES (?1, 0, 0, ?2)",
            )
            .bind(sid)
            .bind(ts)
            .execute(db.pool())
            .await
            .expect("insert meta");
        }

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let owners_dir =
            std::env::temp_dir().join(format!("rs-auto-arch-omp-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&owners_dir).expect("owners dir");
        let lock_file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(owners_dir.join("s-omp-live-cli.lock"))
            .expect("open lock");
        lock_file.try_lock().expect("exclusive lock");

        let archived =
            run_auto_archive_pass_inner(&db, &registry, Some(owners_dir.clone()), now).await;
        assert_eq!(archived, 1);
        assert!(
            !db.is_session_archived("s-omp-live-cli")
                .await
                .expect("live"),
            "externally locked omp session must not be archived when omp is unspawned"
        );
        assert!(
            db.is_session_archived("s-omp-idle-old")
                .await
                .expect("idle"),
            "unlocked old session should be archived"
        );
        assert!(
            !db.is_session_archived("s-omp-fresh").await.expect("fresh"),
            "fresh session must not be archived"
        );

        drop(lock_file);
        let _ = fs::remove_dir_all(&owners_dir);
    }

    #[tokio::test]
    async fn pref_update_broadcasts_refresh_sessions_even_when_zero_rows_archived() {
        use crate::registry::AgentSpec;

        let db = ServerDb::open_in_memory().await.expect("db");
        let registry = AgentRegistry::from_specs(
            vec![AgentSpec {
                id: "claude".to_owned(),
                label: "Claude".to_owned(),
                command: "true".to_owned(),
                args: Vec::new(),
                cwd: None,
            }],
            false,
            None,
        );
        let (tx, mut rx) = tokio::sync::broadcast::channel::<String>(8);

        // `auto_archive_days` is 0 (disabled) -> 0 DB rows archived, yet broadcast still fires.
        on_auto_archive_pref_updated_with_tx(&db, &registry, &tx).await;
        let msg = rx
            .try_recv()
            .expect("refresh_sessions broadcast must fire even with 0 archived rows");
        assert!(msg.contains("refresh_sessions"), "got {msg}");
    }
}
