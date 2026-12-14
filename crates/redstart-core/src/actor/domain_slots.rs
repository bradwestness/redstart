//! Pure single-writer domain-scoped host generation and latest-wins slot sequencer (`CoreDomainSlots`)
//! exported via `UniFFI` for Fleet, Workspace Inspector, and Session Refresh coordination.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use super::core_inner::ClientCoreInner;
use super::types::CoreDomainSlotTicket;

const MAX_DOMAINS: usize = 32;
const MAX_SLOTS_PER_DOMAIN: usize = 64;

#[derive(Debug)]
struct DomainSlotGroup {
    host_gen: i64,
    slots: HashMap<String, i64>,
    slot_order: VecDeque<String>,
}

impl DomainSlotGroup {
    fn new(host_gen: i64) -> Self {
        Self {
            host_gen,
            slots: HashMap::new(),
            slot_order: VecDeque::new(),
        }
    }

    fn set_slot(&mut self, slot: String, seq: i64) {
        if let Some(pos) = self.slot_order.iter().position(|k| k == &slot) {
            self.slot_order.remove(pos);
        }
        self.slots.insert(slot.clone(), seq);
        self.slot_order.push_back(slot);
        while self.slot_order.len() > MAX_SLOTS_PER_DOMAIN {
            if let Some(evicted) = self.slot_order.pop_front() {
                self.slots.remove(&evicted);
            }
        }
    }

    fn remove_slot(&mut self, slot: &str) {
        if self.slots.remove(slot).is_some()
            && let Some(pos) = self.slot_order.iter().position(|k| k == slot)
        {
            self.slot_order.remove(pos);
        }
    }
}

/// Pure single-writer state managing domain-scoped host generations and named latest-wins slots.
#[derive(Debug, Default)]
pub(crate) struct DomainSlotsState {
    next_seq: i64,
    next_host_gen: i64,
    default_host_gen: i64,
    domains: HashMap<String, DomainSlotGroup>,
    domain_order: VecDeque<String>,
}

impl DomainSlotsState {
    fn bump_seq(&mut self) -> i64 {
        self.next_seq = self.next_seq.wrapping_add(1);
        if self.next_seq <= 0 {
            self.next_seq = 1;
        }
        self.next_seq
    }

    fn bump_host_gen(&mut self) -> i64 {
        self.next_host_gen = self.next_host_gen.wrapping_add(1);
        if self.next_host_gen <= 0 {
            self.next_host_gen = 1;
        }
        self.next_host_gen
    }

    fn touch_domain_lru(&mut self, domain: &str) {
        if let Some(pos) = self.domain_order.iter().position(|k| k == domain) {
            self.domain_order.remove(pos);
        }
        self.domain_order.push_back(domain.to_owned());
    }

    fn get_or_insert_domain(&mut self, domain: &str) -> &mut DomainSlotGroup {
        if !self.domains.contains_key(domain) {
            let mut evicted_any = false;
            while self.domains.len() >= MAX_DOMAINS {
                if let Some(evicted) = self.domain_order.pop_front() {
                    self.domains.remove(&evicted);
                    evicted_any = true;
                } else {
                    break;
                }
            }
            if evicted_any {
                // Advance the fallback floor so an evicted domain never reverts to an older gen
                // or resurrects previously fenced host_gen checks.
                self.default_host_gen = self.bump_host_gen();
            }
            let init_gen = self.default_host_gen;
            self.domains
                .insert(domain.to_owned(), DomainSlotGroup::new(init_gen));
        }
        self.touch_domain_lru(domain);
        let fallback = self.default_host_gen;
        self.domains
            .entry(domain.to_owned())
            .or_insert_with(|| DomainSlotGroup::new(fallback))
    }

    pub(crate) fn host_gen(&self, domain: &str) -> i64 {
        self.domains
            .get(domain)
            .map_or(self.default_host_gen, |d| d.host_gen)
    }

    pub(crate) fn is_host_current(&self, domain: &str, expected_host_gen: i64) -> bool {
        self.host_gen(domain) == expected_host_gen
    }

    pub(crate) fn reset_host(&mut self, domain: &str) -> i64 {
        let next_gen = self.bump_host_gen();
        let group = self.get_or_insert_domain(domain);
        group.host_gen = next_gen;
        group.slots.clear();
        group.slot_order.clear();
        next_gen
    }

    pub(crate) fn begin_slot(
        &mut self,
        domain: &str,
        slot: &str,
        expected_host_gen: Option<i64>,
    ) -> Option<CoreDomainSlotTicket> {
        if let Some(expected) = expected_host_gen
            && self.host_gen(domain) != expected
        {
            return None;
        }
        let op_seq = self.bump_seq();
        let group = self.get_or_insert_domain(domain);
        let host_gen = group.host_gen;
        group.set_slot(slot.to_owned(), op_seq);
        Some(CoreDomainSlotTicket { host_gen, op_seq })
    }

    pub(crate) fn invalidate_slot(&mut self, domain: &str, slot: &str) {
        if let Some(group) = self.domains.get_mut(domain) {
            group.remove_slot(slot);
        }
    }

    pub(crate) fn is_slot_current(
        &self,
        domain: &str,
        slot: &str,
        host_gen: i64,
        op_seq: i64,
    ) -> bool {
        self.domains.get(domain).is_some_and(|group| {
            group.host_gen == host_gen && group.slots.get(slot).copied() == Some(op_seq)
        })
    }

    pub(crate) fn clear_all(&mut self) {
        // Advance the fallback floor so even previously uninserted domains are fenced on clear.
        self.default_host_gen = self.bump_host_gen();
        self.domains.clear();
        self.domain_order.clear();
    }
}

/// Focused `UniFFI` handle for a named domain's host generation and latest-wins slot counters,
/// backed by the single shared [`ClientCoreInner`] state machine.
#[derive(uniffi::Object)]
pub struct CoreDomainSlots {
    domain: String,
    inner: Arc<ClientCoreInner>,
}

impl CoreDomainSlots {
    pub(crate) fn from_inner(domain: String, inner: Arc<ClientCoreInner>) -> Arc<Self> {
        Arc::new(Self { domain, inner })
    }
}

#[uniffi::export]
impl CoreDomainSlots {
    /// Creates a standalone [`CoreDomainSlots`] handle (primarily for isolated tests).
    #[uniffi::constructor]
    #[must_use]
    pub fn new(domain: String) -> Arc<Self> {
        Self::from_inner(domain, ClientCoreInner::new())
    }

    #[must_use]
    pub fn host_gen(&self) -> i64 {
        self.inner
            .with_state(|s| s.domain_slots.host_gen(&self.domain))
    }

    #[must_use]
    pub fn is_host_current(&self, expected_host_gen: i64) -> bool {
        self.inner.with_state(|s| {
            !s.closed
                && s.domain_slots
                    .is_host_current(&self.domain, expected_host_gen)
        })
    }

    #[must_use]
    pub fn reset_host(&self) -> i64 {
        self.inner.with_state(|s| {
            if s.closed {
                s.domain_slots.host_gen(&self.domain)
            } else {
                s.domain_slots.reset_host(&self.domain)
            }
        })
    }

    #[must_use]
    pub fn begin_slot(
        &self,
        slot: &str,
        expected_host_gen: Option<i64>,
    ) -> Option<CoreDomainSlotTicket> {
        self.inner.with_state(|s| {
            if s.closed {
                None
            } else {
                s.domain_slots
                    .begin_slot(&self.domain, slot, expected_host_gen)
            }
        })
    }

    pub fn invalidate_slot(&self, slot: &str) {
        self.inner
            .with_state(|s| s.domain_slots.invalidate_slot(&self.domain, slot));
    }

    #[must_use]
    pub fn is_slot_current(&self, slot: &str, host_gen: i64, op_seq: i64) -> bool {
        self.inner.with_state(|s| {
            !s.closed
                && s.domain_slots
                    .is_slot_current(&self.domain, slot, host_gen, op_seq)
        })
    }
}
