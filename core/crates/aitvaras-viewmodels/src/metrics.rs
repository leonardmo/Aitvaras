//! Counted budgets (docs/TESTING.md): deterministic numbers the PR gate can
//! assert without timing noise. How many rows a screen read from the store,
//! how many patches and batches it sent.

use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Default)]
pub(crate) struct Metrics {
    rows_read: AtomicU64,
    patches_sent: AtomicU64,
    batches_sent: AtomicU64,
    stream_bytes_parsed: AtomicU64,
    stream_blocks_sent: AtomicU64,
}

impl Metrics {
    pub(crate) fn rows_read(&self, n: usize) {
        self.rows_read.fetch_add(n as u64, Ordering::Relaxed);
    }

    pub(crate) fn batch_sent(&self, patches: usize) {
        self.batches_sent.fetch_add(1, Ordering::Relaxed);
        self.patches_sent
            .fetch_add(patches as u64, Ordering::Relaxed);
    }

    pub(crate) fn stream_parsed(&self, bytes: usize) {
        self.stream_bytes_parsed
            .fetch_add(bytes as u64, Ordering::Relaxed);
    }

    pub(crate) fn stream_sent(&self, blocks: usize) {
        self.stream_blocks_sent
            .fetch_add(blocks as u64, Ordering::Relaxed);
    }

    pub(crate) fn snapshot(&self) -> MetricsSnapshot {
        MetricsSnapshot {
            rows_read: self.rows_read.load(Ordering::Relaxed),
            patches_sent: self.patches_sent.load(Ordering::Relaxed),
            batches_sent: self.batches_sent.load(Ordering::Relaxed),
            stream_bytes_parsed: self.stream_bytes_parsed.load(Ordering::Relaxed),
            stream_blocks_sent: self.stream_blocks_sent.load(Ordering::Relaxed),
        }
    }
}

/// Totals since the core started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct MetricsSnapshot {
    /// Activity rows read from the store for windows.
    pub rows_read: u64,
    pub patches_sent: u64,
    /// Listener calls.
    pub batches_sent: u64,
    /// Streaming text parsed, in bytes.
    pub stream_bytes_parsed: u64,
    /// Markdown blocks of streaming text sent to apps.
    pub stream_blocks_sent: u64,
}

impl MetricsSnapshot {
    pub fn since(self, earlier: MetricsSnapshot) -> MetricsSnapshot {
        MetricsSnapshot {
            rows_read: self.rows_read - earlier.rows_read,
            patches_sent: self.patches_sent - earlier.patches_sent,
            batches_sent: self.batches_sent - earlier.batches_sent,
            stream_bytes_parsed: self.stream_bytes_parsed - earlier.stream_bytes_parsed,
            stream_blocks_sent: self.stream_blocks_sent - earlier.stream_blocks_sent,
        }
    }
}
