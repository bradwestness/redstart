use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::{Mutex, Semaphore};
use tokio::task::JoinSet;

const MAX_STDIO_LINE_BYTES: usize = 4 * 1024 * 1024;
const MAX_HTTP_BODY_BYTES: usize = 8 * 1024 * 1024;
const MAX_HTTP_RESPONSE_BYTES: usize = MAX_HTTP_BODY_BYTES + 16_384;
const MAX_CONCURRENT_MCP_REQUESTS: usize = 16;
const HTTP_REQUEST_TIMEOUT: Duration = Duration::from_mins(11);
const BUF_SHRINK_THRESHOLD: usize = 64 * 1024;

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
            .take((MAX_HTTP_RESPONSE_BYTES + 1) as u64)
            .read_to_end(&mut raw),
    )
    .await
    .context("timed out waiting for redstart-server MCP HTTP response")??;
    if raw.len() > MAX_HTTP_RESPONSE_BYTES {
        bail!("oversized HTTP response from redstart-server MCP");
    }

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
                let parsed: usize = val
                    .parse()
                    .map_err(|_| anyhow!("invalid Content-Length header in MCP response"))?;
                if let Some(prev) = content_length
                    && prev != parsed
                {
                    bail!("conflicting Content-Length headers in MCP response");
                }
                content_length = Some(parsed);
            }
        }
    }
    let body_slice = &raw[header_end + 4..];
    let body = if is_chunked {
        decode_chunked_body(body_slice)?
    } else if let Some(len) = content_length {
        if len > MAX_HTTP_BODY_BYTES {
            bail!("oversized Content-Length in MCP HTTP response");
        }
        if body_slice.len() < len {
            bail!("truncated MCP HTTP response body");
        }
        body_slice[..len].to_vec()
    } else {
        if body_slice.len() > MAX_HTTP_BODY_BYTES {
            bail!("oversized MCP HTTP response body");
        }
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
        if chunk_len > MAX_HTTP_BODY_BYTES
            || out.len().saturating_add(chunk_len) > MAX_HTTP_BODY_BYTES
        {
            bail!("oversized chunked MCP response");
        }
        let needed = chunk_len
            .checked_add(2)
            .ok_or_else(|| anyhow!("chunk length overflow in MCP response"))?;
        if data.len() < needed {
            bail!("truncated chunked MCP response");
        }
        if &data[chunk_len..needed] != b"\r\n" {
            bail!("malformed chunk terminator in MCP response");
        }
        out.extend_from_slice(&data[..chunk_len]);
        data = &data[needed..];
    }
    Ok(out)
}

fn format_bridge_error_for_id(id: &Value, err: &str) -> Option<String> {
    if id.is_null() {
        return None;
    }
    serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": -32000, "message": err }
    }))
    .ok()
}

fn format_bridge_error(req_line: &str, err: &str) -> Option<String> {
    let val: Value = serde_json::from_str(req_line).ok()?;
    let id = val.get("id")?;
    format_bridge_error_for_id(id, err)
}

fn extract_id_from_prefix(prefix: &[u8]) -> Option<Value> {
    let head = std::str::from_utf8(&prefix[..prefix.len().min(4096)]).ok()?;
    let idx = head.find("\"id\"")?;
    let after_key = head[idx + 4..].trim_start();
    let after_colon = after_key.strip_prefix(':')?.trim_start();
    let mut de = serde_json::Deserializer::from_str(after_colon).into_iter::<Value>();
    let id = de.next()?.ok()?;
    (!id.is_null()).then_some(id)
}

fn format_http_bridge_reply(req_line: &str, res: Result<(u16, Vec<u8>)>) -> Option<String> {
    match res {
        Ok((202 | 204, _)) => None,
        Ok((200..=299, body)) => {
            let s = String::from_utf8_lossy(&body);
            let compact = s.trim();
            if compact.is_empty() {
                None
            } else if let Ok(v) = serde_json::from_str::<Value>(compact) {
                serde_json::to_string(&v).ok()
            } else {
                format_bridge_error(req_line, "invalid JSON response from redstart-server MCP")
            }
        }
        Ok((status, _)) => format_bridge_error(
            req_line,
            &format!("redstart-server MCP returned HTTP {status}"),
        ),
        Err(err) => format_bridge_error(req_line, &err.to_string()),
    }
}

enum BoundedLine {
    Eof,
    Line,
    Oversized(Option<Value>),
}

async fn drain_until_newline<R: tokio::io::AsyncBufRead + Unpin>(reader: &mut R) -> Result<()> {
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok(());
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            reader.consume(pos + 1);
            return Ok(());
        }
        let len = available.len();
        reader.consume(len);
    }
}

async fn read_bounded_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> Result<BoundedLine> {
    if buf.capacity() > BUF_SHRINK_THRESHOLD {
        *buf = Vec::new();
    } else {
        buf.clear();
    }
    let n = reader
        .take((max_bytes + 1) as u64)
        .read_until(b'\n', buf)
        .await?;
    if n == 0 {
        return Ok(BoundedLine::Eof);
    }
    if buf.len() > max_bytes {
        let id = extract_id_from_prefix(buf);
        if !buf.ends_with(b"\n") {
            drain_until_newline(reader).await?;
        }
        *buf = Vec::new();
        return Ok(BoundedLine::Oversized(id));
    }
    Ok(BoundedLine::Line)
}

async fn write_stdout_line(stdout: &Arc<Mutex<tokio::io::Stdout>>, reply: &str) -> Result<()> {
    let mut out = stdout.lock().await;
    out.write_all(reply.as_bytes()).await?;
    out.write_all(b"\n").await?;
    out.flush().await?;
    Ok(())
}

/// Runs a stdio-to-Streamable-HTTP MCP bridge forwarding newline-delimited JSON-RPC frames from
/// stdin to a local loopback `redstart-server` `/mcp` endpoint and writing replies to stdout.
///
/// # Errors
/// Returns an error if `url` is not a valid loopback HTTP URL or if stdout fails.
pub async fn run_mcp_stdio(url: &str) -> Result<()> {
    let endpoint = Arc::new(parse_loopback_http_url(url)?);
    let mut reader = BufReader::new(tokio::io::stdin());
    let stdout = Arc::new(Mutex::new(tokio::io::stdout()));
    let sem = Arc::new(Semaphore::new(MAX_CONCURRENT_MCP_REQUESTS));
    let mut tasks = JoinSet::new();
    let mut buf = Vec::new();

    loop {
        while let Some(res) = tasks.try_join_next() {
            res??;
        }
        match read_bounded_line(&mut reader, &mut buf, MAX_STDIO_LINE_BYTES).await? {
            BoundedLine::Eof => break,
            BoundedLine::Oversized(id) => {
                if let Some(ref req_id) = id
                    && let Some(err_frame) =
                        format_bridge_error_for_id(req_id, "MCP request exceeds maximum line size")
                {
                    write_stdout_line(&stdout, &err_frame).await?;
                }
                continue;
            }
            BoundedLine::Line => {}
        }
        let Ok(raw_str) = std::str::from_utf8(&buf) else {
            continue;
        };
        let trimmed = raw_str.trim();
        if trimmed.is_empty() {
            continue;
        }
        let payload = trimmed.to_owned();
        let permit = Arc::clone(&sem)
            .acquire_owned()
            .await
            .context("mcp-stdio concurrency semaphore closed")?;
        let ep = Arc::clone(&endpoint);
        let out = Arc::clone(&stdout);
        tasks.spawn(async move {
            let _permit = permit;
            let res = post_json_loopback(&ep, payload.as_bytes()).await;
            if let Some(reply) = format_http_bridge_reply(&payload, res) {
                write_stdout_line(&out, &reply).await?;
            }
            Ok::<(), anyhow::Error>(())
        });
    }
    while let Some(res) = tasks.join_next().await {
        res??;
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

    #[test]
    fn rejects_chunk_overflow_missing_crlf_and_truncated_or_bad_content_length() {
        let overflow_chunk =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffffff\r\nabc\r\n";
        assert!(parse_http_response(overflow_chunk).is_err());

        let bad_term =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhelloXX0\r\n\r\n";
        assert!(parse_http_response(bad_term).is_err());

        let truncated = b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n{\"ok\":true}";
        assert!(parse_http_response(truncated).is_err());

        let bad_cl = b"HTTP/1.1 200 OK\r\nContent-Length: nope\r\n\r\n{}";
        assert!(parse_http_response(bad_cl).is_err());

        let conflicting_cl = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 4\r\n\r\n{}";
        assert!(parse_http_response(conflicting_cl).is_err());
    }

    #[test]
    fn converts_non_json_2xx_response_into_jsonrpc_error() {
        let req = r#"{"jsonrpc":"2.0","id":7,"method":"tools/list"}"#;
        let reply = format_http_bridge_reply(req, Ok((200, b"<html>broken</html>".to_vec())))
            .expect("should emit json-rpc error");
        let parsed: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(parsed["id"], 7);
        assert_eq!(parsed["error"]["code"], -32000);
    }

    #[tokio::test]
    async fn bounded_stdin_reader_caps_oversized_lines_and_recovers_next_frame() {
        let oversized = format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":42,\"payload\":\"{}\"}}\n{{\"jsonrpc\":\"2.0\",\"id\":43}}\n",
            "x".repeat(256)
        );
        let mut reader = BufReader::new(oversized.as_bytes());
        let mut buf = Vec::new();

        match read_bounded_line(&mut reader, &mut buf, 64).await.unwrap() {
            BoundedLine::Oversized(Some(id)) => assert_eq!(id, json!(42)),
            _ => panic!("expected oversized line with extracted id"),
        }
        assert!(matches!(
            read_bounded_line(&mut reader, &mut buf, 64).await.unwrap(),
            BoundedLine::Line
        ));
        assert_eq!(
            std::str::from_utf8(&buf).unwrap().trim(),
            r#"{"jsonrpc":"2.0","id":43}"#
        );
    }
}
