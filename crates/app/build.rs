use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));

    // crates/app -> workspace root
    let repo_dir = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .map(normalize_path)
        .unwrap_or_else(|| normalize_path(&manifest_dir));

    let profile = std::env::var("PROFILE").unwrap_or_else(|_| "release".to_string());

    let git_dir = resolve_git_dir(&repo_dir);
    if let Some(ref gd) = git_dir {
        let head_file = gd.join("HEAD");
        if head_file.exists() {
            println!("cargo:rerun-if-changed={}", head_file.display());
            if let Ok(head_contents) = std::fs::read_to_string(&head_file) {
                if let Some(ref_rel) = head_contents.trim().strip_prefix("ref: ") {
                    let ref_path = gd.join(ref_rel.trim());
                    if ref_path.exists() {
                        println!("cargo:rerun-if-changed={}", ref_path.display());
                    }
                }
            }
        }
        let packed_refs = gd.join("packed-refs");
        if packed_refs.exists() {
            println!("cargo:rerun-if-changed={}", packed_refs.display());
        }
    }

    let git_commit = git_stdout(&repo_dir, &["rev-parse", "HEAD"]).unwrap_or_default();
    let git_branch = git_stdout(&repo_dir, &["rev-parse", "--abbrev-ref", "HEAD"])
        .filter(|b| !b.is_empty() && b != "HEAD")
        .unwrap_or_else(|| "main".to_string());

    println!("cargo:rerun-if-env-changed=FASTIDE_RELEASE_TAG");
    println!("cargo:rerun-if-env-changed=FASTIDE_RELEASE_REPO");
    let pkg_version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".to_string());
    let release_tag = std::env::var("FASTIDE_RELEASE_TAG")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| git_stdout(&repo_dir, &["describe", "--tags", "--exact-match", "HEAD"]))
        .unwrap_or_else(|| format!("v{pkg_version}"));
    let release_repo = std::env::var("FASTIDE_RELEASE_REPO")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "espartacoparra/fastide".to_string());

    println!("cargo:rustc-env=FASTIDE_REPO_DIR={}", repo_dir.display());
    println!("cargo:rustc-env=FASTIDE_GIT_COMMIT={git_commit}");
    println!("cargo:rustc-env=FASTIDE_GIT_BRANCH={git_branch}");
    println!("cargo:rustc-env=FASTIDE_BUILD_PROFILE={profile}");
    println!("cargo:rustc-env=FASTIDE_RELEASE_TAG={release_tag}");
    println!("cargo:rustc-env=FASTIDE_RELEASE_REPO={release_repo}");
}

fn normalize_path(path: &Path) -> PathBuf {
    let resolved = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    #[cfg(windows)]
    {
        if let Some(s) = resolved.to_str() {
            if let Some(stripped) = s.strip_prefix(r"\\?\") {
                return PathBuf::from(stripped);
            }
        }
    }
    resolved
}

fn resolve_git_dir(repo_dir: &Path) -> Option<PathBuf> {
    let dot_git = repo_dir.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    if dot_git.is_file() {
        // Linked worktree / submodule: `.git` contains `gitdir: <path>`
        let content = std::fs::read_to_string(&dot_git).ok()?;
        let rel = content.trim().strip_prefix("gitdir:")?.trim();
        let p = PathBuf::from(rel);
        return Some(if p.is_absolute() { p } else { repo_dir.join(p) });
    }
    None
}

fn git_stdout(repo_dir: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .current_dir(repo_dir)
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}
