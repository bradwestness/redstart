use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sqlx::{Row, SqlitePool};

const PLAN_ARRAY_KEYS: [&str; 4] = ["steps", "todos", "plan", "entries"];

/// Canonical normalized plan step shared across host snapshots, Web UI, and Android.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CanonicalPlanStep {
    pub content: String,
    pub status: String,
}

#[must_use]
pub fn is_terminal_plan_status(status: &str) -> bool {
    matches!(
        status.to_ascii_lowercase().as_str(),
        "completed" | "done" | "skipped" | "failed" | "cancelled" | "canceled"
    )
}

#[must_use]
pub fn extract_plan_steps(raw: &Value) -> Vec<CanonicalPlanStep> {
    let Some(obj) = raw.as_object() else {
        return Vec::new();
    };
    let Some(arr) = PLAN_ARRAY_KEYS
        .iter()
        .find_map(|k| obj.get(*k).and_then(Value::as_array))
    else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    for entry in arr {
        let Some(map) = entry.as_object() else {
            continue;
        };
        let Some(content) = ["title", "content", "step", "description"]
            .iter()
            .find_map(|k| map.get(*k).and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let raw_status = map
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("pending")
            .to_ascii_lowercase();
        let status = match raw_status.as_str() {
            "done" | "completed" => "completed".to_owned(),
            "in_progress" | "in-progress" | "active" => "in_progress".to_owned(),
            other => other.to_owned(),
        };
        out.push(CanonicalPlanStep {
            content: content.to_owned(),
            status,
        });
    }
    out
}

#[must_use]
pub fn parse_plan_json(plan_json: &str) -> Vec<CanonicalPlanStep> {
    if plan_json.trim().is_empty() {
        return Vec::new();
    }
    serde_json::from_str::<Value>(plan_json).map_or_default(|v| extract_plan_steps(&v))
}

#[must_use]
pub fn finalize_plan_steps(
    steps: &[CanonicalPlanStep],
    stop_reason: &str,
) -> Vec<CanonicalPlanStep> {
    if steps.is_empty() {
        return Vec::new();
    }
    let is_cancelled = stop_reason.eq_ignore_ascii_case("cancelled")
        || stop_reason.eq_ignore_ascii_case("canceled")
        || stop_reason.eq_ignore_ascii_case("error");
    if is_cancelled {
        return steps
            .iter()
            .map(|s| {
                if is_terminal_plan_status(&s.status) {
                    s.clone()
                } else {
                    CanonicalPlanStep {
                        content: s.content.clone(),
                        status: "cancelled".to_owned(),
                    }
                }
            })
            .collect();
    }
    let has_pending = steps
        .iter()
        .any(|s| s.status.is_empty() || s.status.eq_ignore_ascii_case("pending"));
    if has_pending {
        return steps.to_vec();
    }
    steps
        .iter()
        .map(|s| {
            let st = s.status.to_ascii_lowercase();
            if is_in_progress_status(&st) {
                CanonicalPlanStep {
                    content: s.content.clone(),
                    status: "completed".to_owned(),
                }
            } else {
                s.clone()
            }
        })
        .collect()
}

#[must_use]
pub fn reconcile_plan_steps(
    replayed: &[CanonicalPlanStep],
    persisted: &[CanonicalPlanStep],
    has_active_turn: bool,
) -> Vec<CanonicalPlanStep> {
    let chosen: Vec<CanonicalPlanStep> = if !replayed.is_empty() && !persisted.is_empty() {
        let same_plan = replayed.len() == persisted.len()
            && replayed
                .iter()
                .zip(persisted.iter())
                .all(|(r, p)| r.content == p.content);
        if same_plan {
            let rep_resolved = replayed
                .iter()
                .filter(|s| is_terminal_plan_status(&s.status))
                .count();
            let per_resolved = persisted
                .iter()
                .filter(|s| is_terminal_plan_status(&s.status))
                .count();
            if per_resolved >= rep_resolved {
                persisted.to_vec()
            } else {
                replayed.to_vec()
            }
        } else {
            persisted.to_vec()
        }
    } else if !persisted.is_empty() {
        persisted.to_vec()
    } else {
        replayed.to_vec()
    };
    if has_active_turn {
        chosen
    } else {
        finalize_plan_steps(&chosen, "end_turn")
    }
}

fn now_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// Returns `true` when `obj` carries a checklist/plan step array (`steps`, `todos`, `plan`, or
/// `entries`) containing at least one step object with a textual title/content field.
#[must_use]
pub fn is_plan_payload(obj: &Map<String, Value>) -> bool {
    PLAN_ARRAY_KEYS.iter().any(|key| {
        obj.get(*key).and_then(Value::as_array).is_some_and(|arr| {
            arr.iter().any(|item| {
                item.as_object().is_some_and(|step| {
                    ["title", "content", "step", "description"].iter().any(|f| {
                        step.get(*f)
                            .and_then(Value::as_str)
                            .is_some_and(|s| !s.trim().is_empty())
                    })
                })
            })
        })
    })
}

/// Deletes the persisted plan snapshot for `session_id` (e.g., when a brand-new user turn starts).
pub async fn clear_plan_event(pool: &SqlitePool, session_id: &str) -> Result<()> {
    let sid = session_id.trim();
    if sid.is_empty() {
        return Ok(());
    }
    sqlx::query("DELETE FROM session_events WHERE session_id = ? AND kind = 'plan'")
        .bind(sid)
        .execute(pool)
        .await?;
    Ok(())
}

/// Returns the latest persisted plan JSON for `session_id` only if it belongs to the current
/// (most recent) user turn, executing on an existing `SQLite` connection or read transaction.
pub async fn latest_active_plan_json_conn(
    conn: &mut sqlx::SqliteConnection,
    session_id: &str,
) -> Result<Option<String>> {
    let sid = session_id.trim();
    if sid.is_empty() {
        return Ok(None);
    }
    let plan_row = sqlx::query(
        "SELECT id, raw_json, updated_at FROM session_events
         WHERE session_id = ? AND kind = 'plan'
         ORDER BY updated_at DESC, id DESC
         LIMIT 1",
    )
    .bind(sid)
    .fetch_optional(&mut *conn)
    .await?;

    let Some(row) = plan_row else {
        return Ok(None);
    };
    let plan_id: i64 = row.try_get("id").unwrap_or(0);
    let raw_json: Option<String> = row.try_get("raw_json").ok().flatten();
    let plan_updated_at: i64 = row.try_get("updated_at").unwrap_or(0);
    let Some(raw) = raw_json.filter(|s| !s.trim().is_empty()) else {
        return Ok(None);
    };

    let latest_user = sqlx::query(
        "SELECT MAX(id) AS latest_user_id, MAX(created_at) AS latest_user_at FROM session_events
         WHERE session_id = ? AND kind = 'user'",
    )
    .bind(sid)
    .fetch_optional(&mut *conn)
    .await?;
    let latest_user_id: Option<i64> = latest_user
        .as_ref()
        .and_then(|r| r.try_get::<Option<i64>, _>("latest_user_id").ok().flatten());
    let latest_user_at: Option<i64> = latest_user
        .as_ref()
        .and_then(|r| r.try_get::<Option<i64>, _>("latest_user_at").ok().flatten());

    if latest_user_at.is_some_and(|user_ts| user_ts > plan_updated_at)
        || latest_user_id.is_some_and(|user_id| user_id > plan_id)
    {
        return Ok(None);
    }
    Ok(Some(raw))
}

/// Returns the latest persisted plan JSON for `session_id` only if it belongs to the current
/// (most recent) user turn—ignoring stale plans whose `updated_at` predates the latest user prompt.
pub async fn latest_active_plan_json(
    pool: &SqlitePool,
    session_id: &str,
) -> Result<Option<String>> {
    if session_id.trim().is_empty() {
        return Ok(None);
    }
    let mut tx = pool.begin().await?;
    let res = latest_active_plan_json_conn(&mut tx, session_id).await?;
    tx.commit().await?;
    Ok(res)
}

fn is_in_progress_status(status: &str) -> bool {
    matches!(status, "in_progress" | "in-progress" | "active")
}

fn is_pending_status(status: &str) -> bool {
    status.is_empty() || status == "pending"
}

/// Reconciles lingering non-terminal steps in a persisted plan JSON snapshot once a turn ends.
///
/// - On `cancelled` / `canceled` / `error`: marks lingering `in_progress` and `pending` steps as
///   `"cancelled"` so aborted checklists never remain stuck open.
/// - On normal turn completion (`end_turn` / `completed`): if all remaining non-terminal steps are
///   `in_progress` (zero `pending` steps left—the agent finished its final step without emitting a
///   closing `update_steps`), marks them `"completed"`.
#[must_use]
pub fn finalize_plan_json(raw_json: &str, stop_reason: &str) -> Option<String> {
    let mut val: Value = serde_json::from_str(raw_json).ok()?;
    let obj = val.as_object_mut()?;
    let key = PLAN_ARRAY_KEYS
        .iter()
        .copied()
        .find(|k| obj.get(*k).is_some_and(Value::is_array))?;
    let steps = obj.get_mut(key)?.as_array_mut()?;
    if steps.is_empty() {
        return None;
    }

    let is_cancelled = stop_reason.eq_ignore_ascii_case("cancelled")
        || stop_reason.eq_ignore_ascii_case("canceled")
        || stop_reason.eq_ignore_ascii_case("error");

    let mut changed = false;
    if is_cancelled {
        for step in steps.iter_mut() {
            let Some(map) = step.as_object_mut() else {
                continue;
            };
            let st = map
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            if is_in_progress_status(&st) || is_pending_status(&st) {
                map.insert("status".to_owned(), Value::String("cancelled".to_owned()));
                changed = true;
            }
        }
    } else {
        let has_pending = steps.iter().any(|step| {
            step.as_object().is_some_and(|map| {
                let st = map
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_ascii_lowercase();
                is_pending_status(&st)
            })
        });
        if !has_pending {
            for step in steps.iter_mut() {
                let Some(map) = step.as_object_mut() else {
                    continue;
                };
                let st = map
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if is_in_progress_status(&st) {
                    map.insert("status".to_owned(), Value::String("completed".to_owned()));
                    changed = true;
                }
            }
        }
    }

    if changed {
        serde_json::to_string(&val).ok()
    } else {
        None
    }
}

/// Updates the persisted `plan:latest` snapshot in SQLite when a turn completes or is cancelled.
pub async fn finalize_plan_event(
    pool: &SqlitePool,
    session_id: &str,
    stop_reason: &str,
) -> Result<()> {
    let Some(raw) = latest_active_plan_json(pool, session_id).await? else {
        return Ok(());
    };
    let Some(updated) = finalize_plan_json(&raw, stop_reason) else {
        return Ok(());
    };
    let now = now_epoch_secs();
    sqlx::query(
        "UPDATE session_events
         SET raw_json = ?, updated_at = ?
         WHERE session_id = ? AND kind = 'plan' AND raw_json = ?",
    )
    .bind(updated)
    .bind(now)
    .bind(session_id.trim())
    .bind(&raw)
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::ServerDb;

    #[test]
    fn validates_plan_payload_and_finalizes_steps() {
        let valid: Value = serde_json::json!({
            "steps": [
                {"title": "Step 1", "status": "done"},
                {"title": "Step 2", "status": "in_progress"}
            ]
        });
        assert!(is_plan_payload(valid.as_object().unwrap()));

        let non_plan: Value = serde_json::json!({ "plan": "just a string" });
        assert!(!is_plan_payload(non_plan.as_object().unwrap()));

        let completed = finalize_plan_json(&valid.to_string(), "end_turn").unwrap();
        assert!(completed.contains("\"completed\""));

        let mid_plan: Value = serde_json::json!({
            "steps": [
                {"title": "Step 1", "status": "done"},
                {"title": "Step 2", "status": "in_progress"},
                {"title": "Step 3", "status": "pending"}
            ]
        });
        // Do not fabricate completion when pending steps still remain on normal turn end.
        assert!(finalize_plan_json(&mid_plan.to_string(), "end_turn").is_none());

        // On cancellation, both in_progress and pending steps become cancelled.
        let cancelled = finalize_plan_json(&mid_plan.to_string(), "cancelled").unwrap();
        assert!(!cancelled.contains("\"in_progress\""));
        assert!(!cancelled.contains("\"pending\""));
        assert!(cancelled.contains("\"cancelled\""));
    }

    #[tokio::test]
    async fn clears_and_filters_stale_plans_across_turns() {
        let dir = std::env::temp_dir().join(format!(
            "redstart-plan-test-{}",
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let db = ServerDb::open(&dir.join("state.db")).await.unwrap();
        let plan_json = r#"{"steps":[{"title":"Build","status":"in_progress"}]}"#;
        db.upsert_plan_event("s1", plan_json).await.unwrap();
        assert!(
            latest_active_plan_json(db.pool(), "s1")
                .await
                .unwrap()
                .is_some()
        );

        // Simulate a newer user turn created after the plan's updated_at.
        sqlx::query(
            "UPDATE session_events SET updated_at = 100 WHERE session_id = 's1' AND kind = 'plan'",
        )
        .execute(db.pool())
        .await
        .unwrap();
        db.append_session_message("s1", "user", "", "Next unrelated question", true)
            .await
            .unwrap();
        assert!(
            latest_active_plan_json(db.pool(), "s1")
                .await
                .unwrap()
                .is_none()
        );

        // New plan after the user turn is visible and finalizes cleanly.
        db.upsert_plan_event("s1", plan_json).await.unwrap();
        finalize_plan_event(db.pool(), "s1", "end_turn")
            .await
            .unwrap();
        let active = latest_active_plan_json(db.pool(), "s1")
            .await
            .unwrap()
            .unwrap();
        assert!(active.contains("\"completed\""));

        clear_plan_event(db.pool(), "s1").await.unwrap();
        assert!(
            latest_active_plan_json(db.pool(), "s1")
                .await
                .unwrap()
                .is_none()
        );

        // Same-second turn regression (S9): plan inserted in the same second before a new user
        // turn MUST be hidden by row-id ordering even when timestamps are equal.
        db.upsert_plan_event("s2", plan_json).await.unwrap();
        db.append_session_message("s2", "user", "", "Same-second follow-up", true)
            .await
            .unwrap();
        assert!(
            latest_active_plan_json(db.pool(), "s2")
                .await
                .unwrap()
                .is_none()
        );
        db.upsert_plan_event("s2", plan_json).await.unwrap();
        assert!(
            latest_active_plan_json(db.pool(), "s2")
                .await
                .unwrap()
                .is_some()
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
