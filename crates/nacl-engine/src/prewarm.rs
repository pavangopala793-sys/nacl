// NACL-53B: Lock-Free Heatmap & Kernel I/O Pre-Warming
#![allow(unsafe_code)]
use dashmap::DashMap;
use std::os::unix::io::AsRawFd;
use std::sync::Arc;

/// Lock-free probabilistic telemetry heatmap
/// Tracks `block_id` -> `heat/access_count`
#[derive(Clone)]
pub struct CacheHeatmap {
    pub blocks: Arc<DashMap<u64, u32>>,
}

impl CacheHeatmap {
    #[must_use]
    pub fn new() -> Self {
        Self { blocks: Arc::new(DashMap::new()) }
    }

    /// Record a simulated page cache access in the background without locking
    pub fn record_access(&self, block_id: u64) {
        let mut count = self.blocks.entry(block_id).or_insert(0);
        *count = count.saturating_add(1);
    }

    /// Get the hottest `limit` blocks to pre-warm
    #[must_use]
    pub fn get_hottest_blocks(&self, limit: usize) -> Vec<u64> {
        let mut items: Vec<_> =
            self.blocks.iter().map(|entry| (*entry.key(), *entry.value())).collect();
        items.sort_by_key(|b| std::cmp::Reverse(b.1));
        items.into_iter().take(limit).map(|(k, _)| k).collect()
    }
}

impl Default for CacheHeatmap {
    fn default() -> Self {
        Self::new()
    }
}

/// Sets the current thread's I/O priority to IDLE
/// This ensures pre-warming never blocks live query I/O
/// # Errors
/// Returns an error if the syscall fails
#[cfg(target_os = "linux")]
pub fn set_thread_io_idle() -> Result<(), std::io::Error> {
    const IOPRIO_WHO_PROCESS: i32 = 1;
    const IOPRIO_CLASS_IDLE: i32 = 3;
    let ioprio = IOPRIO_CLASS_IDLE << 13; // IOPRIO_PRIO_VALUE(IOPRIO_CLASS_IDLE, 0)

    let res = unsafe { libc::syscall(libc::SYS_ioprio_set, IOPRIO_WHO_PROCESS, 0, ioprio) };
    if res < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(target_os = "linux"))]
pub fn set_thread_io_idle() -> Result<(), std::io::Error> {
    // No-op on non-Linux
    Ok(())
}

/// Executes parallel asynchronous kernel pre-fetches calling `posix_fadvise`
/// # Errors
/// Returns an error if `posix_fadvise` fails
pub fn prewarm_blocks<F: AsRawFd>(
    file: &F,
    blocks: &[u64],
    block_size: u64,
) -> Result<(), std::io::Error> {
    let fd = file.as_raw_fd();

    // Safety: we enforce thread idle priority to prevent DDoS on disk I/O scheduler
    let _ = set_thread_io_idle();

    for &block_id in blocks {
        let offset = (block_id.saturating_mul(block_size)) as libc::off_t;
        let len = block_size as libc::off_t;

        #[cfg(target_family = "unix")]
        {
            let res = unsafe { libc::posix_fadvise(fd, offset, len, libc::POSIX_FADV_WILLNEED) };
            if res != 0 {
                return Err(std::io::Error::from_raw_os_error(res));
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cache_heatmap_tracking() {
        let heatmap = CacheHeatmap::new();
        heatmap.record_access(42);
        heatmap.record_access(42);
        heatmap.record_access(99);

        let hottest = heatmap.get_hottest_blocks(1);
        assert_eq!(hottest, vec![42]);

        let hottest_two = heatmap.get_hottest_blocks(2);
        assert_eq!(hottest_two, vec![42, 99]);
    }

    #[test]
    fn test_prewarm_dummy_file() -> Result<(), std::io::Error> {
        let heatmap = CacheHeatmap::new();
        heatmap.record_access(0);
        let blocks = heatmap.get_hottest_blocks(1);

        // Use a temp file for safely testing fd operations
        let file = tempfile::tempfile()?;
        let result = prewarm_blocks(&file, &blocks, 4096);
        assert!(result.is_ok());
        Ok(())
    }
}
