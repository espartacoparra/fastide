//! Minimal JSONC sanitizer (strips `//` line comments, `/* ... */` block
//! comments, and trailing commas before `]` or `}`) so VSCode's
//! `keybindings.json` parses cleanly with `serde_json`.

pub fn strip_jsonc(input: &str) -> String {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = Vec::with_capacity(len);
    let mut i = 0;
    let mut in_string = false;

    while i < len {
        let b = bytes[i];
        if in_string {
            out.push(b);
            if b == b'\\' && i + 1 < len {
                i += 1;
                out.push(bytes[i]);
            } else if b == b'"' {
                in_string = false;
            }
            i += 1;
            continue;
        }

        if b == b'"' {
            in_string = true;
            out.push(b);
            i += 1;
            continue;
        }

        if b == b'/' && i + 1 < len {
            if bytes[i + 1] == b'/' {
                i += 2;
                while i < len && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            if bytes[i + 1] == b'*' {
                i += 2;
                while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(len);
                continue;
            }
        }

        out.push(b);
        i += 1;
    }

    // Remove trailing commas before `]` or `}` outside strings.
    let mut cleaned = Vec::with_capacity(out.len());
    let mut j = 0;
    in_string = false;
    while j < out.len() {
        let b = out[j];
        if in_string {
            cleaned.push(b);
            if b == b'\\' && j + 1 < out.len() {
                j += 1;
                cleaned.push(out[j]);
            } else if b == b'"' {
                in_string = false;
            }
            j += 1;
            continue;
        }
        if b == b'"' {
            in_string = true;
            cleaned.push(b);
            j += 1;
            continue;
        }
        if b == b',' {
            let mut k = j + 1;
            while k < out.len() && out[k].is_ascii_whitespace() {
                k += 1;
            }
            if k < out.len() && (out[k] == b']' || out[k] == b'}') {
                j += 1;
                continue;
            }
        }
        cleaned.push(b);
        j += 1;
    }

    String::from_utf8(cleaned).expect("input was valid UTF-8")
}
