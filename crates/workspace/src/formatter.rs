//! Language-aware source formatting with pre-format syntax validation and
//! project-local Prettier / ESLint / rustfmt / gofmt / PHP formatter resolution.
//!
//! Designed to run on a background thread/executor (never on the UI thread)
//! and applies `CREATE_NO_WINDOW` on Windows for every spawned tool.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;
use syntax::{validate_syntax, Language};

/// Result of attempting to format a document buffer for its language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatOutcome {
    /// Formatting succeeded and changed the document text.
    Formatted {
        text: String,
        formatter: &'static str,
    },
    /// Formatting succeeded and the document was already formatted.
    Unchanged { formatter: &'static str },
    /// No external CLI formatter is configured/installed for this file type
    /// (callers may fall back to LSP `textDocument/formatting`).
    NoFormatter,
    /// Pre-format syntax validation failed; formatting was skipped so the buffer
    /// is not mangled while incomplete.
    SyntaxError(String),
    /// A detected formatter failed to run or returned a non-zero exit status.
    ToolError(String),
}

fn configure_no_window(_cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        _cmd.creation_flags(CREATE_NO_WINDOW);
    }
}

/// Formats `text` according to `path`'s detected language and project tooling:
/// 1. Validates syntax for the language first (`syntax::validate_syntax`).
/// 2. Resolves project-local ESLint (`--fix-dry-run`) and/or Prettier for
///    JS/TS/JSX/TSX/Vue/HTML/CSS/JSON when present in the project.
/// 3. Uses `rustfmt` for Rust, `gofmt` for Go, and `pint`/`php-cs-fixer`/Prettier for PHP.
/// 4. Returns `FormatOutcome::NoFormatter` if no CLI formatter applies so callers
///    can fall back to LSP formatting.
pub fn format_source(path: &Path, text: &str, workspace_root: Option<&Path>) -> FormatOutcome {
    let lang = Language::from_path(Some(path));
    if matches!(lang, Language::PlainText | Language::Markdown) {
        return FormatOutcome::NoFormatter;
    }

    if let Err(err) = validate_syntax(lang, text) {
        return FormatOutcome::SyntaxError(err);
    }

    let project_root = find_project_root(path, workspace_root);

    match lang {
        Language::Rust => format_with_stdin_tool(
            "rustfmt",
            &["--edition", "2021"],
            text,
            project_root.as_deref(),
            "rustfmt",
        ),
        Language::Go => {
            format_with_stdin_tool("gofmt", &[], text, project_root.as_deref(), "gofmt")
        }
        Language::TypeScript
        | Language::TypeScriptReact
        | Language::JavaScript
        | Language::JavaScriptReact
        | Language::Vue
        | Language::Html
        | Language::Css
        | Language::Json => format_web_file(path, lang, text, project_root.as_deref()),
        Language::Php => format_php_file(path, text, project_root.as_deref()),
        _ => FormatOutcome::NoFormatter,
    }
}

fn format_web_file(
    path: &Path,
    lang: Language,
    text: &str,
    project_root: Option<&Path>,
) -> FormatOutcome {
    let mut current = text.to_string();
    let mut used_eslint = false;
    let mut used_prettier = false;

    let is_eslint_lang = matches!(
        lang,
        Language::TypeScript
            | Language::TypeScriptReact
            | Language::JavaScript
            | Language::JavaScriptReact
            | Language::Vue
    );

    // 1. Run project-local ESLint `--fix-dry-run` if ESLint is configured in the project.
    if is_eslint_lang {
        if let Some(root) = project_root {
            if has_eslint_config(root) {
                if let Some(eslint_bin) = find_local_node_bin(root, "eslint") {
                    if let Ok(Some(fixed)) = run_eslint_fix_stdin(&eslint_bin, path, &current, root)
                    {
                        current = fixed;
                        used_eslint = true;
                    }
                }
            }
        }
    }

    // 2. Run Prettier (prefer project-local `node_modules/.bin/prettier`; fall back to
    //    global `prettier` only when the project has Prettier config or dependency).
    if let Some(prettier_bin) = resolve_prettier_bin(project_root) {
        let path_str = path.to_string_lossy().to_string();
        match format_with_stdin_tool(
            &prettier_bin.to_string_lossy(),
            &["--stdin-filepath", &path_str],
            &current,
            project_root,
            "prettier",
        ) {
            FormatOutcome::Formatted { text: out, .. } => {
                current = out;
                used_prettier = true;
            }
            FormatOutcome::Unchanged { .. } => {
                used_prettier = true;
            }
            FormatOutcome::ToolError(err) if !used_eslint => {
                return FormatOutcome::ToolError(err);
            }
            _ => {}
        }
    }

    let formatter = match (used_eslint, used_prettier) {
        (true, true) => "eslint + prettier",
        (true, false) => "eslint",
        (false, true) => "prettier",
        (false, false) => return FormatOutcome::NoFormatter,
    };

    if current == text {
        FormatOutcome::Unchanged { formatter }
    } else {
        FormatOutcome::Formatted {
            text: current,
            formatter,
        }
    }
}

fn format_php_file(path: &Path, text: &str, project_root: Option<&Path>) -> FormatOutcome {
    if let Some(root) = project_root {
        // 1. Laravel Pint (`vendor/bin/pint`) or PHP-CS-Fixer (`vendor/bin/php-cs-fixer`)
        for (bin_name, label, args) in [
            ("pint", "pint", vec!["--quiet"]),
            (
                "php-cs-fixer",
                "php-cs-fixer",
                vec!["fix", "--quiet", "--using-cache=no"],
            ),
        ] {
            if let Some(bin) = find_local_vendor_bin(root, bin_name) {
                if let Some(outcome) = format_php_via_temp_file(&bin, &args, text, root, label) {
                    return outcome;
                }
            }
        }
        // 2. Prettier with PHP plugin if configured
        if let Some(prettier_bin) = resolve_prettier_bin(Some(root)) {
            let path_str = path.to_string_lossy().to_string();
            let res = format_with_stdin_tool(
                &prettier_bin.to_string_lossy(),
                &["--stdin-filepath", &path_str],
                text,
                Some(root),
                "prettier",
            );
            if matches!(
                res,
                FormatOutcome::Formatted { .. } | FormatOutcome::Unchanged { .. }
            ) {
                return res;
            }
        }
    }
    FormatOutcome::NoFormatter
}

fn format_php_via_temp_file(
    bin: &Path,
    extra_args: &[&str],
    text: &str,
    root: &Path,
    label: &'static str,
) -> Option<FormatOutcome> {
    let tmp = std::env::temp_dir().join(format!(
        "fastide-fmt-{}.php",
        std::process::id()
    ));
    std::fs::write(&tmp, text).ok()?;
    let mut cmd = Command::new(bin);
    configure_no_window(&mut cmd);
    cmd.args(extra_args)
        .arg(&tmp)
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let out = cmd.output().ok();
    let formatted = std::fs::read_to_string(&tmp).ok();
    let _ = std::fs::remove_file(&tmp);
    let out = out?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Some(FormatOutcome::ToolError(format!("{label}: {stderr}")));
    }
    let formatted = formatted?;
    if formatted == text {
        Some(FormatOutcome::Unchanged { formatter: label })
    } else {
        Some(FormatOutcome::Formatted {
            text: formatted,
            formatter: label,
        })
    }
}

fn format_with_stdin_tool(
    program: &str,
    args: &[&str],
    text: &str,
    cwd: Option<&Path>,
    label: &'static str,
) -> FormatOutcome {
    let mut cmd = Command::new(program);
    configure_no_window(&mut cmd);
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        if dir.is_dir() {
            cmd.current_dir(dir);
        }
    }
    let Ok(mut child) = cmd.spawn() else {
        return FormatOutcome::NoFormatter;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(text.as_bytes());
    }
    let Ok(out) = child.wait_with_output() else {
        return FormatOutcome::ToolError(format!("{label}: failed waiting for process"));
    };
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr)
            .lines()
            .next()
            .unwrap_or("formatting failed")
            .trim()
            .to_string();
        return FormatOutcome::ToolError(format!("{label}: {err}"));
    }
    let Ok(formatted) = String::from_utf8(out.stdout) else {
        return FormatOutcome::ToolError(format!("{label}: non-UTF-8 output"));
    };
    if formatted == text {
        FormatOutcome::Unchanged { formatter: label }
    } else {
        FormatOutcome::Formatted {
            text: formatted,
            formatter: label,
        }
    }
}

fn run_eslint_fix_stdin(
    eslint_bin: &Path,
    path: &Path,
    text: &str,
    root: &Path,
) -> Result<Option<String>, String> {
    let mut cmd = Command::new(eslint_bin);
    configure_no_window(&mut cmd);
    cmd.args([
        "--fix-dry-run",
        "--format",
        "json",
        "--stdin",
        "--stdin-filename",
    ])
    .arg(path)
    .current_dir(root)
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());

    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(text.as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let val: Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let fixed = val
        .as_array()
        .and_then(|arr| arr.first())
        .and_then(|item| item.get("output"))
        .and_then(Value::as_str)
        .map(ToString::to_string);
    Ok(fixed)
}

/// Finds the nearest ancestor directory containing a project manifest
/// (`package.json`, `Cargo.toml`, `go.mod`, `composer.json`), falling back to
/// `workspace_root` or `path.parent()`.
pub fn find_project_root(path: &Path, workspace_root: Option<&Path>) -> Option<PathBuf> {
    let mut cur = path.parent();
    while let Some(dir) = cur {
        if dir.join("package.json").is_file()
            || dir.join("Cargo.toml").is_file()
            || dir.join("go.mod").is_file()
            || dir.join("composer.json").is_file()
        {
            return Some(dir.to_path_buf());
        }
        if workspace_root.is_some_and(|ws| ws == dir) {
            break;
        }
        cur = dir.parent();
    }
    workspace_root
        .map(Path::to_path_buf)
        .or_else(|| path.parent().map(Path::to_path_buf))
}

fn find_local_node_bin(root: &Path, bin: &str) -> Option<PathBuf> {
    let bin_dir = root.join("node_modules").join(".bin");
    #[cfg(windows)]
    let candidates = [bin_dir.join(format!("{bin}.cmd")), bin_dir.join(bin)];
    #[cfg(not(windows))]
    let candidates = [bin_dir.join(bin)];
    candidates.into_iter().find(|p| p.is_file())
}

fn find_local_vendor_bin(root: &Path, bin: &str) -> Option<PathBuf> {
    let bin_dir = root.join("vendor").join("bin");
    #[cfg(windows)]
    let candidates = [bin_dir.join(format!("{bin}.bat")), bin_dir.join(bin)];
    #[cfg(not(windows))]
    let candidates = [bin_dir.join(bin)];
    candidates.into_iter().find(|p| p.is_file())
}

pub fn has_prettier_config(root: &Path) -> bool {
    const FILES: &[&str] = &[
        ".prettierrc",
        ".prettierrc.json",
        ".prettierrc.yml",
        ".prettierrc.yaml",
        ".prettierrc.json5",
        ".prettierrc.js",
        ".prettierrc.cjs",
        ".prettierrc.mjs",
        "prettier.config.js",
        "prettier.config.cjs",
        "prettier.config.mjs",
    ];
    if FILES.iter().any(|f| root.join(f).is_file()) {
        return true;
    }
    if let Ok(raw) = std::fs::read_to_string(root.join("package.json")) {
        if let Ok(val) = serde_json::from_str::<Value>(&raw) {
            if val.get("prettier").is_some()
                || val
                    .get("devDependencies")
                    .and_then(|d| d.get("prettier"))
                    .is_some()
                || val
                    .get("dependencies")
                    .and_then(|d| d.get("prettier"))
                    .is_some()
            {
                return true;
            }
        }
    }
    false
}

pub fn has_eslint_config(root: &Path) -> bool {
    const FILES: &[&str] = &[
        "eslint.config.js",
        "eslint.config.mjs",
        "eslint.config.cjs",
        "eslint.config.ts",
        ".eslintrc",
        ".eslintrc.js",
        ".eslintrc.cjs",
        ".eslintrc.json",
        ".eslintrc.yml",
        ".eslintrc.yaml",
    ];
    if FILES.iter().any(|f| root.join(f).is_file()) {
        return true;
    }
    if let Ok(raw) = std::fs::read_to_string(root.join("package.json")) {
        if let Ok(val) = serde_json::from_str::<Value>(&raw) {
            if val.get("eslintConfig").is_some() {
                return true;
            }
        }
    }
    false
}

fn resolve_prettier_bin(project_root: Option<&Path>) -> Option<PathBuf> {
    if let Some(root) = project_root {
        if let Some(local) = find_local_node_bin(root, "prettier") {
            return Some(local);
        }
        if has_prettier_config(root) {
            return Some(PathBuf::from("prettier"));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_broken_syntax_before_invoking_formatter() {
        let p = Path::new("/tmp/broken.rs");
        let outcome = format_source(p, "fn main() { let x = (1 + 2; }", None);
        assert!(matches!(outcome, FormatOutcome::SyntaxError(_)));

        let ts = Path::new("/tmp/broken.ts");
        let outcome_ts = format_source(ts, "export function f() { const s = \"unclosed; }", None);
        assert!(matches!(outcome_ts, FormatOutcome::SyntaxError(_)));
    }

    #[test]
    fn detects_prettier_and_eslint_configs_in_project() {
        let dir = std::env::temp_dir().join(format!("fastide-fmt-detect-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!has_prettier_config(&dir));
        assert!(!has_eslint_config(&dir));

        std::fs::write(dir.join(".prettierrc.json"), "{ \"semi\": false }").unwrap();
        std::fs::write(dir.join("eslint.config.mjs"), "export default [];").unwrap();
        assert!(has_prettier_config(&dir));
        assert!(has_eslint_config(&dir));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn formats_valid_rust_code_with_rustfmt_when_available() {
        let p = Path::new("demo.rs");
        let input = "fn main(){let x=1;println!(\"{}\",x);}\n";
        match format_source(p, input, None) {
            FormatOutcome::Formatted { text, formatter } => {
                assert_eq!(formatter, "rustfmt");
                assert!(text.contains("let x = 1;"));
            }
            FormatOutcome::NoFormatter => {
                // Acceptable in minimal environments without rustfmt installed.
            }
            other => panic!("unexpected format outcome: {other:?}"),
        }
    }
}
