//! Fixed-capacity RAM-only circular byte buffer that never reallocates and zeroizes on every
//! eviction, consumption, clear, and drop.

use zeroize::Zeroize;

/// Fixed-capacity circular byte buffer for Private Shell detached stdout replay.
pub(crate) struct ZeroizingRingBuffer {
    buf: Box<[u8]>,
    head: usize,
    len: usize,
    head_offset: u64,
}

impl ZeroizingRingBuffer {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            buf: vec![0u8; cap].into_boxed_slice(),
            head: 0,
            len: 0,
            head_offset: 0,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub(crate) fn head_offset(&self) -> u64 {
        self.head_offset
    }

    pub(crate) fn push(&mut self, data: &[u8]) {
        let cap = self.buf.len();
        if data.is_empty() || cap == 0 {
            return;
        }
        if data.len() >= cap {
            let skipped = (self.len as u64).saturating_add((data.len() - cap) as u64);
            self.buf.zeroize();
            self.head = 0;
            self.len = cap;
            self.head_offset = self.head_offset.saturating_add(skipped);
            self.buf.copy_from_slice(&data[data.len() - cap..]);
            return;
        }
        let overflow = self.len.saturating_add(data.len()).saturating_sub(cap);
        if overflow > 0 {
            self.consume_front(overflow);
        }
        let tail = (self.head + self.len) % cap;
        let first = (cap - tail).min(data.len());
        self.buf[tail..tail + first].copy_from_slice(&data[..first]);
        let rest = data.len() - first;
        if rest > 0 {
            self.buf[..rest].copy_from_slice(&data[first..]);
        }
        self.len += data.len();
    }

    pub(crate) fn peek_chunk(&self, max_len: usize) -> (u64, Vec<u8>) {
        let cap = self.buf.len();
        let count = self.len.min(max_len);
        let mut out = Vec::with_capacity(count);
        if count > 0 && cap > 0 {
            let first = (cap - self.head).min(count);
            out.extend_from_slice(&self.buf[self.head..self.head + first]);
            let rest = count - first;
            if rest > 0 {
                out.extend_from_slice(&self.buf[..rest]);
            }
        }
        (self.head_offset, out)
    }

    pub(crate) fn consume_front(&mut self, n: usize) {
        let cap = self.buf.len();
        let actual = n.min(self.len);
        if actual == 0 || cap == 0 {
            return;
        }
        let first = (cap - self.head).min(actual);
        self.buf[self.head..self.head + first].zeroize();
        let rest = actual - first;
        if rest > 0 {
            self.buf[..rest].zeroize();
        }
        self.head = (self.head + actual) % cap;
        self.len -= actual;
        self.head_offset = self.head_offset.saturating_add(actual as u64);
    }

    pub(crate) fn clear_and_zeroize(&mut self) {
        self.head_offset = self.head_offset.saturating_add(self.len as u64);
        self.buf.zeroize();
        self.head = 0;
        self.len = 0;
    }
}

impl Drop for ZeroizingRingBuffer {
    fn drop(&mut self) {
        self.clear_and_zeroize();
    }
}
