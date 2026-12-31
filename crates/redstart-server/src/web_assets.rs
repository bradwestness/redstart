use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

const PICO_CSS: &str = include_str!("../assets/pico.min.css");
const HTMX_JS: &str = include_str!("../assets/htmx.min.js");
const WEB_CSS: &str = include_str!(concat!(env!("OUT_DIR"), "/web.css"));
const XTERM_JS: &str = include_str!("../assets/vendor/xterm.js");
const XTERM_FIT_JS: &str = include_str!("../assets/vendor/xterm-addon-fit.js");
const XTERM_CSS: &str = include_str!("../assets/vendor/xterm.css");

/// Returns the compiled Redstart Web UI stylesheet bundle (concatenated from `assets/css/*.css`).
#[must_use]
pub const fn web_css_source() -> &'static str {
    WEB_CSS
}

const ENTRY_TS_MODULE: &str = "ui";

macro_rules! ts_modules {
    ($($stem:literal),* $(,)?) => {
        &[
            $(
                (
                    $stem,
                    include_str!(concat!(env!("OUT_DIR"), "/web_js/", $stem, ".js")),
                ),
            )*
        ]
    };
}

/// Vanilla TypeScript ES modules compiled to JS at build time by `build.rs` (via `oxc`).
const TS_MODULES: &[(&str, &str)] = ts_modules![
    "agent_hub",
    "api",
    "attachments",
    "attention",
    "catalog_rev",
    "changes_panel",
    "changes_pill",
    "changes_poll",
    "code_fold",
    "code_viewer",
    "commands",
    "composer",
    "composer_markdown",
    "composer_wrap",
    "config_popover",
    "dir_browser",
    "diff_expand",
    "diff_parse",
    "diff_review",
    "diff_split",
    "diff_table",
    "dom",
    "dynamic_panels",
    "effect_slots",
    "elicitation",
    "elicitation_card",
    "external_cli_banner",
    "fleet",
    "fleet_attention_badge",
    "fleet_matrix",
    "fleet_ops",
    "fleet_update",
    "git_actions",
    "git_actions_dialogs",
    "git_visuals",
    "highlight",
    "highlight_cache",
    "history",
    "host_stats",
    "inline_review",
    "inline_review_dom",
    "inspector",
    "inspector_files",
    "interactive_state",
    "lsp_badges",
    "markdown",
    "markdown_extras",
    "markdown_inline",
    "markdown_inline_patch",
    "markdown_links",
    "markdown_patch",
    "markdown_stream_heal",
    "mcp_hub",
    "mcp_hub_render",
    "mentions",
    "multi_host_scopes",
    "nudge_dom",
    "nudges",
    "panel_resizers",
    "panel_store",
    "panels_strip",
    "phase3",
    "phase3_composer",
    "plan",
    "prefs",
    "pty_crypto",
    "pty_reconnect",
    "pty_tabs",
    "pty_terminal",
    "pty_xterm",
    "push_prefs",
    "pwa",
    "queue",
    "schedules",
    "schedules_cron",
    "server_update",
    "session_badges",
    "session_handoff",
    "session_store",
    "shared_media",
    "sessions",
    "sidebar_search",
    "smart_launch",
    "snapshot_merge",
    "snapshot_subagents",
    "speaker_scan",
    "state",
    "store",
    "stream_smooth",
    "svg_cards",
    "svg_export",
    "tab_status",
    "timeline",
    "timeline_nodes",
    "timeline_scroll",
    "tool_groups",
    "tool_media",
    "tools",
    "tts",
    "turn_telemetry",
    "turn_telemetry_popover",
    "typography",
    "unified_menu",
    "unified_menu_dom",
    "unified_menu_logic",
    "unified_remote_meta",
    "ui",
    "usage",
    "usage_parse",
    "user_attachments",
    "vdisplay",
    "vdisplay_crypto",
    "vdisplay_frames",
    "vdisplay_pane",
    "vdisplay_view",
    "viewer",
    "voice",
    "workspace_download",
    "workspace_media",
    "worktree_cleanup_dialog",
    "worktree_teleport",
    "worktrees",
    "ws",
    "ws_handshake",
    "ws_messages",
    "ws_reconnect",
];

pub(crate) const MIME_CSS: &str = "text/css; charset=utf-8";
const MIME_JS: &str = "application/javascript; charset=utf-8";

/// Resolved static asset ready to stream with HTTP caching headers.
#[derive(Debug, Clone, Copy)]
pub struct ResolvedAsset {
    pub content_type: &'static str,
    pub body: &'static [u8],
    pub immutable: bool,
}

/// Fingerprinted asset URLs emitted into the Maud Web UI HTML shell.
#[derive(Debug, Clone)]
pub struct AssetUrls {
    pub pico_css: String,
    pub fonts_css: String,
    pub web_css: String,
    pub htmx_js: String,
    pub xterm_css: String,
    pub xterm_js: String,
    pub xterm_fit_js: String,
    /// Safely escaped JSON body for `<script type="importmap">`.
    pub import_map_json: String,
    /// Fingerprinted entry ES module URL (`<script type="module" src="...">`).
    pub entry_module_js: String,
    /// Fingerprinted ES module URLs mapped in `import_map_json`.
    pub ts_module_scripts: Vec<String>,
}

struct AssetManifest {
    pico_css_name: String,
    fonts_css_name: String,
    web_css_name: String,
    htmx_js_name: String,
    xterm_css_name: String,
    xterm_js_name: String,
    xterm_fit_js_name: String,
    ts_module_entries: Vec<(&'static str, String)>,
    entry_module_name: String,
    by_name: HashMap<String, ResolvedAsset>,
}

/// Escapes serialized JSON for safe embedding inside an HTML `<script>` element.
fn escape_json_for_script_tag(raw_json: &str) -> String {
    let mut escaped = String::with_capacity(raw_json.len());
    for ch in raw_json.chars() {
        match ch {
            '<' => escaped.push_str("\\u003c"),
            '>' => escaped.push_str("\\u003e"),
            '&' => escaped.push_str("\\u0026"),
            '\u{2028}' => escaped.push_str("\\u2028"),
            '\u{2029}' => escaped.push_str("\\u2029"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

fn build_import_map_json(base_prefix: &str, entries: &[(&'static str, String)]) -> String {
    let mut imports = BTreeMap::new();
    for (stem, name) in entries {
        imports.insert(
            format!("@rs/{stem}"),
            format!("{base_prefix}/assets/{name}"),
        );
    }
    let payload = serde_json::json!({ "imports": imports });
    let raw = serde_json::to_string(&payload).unwrap_or_else(|_| "{\"imports\":{}}".to_owned());
    escape_json_for_script_tag(&raw)
}

/// Deterministic 64-bit FNV-1a content digest for cache-busting asset filenames.
#[must_use]
const fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut i = 0;
    while i < bytes.len() {
        hash ^= bytes[i] as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        i += 1;
    }
    hash
}

pub(crate) fn fingerprinted_bytes(stem: &str, ext: &str, bytes: &[u8]) -> String {
    let digest = fnv1a64(bytes) & 0x0000_ffff_ffff_ffff;
    format!("{stem}.{digest:012x}.{ext}")
}

fn fingerprinted_name(stem: &str, ext: &str, body: &str) -> String {
    fingerprinted_bytes(stem, ext, body.as_bytes())
}

static MANIFEST: LazyLock<AssetManifest> = LazyLock::new(|| {
    let mut by_name = HashMap::new();

    let pico_css_name = fingerprinted_name("pico", "css", PICO_CSS);
    let fonts_css_name = crate::web_fonts::register_assets(&mut by_name);
    let web_css_name = fingerprinted_name("web", "css", WEB_CSS);
    let htmx_js_name = fingerprinted_name("htmx", "js", HTMX_JS);
    let xterm_css_name = fingerprinted_name("xterm", "css", XTERM_CSS);
    let xterm_js_name = fingerprinted_name("xterm", "js", XTERM_JS);
    let xterm_fit_js_name = fingerprinted_name("xterm-fit", "js", XTERM_FIT_JS);

    by_name.insert(
        pico_css_name.clone(),
        ResolvedAsset {
            content_type: MIME_CSS,
            body: PICO_CSS.as_bytes(),
            immutable: true,
        },
    );
    by_name.insert(
        web_css_name.clone(),
        ResolvedAsset {
            content_type: MIME_CSS,
            body: WEB_CSS.as_bytes(),
            immutable: true,
        },
    );
    by_name.insert(
        htmx_js_name.clone(),
        ResolvedAsset {
            content_type: MIME_JS,
            body: HTMX_JS.as_bytes(),
            immutable: true,
        },
    );
    by_name.insert(
        xterm_css_name.clone(),
        ResolvedAsset {
            content_type: MIME_CSS,
            body: XTERM_CSS.as_bytes(),
            immutable: true,
        },
    );
    by_name.insert(
        xterm_js_name.clone(),
        ResolvedAsset {
            content_type: MIME_JS,
            body: XTERM_JS.as_bytes(),
            immutable: true,
        },
    );
    by_name.insert(
        xterm_fit_js_name.clone(),
        ResolvedAsset {
            content_type: MIME_JS,
            body: XTERM_FIT_JS.as_bytes(),
            immutable: true,
        },
    );

    // Preserve legacy unhashed vendor asset aliases for backwards compatibility.
    by_name.insert(
        "pico.min.css".to_owned(),
        ResolvedAsset {
            content_type: MIME_CSS,
            body: PICO_CSS.as_bytes(),
            immutable: false,
        },
    );
    by_name.insert(
        "htmx.min.js".to_owned(),
        ResolvedAsset {
            content_type: MIME_JS,
            body: HTMX_JS.as_bytes(),
            immutable: false,
        },
    );

    let mut ts_module_entries = Vec::with_capacity(TS_MODULES.len());
    let mut entry_module_name = String::new();
    for &(stem, body) in TS_MODULES {
        let name = fingerprinted_name(stem, "js", body);
        by_name.insert(
            name.clone(),
            ResolvedAsset {
                content_type: MIME_JS,
                body: body.as_bytes(),
                immutable: true,
            },
        );
        if stem == ENTRY_TS_MODULE {
            entry_module_name.clone_from(&name);
        }
        ts_module_entries.push((stem, name));
    }

    AssetManifest {
        pico_css_name,
        fonts_css_name,
        web_css_name,
        htmx_js_name,
        xterm_css_name,
        xterm_js_name,
        xterm_fit_js_name,
        ts_module_entries,
        entry_module_name,
        by_name,
    }
});

/// Returns fingerprinted `/assets/...` URLs prefixed with `base_prefix` (`""` or `"/acp"`).
#[must_use]
pub fn urls(base_prefix: &str) -> AssetUrls {
    let m = &*MANIFEST;
    let import_map_json = build_import_map_json(base_prefix, &m.ts_module_entries);
    AssetUrls {
        pico_css: format!("{base_prefix}/assets/{}", m.pico_css_name),
        fonts_css: format!("{base_prefix}/assets/{}", m.fonts_css_name),
        web_css: format!("{base_prefix}/assets/{}", m.web_css_name),
        htmx_js: format!("{base_prefix}/assets/{}", m.htmx_js_name),
        xterm_css: format!("{base_prefix}/assets/{}", m.xterm_css_name),
        xterm_js: format!("{base_prefix}/assets/{}", m.xterm_js_name),
        xterm_fit_js: format!("{base_prefix}/assets/{}", m.xterm_fit_js_name),
        import_map_json,
        entry_module_js: format!("{base_prefix}/assets/{}", m.entry_module_name),
        ts_module_scripts: m
            .ts_module_entries
            .iter()
            .map(|(_, name)| format!("{base_prefix}/assets/{name}"))
            .collect(),
    }
}

/// Looks up a static asset by filename (either fingerprinted or legacy alias).
#[must_use]
pub fn lookup(filename: &str) -> Option<ResolvedAsset> {
    MANIFEST.by_name.get(filename).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprinted_assets_resolve_as_immutable() {
        let asset_urls = urls("");
        assert_ne!(asset_urls.entry_module_js, "");
        assert_ne!(asset_urls.ts_module_scripts, Vec::<String>::new());
        for url in std::iter::once(&asset_urls.pico_css)
            .chain(std::iter::once(&asset_urls.fonts_css))
            .chain(std::iter::once(&asset_urls.web_css))
            .chain(std::iter::once(&asset_urls.htmx_js))
            .chain(std::iter::once(&asset_urls.entry_module_js))
            .chain(asset_urls.ts_module_scripts.iter())
        {
            let name = url.strip_prefix("/assets/").expect("prefixed asset URL");
            let resolved = lookup(name).expect("fingerprinted asset should exist");
            assert!(resolved.immutable, "{name} should be immutable");
            assert!(!resolved.body.is_empty(), "{name} should be non-empty");
        }
    }

    #[test]
    fn import_map_maps_ts_modules_and_escapes_script_breakout() {
        let asset_urls = urls("/acp");
        let parsed: serde_json::Value =
            serde_json::from_str(&asset_urls.import_map_json).expect("valid import map JSON");
        let imports = parsed
            .get("imports")
            .and_then(serde_json::Value::as_object)
            .expect("imports object");
        let diff_parse = imports
            .get("@rs/diff_parse")
            .and_then(serde_json::Value::as_str)
            .expect("@rs/diff_parse entry");
        assert!(diff_parse.starts_with("/acp/assets/diff_parse."));
        assert!(
            std::path::Path::new(diff_parse)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("js"))
        );

        let hostile = urls("</script><script>alert(1)</script>");
        assert!(!hostile.import_map_json.contains("</script>"));
        assert!(!hostile.import_map_json.contains('<'));
        assert!(!hostile.import_map_json.contains('>'));
    }

    #[test]
    fn legacy_vendor_aliases_and_unknown_assets() {
        let pico = lookup("pico.min.css").expect("legacy pico alias");
        assert!(!pico.immutable);
        assert_eq!(pico.content_type, MIME_CSS);

        let htmx = lookup("htmx.min.js").expect("legacy htmx alias");
        assert!(!htmx.immutable);
        assert_eq!(htmx.content_type, MIME_JS);

        assert!(lookup("nonexistent.deadbeef.js").is_none());
    }

    #[test]
    fn fingerprint_changes_when_content_changes() {
        let a = fingerprinted_name("web", "css", "body { color: red; }");
        let b = fingerprinted_name("web", "css", "body { color: blue; }");
        assert_ne!(a, b);
        assert!(a.starts_with("web."));
        assert!(
            std::path::Path::new(&a)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("css"))
        );
    }
}
