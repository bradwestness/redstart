use std::time::Duration;

use super::*;

#[test]
fn single_flight_prevents_lost_wakeup_and_aba_miss() {
    let coord = AutoCloseCoordinator::default();
    let mut running = coord
        .request_sweep("s-1", None)
        .expect("first sweep acquires running guard");
    let (keep1, seq1, _) = coord.snapshot_for_pass().expect("pass 1 snapshot");
    assert_eq!(keep1, "s-1");

    // Concurrent ABA burst (s-1 -> s-2 -> s-1) while pass 1 is in flight:
    // neither caller spawns a duplicate task, and sweep_seq advances past seq1.
    assert!(coord.request_sweep("s-2", None).is_none());
    assert!(coord.request_sweep("s-1", None).is_none());

    // Even though keep returned to "s-1", try_finish_or_next MUST NOT exit because seq != seq1.
    let (keep2, seq2, _) = running
        .try_finish_or_next(seq1)
        .expect("ABA must trigger another pass");
    assert_eq!(keep2, "s-1");
    assert_ne!(seq2, seq1);

    // Once no newer request arrives, try_finish_or_next atomically clears running.
    assert!(running.try_finish_or_next(seq2).is_none());
    // Next request immediately acquires a fresh running guard (no lost wakeup).
    let running2 = coord
        .request_sweep("s-3", None)
        .expect("subsequent sweep must acquire after release");
    drop(running2);
    assert!(coord.request_sweep("s-4", None).is_some());
}

#[test]
fn open_guard_pins_session_and_stale_finish_does_not_clobber_newer_open() {
    let coord = AutoCloseCoordinator::default();
    let g1 = coord.begin_session_open(None, "s-1");
    assert!(coord.is_protected("s-1"));

    // Stale delayed /api/state for s-0 while s-1 is opening must not clobber s-1.
    assert!(coord.request_sweep("s-0", None).is_none());
    assert!(coord.is_protected("s-1"));
    assert!(!coord.is_protected("s-0"));

    // Newer open s-2 supersedes s-1; both remain protected while opening.
    let g2 = coord.begin_session_open(None, "s-2");
    assert!(coord.is_protected("s-1"));
    assert!(coord.is_protected("s-2"));

    // Fast s-2 finishes first and starts a sweep keeping s-2.
    let mut sweep = coord
        .finish_session_open(g2, true, true, None)
        .expect("s-2 starts sweep");
    let (keep, seq, _) = coord.snapshot_for_pass().expect("snapshot");
    assert_eq!(keep, "s-2");
    // s-1 is still pinned, so sweep must skip it during pass 1.
    assert!(coord.is_protected("s-1"));

    // Slow s-1 finishes later: must unpin s-1, NOT overwrite keep to s-1, and bump sweep_seq.
    assert!(coord.finish_session_open(g1, true, true, None).is_none());
    assert!(!coord.is_protected("s-1"));
    assert!(coord.is_protected("s-2"));

    let (next_keep, next_seq, _) = sweep
        .try_finish_or_next(seq)
        .expect("superseded finish must trigger follow-up pass for s-2");
    assert_eq!(next_keep, "s-2");
    assert!(sweep.try_finish_or_next(next_seq).is_none());
}

#[test]
fn session_new_protects_new_session_and_supersedes_inflight_open() {
    let coord = AutoCloseCoordinator::default();
    let g_old = coord.begin_session_open(None, "s-old");
    coord.note_session_created("s-new");
    assert!(coord.is_protected("s-new"));
    assert!(coord.is_protected("s-old"));

    // Stale open of s-old finishing must keep s-new and unpin s-old.
    let running = coord
        .finish_session_open(g_old, true, true, None)
        .expect("superseded open triggers sweep for s-new");
    assert!(!coord.is_protected("s-old"));
    assert!(coord.is_protected("s-new"));
    let (keep, _, _) = coord.snapshot_for_pass().expect("snapshot");
    assert_eq!(keep, "s-new");
    drop(running);
}

#[test]
fn delayed_state_for_superseded_pinned_open_cannot_clobber_keep() {
    let coord = AutoCloseCoordinator::default();
    let g_slow = coord.begin_session_open(None, "s-slow");
    let g_fast = coord.begin_session_open(None, "s-fast");
    let sweep = coord
        .finish_session_open(g_fast, true, true, None)
        .expect("s-fast starts sweep");
    drop(sweep);

    // s-slow is still pinned in opening_pins, but keep is already s-fast.
    // Delayed POST /api/state for s-slow must be rejected and must NOT overwrite keep.
    assert!(coord.request_sweep("s-slow", None).is_none());
    let (keep, _, _) = coord.snapshot_for_pass().expect("snapshot");
    assert_eq!(keep, "s-fast");
    assert!(coord.is_protected("s-fast"));
    assert!(coord.is_protected("s-slow"));

    // When s-slow finishes, it unpins itself and sweeps keeping s-fast.
    let follow = coord
        .finish_session_open(g_slow, true, true, None)
        .expect("superseded s-slow finish triggers sweep for s-fast");
    assert!(!coord.is_protected("s-slow"));
    assert!(coord.is_protected("s-fast"));
    let (keep_after, _, _) = coord.snapshot_for_pass().expect("snapshot");
    assert_eq!(keep_after, "s-fast");
    drop(follow);
}

#[test]
fn matching_request_sweep_does_not_mark_open_guard_superseded() {
    let coord = AutoCloseCoordinator::default();
    let g1 = coord.begin_session_open(None, "s-1");
    let sweep = coord
        .request_sweep("s-1", None)
        .expect("matching state update triggers sweep");
    drop(sweep);

    // Because keep stayed "s-1", finishing with should_sweep=false must not treat g1 as superseded.
    assert!(coord.finish_session_open(g1, false, true, None).is_none());
    assert!(coord.is_protected("s-1"));
}

#[test]
fn newly_created_session_ignores_stale_state_during_grace_window() {
    let coord = AutoCloseCoordinator::default();
    let t0 = Instant::now();
    coord.note_session_created_at("s-new", t0);

    // Delayed POST /api/state for prior session during grace window is rejected.
    assert!(
        coord
            .request_sweep_at("s-old", None, t0 + Duration::from_secs(1))
            .is_none()
    );
    let (keep, _, _) = coord.snapshot_for_pass().expect("snapshot");
    assert_eq!(keep, "s-new");

    // Follow-up POST /api/state for s-new clears pending_created and triggers sweep keeping s-new.
    let sweep = coord
        .request_sweep_at("s-new", None, t0 + Duration::from_secs(1))
        .expect("matching state update sweeps");
    let (keep2, _, _) = coord.snapshot_for_pass().expect("snapshot");
    assert_eq!(keep2, "s-new");
    drop(sweep);

    // Once grace expires without a matching update, a later state update is accepted.
    coord.note_session_created_at("s-new-2", t0);
    let after_grace = coord
        .request_sweep_at("s-other", None, t0 + CREATED_GRACE + Duration::from_secs(1))
        .expect("state update after grace expires is accepted");
    let (keep3, _, _) = coord.snapshot_for_pass().expect("snapshot");
    assert_eq!(keep3, "s-other");
    drop(after_grace);
}

#[test]
fn delayed_state_for_superseded_session_rejected_after_opening_pins_empty() {
    let coord = AutoCloseCoordinator::default();
    let t0 = Instant::now();

    // 1. User opens s-1 and finishes cleanly.
    let g1 = coord.begin_session_open_at(None, "s-1", t0);
    drop(coord.finish_session_open(g1, true, true, None));

    // 2. User switches to s-2 and s-2 finishes quickly, emptying opening_pins.
    let t1 = t0 + Duration::from_millis(100);
    let g2 = coord.begin_session_open_at(None, "s-2", t1);
    drop(coord.finish_session_open(g2, true, true, None));
    assert!(coord.is_protected("s-2"));
    assert!(!coord.is_protected("s-1"));

    // 3. Delayed POST /api/state(s-1) arrives after opening_pins is empty: must be rejected!
    let t2 = t1 + Duration::from_millis(500);
    assert!(coord.request_sweep_at("s-1", None, t2).is_none());
    let (keep, _, _) = coord.snapshot_for_pass().expect("snapshot");
    assert_eq!(keep, "s-2");

    // 4. Fresh POST /api/state for an unrelated new session s-3 is still accepted immediately.
    let s3_sweep = coord
        .request_sweep_at("s-3", None, t2)
        .expect("unrelated fresh state update must be accepted");
    let (keep3, _, _) = coord.snapshot_for_pass().expect("snapshot");
    assert_eq!(keep3, "s-3");
    drop(s3_sweep);

    // 5. Explicit re-open back to s-1 removes s-1 from superseded_keeps and records s-3.
    let g1_again = coord.begin_session_open_at(None, "s-1", t2);
    drop(coord.finish_session_open(g1_again, true, true, None));
    assert!(coord.request_sweep_at("s-3", None, t2).is_none());
    let s1_sweep = coord
        .request_sweep_at("s-1", None, t2)
        .expect("state matching newly re-opened s-1 must be accepted");
    let (keep1, _, _) = coord.snapshot_for_pass().expect("snapshot");
    assert_eq!(keep1, "s-1");
    drop(s1_sweep);

    // 6. Once CREATED_GRACE expires, s-3 is pruned and accepted again.
    let after_grace = coord
        .request_sweep_at("s-3", None, t2 + CREATED_GRACE)
        .expect("superseded entry expires after CREATED_GRACE");
    let (keep_expired, _, _) = coord.snapshot_for_pass().expect("snapshot");
    assert_eq!(keep_expired, "s-3");
    drop(after_grace);
}

#[test]
fn superseded_keeps_queue_is_bounded_and_preserves_newest_entries() {
    let coord = AutoCloseCoordinator::default();
    let t0 = Instant::now();
    for i in 0..=(MAX_SUPERSEDED_KEEPS + 4) {
        let g = coord.begin_session_open_at(
            None,
            &format!("s-{i}"),
            t0 + Duration::from_millis(u64::try_from(i).unwrap_or(0)),
        );
        drop(coord.finish_session_open(g, true, false, None));
    }
    let now = t0 + Duration::from_millis(100);
    // Most recently superseded session is still blocked.
    let recent = format!("s-{}", MAX_SUPERSEDED_KEEPS + 3);
    assert!(coord.request_sweep_at(&recent, None, now).is_none());
    // Oldest evicted session (s-0) was bounded out and is no longer blocked.
    assert!(coord.request_sweep_at("s-0", None, now).is_some());
}

#[test]
fn bg_session_create_guard_pins_without_hijacking_keep_or_blocking_user_state() {
    let coord = AutoCloseCoordinator::default();
    let g_user = coord.begin_session_open(None, "s-user");
    drop(coord.finish_session_open(g_user, true, true, None));

    // Arm background-create guard for sched-1-new before stdout resolves.
    let mut bg_guard = coord.begin_bg_session_create(None, "sched-1-new");
    assert!(coord.pin_bg_created_if_waiting("sched-1-new", "s-sched"));

    // Both s-user (keep) and s-sched (bg_pins) are protected, while keep stays s-user.
    assert!(coord.is_protected("s-user"));
    assert!(coord.is_protected("s-sched"));
    let (keep, _, _) = coord.snapshot_for_pass().expect("snapshot");
    assert_eq!(keep, "s-user");

    // User POST /api/state switch to s-user-2 is NOT blocked by bg_pins!
    let sweep = coord
        .request_sweep("s-user-2", None)
        .expect("bg_pins must not block user POST /api/state");
    let (keep2, _, _) = coord.snapshot_for_pass().expect("snapshot");
    assert_eq!(keep2, "s-user-2");
    assert!(coord.is_protected("s-sched"));
    drop(sweep);

    // Raw internal session/new without a guard is NOT pinned.
    assert!(!coord.pin_bg_created_if_waiting("sched-untracked-new", "s-raw"));
    assert!(!coord.is_protected("s-raw"));

    // Marking reserved and dropping releases bg_pins without affecting keep.
    bg_guard.mark_reserved();
    drop(bg_guard);
    assert!(!coord.is_protected("s-sched"));
    assert!(coord.is_protected("s-user-2"));
}

#[test]
fn bg_session_create_guard_unreserved_drop_requests_resweep_only_when_pinned() {
    let coord = AutoCloseCoordinator::default();
    let g_user = coord.begin_session_open(None, "s-user");
    drop(coord.finish_session_open(g_user, true, true, None));

    // Dropped before stdout resolved -> no resweep needed.
    let bg_early = coord.begin_bg_session_create(None, "sched-early-new");
    assert!(!coord.unpin_bg_create_on_drop("sched-early-new", bg_early.waiter_id, false));
    drop(bg_early);

    // Resolved on stdout, then dropped unreserved -> unpins and signals resweep.
    let mut bg_fail = coord.begin_bg_session_create(None, "sched-fail-new");
    assert!(coord.pin_bg_created_if_waiting("sched-fail-new", "s-orphan"));
    assert!(coord.is_protected("s-orphan"));
    let req_id = bg_fail.req_id.take().expect("req_id");
    assert!(coord.unpin_bg_create_on_drop(&req_id, bg_fail.waiter_id, false));
    assert!(!coord.is_protected("s-orphan"));
}

#[test]
fn resolve_state_update_target_prefers_request_agent_over_committed_state() {
    assert_eq!(
        resolve_state_update_target(Some(" agy "), Some(" s-agy "), Some("omp")),
        Some(("agy", "s-agy"))
    );
    assert_eq!(
        resolve_state_update_target(None, Some("s-omp"), Some("omp")),
        Some(("omp", "s-omp"))
    );
    assert_eq!(
        resolve_state_update_target(Some("  "), Some("s-omp"), Some("omp")),
        Some(("omp", "s-omp"))
    );
    assert_eq!(
        resolve_state_update_target(Some("agy"), Some("  "), Some("omp")),
        None
    );
}

#[test]
fn failed_or_dropped_session_open_restores_previous_keep_and_clears_superseded() {
    let coord = AutoCloseCoordinator::default();
    let t0 = Instant::now();
    let g1 = coord.begin_session_open_at(None, "s-good", t0);
    drop(coord.finish_session_open(g1, true, true, None));
    assert!(coord.is_protected("s-good"));

    // Failed open (should_sweep == false) must restore s-good and remove it from superseded_keeps.
    let t1 = t0 + Duration::from_millis(50);
    let g_bad = coord.begin_session_open_at(None, "s-bad", t1);
    assert!(
        coord
            .finish_session_open(g_bad, false, true, None)
            .is_none()
    );
    assert!(coord.is_protected("s-good"));
    assert!(!coord.is_protected("s-bad"));
    let (keep_after_fail, _, _) = coord.snapshot_for_pass().expect("restored keep");
    assert_eq!(keep_after_fail, "s-good");
    assert!(
        coord
            .request_sweep_at("s-good", None, t1 + Duration::from_millis(10))
            .is_some(),
        "restored s-good must not remain blocked in superseded_keeps"
    );

    // Dropping guard mid-open without finishing must also restore s-good.
    let g_drop = coord.begin_session_open_at(None, "s-dropped", t1 + Duration::from_millis(20));
    drop(g_drop);
    assert!(coord.is_protected("s-good"));
    assert!(!coord.is_protected("s-dropped"));
    let (keep_after_drop, _, _) = coord.snapshot_for_pass().expect("restored after drop");
    assert_eq!(keep_after_drop, "s-good");
}

#[test]
fn concurrent_failing_opens_for_same_session_restore_committed_keep() {
    let coord = AutoCloseCoordinator::default();
    let t0 = Instant::now();
    let g_good = coord.begin_session_open_at(None, "s-good", t0);
    drop(coord.finish_session_open(g_good, true, true, None));
    assert!(coord.is_protected("s-good"));

    // Two concurrent /open calls for the same failing session s-bad must share open_seq
    // and never supersede each other.
    let t1 = t0 + Duration::from_millis(50);
    let g_bad_1 = coord.begin_session_open_at(None, "s-bad", t1);
    let g_bad_2 = coord.begin_session_open_at(None, "s-bad", t1);
    assert_eq!(g_bad_1.open_seq, g_bad_2.open_seq);

    // First open fails while second is still pinned: must NOT trigger a sweep or clobber keep.
    assert!(
        coord
            .finish_session_open(g_bad_1, false, true, None)
            .is_none()
    );
    assert!(coord.is_protected("s-bad"));

    // Second open also fails (last pin removed): must restore s-good and remove it from superseded_keeps.
    assert!(
        coord
            .finish_session_open(g_bad_2, false, true, None)
            .is_none()
    );
    assert!(!coord.is_protected("s-bad"));
    assert!(coord.is_protected("s-good"));
    let (keep_after, _, _) = coord.snapshot_for_pass().expect("restored committed keep");
    assert_eq!(keep_after, "s-good");
    assert!(
        coord
            .request_sweep_at("s-good", None, t1 + Duration::from_millis(10))
            .is_some(),
        "restored s-good must not remain blocked in superseded_keeps"
    );

    // Same behavior when concurrent guards drop without finishing.
    let g_drop_1 = coord.begin_session_open_at(None, "s-drop", t1 + Duration::from_millis(20));
    let g_drop_2 = coord.begin_session_open_at(None, "s-drop", t1 + Duration::from_millis(20));
    assert_eq!(g_drop_1.open_seq, g_drop_2.open_seq);
    drop(g_drop_1);
    assert!(coord.is_protected("s-drop"));
    drop(g_drop_2);
    assert!(!coord.is_protected("s-drop"));
    assert!(coord.is_protected("s-good"));
    let (keep_after_drops, _, _) = coord.snapshot_for_pass().expect("restored after drops");
    assert_eq!(keep_after_drops, "s-good");

    // Clearing keep via try_authorize_hibernation also clears committed_keep even if another
    // session open is currently in flight (so failed open cannot restore hibernated session).
    let g_mid_open =
        coord.begin_session_open_at(None, "s-mid-open", t1 + Duration::from_millis(25));
    assert!(coord.try_authorize_hibernation("s-good", false, true));
    assert!(
        coord
            .finish_session_open(g_mid_open, false, true, None)
            .is_none()
    );
    assert!(coord.snapshot_for_pass().is_none());

    // Direct hibernation of active committed_keep also clears committed_keep.
    let g_good_2 = coord.begin_session_open_at(None, "s-good-2", t1 + Duration::from_millis(28));
    assert!(
        coord
            .finish_session_open(g_good_2, true, false, None)
            .is_none()
    );
    assert!(coord.try_authorize_hibernation("s-good-2", false, true));
    let g_after_hib = coord.begin_session_open_at(None, "s-bad-2", t1 + Duration::from_millis(30));
    assert!(
        coord
            .finish_session_open(g_after_hib, false, true, None)
            .is_none()
    );
    assert!(coord.snapshot_for_pass().is_none());
}

#[test]
fn multi_client_ws_leases_protect_concurrent_sessions_and_unblock_unviewed_hibernation() {
    let mut state = AutoCloseState::default();
    let t0 = Instant::now();

    // Client 1 opens and leases s-1; Client 2 opens and leases s-2.
    assert!(!state.set_ws_lease(1, Some("s-1")));
    assert!(!state.set_ws_lease(2, Some("s-2")));
    assert!(state.request_sweep_at("s-2", None, t0));
    state.clear_running();

    // Both leased sessions stay protected despite keep being "s-2".
    assert!(state.is_protected("s-1"));
    assert!(state.is_protected("s-2"));
    assert!(!state.is_protected("s-3"));

    // Parked durable run s-3 can hibernate even though clients are connected on s-1 & s-2!
    assert!(state.try_authorize_hibernation_at("s-3", true, true, t0));
    // Parked run s-1 CANNOT hibernate because Client 1 is actively viewing it.
    assert!(!state.try_authorize_hibernation_at("s-1", true, true, t0));

    // Client 2 disconnects: keep rotates from vacated s-2 to remaining lease s-1 and starts sweep.
    assert!(state.set_ws_lease(2, None));
    assert!(!state.is_protected("s-2"));
    assert!(state.is_protected("s-1"));
    assert_eq!(
        state.snapshot_for_pass().map(|(k, _, _)| k),
        Some("s-1".to_owned())
    );
    state.clear_running();

    // Client 1 switches from s-1 to s-4: s-1 becomes unprotected and keep rotates to s-4.
    assert!(state.set_ws_lease(1, Some("s-4")));
    assert!(!state.is_protected("s-1"));
    assert!(state.is_protected("s-4"));
    assert_eq!(
        state.snapshot_for_pass().map(|(k, _, _)| k),
        Some("s-4".to_owned())
    );
}
