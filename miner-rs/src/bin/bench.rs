//! Throughput benchmark: N threads hashing for T seconds, no chain I/O.
//! Usage:  cargo run --release --bin hash-bench [threads] [seconds]

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hash256_miner::keccak::{Prepared, Target};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let threads: usize = args
        .get(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(num_cpus::get);
    let seconds: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(5);

    let challenge = [0xAAu8; 32]; // anything; hashes don't care
    // "impossibly hard" target so we never find a hit during benchmarking
    let mut tb = [0u8; 32];
    tb[31] = 1;
    let target = Target::from_be_bytes(&tb);
    let prep = Prepared::new(&challenge, target);

    let stop = Arc::new(AtomicBool::new(false));
    let total = Arc::new(AtomicU64::new(0));

    println!(
        "hash256-bench  threads={} duration={}s target=2^0 (never hit)",
        threads, seconds
    );

    let start = Instant::now();
    let handles: Vec<_> = (0..threads)
        .map(|i| {
            let stop = stop.clone();
            let total = total.clone();
            let prep = prep.clone();
            std::thread::Builder::new()
                .name(format!("miner-{}", i))
                .spawn(move || {
                    hash256_miner::keccak::run(
                        &prep,
                        i as u128,
                        threads as u128,
                        || stop.load(Ordering::Relaxed),
                        |_hit| {},
                        &|n| {
                            total.fetch_add(n, Ordering::Relaxed);
                        },
                    );
                })
                .unwrap()
        })
        .collect();

    // run for `seconds` and report every second
    let mut prev = 0u64;
    let mut prev_t = Instant::now();
    for _ in 0..seconds {
        std::thread::sleep(Duration::from_secs(1));
        let now = Instant::now();
        let cur = total.load(Ordering::Relaxed);
        let dt = now.duration_since(prev_t).as_secs_f64();
        let dh = (cur - prev) as f64;
        let rate = dh / dt;
        println!(
            "  {:>5.2}s   {:>12} H   {:>6.2} MH/s",
            start.elapsed().as_secs_f64(),
            cur,
            rate / 1e6
        );
        prev = cur;
        prev_t = now;
    }

    stop.store(true, Ordering::Relaxed);
    for h in handles {
        let _ = h.join();
    }

    let elapsed = start.elapsed().as_secs_f64();
    let total_h = total.load(Ordering::Relaxed);
    let rate = total_h as f64 / elapsed;
    println!(
        "\nTOTAL  {} hashes in {:.2}s  →  {:.2} MH/s  ({:.2} MH/s per thread)",
        total_h,
        elapsed,
        rate / 1e6,
        rate / 1e6 / threads as f64
    );
}
