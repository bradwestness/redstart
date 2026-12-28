use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use serde::Serialize;
use sha2::{Digest, Sha256};
use syntect::parsing::{ParseState, ScopeStack, SyntaxSet};
use tokio::sync::Semaphore;

use crate::highlight_dialects::{
    DialectEnrichment, classify_scope_stack, push_dialect_enriched_slice, resolve_syntax,
    tokenize_toml_line,
};
use crate::highlight_diff::looks_like_unified_diff;
pub use crate::highlight_diff::{highlight_unified_diff, highlight_unified_diff_with_language};
use crate::highlight_folds::compute_source_folds;
use crate::highlight_terrane::tokenize_terrane_line;
use crate::highlight_terrane_spec::{TerraneSpecFence, tokenize_terrane_spec_line};

/// Maximum input source bytes accepted for semantic syntax highlighting (256 KiB).
pub const MAX_HIGHLIGHT_BYTES: usize = 256 * 1024;
/// Maximum lines semantically tokenized per document.
pub const MAX_HIGHLIGHT_LINES: usize = 6_000;
/// Maximum UTF-8 bytes tokenized per individual line (guards minified bundles against regex backtracking).
pub(crate) const MAX_LINE_TOKENIZE_BYTES: usize = 2_048;
/// Maximum spans emitted per line.
const MAX_SPANS_PER_LINE: usize = 256;
const MAX_HIGHLIGHT_CACHE_ENTRIES: usize = 256;
const MAX_HIGHLIGHT_CACHE_BYTES: usize = 8 * 1024 * 1024;
/// Shared concurrency cap for CPU-intensive `syntect` lexing across HTTP and workspace endpoints.
pub(crate) static HIGHLIGHT_SEMAPHORE: Semaphore = Semaphore::const_new(4);
/// Maximum queue wait time for `/api/highlight` before returning `503 Service Unavailable`.
pub(crate) const HIGHLIGHT_QUEUE_TIMEOUT: Duration = Duration::from_secs(5);
/// Shorter queue wait budget for optional inline workspace/diff/commit highlights so previews
/// degrade quickly to unhighlighted text rather than tripping client read timeouts.
pub(crate) const INLINE_HIGHLIGHT_QUEUE_TIMEOUT: Duration = Duration::from_millis(1_200);

/// Stable semantic token kind identifiers shared across host, Web UI, and Android.
/// Clients style these locally with their active theme; unknown future kinds fall back to `PLAIN`.
pub mod token_kind {
    pub const PLAIN: u32 = 0;
    pub const KEYWORD: u32 = 1;
    pub const TYPE: u32 = 2;
    pub const STRING: u32 = 3;
    pub const COMMENT: u32 = 4;
    pub const NUMBER: u32 = 5;
    pub const ANNOTATION: u32 = 6;
    pub const PROPERTY: u32 = 7;
    pub const FUNCTION: u32 = 8;
    pub const OPERATOR: u32 = 9;
    pub const DIFF_ADD: u32 = 10;
    pub const DIFF_DEL: u32 = 11;
    pub const DIFF_HUNK: u32 = 12;
    pub const DIFF_META: u32 = 13;
}

/// Stable semantic fold kind identifiers shared across host, Web UI, and Android.
pub mod fold_kind {
    pub const REGION: u32 = 0;
    pub const COMMENT: u32 = 1;
    pub const IMPORTS: u32 = 2;
    pub const HUNK: u32 = 3;
}

/// Compact per-line semantic highlight payload using UTF-16 code-unit offsets `[start, len, kind]`,
/// optional per-line UTF-16 `[start, len]` intraline diff highlights, and optional sorted,
/// well-nested 0-based inclusive fold ranges `[start_line, end_line, kind]`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SemanticHighlight {
    pub language: String,
    pub lines: Vec<Vec<[u32; 3]>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub intraline: Vec<Vec<[u32; 2]>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folds: Vec<[u32; 3]>,
}

pub(crate) static SYNTAX_SET: LazyLock<SyntaxSet> =
    LazyLock::new(SyntaxSet::load_defaults_newlines);

type HighlightCacheKey = [u8; 32];

struct HighlightCache {
    order: VecDeque<HighlightCacheKey>,
    map: HashMap<HighlightCacheKey, Arc<SemanticHighlight>>,
    total_bytes: usize,
}

impl HighlightCache {
    fn new() -> Self {
        Self {
            order: VecDeque::with_capacity(MAX_HIGHLIGHT_CACHE_ENTRIES),
            map: HashMap::with_capacity(MAX_HIGHLIGHT_CACHE_ENTRIES),
            total_bytes: 0,
        }
    }

    fn get(&self, key: &HighlightCacheKey) -> Option<Arc<SemanticHighlight>> {
        self.map.get(key).map(Arc::clone)
    }

    fn approx_bytes(hl: &SemanticHighlight) -> usize {
        let span_count: usize = hl.lines.iter().map(Vec::len).sum();
        let intraline_count: usize = hl.intraline.iter().map(Vec::len).sum();
        hl.language.len()
            + hl.lines.len() * 24
            + span_count * 12
            + hl.intraline.len() * 24
            + intraline_count * 8
            + hl.folds.len() * 12
    }

    fn insert(&mut self, key: HighlightCacheKey, value: Arc<SemanticHighlight>) {
        if self.map.contains_key(&key) {
            return;
        }
        let sz = Self::approx_bytes(&value);
        if sz > MAX_HIGHLIGHT_CACHE_BYTES {
            return;
        }
        while self.order.len() >= MAX_HIGHLIGHT_CACHE_ENTRIES
            || self.total_bytes.saturating_add(sz) > MAX_HIGHLIGHT_CACHE_BYTES
        {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(removed) = self.map.remove(&oldest) {
                self.total_bytes = self
                    .total_bytes
                    .saturating_sub(Self::approx_bytes(&removed));
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(sz);
        self.order.push_back(key);
        self.map.insert(key, value);
    }
}

static HIGHLIGHT_CACHE: LazyLock<Mutex<HighlightCache>> =
    LazyLock::new(|| Mutex::new(HighlightCache::new()));

/// Computes a deterministic SHA-256 cache key for a highlight request.
#[must_use]
pub fn highlight_cache_key(
    language_hint: Option<&str>,
    path_hint: Option<&str>,
    is_diff: bool,
    code: &str,
) -> HighlightCacheKey {
    let mut h = Sha256::new();
    h.update([u8::from(is_diff), 0xf1]);
    if let Some(lang) = language_hint {
        h.update(lang.trim().to_ascii_lowercase().as_bytes());
    }
    h.update([0x00]);
    if let Some(path) = path_hint {
        h.update(path.trim().as_bytes());
    }
    h.update([0x00]);
    h.update(code.as_bytes());
    h.finalize().into()
}

/// Looks up a previously cached highlight result.
#[must_use]
pub fn get_cached_highlight(key: &HighlightCacheKey) -> Option<Arc<SemanticHighlight>> {
    HIGHLIGHT_CACHE.lock().ok().and_then(|g| g.get(key))
}

/// Highlights code or unified diff text into semantic UTF-16 token spans (cached).
#[must_use]
pub fn highlight_cached(
    language_hint: Option<&str>,
    path_hint: Option<&str>,
    is_diff: bool,
    code: &str,
) -> Option<Arc<SemanticHighlight>> {
    if code.len() > MAX_HIGHLIGHT_BYTES {
        return None;
    }
    let key = highlight_cache_key(language_hint, path_hint, is_diff, code);
    if let Some(hit) = get_cached_highlight(&key) {
        return Some(hit);
    }
    let computed = if is_diff || looks_like_unified_diff(language_hint, path_hint, code) {
        highlight_unified_diff_with_language(language_hint, path_hint, code)
    } else {
        highlight_source(language_hint, path_hint, code)
    };
    let shared = Arc::new(computed);
    if let Ok(mut guard) = HIGHLIGHT_CACHE.lock() {
        guard.insert(key, Arc::clone(&shared));
    }
    Some(shared)
}

/// Asynchronous wrapper around [`highlight_cached`] that returns immediately on cache hits
/// and offloads lexing to Tokio's blocking pool on cache misses, degrading quickly to `None`
/// if the shared highlight queue stays saturated past [`INLINE_HIGHLIGHT_QUEUE_TIMEOUT`].
pub async fn highlight_cached_async(
    language_hint: Option<String>,
    path_hint: Option<String>,
    is_diff: bool,
    code: String,
) -> Option<SemanticHighlight> {
    highlight_cached_async_with_timeout(
        language_hint,
        path_hint,
        is_diff,
        code,
        INLINE_HIGHLIGHT_QUEUE_TIMEOUT,
    )
    .await
}

async fn highlight_cached_async_with_timeout(
    language_hint: Option<String>,
    path_hint: Option<String>,
    is_diff: bool,
    code: String,
    queue_timeout: Duration,
) -> Option<SemanticHighlight> {
    if code.len() > MAX_HIGHLIGHT_BYTES {
        return None;
    }
    let key = highlight_cache_key(
        language_hint.as_deref(),
        path_hint.as_deref(),
        is_diff,
        &code,
    );
    if let Some(hit) = get_cached_highlight(&key) {
        return Some((*hit).clone());
    }
    crate::render_svg_export::acquire_and_run_blocking_typed(
        &HIGHLIGHT_SEMAPHORE,
        queue_timeout,
        || get_cached_highlight(&key),
        move || {
            highlight_cached(
                language_hint.as_deref(),
                path_hint.as_deref(),
                is_diff,
                &code,
            )
        },
    )
    .await
    .ok()
    .flatten()
    .map(|arc| (*arc).clone())
}

/// Convenience helper for workspace/git endpoints to highlight non-empty text by path hint.
pub async fn highlight_path_async(
    path_hint: Option<&str>,
    is_diff: bool,
    code: &str,
) -> Option<SemanticHighlight> {
    highlight_path_with_language_async(None, path_hint, is_diff, code).await
}

/// Highlights non-empty text with an optional explicit language hint overriding path detection.
pub async fn highlight_path_with_language_async(
    language_hint: Option<&str>,
    path_hint: Option<&str>,
    is_diff: bool,
    code: &str,
) -> Option<SemanticHighlight> {
    if code.is_empty() {
        return None;
    }
    highlight_cached_async(
        language_hint.map(ToOwned::to_owned),
        path_hint.map(ToOwned::to_owned),
        is_diff,
        code.to_owned(),
    )
    .await
}

/// Highlights a plain source document using `syntect` `TextMate` grammars + dialect enrichments.
#[must_use]
pub fn highlight_source(
    language_hint: Option<&str>,
    path_hint: Option<&str>,
    code: &str,
) -> SemanticHighlight {
    let resolved = resolve_syntax(&SYNTAX_SET, language_hint, path_hint, code);
    let mut state = ParseState::new(resolved.syntax);
    let mut scope_stack = ScopeStack::new();
    let mut spec_fence = TerraneSpecFence::None;
    let raw_lines: Vec<&str> = code
        .split('\n')
        .take(MAX_HIGHLIGHT_LINES)
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let mut lines = Vec::with_capacity(raw_lines.len());
    for &line in &raw_lines {
        let spans = tokenize_line_with_state(
            line,
            &mut state,
            &mut scope_stack,
            resolved.dialect,
            &mut spec_fence,
        );
        lines.push(spans);
    }
    let folds = compute_source_folds(resolved.display_name, &raw_lines, &lines);
    SemanticHighlight {
        language: resolved.display_name.to_owned(),
        lines,
        intraline: Vec::new(),
        folds,
    }
}

pub(crate) fn tokenize_line_with_state(
    line: &str,
    state: &mut ParseState,
    scope_stack: &mut ScopeStack,
    dialect: DialectEnrichment,
    spec_fence: &mut TerraneSpecFence,
) -> Vec<[u32; 3]> {
    if line.is_empty() || line.len() > MAX_LINE_TOKENIZE_BYTES {
        return Vec::new();
    }
    match dialect {
        DialectEnrichment::Toml => return tokenize_toml_line(line),
        DialectEnrichment::Terrane => return tokenize_terrane_line(line),
        DialectEnrichment::TerraneSpec => return tokenize_terrane_spec_line(line, spec_fence),
        DialectEnrichment::None | DialectEnrichment::Kotlin | DialectEnrichment::TypeScript => {}
    }
    let with_nl = format!("{line}\n");
    let Ok(ops) = state.parse_line(&with_nl, &SYNTAX_SET) else {
        return Vec::new();
    };
    let mut out: Vec<[u32; 3]> = Vec::new();
    let mut byte_idx: usize = 0;
    let mut utf16_pos: u32 = 0;

    for (next_byte, op) in ops {
        let clamped = next_byte.min(line.len());
        if clamped > byte_idx && line.is_char_boundary(clamped) {
            let slice = &line[byte_idx..clamped];
            let utf16_len = utf16_units(slice);
            let kind = classify_scope_stack(scope_stack);
            if kind == token_kind::PLAIN {
                push_dialect_enriched_slice(&mut out, dialect, utf16_pos, slice);
            } else {
                push_coalesced(&mut out, utf16_pos, utf16_len, kind);
            }
            utf16_pos = utf16_pos.saturating_add(utf16_len);
            byte_idx = clamped;
        }
        let _ = scope_stack.apply(&op);
    }
    if byte_idx < line.len() && line.is_char_boundary(byte_idx) {
        let slice = &line[byte_idx..];
        let utf16_len = utf16_units(slice);
        let kind = classify_scope_stack(scope_stack);
        if kind == token_kind::PLAIN {
            push_dialect_enriched_slice(&mut out, dialect, utf16_pos, slice);
        } else {
            push_coalesced(&mut out, utf16_pos, utf16_len, kind);
        }
    }
    out
}

pub(crate) fn whole_line_span(line: &str, kind: u32) -> Vec<[u32; 3]> {
    let len = utf16_units(line);
    if len == 0 {
        Vec::new()
    } else {
        vec![[0, len, kind]]
    }
}

pub(crate) fn push_coalesced(out: &mut Vec<[u32; 3]>, start: u32, len: u32, kind: u32) {
    if kind == token_kind::PLAIN || len == 0 || out.len() >= MAX_SPANS_PER_LINE {
        return;
    }
    if let Some(last) = out.last_mut()
        && last[2] == kind
        && last[0].saturating_add(last[1]) == start
    {
        last[1] = last[1].saturating_add(len);
        return;
    }
    out.push([start, len, kind]);
}

pub(crate) fn utf16_units(s: &str) -> u32 {
    u32::try_from(s.encode_utf16().count()).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use super::{
        HIGHLIGHT_QUEUE_TIMEOUT, HIGHLIGHT_SEMAPHORE, INLINE_HIGHLIGHT_QUEUE_TIMEOUT,
        highlight_cached_async, highlight_cached_async_with_timeout,
    };

    #[tokio::test]
    async fn inline_highlight_timeout_is_shorter_than_api_timeout_and_degrades_gracefully() {
        assert!(INLINE_HIGHLIGHT_QUEUE_TIMEOUT < HIGHLIGHT_QUEUE_TIMEOUT);
        assert!(INLINE_HIGHLIGHT_QUEUE_TIMEOUT <= Duration::from_millis(1_500));

        let permits = HIGHLIGHT_SEMAPHORE
            .acquire_many(4)
            .await
            .expect("acquire all highlight permits");
        let unique_code = format!(
            "pub fn degrade_guard_{}() -> u32 {{ 9 }}",
            std::process::id()
        );
        let res = highlight_cached_async_with_timeout(
            Some("rust".to_owned()),
            None,
            false,
            unique_code,
            Duration::from_millis(30),
        )
        .await;
        assert!(
            res.is_none(),
            "saturated highlight queue must degrade gracefully to None after inline budget"
        );
        drop(permits);
    }

    #[tokio::test]
    async fn highlight_cached_async_respects_shared_highlight_semaphore() {
        let permits = HIGHLIGHT_SEMAPHORE
            .acquire_many(4)
            .await
            .expect("acquire all highlight permits");
        let completed = Arc::new(AtomicBool::new(false));
        let done_flag = Arc::clone(&completed);
        let unique_code = format!("pub fn sem_guard_{}() -> u32 {{ 7 }}", std::process::id());
        let handle = tokio::spawn(async move {
            let res =
                highlight_cached_async(Some("rust".to_owned()), None, false, unique_code).await;
            done_flag.store(true, Ordering::SeqCst);
            res
        });
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
        assert!(
            !completed.load(Ordering::SeqCst),
            "highlight_cached_async must wait on HIGHLIGHT_SEMAPHORE when all permits are held"
        );
        drop(permits);
        let hl = handle.await.expect("join").expect("highlight result");
        assert_eq!(hl.language, "Rust");
        assert!(completed.load(Ordering::SeqCst));
    }
}
