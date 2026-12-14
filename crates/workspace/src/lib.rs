//! Pure workspace model: virtualizable file tree, file CRUD, icon badges,
//! Quick Open file search, and filesystem watcher.

mod agents;
mod config;
mod formatter;
mod icons;
mod settings;
mod tree;
mod watcher;
pub mod wsl;

pub use agents::{
    classify_agent_command, close_herdr_tab, close_herdr_workspace, create_herdr_tab,
    create_herdr_workspace, detect_running_agents, fetch_herdr_snapshot, focus_herdr_tab,
    focus_herdr_workspace, herdr_attach_command, herdr_launch_command,
    herdr_terminal_attach_command, parse_herdr_agents, parse_herdr_tabs, parse_herdr_workspaces,
    AgentHarness, HerdrAgent, HerdrAgentStatus, HerdrSnapshot, HerdrTab, HerdrWorkspace,
    RunningAgent,
};
pub use config::{
    canonicalize_dir, expand_user_path, resolve_startup_workspace_roots, search_directories,
    search_directories_in_roots, user_config_path, write_text_atomic,
};
pub use formatter::{format_source, FormatOutcome};
pub use icons::{icon_for_path, FileIcon};
pub use settings::Settings;
pub use tree::{
    filter_indexed_files, list_files_for_roots, FileTree, SearchMatch, TreeRow,
    QUICK_OPEN_FILE_LIMIT,
};
pub use watcher::{DirtyBatch, WorkspaceWatcher};
pub use wsl::{
    decode_wsl_output, is_wsl_path, linux_path_to_unc, list_wsl_distros, normalize_wsl_unc,
    parse_wsl_list_verbose, wsl_command, wsl_distro_for_path, wsl_distro_home, wsl_exec_args,
    wsl_shell_args, WslDistro, WslPath,
};

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("fastide-ws-{tag}-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn lazy_tree_expand_collapse_and_crud() {
        let root = temp_dir("crud");
        let sub = root.join("src");
        fs::create_dir(&sub).unwrap();
        fs::write(sub.join("main.rs"), "fn main() {}").unwrap();
        fs::write(root.join("README.md"), "# hi").unwrap();

        let mut tree = FileTree::open(&root).unwrap();
        // Initially only root is expanded: src/ (collapsed) and README.md
        assert_eq!(tree.visible_rows().len(), 2);
        assert!(tree.visible_rows()[0].is_dir);
        assert_eq!(tree.visible_rows()[0].name, "src");
        assert_eq!(tree.visible_rows()[1].name, "README.md");

        // Expand src -> main.rs becomes visible at depth 1
        tree.toggle_dir(&sub);
        assert_eq!(tree.visible_rows().len(), 3);
        assert_eq!(tree.visible_rows()[1].name, "main.rs");
        assert_eq!(tree.visible_rows()[1].depth, 1);
        assert_eq!(tree.visible_rows()[1].icon.badge, "RS");

        // Create file & folder
        let lib = tree.create_file(&sub, "lib.rs").unwrap();
        assert!(lib.exists());
        let nested = tree.create_dir(&sub, "nested").unwrap();
        assert!(nested.is_dir());

        // Rename file
        let renamed = tree.rename(&lib, "mod.rs").unwrap();
        assert!(renamed.exists());
        assert!(!lib.exists());

        // Quick Open search finds mod.rs
        let found = tree.search_files("mod", 10);
        assert_eq!(found.len(), 1);
        assert!(found[0].0.ends_with("mod.rs"));

        // Delete file & folder
        tree.delete(&renamed).unwrap();
        assert!(!renamed.exists());
        tree.delete(&nested).unwrap();
        assert!(!nested.exists());

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn watcher_detects_external_file_creation() {
        let root = temp_dir("watch");
        let watcher = WorkspaceWatcher::watch(&root).unwrap();
        assert!(!watcher.take_dirty());

        fs::write(root.join("new.txt"), "hello").unwrap();
        let mut saw_change = false;
        for _ in 0..40 {
            if watcher.take_dirty() {
                saw_change = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert!(saw_change, "watcher should detect external file creation");

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn watcher_reports_specific_changed_paths() {
        let root = temp_dir("watch-paths");
        let sub_a = root.join("repo-a");
        let sub_b = root.join("repo-b");
        fs::create_dir_all(&sub_a).unwrap();
        fs::create_dir_all(&sub_b).unwrap();

        let watcher = WorkspaceWatcher::watch(&root).unwrap();
        assert!(watcher.take_dirty_paths().is_none());

        let target = sub_a.join("saved.txt");
        fs::write(&target, "updated").unwrap();

        let mut reported = Vec::new();
        for _ in 0..40 {
            if let Some(batch) = watcher.take_dirty_paths() {
                assert!(!batch.overflow);
                reported.extend(batch.paths);
                if reported.iter().any(|p| p.ends_with("repo-a/saved.txt")) {
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert!(
            reported.iter().any(|p| p.ends_with("repo-a/saved.txt")),
            "expected repo-a/saved.txt in {reported:?}"
        );
        assert!(
            !reported.iter().any(|p| p.starts_with(&sub_b)),
            "repo-b should not be reported: {reported:?}"
        );

        fs::remove_dir_all(&root).unwrap();
    }
}
