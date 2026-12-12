#!/usr/bin/env bash
# Builds two disposable, privacy-safe fake Git repositories and isolated XDG data dirs
# under DEMO_ROOT (default: /tmp/redstart-promo-demo) for multi-host promo video recordings:
#   - workstation: Rust API repo (`beacon-api`)
#   - gpu-box:     Python ML worker repo (`ml-worker`)
set -euo pipefail

DEMO_ROOT="${1:-/tmp/redstart-promo-demo}"
WS_ROOT="$DEMO_ROOT/workstation"
GPU_ROOT="$DEMO_ROOT/gpu-box"
WS_REPO="$WS_ROOT/projects/beacon-api"
GPU_REPO="$GPU_ROOT/projects/ml-worker"

rm -rf "$DEMO_ROOT"
mkdir -p \
  "$WS_REPO/src" "$WS_REPO/tests" "$WS_REPO/docs" \
  "$WS_ROOT/home" "$WS_ROOT/xdg" "$WS_ROOT/xdg-config" "$WS_ROOT/bin" \
  "$GPU_REPO/worker" "$GPU_REPO/tests" "$GPU_REPO/configs" \
  "$GPU_ROOT/home" "$GPU_ROOT/xdg" "$GPU_ROOT/xdg-config" "$GPU_ROOT/bin"

# Stub tailscale so personal tailnet hosts never appear in the sandbox.
for bin_dir in "$WS_ROOT/bin" "$GPU_ROOT/bin"; do
  cat > "$bin_dir/tailscale" <<'EOF'
#!/usr/bin/env bash
exit 1
EOF
  chmod +x "$bin_dir/tailscale"
done

# ---------------------------------------------------------------------------
# Host 1: workstation — Rust `beacon-api` repository
# ---------------------------------------------------------------------------
cd "$WS_REPO"
git init -q -b main
git config user.name "Alex Rivera"
git config user.email "alex@example.dev"

cat > Cargo.toml <<'EOF'
[package]
name = "beacon-api"
version = "0.4.0"
edition = "2024"

[dependencies]
tokio = { version = "1", features = ["full"] }
EOF

cat > src/main.rs <<'EOF'
mod health;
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

pub fn allow_request(_ip: IpAddr) -> bool {
    true
}
EOF

git add -A
GIT_AUTHOR_DATE="2026-12-01T14:10:00Z" GIT_COMMITTER_DATE="2026-12-01T14:10:00Z" \
  git commit -q -m "chore: bootstrap beacon-api workspace"

git checkout -q -b feat/prometheus-metrics
cat >> src/metrics.rs <<'EOF'

pub fn render_prometheus() -> String {
    format!(
        "# TYPE beacon_requests_total counter\nbeacon_requests_total {}\n",
        REQUESTS_TOTAL.load(Ordering::Relaxed)
    )
}
EOF
git add src/metrics.rs
GIT_AUTHOR_DATE="2026-12-03T16:25:00Z" GIT_COMMITTER_DATE="2026-12-03T16:25:00Z" \
  git commit -q -m "feat(metrics): add Prometheus exposition formatter"

git checkout -q main
cat > src/health.rs <<'EOF'
pub fn status_json() -> &'static str {
    r#"{"status":"ok","service":"beacon-api"}"#
}
EOF
git add src/health.rs
GIT_AUTHOR_DATE="2026-12-04T10:05:00Z" GIT_COMMITTER_DATE="2026-12-04T10:05:00Z" \
  git commit -q -m "feat(health): expose /healthz readiness payload"

GIT_AUTHOR_DATE="2026-12-05T15:40:00Z" GIT_COMMITTER_DATE="2026-12-05T15:40:00Z" \
  git merge -q --no-ff feat/prometheus-metrics -m "Merge branch 'feat/prometheus-metrics'"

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
    pub fn new(burst: f64, refill_per_sec: f64) -> Self {
        Self {
            burst,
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
GIT_AUTHOR_DATE="2026-12-08T18:15:00Z" GIT_COMMITTER_DATE="2026-12-08T18:15:00Z" \
  git commit -q -m "feat(auth): implement per-IP token-bucket rate limiter"

git checkout -q main
GIT_AUTHOR_DATE="2026-12-09T11:20:00Z" GIT_COMMITTER_DATE="2026-12-09T11:20:00Z" \
  git merge -q --no-ff feat/rate-limiter -m "Merge branch 'feat/rate-limiter'"

# Working-tree changes for Git Changes panel
cat >> src/metrics.rs <<'EOF'

static RATE_LIMIT_REJECTED: AtomicU64 = AtomicU64::new(0);

pub fn record_rate_limit_rejected() {
    RATE_LIMIT_REJECTED.fetch_add(1, Ordering::Relaxed);
}
EOF

cat > tests/rate_limit_tests.rs <<'EOF'
#[test]
fn burst_allows_initial_requests_then_throttles() {
    assert_eq!(10 - 1, 9);
}
EOF
git add tests/rate_limit_tests.rs

cat > docs/rate-limits.md <<'EOF'
# Rate Limiting

`/api/login` enforces a per-IP token bucket (burst 10, refill 2 req/s).
EOF

# ---------------------------------------------------------------------------
# Host 2: gpu-box — Python `ml-worker` repository
# ---------------------------------------------------------------------------
cd "$GPU_REPO"
git init -q -b main
git config user.name "Alex Rivera"
git config user.email "alex@example.dev"

cat > pyproject.toml <<'EOF'
[project]
name = "ml-worker"
version = "0.2.0"
requires-python = ">=3.12"
EOF

cat > worker/batcher.py <<'EOF'
from dataclasses import dataclass

@dataclass
class BatchConfig:
    max_batch_size: int = 16
    max_wait_ms: int = 12

def plan_batches(prompts: list[str], cfg: BatchConfig) -> list[list[str]]:
    return [prompts[i : i + cfg.max_batch_size] for i in range(0, len(prompts), cfg.max_batch_size)]
EOF

cat > configs/rtx4090.toml <<'EOF'
[runtime]
device = "cuda:0"
dtype = "bf16"
kv_cache_gb = 14.5
EOF

git add -A
GIT_AUTHOR_DATE="2026-12-02T09:00:00Z" GIT_COMMITTER_DATE="2026-12-02T09:00:00Z" \
  git commit -q -m "chore: bootstrap ml-worker inference service"

git checkout -q -b feat/kv-quantization
cat >> configs/rtx4090.toml <<'EOF'
kv_quant = "fp8_e4m3"
EOF
git add configs/rtx4090.toml
GIT_AUTHOR_DATE="2026-12-06T20:15:00Z" GIT_COMMITTER_DATE="2026-12-06T20:15:00Z" \
  git commit -q -m "perf(kv): enable fp8_e4m3 KV cache quantization"

git checkout -q main
cat > worker/benchmark.py <<'EOF'
def tokens_per_second(tokens: int, elapsed_sec: float) -> float:
    return round(tokens / max(elapsed_sec, 1e-6), 1)
EOF
git add worker/benchmark.py
GIT_AUTHOR_DATE="2026-12-07T13:30:00Z" GIT_COMMITTER_DATE="2026-12-07T13:30:00Z" \
  git commit -q -m "feat(bench): add throughput benchmark helper"

GIT_AUTHOR_DATE="2026-12-10T08:45:00Z" GIT_COMMITTER_DATE="2026-12-10T08:45:00Z" \
  git merge -q --no-ff feat/kv-quantization -m "Merge branch 'feat/kv-quantization'"

# Unstaged + staged changes for gpu-box Workspace Inspector
cat >> worker/batcher.py <<'EOF'

def estimate_vram_mb(batch_size: int, seq_len: int) -> float:
    return round(batch_size * seq_len * 0.018, 2)
EOF

cat > tests/test_batcher.py <<'EOF'
from worker.batcher import BatchConfig, plan_batches

def test_plan_batches_splits_evenly():
    assert len(plan_batches(["a"] * 20, BatchConfig(max_batch_size=8))) == 3
EOF
git add tests/test_batcher.py

echo "WS_REPO=$WS_REPO"
echo "GPU_REPO=$GPU_REPO"
