use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

const MAX_STDIO_LINE_BYTES: usize = 4 * 1024 * 1024;
const MAX_HTTP_BODY_BYTES: usize = 8 * 1024 * 1024;
const HTTP_REQUEST_TIMEOUT: Duration = Duration::from_mins(5);

#[derive(Debug, Clone, PartialEq, Eq)]
struct LoopbackEndpoint {
    host: String,
    port: u16,
    path: String,
    host_header: String,
}

fn parse_loopback_http_url(url: &str) -> Result<LoopbackEndpoint> {
    let rest = url
        .trim()
        .strip_prefix("http://")
        .ok_or_else(|| anyhow!("mcp-stdio only supports loopback http:// URLs"))?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/mcp"),
    };
    if authority.contains('@') || path.contains(['\r', '\n']) {
        bail!("invalid loopback MCP URL");
    }
    let (host, port_str) = if let Some(bracketed) = authority.strip_prefix('[') {
        let end = bracketed
            .find(']')
            .ok_or_else(|| anyhow!("malformed IPv6 host in MCP URL"))?;
        let host = &bracketed[..end];
        let port_str = bracketed[end + 1..]
            .strip_prefix(':')
            .ok_or_else(|| anyhow!("missing port in IPv6 MCP URL"))?;
        (host, port_str)
    } else {
        let (h, p) = authority
            .rsplit_once(':')
            .ok_or_else(|| anyhow!("missing port in loopback MCP URL"))?;
        (h, p)
    };
    let is_loopback = matches!(host, "127.0.0.1" | "localhost" | "::1");
    if !is_loopback {
        bail!("refusing non-loopback MCP URL host: {host}");
    }
    let port: u16 = port_str.parse().context("invalid TCP port in MCP URL")?;
    if port == 0 {
        bail!("MCP URL port must be non-zero");
    }
    let host_header = if host == "::1" {
        format!("[::1]:{port}")
    } else {
        format!("{host}:{port}")
    };
    Ok(LoopbackEndpoint {
        host: host.to_owned(),
        port,
        path: path.to_owned(),
        host_header,
    })
}

async fn post_json_loopback(ep: &LoopbackEndpoint, body: &[u8]) -> Result<(u16, Vec<u8>)> {
    let connect_host = if ep.host == "localhost" {
        "127.0.0.1"
    } else {
        ep.host.as_str()
    };
    let mut stream = tokio::time::timeout(
        Duration::from_secs(10),
        TcpStream::connect((connect_host, ep.port)),
    )
    .await
    .context("timed out connecting to local redstart-server MCP endpoint")?
    .context("failed connecting to local redstart-server MCP endpoint")?;

    let req_head = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        ep.path,
        ep.host_header,
        body.len()
    );
    stream.write_all(req_head.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.flush().await?;

    let mut raw = Vec::new();
    tokio::time::timeout(
        HTTP_REQUEST_TIMEOUT,
        stream
            .take((MAX_HTTP_BODY_BYTES + 16_384) as u64)
            .read_to_end(&mut raw),
    )
    .await
    .context("timed out waiting for redstart-server MCP HTTP response")??;

    parse_http_response(&raw)
}

fn parse_http_response(raw: &[u8]) -> Result<(u16, Vec<u8>)> {
    let header_end = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| anyhow!("malformed HTTP response from MCP server"))?;
    let header_str = std::str::from_utf8(&raw[..header_end])
        .context("non-UTF-8 HTTP response headers from MCP server")?;
    let mut lines = header_str.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| anyhow!("missing HTTP status line"))?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| anyhow!("invalid HTTP status line: {status_line}"))?;

    let mut is_chunked = false;
    let mut content_length: Option<usize> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("transfer-encoding")
                && val.to_ascii_lowercase().contains("chunked")
            {
                is_chunked = true;
            } else if key.eq_ignore_ascii_case("content-length") {
                content_length = val.parse().ok();
            }
        }
    }
    let body_slice = &raw[header_end + 4..];
    let body = if is_chunked {
        decode_chunked_body(body_slice)?
    } else if let Some(len) = content_length {
        body_slice[..body_slice.len().min(len)].to_vec()
    } else {
        body_slice.to_vec()
    };
    Ok((status, body))
}

fn decode_chunked_body(mut data: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let crlf = data
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(|| anyhow!("malformed chunked MCP response"))?;
        let size_hex = std::str::from_utf8(&data[..crlf])?
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let chunk_len = usize::from_str_radix(size_hex, 16)
            .with_context(|| format!("invalid chunk length: {size_hex}"))?;
        data = &data[crlf + 2..];
        if chunk_len == 0 {
            break;
        }
        if data.len() < chunk_len + 2 || out.len().saturating_add(chunk_len) > MAX_HTTP_BODY_BYTES {
            bail!("truncated or oversized chunked MCP response");
        }
        out.extend_from_slice(&data[..chunk_len]);
        data = &data[chunk_len + 2..];
    }
    Ok(out)
}

fn format_bridge_error(req_line: &str, err: &str) -> Option<String> {
    let val: Value = serde_json::from_str(req_line).ok()?;
    let id = val.get("id").filter(|v| !v.is_null())?;
    serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": -32000, "message": err }
    }))
    .ok()
}

/// Runs a stdio-to-Streamable-HTTP MCP bridge forwarding newline-delimited JSON-RPC frames from
/// stdin to a local loopback `redstart-server` `/mcp` endpoint and writing replies to stdout.
///
/// # Errors
/// Returns an error if `url` is not a valid loopback HTTP URL or if stdout fails.
pub async fn run_mcp_stdio(url: &str) -> Result<()> {
    let endpoint = parse_loopback_http_url(url)?;
    let mut reader = BufReader::new(tokio::io::stdin());
    let mut stdout = tokio::io::stdout();
    let mut buf = Vec::new();

    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf).await?;
        if n == 0 {
            break;
        }
        if buf.len() > MAX_STDIO_LINE_BYTES {
            continue;
        }
        let Ok(raw_str) = std::str::from_utf8(&buf) else {
            continue;
        };
        let trimmed = raw_str.trim();
        if trimmed.is_empty() {
            continue;
        }
        let out_line = match post_json_loopback(&endpoint, trimmed.as_bytes()).await {
            Ok((202 | 204, _)) => None,
            Ok((200..=299, body)) => {
                let s = String::from_utf8_lossy(&body);
                let compact = s.trim();
                if compact.is_empty() {
                    None
                } else if let Ok(v) = serde_json::from_str::<Value>(compact) {
                    serde_json::to_string(&v).ok()
                } else {
                    Some(compact.replace(['\r', '\n'], " "))
                }
            }
            Ok((status, _)) => format_bridge_error(
                trimmed,
                &format!("redstart-server MCP returned HTTP {status}"),
            ),
            Err(err) => format_bridge_error(trimmed, &err.to_string()),
        };
        if let Some(reply) = out_line {
            stdout.write_all(reply.as_bytes()).await?;
            stdout.write_all(b"\n").await?;
            stdout.flush().await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_loopback_urls_and_rejects_remote_hosts() {
        let ep = parse_loopback_http_url("http://127.0.0.1:9123/mcp").unwrap();
        assert_eq!(ep.host, "127.0.0.1");
        assert_eq!(ep.port, 9123);
        assert_eq!(ep.path, "/mcp");

        let v6 = parse_loopback_http_url("http://[::1]:9124/mcp").unwrap();
        assert_eq!(v6.host, "::1");
        assert_eq!(v6.host_header, "[::1]:9124");

        assert!(parse_loopback_http_url("https://127.0.0.1:9123/mcp").is_err());
        assert!(parse_loopback_http_url("http://example.com:9123/mcp").is_err());
        assert!(parse_loopback_http_url("http://100.64.0.1:9123/mcp").is_err());
    }

    #[test]
    fn decodes_chunked_and_content_length_http_responses() {
        let raw_chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        let (status, body) = parse_http_response(raw_chunked).unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, b"hello world");

        let raw_202 = b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n";
        let (status2, body2) = parse_http_response(raw_202).unwrap();
        assert_eq!(status2, 202);
        assert_eq!(body2.len(), 0);
    }
}
