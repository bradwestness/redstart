//! Transport security policy checks and E2EE handshake negotiation for `/ws/pty`.

use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket};
use axum::http::{HeaderMap, header};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::{SinkExt, StreamExt};
use redstart_protocol::{
    PTY_PROTOCOL_VERSION, PtyCipherState, PtyClientHello, PtyFrame, PtyHandshakeKeypair, PtyRole,
    PtySealHalf, PtyServerHello, is_strict_loopback_authority,
};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, Zeroizing};

use crate::auth::{AuthKind, AuthPrincipal};
use crate::pty_registry::{
    AttachedPtySession, ManagedPtySession, PtyRegistryError, PtySessionRegistry,
};

const PTY_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const PTY_WS_WRITE_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_PTY_HANDSHAKE_BYTES: usize = 16 * 1024;

pub(crate) struct HandshakeFailure {
    pub(crate) code: &'static str,
    pub(crate) message: String,
}

pub(crate) async fn send_handshake_failure(socket: &mut WebSocket, err: &HandshakeFailure) {
    tracing::warn!(code = err.code, reason = %err.message, "Private Shell handshake failed");
    let err_json = serde_json::json!({
        "type": "error",
        "code": err.code,
        "message": err.message,
    })
    .to_string();
    let _ = tokio::time::timeout(
        PTY_WS_WRITE_TIMEOUT,
        socket.send(Message::Text(err_json.into())),
    )
    .await;
    let _ = tokio::time::timeout(PTY_WS_WRITE_TIMEOUT, socket.close()).await;
}

/// Checks whether an inbound `/ws/pty` upgrade arrives over an encrypted transport (`https`/`wss`
/// behind a trusted loopback TLS reverse proxy such as `tailscale serve`) or direct unproxied
/// local loopback with a strict loopback `Host` header (blocking DNS rebinding and plaintext LAN).
#[must_use]
pub fn is_secure_pty_request(peer_addr: Option<SocketAddr>, headers: &HeaderMap) -> bool {
    let proxy_present = has_any_proxy_header(headers);
    let host_is_loopback = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .is_some_and(is_strict_loopback_authority);
    let proxy_is_https = rightmost_forwarded_proto_is_secure(headers);

    match peer_addr {
        Some(addr) if !addr.ip().to_canonical().is_loopback() => false,
        Some(_) | None => {
            if proxy_present || !host_is_loopback {
                proxy_is_https
            } else {
                true
            }
        }
    }
}

/// Checks whether an authenticated request principal arrived over a secure Private Shell
/// transport (loopback `peer_addr` recorded by `auth_middleware`, plus `https`/`wss` proxy or
/// strict loopback `Host`).
#[must_use]
pub fn is_secure_pty_principal(auth: &AuthPrincipal, headers: &HeaderMap) -> bool {
    auth.peer_is_loopback && is_secure_pty_request(None, headers)
}

fn has_any_proxy_header(headers: &HeaderMap) -> bool {
    [
        "x-forwarded-for",
        "x-forwarded-proto",
        "x-forwarded-host",
        "forwarded",
        "tailscale-user-login",
    ]
    .iter()
    .any(|name| headers.contains_key(*name))
}

/// Inspects the rightmost `X-Forwarded-Proto` AND RFC 7239 `Forwarded` `proto=` values so
/// client-injected leading `https` headers cannot spoof TLS when a local proxy appends `http`.
/// Fails closed when both headers are present and disagree.
fn rightmost_forwarded_proto_is_secure(headers: &HeaderMap) -> bool {
    let xfp = headers
        .get_all("x-forwarded-proto")
        .iter()
        .next_back()
        .and_then(|v| v.to_str().ok())
        .map(|val| {
            let rightmost = val.rsplit(',').next().unwrap_or("").trim();
            rightmost.eq_ignore_ascii_case("https") || rightmost.eq_ignore_ascii_case("wss")
        });
    let fwd = headers
        .get_all("forwarded")
        .iter()
        .next_back()
        .and_then(|v| v.to_str().ok())
        .and_then(|val| {
            let rightmost_hop = val.rsplit(',').next().unwrap_or("");
            for param in rightmost_hop.split(';') {
                if let Some((key, proto)) = param.split_once('=')
                    && key.trim().eq_ignore_ascii_case("proto")
                {
                    let clean = proto.trim().trim_matches('"');
                    return Some(
                        clean.eq_ignore_ascii_case("https") || clean.eq_ignore_ascii_case("wss"),
                    );
                }
            }
            None
        });
    match (xfp, fwd) {
        (Some(a), Some(b)) => a && b,
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => false,
    }
}

pub(crate) async fn perform_pty_handshake(
    socket: &mut WebSocket,
    fallback_cwd: &Path,
    pty_registry: &PtySessionRegistry,
    owner_key: &str,
) -> Result<(PtyCipherState, AttachedPtySession), HandshakeFailure> {
    let fail = |msg: String| HandshakeFailure {
        code: "handshake_failed",
        message: msg,
    };
    let first_msg = tokio::time::timeout(PTY_HANDSHAKE_TIMEOUT, socket.next())
        .await
        .map_err(|_| fail("PTY handshake timed out".to_owned()))?
        .ok_or_else(|| fail("connection closed before handshake".to_owned()))?
        .map_err(|_| fail("WebSocket error during handshake".to_owned()))?;

    let Message::Text(hello_text) = first_msg else {
        return Err(fail("expected JSON client_hello text frame".to_owned()));
    };
    if hello_text.len() > MAX_PTY_HANDSHAKE_BYTES {
        return Err(fail("client_hello exceeds maximum size".to_owned()));
    }

    let parse_res: Result<PtyClientHello, _> = serde_json::from_str(&hello_text);
    if let Ok(mut buf) = axum::body::Bytes::from(hello_text).try_into_mut() {
        buf.zeroize();
    }
    let mut hello = parse_res.map_err(|_| fail("malformed client_hello JSON".to_owned()))?;
    if hello.msg_type != "client_hello" {
        return Err(fail("unexpected handshake message type".to_owned()));
    }
    if hello.v != PTY_PROTOCOL_VERSION {
        return Err(fail(format!(
            "unsupported PTY protocol version {}",
            hello.v
        )));
    }

    let server_kp = PtyHandshakeKeypair::generate()
        .map_err(|_| fail("failed to generate ephemeral server keypair".to_owned()))?;
    let server_pub = server_kp.pub_key_b64();
    let server_salt = server_kp.salt_b64();
    let (cipher, fingerprint) = server_kp
        .finish(PtyRole::Server, &hello.pub_key, &hello.salt)
        .map_err(|e| fail(format!("ECDH handshake failed: {e}")))?;

    let attached_res = match (hello.resume_session_id.take(), hello.resume_token.take()) {
        (Some(sid), Some(mut tok)) => {
            let res = pty_registry.resume_session(&sid, &tok, owner_key, hello.cols, hello.rows);
            tok.zeroize();
            res
        }
        (None, None) => pty_registry.create_session_with_options(
            hello.cwd.as_deref(),
            fallback_cwd,
            hello.cols,
            hello.rows,
            owner_key.to_owned(),
            hello.label.as_deref(),
            hello.persistent.unwrap_or(false),
        ),
        (Some(_), None) | (None, Some(_)) => Err(PtyRegistryError::SessionExpired),
    };

    let attached = attached_res.map_err(|err| match err {
        PtyRegistryError::MaxSessionsReached => HandshakeFailure {
            code: "max_sessions",
            message: "Too many active Private Shell sessions on this host.".to_owned(),
        },
        PtyRegistryError::SessionExpired => HandshakeFailure {
            code: "session_expired",
            message: "Previous Private Shell session expired.".to_owned(),
        },
        PtyRegistryError::SpawnFailed(e) => fail(format!("failed to spawn shell: {e}")),
        PtyRegistryError::CryptoFailure => {
            fail("failed to allocate session credentials".to_owned())
        }
    })?;

    let server_hello = PtyServerHello {
        msg_type: "server_hello".to_owned(),
        v: PTY_PROTOCOL_VERSION,
        pub_key: server_pub,
        salt: server_salt,
        shell: attached.shell.clone(),
        cwd: attached.cwd.clone(),
        fingerprint,
        resumed: attached.resumed,
        grace_secs: Some(pty_registry.grace_secs()),
        session_id: Some(attached.session_id.clone()),
        label: Some(attached.label.clone()),
        persistent: attached.persistent,
    };
    let Ok(hello_json) = serde_json::to_string(&server_hello) else {
        release_on_handshake_send_error(pty_registry, &attached);
        return Err(fail("failed to serialize server_hello".to_owned()));
    };
    if tokio::time::timeout(
        PTY_WS_WRITE_TIMEOUT,
        socket.send(Message::Text(hello_json.into())),
    )
    .await
    .map_err(|_| ())
    .and_then(|r| r.map_err(|_| ()))
    .is_err()
    {
        release_on_handshake_send_error(pty_registry, &attached);
        return Err(fail("failed to send server_hello".to_owned()));
    }

    Ok((cipher, attached))
}

fn release_on_handshake_send_error(
    pty_registry: &PtySessionRegistry,
    attached: &AttachedPtySession,
) {
    if attached.resumed {
        pty_registry.detach_if_current(&attached.session_id, attached.attach_gen);
    } else {
        pty_registry.terminate(&attached.session_id);
    }
}

/// Computes a stable principal binding key so resume/handoff tokens cannot cross identities.
#[must_use]
pub fn owner_key_from_auth(auth: &AuthPrincipal) -> Option<String> {
    match auth.kind {
        AuthKind::TailscaleOwner | AuthKind::TailscalePeer => {
            if let Some(login) = auth
                .login
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(format!("ts-login:{}", login.to_ascii_lowercase()))
            } else if let Some(stable_id) = auth
                .stable_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(format!("ts-id:{stable_id}"))
            } else {
                auth.node_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|node| format!("ts-node:{}", node.to_ascii_lowercase()))
            }
        }
        AuthKind::BearerToken | AuthKind::SessionCookie | AuthKind::QueryToken => {
            Some("owner:token".to_owned())
        }
        AuthKind::NoAuthConfigured => Some("owner:local".to_owned()),
        AuthKind::Unauthenticated => None,
    }
}

pub(crate) fn generate_random_b64(num_bytes: usize) -> Result<String, ()> {
    let mut raw = vec![0u8; num_bytes];
    getrandom::fill(&mut raw).map_err(|_| ())?;
    let encoded = URL_SAFE_NO_PAD.encode(&raw);
    raw.zeroize();
    Ok(encoded)
}

pub(crate) fn hash_resume_token(token: &str) -> Zeroizing<[u8; 32]> {
    let mut hasher = Sha256::new();
    hasher.update(b"redstart-pty-resume-v1:");
    hasher.update(token.as_bytes());
    Zeroizing::new(hasher.finalize().into())
}

pub(crate) async fn send_initial_session_token(
    socket: &mut WebSocket,
    seal_half: &mut PtySealHalf,
    session_id: &str,
    resume_token: Zeroizing<String>,
) -> bool {
    let token_frame = PtyFrame::SessionToken {
        session_id: session_id.to_owned(),
        resume_token: resume_token.as_str().to_owned(),
    };
    drop(resume_token);
    let token_wire = seal_half.seal_frame(&token_frame);
    drop(token_frame);
    match token_wire {
        Ok(wire) => matches!(
            tokio::time::timeout(
                PTY_WS_WRITE_TIMEOUT,
                socket.send(Message::Binary(wire.into())),
            )
            .await,
            Ok(Ok(()))
        ),
        Err(_) => false,
    }
}

pub(crate) async fn send_initial_activity(
    ws_tx: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    seal: &mut PtySealHalf,
    session: &ManagedPtySession,
) -> Option<(Option<String>, u64)> {
    let current_fg = session.foreground_process();
    let frame = PtyFrame::Activity {
        process: current_fg.clone(),
    };
    if let Ok(wire) = seal.seal_frame(&frame)
        && !send_ws_timed(ws_tx, Message::Binary(wire.into())).await
    {
        return None;
    }
    let (status_seq, status_update) = session.program_status_snapshot();
    if let Some(update) = status_update {
        let st_frame = PtyFrame::ProgramStatus {
            status: Some(update.status),
            detail: update.detail,
        };
        if let Ok(wire) = seal.seal_frame(&st_frame)
            && !send_ws_timed(ws_tx, Message::Binary(wire.into())).await
        {
            return None;
        }
    }
    Some((current_fg, status_seq))
}

pub(crate) async fn send_ws_timed(
    ws_tx: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    msg: Message,
) -> bool {
    matches!(
        tokio::time::timeout(PTY_WS_WRITE_TIMEOUT, ws_tx.send(msg)).await,
        Ok(Ok(()))
    )
}
