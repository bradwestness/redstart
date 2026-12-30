//! Zero-cloud LAN Google Home / Nest / Chromecast discovery (`_googlecast._tcp.local.`),
//! ephemeral single-clip LAN HTTP audio streaming, and Cast v2 TLS announcement playback.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use mdns_sd::{ServiceDaemon, ServiceEvent};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use serde::Serialize;
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio_rustls::TlsConnector;
use tracing::debug;

use crate::speaker_cast_proto::{
    CastMessage, DEFAULT_CAST_PORT, DEFAULT_MEDIA_RECEIVER_APP_ID, NS_CONNECTION, NS_HEARTBEAT,
    NS_MEDIA, NS_RECEIVER, is_allowed_cast_ip, parse_cast_url, read_cast_frame, write_cast_frame,
};
use crate::speaker_tts::SynthesizedClip;

const CAST_SERVICE_TYPE: &str = "_googlecast._tcp.local.";
const MAX_DISCOVERED_SPEAKERS: usize = 32;
const CAST_CONNECT_TIMEOUT: Duration = Duration::from_secs(6);
const CAST_LAUNCH_TIMEOUT: Duration = Duration::from_secs(12);
const CAST_PLAYBACK_HOLD_TIMEOUT: Duration = Duration::from_secs(20);
const CLIP_SERVER_MAX_TTL: Duration = Duration::from_secs(45);
const SENDER_ID: &str = "redstart-sender-0";

/// A Google Home / Nest / Chromecast speaker discovered on the local LAN via mDNS.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DiscoveredCastSpeaker {
    pub id: String,
    pub name: String,
    pub model: String,
    pub host: String,
    pub port: u16,
    pub url: String,
}

/// Browses `_googlecast._tcp.local.` via mDNS for `timeout` and returns unique LAN speakers.
pub async fn discover_cast_speakers(timeout: Duration) -> Vec<DiscoveredCastSpeaker> {
    let clamped = timeout.clamp(Duration::from_millis(400), Duration::from_secs(5));
    tokio::task::spawn_blocking(move || discover_cast_speakers_blocking(clamped))
        .await
        .unwrap_or_default()
}

fn discover_cast_speakers_blocking(timeout: Duration) -> Vec<DiscoveredCastSpeaker> {
    let Ok(daemon) = ServiceDaemon::new() else {
        return Vec::new();
    };
    let Ok(receiver) = daemon.browse(CAST_SERVICE_TYPE) else {
        let _ = daemon.shutdown();
        return Vec::new();
    };
    let deadline = Instant::now() + timeout;
    let mut seen = HashSet::new();
    let mut out = Vec::new();

    while out.len() < MAX_DISCOVERED_SPEAKERS {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        let Ok(event) = receiver.recv_timeout(remaining.min(Duration::from_millis(250))) else {
            continue;
        };
        if let ServiceEvent::ServiceResolved(info) = event {
            let Some(ip) = info
                .get_addresses()
                .iter()
                .map(mdns_sd::ScopedIp::to_ip_addr)
                .find(|ip| ip.is_ipv4() && is_allowed_cast_ip(*ip, false))
            else {
                continue;
            };
            let port = if info.get_port() == 0 {
                DEFAULT_CAST_PORT
            } else {
                info.get_port()
            };
            let raw_id = info
                .get_property_val_str("id")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map_or_else(|| format!("{ip}:{port}"), ToOwned::to_owned);
            if !seen.insert(raw_id.clone()) {
                continue;
            }
            let name = info
                .get_property_val_str("fn")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| info.get_fullname().split('.').next().unwrap_or("Speaker"))
                .to_owned();
            let model = info
                .get_property_val_str("md")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Google Cast")
                .to_owned();
            out.push(DiscoveredCastSpeaker {
                id: raw_id,
                name,
                model,
                host: ip.to_string(),
                port,
                url: format!("cast://{ip}:{port}"),
            });
        }
    }

    let _ = daemon.stop_browse(CAST_SERVICE_TYPE);
    let _ = daemon.shutdown();
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

/// Scoped TLS verifier for local RFC1918 Google Cast devices (which present device-CA certs
/// rather than public `WebPKI` certificates). Only constructed after validating `is_allowed_cast_ip`.
#[derive(Debug)]
struct LanCastCertVerifier;

impl ServerCertVerifier for LanCastCertVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![
            SignatureScheme::RSA_PKCS1_SHA256,
            SignatureScheme::RSA_PKCS1_SHA384,
            SignatureScheme::RSA_PKCS1_SHA512,
            SignatureScheme::ECDSA_NISTP256_SHA256,
            SignatureScheme::ECDSA_NISTP384_SHA384,
            SignatureScheme::RSA_PSS_SHA256,
            SignatureScheme::RSA_PSS_SHA384,
            SignatureScheme::RSA_PSS_SHA512,
            SignatureScheme::ED25519,
        ]
    }
}

#[allow(deprecated)]
fn build_cast_tls_connector() -> Result<TlsConnector> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cfg = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .context("configuring Cast TLS protocol versions")?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(LanCastCertVerifier))
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(cfg)))
}

fn detect_local_ip_for(target: IpAddr, port: u16) -> Result<IpAddr> {
    if target.is_loopback() {
        return Ok(target);
    }
    let bind_addr = match target {
        IpAddr::V4(_) => SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0),
        IpAddr::V6(_) => SocketAddr::new(IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED), 0),
    };
    let sock = UdpSocket::bind(bind_addr).context("binding route probe UDP socket")?;
    sock.connect(SocketAddr::new(target, port))
        .context("probing outbound LAN interface for Cast speaker")?;
    Ok(sock.local_addr()?.ip())
}

fn random_clip_token() -> String {
    use std::fmt::Write as _;

    let mut raw = [0_u8; 16];
    let _ = getrandom::fill(&mut raw);
    let mut out = String::with_capacity(32);
    for b in raw {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

struct EphemeralClipHandle {
    clip_url: String,
    served: Arc<Notify>,
    shutdown: Arc<Notify>,
}

impl Drop for EphemeralClipHandle {
    fn drop(&mut self) {
        self.shutdown.notify_waiters();
    }
}

/// Spins up a tiny single-clip LAN HTTP listener bound strictly to the outbound LAN interface
/// facing `target_ip`, accepting connections ONLY from `target_ip` with an unguessable 128-bit
/// token path and automatic shutdown after playback or `CLIP_SERVER_MAX_TTL`.
async fn start_ephemeral_clip_server(
    target_ip: IpAddr,
    target_port: u16,
    clip: SynthesizedClip,
) -> Result<EphemeralClipHandle> {
    let local_ip = detect_local_ip_for(target_ip, target_port)?;
    let listener = TcpListener::bind(SocketAddr::new(local_ip, 0))
        .await
        .with_context(|| format!("binding ephemeral LAN clip listener on {local_ip}"))?;
    let bound = listener.local_addr()?;
    let token = random_clip_token();
    let expected_path = format!("/clip/{token}");
    let clip_url = match bound.ip() {
        IpAddr::V4(v4) => format!("http://{v4}:{}{expected_path}", bound.port()),
        IpAddr::V6(v6) => format!("http://[{v6}]:{}{expected_path}", bound.port()),
    };

    let served = Arc::new(Notify::new());
    let shutdown = Arc::new(Notify::new());
    let served_bg = Arc::clone(&served);
    let shutdown_bg = Arc::clone(&shutdown);
    let bytes = Arc::new(clip.bytes);
    let content_type = clip.content_type;

    tokio::spawn(async move {
        let deadline = tokio::time::sleep(CLIP_SERVER_MAX_TTL);
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                () = &mut deadline => break,
                () = shutdown_bg.notified() => break,
                accepted = listener.accept() => {
                    let Ok((mut stream, peer)) = accepted else { break; };
                    if peer.ip() != target_ip {
                        let _ = stream.shutdown().await;
                        continue;
                    }
                    let expected = expected_path.clone();
                    let clip_bytes = Arc::clone(&bytes);
                    let served_sig = Arc::clone(&served_bg);
                    tokio::spawn(async move {
                        if serve_single_clip_http(&mut stream, &expected, &clip_bytes, content_type).await {
                            served_sig.notify_waiters();
                        }
                    });
                }
            }
        }
    });

    Ok(EphemeralClipHandle {
        clip_url,
        served,
        shutdown,
    })
}

async fn serve_single_clip_http(
    stream: &mut TcpStream,
    expected_path: &str,
    clip_bytes: &[u8],
    content_type: &str,
) -> bool {
    let mut buf = [0_u8; 2048];
    let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf)).await
    else {
        return false;
    };
    let head = String::from_utf8_lossy(&buf[..n]);
    let mut parts = head.lines().next().unwrap_or("").split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");
    let path_ok = path.len() == expected_path.len()
        && bool::from(path.as_bytes().ct_eq(expected_path.as_bytes()));
    if !path_ok || (method != "GET" && method != "HEAD") {
        let _ = stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await;
        return false;
    }
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nAccept-Ranges: none\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        clip_bytes.len()
    );
    if stream.write_all(header.as_bytes()).await.is_err() {
        return false;
    }
    if method == "GET" && stream.write_all(clip_bytes).await.is_err() {
        return false;
    }
    let _ = stream.flush().await;
    method == "GET"
}

/// Plays a synthesized audio clip on a LAN Google Home / Nest / Chromecast speaker (`cast://ip[:port]`).
pub async fn cast_audio_to_url(cast_url: &str, clip: SynthesizedClip) -> Result<()> {
    let (ip, port) = parse_cast_url(cast_url)?;
    cast_audio_clip(ip, port, clip).await
}

/// Plays `clip` on the LAN Cast v2 device at `(target_ip, target_port)`.
pub async fn cast_audio_clip(
    target_ip: IpAddr,
    target_port: u16,
    clip: SynthesizedClip,
) -> Result<()> {
    if !is_allowed_cast_ip(target_ip, cfg!(test)) {
        bail!("refusing to connect Cast v2 to non-LAN IP {target_ip}");
    }
    let content_type = clip.content_type;
    let clip_server = start_ephemeral_clip_server(target_ip, target_port, clip).await?;

    let tcp = tokio::time::timeout(
        CAST_CONNECT_TIMEOUT,
        TcpStream::connect(SocketAddr::new(target_ip, target_port)),
    )
    .await
    .context("Cast TCP connect timed out")?
    .with_context(|| format!("connecting to Cast speaker {target_ip}:{target_port}"))?;
    let server_name = ServerName::from(target_ip);
    let connector = build_cast_tls_connector()?;
    let mut tls = tokio::time::timeout(CAST_CONNECT_TIMEOUT, connector.connect(server_name, tcp))
        .await
        .context("Cast TLS handshake timed out")?
        .context("Cast TLS handshake failed")?;

    // 1. Connect to receiver-0 and launch Default Media Receiver.
    write_cast_frame(
        &mut tls,
        &CastMessage::new(
            SENDER_ID,
            "receiver-0",
            NS_CONNECTION,
            r#"{"type":"CONNECT"}"#,
        ),
    )
    .await?;
    write_cast_frame(
        &mut tls,
        &CastMessage::new(
            SENDER_ID,
            "receiver-0",
            NS_RECEIVER,
            serde_json::json!({
                "type": "LAUNCH",
                "appId": DEFAULT_MEDIA_RECEIVER_APP_ID,
                "requestId": 1,
            })
            .to_string(),
        ),
    )
    .await?;

    // 2. Wait for RECEIVER_STATUS with Default Media Receiver transportId.
    let transport_id = wait_for_media_transport_id(&mut tls).await?;

    // 3. Connect to the media transport and LOAD our ephemeral LAN clip URL.
    write_cast_frame(
        &mut tls,
        &CastMessage::new(
            SENDER_ID,
            &transport_id,
            NS_CONNECTION,
            r#"{"type":"CONNECT"}"#,
        ),
    )
    .await?;
    let load_payload = serde_json::json!({
        "type": "LOAD",
        "requestId": 2,
        "autoplay": true,
        "media": {
            "contentId": clip_server.clip_url,
            "streamType": "BUFFERED",
            "contentType": content_type,
        }
    });
    write_cast_frame(
        &mut tls,
        &CastMessage::new(SENDER_ID, &transport_id, NS_MEDIA, load_payload.to_string()),
    )
    .await?;

    // 4. Keep the ephemeral clip server alive until the speaker fetches the audio (or timeout).
    let _ = tokio::time::timeout(CAST_PLAYBACK_HOLD_TIMEOUT, clip_server.served.notified()).await;
    debug!(speaker = %target_ip, "Cast announcement clip delivered to speaker");
    Ok(())
}

async fn wait_for_media_transport_id<S>(stream: &mut S) -> Result<String>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let deadline = tokio::time::Instant::now() + CAST_LAUNCH_TIMEOUT;
    loop {
        let now = tokio::time::Instant::now();
        let Some(remaining) = deadline.checked_duration_since(now) else {
            bail!("timed out waiting for Cast media receiver transportId");
        };
        let msg = tokio::time::timeout(remaining, read_cast_frame(stream))
            .await
            .context("timed out reading Cast RECEIVER_STATUS")??;
        if msg.namespace == NS_HEARTBEAT && msg.payload_utf8.contains("\"PING\"") {
            let _ = write_cast_frame(
                stream,
                &CastMessage::new(
                    SENDER_ID,
                    &msg.source_id,
                    NS_HEARTBEAT,
                    r#"{"type":"PONG"}"#,
                ),
            )
            .await;
            continue;
        }
        if msg.namespace != NS_RECEIVER {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&msg.payload_utf8)
            && val["type"] == "RECEIVER_STATUS"
            && let Some(apps) = val["status"]["applications"].as_array()
        {
            for app in apps {
                if app["appId"] == DEFAULT_MEDIA_RECEIVER_APP_ID
                    && let Some(tid) = app["transportId"].as_str().filter(|s| !s.is_empty())
                {
                    return Ok(tid.to_owned());
                }
            }
        }
    }
}
