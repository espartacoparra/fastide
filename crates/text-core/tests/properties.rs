//! Property-based model test: random edit sequences must always agree with a
//! plain `String`, and undoing everything must restore the base text.
use proptest::prelude::*;
use text_core::Buffer;

#[derive(Debug, Clone)]
enum Op {
    Insert(usize, String),
    Delete(usize, usize),
    Replace(usize, usize, String),
}

fn model_line_start(s: &str, o: usize) -> usize {
    s[..o].rfind('\n').map_or(0, |i| i + 1)
}

fn model_line_end(s: &str, o: usize) -> usize {
    s[o..].find('\n').map_or(s.len(), |i| o + i)
}

/// Clamps a raw offset into `s`, walking back to a char boundary.
fn clamp_boundary(s: &str, raw: usize) -> usize {
    let mut o = raw % (s.len() + 1);
    while !s.is_char_boundary(o) {
        o -= 1;
    }
    o
}

fn arb_piece_text() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop::sample::select(vec!["a", "é", "ñandú", "\n", "z"]),
        0..4,
    )
    .prop_map(|parts| parts.concat())
}

fn arb_op() -> impl Strategy<Value = Op> {
    (0u8..3, any::<usize>(), any::<usize>(), arb_piece_text()).prop_map(|(kind, a, b, text)| {
        match kind {
            0 => Op::Insert(a, text),
            1 => Op::Delete(a, b),
            _ => Op::Replace(a, b, text),
        }
    })
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 128, .. ProptestConfig::default() })]

    #[test]
    fn random_edits_match_string_model(ops in prop::collection::vec(arb_op(), 0..64)) {
        let base = "line one\nline two é\nñandú\n";
        let mut buf = Buffer::from_text(base);
        let mut model = String::from(base);

        for op in ops {
            match op {
                Op::Insert(pos, text) => {
                    let p = clamp_boundary(&model, pos);
                    buf.insert(p, &text).unwrap();
                    model.insert_str(p, &text);
                }
                Op::Delete(a, b) => {
                    let x = clamp_boundary(&model, a);
                    let y = clamp_boundary(&model, b);
                    let (lo, hi) = (x.min(y), x.max(y));
                    buf.delete(lo..hi).unwrap();
                    model.replace_range(lo..hi, "");
                }
                Op::Replace(a, b, text) => {
                    let x = clamp_boundary(&model, a);
                    let y = clamp_boundary(&model, b);
                    let (lo, hi) = (x.min(y), x.max(y));
                    buf.replace(lo..hi, &text).unwrap();
                    model.replace_range(lo..hi, &text);
                }
            }

            prop_assert_eq!(buf.text(), model.as_str());
            prop_assert_eq!(buf.len(), model.len());
            prop_assert_eq!(buf.line_count(), 1 + model.matches('\n').count());

            let probe = clamp_boundary(&model, model.len() / 2);
            prop_assert_eq!(buf.line_start(probe), model_line_start(&model, probe));
            prop_assert_eq!(buf.line_end(probe), model_line_end(&model, probe));
        }

        while buf.undo() {}
        prop_assert_eq!(buf.text(), base);
    }
}
