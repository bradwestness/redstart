use std::collections::HashMap;
use std::sync::LazyLock;

const PICO_CSS: &str = include_str!("../assets/pico.min.css");
const HTMX_JS: &str = include_str!("../assets/htmx.min.js");
const WEB_CSS: &str = include_str!("../assets/web.css");

const JS_MODULES: &[(&str, &str)] = &[
    ("state", include_str!("../assets/js/state.js")),
    ("tab_status", include_str!("../assets/js/tab_status.js")),
    ("diff_parse", include_str!("../assets/js/diff_parse.js")),
    ("highlight", include_str!("../assets/js/highlight.js")),
    ("svg_cards", include_str!("../assets/js/svg_cards.js")),
    (
        "markdown_extras",
        include_str!("../assets/js/markdown_extras.js"),
    ),
    ("markdown", include_str!("../assets/js/markdown.js")),
    ("plan", include_str!("../assets/js/plan.js")),
    ("usage", include_str!("../assets/js/usage.js")),
    ("tool_groups", include_str!("../assets/js/tool_groups.js")),
    ("timeline", include_str!("../assets/js/timeline.js")),
    ("tool_media", include_str!("../assets/js/tool_media.js")),
    (
        "workspace_media",
        include_str!("../assets/js/workspace_media.js"),
    ),
    ("tools", include_str!("../assets/js/tools.js")),
    ("sessions", include_str!("../assets/js/sessions.js")),
    (
        "snapshot_merge",
        include_str!("../assets/js/snapshot_merge.js"),
    ),
    ("history", include_str!("../assets/js/history.js")),
    ("viewer", include_str!("../assets/js/viewer.js")),
    ("host_stats", include_str!("../assets/js/host_stats.js")),
    ("inspector", include_str!("../assets/js/inspector.js")),
    ("schedules", include_str!("../assets/js/schedules.js")),
    ("mentions", include_str!("../assets/js/mentions.js")),
    ("commands", include_str!("../assets/js/commands.js")),
    ("queue", include_str!("../assets/js/queue.js")),
    ("elicitation", include_str!("../assets/js/elicitation.js")),
    ("phase3", include_str!("../assets/js/phase3.js")),
    ("ws_messages", include_str!("../assets/js/ws_messages.js")),
    (
        "server_update",
        include_str!("../assets/js/server_update.js"),
    ),
    ("ws", include_str!("../assets/js/ws.js")),
    ("voice", include_str!("../assets/js/voice.js")),
    ("prefs", include_str!("../assets/js/prefs.js")),
    ("composer", include_str!("../assets/js/composer.js")),
    ("ui", include_str!("../assets/js/ui.js")),
];

const MIME_CSS: &str = "text/css; charset=utf-8";
const MIME_JS: &str = "application/javascript; charset=utf-8";

/// Resolved static asset ready to stream with HTTP caching headers.
#[derive(Debug, Clone, Copy)]
pub struct ResolvedAsset {
    pub content_type: &'static str,
    pub body: &'static str,
    pub immutable: bool,
}

/// Fingerprinted asset URLs emitted into the Maud Web UI HTML shell.
#[derive(Debug, Clone)]
pub struct AssetUrls {
    pub pico_css: String,
    pub web_css: String,
    pub htmx_js: String,
    pub app_scripts: Vec<String>,
}

struct AssetManifest {
    pico_css_name: String,
    web_css_name: String,
    htmx_js_name: String,
    app_script_names: Vec<String>,
    by_name: HashMap<String, ResolvedAsset>,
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

fn fingerprinted_name(stem: &str, ext: &str, body: &str) -> String {
    let digest = fnv1a64(body.as_bytes()) & 0x0000_ffff_ffff_ffff;
    format!("{stem}.{digest:012x}.{ext}")
}

static MANIFEST: LazyLock<AssetManifest> = LazyLock::new(|| {
    let mut by_name = HashMap::new();

    let pico_css_name = fingerprinted_name("pico", "css", PICO_CSS);
    let web_css_name = fingerprinted_name("web", "css", WEB_CSS);
    let htmx_js_name = fingerprinted_name("htmx", "js", HTMX_JS);

    by_name.insert(
        pico_css_name.clone(),
        ResolvedAsset {
            content_type: MIME_CSS,
            body: PICO_CSS,
            immutable: true,
        },
    );
    by_name.insert(
        web_css_name.clone(),
        ResolvedAsset {
            content_type: MIME_CSS,
            body: WEB_CSS,
            immutable: true,
        },
    );
    by_name.insert(
        htmx_js_name.clone(),
        ResolvedAsset {
            content_type: MIME_JS,
            body: HTMX_JS,
            immutable: true,
        },
    );

    // Preserve legacy unhashed vendor asset aliases for backwards compatibility.
    by_name.insert(
        "pico.min.css".to_owned(),
        ResolvedAsset {
            content_type: MIME_CSS,
            body: PICO_CSS,
            immutable: false,
        },
    );
    by_name.insert(
        "htmx.min.js".to_owned(),
        ResolvedAsset {
            content_type: MIME_JS,
            body: HTMX_JS,
            immutable: false,
        },
    );

    let mut app_script_names = Vec::with_capacity(JS_MODULES.len());
    for &(stem, body) in JS_MODULES {
        let name = fingerprinted_name(stem, "js", body);
        by_name.insert(
            name.clone(),
            ResolvedAsset {
                content_type: MIME_JS,
                body,
                immutable: true,
            },
        );
        app_script_names.push(name);
    }

    AssetManifest {
        pico_css_name,
        web_css_name,
        htmx_js_name,
        app_script_names,
        by_name,
    }
});

/// Returns fingerprinted `/assets/...` URLs prefixed with `base_prefix` (`""` or `"/acp"`).
#[must_use]
pub fn urls(base_prefix: &str) -> AssetUrls {
    let m = &*MANIFEST;
    AssetUrls {
        pico_css: format!("{base_prefix}/assets/{}", m.pico_css_name),
        web_css: format!("{base_prefix}/assets/{}", m.web_css_name),
        htmx_js: format!("{base_prefix}/assets/{}", m.htmx_js_name),
        app_scripts: m
            .app_script_names
            .iter()
            .map(|name| format!("{base_prefix}/assets/{name}"))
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
        for url in std::iter::once(&asset_urls.pico_css)
            .chain(std::iter::once(&asset_urls.web_css))
            .chain(std::iter::once(&asset_urls.htmx_js))
            .chain(asset_urls.app_scripts.iter())
        {
            let name = url.strip_prefix("/assets/").expect("prefixed asset URL");
            let resolved = lookup(name).expect("fingerprinted asset should exist");
            assert!(resolved.immutable, "{name} should be immutable");
            assert!(!resolved.body.is_empty(), "{name} should be non-empty");
        }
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
