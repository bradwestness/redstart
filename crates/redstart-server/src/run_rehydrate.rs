//! Wake prompt synthesis and SQLite/plan/git-diff hibernation rehydration fallback
//! for ACP agents that do not support `session/load`.

use std::fmt::Write as _;
use std::path::Path;

use crate::db::{ServerDb, truncate_utf8_bytes};
use crate::plan_store::extract_plan_steps;
use crate::run_checkpoints::compute_checkpoint_diff_summary;
use crate::run_types::AgentRunRecord;
use crate::run_waits_types::{DurableWaitRecord, WaitKind, WaitStatus, WaitWakePayload};

const MAX_REHYDRATE_EVENTS: i64 = 20;
const MAX_EVENT_SNIPPET_BYTES: usize = 400;
const MAX_HANDOFF_EVENTS_BYTES: usize = 4096;

/// Builds the recovery prompt dispatched when an `interrupted` durable run resumes in place.
#[must_use]
pub(crate) fn build_resume_prompt(run: &AgentRunRecord) -> String {
    let mut out = String::from(
        "[Redstart Durable Run Recovery] The previous turn was interrupted before completion. Continue from the current workspace state.\n",
    );
    if let Some(ref tool) = run.last_tool_title {
        let _ = writeln!(out, "- Last tool step: {tool}");
    }
    if let Some(ref plan) = run.last_plan_step {
        let _ = writeln!(out, "- Last plan step: {plan}");
    }
    if let Some(ref diff) = run.diff_summary {
        let _ = writeln!(out, "- Working tree diff since turn start: {diff}");
    }
    out.push_str("\nOriginal request:\n");
    out.push_str(&run.prompt_text);
    out
}

/// Builds the wake prompt dispatched when a parked durable run resumes.
///
/// When `loaded_existing` is `true`, the ACP agent successfully rehydrated its native session
/// via `session/load`, so only the concise wake payload and resume hint are injected.
/// When `loaded_existing` is `false` (e.g., an agent without `loadSession` support), this
/// synthesizes a bounded handoff context from SQLite `session_events`, `plan_store`, and live
/// working-tree Git diff alongside the wake payload.
pub async fn build_wake_prompt(
    db: &ServerDb,
    run: &AgentRunRecord,
    previous_session_id: &str,
    wait: &DurableWaitRecord,
    loaded_existing: bool,
) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "[Redstart Durable Run Woke] Your parked run `{}` (wait `{}`) is resuming.",
        run.run_id, wait.wait_id
    );
    let _ = writeln!(
        out,
        "- Wait type: {} ({})",
        wait.kind.as_str(),
        wait.status.as_str()
    );
    if !wait.title.is_empty() {
        let _ = writeln!(out, "- Title: {}", wait.title);
    }
    if let Some(ref topic) = wait.topic {
        let _ = writeln!(out, "- Event topic: {topic}");
    }
    if !wait.prompt.is_empty() && wait.kind == WaitKind::Human {
        let _ = writeln!(out, "- Original question: {}", wait.prompt);
    }
    append_wake_payload_section(&mut out, wait);

    if let Some(ref hint) = wait.resume_hint {
        let _ = writeln!(out, "\nSaved continuation hint:\n{hint}");
    }

    if !loaded_existing {
        append_handoff_context(&mut out, db, run, previous_session_id).await;
    }

    out.push_str("\nContinue the task from the current workspace state.");
    out
}

fn append_wake_payload_section(out: &mut String, wait: &DurableWaitRecord) {
    if wait.status == WaitStatus::Expired {
        out.push_str("- Outcome: Timed out before a response or event arrived.\n");
        return;
    }
    let Some(raw) = wait.resolved_payload_json.as_deref() else {
        match wait.kind {
            WaitKind::Timer => out.push_str("- Outcome: Scheduled sleep duration elapsed.\n"),
            WaitKind::Event => out.push_str("- Outcome: Event triggered.\n"),
            WaitKind::Human => out.push_str("- Outcome: Human responded.\n"),
        }
        return;
    };
    if let Ok(parsed) = serde_json::from_str::<WaitWakePayload>(raw) {
        let _ = writeln!(out, "- Wake source: {}", parsed.source);
        if let Some(approved) = parsed.approved {
            let _ = writeln!(
                out,
                "- Human decision: {}",
                if approved { "APPROVED" } else { "DECLINED" }
            );
        }
        if let Some(ref opt) = parsed.selected_option {
            let _ = writeln!(out, "- Selected option: {opt}");
        }
        if let Some(ref text) = parsed.text {
            let _ = writeln!(out, "- Human reply: {text}");
        }
        if let Some(ref payload) = parsed.event_payload
            && !payload.is_null()
            && let Ok(pretty) = serde_json::to_string_pretty(payload)
        {
            let clipped = truncate_utf8_bytes(&pretty, 2048);
            let _ = writeln!(out, "- Event payload:\n```json\n{clipped}\n```");
        }
    } else {
        let clipped = truncate_utf8_bytes(raw, 2048);
        let _ = writeln!(out, "- Wake payload: {clipped}");
    }
}

pub(crate) async fn append_handoff_context(
    out: &mut String,
    db: &ServerDb,
    run: &AgentRunRecord,
    previous_session_id: &str,
) {
    out.push_str(
        "\n[Session Rehydration Handoff] The prior ACP session could not be loaded via `session/load`, so Redstart reconstructed recent context from SQLite and Git:\n",
    );
    let _ = writeln!(
        out,
        "- Original task prompt: {}",
        truncate_utf8_bytes(&run.prompt_text, 1024)
    );

    if let Ok(Some(plan_json)) = db.latest_plan_json(previous_session_id).await
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&plan_json)
    {
        let steps = extract_plan_steps(&val);
        if !steps.is_empty() {
            out.push_str("\nActive plan steps:\n");
            for step in steps.iter().take(12) {
                let _ = writeln!(out, "- [{}] {}", step.status, step.content);
            }
        }
    }

    if let Some(diff) =
        compute_checkpoint_diff_summary(Path::new(&run.cwd), run.pre_turn_checkpoint_ref.as_deref())
            .await
    {
        let _ = writeln!(out, "\nWorking tree diff since turn start: {diff}");
    }

    if let Ok(events) = db
        .list_session_events(previous_session_id, MAX_REHYDRATE_EVENTS)
        .await
        && !events.is_empty()
    {
        let mut budget = MAX_HANDOFF_EVENTS_BYTES;
        let mut kept_rev = Vec::new();
        for ev in events.iter().rev() {
            let label = match ev.kind.as_str() {
                "user" => "User",
                "agent" => "Assistant",
                "tool" => "Tool",
                _ => continue,
            };
            let snippet = if ev.kind == "tool" {
                ev.title.as_deref().unwrap_or(&ev.body)
            } else {
                ev.body.as_str()
            };
            let clean = crate::run_types::sanitize_run_summary(snippet, MAX_EVENT_SNIPPET_BYTES);
            if clean.is_empty() {
                continue;
            }
            let line = format!("- {label}: {clean}\n");
            if line.len() > budget {
                break;
            }
            budget -= line.len();
            kept_rev.push(line);
        }
        if !kept_rev.is_empty() {
            out.push_str("\nRecent session history (oldest to newest):\n");
            for line in kept_rev.into_iter().rev() {
                out.push_str(&line);
            }
        }
    }
}

/// Auto-resolves prior `interrupted` top-level durable runs for `session_id` once the user
/// continues the session with a newer turn, preventing stale reboot/crash banners from lingering.
/// Runs with pending `auto` recovery attempts (`attempt_count < MAX_AUTO_RECOVERY_ATTEMPTS`) and
/// DAG child runs (`parent_run_id IS NOT NULL`) are left untouched so automatic recovery and
/// parent DAG settlement are never interrupted by an async indexer event.
pub(crate) async fn supersede_interrupted_runs_for_session(
    db: &crate::db::ServerDb,
    phone_action_tx: &tokio::sync::broadcast::Sender<String>,
    session_id: &str,
    agent_id: Option<&str>,
) {
    let now = crate::db_attention::now_epoch_millis();
    let sql = "UPDATE agent_runs SET status = 'cancelled',
        interrupt_reason = 'Superseded by newer turn in session',
        updated_at = ?, completed_at = COALESCE(completed_at, ?)
        WHERE session_id = ?
          AND status = 'interrupted'
          AND parent_run_id IS NULL
          AND (recovery_policy != 'auto' OR attempt_count >= ?)";
    if let Ok(res) = sqlx::query(sql)
        .bind(now)
        .bind(now)
        .bind(session_id.trim())
        .bind(crate::run_store::MAX_AUTO_RECOVERY_ATTEMPTS)
        .execute(db.pool())
        .await
        && res.rows_affected() > 0
    {
        crate::indexer_state::broadcast_attention_changed(
            phone_action_tx,
            agent_id,
            Some(session_id),
        );
    }
}
