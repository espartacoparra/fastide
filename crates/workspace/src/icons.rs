//! File icon badges and colors for the Explorer and Quick Open.

use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileIcon {
    pub badge: &'static str,
    pub color: u32,
}

pub fn icon_for_path(path: &Path, is_dir: bool, expanded: bool) -> FileIcon {
    if is_dir {
        return FileIcon {
            badge: if expanded { "▾" } else { "▸" },
            color: 0xc5c5c5,
        };
    }

    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if name == "Cargo.toml" || name == "Cargo.lock" {
        return FileIcon {
            badge: "RS",
            color: 0xdea584,
        };
    }

    match path.extension().and_then(|e| e.to_str()) {
        Some("rs") => FileIcon {
            badge: "RS",
            color: 0xdea584,
        },
        Some("ts" | "tsx") => FileIcon {
            badge: "TS",
            color: 0x3178c6,
        },
        Some("js" | "jsx" | "mjs") => FileIcon {
            badge: "JS",
            color: 0xf1e05a,
        },
        Some("py") => FileIcon {
            badge: "PY",
            color: 0x3572a5,
        },
        Some("go") => FileIcon {
            badge: "GO",
            color: 0x00add8,
        },
        Some("md") => FileIcon {
            badge: "MD",
            color: 0x519aba,
        },
        Some("json" | "jsonc") => FileIcon {
            badge: "{}",
            color: 0xcbcb41,
        },
        Some("toml" | "yaml" | "yml") => FileIcon {
            badge: "CF",
            color: 0xa074c4,
        },
        Some("sh" | "bash" | "zsh") => FileIcon {
            badge: "SH",
            color: 0x89e051,
        },
        Some("html" | "css") => FileIcon {
            badge: "<>",
            color: 0xe34c26,
        },
        _ => FileIcon {
            badge: "··",
            color: 0x858585,
        },
    }
}
