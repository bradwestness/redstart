//! Shared O(N) Markdown link destination & HTTP autolink scanner.
//!
//! Byte-indexed internally in Rust with UTF-16 offset conversion at the `UniFFI` boundary
//! so Kotlin (`String` / UTF-16) and Swift (`NSString` / UTF-16) slice identically on all Unicode.

use std::collections::HashMap;

/// Parsed link destination plus its exclusive end offset (UTF-16 code units across `UniFFI`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreParsedLinkDestination {
    pub url: String,
    pub end_exclusive_utf16: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ByteLinkDestination {
    pub(crate) url: String,
    pub(crate) end_exclusive: usize,
}

#[derive(Default)]
pub(crate) struct InlineLinkScanCache {
    pub(crate) paren_match: HashMap<usize, isize>,
    pub(crate) bare_url_run_start: Option<usize>,
    pub(crate) bare_url_run_end: usize,
    pub(crate) bare_url_run_last_non_trim: isize,
}

const BARE_URL_PREFIX_CHARS: &[char] = &[
    ' ', '\t', '\r', '\n', '(', '[', '{', ':', ',', ';', '"', '\'', '—', '–',
];
const BARE_URL_STOP_CHARS: &[char] = &['<', '>', '"', '\'', '`', '\\'];
const BARE_URL_TRAILING_PUNCT: &[char] = &['.', ',', ';', ':', '!', '?'];
const BARE_URL_TRIM_CANDIDATES: &[char] = &['.', ',', ';', ':', '!', '?', ')', ']', '}'];

fn is_bare_url_char(ch: char) -> bool {
    !ch.is_whitespace() && !ch.is_control() && !BARE_URL_STOP_CHARS.contains(&ch)
}

fn http_scheme_len(s: &str) -> usize {
    if s.len() >= 8 && s.as_bytes()[..8].eq_ignore_ascii_case(b"https://") {
        8
    } else if s.len() >= 7 && s.as_bytes()[..7].eq_ignore_ascii_case(b"http://") {
        7
    } else {
        0
    }
}

fn is_valid_http_authority(authority: &str) -> bool {
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
    if host_port.is_empty() {
        return false;
    }
    if host_port.starts_with('[') {
        return host_port.find(']').is_some_and(|idx| idx > 1);
    }
    let host = host_port.rsplit_once(':').map_or(host_port, |(h, _)| h);
    let bad_dots =
        host.is_empty() || host.starts_with('.') || host.ends_with('.') || host.contains("..");
    !bad_dots && (host.eq_ignore_ascii_case("localhost") || host.contains('.'))
}

/// Converts a UTF-16 code-unit index in `s` into a UTF-8 byte offset, or `None` if out of bounds
/// or splitting a surrogate pair.
pub(crate) fn utf16_to_byte_offset(s: &str, target_utf16: usize) -> Option<usize> {
    let mut utf16 = 0usize;
    for (byte_idx, ch) in s.char_indices() {
        if utf16 == target_utf16 {
            return Some(byte_idx);
        }
        utf16 += ch.len_utf16();
        if utf16 > target_utf16 {
            return None;
        }
    }
    if utf16 == target_utf16 {
        Some(s.len())
    } else {
        None
    }
}

/// Converts a UTF-8 byte offset (must be a char boundary) into a UTF-16 code-unit offset.
pub(crate) fn byte_to_utf16_offset(s: &str, byte_idx: usize) -> u32 {
    let count: usize = s[..byte_idx].chars().map(char::len_utf16).sum();
    u32::try_from(count).unwrap_or(u32::MAX)
}

/// Returns `true` for safe `http://`, `https://`, or `mailto:` URLs with no whitespace/controls.
#[uniffi::export]
#[must_use]
pub fn is_safe_web_link_url(url: &str) -> bool {
    let valid_scheme = (url.len() >= 8 && url.as_bytes()[..8].eq_ignore_ascii_case(b"https://"))
        || (url.len() >= 7 && url.as_bytes()[..7].eq_ignore_ascii_case(b"http://"))
        || (url.len() >= 7 && url.as_bytes()[..7].eq_ignore_ascii_case(b"mailto:"));
    valid_scheme && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Returns `true` for `file:///` links containing no control characters.
#[uniffi::export]
#[must_use]
pub fn is_safe_file_link_url(url: &str) -> bool {
    url.len() >= 8
        && url.as_bytes()[..8].eq_ignore_ascii_case(b"file:///")
        && !url.chars().any(char::is_control)
}

/// Validates and trims an HTTP(S) autolink URL with valid host authority and no stop characters.
#[uniffi::export]
#[must_use]
pub fn safe_auto_link_http_url(raw: &str) -> Option<String> {
    let u = raw.trim();
    let scheme_len = http_scheme_len(u);
    if scheme_len == 0
        || u.chars()
            .any(|c| c.is_whitespace() || c.is_control() || BARE_URL_STOP_CHARS.contains(&c))
    {
        return None;
    }
    let after_scheme = &u[scheme_len..];
    let auth_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let authority = &after_scheme[..auth_end];
    if is_valid_http_authority(authority) {
        Some(u.to_owned())
    } else {
        None
    }
}

pub(crate) fn parse_angle_auto_link_url_bytes(
    line: &str,
    start: usize,
) -> Option<ByteLinkDestination> {
    let tail = line.get(start..)?;
    let after_lt = tail.strip_prefix('<')?;
    if http_scheme_len(after_lt) == 0 {
        return None;
    }
    let mut rel_end = 0usize;
    for (idx, ch) in after_lt.char_indices() {
        if is_bare_url_char(ch) {
            rel_end = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    if !after_lt[rel_end..].starts_with('>') {
        return None;
    }
    let safe = safe_auto_link_http_url(&after_lt[..rel_end])?;
    Some(ByteLinkDestination {
        url: safe,
        end_exclusive: start + 1 + rel_end + 1,
    })
}

/// Parses an `<https://...>` angle-bracket autolink starting at `start_utf16`.
#[uniffi::export]
#[must_use]
pub fn parse_angle_auto_link_url(
    line: &str,
    start_utf16: u32,
) -> Option<CoreParsedLinkDestination> {
    let start = utf16_to_byte_offset(line, start_utf16 as usize)?;
    let parsed = parse_angle_auto_link_url_bytes(line, start)?;
    Some(CoreParsedLinkDestination {
        url: parsed.url,
        end_exclusive_utf16: byte_to_utf16_offset(line, parsed.end_exclusive),
    })
}

fn count_bracket_balances(slice: &str) -> [i32; 3] {
    let mut bal = [0i32; 3];
    for b in slice.bytes() {
        match b {
            b'(' => bal[0] -= 1,
            b')' => bal[0] += 1,
            b'[' => bal[1] -= 1,
            b']' => bal[1] += 1,
            b'{' => bal[2] -= 1,
            b'}' => bal[2] += 1,
            _ => {}
        }
    }
    bal
}

fn trim_bare_url_end(line: &str, start: usize, scan_end: usize) -> usize {
    let mut end = scan_end;
    let mut bal: Option<[i32; 3]> = None;
    while end > start {
        let Some(ch) = line[start..end].chars().next_back() else {
            break;
        };
        if BARE_URL_TRAILING_PUNCT.contains(&ch) {
            end -= ch.len_utf8();
            continue;
        }
        let bracket_idx = match ch {
            ')' => Some(0),
            ']' => Some(1),
            '}' => Some(2),
            _ => None,
        };
        if let Some(idx) = bracket_idx {
            let counts = bal.get_or_insert_with(|| count_bracket_balances(&line[start..end]));
            if counts[idx] > 0 {
                counts[idx] -= 1;
                end -= ch.len_utf8();
                continue;
            }
        }
        break;
    }
    end
}

pub(crate) fn parse_bare_http_url_bytes(
    line: &str,
    start: usize,
    cache: Option<&mut InlineLinkScanCache>,
) -> Option<ByteLinkDestination> {
    if start > 0 {
        let prev = line[..start].chars().next_back()?;
        if !BARE_URL_PREFIX_CHARS.contains(&prev) {
            return None;
        }
    }
    let tail = line.get(start..)?;
    let scheme_len = http_scheme_len(tail);
    if scheme_len == 0 {
        return None;
    }

    let (scan_end, last_non_trim) = if let Some(c) = cache.as_deref()
        && c.bare_url_run_start
            .is_some_and(|rs| start >= rs && start < c.bare_url_run_end)
    {
        (c.bare_url_run_end, c.bare_url_run_last_non_trim)
    } else {
        let mut scan = start;
        let mut last_nt: isize = -1;
        for (rel, ch) in tail.char_indices() {
            if !is_bare_url_char(ch) {
                break;
            }
            let abs = start + rel;
            if !BARE_URL_TRIM_CANDIDATES.contains(&ch) {
                last_nt = isize::try_from(abs).unwrap_or(isize::MAX);
            }
            scan = abs + ch.len_utf8();
        }
        if let Some(c) = cache {
            c.bare_url_run_start = Some(start);
            c.bare_url_run_end = scan;
            c.bare_url_run_last_non_trim = last_nt;
        }
        (scan, last_nt)
    };

    let scheme_end = start + scheme_len;
    let auth_slice = &line[scheme_end..scan_end];
    let rel_delim = auth_slice.find(['/', '?', '#']).unwrap_or(auth_slice.len());
    let auth_delim = scheme_end + rel_delim;
    let auth_locked = auth_delim < scan_end
        && (matches!(line.as_bytes()[auth_delim], b'/' | b'#')
            || last_non_trim > isize::try_from(auth_delim).unwrap_or(isize::MAX));
    if auth_locked && !is_valid_http_authority(&line[scheme_end..auth_delim]) {
        return None;
    }
    let end = trim_bare_url_end(line, start, scan_end);
    let safe = safe_auto_link_http_url(&line[start..end])?;
    Some(ByteLinkDestination {
        url: safe,
        end_exclusive: end,
    })
}

/// Parses a bare `http(s)://...` URL starting at `start_utf16` with balanced-paren and
/// trailing-punctuation trimming.
#[uniffi::export]
#[must_use]
pub fn parse_bare_http_url(line: &str, start_utf16: u32) -> Option<CoreParsedLinkDestination> {
    let start = utf16_to_byte_offset(line, start_utf16 as usize)?;
    let parsed = parse_bare_http_url_bytes(line, start, None)?;
    Some(CoreParsedLinkDestination {
        url: parsed.url,
        end_exclusive_utf16: byte_to_utf16_offset(line, parsed.end_exclusive),
    })
}

fn finish_link_destination(
    line: &str,
    raw_url: &str,
    after_url: usize,
    allow_title: bool,
) -> Option<ByteLinkDestination> {
    if line.as_bytes().get(after_url) == Some(&b')') {
        return Some(ByteLinkDestination {
            url: raw_url.to_owned(),
            end_exclusive: after_url + 1,
        });
    }
    if !allow_title {
        return None;
    }
    let tail = line.get(after_url..)?;
    let ws_len: usize = tail
        .chars()
        .take_while(|c| c.is_whitespace())
        .map(char::len_utf8)
        .sum();
    if ws_len == 0 {
        return None;
    }
    let after_ws = after_url + ws_len;
    if line.as_bytes().get(after_ws) != Some(&b'"') {
        return None;
    }
    let close_rel = line[after_ws + 1..].find('"')?;
    let close_q = after_ws + 1 + close_rel;
    if line.as_bytes().get(close_q + 1) == Some(&b')') {
        return Some(ByteLinkDestination {
            url: raw_url.to_owned(),
            end_exclusive: close_q + 2,
        });
    }
    None
}

fn parse_angle_bracket_link_destination(
    line: &str,
    start: usize,
    allow_title: bool,
) -> Option<ByteLinkDestination> {
    let tail = line.get(start + 1..)?;
    for (rel, ch) in tail.char_indices() {
        if matches!(ch, '<' | '\r' | '\n') {
            return None;
        }
        if ch == '>' {
            let inner = tail[..rel].trim();
            if inner.is_empty() {
                return None;
            }
            return finish_link_destination(line, inner, start + 1 + rel + 1, allow_title);
        }
    }
    None
}

fn populate_run_paren_matches(line: &str, open_paren: usize, cache: &mut InlineLinkScanCache) {
    let mut run_start = open_paren;
    for (idx, ch) in line[..open_paren].char_indices().rev() {
        if ch.is_whitespace() {
            break;
        }
        run_start = idx;
    }
    let mut stack: Vec<usize> = Vec::new();
    let mut run_end = line.len();
    for (rel, ch) in line[run_start..].char_indices() {
        if ch.is_whitespace() {
            run_end = run_start + rel;
            break;
        }
        let abs = run_start + rel;
        match ch {
            '(' => stack.push(abs),
            ')' => {
                if let Some(open) = stack.pop() {
                    cache
                        .paren_match
                        .insert(open, isize::try_from(abs).unwrap_or(isize::MAX));
                }
            }
            _ => {}
        }
    }
    if let Some(innermost) = stack.pop() {
        let encoded = if run_end < line.len() {
            -(isize::try_from(run_end).unwrap_or(0) + 2)
        } else {
            -1
        };
        cache.paren_match.insert(innermost, encoded);
    }
    for unmatched in stack {
        cache.paren_match.insert(unmatched, -1);
    }
}

fn find_unbracketed_link_close_paren(
    line: &str,
    open_paren: usize,
    cache: Option<&mut InlineLinkScanCache>,
) -> isize {
    if let Some(c) = cache {
        if let Some(&hit) = c.paren_match.get(&open_paren) {
            return hit;
        }
        populate_run_paren_matches(line, open_paren, c);
        return *c.paren_match.get(&open_paren).unwrap_or(&-1);
    }
    let mut depth = 0usize;
    for (rel, ch) in line[open_paren + 1..].char_indices() {
        let abs = open_paren + 1 + rel;
        if ch.is_whitespace() {
            return if depth == 0 {
                -(isize::try_from(abs).unwrap_or(0) + 2)
            } else {
                -1
            };
        }
        match ch {
            '(' => depth += 1,
            ')' => {
                if depth == 0 {
                    return isize::try_from(abs).unwrap_or(-1);
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    -1
}

pub(crate) fn parse_markdown_link_destination_bytes(
    line: &str,
    open_paren: usize,
    cache: Option<&mut InlineLinkScanCache>,
    allow_title: bool,
) -> Option<ByteLinkDestination> {
    if line.as_bytes().get(open_paren) != Some(&b'(') {
        return None;
    }
    let start = open_paren + 1;
    if start >= line.len() {
        return None;
    }
    if line.as_bytes()[start] == b'<' {
        return parse_angle_bracket_link_destination(line, start, allow_title);
    }
    let matched = find_unbracketed_link_close_paren(line, open_paren, cache);
    if matched >= 0 {
        let end = usize::try_from(matched).ok()?;
        if end <= start {
            return None;
        }
        return Some(ByteLinkDestination {
            url: line[start..end].to_owned(),
            end_exclusive: end + 1,
        });
    }
    if !allow_title || matched == -1 {
        return None;
    }
    let run_end = usize::try_from(-matched - 2).ok()?;
    if run_end <= start {
        return None;
    }
    finish_link_destination(line, &line[start..run_end], run_end, true)
}

/// Parses a `CommonMark` inline link destination starting at `(` (`open_paren_utf16`).
#[uniffi::export]
#[must_use]
pub fn parse_markdown_link_destination(
    line: &str,
    open_paren_utf16: u32,
    allow_title: bool,
) -> Option<CoreParsedLinkDestination> {
    let open = utf16_to_byte_offset(line, open_paren_utf16 as usize)?;
    let parsed = parse_markdown_link_destination_bytes(line, open, None, allow_title)?;
    Some(CoreParsedLinkDestination {
        url: parsed.url,
        end_exclusive_utf16: byte_to_utf16_offset(line, parsed.end_exclusive),
    })
}
