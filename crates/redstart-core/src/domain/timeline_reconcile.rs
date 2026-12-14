//! Shared timeline text-overlap merging, user-attachment anchor matching, and session history
//! JSON parsing for mobile clients.

use std::cmp::Ordering;

use serde_json::Value;

use crate::workspace_api_models::CoreActiveTurn;
use crate::workspace_api_parse::{opt_i64, opt_non_blank, opt_str_or};

const USER_RECONCILE_LOOKAHEAD: usize = 16;
const MIN_TEXT_OVERLAP_CHARS: usize = 4;
const MAX_TEXT_OVERLAP_WINDOW: usize = 8_192;
const MAX_HISTORY_ITEMS: usize = 4_096;

/// Minimal user message descriptor for cross-timeline attachment reconciliation.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreUserMatchInput {
    pub body: String,
    pub first_attachment_kind: Option<String>,
}

/// Matched `(out_user_idx, extra_user_idx)` pair returned by [`core_find_user_attachment_matches`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CoreIndexPair {
    pub left: i32,
    pub right: i32,
}

/// Persisted transcript item parsed from `GET /api/sessions/{id}/history`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CorePersistedEvent {
    pub item_key: String,
    pub kind: String,
    pub tool_call_id: Option<String>,
    pub title: Option<String>,
    pub tool_kind: Option<String>,
    pub status: Option<String>,
    pub thought: String,
    pub body: String,
    pub raw_json: Option<String>,
}

/// Parsed response from `GET /api/sessions/{id}/history`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CoreSessionHistory {
    pub session_id: String,
    pub items: Vec<CorePersistedEvent>,
    pub plan_json: Option<String>,
    pub active_turn: Option<CoreActiveTurn>,
}

fn is_positive_ascii_count(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && s.parse::<i32>().is_ok_and(|n| n > 0)
}

fn parse_image_count_marker(trimmed: &str) -> bool {
    if trimmed.eq_ignore_ascii_case("[image attached]") {
        return true;
    }
    let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
        return false;
    };
    let lower = inner.to_ascii_lowercase();
    let Some(before_label) = lower.strip_suffix("images attached") else {
        return false;
    };
    let trimmed_num = before_label.trim_end();
    trimmed_num.len() < before_label.len() && is_positive_ascii_count(trimmed_num)
}

fn is_generic_attachment_count_marker(trimmed: &str) -> bool {
    let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
        return false;
    };
    if inner.eq_ignore_ascii_case("1 attachment") {
        return true;
    }
    let lower = inner.to_ascii_lowercase();
    let Some(before_label) = lower.strip_suffix("attachments") else {
        return false;
    };
    let trimmed_num = before_label.trim_end();
    trimmed_num.len() < before_label.len() && is_positive_ascii_count(trimmed_num)
}

fn is_voice_clip_marker(trimmed: &str) -> bool {
    if trimmed == "[Voice clip]" {
        return true;
    }
    let Some(rest) = trimmed
        .strip_prefix("[Voice clip")
        .and_then(|s| s.strip_suffix(']'))
    else {
        return false;
    };
    let after_ws1 = rest.trim_start();
    if after_ws1.len() == rest.len() {
        return false;
    }
    let Some(after_dot) = after_ws1.strip_prefix('·') else {
        return false;
    };
    let after_ws2 = after_dot.trim_start();
    after_ws2.len() < after_dot.len() && !after_ws2.is_empty() && !after_ws2.contains(']')
}

fn is_attachment_trailer_line(trimmed: &str) -> bool {
    (trimmed.starts_with("[Attached ") && trimmed.ends_with(']'))
        || (trimmed.starts_with("[Attached:") && trimmed.ends_with(']'))
        || parse_image_count_marker(trimmed)
        || is_generic_attachment_count_marker(trimmed)
        || is_voice_clip_marker(trimmed)
}

/// Strips legacy attachment trailer lines (`[Image attached]`, `[Attached ...]`, `[Voice clip...]`)
/// from a user prompt body for stable cross-source matching.
#[uniffi::export]
#[must_use]
pub fn core_strip_attachment_trailers(body: &str) -> String {
    if body.is_empty() {
        return String::new();
    }
    let normalized = body.replace("\r\n", "\n");
    let trimmed_end = normalized.trim_end_matches('\n');
    let lines: Vec<&str> = trimmed_end.split('\n').collect();
    let mut end = lines.len();
    while end > 0 && is_attachment_trailer_line(lines[end - 1].trim()) {
        end -= 1;
    }
    if end == 0 {
        return String::new();
    }
    let joined = lines[..end].join("\n");
    let trimmed = joined.trim();
    if let Some(without) = trimmed.strip_suffix("[Image attached]") {
        without.trim().to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn take_prefix_chars(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => &s[..byte_idx],
        None => s,
    }
}

/// Returns `true` when two user chat items refer to the same logical user turn.
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_user_items_match(
    a_body: &str,
    a_first_attachment_kind: Option<String>,
    b_body: &str,
    b_first_attachment_kind: Option<String>,
) -> bool {
    let at = a_body.trim();
    let bt = b_body.trim();
    if !at.is_empty() && !bt.is_empty() && take_prefix_chars(at, 160) == take_prefix_chars(bt, 160)
    {
        return true;
    }
    let au = core_strip_attachment_trailers(a_body);
    let bu = core_strip_attachment_trailers(b_body);
    if !au.is_empty() && !bu.is_empty() {
        return take_prefix_chars(&au, 160) == take_prefix_chars(&bu, 160);
    }
    au.is_empty()
        && bu.is_empty()
        && a_first_attachment_kind.is_some()
        && a_first_attachment_kind == b_first_attachment_kind
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct AnchorScore {
    run_len: usize,
    tail_dist: usize,
    out_idx: usize,
    extra_idx: usize,
}

impl Ord for AnchorScore {
    fn cmp(&self, other: &Self) -> Ordering {
        self.run_len
            .cmp(&other.run_len)
            .then_with(|| other.tail_dist.cmp(&self.tail_dist))
            .then_with(|| self.out_idx.cmp(&other.out_idx))
            .then_with(|| self.extra_idx.cmp(&other.extra_idx))
    }
}

impl PartialOrd for AnchorScore {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

struct NormalizedUserMatch {
    trimmed_160: String,
    stripped_160: String,
    first_attachment_kind: Option<String>,
}

impl NormalizedUserMatch {
    fn from_input(input: CoreUserMatchInput) -> Self {
        let trimmed_160 = take_prefix_chars(input.body.trim(), 160).to_owned();
        let stripped = core_strip_attachment_trailers(&input.body);
        let stripped_160 = take_prefix_chars(&stripped, 160).to_owned();
        Self {
            trimmed_160,
            stripped_160,
            first_attachment_kind: input.first_attachment_kind,
        }
    }
}

fn normalized_match(a: &NormalizedUserMatch, b: &NormalizedUserMatch) -> bool {
    if !a.trimmed_160.is_empty() && !b.trimmed_160.is_empty() && a.trimmed_160 == b.trimmed_160 {
        return true;
    }
    if !a.stripped_160.is_empty() && !b.stripped_160.is_empty() {
        return a.stripped_160 == b.stripped_160;
    }
    a.stripped_160.is_empty()
        && b.stripped_160.is_empty()
        && a.first_attachment_kind.is_some()
        && a.first_attachment_kind == b.first_attachment_kind
}

/// Computes matched `(out_user_pos, extra_user_pos)` pairs via longest-contiguous-run anchor DP
/// plus bidirectional bounded lookahead (`16` entries).
#[allow(clippy::needless_pass_by_value)]
#[uniffi::export]
#[must_use]
pub fn core_find_user_attachment_matches(
    out_users: Vec<CoreUserMatchInput>,
    extra_users: Vec<CoreUserMatchInput>,
) -> Vec<CoreIndexPair> {
    let m = out_users.len();
    let n = extra_users.len();
    if m == 0 || n == 0 {
        return Vec::new();
    }
    let out_norm: Vec<NormalizedUserMatch> = out_users
        .into_iter()
        .map(NormalizedUserMatch::from_input)
        .collect();
    let extra_norm: Vec<NormalizedUserMatch> = extra_users
        .into_iter()
        .map(NormalizedUserMatch::from_input)
        .collect();
    let mut prev_run = vec![0usize; n];
    let mut cur_run = vec![0usize; n];
    let mut best_score: Option<AnchorScore> = None;
    let mut best_pair: Option<(usize, usize)> = None;

    for (o, target) in out_norm.iter().enumerate() {
        for (e, extra) in extra_norm.iter().enumerate() {
            if !normalized_match(target, extra) {
                cur_run[e] = 0;
                continue;
            }
            let run = if e > 0 { prev_run[e - 1] + 1 } else { 1 };
            cur_run[e] = run;
            let tail_dist = (m - 1 - o).abs_diff(n - 1 - e);
            let score = AnchorScore {
                run_len: run,
                tail_dist,
                out_idx: o,
                extra_idx: e,
            };
            if best_score.is_none_or(|best| score > best) {
                best_score = Some(score);
                best_pair = Some((o, e));
            }
        }
        std::mem::swap(&mut prev_run, &mut cur_run);
        cur_run.fill(0);
    }

    let Some((anchor_o, anchor_e)) = best_pair else {
        return Vec::new();
    };
    let mut pairs = Vec::new();
    if let (Ok(l), Ok(r)) = (i32::try_from(anchor_o), i32::try_from(anchor_e)) {
        pairs.push(CoreIndexPair { left: l, right: r });
    }

    let mut e_back = anchor_e;
    let mut misses = 0usize;
    for o in (0..anchor_o).rev() {
        if e_back == 0 || misses >= USER_RECONCILE_LOOKAHEAD {
            break;
        }
        let search_start = e_back.saturating_sub(USER_RECONCILE_LOOKAHEAD);
        if let Some(matched) = (search_start..e_back)
            .rev()
            .find(|&e| normalized_match(&out_norm[o], &extra_norm[e]))
        {
            if let (Ok(l), Ok(r)) = (i32::try_from(o), i32::try_from(matched)) {
                pairs.push(CoreIndexPair { left: l, right: r });
            }
            e_back = matched;
            misses = 0;
        } else {
            misses += 1;
        }
    }

    let mut e_fwd = anchor_e + 1;
    misses = 0;
    for (o, target) in out_norm.iter().enumerate().skip(anchor_o + 1) {
        if e_fwd >= n || misses >= USER_RECONCILE_LOOKAHEAD {
            break;
        }
        let search_end = (e_fwd + USER_RECONCILE_LOOKAHEAD).min(n);
        if let Some(matched) =
            (e_fwd..search_end).find(|&e| normalized_match(target, &extra_norm[e]))
        {
            if let (Ok(l), Ok(r)) = (i32::try_from(o), i32::try_from(matched)) {
                pairs.push(CoreIndexPair { left: l, right: r });
            }
            e_fwd = matched + 1;
            misses = 0;
        } else {
            misses += 1;
        }
    }
    pairs
}

fn longest_suffix_prefix_overlap_bytes(base: &str, delta: &str) -> (usize, usize) {
    let mut base_tail_starts: Vec<usize> = base
        .char_indices()
        .rev()
        .take(MAX_TEXT_OVERLAP_WINDOW)
        .map(|(byte_idx, _)| byte_idx)
        .collect();
    base_tail_starts.reverse();
    let delta_head_starts: Vec<usize> = delta
        .char_indices()
        .take(MAX_TEXT_OVERLAP_WINDOW + 1)
        .map(|(byte_idx, _)| byte_idx)
        .collect();
    let delta_char_count = delta_head_starts.len().min(MAX_TEXT_OVERLAP_WINDOW);
    let max_chars = base_tail_starts.len().min(delta_char_count);
    for len in (MIN_TEXT_OVERLAP_CHARS..=max_chars).rev() {
        let base_start = base_tail_starts[base_tail_starts.len() - len];
        let delta_end = delta_head_starts.get(len).copied().unwrap_or(delta.len());
        if base[base_start..] == delta[..delta_end] {
            return (len, delta_end);
        }
    }
    (0, 0)
}

/// Deduplicates overlapping streaming text deltas (`existing` + `incoming`) when rejoining an
/// in-flight turn across snapshot + live stream replay.
#[uniffi::export]
#[must_use]
pub fn core_merge_streaming_text(existing: &str, incoming: &str) -> String {
    if incoming.is_empty() {
        return existing.to_owned();
    }
    if existing.is_empty() {
        return incoming.to_owned();
    }
    if existing.ends_with(incoming) {
        return existing.to_owned();
    }
    if incoming.starts_with(existing) {
        return incoming.to_owned();
    }
    let (overlap_chars, delta_byte_end) = longest_suffix_prefix_overlap_bytes(existing, incoming);
    if overlap_chars >= MIN_TEXT_OVERLAP_CHARS {
        format!("{existing}{}", &incoming[delta_byte_end..])
    } else {
        format!("{existing}{incoming}")
    }
}

/// Returns `true` when two streaming chat text buffers overlap or extend one another.
#[uniffi::export]
#[must_use]
pub fn core_streaming_text_overlaps(base: &str, delta: &str) -> bool {
    if base.is_empty() || delta.is_empty() {
        return false;
    }
    base == delta
        || base.starts_with(delta)
        || delta.starts_with(base)
        || base.ends_with(delta)
        || longest_suffix_prefix_overlap_bytes(base, delta).0 >= MIN_TEXT_OVERLAP_CHARS
}

/// Parses a `GET /api/sessions/{id}/history` JSON response into a [`CoreSessionHistory`].
#[uniffi::export]
#[must_use]
pub fn core_parse_session_history(
    raw_json: &str,
    fallback_session_id: &str,
) -> Option<CoreSessionHistory> {
    let obj: Value = serde_json::from_str(raw_json).ok()?;
    if !obj.is_object() {
        return None;
    }
    let items = obj
        .get("items")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .take(MAX_HISTORY_ITEMS)
                .enumerate()
                .filter(|(_, v)| v.is_object())
                .filter_map(|(i, item)| {
                    let kind = opt_non_blank(item, "kind")?;
                    let item_key =
                        opt_non_blank(item, "item_key").unwrap_or_else(|| format!("{kind}-{i}"));
                    Some(CorePersistedEvent {
                        item_key,
                        kind,
                        tool_call_id: opt_non_blank(item, "tool_call_id"),
                        title: opt_non_blank(item, "title"),
                        tool_kind: opt_non_blank(item, "tool_kind"),
                        status: opt_non_blank(item, "status"),
                        thought: opt_str_or(item, "thought", ""),
                        body: opt_str_or(item, "body", ""),
                        raw_json: opt_non_blank(item, "raw_json"),
                    })
                })
                .collect()
        });
    let active_turn = obj
        .get("active_turn")
        .filter(|v| v.is_object())
        .map(|t| CoreActiveTurn {
            agent_id: String::new(),
            session_id: opt_non_blank(t, "session_id")
                .unwrap_or_else(|| fallback_session_id.to_owned()),
            label: opt_non_blank(t, "label").unwrap_or_else(|| "Working…".to_owned()),
            started_at: opt_i64(t, "started_at", 0),
        });
    Some(CoreSessionHistory {
        session_id: opt_non_blank(&obj, "session_id")
            .unwrap_or_else(|| fallback_session_id.to_owned()),
        items,
        plan_json: opt_non_blank(&obj, "plan_json"),
        active_turn,
    })
}
