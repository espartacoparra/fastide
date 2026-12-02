//! Model-based test: many scattered edits (enough to force block splits)
//! must always agree with a plain `String`.
use text_core::Buffer;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 as usize
    }
}

fn model_line_start(s: &str, o: usize) -> usize {
    s[..o].rfind('\n').map_or(0, |i| i + 1)
}

fn model_line_end(s: &str, o: usize) -> usize {
    s[o..].find('\n').map_or(s.len(), |i| o + i)
}

#[test]
fn many_scattered_edits_match_model() {
    let base = "line one\nline two é\nline three\n".repeat(50);
    let mut buf = Buffer::from_text(&base);
    let mut model = base.clone();
    let mut rng = Rng(0x2545F4914F6CDD1D);
    let samples = ["a", "xyz", "\n", "é", "ñandú\n", ""];

    for step in 0..6000 {
        let bounds: Vec<usize> = model
            .char_indices()
            .map(|(i, _)| i)
            .chain(std::iter::once(model.len()))
            .collect();
        let a = bounds[rng.next() % bounds.len()];
        let b = bounds[rng.next() % bounds.len()];
        let (lo, hi) = (a.min(b), a.max(b));
        let t = samples[rng.next() % samples.len()];
        match rng.next() % 4 {
            0 | 1 => {
                buf.insert(lo, t).unwrap();
                model.insert_str(lo, t);
            }
            2 => {
                let hi = hi.min(lo + 5.min(model.len() - lo));
                let hi = (hi..=model.len())
                    .find(|&i| model.is_char_boundary(i))
                    .unwrap();
                buf.delete(lo..hi).unwrap();
                model.replace_range(lo..hi, "");
            }
            _ => {
                buf.replace(lo..hi, t).unwrap();
                model.replace_range(lo..hi, t);
            }
        }
        if step % 50 == 0 {
            assert_eq!(buf.text(), model);
            let probe = bounds[rng.next() % bounds.len()].min(model.len());
            let probe = (0..=probe)
                .rev()
                .find(|&i| model.is_char_boundary(i))
                .unwrap();
            assert_eq!(buf.line_start(probe), model_line_start(&model, probe));
            assert_eq!(buf.line_end(probe), model_line_end(&model, probe));
            assert_eq!(buf.line_count(), 1 + model.matches('\n').count());
        }
    }
    assert_eq!(buf.text(), model);
    while buf.undo() {}
    assert_eq!(buf.text(), base);
}

#[test]
fn typing_run_coalesces_and_undoes() {
    let mut buf = Buffer::from_text("");
    for c in "hello world".chars() {
        let off = buf.len();
        buf.insert(off, &c.to_string()).unwrap();
    }
    assert_eq!(buf.text(), "hello world");
    assert_eq!(buf.len(), 11);
    // One keystroke run is a single undo step.
    assert!(buf.undo());
    assert_eq!(buf.text(), "");
    assert!(!buf.undo());
}

#[test]
fn backspace_run_coalesces_and_undoes() {
    let mut buf = Buffer::from_text("hello");
    for _ in 0..5 {
        let end = buf.len();
        let start = buf.prev_boundary(end);
        buf.delete(start..end).unwrap();
    }
    assert_eq!(buf.text(), "");
    assert!(buf.undo());
    assert_eq!(buf.text(), "hello");
    assert!(!buf.undo());
}

#[test]
fn break_undo_group_starts_new_step() {
    let mut buf = Buffer::from_text("");
    buf.insert(0, "a").unwrap();
    buf.insert(1, "b").unwrap();
    buf.break_undo_group();
    buf.insert(2, "c").unwrap();
    assert_eq!(buf.text(), "abc");
    assert!(buf.undo());
    assert_eq!(buf.text(), "ab");
    assert!(buf.undo());
    assert_eq!(buf.text(), "");
    assert!(!buf.undo());
}
