//! Pure synchronous single-writer state machine ([`TerminalWorld`]) for ACP `terminal/*`
//! subprocess slots, bounded output ring buffers, generation fencing, and exit bookkeeping.
//!
//! All state transitions happen synchronously with zero nested locks, zero `.await` points, and
//! zero blocking I/O. [`crate::terminal::TerminalManager`] wraps this world behind a single leaf
//! mutex and executes process spawn/kill/pipe I/O effects outside the lock.

use std::collections::{HashMap, VecDeque};

use tokio::sync::{oneshot, watch};

pub(crate) const MAX_CONCURRENT_TERMINALS: usize = 32;
pub(crate) const MAX_RETAINED_TERMINALS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExitState {
    Running,
    Exited(Option<i32>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CreateReservation {
    pub(crate) generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TerminalOutputSnapshot {
    pub(crate) bytes: Vec<u8>,
    pub(crate) truncated: bool,
    pub(crate) exited: bool,
    pub(crate) exit_code: Option<i32>,
}

pub(crate) enum WaitForExitHandle {
    AlreadyExited(Option<i32>),
    Pending(watch::Receiver<ExitState>),
}

pub(crate) struct ReleaseOutcome {
    pub(crate) existed: bool,
    pub(crate) kill_tx: Option<oneshot::Sender<()>>,
}

pub(crate) struct ResetBatch {
    pub(crate) kill_txs: Vec<oneshot::Sender<()>>,
    pub(crate) exit_watchers: Vec<watch::Receiver<ExitState>>,
}

struct TerminalSlot {
    output: VecDeque<u8>,
    byte_limit: usize,
    truncated: bool,
    exit_code: Option<i32>,
    exited: bool,
    kill_tx: Option<oneshot::Sender<()>>,
    exit_rx: watch::Receiver<ExitState>,
}

/// Single-writer pure state machine owning all active ACP terminal slots and capacity accounting.
pub(crate) struct TerminalWorld {
    next_id: u64,
    generation: u64,
    closed: bool,
    max_slots: usize,
    max_retained_entries: usize,
    reserved_slots: usize,
    entries: HashMap<String, TerminalSlot>,
    exited_order: VecDeque<String>,
}

impl Default for TerminalWorld {
    fn default() -> Self {
        Self::with_limits(MAX_CONCURRENT_TERMINALS, MAX_RETAINED_TERMINALS)
    }
}

impl TerminalWorld {
    #[cfg(test)]
    #[must_use]
    pub(crate) fn new(max_slots: usize) -> Self {
        Self::with_limits(max_slots, MAX_RETAINED_TERMINALS.max(max_slots))
    }

    #[must_use]
    pub(crate) fn with_limits(max_slots: usize, max_retained_entries: usize) -> Self {
        Self {
            next_id: 0,
            generation: 0,
            closed: false,
            max_slots,
            max_retained_entries: max_retained_entries.max(max_slots),
            reserved_slots: 0,
            entries: HashMap::new(),
            exited_order: VecDeque::new(),
        }
    }

    fn evict_exited_over_limit(&mut self) {
        while self.entries.len() > self.max_retained_entries {
            let Some(oldest_id) = self.exited_order.pop_front() else {
                break;
            };
            self.entries.remove(&oldest_id);
        }
    }

    /// Reserves one concurrent terminal slot and snapshots the current generation fence.
    pub(crate) fn begin_create(&mut self) -> Result<CreateReservation, String> {
        if self.closed {
            return Err("terminal manager is closed".to_owned());
        }
        if self.reserved_slots >= self.max_slots {
            return Err(format!(
                "maximum concurrent terminals ({}) reached; release completed terminals first",
                self.max_slots
            ));
        }
        self.reserved_slots += 1;
        Ok(CreateReservation {
            generation: self.generation,
        })
    }

    /// Releases a previously reserved slot without touching `entries` (used when spawn fails,
    /// when a reset/close races with spawn, or when an already-released child finishes reaping).
    pub(crate) fn release_reserved_slot(&mut self) {
        self.reserved_slots = self.reserved_slots.saturating_sub(1);
    }

    /// Commits a newly spawned child into the active table if the manager was neither closed nor
    /// reset since [`Self::begin_create`].
    ///
    /// On `Err(())`, the caller MUST terminate and reap the child process and then release the
    /// reserved slot via [`Self::release_reserved_slot`].
    pub(crate) fn commit_create(
        &mut self,
        reservation: CreateReservation,
        byte_limit: usize,
        kill_tx: oneshot::Sender<()>,
        exit_rx: watch::Receiver<ExitState>,
    ) -> Result<String, ()> {
        if self.closed || self.generation != reservation.generation {
            return Err(());
        }
        self.next_id = self.next_id.wrapping_add(1);
        let term_id = format!("term-{}", self.next_id);
        self.entries.insert(
            term_id.clone(),
            TerminalSlot {
                output: VecDeque::new(),
                byte_limit,
                truncated: false,
                exit_code: None,
                exited: false,
                kill_tx: Some(kill_tx),
                exit_rx,
            },
        );
        self.evict_exited_over_limit();
        Ok(term_id)
    }

    /// Appends a stdout/stderr byte chunk to an active terminal's bounded ring buffer.
    /// Silently ignores chunks for terminals already removed by `release`, `kill_all`, or `close`.
    pub(crate) fn append_output(&mut self, term_id: &str, chunk: &[u8]) {
        let Some(slot) = self.entries.get_mut(term_id) else {
            return;
        };
        let limit = slot.byte_limit;
        if chunk.len() >= limit {
            slot.output.clear();
            slot.output.extend(&chunk[chunk.len() - limit..]);
            slot.truncated = true;
            return;
        }
        let overflow = slot
            .output
            .len()
            .saturating_add(chunk.len())
            .saturating_sub(limit);
        if overflow > 0 {
            slot.output.drain(..overflow);
            slot.truncated = true;
        }
        slot.output.extend(chunk);
    }

    /// Records final child exit status (if the terminal is still registered) and atomically
    /// frees its reserved capacity slot now that the process tree and pipes are fully cleaned up.
    pub(crate) fn finish_terminal(&mut self, term_id: &str, exit_code: Option<i32>) {
        if let Some(slot) = self.entries.get_mut(term_id) {
            let was_running = !slot.exited;
            slot.exited = true;
            slot.exit_code = exit_code;
            slot.kill_tx = None;
            if was_running {
                self.exited_order.push_back(term_id.to_owned());
                self.evict_exited_over_limit();
            }
        }
        self.reserved_slots = self.reserved_slots.saturating_sub(1);
    }

    /// Snapshots buffered output and exit status for `terminal/output`.
    pub(crate) fn read_output(&self, term_id: &str) -> Result<TerminalOutputSnapshot, String> {
        let slot = self
            .entries
            .get(term_id)
            .ok_or_else(|| format!("unknown terminalId `{term_id}`"))?;
        Ok(TerminalOutputSnapshot {
            bytes: slot.output.iter().copied().collect(),
            truncated: slot.truncated,
            exited: slot.exited,
            exit_code: slot.exit_code,
        })
    }

    /// Prepares a `terminal/wait_for_exit` handle without holding the lock across `.await`.
    pub(crate) fn prepare_wait_for_exit(&self, term_id: &str) -> Result<WaitForExitHandle, String> {
        let slot = self
            .entries
            .get(term_id)
            .ok_or_else(|| format!("unknown terminalId `{term_id}`"))?;
        if slot.exited {
            Ok(WaitForExitHandle::AlreadyExited(slot.exit_code))
        } else {
            Ok(WaitForExitHandle::Pending(slot.exit_rx.clone()))
        }
    }

    /// Returns the recorded exit code if the terminal is still registered.
    #[must_use]
    pub(crate) fn exit_code(&self, term_id: &str) -> Option<i32> {
        self.entries.get(term_id).and_then(|slot| slot.exit_code)
    }

    /// Takes the one-shot kill trigger for `terminal/kill` (idempotent if already killed/exited).
    pub(crate) fn take_kill_sender(
        &mut self,
        term_id: &str,
    ) -> Result<Option<oneshot::Sender<()>>, String> {
        let slot = self
            .entries
            .get_mut(term_id)
            .ok_or_else(|| format!("unknown terminalId `{term_id}`"))?;
        Ok(slot.kill_tx.take())
    }

    /// Removes a terminal from lookup (`terminal/release`) and returns its kill trigger.
    ///
    /// The capacity slot remains reserved until the child monitor finishes reaping and calls
    /// [`Self::finish_terminal`].
    pub(crate) fn release(&mut self, term_id: &str) -> ReleaseOutcome {
        match self.entries.remove(term_id) {
            Some(mut slot) => {
                if slot.exited {
                    self.exited_order.retain(|id| id != term_id);
                }
                ReleaseOutcome {
                    existed: true,
                    kill_tx: slot.kill_tx.take(),
                }
            }
            None => ReleaseOutcome {
                existed: false,
                kill_tx: None,
            },
        }
    }

    /// Advances the generation fence, optionally seals against future creates (`close`), and
    /// drains all active entries so the caller can fire kill signals and await exit watchers
    /// strictly outside the lock.
    pub(crate) fn drain_for_reset(&mut self, close: bool) -> ResetBatch {
        if close {
            self.closed = true;
        }
        self.generation = self.generation.wrapping_add(1);
        self.exited_order.clear();
        let mut kill_txs = Vec::with_capacity(self.entries.len());
        let mut exit_watchers = Vec::with_capacity(self.entries.len());
        for (_, mut slot) in self.entries.drain() {
            exit_watchers.push(slot.exit_rx);
            if let Some(tx) = slot.kill_tx.take() {
                kill_txs.push(tx);
            }
        }
        ResetBatch {
            kill_txs,
            exit_watchers,
        }
    }

    #[cfg(test)]
    #[must_use]
    pub(crate) fn active_entry_count(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    #[must_use]
    pub(crate) fn available_slots(&self) -> usize {
        self.max_slots.saturating_sub(self.reserved_slots)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_channels() -> (
        oneshot::Sender<()>,
        oneshot::Receiver<()>,
        watch::Sender<ExitState>,
        watch::Receiver<ExitState>,
    ) {
        let (ktx, krx) = oneshot::channel();
        let (etx, erx) = watch::channel(ExitState::Running);
        (ktx, krx, etx, erx)
    }

    #[test]
    fn release_retains_capacity_slot_until_finish_terminal() {
        let mut world = TerminalWorld::new(1);
        let res = world.begin_create().expect("first slot reserved");
        assert_eq!(world.available_slots(), 0);

        let (ktx, _krx, _etx, erx) = dummy_channels();
        let tid = world.commit_create(res, 1024, ktx, erx).expect("committed");
        assert_eq!(world.active_entry_count(), 1);

        // Release removes lookup entry and returns kill trigger, but slot stays reserved until reap.
        let rel = world.release(&tid);
        assert!(rel.existed);
        assert!(rel.kill_tx.is_some());
        assert_eq!(world.active_entry_count(), 0);
        assert_eq!(world.available_slots(), 0);
        assert!(world.begin_create().is_err());

        // Once the monitor finishes reaping the released child, capacity is restored.
        world.finish_terminal(&tid, Some(0));
        assert_eq!(world.available_slots(), 1);
        assert!(world.begin_create().is_ok());
    }

    #[test]
    fn reset_generation_fence_rejects_in_flight_commit_and_close_seals() {
        let mut world = TerminalWorld::new(4);
        let res1 = world.begin_create().expect("reserved before reset");
        let _batch = world.drain_for_reset(false);

        let (ktx1, _krx1, _etx1, erx1) = dummy_channels();
        assert!(
            world.commit_create(res1, 1024, ktx1, erx1).is_err(),
            "stale generation must be rejected"
        );
        world.release_reserved_slot();
        assert_eq!(world.available_slots(), 4);

        // Non-closing reset still allows subsequent creates.
        let res2 = world.begin_create().expect("create allowed after kill_all");
        let (ktx2, _krx2, _etx2, erx2) = dummy_channels();
        let tid = world
            .commit_create(res2, 1024, ktx2, erx2)
            .expect("commit after kill_all");
        assert_eq!(world.active_entry_count(), 1);

        // Closing reset drains active entries and seals against any future creates.
        let close_batch = world.drain_for_reset(true);
        assert_eq!(close_batch.kill_txs.len(), 1);
        assert_eq!(close_batch.exit_watchers.len(), 1);
        assert_eq!(world.active_entry_count(), 0);
        assert!(world.begin_create().is_err());

        world.finish_terminal(&tid, None);
        assert_eq!(world.available_slots(), 4);
    }

    #[test]
    fn ring_buffer_truncates_and_preserves_tail_bytes() {
        let mut world = TerminalWorld::new(2);
        let res = world.begin_create().expect("slot");
        let (ktx, _krx, _etx, erx) = dummy_channels();
        let tid = world.commit_create(res, 8, ktx, erx).expect("commit");

        world.append_output(&tid, b"12345");
        let snap1 = world.read_output(&tid).expect("snap1");
        assert_eq!(snap1.bytes, b"12345");
        assert!(!snap1.truncated);

        world.append_output(&tid, b"67890");
        let snap2 = world.read_output(&tid).expect("snap2");
        assert_eq!(snap2.bytes, b"34567890");
        assert!(snap2.truncated);

        // Chunk larger than limit keeps only the tail `limit` bytes.
        world.append_output(&tid, b"abcdefghijkl");
        let snap3 = world.read_output(&tid).expect("snap3");
        assert_eq!(snap3.bytes, b"efghijkl");
        assert!(snap3.truncated);

        world.finish_terminal(&tid, Some(42));
        let snap4 = world.read_output(&tid).expect("snap4");
        assert!(snap4.exited);
        assert_eq!(snap4.exit_code, Some(42));
        assert!(matches!(
            world.prepare_wait_for_exit(&tid).expect("wait"),
            WaitForExitHandle::AlreadyExited(Some(42))
        ));
    }

    #[test]
    fn unknown_terminal_and_idempotent_kill_behave_cleanly() {
        let mut world = TerminalWorld::new(2);
        assert!(world.read_output("term-999").is_err());
        assert!(world.prepare_wait_for_exit("term-999").is_err());
        assert!(world.take_kill_sender("term-999").is_err());
        let rel = world.release("term-999");
        assert!(!rel.existed);
        assert!(rel.kill_tx.is_none());

        let res = world.begin_create().expect("slot");
        let (ktx, _krx, _etx, erx) = dummy_channels();
        let tid = world.commit_create(res, 1024, ktx, erx).expect("commit");
        assert!(world.take_kill_sender(&tid).expect("first kill").is_some());
        assert!(world.take_kill_sender(&tid).expect("second kill").is_none());
    }

    #[test]
    fn unreleased_exited_terminals_are_fifo_evicted_without_evicting_running() {
        let mut world = TerminalWorld::with_limits(2, 4);

        // Keep one terminal running throughout.
        let r_run = world.begin_create().expect("running slot");
        let (ktx, _krx, _etx, erx) = dummy_channels();
        let running_id = world.commit_create(r_run, 1024, ktx, erx).expect("commit");

        // Create and finish 6 terminals without ever calling `release`.
        let mut exited_ids = Vec::new();
        for i in 0..6 {
            let res = world.begin_create().expect("slot");
            let (ktx, _krx, _etx, erx) = dummy_channels();
            let tid = world.commit_create(res, 1024, ktx, erx).expect("commit");
            world.append_output(&tid, format!("out-{i}").as_bytes());
            world.finish_terminal(&tid, Some(i));
            exited_ids.push(tid);
            assert!(
                world.active_entry_count() <= 4,
                "retained entries must stay bounded at cap"
            );
        }

        // Running terminal + 3 newest exited terminals remain; oldest 3 exited were evicted.
        assert_eq!(world.active_entry_count(), 4);
        assert!(world.read_output(&running_id).is_ok());
        for evicted in &exited_ids[..3] {
            assert!(
                world.read_output(evicted).is_err(),
                "{evicted} should have been FIFO-evicted"
            );
        }
        for retained in &exited_ids[3..] {
            let snap = world
                .read_output(retained)
                .expect("recent exited terminal must remain readable");
            assert!(snap.exited);
        }

        // Releasing an exited entry removes it from the eviction queue so no ghost IDs linger.
        assert!(world.release(&exited_ids[3]).existed);
        assert_eq!(world.exited_order.len(), 2);
        assert_eq!(world.active_entry_count(), 3);
    }
}
