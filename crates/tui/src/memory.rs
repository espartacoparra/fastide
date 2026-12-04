//! OS-level allocator tuning and explicit memory reclamation helpers.

#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod imp {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    const M_TRIM_THRESHOLD: i32 = -1;
    const M_MMAP_THRESHOLD: i32 = -3;
    const M_ARENA_MAX: i32 = -8;
    const THRESHOLD_BYTES: i32 = 128 * 1024;
    const MAX_ARENAS: i32 = 2;
    const MIN_TRIM_INTERVAL_MS: u64 = 250;

    static LAST_TRIM_MS: AtomicU64 = AtomicU64::new(0);

    #[allow(unsafe_code)]
    extern "C" {
        fn mallopt(param: i32, value: i32) -> i32;
        fn malloc_trim(pad: usize) -> i32;
    }

    pub fn configure_allocator() {
        // SAFETY: Standard glibc `mallopt` calls with valid integer constants at startup.
        #[allow(unsafe_code)]
        unsafe {
            let _ = mallopt(M_ARENA_MAX, MAX_ARENAS);
            let _ = mallopt(M_MMAP_THRESHOLD, THRESHOLD_BYTES);
            let _ = mallopt(M_TRIM_THRESHOLD, THRESHOLD_BYTES);
        }
    }

    pub fn reclaim_memory() {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let prev = LAST_TRIM_MS.load(Ordering::Relaxed);
        if now_ms.saturating_sub(prev) < MIN_TRIM_INTERVAL_MS {
            return;
        }
        if LAST_TRIM_MS
            .compare_exchange(prev, now_ms, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
        {
            return;
        }
        // SAFETY: `malloc_trim(0)` is thread-safe in glibc and returns free heap pages.
        #[allow(unsafe_code)]
        unsafe {
            let _ = malloc_trim(0);
        }
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
mod imp {
    pub fn configure_allocator() {}
    pub fn reclaim_memory() {}
}

pub fn configure_allocator() {
    imp::configure_allocator();
}

pub fn reclaim_memory() {
    imp::reclaim_memory();
}
