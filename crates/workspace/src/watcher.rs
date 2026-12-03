//! Recursive filesystem watcher backed by `notify`.
//!
//! Coalesces external file events into a single lock-free dirty flag so the UI
//! can refresh the Explorer tree without flooding renders.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};

pub struct WorkspaceWatcher {
    _watcher: RecommendedWatcher,
    dirty: Arc<AtomicBool>,
}

impl WorkspaceWatcher {
    pub fn watch(root: &Path) -> Result<Self, String> {
        let dirty = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&dirty);

        let mut watcher = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
            let Ok(event) = res else {
                return;
            };
            let relevant = event.paths.iter().any(|p| {
                !p.components().any(|c| {
                    let s = c.as_os_str();
                    s == ".git" || s == "target" || s == "node_modules" || s == ".codegraph"
                })
            });
            if relevant {
                flag.store(true, Ordering::Release);
            }
        })
        .map_err(|e| format!("watcher init failed: {e}"))?;

        watcher
            .watch(root, RecursiveMode::Recursive)
            .map_err(|e| format!("watcher subscribe failed: {e}"))?;

        Ok(Self {
            _watcher: watcher,
            dirty,
        })
    }

    /// Returns `true` once if any relevant filesystem change occurred since the
    /// last check.
    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }
}
