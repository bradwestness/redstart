use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Json, Response};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use serde_json::{Value, json};

use crate::auth::RequestAuth;
use crate::auth_types::CapabilitySet;
use crate::fleet_client::read_bounded_bytes;
use crate::mcp_hub_ledger::{
    InFlightLedgerGuard, LedgerClaimOutcome, claim_or_replay_tool_call,
    extract_tool_call_ledger_key, is_successful_mcp_tool_response, ledger_conflict_jsonrpc_body,
    rewrite_replayed_jsonrpc_id,
};
use crate::mcp_hub_mesh_proxy::{
    MAX_MCP_PROXY_HOPS, forward_remote_mcp_proxy, parse_mcp_proxy_hop,
    resolve_active_remote_mcp_target,
};
use crate::mcp_hub_oauth::ensure_fresh_oauth_token;
use crate::mcp_hub_oauth_http::mcp_hub_http_client;
use crate::mcp_hub_policy::{
    check_tool_allowlist, enforce_tool_policy, filter_tools_list_response, mcp_tool_error_or_502,
};
use crate::mcp_hub_store::{
    McpHubServerRecord, OAuthWriteGuard, get_mcp_hub_server, update_server_status_if_unchanged,
    validate_mcp_endpoint_url,
};
use crate::mcp_hub_url::DnsIpPolicy;
use crate::server::{RouterState, has_proxy_headers, is_strict_loopback_host};

pub const MAX_PROXY_BODY_BYTES: usize = 2 * 1024 * 1024;
const UPSTREAM_PROXY_TIMEOUT: Duration = Duration::from_secs(60);

/// Token-blind Streamable HTTP MCP proxy (`POST /mcp-proxy/{id}` & `/acp/mcp-proxy/{id}`).
#[allow(clippy::too_many_lines)]
pub(crate) async fn proxy_mcp_post_handler(
    State(state): State<RouterState>,
    RequestAuth(auth): RequestAuth,
    AxumPath(server_id): AxumPath<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    // Reject cross-origin browser requests (DNS rebinding / CSRF protection per MCP spec).
    if headers.contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let hop = match parse_mcp_proxy_hop(&headers) {
        Ok(h) if h <= MAX_MCP_PROXY_HOPS => h,
        Ok(_) => return json_err(StatusCode::BAD_REQUEST, "MCP proxy hop limit exceeded"),
        Err(msg) => return json_err(StatusCode::BAD_REQUEST, msg),
    };
    let is_local_agent =
        auth.peer_is_loopback && is_strict_loopback_host(&headers) && !has_proxy_headers(&headers);
    if !is_local_agent && let Err(err) = auth.require_json(CapabilitySet::MCP_PROXY) {
        return err.into_response();
    }
    let Some(db) = state.db().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Ok(payload) = serde_json::from_slice::<Value>(&body) else {
        return (StatusCode::BAD_REQUEST, "invalid JSON-RPC payload").into_response();
    };
    if !payload.is_object() {
        return json_err(
            StatusCode::BAD_REQUEST,
            "JSON-RPC batch arrays and non-object payloads are not supported",
        );
    }
    let server = match load_active_http_server(db.pool(), server_id.trim(), is_local_agent).await {
        LocalServerLookup::Active(srv) => *srv,
        lookup @ (LocalServerLookup::Missing | LocalServerLookup::Disabled)
            if is_local_agent && hop == 0 =>
        {
            let Some(target) =
                resolve_active_remote_mcp_target(&state, db.pool(), server_id.trim()).await
            else {
                return if matches!(lookup, LocalServerLookup::Disabled) {
                    json_err(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "MCP hub server is disabled or not an HTTP proxy",
                    )
                } else {
                    StatusCode::NOT_FOUND.into_response()
                };
            };
            return forward_remote_mcp_proxy(&state, &target, &headers, &payload, &body).await;
        }
        LocalServerLookup::Missing => return StatusCode::NOT_FOUND.into_response(),
        LocalServerLookup::Disabled => {
            return json_err(
                StatusCode::SERVICE_UNAVAILABLE,
                "MCP hub server is disabled or not an HTTP proxy",
            );
        }
        LocalServerLookup::Err(resp) => return resp,
    };

    // Enforce tool allowlist & optional human phone approval gate before contacting upstream.
    let awaited_approval = match enforce_tool_policy(&state, &server, &payload).await {
        Ok(awaited) => awaited,
        Err(early_resp) => return early_resp,
    };
    let server = if awaited_approval {
        match load_active_http_server(db.pool(), &server.id, is_local_agent).await {
            LocalServerLookup::Active(srv) => {
                if let Err(early_resp) = check_tool_allowlist(&srv, &payload) {
                    return early_resp;
                }
                *srv
            }
            LocalServerLookup::Missing => return StatusCode::NOT_FOUND.into_response(),
            LocalServerLookup::Disabled => {
                return json_err(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "MCP hub server is disabled or not an HTTP proxy",
                );
            }
            LocalServerLookup::Err(early_resp) => return early_resp,
        }
    } else {
        server
    };

    let Some(raw_endpoint) = server.endpoint_url.as_deref() else {
        return StatusCode::BAD_GATEWAY.into_response();
    };
    let Ok(endpoint_url) = validate_mcp_endpoint_url(raw_endpoint) else {
        return StatusCode::BAD_GATEWAY.into_response();
    };

    let ledger_key = extract_tool_call_ledger_key(&server.id, &headers, &payload);
    let ledger_guard =
        match check_tool_ledger_before_forward(db.pool(), ledger_key.as_ref(), &payload).await {
            Ok(guard) => guard,
            Err(early_resp) => return early_resp,
        };

    let mcp_session_hdr = headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);
    let (status, content_type, resp_session_id, mut resp_bytes) = match forward_with_oauth_retry(
        &state,
        db.pool(),
        &server,
        &endpoint_url,
        &payload,
        &body,
        mcp_session_hdr.as_deref(),
    )
    .await
    {
        Ok(res) => res,
        Err(resp) => {
            if let Some(guard) = ledger_guard {
                let _ = guard
                    .finalize(false, Some(resp.status().as_u16()), None, None)
                    .await;
            }
            return resp;
        }
    };

    filter_tools_list_response(&server, &payload, &content_type, &mut resp_bytes);
    if let Some(guard) = ledger_guard {
        let succeeded =
            is_successful_mcp_tool_response(status.as_u16(), &content_type, &resp_bytes);
        let _ = guard
            .finalize(
                succeeded,
                Some(status.as_u16()),
                Some(&content_type),
                Some(&resp_bytes),
            )
            .await;
    }

    build_token_blind_response(
        status,
        &content_type,
        resp_session_id.as_deref(),
        resp_bytes,
        false,
    )
}

enum LocalServerLookup {
    Active(Box<McpHubServerRecord>),
    Missing,
    Disabled,
    Err(Response),
}

async fn load_active_http_server(
    pool: &sqlx::SqlitePool,
    server_id: &str,
    is_local_agent: bool,
) -> LocalServerLookup {
    let srv = match get_mcp_hub_server(pool, server_id).await {
        Ok(Some(s)) => s,
        Ok(None) => return LocalServerLookup::Missing,
        Err(err) => {
            return LocalServerLookup::Err(json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("failed loading MCP server: {err}"),
            ));
        }
    };
    if !srv.enabled {
        return LocalServerLookup::Disabled;
    }
    if srv.transport != "http" {
        return LocalServerLookup::Err(json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "MCP hub server is disabled or not an HTTP proxy",
        ));
    }
    if !is_local_agent && !srv.share_with_fleet {
        return LocalServerLookup::Err(json_err(
            StatusCode::FORBIDDEN,
            "MCP hub server is not shared with fleet peers",
        ));
    }
    LocalServerLookup::Active(Box::new(srv))
}

fn json_err(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({"error": msg}))).into_response()
}

async fn forward_with_oauth_retry(
    state: &RouterState,
    pool: &sqlx::SqlitePool,
    server: &McpHubServerRecord,
    endpoint_url: &str,
    payload: &Value,
    body: &Bytes,
    mcp_session_hdr: Option<&str>,
) -> Result<(StatusCode, String, Option<String>, Vec<u8>), Response> {
    let upstream_token = match resolve_upstream_token(pool, server, None).await {
        Ok(tok) => tok,
        Err(msg) => {
            maybe_broadcast_reconnect_needed(state, pool, server).await;
            return Err(mcp_tool_error_or_502(payload, &msg));
        }
    };
    let first_tok = upstream_token.as_ref().map(|(t, _)| t.as_str());
    let first = send_upstream_mcp(endpoint_url, body, first_tok, mcp_session_hdr).await;
    match first {
        Ok((st, _, _, _)) if st == StatusCode::UNAUTHORIZED && server.auth_mode == "oauth2" => {
            let failed = upstream_token
                .as_ref()
                .map_or(("", server.token_epoch), |(t, ep)| (t.as_str(), *ep));
            let fresh = match resolve_upstream_token(pool, server, Some(failed)).await {
                Ok(t) => t,
                Err(msg) => {
                    maybe_broadcast_reconnect_needed(state, pool, server).await;
                    return Err(mcp_tool_error_or_502(payload, &msg));
                }
            };
            let fresh_tok = fresh.as_ref().map(|(t, _)| t.as_str());
            match send_upstream_mcp(endpoint_url, body, fresh_tok, mcp_session_hdr).await {
                Ok((st2, _, _, _)) if st2 == StatusCode::UNAUTHORIZED => {
                    if let Some((tok, token_epoch)) = fresh.as_ref() {
                        let guard = OAuthWriteGuard {
                            endpoint_url,
                            auth_epoch: server.auth_epoch,
                            token_epoch: Some(*token_epoch),
                            access_token: Some(tok.as_str()),
                        };
                        let transitioned = update_server_status_if_unchanged(
                            pool,
                            &server.id,
                            guard,
                            "auth_expired",
                            Some("Upstream MCP returned 401 after refresh; reconnect required."),
                        )
                        .await
                        .unwrap_or(false);
                        if transitioned {
                            broadcast_reconnect_needed(state, server);
                        }
                    }
                    Err(mcp_tool_error_or_502(
                        payload,
                        &format!(
                            "Upstream MCP `{}` rejected credentials (401); tap Reconnect {} in Redstart.",
                            server.name, server.name
                        ),
                    ))
                }
                Ok(res2) => Ok(res2),
                Err(err) => Err(mcp_tool_error_or_502(payload, &err)),
            }
        }
        Ok(res) => Ok(res),
        Err(err) => Err(mcp_tool_error_or_502(payload, &err)),
    }
}

async fn resolve_upstream_token(
    pool: &sqlx::SqlitePool,
    server: &McpHubServerRecord,
    failed: Option<(&str, i64)>,
) -> Result<Option<(String, i64)>, String> {
    match server.auth_mode.as_str() {
        "none" => Ok(None),
        "bearer" => server
            .bearer_token
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| Some((s.to_owned(), 0)))
            .ok_or_else(|| format!("MCP server `{}` is missing its bearer token", server.name)),
        "oauth2" => ensure_fresh_oauth_token(pool, server, failed)
            .await
            .map(Some)
            .map_err(|e| e.to_string()),
        other => Err(format!("unsupported auth_mode `{other}`")),
    }
}

async fn send_upstream_mcp(
    endpoint_url: &str,
    body: &Bytes,
    bearer_token: Option<&str>,
    mcp_session_id: Option<&str>,
) -> Result<(StatusCode, String, Option<String>, Vec<u8>), String> {
    let client = mcp_hub_http_client(DnsIpPolicy::McpEndpoint)
        .map_err(|e| format!("upstream MCP client error: {e}"))?;
    let mut req = client
        .post(endpoint_url)
        .timeout(UPSTREAM_PROXY_TIMEOUT)
        .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
        .header(
            ACCEPT,
            HeaderValue::from_static("application/json, text/event-stream"),
        )
        .body(body.clone());
    if let Some(tok) = bearer_token {
        let hv = HeaderValue::from_str(&format!("Bearer {tok}"))
            .map_err(|_| "invalid upstream bearer token".to_owned())?;
        req = req.header(AUTHORIZATION, hv);
    }
    if let Some(sid) = mcp_session_id
        && let Ok(hv) = HeaderValue::from_str(sid)
    {
        req = req.header("mcp-session-id", hv);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("upstream MCP request failed: {e}"))?;
    let status = resp.status();
    let content_type = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_owned();
    let resp_sid = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);
    let bytes = read_bounded_bytes(resp, MAX_PROXY_BODY_BYTES)
        .await
        .map_err(|e| format!("reading upstream MCP response: {e}"))?;
    Ok((status, content_type, resp_sid, bytes))
}

async fn check_tool_ledger_before_forward(
    pool: &sqlx::SqlitePool,
    ledger_key: Option<&crate::mcp_hub_ledger::ToolCallLedgerKey>,
    payload: &Value,
) -> Result<Option<InFlightLedgerGuard>, Response> {
    let Some(key) = ledger_key else {
        return Ok(None);
    };
    let Ok(outcome) = claim_or_replay_tool_call(pool, key).await else {
        return Ok(None);
    };
    match outcome {
        LedgerClaimOutcome::Proceed { claim_token } => Ok(Some(InFlightLedgerGuard::new(
            pool.clone(),
            key.idempotency_key.clone(),
            claim_token,
        ))),
        LedgerClaimOutcome::Replay {
            http_status,
            content_type,
            body: cached_body,
        } => {
            let rewritten = rewrite_replayed_jsonrpc_id(payload, &content_type, &cached_body);
            let st = StatusCode::from_u16(http_status).unwrap_or(StatusCode::OK);
            Err(build_token_blind_response(
                st,
                &content_type,
                None,
                rewritten,
                true,
            ))
        }
        LedgerClaimOutcome::InFlight => Err(ledger_conflict_response(
            payload,
            "in_flight",
            "Duplicate tool call with the same idempotency_key is already in flight; wait before retrying.",
        )),
        LedgerClaimOutcome::ArgsMismatch => Err(ledger_conflict_response(
            payload,
            "args_mismatch",
            "Idempotency key was already used with different tool arguments; use a fresh idempotency_key.",
        )),
        LedgerClaimOutcome::SucceededResponseTooLarge => Err(ledger_conflict_response(
            payload,
            "response_too_large",
            "Tool call with this idempotency_key already succeeded, but its response exceeded the replay cache limit; do not retry blindly.",
        )),
    }
}

fn ledger_conflict_response(payload: &Value, reason: &'static str, msg: &str) -> Response {
    let body = ledger_conflict_jsonrpc_body(payload, msg);
    let mut resp = (StatusCode::OK, Json(body)).into_response();
    resp.headers_mut().insert(
        header::HeaderName::from_static("x-redstart-idempotency-conflict"),
        HeaderValue::from_static(reason),
    );
    resp
}

fn build_token_blind_response(
    status: StatusCode,
    content_type: &str,
    mcp_session_id: Option<&str>,
    bytes: Vec<u8>,
    replayed: bool,
) -> Response {
    let mut builder = Response::builder().status(status);
    if let Ok(ct) = HeaderValue::from_str(content_type) {
        builder = builder.header(header::CONTENT_TYPE, ct);
    }
    if let Some(sid) = mcp_session_id
        && let Ok(hv) = HeaderValue::from_str(sid)
    {
        builder = builder.header("mcp-session-id", hv);
    }
    if replayed {
        builder = builder.header("x-redstart-idempotency-replay", "true");
    }
    builder
        .body(axum::body::Body::from(bytes))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn maybe_broadcast_reconnect_needed(
    state: &RouterState,
    pool: &sqlx::SqlitePool,
    server: &McpHubServerRecord,
) {
    if server.auth_mode != "oauth2" {
        return;
    }
    if let Ok(Some(cur)) = get_mcp_hub_server(pool, &server.id).await
        && cur.auth_mode == "oauth2"
        && cur.auth_epoch == server.auth_epoch
        && matches!(cur.status.as_str(), "auth_expired" | "needs_auth")
    {
        broadcast_reconnect_needed(state, &cur);
    }
}

fn broadcast_reconnect_needed(state: &RouterState, server: &McpHubServerRecord) {
    let frame = json!({
        "jsonrpc": "2.0",
        "method": "redstart/phone_action",
        "params": {
            "action": "mcp_reconnect_needed",
            "server_id": server.id,
            "server_name": server.name
        }
    });
    let _ = state.phone_action_tx.send(frame.to_string());
}
