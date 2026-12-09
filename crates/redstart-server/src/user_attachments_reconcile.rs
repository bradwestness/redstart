//! Legacy trailer parsing and full-timeline user attachment reconciliation helpers.

use crate::session_reconcile::SnapshotItem;
use crate::user_attachments::{
    MAX_USER_ATTACHMENTS, UserAttachment, label_from_uri, parse_uploaded_file_note, push_attachment,
};

const USER_RECONCILE_LOOKAHEAD: usize = 16;

fn parse_legacy_attached_line(trimmed: &str) -> Vec<UserAttachment> {
    if let Some(att) = parse_uploaded_file_note(trimmed) {
        return vec![att];
    }
    if let Some(inner) = trimmed
        .strip_prefix("[Attached:")
        .and_then(|s| s.strip_suffix(']'))
    {
        return inner
            .split(',')
            .filter_map(|part| {
                let lbl = label_from_uri(part)?;
                UserAttachment::new("file", Some(&lbl), None)
            })
            .take(MAX_USER_ATTACHMENTS)
            .collect();
    }
    if let Some(inner) = trimmed
        .strip_prefix("[Attached ")
        .and_then(|s| s.strip_suffix(']'))
    {
        return label_from_uri(inner)
            .and_then(|lbl| UserAttachment::new("file", Some(&lbl), None))
            .into_iter()
            .collect();
    }
    Vec::new()
}

fn parse_image_count_marker(trimmed: &str) -> Option<usize> {
    if trimmed.eq_ignore_ascii_case("[Image attached]") {
        return Some(1);
    }
    let inner = trimmed.strip_prefix('[')?.strip_suffix(']')?;
    let count_str = inner.strip_suffix(" images attached")?;
    let n: usize = count_str.trim().parse().ok()?;
    (n > 0).then_some(n.min(MAX_USER_ATTACHMENTS))
}

fn is_generic_attachment_count_marker(trimmed: &str) -> bool {
    let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
        return false;
    };
    inner.eq_ignore_ascii_case("1 attachment")
        || inner
            .strip_suffix(" attachments")
            .and_then(|n| n.trim().parse::<usize>().ok())
            .is_some_and(|n| n > 0)
}

fn is_voice_clip_marker(trimmed: &str) -> bool {
    trimmed == "[Voice clip]" || (trimmed.starts_with("[Voice clip · ") && trimmed.ends_with(']'))
}

fn is_attachment_trailer_line(trimmed: &str) -> bool {
    (trimmed.starts_with("[Attached ") && trimmed.ends_with(']'))
        || (trimmed.starts_with("[Attached:") && trimmed.ends_with(']'))
        || parse_image_count_marker(trimmed).is_some()
        || is_generic_attachment_count_marker(trimmed)
        || is_voice_clip_marker(trimmed)
}

fn infer_line_attachments(trimmed: &str) -> Vec<UserAttachment> {
    if let Some(n) = parse_image_count_marker(trimmed) {
        return (0..n)
            .filter_map(|_| UserAttachment::new("image", None, None))
            .collect();
    }
    if is_voice_clip_marker(trimmed) {
        return UserAttachment::new("audio", None, None)
            .into_iter()
            .collect();
    }
    parse_legacy_attached_line(trimmed)
}

fn infer_inline_image_suffix(trimmed: &str) -> Option<usize> {
    if trimmed.ends_with("[Image attached]") && trimmed.len() > "[Image attached]".len() {
        return Some(1);
    }
    None
}

/// Infers attachment descriptors from legacy `raw_json = NULL` user message bodies.
#[must_use]
pub fn infer_legacy_attachments(body: &str) -> Vec<UserAttachment> {
    let mut s = body.trim_end_matches(['\r', '\n']);
    let mut reversed_groups: Vec<Vec<UserAttachment>> = Vec::new();
    loop {
        let (head, last) = match s.rsplit_once('\n') {
            Some((h, l)) => (h, l),
            None => ("", s),
        };
        let trimmed = last.trim();
        let found = infer_line_attachments(trimmed);
        if found.is_empty() {
            if let Some(n) = infer_inline_image_suffix(trimmed) {
                let imgs = (0..n)
                    .filter_map(|_| UserAttachment::new("image", None, None))
                    .collect();
                reversed_groups.push(imgs);
            }
            break;
        }
        reversed_groups.push(found);
        s = head.trim_end_matches('\r');
        if s.is_empty() {
            break;
        }
    }
    let mut out = Vec::new();
    for group in reversed_groups.into_iter().rev() {
        for att in group {
            push_attachment(&mut out, Some(att));
        }
    }
    out
}

/// Strips trailing attachment placeholder/note lines (and inline `[Image attached]` suffixes)
/// for user-message reconciliation across replayed and persisted transcripts.
#[must_use]
pub fn strip_attachment_trailers(body: &str) -> &str {
    let mut s = body.trim_end_matches(['\r', '\n']);
    loop {
        let (head, last) = match s.rsplit_once('\n') {
            Some((h, l)) => (h, l),
            None => ("", s),
        };
        let trimmed = last.trim();
        if is_attachment_trailer_line(trimmed) {
            s = head.trim_end_matches('\r');
            if s.is_empty() {
                return "";
            }
        } else {
            break;
        }
    }
    let trimmed = s.trim();
    if let Some(prefix) = trimmed.strip_suffix("[Image attached]") {
        prefix.trim()
    } else {
        trimmed
    }
}

/// Returns whether two `"user"` [`SnapshotItem`] entries represent the same turn, accounting
/// for attachment-only turns and trailing attachment markers.
#[must_use]
pub fn user_items_match(a: &SnapshotItem, b: &SnapshotItem) -> bool {
    if a.kind != "user" || b.kind != "user" {
        return false;
    }
    let at = a.body.trim();
    let bt = b.body.trim();
    if !at.is_empty() && !bt.is_empty() && at.chars().take(160).eq(bt.chars().take(160)) {
        return true;
    }
    let au = strip_attachment_trailers(&a.body);
    let bu = strip_attachment_trailers(&b.body);
    if !au.is_empty() && !bu.is_empty() {
        return au.chars().take(160).eq(bu.chars().take(160));
    }
    au.is_empty()
        && bu.is_empty()
        && !a.attachments.is_empty()
        && !b.attachments.is_empty()
        && a.attachments[0].kind == b.attachments[0].kind
}

/// Merges richer attachment descriptors and legacy attachment trailers from `persisted` onto
/// `target` for a matched `"user"` snapshot item.
pub fn enrich_user_snapshot_item(target: &mut SnapshotItem, persisted: &SnapshotItem) {
    if target.kind != "user" || persisted.kind != "user" {
        return;
    }
    if persisted.attachments.len() > target.attachments.len()
        || (target.attachments.is_empty() && !persisted.attachments.is_empty())
    {
        target.attachments.clone_from(&persisted.attachments);
    }
    if persisted.body.len() > target.body.len()
        && strip_attachment_trailers(&target.body) == strip_attachment_trailers(&persisted.body)
    {
        target.body.clone_from(&persisted.body);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct UserAnchorScore {
    run_len: usize,
    inv_tail_dist: std::cmp::Reverse<usize>,
    out_idx: usize,
    extra_idx: usize,
}

fn find_best_user_anchor(
    out: &[SnapshotItem],
    out_user_indices: &[usize],
    extra_users: &[&SnapshotItem],
) -> Option<(usize, usize)> {
    let m = out_user_indices.len();
    let n = extra_users.len();
    let mut prev_run = vec![0usize; n];
    let mut cur_run = vec![0usize; n];
    let mut best: Option<(UserAnchorScore, (usize, usize))> = None;

    for (o, &out_idx) in out_user_indices.iter().enumerate() {
        let target = &out[out_idx];
        for (e, cand) in extra_users.iter().enumerate() {
            if user_items_match(target, cand) {
                let run_len = if e > 0 { prev_run[e - 1] + 1 } else { 1 };
                cur_run[e] = run_len;
                let tail_dist = (m - 1 - o).abs_diff(n - 1 - e);
                let score = UserAnchorScore {
                    run_len,
                    inv_tail_dist: std::cmp::Reverse(tail_dist),
                    out_idx: o,
                    extra_idx: e,
                };
                if best.is_none_or(|(best_score, _)| score > best_score) {
                    best = Some((score, (o, e)));
                }
            } else {
                cur_run[e] = 0;
            }
        }
        std::mem::swap(&mut prev_run, &mut cur_run);
        cur_run.fill(0);
    }

    best.map(|(_, pair)| pair)
}

/// Monotonic pass enriching EVERY matched `"user"` item across the entire replayed timeline
/// (including windowed/truncated replays and SQLite-windowed histories where replay has more
/// turns than SQLite) with persisted SQLite attachments.
pub fn enrich_replayed_user_attachments(out: &mut [SnapshotItem], extra: &[SnapshotItem]) {
    let out_user_indices: Vec<usize> = out
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| (item.kind == "user").then_some(idx))
        .collect();
    let extra_users: Vec<&SnapshotItem> = extra.iter().filter(|i| i.kind == "user").collect();
    if out_user_indices.is_empty() || extra_users.is_empty() {
        return;
    }

    let Some((anchor_o, anchor_e)) = find_best_user_anchor(out, &out_user_indices, &extra_users)
    else {
        return;
    };
    enrich_user_snapshot_item(&mut out[out_user_indices[anchor_o]], extra_users[anchor_e]);

    let mut e_back = anchor_e;
    let mut back_misses = 0usize;
    for o in (0..anchor_o).rev() {
        if e_back == 0 || back_misses >= USER_RECONCILE_LOOKAHEAD {
            break;
        }
        let search_start = e_back.saturating_sub(USER_RECONCILE_LOOKAHEAD);
        let target = &mut out[out_user_indices[o]];
        if let Some(rel) = extra_users[search_start..e_back]
            .iter()
            .rposition(|cand| user_items_match(target, cand))
        {
            let matched_e = search_start + rel;
            enrich_user_snapshot_item(target, extra_users[matched_e]);
            e_back = matched_e;
            back_misses = 0;
        } else {
            back_misses += 1;
        }
    }

    let mut e_fwd = anchor_e + 1;
    let mut fwd_misses = 0usize;
    for &out_idx in &out_user_indices[(anchor_o + 1)..] {
        if e_fwd >= extra_users.len() || fwd_misses >= USER_RECONCILE_LOOKAHEAD {
            break;
        }
        let search_end = (e_fwd + USER_RECONCILE_LOOKAHEAD).min(extra_users.len());
        let target = &mut out[out_idx];
        if let Some(rel) = extra_users[e_fwd..search_end]
            .iter()
            .position(|cand| user_items_match(target, cand))
        {
            let matched_e = e_fwd + rel;
            enrich_user_snapshot_item(target, extra_users[matched_e]);
            e_fwd = matched_e + 1;
            fwd_misses = 0;
        } else {
            fwd_misses += 1;
        }
    }
}
