use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use super::*;

#[tokio::test]
async fn list_active_does_not_suppress_ttl_cleanup() {
    let reg = Arc::new(PreviewRegistry::new());
    let stopped = Arc::new(AtomicUsize::new(0));
    let stop_counter = Arc::clone(&stopped);
    let stop_fn = Arc::new(move |_port: u16| {
        let c = Arc::clone(&stop_counter);
        async move {
            c.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    });

    let preview = reg
        .start_with(
            5173,
            Some(8445),
            Duration::from_millis(80),
            Some("Web"),
            "box.tail.ts.net",
            |_hp, _lp| async { Ok(()) },
            Arc::clone(&stop_fn),
        )
        .await
        .expect("start");

    // Force expires_at into the past (simulating subsecond truncation / NTP jump) before
    // the monotonic TTL sleep finishes, then call list_active().
    {
        let mut guard = reg.active.lock().expect("lock");
        guard
            .get_mut(&preview.https_port)
            .expect("tracked")
            .preview
            .expires_at = 0;
    }
    assert!(
        reg.list_active().is_empty(),
        "expired preview should be hidden from list_active view"
    );
    assert!(
        reg.active.lock().expect("lock").contains_key(&8445),
        "list_active must NOT evict the entry before TTL cleanup runs"
    );

    tokio::time::sleep(Duration::from_millis(160)).await;
    assert_eq!(
        stopped.load(Ordering::SeqCst),
        1,
        "TTL cleanup must still invoke tailscale serve off"
    );
    assert!(!reg.active.lock().expect("lock").contains_key(&8445));
}

#[tokio::test]
async fn concurrent_auto_port_starts_allocate_distinct_ports() {
    let reg = Arc::new(PreviewRegistry::new());
    let stop_fn = Arc::new(|_port: u16| async { Ok(()) });

    let reg1 = Arc::clone(&reg);
    let stop1 = Arc::clone(&stop_fn);
    let reg2 = Arc::clone(&reg);
    let stop2 = Arc::clone(&stop_fn);

    let (p1, p2) = tokio::join!(
        reg1.start_with(
            5173,
            None,
            Duration::from_secs(60),
            None,
            "box.tail.ts.net",
            |_hp, _lp| async {
                tokio::time::sleep(Duration::from_millis(40)).await;
                Ok(())
            },
            stop1,
        ),
        reg2.start_with(
            5174,
            None,
            Duration::from_secs(60),
            None,
            "box.tail.ts.net",
            |_hp, _lp| async {
                tokio::time::sleep(Duration::from_millis(40)).await;
                Ok(())
            },
            stop2,
        )
    );
    let p1 = p1.expect("p1");
    let p2 = p2.expect("p2");
    assert_ne!(p1.https_port, p2.https_port);
    reg.cleanup_all_with(|_port| async { Ok(()) }).await;
}

#[tokio::test]
async fn failed_stop_keeps_entry_tracked_and_failed_start_rolls_back() {
    let reg = Arc::new(PreviewRegistry::new());
    let rollbacks = Arc::new(AtomicUsize::new(0));
    let rb = Arc::clone(&rollbacks);
    let stop_fn = Arc::new(move |_port: u16| {
        let c = Arc::clone(&rb);
        async move {
            c.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    });

    let err = reg
        .start_with(
            5173,
            Some(8446),
            Duration::from_secs(60),
            None,
            "box.tail.ts.net",
            |_hp, _lp| async { Err("timed out".to_owned()) },
            Arc::clone(&stop_fn),
        )
        .await
        .expect_err("start should fail");
    assert!(err.contains("timed out"));
    assert_eq!(rollbacks.load(Ordering::SeqCst), 1);

    reg.start_with(
        5173,
        Some(8446),
        Duration::from_secs(60),
        None,
        "box.tail.ts.net",
        |_hp, _lp| async { Ok(()) },
        Arc::clone(&stop_fn),
    )
    .await
    .expect("start ok");

    assert!(
        reg.stop_with(8446, |_port| async { Err("daemon busy".to_owned()) })
            .await
            .is_err()
    );
    assert_eq!(
        reg.list_active().len(),
        1,
        "failed stop must leave preview tracked"
    );
    assert!(
        reg.stop_with(8446, |_port| async { Ok(()) })
            .await
            .expect("retry stop")
    );
    assert!(reg.list_active().is_empty());
}

async fn wait_until(cond: impl Fn() -> bool) {
    for _ in 0..120 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test]
async fn failed_ttl_cleanup_keeps_entry_tracked_and_retries_until_success_or_shutdown() {
    // Case 1: Transient failures retry with backoff and untrack only once `serve_stop` succeeds.
    let reg = Arc::new(PreviewRegistry::with_retry_base_delay(
        Duration::from_millis(15),
    ));
    let attempts = Arc::new(AtomicUsize::new(0));
    let att = Arc::clone(&attempts);
    let flaky_stop = Arc::new(move |_port: u16| {
        let c = Arc::clone(&att);
        async move {
            let n = c.fetch_add(1, Ordering::SeqCst);
            if n < 2 {
                Err("tailscaled busy".to_owned())
            } else {
                Ok(())
            }
        }
    });

    reg.start_with(
        5173,
        Some(8450),
        Duration::from_millis(20),
        Some("Transient"),
        "box.tail.ts.net",
        |_hp, _lp| async { Ok(()) },
        flaky_stop,
    )
    .await
    .expect("start");

    wait_until(|| {
        attempts.load(Ordering::SeqCst) >= 3
            && !reg.active.lock().expect("lock").contains_key(&8450)
    })
    .await;
    assert_eq!(attempts.load(Ordering::SeqCst), 3);
    assert!(
        !reg.active.lock().expect("lock").contains_key(&8450),
        "entry should be removed once retry succeeds"
    );
}

#[tokio::test]
async fn persistent_ttl_cleanup_failure_keeps_port_reserved_until_shutdown() {
    // Persistent failure keeps entry tracked after retries exhaust, so auto-port skips it
    // and shutdown cleanup still tears it down.
    let reg2 = Arc::new(PreviewRegistry::with_retry_base_delay(
        Duration::from_millis(5),
    ));
    let fail_attempts = Arc::new(AtomicUsize::new(0));
    let fa = Arc::clone(&fail_attempts);
    let always_fail_stop = Arc::new(move |_port: u16| {
        let c = Arc::clone(&fa);
        async move {
            c.fetch_add(1, Ordering::SeqCst);
            Err("daemon unavailable".to_owned())
        }
    });

    reg2.start_with(
        5173,
        Some(PREVIEW_PORT_MIN),
        Duration::from_millis(15),
        Some("Stuck"),
        "box.tail.ts.net",
        |_hp, _lp| async { Ok(()) },
        always_fail_stop,
    )
    .await
    .expect("start");

    let expected_attempts = usize::try_from(TTL_CLEANUP_MAX_RETRIES + 1).expect("fits");
    wait_until(|| fail_attempts.load(Ordering::SeqCst) >= expected_attempts).await;
    assert_eq!(
        fail_attempts.load(Ordering::SeqCst),
        expected_attempts,
        "TTL cleanup must exhaust bounded retries"
    );
    assert!(
        reg2.active
            .lock()
            .expect("lock")
            .contains_key(&PREVIEW_PORT_MIN),
        "failed TTL teardown must remain tracked in active map"
    );

    // Auto-port allocation must skip the still-tracked port.
    let next = reg2
        .start_with(
            5174,
            None,
            Duration::from_secs(60),
            None,
            "box.tail.ts.net",
            |_hp, _lp| async { Ok(()) },
            Arc::new(|_port: u16| async { Ok(()) }),
        )
        .await
        .expect("second start");
    assert_ne!(next.https_port, PREVIEW_PORT_MIN);

    let shutdown_ports = Arc::new(Mutex::new(Vec::new()));
    let sp = Arc::clone(&shutdown_ports);
    reg2.cleanup_all_with(move |port| {
        let sp = Arc::clone(&sp);
        async move {
            sp.lock().expect("lock").push(port);
            Ok(())
        }
    })
    .await;
    let cleaned = shutdown_ports.lock().expect("lock").clone();
    assert!(
        cleaned.contains(&PREVIEW_PORT_MIN),
        "shutdown cleanup must still stop leaked expired preview"
    );
}

#[tokio::test]
async fn preview_concurrency_limit_and_parallel_shutdown_cleanup() {
    let reg = Arc::new(PreviewRegistry::new());
    let stop_fn = Arc::new(|_port: u16| async { Ok(()) });

    for idx in 0..MAX_CONCURRENT_PREVIEWS {
        let local = 5000 + u16::try_from(idx).expect("u16");
        reg.start_with(
            local,
            None,
            Duration::from_secs(60),
            None,
            "box.tail.ts.net",
            |_hp, _lp| async { Ok(()) },
            Arc::clone(&stop_fn),
        )
        .await
        .expect("within limit");
    }

    let err = reg
        .start_with(
            6000,
            None,
            Duration::from_secs(60),
            None,
            "box.tail.ts.net",
            |_hp, _lp| async { Ok(()) },
            Arc::clone(&stop_fn),
        )
        .await
        .expect_err("must reject beyond concurrency limit");
    assert!(err.contains("too many active previews"));

    // Updating an already-tracked port is still allowed at the cap.
    reg.start_with(
        6001,
        Some(PREVIEW_PORT_MIN),
        Duration::from_secs(60),
        None,
        "box.tail.ts.net",
        |_hp, _lp| async { Ok(()) },
        Arc::clone(&stop_fn),
    )
    .await
    .expect("updating tracked port allowed");

    // Shutdown runs stops concurrently: verify true in-flight overlap deterministically
    // rather than relying on a tight wall-clock threshold that can flake under CI load.
    let started = std::time::Instant::now();
    let count = Arc::new(AtomicUsize::new(0));
    let in_flight = Arc::new(AtomicUsize::new(0));
    let max_in_flight = Arc::new(AtomicUsize::new(0));
    let cnt = Arc::clone(&count);
    let cur = Arc::clone(&in_flight);
    let peak = Arc::clone(&max_in_flight);
    reg.cleanup_all_with(move |_port| {
        let c = Arc::clone(&cnt);
        let cur = Arc::clone(&cur);
        let peak = Arc::clone(&peak);
        async move {
            let active = cur.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(active, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(50)).await;
            cur.fetch_sub(1, Ordering::SeqCst);
            c.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    })
    .await;
    assert_eq!(count.load(Ordering::SeqCst), MAX_CONCURRENT_PREVIEWS);
    assert!(
        max_in_flight.load(Ordering::SeqCst) >= 2,
        "cleanup_all_with must execute stop callbacks concurrently (peak={})",
        max_in_flight.load(Ordering::SeqCst)
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "cleanup_all_with should complete promptly; took {:?}",
        started.elapsed()
    );
}
