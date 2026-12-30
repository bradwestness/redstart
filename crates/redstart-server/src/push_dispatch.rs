use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use tokio::sync::{OnceCell, Semaphore, broadcast, mpsc};
use tracing::warn;

use crate::db::ServerDb;
use crate::fleet_client::read_bounded_bytes;
use crate::host_identity::current_host_identity;
use crate::mcp_hub_url::{
    DnsIpPolicy, is_always_blocked_ip, is_metadata_domain, is_private_or_internal_ip, parse_ip_host,
};
pub(crate) use crate::push_payload::extract_interactive_push_summary;
use crate::push_payload::{
    MAX_PUSH_BODY_CHARS, MAX_PUSH_TITLE_CHARS, build_compact_json_body, parse_phone_action_notify,
    sanitize_ascii_header_value,
};
pub use crate::push_payload::{
    PushDeliveryOutcome, PushEventKind, PushEventPayload, PushPriority, build_deep_link,
    sanitize_push_text,
};
use crate::push_store::{
    PushEndpointKind, PushEndpointRecord, get_push_endpoint, list_push_endpoints,
    record_push_delivery_result,
};

const DISPATCH_QUEUE_CAPACITY: usize = 64;
const DELIVERY_QUEUE_CAPACITY: usize = 128;
const MAX_CONCURRENT_DELIVERIES: usize = 32;
const PUSH_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const PUSH_REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_ERROR_BODY_BYTES: usize = 4096;
const DEDUP_WINDOW: Duration = Duration::from_secs(2);
const MAX_DEDUP_ENTRIES: usize = 128;

/// Non-blocking handle to the background zero-relay push notification dispatcher.
#[derive(Clone)]
pub struct PushDispatcher {
    tx: mpsc::Sender<PushEventPayload>,
}

impl PushDispatcher {
    /// Spawns the background push dispatcher listening to both explicit `dispatch()` events
    /// and `redstart/phone_action` `notify` broadcasts (schedules, MCP `notify_phone`, watches).
    #[must_use]
    pub fn spawn(db: Arc<OnceCell<ServerDb>>, phone_action_tx: &broadcast::Sender<String>) -> Self {
        let (tx, rx) = mpsc::channel(DISPATCH_QUEUE_CAPACITY);
        let phone_rx = phone_action_tx.subscribe();
        tokio::spawn(run_dispatcher_loop(db, rx, phone_rx));
        Self { tx }
    }

    /// Enqueues a push notification event without blocking the caller.
    pub fn dispatch(&self, payload: PushEventPayload) {
        if self.tx.try_send(payload).is_err() {
            warn!("Push notification dispatch queue full; dropping event");
        }
    }

    /// Sends a live test push notification to a single saved endpoint and records its outcome.
    pub async fn send_test_endpoint(db: &ServerDb, id: &str) -> Result<PushDeliveryOutcome> {
        let Some(endpoint) = get_push_endpoint(db.pool(), id).await? else {
            bail!("push endpoint `{id}` not found");
        };
        let payload = PushEventPayload {
            event: PushEventKind::Notify,
            title: "Redstart Test Notification".to_owned(),
            body: format!(
                "Zero-relay wake-up push is active for {}.",
                current_host_identity().host_name
            ),
            agent_id: None,
            session_id: None,
            priority: Some(PushPriority::Default),
        };
        let outcome = deliver_to_endpoint(&endpoint, &payload).await;
        let status_label = if outcome.ok { "ok" } else { "error" };
        let err_msg = (!outcome.ok).then_some(outcome.message.as_str());
        let _ = record_push_delivery_result(db.pool(), &endpoint.id, status_label, err_msg).await;
        Ok(outcome)
    }
}

struct DeliveryJob {
    db: ServerDb,
    endpoint: PushEndpointRecord,
    payload: PushEventPayload,
}

async fn run_delivery_pump(mut rx: mpsc::Receiver<DeliveryJob>, permits: Arc<Semaphore>) {
    while let Some(job) = rx.recv().await {
        let Ok(permit) = Arc::clone(&permits).acquire_owned().await else {
            break;
        };
        tokio::spawn(async move {
            let _permit = permit;
            let outcome = deliver_to_endpoint(&job.endpoint, &job.payload).await;
            let status_label = if outcome.ok { "ok" } else { "error" };
            let err_msg = (!outcome.ok).then_some(outcome.message.as_str());
            let _ =
                record_push_delivery_result(job.db.pool(), &job.endpoint.id, status_label, err_msg)
                    .await;
        });
    }
}

async fn run_dispatcher_loop(
    db: Arc<OnceCell<ServerDb>>,
    mut rx: mpsc::Receiver<PushEventPayload>,
    mut phone_rx: broadcast::Receiver<String>,
) {
    let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_DELIVERIES));
    let (delivery_tx, delivery_rx) = mpsc::channel::<DeliveryJob>(DELIVERY_QUEUE_CAPACITY);
    tokio::spawn(run_delivery_pump(delivery_rx, permits));
    let mut dedup: HashMap<(PushEventKind, String), Instant> = HashMap::new();

    loop {
        let payload = tokio::select! {
            maybe_payload = rx.recv() => {
                let Some(p) = maybe_payload else {
                    break;
                };
                p
            }
            phone_frame = phone_rx.recv() => {
                match phone_frame {
                    Ok(raw) => {
                        let Some(p) = parse_phone_action_notify(&raw) else {
                            continue;
                        };
                        p
                    }
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        warn!(skipped, "Push dispatcher lagged on phone_action broadcast");
                        continue;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        };

        if should_suppress_duplicate(&mut dedup, &payload) {
            continue;
        }
        let Some(db_ref) = db.get().cloned() else {
            continue;
        };
        let endpoints = match list_push_endpoints(db_ref.pool()).await {
            Ok(list) => list,
            Err(err) => {
                warn!(error = %err, "Failed loading push endpoints from SQLite");
                continue;
            }
        };
        let event_name = payload.event.as_str();
        for endpoint in endpoints
            .into_iter()
            .filter(|ep| ep.subscribes_to(event_name))
        {
            let job = DeliveryJob {
                db: db_ref.clone(),
                endpoint,
                payload: payload.clone(),
            };
            if let Err(err) = delivery_tx.try_send(job) {
                warn!(
                    endpoint_id = %err.into_inner().endpoint.id,
                    "Push delivery queue saturated; dropping delivery"
                );
            }
        }
    }
}

fn should_suppress_duplicate(
    dedup: &mut HashMap<(PushEventKind, String), Instant>,
    payload: &PushEventPayload,
) -> bool {
    if !payload.event.allows_dedup() {
        return false;
    }
    let Some(sid) = payload
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return false;
    };
    let now = Instant::now();
    if dedup.len() >= MAX_DEDUP_ENTRIES {
        dedup.retain(|_, ts| now.saturating_duration_since(*ts) < DEDUP_WINDOW);
    }
    let key = (payload.event, sid.to_owned());
    if dedup
        .get(&key)
        .is_some_and(|prev| now.saturating_duration_since(*prev) < DEDUP_WINDOW)
    {
        return true;
    }
    dedup.insert(key, now);
    false
}

struct PushDnsResolver {
    private_only: bool,
}

impl reqwest::dns::Resolve for PushDnsResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let private_only = self.private_only;
        let host = name.as_str().to_owned();
        Box::pin(async move {
            if is_metadata_domain(&host) {
                return Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!("DNS host `{host}` is a blocked metadata domain"),
                ))
                    as Box<dyn std::error::Error + Send + Sync>);
            }
            let resolved: Vec<SocketAddr> = if let Some(ip) = parse_ip_host(&host) {
                vec![SocketAddr::new(ip, 0)]
            } else {
                tokio::net::lookup_host((host.as_str(), 0))
                    .await
                    .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?
                    .collect()
            };
            let validated = if private_only {
                validate_private_http_addrs(&host, resolved)
            } else {
                DnsIpPolicy::McpEndpoint.validate_resolved_addrs(&host, resolved)
            }
            .map_err(|e| {
                Box::new(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    e.to_string(),
                )) as Box<dyn std::error::Error + Send + Sync>
            })?;
            let addrs: reqwest::dns::Addrs = Box::new(validated.into_iter());
            Ok(addrs)
        })
    }
}

fn validate_private_http_addrs(host: &str, addrs: Vec<SocketAddr>) -> Result<Vec<SocketAddr>> {
    if addrs.is_empty() {
        bail!("DNS resolution for `{host}` returned no addresses");
    }
    for addr in &addrs {
        let ip = addr.ip();
        if is_always_blocked_ip(ip) || !is_private_or_internal_ip(ip) {
            bail!(
                "plaintext http:// resolved IP `{ip}` for `{host}` is not a loopback, LAN, or Tailscale address"
            );
        }
    }
    Ok(addrs)
}

fn build_push_client(private_only: bool) -> Result<reqwest::Client, String> {
    crate::install_rustls_provider();
    reqwest::Client::builder()
        .connect_timeout(PUSH_CONNECT_TIMEOUT)
        .timeout(PUSH_REQUEST_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .dns_resolver(Arc::new(PushDnsResolver { private_only }))
        .user_agent(concat!("redstart-push/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("failed building push HTTP client: {e}"))
}

static HTTPS_PUSH_CLIENT: LazyLock<Result<reqwest::Client, String>> =
    LazyLock::new(|| build_push_client(false));
static PRIVATE_HTTP_PUSH_CLIENT: LazyLock<Result<reqwest::Client, String>> =
    LazyLock::new(|| build_push_client(true));

fn client_for_url(url: &str) -> Result<&'static reqwest::Client> {
    let parsed = reqwest::Url::parse(url)?;
    let slot = match parsed.scheme() {
        "https" => &*HTTPS_PUSH_CLIENT,
        "http" => &*PRIVATE_HTTP_PUSH_CLIENT,
        other => bail!("unsupported push scheme `{other}`"),
    };
    slot.as_ref().map_err(|e| anyhow::anyhow!("{e}"))
}

fn build_request_headers_and_body(
    endpoint: &PushEndpointRecord,
    payload: &PushEventPayload,
    host_id: &str,
    host_name: &str,
) -> (HeaderMap, String) {
    let deep_link = build_deep_link(
        host_id,
        host_name,
        payload.session_id.as_deref(),
        payload.agent_id.as_deref(),
    );
    let priority = payload
        .priority
        .unwrap_or_else(|| payload.event.default_priority());

    let mut headers = HeaderMap::new();
    if let Some(token) = endpoint.auth_token.as_deref().filter(|t| !t.is_empty())
        && let Ok(val) = HeaderValue::from_str(&format!("Bearer {token}"))
    {
        headers.insert(AUTHORIZATION, val);
    }

    let body = match endpoint.kind {
        PushEndpointKind::Ntfy => {
            let clean_title = sanitize_push_text(&payload.title, MAX_PUSH_TITLE_CHARS);
            let clean_body = sanitize_push_text(&payload.body, MAX_PUSH_BODY_CHARS);
            let title_hdr =
                sanitize_ascii_header_value(&format!("{clean_title} - {host_name}"), 160);
            insert_header(&mut headers, "Title", &title_hdr);
            insert_header(&mut headers, "Priority", priority.ntfy_header());
            insert_header(&mut headers, "Tags", payload.event.ntfy_tags());
            insert_header(&mut headers, "Click", &deep_link);
            insert_header(&mut headers, "X-Redstart-Event", payload.event.as_str());
            insert_header(&mut headers, "X-Redstart-Host-Id", host_id);
            headers.insert(
                CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=utf-8"),
            );
            if clean_body.is_empty() {
                clean_title
            } else {
                clean_body
            }
        }
        PushEndpointKind::UnifiedPush => {
            headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            build_compact_json_body(payload, host_id, host_name, &deep_link, false)
        }
        PushEndpointKind::Webhook => {
            headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            insert_header(&mut headers, "X-Redstart-Event", payload.event.as_str());
            insert_header(&mut headers, "X-Redstart-Host-Id", host_id);
            build_compact_json_body(payload, host_id, host_name, &deep_link, true)
        }
        PushEndpointKind::Cast => String::new(),
    };
    (headers, body)
}

async fn deliver_to_cast_speaker(
    endpoint: &PushEndpointRecord,
    payload: &PushEventPayload,
    host_name: &str,
) -> PushDeliveryOutcome {
    let clean_title = sanitize_push_text(&payload.title, 120);
    let clean_body = sanitize_push_text(&payload.body, 260);
    let spoken = if clean_body.is_empty() {
        format!("Redstart on {host_name}. {clean_title}")
    } else if clean_title.is_empty() {
        format!("Redstart on {host_name}. {clean_body}")
    } else {
        format!("{clean_title}. {clean_body}")
    };
    let clip = match crate::speaker_tts::synthesize_speech(&spoken).await {
        Ok(c) => c,
        Err(err) => {
            return PushDeliveryOutcome {
                ok: false,
                status_code: None,
                message: sanitize_push_text(&format!("TTS failed: {err}"), 200),
            };
        }
    };
    let engine = clip.engine;
    match crate::speaker_cast::cast_audio_to_url(&endpoint.url, clip).await {
        Ok(()) => PushDeliveryOutcome {
            ok: true,
            status_code: None,
            message: format!("Spoken on speaker ({engine})"),
        },
        Err(err) => PushDeliveryOutcome {
            ok: false,
            status_code: None,
            message: sanitize_push_text(&format!("Cast failed: {err}"), 200),
        },
    }
}

async fn deliver_to_endpoint(
    endpoint: &PushEndpointRecord,
    payload: &PushEventPayload,
) -> PushDeliveryOutcome {
    let identity = current_host_identity();
    if endpoint.kind == PushEndpointKind::Cast {
        return deliver_to_cast_speaker(endpoint, payload, &identity.host_name).await;
    }

    let client = match client_for_url(&endpoint.url) {
        Ok(c) => c,
        Err(err) => {
            return PushDeliveryOutcome {
                ok: false,
                status_code: None,
                message: err.to_string(),
            };
        }
    };

    let (headers, body) =
        build_request_headers_and_body(endpoint, payload, &identity.host_id, &identity.host_name);

    match client
        .post(&endpoint.url)
        .headers(headers)
        .body(body)
        .send()
        .await
    {
        Ok(resp) => {
            let status = resp.status();
            let code = status.as_u16();
            if status.is_success() {
                PushDeliveryOutcome {
                    ok: true,
                    status_code: Some(code),
                    message: format!("Delivered (HTTP {code})"),
                }
            } else {
                let err_snippet = read_bounded_bytes(resp, MAX_ERROR_BODY_BYTES)
                    .await
                    .ok()
                    .map_or_default(|b| sanitize_push_text(&String::from_utf8_lossy(&b), 160));
                let message = if err_snippet.is_empty() {
                    format!("HTTP {code}")
                } else {
                    format!("HTTP {code}: {err_snippet}")
                };
                PushDeliveryOutcome {
                    ok: false,
                    status_code: Some(code),
                    message,
                }
            }
        }
        Err(err) => PushDeliveryOutcome {
            ok: false,
            status_code: None,
            message: sanitize_push_text(&err.to_string(), 200),
        },
    }
}

fn insert_header(headers: &mut HeaderMap, name: &'static str, value: &str) {
    if let (Ok(hname), Ok(hval)) = (
        HeaderName::from_bytes(name.as_bytes()),
        HeaderValue::from_str(value),
    ) {
        headers.insert(hname, hval);
    }
}
