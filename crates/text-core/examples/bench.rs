//! Rough perf check: `cargo run --release -p text-core --example bench`.
use std::time::Instant;
use text_core::Buffer;

fn main() {
    let line = "fn main() { println!(\"hello world\"); }\n";
    let text = line.repeat(100_000 * 10 / 4); // ~10 MB
    let t = Instant::now();
    let mut b = Buffer::from_text(&text);
    println!("load {} MB: {:?}", b.len() / 1_000_000, t.elapsed());

    for edits in [1_000usize, 5_000, 20_000] {
        let t = Instant::now();
        for i in 0..edits {
            let off = (i * 7919) % b.len();
            let off = b.line_start(off);
            b.insert(off, "x").unwrap();
        }
        println!("{edits} scattered inserts: {:?}", t.elapsed());
    }

    let t = Instant::now();
    let _ = b.line_start(b.len() / 2);
    println!("one line_start in the middle: {:?}", t.elapsed());
}
