use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::sync::watch;

use crate::agent::AgentHandle;
use crate::plan_store::CanonicalPlanStep;
use crate::session_reconcile::SnapshotItem;

pub(crate) const MAX_IN_FLIGHT_LOADS: usize = 128;

/// Shared result of a single-flight `session/load` operation.
#[derive(Clone)]
pub(crate) struct AgentLoadOutcome {
    pub(crate) loaded_from_agent: bool,
    pub(crate) short_circuited: bool,
    pub(crate) items: Vec<SnapshotItem>,
    pub(crate) plan: Vec<CanonicalPlanStep>,
    pub(crate) config_options: Vec<Value>,
    pub(crate) usage: Option<Value>,
}

impl AgentLoadOutcome {
    pub(crate) fn from_cache(
        agent: &AgentHandle,
        session_id: &str,
        loaded: bool,
        short: bool,
    ) -> Self {
        Self {
            loaded_from_agent: loaded,
            short_circuited: short,
            items: Vec::new(),
            plan: Vec::new(),
            config_options: agent.cached_config_options(session_id).unwrap_or_default(),
            usage: None,
        }
    }
}

type InFlightMap = HashMap<(String, String), watch::Receiver<Option<Arc<AgentLoadOutcome>>>>;

struct LeaderGuard {
    map: Arc<Mutex<InFlightMap>>,
    key: (String, String),
}

impl Drop for LeaderGuard {
    fn drop(&mut self) {
        self.map
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.key);
    }
}

/// Coalesces concurrent `POST /api/sessions/{id}/open` calls per `(agent_id, session_id)` so
/// multiple clients (e.g. Web + Android) share a single `session/load` replay without interleaving.
#[derive(Clone, Default)]
pub(crate) struct SessionLoadCoordinator {
    in_flight: Arc<Mutex<InFlightMap>>,
}

impl SessionLoadCoordinator {
    /// Runs `loader` in a detached task so leader HTTP disconnects cannot abort replay collection
    /// or poison followers/retries, and enforces a hard `MAX_IN_FLIGHT_LOADS` concurrency ceiling
    /// (returning `None` when saturated so callers fall back cleanly to SQLite snapshots).
    pub(crate) async fn run_or_join<F, Fut>(
        &self,
        agent_id: &str,
        session_id: &str,
        loader: F,
    ) -> Option<Arc<AgentLoadOutcome>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = AgentLoadOutcome> + Send + 'static,
    {
        let key = (agent_id.to_owned(), session_id.to_owned());
        let (mut rx, leader_tx) = {
            let mut guard = self
                .in_flight
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(existing) = guard.get(&key) {
                (existing.clone(), None)
            } else {
                if guard.len() >= MAX_IN_FLIGHT_LOADS {
                    return None;
                }
                let (tx, rx) = watch::channel(None);
                guard.insert(key.clone(), rx.clone());
                (rx, Some(tx))
            }
        };
        if let Some(tx) = leader_tx {
            let map = Arc::clone(&self.in_flight);
            let fut = loader();
            tokio::spawn(async move {
                let _cleanup = LeaderGuard { map, key };
                let outcome = Arc::new(fut.await);
                let _ = tx.send(Some(outcome));
            });
        }
        if let Some(outcome) = rx.borrow().clone() {
            return Some(outcome);
        }
        while rx.changed().await.is_ok() {
            if let Some(outcome) = rx.borrow().clone() {
                return Some(outcome);
            }
        }
        None
    }
}
