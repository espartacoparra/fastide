//! Lightweight, fast syntax balance validation per language before Format on Save.
//!
//! Ensures broken/incomplete code (unclosed strings, block comments, or mismatched
//! delimiters) is detected so format-on-save does not mangle a half-edited buffer.

use crate::Language;

/// Validates basic structural syntax for `lang`: balanced delimiters (`()`, `{}`, `[]`),
/// closed string literals, and closed block comments.
pub fn validate_syntax(lang: Language, text: &str) -> Result<(), String> {
    match lang {
        Language::PlainText | Language::Markdown => Ok(()),
        Language::Html => validate_html(text),
        Language::Vue => validate_vue(text),
        Language::Php => validate_php(text),
        Language::Json => validate_delimited(text, lang, false, true),
        Language::Css => validate_delimited(text, lang, true, false),
        Language::Python | Language::Toml => validate_python_or_toml(text, lang),
        Language::Rust
        | Language::TypeScript
        | Language::TypeScriptReact
        | Language::JavaScript
        | Language::JavaScriptReact
        | Language::Go => validate_delimited(text, lang, true, false),
    }
}

fn validate_html(text: &str) -> Result<(), String> {
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut line = 1usize;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            line += 1;
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(b"<!--") {
            let start_line = line;
            i += 4;
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'\n' {
                    line += 1;
                }
                if bytes[i..].starts_with(b"-->") {
                    i += 3;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err(format!("Line {start_line}: unclosed HTML comment `<!--`"));
            }
            continue;
        }
        i += 1;
    }
    Ok(())
}

fn validate_vue(text: &str) -> Result<(), String> {
    // Extract `<script ...>...</script>` and `<style ...>...</style>` blocks and validate each.
    let mut in_script = false;
    let mut in_style = false;
    let mut script_buf = String::new();
    let mut style_buf = String::new();
    let mut script_start = 1usize;
    let mut style_start = 1usize;

    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim().to_ascii_lowercase();
        if !in_script && !in_style {
            if trimmed.starts_with("<script") {
                if let (Some(gt), Some(end)) = (line.find('>'), trimmed.find("</script>")) {
                    if end > gt {
                        let inline_body = &line[gt + 1..end];
                        if let Err(err) =
                            validate_delimited(inline_body, Language::TypeScript, true, false)
                        {
                            return Err(format!("Vue <script> (line {}): {err}", idx + 1));
                        }
                    }
                } else {
                    in_script = true;
                    script_start = idx + 1;
                    script_buf.clear();
                }
                continue;
            }
            if trimmed.starts_with("<style") {
                if let (Some(gt), Some(end)) = (line.find('>'), trimmed.find("</style>")) {
                    if end > gt {
                        let inline_body = &line[gt + 1..end];
                        if let Err(err) =
                            validate_delimited(inline_body, Language::Css, true, false)
                        {
                            return Err(format!("Vue <style> (line {}): {err}", idx + 1));
                        }
                    }
                } else {
                    in_style = true;
                    style_start = idx + 1;
                    style_buf.clear();
                }
                continue;
            }
        } else if in_script {
            if trimmed.starts_with("</script>") {
                in_script = false;
                if let Err(err) = validate_delimited(&script_buf, Language::TypeScript, true, false)
                {
                    return Err(format!("Vue <script> (line {script_start}): {err}"));
                }
            } else {
                script_buf.push_str(line);
                script_buf.push('\n');
            }
        } else if in_style {
            if trimmed.starts_with("</style>") {
                in_style = false;
                if let Err(err) = validate_delimited(&style_buf, Language::Css, true, false) {
                    return Err(format!("Vue <style> (line {style_start}): {err}"));
                }
            } else {
                style_buf.push_str(line);
                style_buf.push('\n');
            }
        }
    }
    if in_script {
        return Err(format!("Line {script_start}: unclosed `<script>` block"));
    }
    if in_style {
        return Err(format!("Line {style_start}: unclosed `<style>` block"));
    }
    validate_html(text)
}

fn validate_php(text: &str) -> Result<(), String> {
    // Validate every `<?php ... ?>` (or `<?php ... EOF`) segment as PHP code.
    let mut rest = text;
    while let Some(pos) = rest.find("<?php").or_else(|| rest.find("<?=")) {
        let after_tag = if rest[pos..].starts_with("<?php") {
            &rest[pos + 5..]
        } else {
            &rest[pos + 3..]
        };
        if let Some(end) = after_tag.find("?>") {
            validate_delimited(&after_tag[..end], Language::Php, true, false)?;
            rest = &after_tag[end + 2..];
        } else {
            validate_delimited(after_tag, Language::Php, true, false)?;
            break;
        }
    }
    Ok(())
}

fn validate_python_or_toml(text: &str, _lang: Language) -> Result<(), String> {
    let bytes = text.as_bytes();
    let mut stack: Vec<(u8, usize)> = Vec::new();
    let mut i = 0;
    let mut line = 1usize;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' {
            line += 1;
            i += 1;
            continue;
        }
        if b == b'#' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'"' || b == b'\'' {
            let quote = b;
            let start_line = line;
            if i + 2 < bytes.len() && bytes[i + 1] == quote && bytes[i + 2] == quote {
                i += 3;
                let mut closed = false;
                while i + 2 < bytes.len() {
                    if bytes[i] == b'\n' {
                        line += 1;
                    }
                    if bytes[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == quote && bytes[i + 1] == quote && bytes[i + 2] == quote {
                        i += 3;
                        closed = true;
                        break;
                    }
                    i += 1;
                }
                if !closed {
                    return Err(format!("Line {start_line}: unclosed triple-quoted string"));
                }
                continue;
            }
            i += 1;
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'\n' {
                    break;
                }
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err(format!("Line {start_line}: unclosed string literal"));
            }
            continue;
        }
        match b {
            b'(' | b'[' | b'{' => stack.push((b, line)),
            b')' | b']' | b'}' => {
                let expected = match b {
                    b')' => b'(',
                    b']' => b'[',
                    _ => b'{',
                };
                match stack.pop() {
                    Some((open, _)) if open == expected => {}
                    Some((open, open_line)) => {
                        return Err(format!(
                            "Line {line}: mismatched `{}` for `{}` opened on line {open_line}",
                            b as char, open as char
                        ));
                    }
                    None => {
                        return Err(format!("Line {line}: unexpected closing `{}`", b as char));
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }

    if let Some((open, open_line)) = stack.pop() {
        return Err(format!(
            "Line {open_line}: unclosed `{}`",
            open as char
        ));
    }
    Ok(())
}

fn validate_delimited(
    text: &str,
    lang: Language,
    allow_comments: bool,
    json_mode: bool,
) -> Result<(), String> {
    let bytes = text.as_bytes();
    let mut stack: Vec<(u8, usize)> = Vec::new();
    let mut i = 0;
    let mut line = 1usize;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' {
            line += 1;
            i += 1;
            continue;
        }

        // Line comments: `//` (and `#` in PHP, excluding PHP attributes `#[...]`).
        if allow_comments && b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if lang == Language::Php
            && b == b'#'
            && !(i + 1 < bytes.len() && bytes[i + 1] == b'[')
        {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        // Block comments `/* ... */`.
        if allow_comments && b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            let start_line = line;
            i += 2;
            let mut closed = false;
            while i + 1 < bytes.len() {
                if bytes[i] == b'\n' {
                    line += 1;
                }
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err(format!("Line {start_line}: unclosed block comment `/*`"));
            }
            continue;
        }

        // Rust raw string literals: `r"..."`, `r#"..."#`, `br#"..."#`.
        if lang == Language::Rust && (b == b'r' || (b == b'b' && i + 1 < bytes.len() && bytes[i + 1] == b'r')) {
            let prev_is_ident = i > 0
                && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            if !prev_is_ident {
                let mut j = if b == b'b' { i + 2 } else { i + 1 };
                let mut hashes = 0usize;
                while j < bytes.len() && bytes[j] == b'#' {
                    hashes += 1;
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'"' {
                    let start_line = line;
                    j += 1;
                    let mut closed = false;
                    while j < bytes.len() {
                        if bytes[j] == b'\n' {
                            line += 1;
                        }
                        if bytes[j] == b'"' {
                            let mut matched = 0usize;
                            while matched < hashes
                                && j + 1 + matched < bytes.len()
                                && bytes[j + 1 + matched] == b'#'
                            {
                                matched += 1;
                            }
                            if matched == hashes {
                                j += 1 + hashes;
                                closed = true;
                                break;
                            }
                        }
                        j += 1;
                    }
                    if !closed {
                        return Err(format!("Line {start_line}: unclosed raw string literal"));
                    }
                    i = j;
                    continue;
                }
            }
        }

        // Double-quoted strings.
        if b == b'"' {
            let start_line = line;
            i += 1;
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'\n' {
                    line += 1;
                    if json_mode {
                        break;
                    }
                }
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err(format!("Line {start_line}: unclosed string literal"));
            }
            continue;
        }

        // Backtick template/raw strings (JS/TS/Go).
        if b == b'`'
            && matches!(
                lang,
                Language::TypeScript
                    | Language::TypeScriptReact
                    | Language::JavaScript
                    | Language::JavaScriptReact
                    | Language::Go
            )
        {
            let start_line = line;
            i += 1;
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'\n' {
                    line += 1;
                }
                if lang != Language::Go && bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'`' {
                    i += 1;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err(format!("Line {start_line}: unclosed backtick string"));
            }
            continue;
        }

        // Single-quoted strings / Rust char literals vs lifetimes (`'a`, `'static`, `'_`).
        if b == b'\'' && !json_mode {
            if lang == Language::Rust {
                // Distinguish char literal (`'a'`, `'\n'`, `'\x7f'`, `'\u{1F600}'`) from lifetime (`'a`, `'static`).
                if i + 2 < bytes.len() && bytes[i + 1] == b'\\' {
                    let mut j = i + 2;
                    while j < bytes.len() && bytes[j] != b'\'' && bytes[j] != b'\n' {
                        j += 1;
                    }
                    if j < bytes.len() && bytes[j] == b'\'' {
                        i = j + 1;
                        continue;
                    }
                } else if i + 1 < bytes.len() {
                    if let Some(ch) = text[i + 1..].chars().next() {
                        let next_pos = i + 1 + ch.len_utf8();
                        if next_pos < bytes.len() && bytes[next_pos] == b'\'' {
                            i = next_pos + 1;
                            continue;
                        }
                    }
                }
                // Otherwise it's a Rust lifetime (`'a`, `'static`, `'_`) — skip the quote.
                i += 1;
                continue;
            }

            let start_line = line;
            i += 1;
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'\n' {
                    if lang != Language::Php {
                        break;
                    }
                    line += 1;
                }
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'\'' {
                    i += 1;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return Err(format!("Line {start_line}: unclosed single-quoted literal"));
            }
            continue;
        }

        // Delimiters `()`, `[]`, `{}`.
        match b {
            b'(' | b'[' | b'{' => stack.push((b, line)),
            b')' | b']' | b'}' => {
                let expected = match b {
                    b')' => b'(',
                    b']' => b'[',
                    _ => b'{',
                };
                match stack.pop() {
                    Some((open, _)) if open == expected => {}
                    Some((open, open_line)) => {
                        return Err(format!(
                            "Line {line}: mismatched `{}` for `{}` opened on line {open_line}",
                            b as char, open as char
                        ));
                    }
                    None => {
                        return Err(format!("Line {line}: unexpected closing `{}`", b as char));
                    }
                }
            }
            _ => {}
        }

        i += 1;
    }

    if let Some((open, open_line)) = stack.pop() {
        return Err(format!(
            "Line {open_line}: unclosed `{}`",
            open as char
        ));
    }

    Ok(())
}
