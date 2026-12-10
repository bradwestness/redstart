use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use redstart_server::db::ServerDb;
use redstart_server::db_types::SessionMeta;
use redstart_server::push_dispatch::PushDispatcher;
use redstart_server::registry::{AgentActiveTurn, AgentRegistry, AgentSpec};
use redstart_server::run_coord::DurableRunCoordinator;
use redstart_server::run_store::{
    NewAgentRun, RecoveryPolicy, RunIsolationMode, RunStatus, create_agent_run, get_agent_run,
    list_agent_runs, mark_run_interrupted,
};
use redstart_server::session_catalog::{merge_and_enrich_session_catalog, merge_session_catalog};
use redstart_server::session_omp_enrich::{
    OmpDiskSnapshot, collect_omp_disk_snapshot_from, enrich_and_fold_catalog,
    extract_upstream_session_meta, is_omp_session_lock_held,
};
use serde_json::json;
use tokio::sync::{OnceCell, broadcast};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> std::io::Result<Self> {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "redstart-session-meta-test-{}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn new_turn_in_same_session_auto_supersedes_stale_interrupted_run_only() {
    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    let (phone_tx, mut phone_rx) = broadcast::channel::<String>(32);
    let registry = AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "agy".to_owned(),
            label: "Antigravity".to_owned(),
            command: "true".to_owned(),
            args: Vec::new(),
            cwd: None,
        }],
        false,
        None,
    );
    let db_cell = Arc::new(OnceCell::new());
    let _ = db_cell.set(db.clone());
    let push = PushDispatcher::spawn(Arc::clone(&db_cell), &phone_tx);
    let runs = DurableRunCoordinator::new(db_cell, registry, phone_tx.clone(), push);

    // Create two interrupted runs in two different sessions.
    let stale_a = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-a".to_owned(),
            agent_id: "agy".to_owned(),
            cwd: "/repo".to_owned(),
            worktree_path: None,
            title: Some("Product Roadmap".to_owned()),
            prompt_text: "Deploy server".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("run a");
    let stale_b = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-b".to_owned(),
            agent_id: "agy".to_owned(),
            cwd: "/repo".to_owned(),
            worktree_path: None,
            title: Some("Other Task".to_owned()),
            prompt_text: "Run tests".to_owned(),
            recovery_policy: RecoveryPolicy::Ask,
            isolation_mode: RunIsolationMode::None,
            source: "interactive".to_owned(),
        },
    )
    .await
    .expect("run b");
    mark_run_interrupted(db.pool(), &stale_a.run_id, "Server restarted")
        .await
        .expect("interrupt a");
    mark_run_interrupted(db.pool(), &stale_b.run_id, "Server restarted")
        .await
        .expect("interrupt b");

    let before = list_agent_runs(db.pool(), Some(RunStatus::Interrupted), None, 20)
        .await
        .expect("list before");
    assert_eq!(before.len(), 2);

    // User sends a new turn in sess-a -> stale_a must be auto-superseded, stale_b untouched.
    runs.on_turn_started(&db, "sess-a", Some("agy"), "Keep chatting")
        .await;

    let updated_a = get_agent_run(db.pool(), &stale_a.run_id)
        .await
        .expect("get a")
        .expect("row a");
    assert_eq!(updated_a.status, RunStatus::Cancelled);
    assert!(
        updated_a
            .interrupt_reason
            .as_deref()
            .is_some_and(|r| r.contains("Superseded")),
        "expected superseded reason, got {:?}",
        updated_a.interrupt_reason
    );

    let updated_b = get_agent_run(db.pool(), &stale_b.run_id)
        .await
        .expect("get b")
        .expect("row b");
    assert_eq!(updated_b.status, RunStatus::Interrupted);

    // Broadcast should fire so connected Web UI and Android drop the stale banner immediately.
    let notif = tokio::time::timeout(Duration::from_secs(2), phone_rx.recv())
        .await
        .expect("attention_changed broadcast")
        .expect("recv");
    assert!(notif.contains("attention_changed"), "got {notif}");

    let after = list_agent_runs(db.pool(), Some(RunStatus::Interrupted), None, 20)
        .await
        .expect("list after");
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].session_id, "sess-b");
}

#[tokio::test]
async fn pending_auto_recovery_run_is_not_superseded_by_async_on_turn_started() {
    let db = ServerDb::open_in_memory().await.expect("in-memory db");
    let (phone_tx, _phone_rx) = broadcast::channel::<String>(16);
    let registry = AgentRegistry::from_specs(
        vec![AgentSpec {
            id: "agy".to_owned(),
            label: "Antigravity".to_owned(),
            command: "true".to_owned(),
            args: Vec::new(),
            cwd: None,
        }],
        false,
        None,
    );
    let db_cell = Arc::new(OnceCell::new());
    let _ = db_cell.set(db.clone());
    let push = PushDispatcher::spawn(Arc::clone(&db_cell), &phone_tx);
    let runs = DurableRunCoordinator::new(db_cell, registry, phone_tx, push);

    let auto_run = create_agent_run(
        db.pool(),
        &NewAgentRun {
            session_id: "sess-auto".to_owned(),
            agent_id: "agy".to_owned(),
            cwd: "/repo".to_owned(),
            worktree_path: None,
            title: Some("Auto Retry".to_owned()),
            prompt_text: "Retry me".to_owned(),
            recovery_policy: RecoveryPolicy::Auto,
            isolation_mode: RunIsolationMode::None,
            source: "background".to_owned(),
        },
    )
    .await
    .expect("auto run");
    mark_run_interrupted(db.pool(), &auto_run.run_id, "Child exited")
        .await
        .expect("interrupt auto");
    runs.on_turn_started(&db, "sess-auto", Some("agy"), "Delayed inbound")
        .await;
    let after_auto = get_agent_run(db.pool(), &auto_run.run_id)
        .await
        .expect("get auto")
        .expect("auto row");
    assert_eq!(
        after_auto.status,
        RunStatus::Interrupted,
        "pending auto-recovery run must stay interrupted for resume_run_inner"
    );
}

#[test]
fn upstream_acp_v2_meta_hides_subagents_folds_revisions_and_preserves_forks() {
    let raw = vec![
        json!({
            "sessionId": "s-root",
            "title": "SKILL: Backlog triage",
            "cwd": "/repo",
            "updatedAt": "2026-12-09T12:00:00Z",
            "_meta": { "messageCount": 14 }
        }),
        json!({
            "sessionId": "s-rev-1",
            "title": "SKILL: Backlog triage",
            "cwd": "/repo",
            "updatedAt": "2026-12-09T12:05:00Z",
            "_meta": {
                "parentSessionId": "s-root",
                "forkTrigger": "rewind",
                "liveState": "live_external",
                "messageCount": 18
            }
        }),
        json!({
            "sessionId": "s-sub-1",
            "title": "SKILL: Backlog triage",
            "cwd": "/repo",
            "updatedAt": "2026-12-09T12:04:00Z",
            "_meta": {
                "parentSessionId": "s-rev-1",
                "sessionRole": "subagent",
                "forkTrigger": "task"
            }
        }),
        json!({
            "sessionId": "s-fork-1",
            "title": "Alternate approach",
            "cwd": "/repo",
            "updatedAt": "2026-12-09T12:03:00Z",
            "_meta": {
                "parentSessionId": "s-root",
                "forkTrigger": "fork",
                "messageCount": 6
            }
        }),
    ];

    let merged = merge_session_catalog(&raw, &[], &[]);
    let ids: Vec<&str> = merged.iter().map(|s| s.session_id.as_str()).collect();
    assert_eq!(ids, vec!["s-rev-1", "s-fork-1"]);

    let head = &merged[0];
    assert_eq!(head.session_role.as_deref(), Some("main"));
    assert_eq!(head.live_state.as_deref(), Some("live_external"));
    assert_eq!(head.revision_count, Some(1));
    assert_eq!(head.message_count, Some(18));

    let fork = &merged[1];
    assert_eq!(fork.session_role.as_deref(), Some("fork"));
    assert_eq!(fork.parent_session_id.as_deref(), Some("s-root"));
}

fn seed_omp_fixture_sessions(proj_dir: &Path) {
    let write_jsonl = |fname: &str, session_header: serde_json::Value| {
        let p = proj_dir.join(fname);
        let body = format!(
            "{}\n{}\n",
            json!({"type": "title", "v": 1, "title": "SKILL: Backlog"}),
            session_header
        );
        fs::write(&p, body).expect("write jsonl");
        p
    };
    let root_path = write_jsonl(
        "2026-12-09T10-00-00-000Z_s-root.jsonl",
        json!({"type": "session", "version": 3, "id": "s-root", "cwd": "/repo"}),
    );
    let root_str = root_path.to_string_lossy().into_owned();
    write_jsonl(
        "2026-12-09T10-05-00-000Z_s-rev1.jsonl",
        json!({"type": "session", "version": 3, "id": "s-rev1", "cwd": "/repo", "parentSession": root_str, "forkTrigger": "edit"}),
    );
    write_jsonl(
        "2026-12-09T10-10-00-000Z_s-rev2.jsonl",
        json!({"type": "session", "version": 3, "id": "s-rev2", "cwd": "/repo", "parentSession": root_str, "branchOf": "s-root", "forkTrigger": "retry"}),
    );
    write_jsonl(
        "2026-12-09T10-08-00-000Z_s-task.jsonl",
        json!({"type": "session", "version": 3, "id": "s-task", "cwd": "/repo", "parentSession": root_str, "forkTrigger": "task"}),
    );
    write_jsonl(
        "2026-12-09T10-09-00-000Z_s-local.jsonl",
        json!({"type": "session", "version": 3, "id": "s-local", "cwd": "/repo"}),
    );
}

#[test]
fn omp_disk_enrichment_hides_task_subagents_folds_revisions_and_detects_live_lock() {
    let dir = TempDir::new().expect("tempdir");
    let proj_dir = dir.path().join("sessions").join("-repo-ext");
    let owners_dir = dir.path().join("session-owners");
    fs::create_dir_all(&proj_dir).expect("sessions dir");
    fs::create_dir_all(&owners_dir).expect("owners dir");
    seed_omp_fixture_sessions(&proj_dir);

    // Hold a real OS exclusive lock on s-rev1.lock (older timestamp than s-rev2!) to verify
    // live-owned sessions win as the main head over newer idle revisions.
    let lock_path = owners_dir.join("s-rev1.lock");
    let held_lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&lock_path)
        .expect("create lock");
    held_lock.try_lock().expect("acquire exclusive lock");

    let raw = vec![
        json!({"sessionId": "s-root", "title": "SKILL: Backlog", "cwd": "/repo", "updatedAt": 1000}),
        json!({"sessionId": "s-rev1", "title": "SKILL: Backlog", "cwd": "/repo", "updatedAt": 1100}),
        json!({"sessionId": "s-rev2", "title": "SKILL: Backlog", "cwd": "/repo", "updatedAt": 1200}),
        json!({"sessionId": "s-task", "title": "SKILL: Backlog", "cwd": "/repo", "updatedAt": 1150}),
        json!({"sessionId": "s-local", "title": "Local Open", "cwd": "/repo", "updatedAt": 1050}),
        json!({"sessionId": "s-active", "title": "Active Turn", "cwd": "/repo", "updatedAt": 1020}),
    ];
    let all_ids: Vec<String> = raw
        .iter()
        .filter_map(|v| {
            v.get("sessionId")
                .and_then(|s| s.as_str())
                .map(str::to_owned)
        })
        .collect();
    let disk = collect_omp_disk_snapshot_from(
        Some(&dir.path().join("sessions")),
        Some(&owners_dir),
        &all_ids,
    );
    assert!(
        disk.live_locked_ids.contains("s-rev1"),
        "real OS lock on s-rev1.lock must be detected"
    );
    assert!(!disk.live_locked_ids.contains("s-rev2"));

    let active_turns = vec![AgentActiveTurn {
        agent_id: "omp".to_owned(),
        session_id: "s-active".to_owned(),
        label: "Working…".to_owned(),
        started_at: 1020,
    }];
    let base = merge_session_catalog(&raw, &[], &active_turns);
    let raw_meta: std::collections::HashMap<_, _> = raw
        .iter()
        .filter_map(|v| {
            let sid = v.get("sessionId")?.as_str()?.to_owned();
            Some((sid, extract_upstream_session_meta(v)))
        })
        .collect();
    let loaded = HashSet::from(["s-local".to_owned()]);
    let enriched = enrich_and_fold_catalog(base, &raw_meta, &loaded, Some(&disk));

    // s-task hidden; s-root + s-rev2 folded under live-locked s-rev1.
    let ids: Vec<&str> = enriched.iter().map(|e| e.session_id.as_str()).collect();
    assert!(
        !ids.contains(&"s-task"),
        "subagent task must be hidden: {ids:?}"
    );
    assert!(
        !ids.contains(&"s-root"),
        "idle root must fold into live head: {ids:?}"
    );
    assert!(
        !ids.contains(&"s-rev2"),
        "idle sibling must fold into live head: {ids:?}"
    );
    assert!(
        ids.contains(&"s-rev1"),
        "live-locked head must remain: {ids:?}"
    );

    let head = enriched
        .iter()
        .find(|e| e.session_id == "s-rev1")
        .expect("head");
    assert_eq!(head.session_role.as_deref(), Some("main"));
    assert_eq!(head.live_state.as_deref(), Some("live_external"));
    assert_eq!(head.revision_count, Some(2));

    let local = enriched
        .iter()
        .find(|e| e.session_id == "s-local")
        .expect("local");
    assert_eq!(local.live_state.as_deref(), Some("live_local"));

    let active = enriched
        .iter()
        .find(|e| e.session_id == "s-active")
        .expect("active");
    assert_eq!(active.live_state.as_deref(), Some("active_turn"));

    drop(held_lock);
}

#[test]
fn upstream_idle_live_state_falls_through_to_local_and_external_locks() {
    let raw = vec![
        json!({"sessionId": "s-root", "title": "Main", "cwd": "/repo", "updatedAt": 1000, "_meta": {"liveState": "idle"}}),
        json!({"sessionId": "s-rev1", "title": "Main", "cwd": "/repo", "updatedAt": 1100, "_meta": {"parentSessionId": "s-root", "forkTrigger": "rewind", "liveState": "idle"}}),
        json!({"sessionId": "s-rev2", "title": "Main", "cwd": "/repo", "updatedAt": 1200, "_meta": {"parentSessionId": "s-root", "forkTrigger": "edit", "liveState": "idle"}}),
        json!({"sessionId": "s-local", "title": "Local", "cwd": "/repo", "updatedAt": 1050, "_meta": {"liveState": "idle"}}),
    ];
    let loaded = HashSet::from(["s-local".to_owned()]);
    let disk = OmpDiskSnapshot {
        headers: std::collections::HashMap::new(),
        live_locked_ids: HashSet::from(["s-rev1".to_owned()]),
    };

    let enriched = merge_and_enrich_session_catalog(&raw, &[], &[], &loaded, Some(&disk));
    let local = enriched
        .iter()
        .find(|e| e.session_id == "s-local")
        .expect("s-local");
    assert_eq!(local.live_state.as_deref(), Some("live_local"));

    // s-rev1 has live_external via OS lock despite upstream liveState: "idle",
    // so it must beat newer idle s-rev2 in head selection.
    let head = enriched
        .iter()
        .find(|e| e.session_id == "s-rev1")
        .expect("live_external s-rev1 must win head selection");
    assert_eq!(head.live_state.as_deref(), Some("live_external"));
    assert_eq!(head.revision_count, Some(2));
    assert!(!enriched.iter().any(|e| e.session_id == "s-rev2"));
}

#[test]
fn revision_folding_preserves_newer_revision_under_pinned_root_and_unarchived_parent() {
    let raw = vec![
        json!({"sessionId": "s-pin-root", "title": "Pinned root", "cwd": "/repo", "updatedAt": 1000}),
        json!({"sessionId": "s-pin-rev", "title": "Pinned root", "cwd": "/repo", "updatedAt": 2000, "_meta": {"parentSessionId": "s-pin-root", "forkTrigger": "edit"}}),
        json!({"sessionId": "s-arch-root", "title": "Active root", "cwd": "/repo", "updatedAt": 1000}),
        json!({"sessionId": "s-arch-rev", "title": "Active root", "cwd": "/repo", "updatedAt": 2000, "_meta": {"parentSessionId": "s-arch-root", "forkTrigger": "rewind"}}),
    ];
    let metas = vec![
        SessionMeta {
            session_id: "s-pin-root".to_owned(),
            pinned: true,
            archived: false,
            title: None,
            cwd: None,
            updated_at: 1000,
            agent_id: None,
        },
        SessionMeta {
            session_id: "s-arch-rev".to_owned(),
            pinned: false,
            archived: true,
            title: None,
            cwd: None,
            updated_at: 2000,
            agent_id: None,
        },
    ];
    let merged = merge_session_catalog(&raw, &metas, &[]);
    let ids: Vec<&str> = merged.iter().map(|e| e.session_id.as_str()).collect();
    assert!(
        ids.contains(&"s-pin-root") && ids.contains(&"s-pin-rev"),
        "both pinned root and newer unpinned revision must survive: {ids:?}"
    );
    assert!(
        ids.contains(&"s-arch-root") && !ids.contains(&"s-arch-rev"),
        "unarchived parent must remain head over archived newer revision: {ids:?}"
    );
    let arch_head = merged
        .iter()
        .find(|e| e.session_id == "s-arch-root")
        .expect("s-arch-root");
    assert!(!arch_head.archived);
    assert_eq!(arch_head.revision_count, Some(1));
}

#[test]
fn omp_lock_probe_uses_shared_lock_readonly_and_ignores_symlinks() {
    let dir = TempDir::new().expect("tempdir");
    let owners_dir = dir.path().join("session-owners");
    fs::create_dir_all(&owners_dir).expect("owners dir");

    // 1. Non-existent lock file returns false without creating a file.
    assert!(!is_omp_session_lock_held(&owners_dir, "s-missing"));
    assert!(!owners_dir.join("s-missing.lock").exists());

    // 2. Concurrent shared locks (probe-vs-probe) never report false positives.
    let shared_path = owners_dir.join("s-shared.lock");
    let shared_file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&shared_path)
        .expect("create shared lock");
    shared_file.try_lock_shared().expect("acquire shared lock");
    assert!(
        !is_omp_session_lock_held(&owners_dir, "s-shared"),
        "shared lock must not contend with read-only probe"
    );
    drop(shared_file);

    // 3. Exclusive lock on a read-only lock file is still detected.
    let ro_path = owners_dir.join("s-ro.lock");
    let ro_file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&ro_path)
        .expect("create ro lock");
    ro_file.try_lock().expect("acquire exclusive lock");
    let mut perms = fs::metadata(&ro_path).expect("meta").permissions();
    perms.set_readonly(true);
    fs::set_permissions(&ro_path, perms).expect("set readonly");
    assert!(
        is_omp_session_lock_held(&owners_dir, "s-ro"),
        "exclusive lock on read-only file must be detected"
    );

    // 4. Symlinks inside owners_dir are ignored even if pointing to a locked file.
    #[cfg(unix)]
    {
        let sym_path = owners_dir.join("s-sym.lock");
        std::os::unix::fs::symlink(&ro_path, &sym_path).expect("create symlink");
        assert!(
            !is_omp_session_lock_held(&owners_dir, "s-sym"),
            "symlink lock files must be ignored"
        );
    }

    let mut rw_perms = fs::metadata(&ro_path).expect("meta").permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        rw_perms.set_mode(0o644);
    }
    #[cfg(not(unix))]
    rw_perms.set_readonly(false);
    let _ = fs::set_permissions(&ro_path, rw_perms);
    drop(ro_file);
}

#[test]
fn omp_hides_linked_bare_parent_nested_subagents_folds_continuations_and_sorts_live_first() {
    let dir = TempDir::new().expect("tempdir");
    let proj_dir = dir.path().join("sessions").join("-repo-cosmos");
    let nested_dir = proj_dir.join("01a260be-parent");
    let owners_dir = dir.path().join("session-owners");
    fs::create_dir_all(&nested_dir).expect("nested dir");
    fs::create_dir_all(&owners_dir).expect("owners dir");

    // Root live CLI session (locked on disk)
    fs::write(
        proj_dir.join("2026-12-10T10-00-00-000Z_s-cosmos-root.jsonl"),
        "{\"type\":\"session\",\"id\":\"s-cosmos-root\",\"cwd\":\"/repo\"}\n",
    )
    .expect("write root");
    // Background child with forkTrigger: "linked" (omp default when parentSession is set)
    fs::write(
        proj_dir.join("2026-12-10T10-01-00-000Z_s-linked-child.jsonl"),
        "{\"type\":\"session\",\"id\":\"s-linked-child\",\"parentSession\":\"s-cosmos-root\",\"forkTrigger\":\"linked\"}\n",
    )
    .expect("write linked");
    // Background child with bare parentSession and no forkTrigger / continuationOf
    fs::write(
        proj_dir.join("2026-12-10T10-02-00-000Z_s-bare-child.jsonl"),
        "{\"type\":\"session\",\"id\":\"s-bare-child\",\"parentSession\":\"s-cosmos-root\"}\n",
    )
    .expect("write bare child");
    // Nested subdirectory subagent (depth 3, no explicit forkTrigger)
    fs::write(
        nested_dir.join("2026-12-10T10-03-00-000Z_s-nested-sub.jsonl"),
        "{\"type\":\"session\",\"id\":\"s-nested-sub\"}\n",
    )
    .expect("write nested sub");
    // Advisor file
    fs::write(
        proj_dir.join("__advisor.2026-12-10T10-03-30-000Z_s-advisor.jsonl"),
        "{\"type\":\"session\",\"id\":\"s-advisor\"}\n",
    )
    .expect("write advisor");
    // Continuation chain: s-schema-cont continues s-schema-root -> folds to single head
    fs::write(
        proj_dir.join("2026-12-10T09-00-00-000Z_s-schema-root.jsonl"),
        "{\"type\":\"session\",\"id\":\"s-schema-root\"}\n",
    )
    .expect("write schema root");
    fs::write(
        proj_dir.join("2026-12-10T11-00-00-000Z_s-schema-cont.jsonl"),
        "{\"type\":\"session\",\"id\":\"s-schema-cont\",\"parentSession\":\"s-schema-root\",\"continuationOf\":\"s-schema-root\"}\n",
    )
    .expect("write schema cont");
    // Explicit user fork must remain visible
    fs::write(
        proj_dir.join("2026-12-10T10-30-00-000Z_s-user-fork.jsonl"),
        "{\"type\":\"session\",\"id\":\"s-user-fork\",\"parentSession\":\"s-cosmos-root\",\"forkTrigger\":\"fork\"}\n",
    )
    .expect("write user fork");

    // Hold exclusive lock on s-cosmos-root (older updated_at than idle s-schema-cont)
    let lock_file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(owners_dir.join("s-cosmos-root.lock"))
        .expect("lock");
    lock_file.try_lock().expect("exclusive lock");

    let sids: Vec<String> = vec![
        "s-cosmos-root",
        "s-linked-child",
        "s-bare-child",
        "s-nested-sub",
        "s-advisor",
        "s-schema-root",
        "s-schema-cont",
        "s-user-fork",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let snap = collect_omp_disk_snapshot_from(
        Some(&dir.path().join("sessions")),
        Some(&owners_dir),
        &sids,
    );
    assert!(snap.live_locked_ids.contains("s-cosmos-root"));

    let raw = vec![
        json!({"sessionId": "s-cosmos-root", "title": "COSMOS", "updatedAt": 1000}),
        json!({"sessionId": "s-linked-child", "title": "COSMOS", "updatedAt": 1500}),
        json!({"sessionId": "s-bare-child", "title": "COSMOS", "updatedAt": 1600}),
        json!({"sessionId": "s-nested-sub", "title": "COSMOS", "updatedAt": 1700}),
        json!({"sessionId": "s-advisor", "title": "COSMOS", "updatedAt": 1750}),
        json!({"sessionId": "s-schema-root", "title": "SCHEMA", "updatedAt": 900}),
        json!({"sessionId": "s-schema-cont", "title": "SCHEMA", "updatedAt": 2000}),
        json!({"sessionId": "s-user-fork", "title": "User Fork", "updatedAt": 1200}),
    ];
    let merged = merge_and_enrich_session_catalog(&raw, &[], &[], &HashSet::new(), Some(&snap));
    let ids: Vec<&str> = merged.iter().map(|e| e.session_id.as_str()).collect();
    // 1) All 4 background/nested/advisor children are hidden.
    // 2) s-schema-root folds under s-schema-cont (revision_count = 1).
    // 3) Live s-cosmos-root (live_external, ts 1000) sorts ABOVE newer idle s-schema-cont (ts 2000)!
    assert_eq!(ids, vec!["s-cosmos-root", "s-schema-cont", "s-user-fork"]);
    assert_eq!(merged[0].live_state.as_deref(), Some("live_external"));
    assert_eq!(merged[1].revision_count, Some(1));
    assert_eq!(merged[2].session_role.as_deref(), Some("fork"));
    drop(lock_file);
}

#[cfg(unix)]
#[test]
fn omp_disk_scanner_and_lock_probe_skip_fifos_and_symlinks_without_blocking() {
    let dir = TempDir::new().expect("tempdir");
    let proj_dir = dir.path().join("sessions").join("-repo-fifo");
    let owners_dir = dir.path().join("session-owners");
    fs::create_dir_all(&proj_dir).expect("proj dir");
    fs::create_dir_all(&owners_dir).expect("owners dir");

    // Symlinked .jsonl pointing outside project dir
    let outside = dir.path().join("outside.jsonl");
    fs::write(&outside, "{\"type\":\"session\",\"id\":\"s-sym\"}\n").expect("write outside");
    std::os::unix::fs::symlink(
        &outside,
        proj_dir.join("2026-12-10T10-00-00-000Z_s-sym.jsonl"),
    )
    .expect("symlink jsonl");

    // Regular valid session to confirm scanning still succeeds alongside hazardous entries
    fs::write(
        proj_dir.join("2026-12-10T10-00-00-000Z_s-ok.jsonl"),
        "{\"type\":\"session\",\"id\":\"s-ok\"}\n",
    )
    .expect("write ok");

    // Named pipes (FIFOs) in both sessions_dir and owners_dir
    let fifo_jsonl = proj_dir.join("2026-12-10T10-00-00-000Z_s-fifo.jsonl");
    let fifo_lock = owners_dir.join("s-fifo.lock");
    let mkfifo_ok = std::process::Command::new("mkfifo")
        .arg(&fifo_jsonl)
        .status()
        .is_ok_and(|s| s.success())
        && std::process::Command::new("mkfifo")
            .arg(&fifo_lock)
            .status()
            .is_ok_and(|s| s.success());
    if !mkfifo_ok {
        return;
    }

    let sids = vec!["s-sym".to_owned(), "s-fifo".to_owned(), "s-ok".to_owned()];
    let snap = collect_omp_disk_snapshot_from(
        Some(&dir.path().join("sessions")),
        Some(&owners_dir),
        &sids,
    );
    assert!(snap.headers.contains_key("s-ok"));
    assert!(!snap.headers.contains_key("s-sym"));
    assert!(!snap.headers.contains_key("s-fifo"));
    assert!(!snap.live_locked_ids.contains("s-fifo"));
    assert!(!is_omp_session_lock_held(&owners_dir, "s-fifo"));
}
