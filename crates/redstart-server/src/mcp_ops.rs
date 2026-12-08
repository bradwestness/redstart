use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{broadcast, oneshot};

use crate::fleet_store::now_epoch_secs;
use crate::host_identity::current_host_identity;
use crate::mcp::McpContext;

const MAX_PENDING_OPS: usize = 32;
const MAX_OP_TIMEOUT: Duration = Duration::from_hours(24);
const VALID_INPUT_KINDS: &[&str] = &["confirm", "text", "photo", "document_scan"];

/// Client-visible descriptor for an awaiting phone-input prompt or homelab-op approval.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingHumanOpPublic {
    pub id: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_kind: Option<String>,
    pub title: String,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub op: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_preview: Option<String>,
    pub host_name: String,
    pub created_at: i64,
    pub expires_at: i64,
}

/// Authenticated user response posted to `POST /api/fleet/ops/{id}/respond`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HumanOpResponse {
    pub approved: bool,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub selected_option: Option<String>,
    #[serde(default)]
    pub attachment_path: Option<String>,
    #[serde(default)]
    pub mime_type: Option<String>,
}

struct PendingHumanOpEntry {
    public: PendingHumanOpPublic,
    responder: oneshot::Sender<HumanOpResponse>,
    deadline: Instant,
}

/// Thread-safe, bounded registry of in-flight phone input & homelab approval requests.
#[derive(Clone, Default)]
pub struct PendingHumanOpsStore {
    inner: Arc<Mutex<HashMap<String, PendingHumanOpEntry>>>,
}

/// RAII guard that removes a pending prompt and broadcasts `human_op_resolved` if the waiting
/// future is dropped, evicted, or times out before the user responds.
pub(crate) struct PendingOpGuard<'a> {
    store: &'a PendingHumanOpsStore,
    phone_action_tx: &'a broadcast::Sender<String>,
    id: String,
    disarmed: bool,
}

impl<'a> PendingOpGuard<'a> {
    pub(crate) fn new(
        store: &'a PendingHumanOpsStore,
        phone_action_tx: &'a broadcast::Sender<String>,
        id: String,
    ) -> Self {
        Self {
            store,
            phone_action_tx,
            id,
            disarmed: false,
        }
    }

    pub(crate) fn disarm(&mut self) {
        self.disarmed = true;
    }
}

impl Drop for PendingOpGuard<'_> {
    fn drop(&mut self) {
        if !self.disarmed {
            let _ = self.store.cancel(&self.id);
            broadcast_op_resolved_tx(self.phone_action_tx, &self.id);
        }
    }
}

impl PendingHumanOpsStore {
    fn prune_expired(entries: &mut HashMap<String, PendingHumanOpEntry>, now: Instant) {
        entries.retain(|_, entry| entry.deadline > now && !entry.responder.is_closed());
    }

    /// Registers a pending human interaction using `expires_at` relative to the current epoch.
    pub fn register(
        &self,
        public: PendingHumanOpPublic,
    ) -> Result<(PendingHumanOpPublic, oneshot::Receiver<HumanOpResponse>), String> {
        let remaining_secs =
            u64::try_from(public.expires_at.saturating_sub(now_epoch_secs())).unwrap_or(0);
        self.register_with_timeout(public, Duration::from_secs(remaining_secs))
    }

    /// Registers a pending human interaction with an explicit monotonic timeout deadline.
    pub fn register_with_timeout(
        &self,
        mut public: PendingHumanOpPublic,
        timeout: Duration,
    ) -> Result<(PendingHumanOpPublic, oneshot::Receiver<HumanOpResponse>), String> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| "pending ops lock poisoned".to_owned())?;
        let now = Instant::now();
        Self::prune_expired(&mut guard, now);
        if guard.len() >= MAX_PENDING_OPS {
            return Err(format!(
                "too many concurrent pending human prompts (limit {MAX_PENDING_OPS})"
            ));
        }
        let id = generate_op_id();
        public.id.clone_from(&id);
        let deadline = now.checked_add(timeout.min(MAX_OP_TIMEOUT)).unwrap_or(now);
        let (tx, rx) = oneshot::channel();
        guard.insert(
            id,
            PendingHumanOpEntry {
                public: public.clone(),
                responder: tx,
                deadline,
            },
        );
        Ok((public, rx))
    }

    /// Lists all active (non-expired) pending prompts ordered oldest-first.
    #[must_use]
    pub fn list_pending(&self) -> Vec<PendingHumanOpPublic> {
        let Ok(mut guard) = self.inner.lock() else {
            return Vec::new();
        };
        Self::prune_expired(&mut guard, Instant::now());
        let mut out: Vec<PendingHumanOpPublic> = guard.values().map(|e| e.public.clone()).collect();
        out.sort_by_key(|e| e.created_at);
        out
    }

    /// Resolves a pending prompt by ID, delivering `response` to the waiting MCP call.
    pub fn resolve(
        &self,
        id: &str,
        response: HumanOpResponse,
    ) -> Result<PendingHumanOpPublic, String> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| "pending ops lock poisoned".to_owned())?;
        Self::prune_expired(&mut guard, Instant::now());
        let entry = guard
            .remove(id)
            .ok_or_else(|| format!("no active pending prompt with id `{id}`"))?;
        let public = entry.public;
        let _ = entry.responder.send(response);
        Ok(public)
    }

    /// Removes a pending prompt without resolving (used on timeout or cancellation).
    /// Returns `true` if an active entry was removed.
    #[must_use]
    pub fn cancel(&self, id: &str) -> bool {
        self.inner
            .lock()
            .is_ok_and(|mut guard| guard.remove(id).is_some())
    }
}

/// Sanitizes an incoming `HumanOpResponse` from HTTP clients.
pub fn sanitize_human_op_response(mut resp: HumanOpResponse) -> Result<HumanOpResponse, String> {
    if let Some(text) = resp.text.as_mut() {
        let trimmed = text.trim();
        if trimmed.len() > 8192 {
            return Err("response `text` exceeds 8192 bytes".to_owned());
        }
        *text = trimmed.to_owned();
    }
    if let Some(opt) = resp.selected_option.as_mut() {
        *opt = opt.trim().chars().take(128).collect();
    }
    if let Some(path) = resp.attachment_path.as_mut() {
        let trimmed = path.trim();
        if trimmed.len() > 512 || trimmed.chars().any(char::is_control) {
            return Err("invalid `attachment_path`".to_owned());
        }
        *path = trimmed.to_owned();
    }
    if let Some(mime) = resp.mime_type.as_mut() {
        let trimmed = mime.trim();
        if trimmed.len() > 128 || trimmed.chars().any(char::is_control) {
            return Err("invalid `mime_type`".to_owned());
        }
        *mime = trimmed.to_owned();
    }
    Ok(resp)
}

struct ParsedPhoneInput {
    input_kind: String,
    title: String,
    prompt: String,
    options: Vec<String>,
    timeout_secs: u64,
}

fn parse_phone_input_args(args: &Value) -> Result<ParsedPhoneInput, String> {
    let input_kind = args
        .get("kind")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required `kind` argument".to_owned())?;
    if !VALID_INPUT_KINDS.contains(&input_kind) {
        return Err(format!(
            "invalid kind `{input_kind}` (expected one of: {})",
            VALID_INPUT_KINDS.join(", ")
        ));
    }
    let prompt: String = args
        .get("prompt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required `prompt` argument".to_owned())?
        .chars()
        .take(1000)
        .collect();
    let default_title = match input_kind {
        "photo" => "Take Photo for Agent",
        "document_scan" => "Scan Document for Agent",
        "text" => "Input Requested by Agent",
        _ => "Confirmation Requested",
    };
    let title: String = args
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_title)
        .chars()
        .take(120)
        .collect();
    let options: Vec<String> = args
        .get("options")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .take(6)
                .map(|s| s.chars().take(80).collect())
                .collect()
        });
    let timeout_secs = args
        .get("timeout_secs")
        .and_then(Value::as_u64)
        .unwrap_or(120)
        .clamp(1, 300);
    Ok(ParsedPhoneInput {
        input_kind: input_kind.to_owned(),
        title,
        prompt,
        options,
        timeout_secs,
    })
}

/// MCP handler for `request_phone_input`.
pub async fn handle_request_phone_input(
    args: &Value,
    ctx: &McpContext<'_>,
) -> Result<String, String> {
    let store = ctx
        .pending_ops
        .ok_or_else(|| "pending human ops store unavailable".to_owned())?;
    let parsed = parse_phone_input_args(args)?;
    let timeout = Duration::from_secs(parsed.timeout_secs);
    let now = now_epoch_secs();
    let expires_at = now.saturating_add(i64::try_from(parsed.timeout_secs).unwrap_or(120));
    let draft = PendingHumanOpPublic {
        id: String::new(),
        kind: "phone_input".to_owned(),
        input_kind: Some(parsed.input_kind.clone()),
        title: parsed.title,
        prompt: parsed.prompt,
        options: parsed.options,
        op: None,
        target: None,
        scope: None,
        reason: None,
        command_preview: None,
        host_name: current_host_identity().host_name,
        created_at: now,
        expires_at,
    };
    let (public, rx) = store.register_with_timeout(draft, timeout)?;
    let mut guard = PendingOpGuard::new(store, ctx.phone_action_tx, public.id.clone());
    broadcast_phone_op(ctx, "request_phone_input", &public);

    let result = if let Ok(Ok(resp)) = tokio::time::timeout(timeout, rx).await {
        guard.disarm();
        broadcast_op_resolved(ctx, &public.id);
        json!({
            "id": public.id,
            "kind": parsed.input_kind,
            "status": if resp.approved { "responded" } else { "declined" },
            "approved": resp.approved,
            "text": resp.text,
            "selected_option": resp.selected_option,
            "attachment_path": resp.attachment_path,
            "mime_type": resp.mime_type
        })
    } else {
        drop(guard);
        json!({
            "id": public.id,
            "kind": parsed.input_kind,
            "status": "timed_out",
            "approved": false
        })
    };
    serde_json::to_string_pretty(&result).map_err(|e| e.to_string())
}

pub(crate) fn broadcast_phone_op(
    ctx: &McpContext<'_>,
    action: &str,
    public: &PendingHumanOpPublic,
) {
    let mut params = serde_json::to_value(public).unwrap_or_else(|_| json!({}));
    if let Some(obj) = params.as_object_mut() {
        obj.insert("action".to_owned(), json!(action));
    }
    let frame = json!({
        "jsonrpc": "2.0",
        "method": "redstart/phone_action",
        "params": params
    });
    let _ = ctx.phone_action_tx.send(frame.to_string());
}

pub(crate) fn broadcast_op_resolved(ctx: &McpContext<'_>, id: &str) {
    broadcast_op_resolved_tx(ctx.phone_action_tx, id);
}

pub(crate) fn broadcast_op_resolved_tx(phone_action_tx: &broadcast::Sender<String>, id: &str) {
    let frame = json!({
        "jsonrpc": "2.0",
        "method": "redstart/phone_action",
        "params": {
            "action": "human_op_resolved",
            "id": id
        }
    });
    let _ = phone_action_tx.send(frame.to_string());
}

fn generate_op_id() -> String {
    let mut bytes = [0u8; 8];
    let _ = getrandom::fill(&mut bytes);
    let mut out = String::with_capacity(19);
    out.push_str("op-");
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_op(created_at: i64, expires_at: i64) -> PendingHumanOpPublic {
        PendingHumanOpPublic {
            id: String::new(),
            kind: "phone_input".to_owned(),
            input_kind: Some("confirm".to_owned()),
            title: "Confirm".to_owned(),
            prompt: "Proceed?".to_owned(),
            options: Vec::new(),
            op: None,
            target: None,
            scope: None,
            reason: None,
            command_preview: None,
            host_name: "test-host".to_owned(),
            created_at,
            expires_at,
        }
    }

    #[test]
    fn pending_op_guard_broadcasts_resolved_when_dropped_early() {
        let store = PendingHumanOpsStore::default();
        let (tx, mut rx) = broadcast::channel(8);
        let now = now_epoch_secs();
        let (public, _op_rx) = store
            .register_with_timeout(sample_op(now, now + 60), Duration::from_secs(60))
            .expect("register");
        let id = public.id.clone();

        {
            let _guard = PendingOpGuard::new(&store, &tx, id.clone());
            assert_eq!(store.list_pending().len(), 1);
        }

        assert!(store.list_pending().is_empty());
        let frame_raw = rx
            .try_recv()
            .expect("early drop must broadcast human_op_resolved");
        let frame: Value = serde_json::from_str(&frame_raw).expect("valid json");
        assert_eq!(frame["params"]["action"], "human_op_resolved");
        assert_eq!(frame["params"]["id"], id);
    }

    #[test]
    fn monotonic_timeout_prevents_early_prune_and_guard_broadcasts_even_after_eviction() {
        let store = PendingHumanOpsStore::default();
        let (tx, mut rx) = broadcast::channel(8);
        let now = now_epoch_secs();

        // Even if wall-clock expires_at equals `now` (e.g. truncated epoch second), a live
        // monotonic timeout must NOT be pruned early by list_pending().
        let (live, _live_rx) = store
            .register_with_timeout(sample_op(now, now), Duration::from_secs(10))
            .expect("register live");
        assert!(
            store.list_pending().iter().any(|o| o.id == live.id),
            "monotonic deadline must protect active op from wall-clock truncation"
        );
        {
            let mut disarmed_guard = PendingOpGuard::new(&store, &tx, live.id.clone());
            disarmed_guard.disarm();
        }
        assert!(
            rx.try_recv().is_err(),
            "disarmed guard must not broadcast duplicate human_op_resolved"
        );
        assert!(store.cancel(&live.id));

        // If an op has already been evicted by list_pending() before PendingOpGuard drops,
        // dropping the armed guard must STILL broadcast human_op_resolved so modals close.
        let (expired, _expired_rx) = store
            .register_with_timeout(sample_op(now, now), Duration::ZERO)
            .expect("register expired");
        let expired_id = expired.id.clone();
        {
            let _guard = PendingOpGuard::new(&store, &tx, expired_id.clone());
            assert!(
                store.list_pending().is_empty(),
                "zero-timeout op should be pruned by list_pending"
            );
        }
        let frame_raw = rx
            .try_recv()
            .expect("guard drop must broadcast human_op_resolved even when store evicted entry");
        let frame: Value = serde_json::from_str(&frame_raw).expect("valid json");
        assert_eq!(frame["params"]["action"], "human_op_resolved");
        assert_eq!(frame["params"]["id"], expired_id);
    }
}
