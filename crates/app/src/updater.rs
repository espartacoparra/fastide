//! Thin wrapper around `git::updater` that supplies `fastide`'s compile-time
//! build metadata from `crates/app/build.rs`.

use std::path::PathBuf;

pub use git::updater::{
    check_for_updates, launch_external_updater, BuildInfo, UpdateCheckOutcome, UpdateInfo,
    UpdateStatus,
};

pub fn current_build_info() -> BuildInfo {
    BuildInfo {
        repo_dir: PathBuf::from(env!("FASTIDE_REPO_DIR")),
        release_repo: env!("FASTIDE_RELEASE_REPO").to_string(),
        release_tag: env!("FASTIDE_RELEASE_TAG").to_string(),
        built_commit: env!("FASTIDE_GIT_COMMIT").to_string(),
        branch: env!("FASTIDE_GIT_BRANCH").to_string(),
        is_debug: env!("FASTIDE_BUILD_PROFILE") == "debug",
        package_name: "fastide".to_string(),
        bin_name: "fastide".to_string(),
    }
}
