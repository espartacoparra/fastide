//! Release-only performance budgets. These run with `cargo test --release`
//! (the file is empty in debug builds) and carry generous headroom.
#![cfg(not(debug_assertions))]

use std::fs;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use text_core::Buffer;

fn unique_path(tag: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "text-core-budget-{tag}-{}-{nanos}.txt",
        std::process::id()
    ))
}

#[test]
fn loads_ten_mb_in_memory_under_budget() {
    let line = "fn main() { println!(\"hello world\"); }\n";
    let text = line.repeat(10_000_000 / line.len() + 1);
    let t = Instant::now();
    let b = Buffer::from_text(&text);
    let elapsed = t.elapsed();
    assert!(b.len() >= 10_000_000, "loaded only {} bytes", b.len());
    assert!(elapsed.as_millis() < 500, "load took {elapsed:?}");
}

#[test]
fn twenty_thousand_scattered_inserts_under_budget() {
    let line = "fn main() { println!(\"hello world\"); }\n";
    let text = line.repeat(1_000_000 / line.len() + 1);
    let mut b = Buffer::from_text(&text);
    let t = Instant::now();
    for i in 0..20_000usize {
        let off = (i * 7919) % b.len();
        let off = b.line_start(off);
        b.insert(off, "x").unwrap();
    }
    let elapsed = t.elapsed();
    assert!(elapsed.as_millis() < 2_000, "inserts took {elapsed:?}");
}

#[test]
fn line_lookups_in_a_large_file_are_cheap() {
    let path = unique_path("lines");
    let line = "fn main() { println!(\"lazy file\"); }\n";
    let text = line.repeat(16_000_000 / line.len() + 1);
    fs::write(&path, &text).unwrap();
    let b = Buffer::from_file(&path).unwrap();

    // Every lookup must be proportional to a line, not to the file: reading
    // 1000 line starts out of a 16 MB single-piece buffer must stay cheap.
    let t = Instant::now();
    let mut found = 0usize;
    for i in 0..1_000usize {
        let probe = (i * 15_989) % b.len();
        found += b.line_start(probe);
        found += b.line_end(probe);
    }
    let elapsed = t.elapsed();
    drop(b);
    let _ = fs::remove_file(&path);

    assert!(found > 0);
    assert!(
        elapsed.as_millis() < 50,
        "2000 line lookups took {elapsed:?}"
    );
}

#[test]
fn from_file_sixteen_mb_under_budget() {
    let path = unique_path("file");
    let line = "fn main() { println!(\"lazy file\"); }\n";
    let text = line.repeat(16_000_000 / line.len() + 1);
    fs::write(&path, &text).unwrap();

    let t = Instant::now();
    let b = Buffer::from_file(&path).unwrap();
    let elapsed = t.elapsed();
    let loaded = b.len();
    drop(b);
    let _ = fs::remove_file(&path);

    assert!(loaded >= 16_000_000, "loaded only {loaded} bytes");
    assert!(elapsed.as_millis() < 500, "from_file took {elapsed:?}");
}
