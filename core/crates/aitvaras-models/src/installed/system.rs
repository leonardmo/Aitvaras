//! What this device has room for.

use std::path::Path;

/// This device's disk and memory, replaced in tests.
pub trait System: Send + Sync + std::fmt::Debug {
    /// Bytes free for this user where `folder` is. Blocks.
    fn free_disk(&self, folder: &Path) -> std::io::Result<u64>;

    /// All of this device's memory in bytes; `None` if it can't be read.
    /// Blocks.
    fn memory(&self) -> Option<u64>;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ThisSystem;

impl System for ThisSystem {
    #[cfg(unix)]
    fn free_disk(&self, folder: &Path) -> std::io::Result<u64> {
        let disk = rustix::fs::statvfs(folder)?;
        Ok(disk.f_bavail.saturating_mul(disk.f_frsize))
    }

    #[cfg(not(unix))]
    fn free_disk(&self, _folder: &Path) -> std::io::Result<u64> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    #[cfg(target_os = "macos")]
    fn memory(&self) -> Option<u64> {
        let said = std::process::Command::new("/usr/sbin/sysctl")
            .args(["-n", "hw.memsize"])
            .output()
            .ok()?;
        String::from_utf8(said.stdout).ok()?.trim().parse().ok()
    }

    /// A container may have less than its machine.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn memory(&self) -> Option<u64> {
        let all = std::fs::read_to_string("/proc/meminfo").ok()?;
        let line = all
            .lines()
            .find_map(|line| line.strip_prefix("MemTotal:"))?;
        let kib: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
        let machine = kib.saturating_mul(1024);
        let limit = std::fs::read_to_string("/sys/fs/cgroup/memory.max")
            .ok()
            .and_then(|limit| limit.trim().parse().ok());
        Some(limit.map_or(machine, |limit: u64| limit.min(machine)))
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "android")))]
    fn memory(&self) -> Option<u64> {
        None
    }
}

/// How much of `memory` a model may take. The rest is for the system and the
/// user's own programs, and a Mac gives its GPU no more either.
pub fn for_models(memory: u64) -> u64 {
    memory / 4 * 3
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "android"))]
    #[test]
    fn this_device_has_memory_and_a_disk() {
        assert!(ThisSystem.memory().unwrap() > 1 << 28);
        assert!(ThisSystem.free_disk(Path::new("/")).is_ok());
    }
}
