//! Rough perf check: `cargo run --release -p text-core --example bench`.
use std::fs;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use text_core::Buffer;

fn unique_path(tag: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "text-core-bench-{tag}-{}-{nanos}.txt",
        std::process::id()
    ))
}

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

    // File-backed buffer: the source is memory-mapped, not copied.
    let path = unique_path("file");
    let file_line = "fn main() { println!(\"lazy file\"); }\n";
    let file_text = file_line.repeat(16_000_000 / file_line.len() + 1);
    fs::write(&path, &file_text).unwrap();

    let t = Instant::now();
    let fb = Buffer::from_file(&path).unwrap();
    println!("from_file {} MB: {:?}", fb.len() / 1_000_000, t.elapsed());

    let t = Instant::now();
    for i in 0..1_000 {
        let _ = fb.line_start((i * 15_989) % fb.len());
    }
    println!("from_file 1000 line_starts: {:?}", t.elapsed());

    drop(fb);
    let _ = fs::remove_file(&path);
}
