use std::path::Path;
use std::time::Instant;

use futures_util::future::join_all;
use serde_json::{Value, json};

use crate::host_identity::current_host_identity;
use crate::mcp::{McpContext, truncate_mcp_text};
use crate::mcp_delegate::{acquire_sync_delegate_permit, handle_council_delegate_prompt};
use crate::mcp_fleet::{forward_tool_to_host_name, is_local_host_target};
use crate::run_dag::{DagChildLaunchSpec, DagFanoutRequest, fanout_durable_dag};
use crate::run_types::{
    DagJoinPolicy, MAX_DAG_AGENT_ID_BYTES, MAX_DAG_BLACKBOARD_KEY_BYTES, MAX_DAG_ROLE_BYTES,
    sanitize_dag_label,
};
use crate::run_waits_mcp::resolve_target_running_run;

pub use crate::mcp_blackboard::{
    BlackboardEntry, handle_shared_blackboard, migrate_blackboard_table,
};

const MAX_COUNCIL_MEMBERS: usize = 6;
const DEFAULT_COUNCIL_LIMIT: usize = 4;

#[derive(Debug, Clone)]
struct CouncilMemberSpec {
    agent_id: String,
    host: Option<String>,
    role: Option<String>,
}

/// MCP handler for `ask_council` (parallel multi-agent review fan-out across local and/or remote hosts).
pub async fn handle_ask_council(
    args: &Value,
    cwd: &Path,
    ctx: &McpContext<'_>,
) -> Result<String, String> {
    let prompt = args
        .get("prompt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required `prompt` argument".to_owned())?;
    let system_context = args
        .get("system_context")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let timeout_secs = args
        .get("timeout_secs")
        .and_then(Value::as_u64)
        .unwrap_or(120)
        .clamp(10, 300);

    let members = resolve_council_members(args, ctx)?;
    if members.is_empty() {
        return Err(
            "no council members available (configure ACP agents or pass `members`)".to_owned(),
        );
    }

    if args
        .get("durable")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return execute_durable_council(args, prompt, system_context, members, cwd, ctx).await;
    }

    let has_local = members
        .iter()
        .any(|member| member.host.as_deref().is_none_or(is_local_host_target));
    let _council_sync_permit = if has_local {
        Some(acquire_sync_delegate_permit()?)
    } else {
        None
    };

    let started = Instant::now();
    let local_name = current_host_identity().host_name;
    let futs = members.into_iter().map(|member| {
        let local_name = local_name.clone();
        async move {
            let member_started = Instant::now();
            let member_prompt = build_member_prompt(prompt, system_context, member.role.as_deref());
            let title = match member.role.as_deref() {
                Some(role) => truncate_mcp_text(&format!("Council ({role}): {prompt}"), 120),
                None => truncate_mcp_text(&format!("Council: {prompt}"), 120),
            };
            let delegate_args = json!({
                "agent_id": member.agent_id,
                "prompt": member_prompt,
                "title": title,
                "wait": true,
                "timeout_secs": timeout_secs
            });
            let is_remote = member
                .host
                .as_deref()
                .is_some_and(|h| !is_local_host_target(h));
            let res = if let Some(remote_host) = member.host.as_deref().filter(|_| is_remote) {
                forward_tool_to_host_name(remote_host, "delegate_prompt", &delegate_args, ctx).await
            } else {
                handle_council_delegate_prompt(&delegate_args, cwd, ctx).await
            };
            let elapsed_ms =
                u64::try_from(member_started.elapsed().as_millis()).unwrap_or(u64::MAX);
            let host_label = member.host.as_deref().unwrap_or(&local_name);
            format_council_member_result(
                &member.agent_id,
                host_label,
                member.role.as_deref(),
                elapsed_ms,
                res,
            )
        }
    });

    let responses = join_all(futs).await;
    let succeeded = responses
        .iter()
        .filter(|r| r.get("status").and_then(Value::as_str) == Some("ok"))
        .count();
    let failed = responses.len().saturating_sub(succeeded);
    let total_elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    serde_json::to_string_pretty(&json!({
        "count": responses.len(),
        "succeeded": succeeded,
        "failed": failed,
        "elapsed_ms": total_elapsed_ms,
        "responses": responses
    }))
    .map_err(|e| e.to_string())
}

async fn execute_durable_council(
    args: &Value,
    prompt: &str,
    system_context: Option<&str>,
    members: Vec<CouncilMemberSpec>,
    cwd: &Path,
    ctx: &McpContext<'_>,
) -> Result<String, String> {
    let waits = ctx
        .waits
        .ok_or_else(|| "durable run coordinator unavailable for durable ask_council".to_owned())?;
    let db = ctx
        .db
        .ok_or_else(|| "database unavailable for durable ask_council".to_owned())?;
    let parent_run = resolve_target_running_run(args, cwd, ctx).await?;
    let isolate_worktree = args
        .get("isolate_worktree")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let quorum_count = args
        .get("quorum")
        .and_then(Value::as_u64)
        .and_then(|v| usize::try_from(v).ok());
    let join_policy = if quorum_count.is_some() {
        DagJoinPolicy::Quorum
    } else {
        DagJoinPolicy::All
    };
    let blackboard_prefix = args
        .get("blackboard_prefix")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let children: Vec<DagChildLaunchSpec> = members
        .into_iter()
        .enumerate()
        .map(|(idx, member)| {
            let member_prompt = build_member_prompt(prompt, system_context, member.role.as_deref());
            let title = match member.role.as_deref() {
                Some(role) => truncate_mcp_text(&format!("Council ({role}): {prompt}"), 120),
                None => truncate_mcp_text(&format!("Council: {prompt}"), 120),
            };
            let blackboard_key = blackboard_prefix.as_deref().map(|prefix| {
                let tag = member.role.as_deref().unwrap_or(&member.agent_id);
                sanitize_dag_label(
                    &format!("{prefix}/{tag}-{}", idx + 1),
                    MAX_DAG_BLACKBOARD_KEY_BYTES,
                )
            });
            DagChildLaunchSpec {
                agent_id: member.agent_id,
                host: member.host,
                role: member.role,
                prompt: member_prompt,
                title: Some(title),
                cwd: None,
                isolate_worktree,
                branch: None,
                base_ref: None,
                blackboard_key,
            }
        })
        .collect();

    fanout_durable_dag(
        waits,
        db,
        ctx.mesh,
        &parent_run,
        DagFanoutRequest {
            join_policy,
            quorum_count,
            blackboard_prefix,
            cwd: cwd.to_path_buf(),
            fleet_hop: ctx.fleet_hop,
            children,
        },
    )
    .await
}

fn build_member_prompt(prompt: &str, system_context: Option<&str>, role: Option<&str>) -> String {
    let mut parts = Vec::new();
    if let Some(role_label) = role {
        parts.push(format!("[Council Role: {role_label}]"));
    }
    if let Some(sys) = system_context {
        parts.push(sys.to_owned());
    }
    parts.push(prompt.to_owned());
    parts.join("\n\n")
}

fn format_council_member_result(
    agent_id: &str,
    host: &str,
    role: Option<&str>,
    elapsed_ms: u64,
    res: Result<String, String>,
) -> Value {
    match res {
        Ok(raw_json) => {
            let parsed = serde_json::from_str::<Value>(&raw_json).ok();
            let session_id = parsed
                .as_ref()
                .and_then(|v| v.get("session_id"))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            let reply = parsed
                .as_ref()
                .and_then(|v| v.get("reply"))
                .and_then(Value::as_str)
                .map_or(raw_json, ToOwned::to_owned);
            json!({
                "agent_id": agent_id,
                "host": host,
                "role": role,
                "session_id": session_id,
                "status": "ok",
                "reply": reply,
                "elapsed_ms": elapsed_ms
            })
        }
        Err(err) => json!({
            "agent_id": agent_id,
            "host": host,
            "role": role,
            "status": "error",
            "error": err,
            "elapsed_ms": elapsed_ms
        }),
    }
}

fn resolve_council_members(
    args: &Value,
    ctx: &McpContext<'_>,
) -> Result<Vec<CouncilMemberSpec>, String> {
    if let Some(raw_arr) = args.get("members").and_then(Value::as_array) {
        if raw_arr.is_empty() {
            return Err("`members` array cannot be empty".to_owned());
        }
        if raw_arr.len() > MAX_COUNCIL_MEMBERS {
            return Err(format!(
                "council supports at most {MAX_COUNCIL_MEMBERS} members per call"
            ));
        }
        let mut specs = Vec::with_capacity(raw_arr.len());
        for item in raw_arr {
            if let Some(aid) = item
                .as_str()
                .map(|s| sanitize_dag_label(s, MAX_DAG_AGENT_ID_BYTES))
                .filter(|s| !s.is_empty())
            {
                specs.push(CouncilMemberSpec {
                    agent_id: aid,
                    host: None,
                    role: None,
                });
            } else if let Some(obj) = item.as_object() {
                let agent_id = obj
                    .get("agent_id")
                    .and_then(Value::as_str)
                    .map(|s| sanitize_dag_label(s, MAX_DAG_AGENT_ID_BYTES))
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        "each council member object must include `agent_id`".to_owned()
                    })?;
                let host = obj
                    .get("host")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned);
                let role = obj
                    .get("role")
                    .and_then(Value::as_str)
                    .map(|s| sanitize_dag_label(s, MAX_DAG_ROLE_BYTES))
                    .filter(|s| !s.is_empty());
                specs.push(CouncilMemberSpec {
                    agent_id,
                    host,
                    role,
                });
            } else {
                return Err(
                    "council `members` items must be agent ID strings or { agent_id, host?, role? } objects"
                        .to_owned(),
                );
            }
        }
        return Ok(specs);
    }

    let registry = ctx
        .registry
        .ok_or_else(|| "agent registry unavailable for ask_council".to_owned())?;
    let available: Vec<CouncilMemberSpec> = registry
        .list_agents()
        .agents
        .into_iter()
        .take(DEFAULT_COUNCIL_LIMIT)
        .map(|a| CouncilMemberSpec {
            agent_id: a.id,
            host: None,
            role: None,
        })
        .collect();
    Ok(available)
}
