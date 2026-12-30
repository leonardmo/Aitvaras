//! What a command printed.

use aitvaras_sandbox::terminal::Size;

/// Raw bytes kept: enough for the last 5,000 lines of most output.
const MAX: usize = 1024 * 1024;

/// In memory only, and never in `Debug` output.
pub(crate) struct Output {
    raw: Vec<u8>,
    size: Size,
}

impl Output {
    pub(crate) fn new(size: Size) -> Self {
        Output {
            raw: Vec::new(),
            size,
        }
    }

    pub(crate) fn feed(&mut self, bytes: &[u8]) {
        self.raw.extend_from_slice(bytes);
        // Rarely, not with every chunk: this moves the rest.
        if self.raw.len() > 2 * MAX {
            self.raw.drain(..self.raw.len() - MAX);
        }
    }

    pub(crate) fn resize(&mut self, size: Size) {
        self.size = size;
    }
}
