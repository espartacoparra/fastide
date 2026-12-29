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
#[cfg(not(windows))]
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
    #[cfg(not(windows))]
    pending_dirs: Vec<PathBuf>,
}

pub struct WorkspaceWatcher {
    root: PathBuf,
    #[cfg(windows)]
    _watcher: RecommendedWatcher,
    #[cfg(not(windows))]
    watcher: Mutex<RecommendedWatcher>,
    #[cfg(not(windows))]
    watched_dirs: Mutex<HashSet<PathBuf>>,
    dirty: Arc<AtomicBool>,
    state: Arc<Mutex<DirtyState>>,
}

#[cfg(not(windows))]
fn watch_subtree_unix(
    watcher: &mut RecommendedWatcher,
    watched_dirs: &mut HashSet<PathBuf>,
    start: &Path,
) -> bool {
    let mut overflow = false;
    let mut stack = vec![start.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if watched_dirs.len() >= MAX_WATCHED_DIRS {
            overflow = true;
            break;
        }
        if !watched_dirs.contains(&dir) {
            if watcher.watch(&dir, RecursiveMode::NonRecursive).is_ok() {
                watched_dirs.insert(dir.clone());
            } else {
                overflow = true;
                continue;
            }
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            if watched_dirs.len() >= MAX_WATCHED_DIRS {
                overflow = true;
                break;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_dir() || is_ignored_component(&entry.file_name()) {
                continue;
            }
            let sub = entry.path();
            if !watched_dirs.contains(&sub) {
                stack.push(sub);
            }
        }
    }
    overflow
}

impl WorkspaceWatcher {
    pub fn watch(root: &Path) -> Result<Self, String> {
        let dirty = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(DirtyState::default()));
        let flag = Arc::clone(&dirty);
        let state_cb = Arc::clone(&state);

        let mut watcher = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
            let Ok(event) = res else {
                if let Ok(mut guard) = state_cb.lock() {
                    guard.overflow = true;
                    guard.paths.clear();
                }
                flag.store(true, Ordering::Release);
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
            let is_create_or_modify =
                matches!(event.kind, EventKind::Create(_) | EventKind::Modify(_));
            if let Ok(mut guard) = state_cb.lock() {
                #[cfg(not(windows))]
                if is_create_or_modify {
                    for path in &relevant {
                        if path.is_dir() && guard.pending_dirs.len() < MAX_TRACKED_PATHS {
                            guard.pending_dirs.push(path.clone());
                        }
                    }
                }
                let _ = is_create_or_modify;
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

        // On Windows, `ReadDirectoryChangesW` natively supports recursive
        // watching with a single kernel handle (and the callback already
        // filters ignored folders). Registering hundreds/thousands of
        // `NonRecursive` watches on Windows opens one handle + 64KB buffer per
        // directory, locking folders and stalling I/O.
        #[cfg(windows)]
        {
            watcher
                .watch(root, RecursiveMode::Recursive)
                .map_err(|e| format!("watcher subscribe failed: {e}"))?;
            Ok(Self {
                root: root.to_path_buf(),
                _watcher: watcher,
                dirty,
                state,
            })
        }

        // On Unix (inotify/kqueue), watch root and non-ignored subdirectories
        // selectively instead of `RecursiveMode::Recursive`, which would
        // traverse `node_modules`, `target`, and `.git` and exhaust OS watches.
        #[cfg(not(windows))]
        {
            watcher
                .watch(root, RecursiveMode::NonRecursive)
                .map_err(|e| format!("watcher subscribe failed: {e}"))?;

            let mut watched_dirs = HashSet::new();
            watched_dirs.insert(root.to_path_buf());
            let initial_overflow = watch_subtree_unix(&mut watcher, &mut watched_dirs, root);
            if initial_overflow {
                if let Ok(mut guard) = state.lock() {
                    guard.overflow = true;
                }
                dirty.store(true, Ordering::Release);
            }

            Ok(Self {
                root: root.to_path_buf(),
                watcher: Mutex::new(watcher),
                watched_dirs: Mutex::new(watched_dirs),
                dirty,
                state,
            })
        }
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
        let mut overflow = guard.overflow;
        guard.overflow = false;
        let paths = guard.paths.drain().collect();
        #[cfg(not(windows))]
        let pending_dirs = std::mem::take(&mut guard.pending_dirs);
        drop(guard);

        #[cfg(not(windows))]
        if !pending_dirs.is_empty() {
            if let (Ok(mut watcher), Ok(mut watched_dirs)) =
                (self.watcher.lock(), self.watched_dirs.lock())
            {
                for dir in pending_dirs {
                    if dir.is_dir() && watch_subtree_unix(&mut watcher, &mut watched_dirs, &dir) {
                        overflow = true;
                    }
                }
            }
        }

        Some(DirtyBatch { paths, overflow })
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn unix_watcher_tracks_files_inside_newly_created_subdirectory() {
        let root = std::env::temp_dir().join(format!(
            "fastide-watcher-newdir-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&root).unwrap();

        let watcher = WorkspaceWatcher::watch(&root).unwrap();

        let sub = root.join("nested_dir");
        std::fs::create_dir(&sub).unwrap();

        // Drain the directory creation event so the watcher subscribes to `nested_dir`.
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut saw_dir = false;
        while Instant::now() < deadline {
            if watcher.take_dirty_paths().is_some() {
                saw_dir = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(saw_dir, "expected watcher event for newly created directory");

        // Now create a file inside the newly created directory and verify it is reported.
        let file = sub.join("hello.rs");
        std::fs::write(&file, "fn main() {}\n").unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut saw_file = false;
        while Instant::now() < deadline {
            if let Some(batch) = watcher.take_dirty_paths() {
                if batch.overflow || batch.paths.iter().any(|p| p.ends_with("hello.rs")) {
                    saw_file = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = std::fs::remove_dir_all(&root);
        assert!(saw_file, "expected watcher event for file inside new subdirectory");
    }
}
