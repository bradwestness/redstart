use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use redstart_server::attention::{AttentionCounts, AttentionItem};
use redstart_server::db::ScheduledTask;
use redstart_server::fleet_aggregate::{
    FleetAttentionItem, FleetInboxResponse, FleetSearchHit, FleetSearchResponse,
};
use redstart_server::host_peers::{
    DiscoveredTailnetHost, HostsOverviewResponse, SavedHostBookmark, SelfHostOverview,
};
use redstart_server::host_routes::render_hosts_list_partial;
use redstart_server::web::render_web_ui;
use redstart_server::web_assets;
use redstart_server::web_fleet_partial::{render_fleet_inbox_partial, render_fleet_search_partial};
use redstart_server::web_partials::{
    render_dirs_partial, render_git_changes_panel, render_host_panel,
};
use redstart_server::web_schedules::render_schedules_list;
use redstart_server::workspace::{
    DirectoryEntry, DirectoryListResponse, GitFileChange, GitStatusResponse, GpuStats,
    HostStatsResponse,
};
use scraper::{Html, Selector};

fn sel(css: &str) -> Selector {
    Selector::parse(css).expect("valid CSS selector")
}

fn has_ext(path: &str, expected: &str) -> bool {
    std::path::Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(expected))
}

#[test]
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

    // 3. Compat banner & server self-update apply button start hidden.
    assert!(doc.select(&sel("#rs-compat-banner")).next().is_some());
    assert!(doc.select(&sel("#rs-server-update-box")).next().is_some());
    let apply_btn = doc
        .select(&sel("#rs-server-update-apply-btn"))
        .next()
        .expect("#rs-server-update-apply-btn");
    assert!(
        apply_btn.value().attr("hidden").is_some(),
        "apply button must start hidden until update check confirms installable release"
    );

    // 3b. Host switcher button & HTMX dialog are present in the Web UI shell.
    assert!(doc.select(&sel("#rs-host-switcher-btn")).next().is_some());
    assert!(doc.select(&sel("#rs-hosts-dialog")).next().is_some());
    let hosts_list = doc
        .select(&sel("#rs-hosts-list"))
        .next()
        .expect("#rs-hosts-list");
    assert_eq!(
        hosts_list.value().attr("hx-get"),
        Some("/acp/partials/hosts")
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
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let css = fs::read_to_string(manifest_dir.join("assets/web.css")).expect("read web.css");
    let rule_body = css_rule_body(&css, ".rs-diff-split td.rs-diff-code {");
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
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let css = fs::read_to_string(manifest_dir.join("assets/web.css")).expect("read web.css");

    let table_rule = css_rule_body(&css, ".rs-diff-table {");
    assert!(
        table_rule.contains("color: inherit"),
        "diff table must inherit container text color over Pico table default: {table_rule}"
    );

    let td_rule = css_rule_body(&css, ".rs-diff-table td {");
    assert!(
        td_rule.contains("background: transparent")
            || td_rule.contains("background-color: transparent"),
        "diff table cells must reset Pico's opaque td background so tr add/del/hunk/context tints show through: {td_rule}"
    );
    assert!(
        td_rule.contains("color: inherit"),
        "diff table cells must inherit tr text color over Pico's td color: {td_rule}"
    );

    let ln_rule = css_rule_body(&css, ".rs-diff-table td.rs-diff-ln {");
    assert!(
        ln_rule.contains("color: var(--rs-muted)"),
        "line-number cells must keep muted color with higher specificity than .rs-diff-table td: {ln_rule}"
    );

    let muted_rule = css_rule_body(&css, ".rs-diff-table td.rs-muted {");
    assert!(
        muted_rule.contains("color: var(--rs-muted)"),
        "no-newline meta cells must keep muted color with higher specificity than .rs-diff-table td: {muted_rule}"
    );

    let sign_rule = css_rule_body(&css, ".rs-diff-table td.rs-diff-sign {");
    assert!(
        !sign_rule.contains("!important"),
        "unified sign cell padding must not use !important so split mode padding overrides cleanly: {sign_rule}"
    );
}

#[test]
fn split_diff_gutter_columns_fit_four_digit_line_numbers_without_overflow() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let css = fs::read_to_string(manifest_dir.join("assets/web.css")).expect("read web.css");

    let col_ln = css_rule_body(&css, ".rs-diff-split col.rs-split-col-ln {");
    let col_sign = css_rule_body(&css, ".rs-diff-split col.rs-split-col-sign {");
    let col_code = css_rule_body(&css, ".rs-diff-split col.rs-split-col-code {");
    let td_ln = css_rule_body(&css, ".rs-diff-split td.rs-diff-ln {");
    let td_sign = css_rule_body(&css, ".rs-diff-split td.rs-diff-sign {");
    let td_code = css_rule_body(&css, ".rs-diff-split td.rs-diff-code {");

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

    let tabs = doc
        .select(&sel("nav.rs-fleet-tabs"))
        .next()
        .expect("fleet tabs nav");
    assert_eq!(
        tabs.value().attr("hx-sync"),
        Some("#rs-fleet-body:replace"),
        "fleet tabs must use hx-sync=#rs-fleet-body:replace to cancel stale tab fetches"
    );

    let body = doc
        .select(&sel("#rs-fleet-body"))
        .next()
        .expect("fleet body container");
    assert_eq!(
        body.value().attr("hx-sync"),
        Some("#rs-fleet-body:replace"),
        "fleet body must enforce hx-sync=#rs-fleet-body:replace for in-body HTMX actions"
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
        },
    }
}

fn sample_fleet_search_hit(
    host_id: &str,
    host_name: &str,
    host_web_url: &str,
    session_id: &str,
) -> FleetSearchHit {
    FleetSearchHit {
        host_id: host_id.to_owned(),
        host_name: host_name.to_owned(),
        host_web_url: host_web_url.to_owned(),
        host_ws_url: "wss://box.tail123.ts.net/acp".to_owned(),
        is_self: false,
        session_id: session_id.to_owned(),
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
            "https://box.tail123.ts.net:8444/?session=s-root",
            "https://box.tail123.ts.net/acp/ui?session=s-sub",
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
                ),
                sample_fleet_search_hit(
                    "h-sub2",
                    "Subpath Trailing",
                    "https://box.tail123.ts.net/acp/ui/",
                    "s-sub2",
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
    assert_eq!(
        search_urls,
        vec![
            "https://box.tail123.ts.net:8444/?session=s-bare",
            "https://box.tail123.ts.net/acp/ui?session=s-sub2",
        ]
    );
}
