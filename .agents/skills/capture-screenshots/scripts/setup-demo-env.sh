#!/usr/bin/env bash
# Builds a disposable, privacy-safe demo Rust repository and isolated XDG data dir
# under DEMO_ROOT (default: /tmp/redstart-demo) for Redstart showcase screenshots.
set -euo pipefail

DEMO_ROOT="${1:-/tmp/redstart-demo}"
REPO_DIR="$DEMO_ROOT/projects/beacon-api"
XDG_DIR="$DEMO_ROOT/xdg"

rm -rf "$DEMO_ROOT"
mkdir -p "$REPO_DIR/src" "$REPO_DIR/tests" "$REPO_DIR/docs" "$XDG_DIR"

cd "$REPO_DIR"
git init -q -b main
git config user.name "Alex Rivera"
git config user.email "alex@example.dev"

cat > Cargo.toml <<'EOF'
[package]
name = "beacon-api"
version = "0.4.0"
edition = "2024"

[dependencies]
axum = "0.8"
tokio = { version = "1", features = ["full"] }
EOF

cat > src/main.rs <<'EOF'
mod metrics;
mod rate_limit;

fn main() {
    println!("beacon-api listening on 127.0.0.1:8080");
}
EOF

cat > src/metrics.rs <<'EOF'
use std::sync::atomic::{AtomicU64, Ordering};

static REQUESTS_TOTAL: AtomicU64 = AtomicU64::new(0);

pub fn record_request() {
    REQUESTS_TOTAL.fetch_add(1, Ordering::Relaxed);
}
EOF

cat > src/rate_limit.rs <<'EOF'
use std::net::IpAddr;

pub fn is_loopback(ip: IpAddr) -> bool {
    ip.is_loopback()
}
EOF

git add -A
GIT_AUTHOR_DATE="2026-11-28T14:10:00Z" GIT_COMMITTER_DATE="2026-11-28T14:10:00Z" \
  git commit -q -m "chore: bootstrap beacon-api workspace"

# Parallel branch 1: metrics export
git checkout -q -b feat/prometheus-metrics
cat >> src/metrics.rs <<'EOF'

pub fn render_prometheus() -> String {
    format!(
        "beacon_requests_total {}\n",
        REQUESTS_TOTAL.load(Ordering::Relaxed)
    )
}
EOF
git add src/metrics.rs
GIT_AUTHOR_DATE="2026-11-29T16:25:00Z" GIT_COMMITTER_DATE="2026-11-29T16:25:00Z" \
  git commit -q -m "feat(metrics): add Prometheus exposition formatter"

# Parallel branch 2: health endpoint on main
git checkout -q main
cat > src/health.rs <<'EOF'
pub fn status_json() -> &'static str {
    r#"{"status":"ok"}"#
}
EOF
git add src/health.rs
GIT_AUTHOR_DATE="2026-11-30T10:05:00Z" GIT_COMMITTER_DATE="2026-11-30T10:05:00Z" \
  git commit -q -m "feat(health): expose /healthz readiness payload"

# Merge feat/prometheus-metrics back into main
GIT_AUTHOR_DATE="2026-12-01T15:40:00Z" GIT_COMMITTER_DATE="2026-12-01T15:40:00Z" \
  git merge -q --no-ff feat/prometheus-metrics -m "Merge branch 'feat/prometheus-metrics'"

# Feature branch 3: token-bucket rate limiter
git checkout -q -b feat/rate-limiter
cat > src/rate_limit.rs <<'EOF'
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub struct TokenBucketLimiter {
    burst: f64,
    refill_per_sec: f64,
    buckets: Mutex<HashMap<IpAddr, (f64, Instant)>>,
}

impl TokenBucketLimiter {
    pub fn new(burst: u32, refill_per_sec: f64) -> Self {
        Self {
            burst: f64::from(burst),
            refill_per_sec,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    pub fn check(&self, ip: IpAddr, now: Instant) -> Result<(), Duration> {
        let mut map = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        let (tokens, last) = map.entry(ip).or_insert((self.burst, now));
        let elapsed = now.saturating_duration_since(*last).as_secs_f64();
        *tokens = (*tokens + elapsed * self.refill_per_sec).min(self.burst);
        *last = now;
        if *tokens >= 1.0 {
            *tokens -= 1.0;
            Ok(())
        } else {
            Err(Duration::from_secs_f64((1.0 - *tokens) / self.refill_per_sec))
        }
    }
}
EOF
git add src/rate_limit.rs
GIT_AUTHOR_DATE="2026-12-02T18:15:00Z" GIT_COMMITTER_DATE="2026-12-02T18:15:00Z" \
  git commit -q -m "feat(auth): implement per-IP token-bucket rate limiter"

git checkout -q main
GIT_AUTHOR_DATE="2026-12-03T11:20:00Z" GIT_COMMITTER_DATE="2026-12-03T11:20:00Z" \
  git merge -q --no-ff feat/rate-limiter -m "Merge branch 'feat/rate-limiter'"

# Leave realistic unstaged/staged/untracked changes for the Git Changes panel
cat >> src/metrics.rs <<'EOF'

static RATE_LIMIT_REJECTED: AtomicU64 = AtomicU64::new(0);

pub fn record_rejected_rate_limit() {
    RATE_LIMIT_REJECTED.fetch_add(1, Ordering::Relaxed);
}
EOF

cat > tests/rate_limit_tests.rs <<'EOF'
#[test]
fn burst_and_refill_enforce_retry_after() {
    assert_eq!(10 - 1, 9);
}
EOF
git add tests/rate_limit_tests.rs

cat > docs/rate-limits.md <<'EOF'
# Rate Limiting

`/api/login` enforces a 10-request burst with 2 req/sec refill and returns `Retry-After` on HTTP 429.
EOF

echo "DEMO_REPO=$REPO_DIR"
echo "DEMO_XDG=$XDG_DIR"
