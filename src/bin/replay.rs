//! Putar ulang jurnal dan cetak hash-nya. Dipakai untuk membuktikan bahwa jurnal dari
//! server (atau dari mana pun) menghasilkan kejadian dan buku yang sama persis.
//!
//! ```text
//! replay data/btc-idr.journal
//! replay data/btc-idr.journal --expect-event 21109518d7380eb8
//! replay data/btc-idr.journal --events          # cetak setiap kejadian
//! replay data/btc-idr.journal --book 10         # cetak 10 level teratas
//! ```

use std::fs::File;
use std::io::{BufReader, Write};

use matching_engine::hash::hex;
use matching_engine::journal;

fn main() {
    let mut path = None;
    let mut expect_event = None;
    let mut expect_state = None;
    let mut print_events = false;
    let mut book = 0usize;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--expect-event" => expect_event = it.next(),
            "--expect-state" => expect_state = it.next(),
            "--events" => print_events = true,
            "--book" => book = it.next().and_then(|v| v.parse().ok()).unwrap_or(10),
            "-h" | "--help" => {
                println!("replay FILE [--expect-event HEX] [--expect-state HEX] [--events] [--book N]");
                return;
            }
            p if path.is_none() => path = Some(p.to_string()),
            other => fail(&format!("argumen tidak dikenal: {other}")),
        }
    }
    let path = path.unwrap_or_else(|| fail("butuh path jurnal"));
    let f = File::open(&path).unwrap_or_else(|e| fail(&format!("tidak bisa membuka {path}: {e}")));
    let stdout = std::io::stdout();
    let mut lock = stdout.lock();
    let (engine, r) = journal::replay(BufReader::new(f), |e| {
        if print_events {
            let _ = writeln!(lock, "{e:?}");
        }
    })
    .unwrap_or_else(|e| fail(&e.to_string()));
    drop(lock);

    println!("perintah      {}", r.commands);
    println!("kejadian      {}", r.events);
    println!("transaksi     {}", r.trades);
    println!("seq terakhir  {}", r.seq);
    println!("hash kejadian {}", hex(r.event_hash));
    println!("hash keadaan  {}", hex(r.state_hash));
    if book > 0 {
        let (bids, asks) = engine.depth(book);
        println!("\n{:>16} {:>10} | {:<16} {:<10}", "BID", "QTY", "ASK", "QTY");
        for i in 0..bids.len().max(asks.len()) {
            let b = bids.get(i).map(|l| (l.price.to_string(), l.qty.to_string())).unwrap_or_default();
            let a = asks.get(i).map(|l| (l.price.to_string(), l.qty.to_string())).unwrap_or_default();
            println!("{:>16} {:>10} | {:<16} {:<10}", b.0, b.1, a.0, a.1);
        }
    }
    let mut ok = true;
    if let Some(x) = expect_event {
        let m = x.eq_ignore_ascii_case(&hex(r.event_hash));
        println!("\ncek hash kejadian: {}", if m { "COCOK" } else { "BERBEDA" });
        ok &= m;
    }
    if let Some(x) = expect_state {
        let m = x.eq_ignore_ascii_case(&hex(r.state_hash));
        println!("cek hash keadaan : {}", if m { "COCOK" } else { "BERBEDA" });
        ok &= m;
    }
    if !ok {
        std::process::exit(1);
    }
}

fn fail(msg: &str) -> ! {
    eprintln!("error: {msg}");
    std::process::exit(2);
}
