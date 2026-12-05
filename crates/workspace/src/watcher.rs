//! Filtered filesystem watcher backed by `notify`.
//!
//! Walks non-ignored directories so heavy folders (`node_modules`, `target`,
//! `.git`, `.codegraph`) never consume OS watches, and coalesces mutating
//! filesystem events into a lock-free dirty flag plus a bounded set of changed
//! paths so the UI can refresh only the affected Git repository.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

const MAX_TRACKED_PATHS: usize = 512;
const MAX_WATCHED_DIRS: usize = 4_096;

fn is_ignored_component(name: &std::ffi::OsStr) -> bool {
    matches!(
        name.to_str(),
        Some(
            ".git"
                | "target"
                | "node_modules"
                | ".codegraph"
                | "dist"
                | "build"
                | ".next"
                | ".nuxt"
                | "venv"
                | ".venv"
                | "__pycache__"
                | "vendor"
                | ".cargo"
                | ".cache"
        )
    )
}

/// Batch of filesystem changes coalesced since the last poll.
#[derive(Debug, Default)]
pub struct DirtyBatch {
    pub paths: Vec<PathBuf>,
    /// True when more than `MAX_TRACKED_PATHS` distinct paths changed before
    /// draining, signalling callers to perform a full refresh.
    pub overflow: bool,
}

#[derive(Default)]
struct DirtyState {
    paths: HashSet<PathBuf>,
    overflow: bool,
}

pub struct WorkspaceWatcher {
    root: PathBuf,
    _watcher: RecommendedWatcher,
    dirty: Arc<AtomicBool>,
    state: Arc<Mutex<DirtyState>>,
}

impl WorkspaceWatcher {
    pub fn watch(root: &Path) -> Result<Self, String> {
        let dirty = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(DirtyState::default()));
        let flag = Arc::clone(&dirty);
        let state_cb = Arc::clone(&state);

        let mut watcher = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
            let Ok(event) = res else {
                return;
            };
            if !matches!(
                event.kind,
                EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
            ) {
                return;
            }
            let relevant: Vec<PathBuf> = event
                .paths
                .into_iter()
                .filter(|p| !p.components().any(|c| is_ignored_component(c.as_os_str())))
                .collect();
            if relevant.is_empty() {
                return;
            }
            if let Ok(mut guard) = state_cb.lock() {
                if !guard.overflow {
                    for path in relevant {
                        if guard.paths.len() >= MAX_TRACKED_PATHS {
                            guard.overflow = true;
                            guard.paths.clear();
                            break;
                        }
                        guard.paths.insert(path);
                    }
                }
            }
            flag.store(true, Ordering::Release);
        })
        .map_err(|e| format!("watcher init failed: {e}"))?;

        // Watch root and non-ignored subdirectories selectively instead of
        // `RecursiveMode::Recursive`, which would traverse `node_modules`,
        // `target`, and `.git` and block or exhaust OS watch limits.
        watcher
            .watch(root, RecursiveMode::NonRecursive)
            .map_err(|e| format!("watcher subscribe failed: {e}"))?;

        let mut stack = vec![root.to_path_buf()];
        let mut watched = 1usize;
        while let Some(dir) = stack.pop() {
            if watched >= MAX_WATCHED_DIRS {
                break;
            }
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                if watched >= MAX_WATCHED_DIRS {
                    break;
                }
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if !ft.is_dir() {
                    continue;
                }
                if is_ignored_component(&entry.file_name()) {
                    continue;
                }
                let sub = entry.path();
                if watcher.watch(&sub, RecursiveMode::NonRecursive).is_ok() {
                    watched += 1;
                    stack.push(sub);
                }
            }
        }

        Ok(Self {
            root: root.to_path_buf(),
            _watcher: watcher,
            dirty,
            state,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Returns `true` once if any relevant filesystem change occurred since the
    /// last check.
    pub fn take_dirty(&self) -> bool {
        self.take_dirty_paths().is_some()
    }

    /// Drains the coalesced set of changed paths if any relevant filesystem
    /// event occurred since the last check.
    pub fn take_dirty_paths(&self) -> Option<DirtyBatch> {
        if !self.dirty.swap(false, Ordering::AcqRel) {
            return None;
        }
        let Ok(mut guard) = self.state.lock() else {
            return Some(DirtyBatch {
                paths: Vec::new(),
                overflow: true,
            });
        };
        let overflow = guard.overflow;
        guard.overflow = false;
        let paths = guard.paths.drain().collect();
        Some(DirtyBatch { paths, overflow })
    }
}
