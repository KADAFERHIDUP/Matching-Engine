//! Benchmark: berapa perintah per detik dan berapa latensi per perintah.
//!
//! ```text
//! cargo run --release --bin bench -- --orders 2000000 --seed 1
//! cargo run --release --bin bench -- --json      # keluaran JSON untuk README dan situs
//! ```
//!
//! Cara mengukur:
//! 1. Daftar perintah dibangkitkan lebih dulu (tidak dihitung waktunya), jadi yang diukur
//!    murni mesin, bukan pembangkit acak.
//! 2. Throughput: mesin baru memproses seluruh daftar tanpa pengukuran per perintah.
//! 3. Latensi: mesin baru lagi memproses daftar yang sama, setiap perintah diukur dengan
//!    `Instant`. Biaya `Instant::now()` ikut terhitung, jadi angka ini sedikit pesimistis.
//! 4. Ketiga jalannya harus menghasilkan hash kejadian yang sama, sekaligus bukti determinisme.

use std::hint::black_box;
use std::time::Instant;

use matching_engine::workload::Workload;
use matching_engine::*;

struct Args {
    orders: usize,
    seed: u64,
    json: bool,
}

fn args() -> Args {
    let mut a = Args { orders: 2_000_000, seed: 1, json: false };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        match k.as_str() {
            "--orders" => a.orders = it.next().and_then(|v| v.replace('_', "").parse().ok()).expect("--orders N"),
            "--seed" => a.seed = it.next().and_then(|v| v.parse().ok()).expect("--seed N"),
            "--json" => a.json = true,
            "-h" | "--help" => {
                println!("bench [--orders N] [--seed N] [--json]");
                std::process::exit(0);
            }
            other => panic!("argumen tidak dikenal: {other}"),
        }
    }
    a
}

fn pct(sorted: &[u64], p: f64) -> u64 {
    let i = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[i]
}

fn main() {
    let a = args();
    let cfg = Config { tick: 10_000, max_qty: 100_000, max_open_per_user: 0 };
    let mid = 1_500_000_000;

    // 1. Bangkitkan perintah.
    let t0 = Instant::now();
    let mut gen_engine = Engine::new(cfg);
    let mut w = Workload::new(a.seed, mid, cfg.tick).users(1, 5_000).spread_ticks(300).max_qty(200);
    let mut cmds = Vec::with_capacity(a.orders);
    let mut out = Vec::with_capacity(64);
    for _ in 0..a.orders {
        let c = w.next_command();
        out.clear();
        gen_engine.process(&c, &mut out);
        w.observe(&out);
        cmds.push(c);
    }
    let gen_secs = t0.elapsed().as_secs_f64();
    let expect_hash = gen_engine.event_hash();

    let mut kinds = [0u64; 3];
    for c in &cmds {
        kinds[match c {
            Command::Place(_) => 0,
            Command::Cancel { .. } => 1,
            Command::Reduce { .. } => 2,
        }] += 1;
    }

    // 2. Throughput.
    let mut e = Engine::with_capacity(cfg, 1 << 18);
    let mut events = 0u64;
    let t = Instant::now();
    for c in &cmds {
        out.clear();
        e.process(black_box(c), &mut out);
        events += out.len() as u64;
    }
    let secs = t.elapsed().as_secs_f64();
    black_box(&out);
    assert_eq!(e.event_hash(), expect_hash, "hasil berbeda antar jalannya: mesin tidak deterministik");
    let throughput = cmds.len() as f64 / secs;

    // 3. Latensi per perintah.
    let mut e2 = Engine::with_capacity(cfg, 1 << 18);
    let mut lat = Vec::with_capacity(cmds.len());
    for c in &cmds {
        out.clear();
        let s = Instant::now();
        e2.process(black_box(c), &mut out);
        lat.push(s.elapsed().as_nanos() as u64);
    }
    assert_eq!(e2.event_hash(), expect_hash);
    lat.sort_unstable();
    let (p50, p90, p99, p999, max) =
        (pct(&lat, 0.50), pct(&lat, 0.90), pct(&lat, 0.99), pct(&lat, 0.999), *lat.last().unwrap());
    let mean = lat.iter().sum::<u64>() as f64 / lat.len() as f64;
    let (bids, asks) = e.depth(usize::MAX);
    let cpu = std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("model name"))
                .map(|l| l.split(':').nth(1).unwrap_or("").trim().to_string())
        })
        .unwrap_or_else(|| "tidak diketahui".into());

    if a.json {
        println!(
            "{{\"orders\":{},\"seed\":{},\"seconds\":{:.4},\"throughput\":{:.0},\"events\":{},\"trades\":{},\
\"places\":{},\"cancels\":{},\"reduces\":{},\"open_orders\":{},\"bid_levels\":{},\"ask_levels\":{},\
\"latency_ns\":{{\"mean\":{:.0},\"p50\":{},\"p90\":{},\"p99\":{},\"p999\":{},\"max\":{}}},\
\"event_hash\":\"{}\",\"state_hash\":\"{}\",\"cpu\":\"{}\"}}",
            cmds.len(),
            a.seed,
            secs,
            throughput,
            events,
            e.trades(),
            kinds[0],
            kinds[1],
            kinds[2],
            e.open_orders(),
            bids.len(),
            asks.len(),
            mean,
            p50,
            p90,
            p99,
            p999,
            max,
            hash::hex(e.event_hash()),
            hash::hex(e.state_hash()),
            cpu.replace('"', "'")
        );
        return;
    }

    let n = |x: u64| {
        let s = x.to_string();
        let mut r = String::new();
        for (i, ch) in s.chars().enumerate() {
            if i > 0 && (s.len() - i) % 3 == 0 {
                r.push('.');
            }
            r.push(ch);
        }
        r
    };
    println!("matching-engine benchmark");
    println!("  CPU             : {cpu}");
    println!(
        "  perintah        : {} (pasang {}, batal {}, kurangi {})",
        n(cmds.len() as u64),
        n(kinds[0]),
        n(kinds[1]),
        n(kinds[2])
    );
    println!("  dibangkitkan    : {gen_secs:.2} dtk (tidak dihitung)");
    println!();
    println!("  throughput      : {} perintah/detik", n(throughput as u64));
    println!("  waktu total     : {secs:.3} dtk");
    println!("  kejadian        : {}  (transaksi {})", n(events), n(e.trades()));
    println!(
        "  sisa di buku    : {} order, {} level bid, {} level ask",
        n(e.open_orders() as u64),
        bids.len(),
        asks.len()
    );
    println!();
    println!("  latensi per perintah (termasuk biaya pengukuran):");
    println!("    rata-rata {:>8.0} ns", mean);
    println!("    p50       {:>8} ns", p50);
    println!("    p90       {:>8} ns", p90);
    println!("    p99       {:>8} ns", p99);
    println!("    p99.9     {:>8} ns", p999);
    println!("    maks      {:>8} ns", max);
    println!();
    println!("  hash kejadian   : {}  (sama di ketiga jalannya)", hash::hex(e.event_hash()));
    println!("  hash keadaan    : {}", hash::hex(e.state_hash()));
}
