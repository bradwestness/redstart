use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use redstart_server::attention::{AttentionCounts, AttentionItem};
use redstart_server::db::{ScheduledTask, ServerDb};
use redstart_server::fleet_aggregate::{
    FleetAttentionItem, FleetInboxResponse, FleetSearchHit, FleetSearchResponse,
};
use redstart_server::host_peers::{
    DiscoveredTailnetHost, HostsOverviewResponse, SavedHostBookmark, SelfHostOverview,
};
use redstart_server::host_routes::render_hosts_list_partial;
use redstart_server::registry::{AgentRegistry, AgentSpec};
use redstart_server::server::{AppState, build_router_with_db};
use redstart_server::web::render_web_ui;
use redstart_server::web_assets;
use redstart_server::web_fleet_partial::{render_fleet_inbox_partial, render_fleet_search_partial};
use redstart_server::web_partials::{
    render_dirs_error_partial, render_dirs_partial, render_dirs_partial_for_host,
    render_git_changes_panel, render_host_panel,
};
use redstart_server::web_schedules::{render_schedule_error, render_schedules_list};
use redstart_server::workspace::{
    DirectoryEntry, DirectoryListResponse, GitFileChange, GitStatusResponse, GpuStats,
    HostStatsResponse,
};
use scraper::{Html, Selector};
use tower::ServiceExt;

fn sel(css: &str) -> Selector {
    Selector::parse(css).expect("valid CSS selector")
}

fn has_ext(path: &str, expected: &str) -> bool {
    std::path::Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(expected))
}

#[test]
#[allow(clippy::too_many_lines)]
fn rendered_web_ui_emits_importmap_module_order_and_htmx_guards() {
    let html = render_web_ui("devbox", "/tmp", "/acp").into_string();
    let doc = Html::parse_document(&html);

    // 1. Shell carries version/API handshake metadata.
    let shell = doc
        .select(&sel("div.rs-shell"))
        .next()
        .expect("rs-shell container");
    assert!(shell.value().attr("data-server-version").is_some());
    assert!(shell.value().attr("data-api-version").is_some());
    assert_eq!(shell.value().attr("data-base-prefix"), Some("/acp"));

    // 2. Inspector panels enforce hx-sync="this:replace".
    for (id, panel) in [
        ("rs-inspector-panel-changes", "changes"),
        ("rs-inspector-panel-history", "history"),
        ("rs-inspector-panel-host", "host"),
    ] {
        let el = doc
            .select(&sel(&format!("#{id}")))
            .next()
            .unwrap_or_else(|| panic!("missing #{id}"));
        assert_eq!(el.value().attr("data-panel"), Some(panel));
        assert_eq!(el.value().attr("hx-sync"), Some("this:replace"));
    }

    // 3. Compat banner and About -> Hosts updates handoff render without duplicate update controls.
    assert!(doc.select(&sel("#rs-compat-banner")).next().is_some());
    assert!(doc.select(&sel("#rs-server-update-box")).next().is_none());
    assert!(
        doc.select(&sel("#rs-about-open-hosts-btn"))
            .next()
            .is_some()
    );

    // 3b. Unified tabless Hosts dialog & multi-host scope bars in Notifications and Tasks.
    assert!(doc.select(&sel("#rs-host-switcher-btn")).next().is_some());
    assert!(doc.select(&sel("#rs-hosts-dialog")).next().is_some());
    assert!(
        doc.select(&sel("#rs-hosts-dialog nav.rs-fleet-tabs"))
            .next()
            .is_none()
    );
    assert!(doc.select(&sel("#rs-fleet-btn")).next().is_none());
    assert!(doc.select(&sel("#rs-fleet-dialog")).next().is_none());
    assert!(doc.select(&sel("#rs-attention-scope-bar")).next().is_some());
    assert!(doc.select(&sel("#rs-sched-scope-bar")).next().is_some());
    let hosts_list = doc
        .select(&sel("#rs-hosts-list"))
        .next()
        .expect("unified hosts list container");
    assert_eq!(
        hosts_list.value().attr("data-hosts-url"),
        Some("/acp/partials/fleet/health")
    );
    // 4. <script type="importmap"> is in <head>, valid JSON, and precedes <script type="module">.
    let importmap = doc
        .select(&sel(r#"head > script[type="importmap"]"#))
        .next()
        .expect("head importmap script");
    let map_json: serde_json::Value =
        serde_json::from_str(&importmap.text().collect::<String>()).expect("valid importmap JSON");
    let imports = map_json
        .get("imports")
        .and_then(serde_json::Value::as_object)
        .expect("importmap imports object");
    assert!(
        imports
            .get("@rs/diff_parse")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|u| u.starts_with("/acp/assets/diff_parse.") && has_ext(u, "js"))
    );
    assert!(
        imports
            .get("@rs/ui")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|u| u.starts_with("/acp/assets/ui.") && has_ext(u, "js"))
    );

    // 5. Only a single <script type="module" src=".../ui.*.js"> entry runs in <body> (no legacy defer scripts).
    let body_scripts: Vec<_> = doc.select(&sel("body > script")).collect();
    assert_eq!(
        body_scripts.len(),
        1,
        "expected a single ES module entry script"
    );
    let entry = body_scripts[0].value();
    assert_eq!(entry.attr("type"), Some("module"));
    assert!(
        entry
            .attr("src")
            .is_some_and(|s| s.starts_with("/acp/assets/ui.") && has_ext(s, "js"))
    );
    assert!(
        doc.select(&sel("script[defer]")).next().is_none(),
        "no legacy classic <script defer> tags should remain"
    );

    // 7. New Session dialog exposes Working Directory input + folder browser directly (not hidden in a collapsed <details>).
    assert!(
        doc.select(&sel("#rs-new-session-form #rs-new-cwd-input"))
            .next()
            .is_some()
    );
    assert!(
        doc.select(&sel("#rs-new-session-form #rs-dir-browser"))
            .next()
            .is_some()
    );
    assert!(
        doc.select(&sel("#rs-new-session-custom-dir"))
            .next()
            .is_none(),
        "Working directory input and folder picker should remain directly visible"
    );

    // 6. PWA manifest, theme-color, apple-touch-icon, and wake-up push preferences controls.
    let manifest_link = doc
        .select(&sel(r#"head > link[rel="manifest"]"#))
        .next()
        .expect("PWA manifest link");
    assert_eq!(
        manifest_link.value().attr("href"),
        Some("/acp/manifest.webmanifest")
    );
    assert!(
        doc.select(&sel(r#"head > meta[name="theme-color"]#rs-theme-color"#))
            .next()
            .is_some()
    );
    assert!(
        doc.select(&sel(r#"head > link[rel="apple-touch-icon"]"#))
            .next()
            .is_some()
    );
    assert!(doc.select(&sel("#rs-pref-push-section")).next().is_some());
    assert!(doc.select(&sel("#rs-pref-push-form")).next().is_some());
    assert!(doc.select(&sel("#rs-pref-pwa-row")).next().is_some());
    assert!(doc.select(&sel("#rs-pref-pwa-install")).next().is_some());
    assert!(imports.contains_key("@rs/push_prefs"));
    assert!(imports.contains_key("@rs/pwa"));
}

#[test]
fn rendered_web_ui_stage3_unified_primary_menu_and_footer_dock() {
    let html = render_web_ui("workstation", "/srv/project", "/acp").into_string();
    let doc = Html::parse_document(&html);
    for id in [
        ".rs-sidebar-dock #rs-host-switcher-btn",
        ".rs-sidebar-dock #rs-mcp-hub-btn",
        ".rs-sidebar-dock #rs-side-schedules-btn",
        ".rs-sidebar-dock #rs-side-prefs-btn",
        "#rs-menu-filter-btn",
        "#rs-menu-filter-popover",
        "#rs-topbar-host-agent",
        "#rs-smart-repos",
        "#rs-smart-agents",
        "#rs-smart-hosts",
        "#rs-new-session-dialog .rs-chips-rail #rs-smart-repos",
        "#rs-new-session-dialog .rs-chips-rail #rs-smart-agents",
        "#rs-new-session-dialog .rs-chips-rail #rs-smart-hosts",
        "#rs-new-session-dialog .rs-chips-rail #rs-recent-cwds",
        "#rs-new-session-dialog .rs-chips-scroll-btn.is-prev svg",
        "#rs-new-session-dialog .rs-chips-scroll-btn.is-next svg",
        "#rs-prefs-dialog #rs-side-pair-btn",
        "#rs-prefs-dialog #rs-about-btn",
    ] {
        assert!(doc.select(&sel(id)).next().is_some(), "missing {id}");
    }
    let filter_tabs: Vec<(&str, bool)> = doc
        .select(&sel("#rs-filter-chips button[data-filter]"))
        .map(|el| {
            (
                el.value().attr("data-filter").unwrap_or(""),
                el.value().classes().any(|c| c == "active"),
            )
        })
        .collect();
    assert_eq!(
        filter_tabs,
        vec![("recent", true), ("all", false), ("pinned", false)],
        "Recent must be the first and default-active session filter chip"
    );
    for removed in [
        ".rs-topbar-actions #rs-mcp-hub-btn",
        "#rs-agent-chips",
        "#rs-search-all-hosts-btn",
    ] {
        assert!(
            doc.select(&sel(removed)).next().is_none(),
            "unexpected {removed}"
        );
    }
}

#[test]
fn maud_git_changes_partial_renders_semantic_icons_and_summary() {
    // Git changes partial emits OOB branch pill, summary bar, semantic icons, and filename-first paths.
    let git_html = render_git_changes_panel(&GitStatusResponse {
        is_repo: true,
        branch: Some("main".to_owned()),
        ahead: 1,
        behind: 0,
        files: vec![
            GitFileChange {
                path: "src/lib.rs".to_owned(),
                status: "M".to_owned(),
                staged: false,
                added: 12,
                removed: 3,
                binary: false,
                generated: false,
                vendored: false,
                old_path: None,
                index_status: None,
                worktree_status: Some("M".to_owned()),
            },
            GitFileChange {
                path: "assets/new.png".to_owned(),
                status: "??".to_owned(),
                staged: false,
                added: 0,
                removed: 0,
                binary: true,
                generated: false,
                vendored: false,
                old_path: None,
                index_status: None,
                worktree_status: Some("?".to_owned()),
            },
        ],
    })
    .into_string();
    let git_doc = Html::parse_fragment(&git_html);
    let branch_pill = git_doc
        .select(&sel(r#"[hx-swap-oob="outerHTML"]#rs-branch-pill"#))
        .next()
        .expect("OOB branch pill");
    assert!(branch_pill.text().collect::<String>().contains("main* 2"));
    let git_hdr = git_doc
        .select(&sel(r#".rs-git-header[data-git-is-repo="1"]"#))
        .next()
        .expect("git header repo metadata");
    assert_eq!(git_hdr.value().attr("data-git-branch"), Some("main"));
    assert_eq!(git_hdr.value().attr("data-git-ahead"), Some("1"));
    assert_eq!(git_hdr.value().attr("data-git-behind"), Some("0"));
    assert!(
        git_doc
            .select(&sel(r#"button.rs-git-branch[data-git-action="branches"]"#))
            .next()
            .is_some(),
        "branch header should be an interactive branches button"
    );
    assert_eq!(
        git_doc
            .select(&sel(".rs-git-summary .rs-diffstat-blocks .rs-diffstat-blk"))
            .count(),
        5,
        "summary bar should render 5 proportional diffstat blocks"
    );
    let diff_rows: Vec<_> = git_doc.select(&sel("[data-preview-diff]")).collect();
    assert_eq!(diff_rows.len(), 2);
    assert_eq!(
        diff_rows[0].value().attr("data-preview-diff"),
        Some("src/lib.rs")
    );
    assert!(
        diff_rows[0]
            .select(&sel(".rs-git-icon.mod svg"))
            .next()
            .is_some()
    );
    assert_eq!(
        diff_rows[0]
            .select(&sel(".rs-file-name"))
            .next()
            .expect("filename span")
            .text()
            .collect::<String>(),
        "lib.rs"
    );
    assert!(
        diff_rows[1]
            .select(&sel(".rs-git-icon.add svg"))
            .next()
            .is_some()
    );
    assert!(diff_rows[1].select(&sel(".rs-diff-bin")).next().is_some());
}

#[test]
fn prefs_five_tab_dialog_and_list_first_schedule_wizard_render() {
    let html = render_web_ui("devbox", "/tmp", "/acp").into_string();
    assert!(
        html.contains("rs-prefs-tabs"),
        "Preferences dialog should render the 5-tab bar"
    );
    let doc = Html::parse_document(&html);
    assert_eq!(
        doc.select(&sel("#rs-prefs-tabs [data-prefs-tab]")).count(),
        5,
        "Preferences should expose General, Display, Alerts, Voice, and Auth tabs"
    );
    for panel in ["general", "display", "alerts", "voice", "auth"] {
        assert_eq!(
            doc.select(&sel(&format!("#rs-prefs-panel-{panel}")))
                .count(),
            1,
            "{panel} preferences panel should exist"
        );
    }
    assert_eq!(
        doc.select(&sel("#rs-prefs-panel-general #rs-pref-enter-send"))
            .count(),
        1,
        "General preferences should expose Send on Enter toggle"
    );
    assert_eq!(
        doc.select(&sel("#rs-prefs-panel-general #rs-pref-tips-enabled"))
            .count(),
        1,
        "General preferences should expose Feature Tips toggle"
    );
    assert_eq!(
        doc.select(&sel("#rs-prefs-panel-general #rs-pref-reset-tips"))
            .count(),
        1,
        "General preferences should expose Reset tips button"
    );
    assert_eq!(
        doc.select(&sel("#rs-prefs-panel-display #rs-theme-chips"))
            .count(),
        1,
        "Display preferences should expose Appearance theme chips"
    );
    assert_eq!(
        doc.select(&sel("#rs-prefs-panel-alerts #rs-pref-notifications"))
            .count(),
        1,
        "Alerts preferences should expose Browser Notifications toggle"
    );
    assert_eq!(
        doc.select(&sel("#rs-prefs-panel-alerts #rs-pref-push-add-toggle"))
            .count(),
        1,
        "Alerts preferences should expose Wake-Up Push Notifications controls"
    );
    assert_eq!(
        doc.select(&sel("#rs-sched-new-btn")).count(),
        1,
        "Scheduled tasks dialog should provide a primary New Task button"
    );
    assert_eq!(
        doc.select(&sel("#rs-schedule-form[hidden]")).count(),
        1,
        "Scheduled tasks wizard should be hidden by default in list-first mode"
    );
    assert_eq!(
        doc.select(&sel("#rs-sched-stepper [data-sched-step]"))
            .count(),
        3,
        "Scheduled tasks wizard should have 3 steps"
    );
}

#[test]
fn maud_htmx_partials_render_valid_dom_structure_and_oob_swaps() {
    // Directory browser partial emits declarative hx-get navigation + OOB path readout.
    let dirs_html = render_dirs_partial(
        &DirectoryListResponse {
            current_dir: "/home/dev/repos".to_owned(),
            parent_dir: Some("/home/dev".to_owned()),
            filter: String::new(),
            exists: true,
            entries: vec![DirectoryEntry {
                name: "redstart".to_owned(),
                path: "/home/dev/repos/redstart".to_owned(),
                is_git_repo: true,
            }],
        },
        "/acp",
        "/home/dev",
    )
    .into_string();
    let dirs_doc = Html::parse_fragment(&dirs_html);
    assert!(
        dirs_doc
            .select(&sel(r#"[hx-get^="/acp/partials/dirs?"]"#))
            .next()
            .is_some()
    );
    assert!(
        dirs_doc
            .select(&sel(r#"[hx-swap-oob="outerHTML"]#rs-dir-current"#))
            .next()
            .is_some()
    );
    assert!(dirs_doc.select(&sel(".rs-git-badge")).next().is_some());

    // Remote-host directory browser partial preserves host_id on hx-get links and #rs-dir-current.
    let remote_html = render_dirs_partial_for_host(
        &DirectoryListResponse {
            current_dir: "/Users/brad/code".to_owned(),
            parent_dir: Some("/Users/brad".to_owned()),
            filter: String::new(),
            exists: true,
            entries: vec![DirectoryEntry {
                name: "redstart".to_owned(),
                path: "/Users/brad/code/redstart".to_owned(),
                is_git_repo: true,
            }],
        },
        "/acp",
        "/var/home/brad/local-should-not-leak",
        Some("mac-studio"),
    )
    .into_string();
    let remote_doc = Html::parse_fragment(&remote_html);
    let remote_cur = remote_doc
        .select(&sel(r#"[hx-swap-oob="outerHTML"]#rs-dir-current"#))
        .next()
        .expect("remote OOB #rs-dir-current");
    assert_eq!(remote_cur.value().attr("data-host-id"), Some("mac-studio"));
    let remote_row = remote_doc
        .select(&sel("button.rs-dir-row"))
        .next()
        .expect("remote dir row");
    assert!(remote_row.value().attr("hx-get").is_some_and(|u| {
        u.starts_with("/acp/partials/dirs?host_id=mac-studio&path=")
            && !u.contains("local-should-not-leak")
    }));

    let err_html =
        render_dirs_error_partial("/Users/brad", "Host offline", Some("mac-studio")).into_string();
    let err_doc = Html::parse_fragment(&err_html);
    let err_cur = err_doc
        .select(&sel("#rs-dir-current"))
        .next()
        .expect("error OOB #rs-dir-current");
    assert_eq!(err_cur.value().attr("data-host-id"), Some("mac-studio"));
    assert_eq!(err_cur.value().attr("data-parent-dir"), Some(""));
}

#[test]
fn maud_host_and_schedules_partials_render_expected_controls() {
    // Host telemetry partial renders structured cards and progress gauges.
    let host_html = render_host_panel(&HostStatsResponse {
        hostname: "homelab".to_owned(),
        os: "linux".to_owned(),
        arch: "x86_64".to_owned(),
        uptime_secs: Some(3600),
        load_avg: Some([0.42, 0.35, 0.28]),
        cpu_cores: 16,
        cpu_usage_pct: Some(25.0),
        mem_used_mb: Some(8192),
        mem_total_mb: Some(32768),
        disk_used_gb: Some(120.0),
        disk_total_gb: Some(500.0),
        gpu: None,
        gpus: vec![GpuStats {
            name: "RTX 4090".to_owned(),
            temp_c: Some(41),
            util_pct: Some(12),
            mem_used_mb: Some(2048),
            mem_total_mb: Some(24576),
        }],
        running_agents: vec!["agy".to_owned()],
        sample_interval_secs: None,
        sample_count: None,
        window: None,
        charts: Vec::new(),
    })
    .into_string();
    let host_doc = Html::parse_fragment(&host_html);
    assert!(host_doc.select(&sel("progress")).count() >= 2);
    let host_text: String = host_doc.root_element().text().collect();
    assert!(host_text.contains("homelab"));
    assert!(host_text.contains("RTX 4090"));

    // Schedules partial emits declarative HTMX toggle/run/delete buttons.
    let sched_html = render_schedules_list(
        &[ScheduledTask {
            id: "sched-1".to_owned(),
            name: "Morning CI".to_owned(),
            prompt: "Check CI".to_owned(),
            cron_expr: "0 8 * * 1-5".to_owned(),
            agent_id: Some("agy".to_owned()),
            cwd: "/repos/redstart".to_owned(),
            enabled: true,
            reuse_session: false,
            last_run_at: None,
            next_run_at: Some(1_800_000_000),
            last_status: Some("ok".to_owned()),
            last_session_id: Some("sess-1".to_owned()),
            last_preview: Some("All green".to_owned()),
            last_error: None,
            created_at: 1_700_000_000,
            updated_at: 1_700_000_000,
        }],
        "/acp",
    )
    .into_string();
    let sched_doc = Html::parse_fragment(&sched_html);
    assert!(
        sched_doc
            .select(&sel(
                r#"[hx-post="/acp/partials/schedules/sched-1/toggle"]"#
            ))
            .next()
            .is_some()
    );
    assert!(
        sched_doc
            .select(&sel(r#"[hx-post="/acp/partials/schedules/sched-1/run"]"#))
            .next()
            .is_some()
    );
    assert!(
        sched_doc
            .select(&sel(r#"[hx-delete="/acp/partials/schedules/sched-1"]"#))
            .next()
            .is_some()
    );
    assert!(
        sched_doc
            .select(&sel(r#"[data-open-session="sess-1"]"#))
            .next()
            .is_some()
    );
}

#[test]
fn maud_multi_host_switcher_partial_renders_peers_and_bookmarks() {
    let switcher_html = render_hosts_list_partial(
        &HostsOverviewResponse {
            self_host: SelfHostOverview {
                host_id: "host-self-1".to_owned(),
                host_name: "workstation".to_owned(),
                tailnet_dns_name: Some("workstation.tail123.ts.net".to_owned()),
                public_url: "wss://workstation.tail123.ts.net:8444/acp".to_owned(),
                web_url: "https://workstation.tail123.ts.net:8444/".to_owned(),
                host_os: "linux".to_owned(),
                host_arch: "x86_64".to_owned(),
                server_version: "0.2.0",
                agent_count: 2,
            },
            discovered_peers: vec![DiscoveredTailnetHost {
                host_name: "homelab".to_owned(),
                dns_name: "homelab.tail123.ts.net".to_owned(),
                os: "linux".to_owned(),
                web_url: "https://homelab.tail123.ts.net:8444/".to_owned(),
                ws_url: "wss://homelab.tail123.ts.net:8444/acp".to_owned(),
                auth_required: true,
                tailscale_auth: true,
                host_id: Some("host-homelab".to_owned()),
                role: Some("host".to_owned()),
                tags: vec!["tag:redstart".to_owned()],
                mesh_verified: true,
                agent_running: true,
                online: true,
                relay: None,
            }],
            saved_hosts: vec![SavedHostBookmark {
                id: "bm-1".to_owned(),
                name: "Laptop".to_owned(),
                web_url: "https://laptop.tail123.ts.net:8444/".to_owned(),
                ws_url: "wss://laptop.tail123.ts.net:8444/acp".to_owned(),
                host_id: None,
                created_at: 1,
                updated_at: 1,
            }],
            tailnet_name: Some("tail123.ts.net".to_owned()),
            tailscale_available: true,
        },
        "/acp",
        None,
    )
    .into_string();
    let switcher_doc = Html::parse_fragment(&switcher_html);
    assert!(
        switcher_doc
            .select(&sel(
                r#"a.rs-host-card-link[href="https://homelab.tail123.ts.net:8444/"]"#
            ))
            .next()
            .is_some()
    );
    assert!(
        switcher_doc
            .select(&sel(r#"button[hx-delete="/acp/partials/hosts/bm-1"]"#))
            .next()
            .is_some()
    );
    assert!(
        switcher_doc
            .select(&sel(r#"form[hx-post="/acp/partials/hosts"]"#))
            .next()
            .is_some()
    );
}

#[test]
fn web_assets_manifest_stays_in_sync_with_ts_dir_and_deno_json() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let asset_urls = web_assets::urls("");

    assert!(
        !manifest_dir.join("assets/js").exists(),
        "legacy assets/js/ directory must remain removed"
    );

    // Every non-type-only .ts file in assets/ts/ must appear in both web_assets::TS_MODULES and deno.json.
    let ts_disk: BTreeSet<String> = fs::read_dir(manifest_dir.join("assets/ts"))
        .expect("read assets/ts")
        .filter_map(Result::ok)
        .filter(|e| e.path().is_file())
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("ts"))
        .map(|e| {
            e.path()
                .file_stem()
                .and_then(|s| s.to_str())
                .expect("utf8 stem")
                .to_owned()
        })
        .filter(|stem| stem != "types" && !has_ext(stem, "d") && !has_ext(stem, "test"))
        .collect();

    let import_map: serde_json::Value =
        serde_json::from_str(&asset_urls.import_map_json).expect("valid importmap");
    let map_imports = import_map["imports"].as_object().expect("imports map");
    let ts_manifest: BTreeSet<String> = map_imports
        .keys()
        .map(|k| k.strip_prefix("@rs/").expect("@rs/ prefix").to_owned())
        .collect();
    assert_eq!(
        ts_disk, ts_manifest,
        "assets/ts/*.ts and web_assets::TS_MODULES importmap must stay in sync"
    );

    let deno_raw = fs::read_to_string(manifest_dir.join("deno.json")).expect("read deno.json");
    let deno_json: serde_json::Value = serde_json::from_str(&deno_raw).expect("parse deno.json");
    let deno_imports = deno_json["imports"].as_object().expect("deno.json imports");
    for stem in &ts_disk {
        let key = format!("@rs/{stem}");
        let expected_path = format!("./assets/ts/{stem}.ts");
        assert_eq!(
            deno_imports.get(&key).and_then(serde_json::Value::as_str),
            Some(expected_path.as_str()),
            "deno.json imports must map {key} -> {expected_path}"
        );
    }
}

fn css_rule_body<'a>(css: &'a str, marker: &str) -> &'a str {
    let start = css
        .find(marker)
        .unwrap_or_else(|| panic!("web.css must contain rule {marker}"));
    let rest = &css[start..];
    let end = rest
        .find('}')
        .unwrap_or_else(|| panic!("closing brace for rule {marker}"));
    &rest[..end]
}

#[test]
fn split_diff_code_cells_soft_wrap_instead_of_invalid_table_cell_overflow() {
    let css = web_assets::web_css_source();
    let rule_body = css_rule_body(css, ".rs-diff-split td.rs-diff-code {");
    assert!(
        rule_body.contains("white-space: pre-wrap"),
        "split code cells must soft-wrap to avoid bleeding across columns: {rule_body}"
    );
    assert!(
        rule_body.contains("overflow-wrap: anywhere"),
        "split code cells must break long tokens cleanly: {rule_body}"
    );
    assert!(
        rule_body.contains("overflow: hidden"),
        "split code cells must clip overflow cleanly: {rule_body}"
    );
    assert!(
        !rule_body.contains("overflow-x: auto"),
        "overflow-x: auto on display: table-cell is ignored by browsers: {rule_body}"
    );
}

#[test]
fn diff_table_cells_reset_pico_opaque_background_and_preserve_muted_cells() {
    let css = web_assets::web_css_source();

    let table_rule = css_rule_body(css, ".rs-diff-table {");
    assert!(
        table_rule.contains("color: inherit"),
        "diff table must inherit container text color over Pico table default: {table_rule}"
    );

    let td_rule = css_rule_body(css, ".rs-diff-table td {");
    assert!(
        td_rule.contains("background: transparent")
            || td_rule.contains("background-color: transparent"),
        "diff table cells must reset Pico's opaque td background so tr add/del/hunk/context tints show through: {td_rule}"
    );
    assert!(
        td_rule.contains("color: inherit"),
        "diff table cells must inherit tr text color over Pico's td color: {td_rule}"
    );

    let ln_rule = css_rule_body(css, ".rs-diff-table td.rs-diff-ln {");
    assert!(
        ln_rule.contains("color: var(--rs-muted)"),
        "line-number cells must keep muted color with higher specificity than .rs-diff-table td: {ln_rule}"
    );

    let muted_rule = css_rule_body(css, ".rs-diff-table td.rs-muted {");
    assert!(
        muted_rule.contains("color: var(--rs-muted)"),
        "no-newline meta cells must keep muted color with higher specificity than .rs-diff-table td: {muted_rule}"
    );

    let sign_rule = css_rule_body(css, ".rs-diff-table td.rs-diff-sign {");
    assert!(
        !sign_rule.contains("!important"),
        "unified sign cell padding must not use !important so split mode padding overrides cleanly: {sign_rule}"
    );
}

#[test]
fn split_diff_gutter_columns_fit_four_digit_line_numbers_without_overflow() {
    let css = web_assets::web_css_source();

    let col_ln = css_rule_body(css, ".rs-diff-split col.rs-split-col-ln {");
    let col_sign = css_rule_body(css, ".rs-diff-split col.rs-split-col-sign {");
    let col_code = css_rule_body(css, ".rs-diff-split col.rs-split-col-code {");
    let td_ln = css_rule_body(css, ".rs-diff-split td.rs-diff-ln {");
    let td_sign = css_rule_body(css, ".rs-diff-split td.rs-diff-sign {");
    let td_code = css_rule_body(css, ".rs-diff-split td.rs-diff-code {");

    assert!(
        col_ln.contains("width: 6ch")
            && td_ln.contains("width: 6ch")
            && td_ln.contains("min-width: 6ch"),
        "split line-number column must allocate 6ch so 4-digit line numbers fit cleanly: col={col_ln} td={td_ln}"
    );
    assert!(
        td_ln.contains("padding-left: 0.35rem") && td_ln.contains("padding-right: 0.35rem"),
        "split line-number cell must use tighter horizontal padding without clobbering hunk vertical padding: {td_ln}"
    );
    assert!(
        td_ln.contains("overflow: hidden"),
        "split line-number cell must clip extreme 5+ digit numbers instead of colliding with sign column: {td_ln}"
    );
    assert!(
        col_sign.contains("width: 2ch")
            && td_sign.contains("padding-left: 0.15rem")
            && td_sign.contains("padding-right: 0.15rem"),
        "split sign column must stay 2ch with symmetrical horizontal padding: col={col_sign} td={td_sign}"
    );
    assert!(
        col_code.contains("width: calc(50% - 8ch)") && td_code.contains("width: calc(50% - 8ch)"),
        "split code columns must match 6ch + 2ch gutter widths cleanly: col={col_code} td={td_code}"
    );
}

#[test]
fn fleet_dialog_and_search_sync_htmx_requests_on_body_replace() {
    let html = render_web_ui("devbox", "/tmp", "/acp").into_string();
    let doc = Html::parse_document(&html);

    assert!(
        doc.select(&sel("#rs-hosts-dialog nav.rs-fleet-tabs"))
            .next()
            .is_none(),
        "unified hosts dialog should not render redundant Switch/Health tabs"
    );
    let body = doc
        .select(&sel("#rs-hosts-list"))
        .next()
        .expect("hosts body container");
    assert_eq!(
        body.value().attr("hx-sync"),
        Some("#rs-hosts-list:replace"),
        "hosts body must enforce hx-sync=#rs-hosts-list:replace for in-body HTMX actions"
    );
    assert_eq!(
        body.value().attr("data-hosts-url"),
        Some("/acp/partials/fleet/health"),
        "unified hosts body must load /partials/fleet/health directly"
    );

    let search_html = render_fleet_search_partial(
        &FleetSearchResponse {
            query: "ab".to_owned(),
            hits: Vec::new(),
            searched_hosts: 2,
            errors: Vec::new(),
        },
        "/acp",
    )
    .into_string();
    let search_doc = Html::parse_fragment(&search_html);
    let input = search_doc
        .select(&sel("#rs-fleet-search-input"))
        .next()
        .expect("fleet search input");
    assert_eq!(
        input.value().attr("hx-sync"),
        Some("#rs-fleet-body:replace"),
        "fleet search input must use hx-sync=#rs-fleet-body:replace"
    );

    let attn_all_btn = doc
        .select(&sel(r#"[data-attention-scope="all"]"#))
        .next()
        .expect("attention all-hosts tab button");
    assert_eq!(
        attn_all_btn.value().attr("hx-sync"),
        Some("#rs-attention-all-hosts-body:abort"),
        "attention all-hosts tab GET must be abortable by in-container mutations"
    );
    let attn_all_body = doc
        .select(&sel("#rs-attention-all-hosts-body"))
        .next()
        .expect("attention all-hosts body");
    assert_eq!(
        attn_all_body.value().attr("hx-sync"),
        Some("this:queue all"),
        "attention all-hosts container must queue sibling mutation POSTs instead of replacing them"
    );

    let sched_all_btn = doc
        .select(&sel(r#"[data-sched-scope="all"]"#))
        .next()
        .expect("schedules all-hosts tab button");
    assert_eq!(
        sched_all_btn.value().attr("hx-sync"),
        Some("#rs-schedules-all-hosts:abort"),
        "schedules all-hosts tab GET must be abortable by in-container mutations"
    );
    let sched_all_body = doc
        .select(&sel("#rs-schedules-all-hosts"))
        .next()
        .expect("schedules all-hosts body");
    assert_eq!(
        sched_all_body.value().attr("hx-sync"),
        Some("this:queue all"),
        "schedules all-hosts container must queue sibling mutation POSTs instead of replacing them"
    );
}

#[test]
fn rendered_web_ui_emits_session_handoff_dialog_and_trigger() {
    let html = redstart_server::web::render_web_ui("host", "/", "").into_string();
    let doc = Html::parse_document(&html);
    let handoff_btn = doc
        .select(&sel(".rs-inspector-actions #rs-handoff-btn"))
        .next()
        .expect("inspector actions must render #rs-handoff-btn");
    assert!(
        handoff_btn
            .text()
            .collect::<String>()
            .contains("Switch agent"),
        "handoff button must carry clear Switch agent label"
    );
    let teleport_btn = doc
        .select(&sel(".rs-inspector-actions #rs-teleport-btn"))
        .next()
        .expect("inspector actions must render #rs-teleport-btn");
    assert!(
        teleport_btn
            .text()
            .collect::<String>()
            .contains("Move to host"),
        "teleport button must carry clear Move to host label"
    );
    let matrix_btn = doc
        .select(&sel(".rs-inspector-actions #rs-matrix-btn"))
        .next()
        .expect("inspector actions must render #rs-matrix-btn");
    assert!(
        matrix_btn
            .text()
            .collect::<String>()
            .contains("Cross-OS verify"),
        "matrix button must carry clear Cross-OS verify label"
    );
    assert!(
        doc.select(&sel("#rs-handoff-dialog #rs-handoff-form"))
            .next()
            .is_some(),
        "page must render #rs-handoff-dialog with #rs-handoff-form"
    );
    assert!(
        doc.select(&sel("#rs-handoff-agents")).next().is_some(),
        "handoff dialog must render #rs-handoff-agents chip host"
    );
}

fn sample_fleet_attention_item(
    host_id: &str,
    host_name: &str,
    host_web_url: &str,
    session_id: &str,
) -> FleetAttentionItem {
    FleetAttentionItem {
        host_id: host_id.to_owned(),
        host_name: host_name.to_owned(),
        host_web_url: host_web_url.to_owned(),
        host_ws_url: "wss://box.tail123.ts.net/acp".to_owned(),
        is_self: false,
        item: AttentionItem {
            id: format!("unread:{session_id}"),
            kind: "unread_turn".to_owned(),
            priority: 3,
            agent_id: "claude".to_owned(),
            agent_label: "Claude".to_owned(),
            session_id: session_id.to_owned(),
            session_title: format!("Session {session_id}"),
            cwd: None,
            schedule_name: None,
            summary: "Done".to_owned(),
            status: None,
            created_at_ms: 1,
            permission: None,
            elicitation: None,
            interrupted_run: None,
            parked_wait: None,
        },
    }
}

fn sample_fleet_search_hit(
    host_id: &str,
    host_name: &str,
    host_web_url: &str,
    session_id: &str,
    agent_id: Option<&str>,
) -> FleetSearchHit {
    FleetSearchHit {
        host_id: host_id.to_owned(),
        host_name: host_name.to_owned(),
        host_web_url: host_web_url.to_owned(),
        host_ws_url: "wss://box.tail123.ts.net/acp".to_owned(),
        is_self: false,
        session_id: session_id.to_owned(),
        agent_id: agent_id.map(str::to_owned),
        session_title: Some(session_id.to_owned()),
        cwd: None,
        snippet: "match".to_owned(),
    }
}

#[test]
fn fleet_jump_urls_preserve_subpath_and_root_endpoints() {
    let inbox_html = render_fleet_inbox_partial(
        &FleetInboxResponse {
            counts: AttentionCounts {
                permissions: 0,
                elicitations: 0,
                interrupted_runs: 0,
                parked_waits: 0,
                waiting_human: 0,
                unread_turns: 2,
                total: 2,
            },
            items: vec![
                sample_fleet_attention_item(
                    "h-root",
                    "Root Box",
                    "https://box.tail123.ts.net:8444/",
                    "s-root",
                ),
                sample_fleet_attention_item(
                    "h-sub",
                    "Subpath Box",
                    "https://box.tail123.ts.net/acp/ui",
                    "s-sub",
                ),
            ],
            host_count: 2,
            reachable_hosts: 2,
            errors: Vec::new(),
        },
        "/acp",
        None,
    )
    .into_string();
    let inbox_doc = Html::parse_fragment(&inbox_html);
    let inbox_urls: Vec<&str> = inbox_doc
        .select(&sel("button[data-fleet-jump='1']"))
        .filter_map(|b| b.value().attr("data-fleet-url"))
        .collect();
    assert_eq!(
        inbox_urls,
        vec![
            "https://box.tail123.ts.net:8444/?session=s-root&agent=claude",
            "https://box.tail123.ts.net/acp/ui?session=s-sub&agent=claude",
        ]
    );

    let search_html = render_fleet_search_partial(
        &FleetSearchResponse {
            query: "kernel".to_owned(),
            hits: vec![
                sample_fleet_search_hit(
                    "h-bare",
                    "Bare Box",
                    "https://box.tail123.ts.net:8444",
                    "s-bare",
                    Some("omp"),
                ),
                sample_fleet_search_hit(
                    "h-sub2",
                    "Subpath Trailing",
                    "https://box.tail123.ts.net/acp/ui/",
                    "s-sub2",
                    None,
                ),
            ],
            searched_hosts: 2,
            errors: Vec::new(),
        },
        "/acp",
    )
    .into_string();
    let search_doc = Html::parse_fragment(&search_html);
    let search_urls: Vec<&str> = search_doc
        .select(&sel("button[data-fleet-jump='1']"))
        .filter_map(|b| b.value().attr("data-fleet-url"))
        .collect();
    let search_agents: Vec<&str> = search_doc
        .select(&sel("button[data-fleet-jump='1']"))
        .filter_map(|b| b.value().attr("data-fleet-agent"))
        .collect();
    assert_eq!(
        search_urls,
        vec![
            "https://box.tail123.ts.net:8444/?session=s-bare&agent=omp",
            "https://box.tail123.ts.net/acp/ui?session=s-sub2",
        ]
    );
    assert_eq!(search_agents, vec!["omp", ""]);
}

#[test]
fn schedule_error_banner_lives_outside_hidden_wizard_form_and_form_sets_novalidate() {
    let html = render_web_ui("devbox", "/tmp", "/acp").into_string();
    let doc = Html::parse_document(&html);

    // #rs-sched-error must be a direct child of .rs-sched-body so OOB list-view errors
    // remain visible while #rs-schedule-form is hidden.
    let body_error = doc
        .select(&sel(".rs-sched-body > #rs-sched-error"))
        .next()
        .expect("#rs-sched-error must be a direct child of .rs-sched-body");
    assert_eq!(body_error.value().attr("role"), Some("alert"));
    assert!(
        doc.select(&sel("#rs-schedule-form #rs-sched-error"))
            .next()
            .is_none(),
        "#rs-sched-error must not be nested inside hidden #rs-schedule-form"
    );

    // #rs-schedule-form must set novalidate so hidden Step-1 required fields never silently
    // abort Edit submission when saving from Steps 2 or 3.
    let form = doc
        .select(&sel("form#rs-schedule-form"))
        .next()
        .expect("schedule wizard form");
    assert!(
        form.value().attr("novalidate").is_some(),
        "form#rs-schedule-form must set novalidate for multi-step wizard validation"
    );
    assert_eq!(
        form.value().attr("hx-sync"),
        Some("this:drop"),
        "form#rs-schedule-form must set hx-sync=\"this:drop\" to prevent duplicate concurrent saves"
    );

    // OOB error partial must preserve the .rs-sched-error styling and toggle hidden cleanly.
    let err_html = render_schedule_error(Some("Already running")).into_string();
    let err_doc = Html::parse_fragment(&err_html);
    let err_el = err_doc
        .select(&sel("#rs-sched-error.rs-sched-error"))
        .next()
        .expect("OOB #rs-sched-error with class rs-sched-error");
    assert_eq!(err_el.value().attr("hx-swap-oob"), Some("outerHTML"));
    assert!(err_el.value().attr("hidden").is_none());
    assert_eq!(err_el.text().collect::<String>(), "Already running");

    let cleared_html = render_schedule_error(None).into_string();
    let cleared_doc = Html::parse_fragment(&cleared_html);
    let cleared_el = cleared_doc
        .select(&sel("#rs-sched-error.rs-sched-error"))
        .next()
        .expect("cleared OOB #rs-sched-error");
    assert!(cleared_el.value().attr("hidden").is_some());

    let css = web_assets::web_css_source();
    let err_rule = css_rule_body(css, ".rs-sched-error {");
    assert!(
        err_rule.contains("padding:"),
        ".rs-sched-error must define padding for both list and wizard views: {err_rule}"
    );
}

#[tokio::test]
async fn htmx_schedule_edit_preserves_paused_enabled_state() {
    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    let registry = AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "claude".to_owned(),
            label: "Claude".to_owned(),
            command: "true".to_owned(),
            args: Vec::new(),
            cwd: None,
        }],
        false,
        None,
    );
    let router = build_router_with_db(
        AppState {
            registry,
            token: None,
            connected_clients: Arc::new(AtomicUsize::new(0)),
            pairing: None,
        },
        db.clone(),
    );

    // 1. Create a schedule via HTMX POST /partials/schedules -> starts enabled with next_run_at.
    let create_req = Request::builder()
        .method(Method::POST)
        .uri("/partials/schedules")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(
            "id=&name=Morning+Audit&prompt=Check+status&cron_expr=0+8+*+*+1-5&cwd=%2Ftmp&agent_id=claude",
        ))
        .expect("create req");
    let create_resp = router.clone().oneshot(create_req).await.expect("create");
    assert_eq!(create_resp.status(), StatusCode::OK);
    assert_eq!(
        create_resp
            .headers()
            .get("HX-Trigger")
            .and_then(|v| v.to_str().ok()),
        Some("rsScheduleSaved")
    );

    let created = db
        .list_scheduled_tasks()
        .await
        .expect("list")
        .into_iter()
        .next()
        .expect("created task");
    assert!(created.enabled, "newly created schedule should be enabled");
    assert!(created.next_run_at.is_some());

    // 2. Pause the schedule via HTMX toggle endpoint.
    let toggle_req = Request::builder()
        .method(Method::POST)
        .uri(format!("/partials/schedules/{}/toggle", created.id))
        .body(Body::empty())
        .expect("toggle req");
    let toggle_resp = router.clone().oneshot(toggle_req).await.expect("toggle");
    assert_eq!(toggle_resp.status(), StatusCode::OK);

    let paused = db
        .get_scheduled_task(&created.id)
        .await
        .expect("get paused")
        .expect("task exists");
    assert!(!paused.enabled, "toggled schedule should be paused");
    assert!(paused.next_run_at.is_none());

    // 3. Edit the paused schedule via HTMX POST /partials/schedules -> must remain paused.
    let edit_body = format!(
        "id={}&name=Updated+Audit&prompt=Run+full+checks&cron_expr=30+9+*+*+1-5&cwd=%2Fsrv&agent_id=claude&reuse_session=true",
        created.id
    );
    let edit_req = Request::builder()
        .method(Method::POST)
        .uri("/partials/schedules")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(edit_body))
        .expect("edit req");
    let edit_resp = router.clone().oneshot(edit_req).await.expect("edit");
    assert_eq!(edit_resp.status(), StatusCode::OK);
    assert_eq!(
        edit_resp
            .headers()
            .get("HX-Trigger")
            .and_then(|v| v.to_str().ok()),
        Some("rsScheduleSaved")
    );

    let after_edit = db
        .get_scheduled_task(&created.id)
        .await
        .expect("get after edit")
        .expect("task exists");
    assert_eq!(after_edit.name, "Updated Audit");
    assert_eq!(after_edit.prompt, "Run full checks");
    assert_eq!(after_edit.cron_expr, "30 9 * * 1-5");
    assert!(after_edit.reuse_session);
    assert!(
        !after_edit.enabled,
        "editing a paused schedule via Web UI must preserve enabled=false"
    );
    assert!(
        after_edit.next_run_at.is_none(),
        "editing a paused schedule must keep next_run_at=None"
    );
}

#[test]
fn attention_partial_renders_interrupted_run_card_and_htmx_recovery_actions() {
    use redstart_server::attention::{AttentionInboxResponse, AttentionInterruptedRunData};
    use redstart_server::web_attention_partial::render_attention_partial;

    let inbox = AttentionInboxResponse {
        counts: AttentionCounts {
            total: 1,
            permissions: 0,
            elicitations: 0,
            interrupted_runs: 1,
            parked_waits: 0,
            waiting_human: 0,
            unread_turns: 0,
        },
        items: vec![AttentionItem {
            id: "run:run-42".to_owned(),
            kind: "interrupted_run".to_owned(),
            priority: 2,
            agent_id: "agy".to_owned(),
            agent_label: "AGY".to_owned(),
            session_id: "sess-durable-42".to_owned(),
            session_title: "Durable migration".to_owned(),
            cwd: Some("/repo/redstart".to_owned()),
            schedule_name: None,
            summary: "Interrupted during: cargo test".to_owned(),
            status: Some("interrupted".to_owned()),
            created_at_ms: 1_796_600_000_000,
            permission: None,
            elicitation: None,
            interrupted_run: Some(AttentionInterruptedRunData {
                run_id: "run-42".to_owned(),
                last_tool_title: Some("cargo test".to_owned()),
                last_plan_step: Some("Verify SQLite WAL migrations".to_owned()),
                diff_summary: Some("2 modified, 1 untracked".to_owned()),
                has_checkpoint: true,
                checkpoint_ref: Some("refs/redstart/checkpoints/run-42/pre-turn".to_owned()),
                interrupt_reason: Some("Server restarted".to_owned()),
                recovery_policy: "ask".to_owned(),
                worktree_path: Some("/tmp/wt-run-42".to_owned()),
                attempt_count: 1,
            }),
            parked_wait: None,
        }],
    };

    let html = render_attention_partial(&inbox, "/acp", "other-session", None).into_string();
    let doc = Html::parse_fragment(&html);

    let summary_selector = Selector::parse("#rs-attention-summary").unwrap();
    let summary_anchor = doc
        .select(&summary_selector)
        .next()
        .expect("summary anchor");
    assert_eq!(summary_anchor.value().attr("data-interrupted"), Some("1"));
    assert_eq!(summary_anchor.value().attr("data-total"), Some("1"));

    let badge_sel = Selector::parse("#rs-inbox-badge.is-blocking").unwrap();
    assert!(
        doc.select(&badge_sel).next().is_some(),
        "interrupted runs must trigger blocking badge styling"
    );

    let card_sel =
        Selector::parse("article.rs-attention-card[data-attention-kind='interrupted_run']")
            .unwrap();
    let card = doc.select(&card_sel).next().expect("interrupted run card");
    let card_text: String = card.text().collect();
    assert!(card_text.contains("Interrupted run"));
    assert!(card_text.contains("2 modified, 1 untracked"));
    assert!(card_text.contains("worktree"));

    let form_sel = Selector::parse("form[hx-post]").unwrap();
    let endpoints: Vec<&str> = card
        .select(&form_sel)
        .filter_map(|f| f.value().attr("hx-post"))
        .collect();
    assert!(endpoints.contains(&"/acp/partials/attention/run/run-42/resume"));
    assert!(endpoints.contains(&"/acp/partials/attention/run/run-42/rewind-retry"));
    assert!(endpoints.contains(&"/acp/partials/attention/run/run-42/cancel"));
}

#[test]
fn attention_partial_renders_parked_wait_human_and_event_cards() {
    use redstart_server::attention::{AttentionInboxResponse, AttentionParkedWaitData};
    use redstart_server::web_attention_partial::render_attention_partial;

    let inbox = AttentionInboxResponse {
        counts: AttentionCounts {
            total: 2,
            permissions: 0,
            elicitations: 0,
            interrupted_runs: 0,
            parked_waits: 2,
            waiting_human: 1,
            unread_turns: 0,
        },
        items: vec![
            AttentionItem {
                id: "wait:wait-h1".to_owned(),
                kind: "parked_wait".to_owned(),
                priority: 2,
                agent_id: "agy".to_owned(),
                agent_label: "AGY".to_owned(),
                session_id: "sess-h1".to_owned(),
                session_title: "Prod deploy".to_owned(),
                cwd: Some("/repo/app".to_owned()),
                schedule_name: None,
                summary: "Approve production rollout?".to_owned(),
                status: Some("human".to_owned()),
                created_at_ms: 1_796_600_000_000,
                permission: None,
                elicitation: None,
                interrupted_run: None,
                parked_wait: Some(AttentionParkedWaitData {
                    wait_id: "wait-h1".to_owned(),
                    run_id: "run-h1".to_owned(),
                    wait_kind: "human".to_owned(),
                    title: "Approve rollout".to_owned(),
                    prompt: "Approve production rollout?".to_owned(),
                    input_kind: Some("confirm".to_owned()),
                    options: Vec::new(),
                    topic: None,
                    wake_at_ms: None,
                    hibernated: false,
                }),
            },
            AttentionItem {
                id: "wait:wait-e1".to_owned(),
                kind: "parked_wait".to_owned(),
                priority: 3,
                agent_id: "qwen".to_owned(),
                agent_label: "Qwen".to_owned(),
                session_id: "sess-e1".to_owned(),
                session_title: "CI Watcher".to_owned(),
                cwd: Some("/repo/app".to_owned()),
                schedule_name: None,
                summary: "Waiting for CI".to_owned(),
                status: Some("event".to_owned()),
                created_at_ms: 1_796_600_000_000,
                permission: None,
                elicitation: None,
                interrupted_run: None,
                parked_wait: Some(AttentionParkedWaitData {
                    wait_id: "wait-e1".to_owned(),
                    run_id: "run-e1".to_owned(),
                    wait_kind: "event".to_owned(),
                    title: "Waiting for CI".to_owned(),
                    prompt: "Waiting for CI".to_owned(),
                    input_kind: None,
                    options: Vec::new(),
                    topic: Some("ci/pr-42".to_owned()),
                    wake_at_ms: None,
                    hibernated: true,
                }),
            },
        ],
    };

    let html = render_attention_partial(&inbox, "/acp", "other-session", None).into_string();
    let doc = Html::parse_fragment(&html);

    let summary_sel = Selector::parse("#rs-attention-summary").unwrap();
    let summary = doc.select(&summary_sel).next().expect("summary");
    assert_eq!(summary.value().attr("data-waiting-human"), Some("1"));
    assert_eq!(summary.value().attr("data-parked"), Some("2"));

    let cards_sel =
        Selector::parse("article.rs-attention-card[data-attention-kind='parked_wait']").unwrap();
    let cards: Vec<_> = doc.select(&cards_sel).collect();
    assert_eq!(cards.len(), 2);

    let all_text: String = cards.iter().flat_map(scraper::ElementRef::text).collect();
    assert!(all_text.contains("Waiting for you"));
    assert!(all_text.contains("Waiting for event"));
    assert!(all_text.contains("ci/pr-42"));
    assert!(all_text.contains("hibernated"));

    let form_sel = Selector::parse("form[hx-post]").unwrap();
    let endpoints: Vec<&str> = doc
        .select(&form_sel)
        .filter_map(|f| f.value().attr("hx-post"))
        .collect();
    assert!(endpoints.contains(&"/acp/partials/attention/wait/wait-h1/respond"));
    assert!(endpoints.contains(&"/acp/partials/attention/wait/wait-e1/wake"));
    assert!(endpoints.contains(&"/acp/partials/attention/wait/wait-e1/cancel"));
}

#[test]
fn quota_host_suppresses_pico_aria_busy_spinner_and_nowrap() {
    let css = web_assets::web_css_source();

    let host_rule = css_rule_body(css, ".rs-usage-quota-host[aria-busy=\"true\"] {");
    assert!(
        host_rule.contains("white-space: normal"),
        "quota host must override Pico [aria-busy=true] nowrap: {host_rule}"
    );

    let before_rule = css_rule_body(
        css,
        ".rs-usage-quota-host[aria-busy=\"true\"]::before,\n.rs-usage-quota-host[aria-busy=\"true\"]:not(:empty)::before {",
    );
    assert!(
        before_rule.contains("display: none") && before_rule.contains("content: none"),
        "quota host must suppress Pico [aria-busy=true]::before loading spinner: {before_rule}"
    );
}

#[test]
fn rendered_web_ui_emits_accessible_sidebar_and_inspector_resizers() {
    let html = render_web_ui("homelab-box", "/tmp/demo", "/acp").into_string();
    let doc = Html::parse_document(&html);

    for (selector, min, max, now) in [
        (".rs-sidebar > #rs-sidebar-resizer", "220", "520", "280"),
        (".rs-inspector > #rs-inspector-resizer", "260", "680", "340"),
    ] {
        let el = doc
            .select(&sel(selector))
            .next()
            .unwrap_or_else(|| panic!("missing {selector}"));
        assert_eq!(el.value().attr("role"), Some("separator"));
        assert_eq!(el.value().attr("aria-orientation"), Some("vertical"));
        assert_eq!(el.value().attr("aria-valuemin"), Some(min));
        assert_eq!(el.value().attr("aria-valuemax"), Some(max));
        assert_eq!(el.value().attr("aria-valuenow"), Some(now));
        assert_eq!(el.value().attr("tabindex"), Some("0"));
    }

    let collapse = doc
        .select(&sel(".rs-sidebar #rs-sidebar-collapse-btn"))
        .next()
        .expect("missing desktop sidebar collapse trigger on brand logo");
    assert_eq!(collapse.value().attr("aria-expanded"), Some("true"));
    let expand = doc
        .select(&sel(".rs-topbar #rs-sidebar-expand-btn"))
        .next()
        .expect("missing desktop sidebar expand logo button in topbar");
    assert_eq!(expand.value().attr("aria-expanded"), Some("false"));
}

#[test]
fn compiled_web_css_keeps_tool_group_centered_and_supports_collapsible_sidebar() {
    let css = web_assets::web_css_source();
    let tg_start = css
        .find("\n.rs-tool-group {")
        .expect("missing .rs-tool-group rule");
    let tg_end = css[tg_start..]
        .find('}')
        .map(|i| tg_start + i)
        .expect("unclosed .rs-tool-group rule");
    let tg_rule = &css[tg_start..=tg_end];
    assert!(
        tg_rule.contains("margin-block: 0;"),
        ".rs-tool-group must use margin-block: 0 so .rs-timeline > * auto horizontal margins center it: {tg_rule}"
    );
    assert!(
        !tg_rule.contains("margin: 0;"),
        ".rs-tool-group must not reset horizontal margins with `margin: 0;`: {tg_rule}"
    );
    assert!(css.contains(".rs-shell.hide-sidebar"));
    assert!(css.contains(".rs-shell.hide-sidebar .rs-sidebar-expand-btn"));
}

#[test]
fn compiled_web_css_aligns_timeline_plan_bar_and_composer_dock() {
    let css = web_assets::web_css_source();
    assert!(css.contains("--rs-content-gutter: 1.25rem;"));
    let tl_start = css
        .find(".rs-timeline {")
        .expect("missing .rs-timeline rule");
    let tl_end = css[tl_start..]
        .find('}')
        .map(|i| tl_start + i)
        .expect("unclosed .rs-timeline rule");
    let tl_rule = &css[tl_start..=tl_end];
    assert!(
        tl_rule.contains("scrollbar-gutter: stable both-edges;"),
        ".rs-timeline must reserve symmetric scrollbar gutters so chat history stays centered with the composer dock: {tl_rule}"
    );
    assert!(
        tl_rule.contains("align-items: center;"),
        ".rs-timeline must center all direct children on the cross axis so no item can drift left: {tl_rule}"
    );
    assert!(
        tl_rule.contains("var(--rs-content-gutter)"),
        ".rs-timeline must share --rs-content-gutter horizontal padding: {tl_rule}"
    );
    for (selector, must_have, must_not) in [
        (
            ".rs-timeline-divider {",
            "margin-block: 0.45rem;",
            "margin:",
        ),
        (".rs-tool-card {", "margin-block: 0;", "margin:"),
        (
            ".rs-perm-card {",
            "max-width: var(--rs-content-max);",
            "max-width: 680px;",
        ),
    ] {
        let start = css
            .find(selector)
            .unwrap_or_else(|| panic!("missing {selector} rule"));
        let end = css[start..]
            .find('}')
            .map(|i| start + i)
            .expect("unclosed rule");
        let rule = &css[start..=end];
        assert!(
            rule.contains(must_have),
            "{selector} must align with the timeline column ({must_have}): {rule}"
        );
        assert!(
            !rule.contains(must_not),
            "{selector} must not override timeline alignment ({must_not}): {rule}"
        );
    }
    for selector in [".rs-plan-bar {", ".rs-composer-dock {"] {
        let start = css
            .find(selector)
            .unwrap_or_else(|| panic!("missing {selector} rule"));
        let end = css[start..]
            .find('}')
            .map(|i| start + i)
            .expect("unclosed rule");
        let rule = &css[start..=end];
        assert!(
            rule.contains(
                "width: min(calc(100% - var(--rs-content-gutter) * 2 - var(--rs-timeline-gutter, 0px)), var(--rs-content-max));"
            ),
            "{selector} must share the same content gutter width formula as .rs-timeline: {rule}"
        );
    }
}

#[test]
fn compiled_web_css_bundles_modular_layers_and_normalizes_pico_controls() {
    let css = web_assets::web_css_source();
    for marker in [
        "--rs-chrome:",
        "--rs-border-strong:",
        "--rs-radius-lg:",
        "--rs-content-max:",
        "--pico-primary-background: var(--rs-accent)",
        "--pico-switch-checked-background-color: var(--rs-accent)",
        "input[type=\"checkbox\"]:not([role=\"switch\"]) {",
        "input[type=\"checkbox\"][role=\"switch\"] {",
        "dialog > article {",
        ".rs-shell {",
        ".rs-timeline {",
        ".rs-diff-table {",
        ".rs-prefs-article {",
    ] {
        assert!(
            css.contains(marker),
            "compiled web.css bundle missing expected Phase 1 marker: {marker}"
        );
    }

    // Verify every modular CSS layer under assets/css/ has balanced braces so a broken rule
    // cannot silently swallow downstream layers.
    let css_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/css");
    let mut css_files: Vec<_> = fs::read_dir(&css_dir)
        .expect("read assets/css")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| has_ext(&p.to_string_lossy(), "css"))
        .collect();
    css_files.sort();
    assert!(
        css_files.len() >= 6,
        "expected modular CSS layers in assets/css"
    );
    for path in css_files {
        let raw = fs::read_to_string(&path).expect("read css layer");
        let mut depth: i32 = 0;
        let mut in_comment = false;
        let mut in_string: Option<u8> = None;
        let bytes = raw.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if let Some(quote) = in_string {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    in_string = None;
                }
                i += 1;
                continue;
            }
            if !in_comment && i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                in_comment = true;
                i += 2;
                continue;
            }
            if in_comment && i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                in_comment = false;
                i += 2;
                continue;
            }
            if !in_comment {
                if bytes[i] == b'"' || bytes[i] == b'\'' {
                    in_string = Some(bytes[i]);
                } else if bytes[i] == b'{' {
                    depth += 1;
                } else if bytes[i] == b'}' {
                    depth -= 1;
                    assert!(depth >= 0, "unexpected closing brace in {}", path.display());
                }
            }
            i += 1;
        }
        assert!(!in_comment, "unclosed block comment in {}", path.display());
        assert!(
            in_string.is_none(),
            "unclosed string literal in {}",
            path.display()
        );
        assert_eq!(depth, 0, "unbalanced braces in {}", path.display());
    }
}

#[test]
fn rendered_web_ui_emits_compact_topbar_basename_and_unified_composer_rail() {
    let html = render_web_ui("devbox", "/tmp/projects/beacon-api", "").into_string();
    let doc = Html::parse_document(&html);
    let cwd_btn = doc
        .select(&sel("button#rs-topbar-cwd"))
        .next()
        .expect("topbar cwd button");
    assert_eq!(
        cwd_btn.value().attr("title"),
        Some("/tmp/projects/beacon-api")
    );
    let cwd_text = doc
        .select(&sel("#rs-topbar-cwd-text"))
        .next()
        .expect("topbar cwd text")
        .text()
        .collect::<String>();
    assert_eq!(cwd_text, "beacon-api");

    for selector in [
        "footer.rs-composer-dock form#rs-composer-form textarea#rs-prompt-input",
        "footer.rs-composer-dock form#rs-composer-form .rs-composer-rail label.rs-attach-btn",
        "footer.rs-composer-dock form#rs-composer-form .rs-composer-rail #rs-status-strip",
        "footer.rs-composer-dock form#rs-composer-form .rs-composer-rail .rs-composer-actions #rs-send-btn",
        "footer.rs-composer-dock form#rs-composer-form .rs-composer-rail .rs-composer-actions #rs-stop-btn",
    ] {
        assert!(
            doc.select(&sel(selector)).next().is_some(),
            "expected Phase 2 floating composer element: {selector}"
        );
    }
}

#[test]
fn rendered_web_ui_emits_worktree_teleport_and_matrix_dialogs_and_triggers() {
    let html = render_web_ui("bazzite", "/tmp/demo", "").into_string();
    let doc = Html::parse_document(&html);
    for selector in [
        "#rs-teleport-btn",
        "#rs-matrix-btn",
        "dialog#rs-teleport-dialog",
        "form#rs-teleport-form",
        "#rs-teleport-hosts",
        "#rs-teleport-wip-cb",
        "#rs-teleport-ckpt-cb",
        "dialog#rs-matrix-dialog",
        "form#rs-matrix-form",
        "#rs-matrix-hosts",
        "#rs-matrix-cmd-input",
        "#rs-matrix-artifacts-input",
        "#rs-matrix-results",
    ] {
        assert!(
            doc.select(&sel(selector)).next().is_some(),
            "expected Stage 5 element {selector}"
        );
    }
    let import_map = doc
        .select(&sel("script[type=\"importmap\"]"))
        .next()
        .expect("importmap")
        .inner_html();
    assert!(import_map.contains("\"@rs/worktree_teleport\""));
    assert!(import_map.contains("\"@rs/fleet_matrix\""));
    assert!(import_map.contains("\"@rs/pty_crypto\""));
    assert!(import_map.contains("\"@rs/pty_terminal\""));
    assert!(import_map.contains("\"@rs/pty_xterm\""));

    for selector in [
        "#rs-pty-btn",
        "main.rs-main section#rs-pty-pane",
        "#rs-pty-resizer",
        "#rs-pty-clear-btn",
        "#rs-pty-reconnect-btn",
        "#rs-pty-hide-btn",
        "#rs-pty-max-btn",
        "#rs-pty-close-confirm",
        "#rs-pty-fp",
        "#rs-pty-status",
        "#rs-pty-suggest-bar",
        "#rs-pty-suggest-insert-btn",
        "#rs-pty-suggest-run-btn",
        "#rs-pty-insecure",
        "#rs-pty-stage",
    ] {
        assert!(
            doc.select(&sel(selector)).next().is_some(),
            "expected Private Shell element {selector}"
        );
    }
    let pty_pane = doc
        .select(&sel("section#rs-pty-pane"))
        .next()
        .expect("pty pane");
    for attr in ["data-xterm-css", "data-xterm-js", "data-xterm-fit-js"] {
        let url = pty_pane
            .value()
            .attr(attr)
            .expect("fingerprinted xterm asset attr");
        let name = url
            .strip_prefix("/assets/")
            .or_else(|| url.strip_prefix("/acp/assets/"))
            .expect("prefixed asset");
        let asset = web_assets::lookup(name).expect("vendored xterm asset exists");
        assert!(asset.immutable, "{name} should be immutable");
        assert!(!asset.body.is_empty(), "{name} should be non-empty");
    }
}

#[test]
fn maud_web_ui_embeds_vendored_fonts_and_typography_preferences() {
    let html = render_web_ui("workstation", "/repo", "/acp").into_string();
    let doc = Html::parse_document(&html);

    let stylesheet_hrefs: Vec<&str> = doc
        .select(&sel(r#"head link[rel="stylesheet"]"#))
        .filter_map(|el| el.value().attr("href"))
        .collect();
    let fonts_href = stylesheet_hrefs
        .iter()
        .copied()
        .find(|href| {
            href.starts_with("/acp/assets/fonts.")
                && std::path::Path::new(href)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("css"))
        })
        .expect("fingerprinted vendored fonts.css stylesheet link");
    let fonts_name = fonts_href
        .strip_prefix("/acp/assets/")
        .expect("fonts asset name");
    let fonts_asset = web_assets::lookup(fonts_name).expect("fonts.css resolves");
    assert!(fonts_asset.immutable);
    let fonts_css = std::str::from_utf8(fonts_asset.body).expect("fonts.css utf8");
    assert!(fonts_css.contains("Redstart Inter"));
    assert!(fonts_css.contains("Redstart Literata"));
    assert!(fonts_css.contains("Redstart Monaspace Neon"));

    let import_map = doc
        .select(&sel(r#"script[type="importmap"]"#))
        .next()
        .expect("importmap")
        .text()
        .collect::<String>();
    assert!(import_map.contains("\"@rs/typography\""));

    let font_opts: Vec<&str> = doc
        .select(&sel(
            "#rs-prefs-panel-display #rs-pref-chat-font button[data-chat-font]",
        ))
        .filter_map(|el| el.value().attr("data-chat-font"))
        .collect();
    assert_eq!(font_opts, vec!["sans", "serif", "mono"]);
    let default_font = doc
        .select(&sel(
            "#rs-prefs-panel-display #rs-pref-chat-font button.active",
        ))
        .next()
        .and_then(|el| el.value().attr("data-chat-font"));
    assert_eq!(default_font, Some("serif"));

    let size_opts: Vec<&str> = doc
        .select(&sel(
            "#rs-prefs-panel-display #rs-pref-chat-size button[data-chat-size]",
        ))
        .filter_map(|el| el.value().attr("data-chat-size"))
        .collect();
    assert_eq!(size_opts, vec!["small", "medium", "large"]);

    let css = web_assets::web_css_source();
    assert!(
        css.contains(r#"label.rs-pref-row:has([type="checkbox"], [type="radio"])"#),
        "CSS must override Pico fit-content label width so switch rows stay full width"
    );
}
