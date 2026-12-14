//! Shared typed REST API client and parsers for the `/api/queue` follow-up prompt queue.

use std::time::Duration;

use reqwest::header::{ACCEPT, AUTHORIZATION};
use serde_json::{Value, json};

use super::session_extras_models::{
    CoreEnqueuePromptRequest, CoreQueuedFollowUp, CoreTakeQueuedPromptOutcome,
    CoreTakenQueuedImage, CoreTakenQueuedPrompt,
};
use crate::http_client::{
    MAX_QUEUE_RESPONSE_BYTES, block_on_http, candidate_http_endpoints, core_http_get_json,
    delete_discard_body, encode_path_segment, percent_encode, post_json_with_cap,
    read_response_bounded_pub, shared_http_client,
};
use crate::types::PromptResourceAttachment;
use crate::workspace_api_parse::{opt_i32, opt_non_blank, opt_str_or};

const QUEUE_READ_TIMEOUT_MS: u64 = 10_000;
const MAX_QUEUE_ITEMS: usize = 256;
const MAX_QUEUE_BLOCKS: usize = 256;

fn opt_trimmed(val: &Value, key: &str) -> Option<String> {
    val.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

/// Builds the ACP `blocks` JSON array string for a queued follow-up prompt.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_build_queue_prompt_blocks_json(req: CoreEnqueuePromptRequest) -> String {
    Value::Array(build_prompt_blocks(&req)).to_string()
}

fn build_prompt_blocks(req: &CoreEnqueuePromptRequest) -> Vec<Value> {
    let mut blocks = Vec::new();
    for img in &req.images {
        blocks.push(json!({
            "type": "image",
            "mimeType": img.mime_type,
            "data": img.data_base64,
        }));
    }
    if let Some(clip) = &req.audio_clip {
        blocks.push(json!({
            "type": "audio",
            "mimeType": clip.mime_type,
            "data": clip.data_base64,
        }));
    }
    for res in &req.resources {
        if let Some(text) = &res.text {
            let mut inner = json!({ "uri": res.uri, "text": text });
            if let Some(mime) = &res.mime_type
                && let Some(obj) = inner.as_object_mut()
            {
                obj.insert("mimeType".to_owned(), Value::String(mime.clone()));
            }
            blocks.push(json!({ "type": "resource", "resource": inner }));
        } else {
            let mut item = json!({
                "type": "resource_link",
                "uri": res.uri,
                "name": res.name.as_deref().unwrap_or(&res.uri),
            });
            if let Some(mime) = &res.mime_type
                && let Some(obj) = item.as_object_mut()
            {
                obj.insert("mimeType".to_owned(), Value::String(mime.clone()));
            }
            blocks.push(item);
        }
    }
    if !req.text.trim().is_empty() {
        blocks.push(json!({ "type": "text", "text": req.text }));
    }
    blocks
}

/// Fetches queued follow-up prompts for `session_id` via `GET /api/queue`.
#[uniffi::export]
#[must_use]
pub fn core_fetch_prompt_queue(
    ws_url: &str,
    token: Option<String>,
    session_id: &str,
) -> Option<Vec<CoreQueuedFollowUp>> {
    let qs = format!("session_id={}", percent_encode(session_id));
    let raw = core_http_get_json(ws_url, token, "/api/queue", &qs, QUEUE_READ_TIMEOUT_MS)?;
    let arr: Vec<Value> = serde_json::from_str(&raw).ok()?;
    Some(
        arr.iter()
            .take(MAX_QUEUE_ITEMS)
            .filter_map(|o| {
                let id = opt_non_blank(o, "id")?;
                Some(CoreQueuedFollowUp {
                    id,
                    text: opt_str_or(o, "text", ""),
                    display_label: opt_str_or(o, "display_label", ""),
                    attachment_count: opt_i32(o, "attachment_count", 0),
                })
            })
            .collect(),
    )
}

/// Enqueues a follow-up prompt via `POST /api/queue`, returning the created queue ID (or empty
/// string if 2xx lacked an ID) or `None` on failure.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_enqueue_prompt(
    ws_url: &str,
    token: Option<String>,
    req: CoreEnqueuePromptRequest,
) -> Option<String> {
    let blocks = build_prompt_blocks(&req);
    let attach_count =
        req.images.len() + req.resources.len() + usize::from(req.audio_clip.is_some());
    let payload = json!({
        "session_id": req.session_id,
        "agent_id": req.agent_id.as_deref().unwrap_or(""),
        "cwd": req.cwd,
        "text": req.text,
        "blocks": blocks,
        "attachment_count": attach_count,
    });
    let raw = post_json_with_cap(
        ws_url,
        token.as_deref(),
        "/api/queue",
        &payload.to_string(),
        QUEUE_READ_TIMEOUT_MS,
        MAX_QUEUE_RESPONSE_BYTES,
    )?;
    Some(
        serde_json::from_str::<Value>(&raw)
            .ok()
            .and_then(|v| opt_non_blank(&v, "id"))
            .unwrap_or_default(),
    )
}

/// Parses the JSON body returned by `DELETE /api/queue/{id}` into a [`CoreTakenQueuedPrompt`].
#[uniffi::export]
#[must_use]
pub fn core_parse_taken_queued_prompt(raw_json: &str) -> Option<CoreTakenQueuedPrompt> {
    let obj: Value = serde_json::from_str(raw_json).ok()?;
    if !obj.is_object() {
        return None;
    }
    let top_text = opt_str_or(&obj, "text", "");
    let blocks_arr: Option<Vec<Value>> = opt_non_blank(&obj, "blocks_json")
        .and_then(|raw| serde_json::from_str::<Vec<Value>>(&raw).ok())
        .or_else(|| obj.get("blocks").and_then(Value::as_array).cloned());
    let mut images = Vec::new();
    let mut resources = Vec::new();
    let mut fallback_texts = Vec::new();
    if let Some(blocks) = blocks_arr {
        for block in blocks.iter().take(MAX_QUEUE_BLOCKS) {
            match opt_trimmed(block, "type").as_deref() {
                Some("image") => {
                    let Some(data) = opt_non_blank(block, "data") else {
                        continue;
                    };
                    let mime_type =
                        opt_non_blank(block, "mimeType").unwrap_or_else(|| "image/jpeg".to_owned());
                    let label = format!("Image {}", images.len() + 1);
                    images.push(CoreTakenQueuedImage {
                        mime_type,
                        data_base64: data,
                        label,
                    });
                }
                Some("resource") => {
                    let Some(inner) = block.get("resource") else {
                        continue;
                    };
                    let Some(uri) = opt_non_blank(inner, "uri") else {
                        continue;
                    };
                    let text = inner
                        .get("text")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned);
                    resources.push(PromptResourceAttachment {
                        uri,
                        name: None,
                        mime_type: opt_non_blank(inner, "mimeType"),
                        text,
                    });
                }
                Some("resource_link") => {
                    let Some(uri) = opt_non_blank(block, "uri") else {
                        continue;
                    };
                    resources.push(PromptResourceAttachment {
                        uri,
                        name: opt_non_blank(block, "name"),
                        mime_type: opt_non_blank(block, "mimeType"),
                        text: None,
                    });
                }
                Some("text") => {
                    let txt = opt_str_or(block, "text", "");
                    if !txt.trim().is_empty() {
                        fallback_texts.push(txt);
                    }
                }
                _ => {}
            }
        }
    }
    let resolved_text = if top_text.trim().is_empty() {
        fallback_texts.join("\n")
    } else {
        top_text
    };
    Some(CoreTakenQueuedPrompt {
        text: resolved_text,
        images,
        resources,
    })
}

/// Removes a queued prompt via `DELETE /api/queue/{id}` and returns its editable payload,
/// distinguishing `404 Not Found` from auth/network failures.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_take_queued_prompt(
    ws_url: &str,
    token: Option<String>,
    id: &str,
) -> CoreTakeQueuedPromptOutcome {
    let Some(seg) = encode_path_segment(id) else {
        return CoreTakeQueuedPromptOutcome::Failed;
    };
    let endpoint = format!("/api/queue/{seg}");
    let candidates = candidate_http_endpoints(ws_url, &endpoint);
    if candidates.is_empty() {
        return CoreTakeQueuedPromptOutcome::Failed;
    }
    block_on_http(async {
        let mut saw_not_found = false;
        let mut saw_error = false;
        for full_url in candidates {
            let mut req = shared_http_client()
                .delete(&full_url)
                .timeout(Duration::from_millis(QUEUE_READ_TIMEOUT_MS))
                .header(ACCEPT, "application/json");
            if let Some(tok) = token.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                req = req.header(AUTHORIZATION, format!("Bearer {tok}"));
            }
            let Ok(resp) = req.send().await else {
                saw_error = true;
                continue;
            };
            match resp.status().as_u16() {
                200..=299 => {
                    let Some(bytes) =
                        read_response_bounded_pub(resp, MAX_QUEUE_RESPONSE_BYTES).await
                    else {
                        return CoreTakeQueuedPromptOutcome::Failed;
                    };
                    let Ok(body) = String::from_utf8(bytes) else {
                        return CoreTakeQueuedPromptOutcome::Failed;
                    };
                    return core_parse_taken_queued_prompt(&body)
                        .map_or(CoreTakeQueuedPromptOutcome::Failed, |prompt| {
                            CoreTakeQueuedPromptOutcome::Taken { prompt }
                        });
                }
                404 => saw_not_found = true,
                _ => return CoreTakeQueuedPromptOutcome::Failed,
            }
        }
        if saw_not_found && !saw_error {
            CoreTakeQueuedPromptOutcome::NotFound
        } else {
            CoreTakeQueuedPromptOutcome::Failed
        }
    })
}

/// Deletes a queued follow-up prompt via `DELETE /api/queue/{id}`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_delete_queued_prompt(ws_url: &str, token: Option<String>, id: &str) -> bool {
    let Some(seg) = encode_path_segment(id) else {
        return false;
    };
    let endpoint = format!("/api/queue/{seg}");
    delete_discard_body(ws_url, token.as_deref(), &endpoint, QUEUE_READ_TIMEOUT_MS)
}

/// Promotes a queued prompt to send immediately via `POST /api/queue/{id}/send-now`.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_send_queued_prompt_now(ws_url: &str, token: Option<String>, id: &str) -> bool {
    let Some(seg) = encode_path_segment(id) else {
        return false;
    };
    let endpoint = format!("/api/queue/{seg}/send-now");
    post_json_with_cap(
        ws_url,
        token.as_deref(),
        &endpoint,
        "{}",
        QUEUE_READ_TIMEOUT_MS,
        MAX_QUEUE_RESPONSE_BYTES,
    )
    .is_some()
}
