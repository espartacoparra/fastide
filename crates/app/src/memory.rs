//! OS-level allocator tuning and explicit memory reclamation helpers.
//!
//! On Linux with glibc (`ptmalloc2`), freed heap chunks are often retained in
//! per-thread arenas instead of being returned to the kernel promptly. Tuning
//! `mallopt` at startup and calling `malloc_trim(0)` after releasing large
//! resources (closing tabs, diffs, terminals, palettes, or workspaces) returns
//! unused pages to the OS much faster.

#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod imp {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    // glibc `mallopt` parameters (from `<malloc.h>`).
    const M_TRIM_THRESHOLD: i32 = -1;
    const M_MMAP_THRESHOLD: i32 = -3;
    const M_ARENA_MAX: i32 = -8;

    // 128 KiB: allocations at or above this size use mmap/munmap directly,
    // returning pages to the OS immediately on drop, and the top of the heap
    // trims once 128 KiB is free.
    const THRESHOLD_BYTES: i32 = 128 * 1024;
    // Keep arena count small to avoid per-thread fragmentation.
    const MAX_ARENAS: i32 = 2;
    // Minimum interval between explicit `malloc_trim(0)` calls (milliseconds).
    const MIN_TRIM_INTERVAL_MS: u64 = 250;

    static LAST_TRIM_MS: AtomicU64 = AtomicU64::new(0);

    #[allow(unsafe_code)]
    extern "C" {
        fn mallopt(param: i32, value: i32) -> i32;
        fn malloc_trim(pad: usize) -> i32;
    }

    pub fn configure_allocator() {
        // SAFETY: `mallopt` is a standard glibc function taking plain integer
        // parameter/value pairs; calling it at process startup before spawning
        // worker threads is safe and has no preconditions beyond valid params.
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
        // SAFETY: `malloc_trim(0)` is thread-safe in glibc and releases free
        // heap pages back to the OS without invalidating live allocations.
        #[allow(unsafe_code)]
        unsafe {
            let _ = malloc_trim(0);
        }
    }

    pub fn reclaim_memory_now() {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        LAST_TRIM_MS.store(now_ms, Ordering::Relaxed);
        // SAFETY: `malloc_trim(0)` is thread-safe in glibc and releases free
        // heap pages back to the OS without invalidating live allocations.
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
    pub fn reclaim_memory_now() {}
}

/// Tunes the process allocator for low memory retention and prompt OS page release.
/// Call once at startup in `main`.
pub fn configure_allocator() {
    imp::configure_allocator();
}

/// Hints the allocator to return freed heap pages to the operating system now.
/// Safe to call frequently; throttled internally.
pub fn reclaim_memory() {
    imp::reclaim_memory();
}

/// Immediately returns freed heap pages to the operating system, bypassing the
/// normal throttle. Use after heavy teardown (e.g. switching workspaces).
pub fn reclaim_memory_now() {
    imp::reclaim_memory_now();
}
