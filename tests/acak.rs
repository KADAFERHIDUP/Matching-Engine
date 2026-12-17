//! Tes acak skala besar.
//!
//! 1. **Differential testing.** Setiap perintah dijalankan di mesin asli dan di model
//!    referensi yang sengaja ditulis sesederhana mungkin (daftar order biasa, diurutkan
//!    ulang setiap kali). Keduanya harus menghasilkan kejadian yang sama persis.
//! 2. **Invarian** diperiksa setelah setiap perintah.
//! 3. **Kekekalan kuantitas** untuk setiap order: terisi + sisa + dibatalkan = awal.
//! 4. **Replay**: jurnal yang ditulis lalu diputar ulang menghasilkan hash yang sama.

use std::collections::HashMap;

use matching_engine::journal::{self, JournalWriter};
use matching_engine::workload::{Mix, Workload};
use matching_engine::*;

/// Model referensi: lambat tapi jelas benar.
struct Model {
    cfg: Config,
    resting: Vec<Resting>,
    next_id: OrderId,
    seq: Seq,
}

impl Model {
    fn new(cfg: Config) -> Model {
        Model { cfg, resting: Vec::new(), next_id: 1, seq: 0 }
    }
    fn ev(&mut self) -> Seq {
        self.seq += 1;
        self.seq
    }
    fn open_of(&self, u: UserId) -> u32 {
        self.resting.iter().filter(|r| r.user == u).count() as u32
    }
    /// Order lawan yang bisa dicocokkan, urut prioritas (harga terbaik, lalu ID terkecil).
    fn queue(&self, o: &NewOrder) -> Vec<usize> {
        let mut idx: Vec<usize> = (0..self.resting.len())
            .filter(|&i| {
                let r = &self.resting[i];
                r.side != o.side
                    && match (o.kind, o.side) {
                        (OrderType::Market, _) => true,
                        (_, Side::Buy) => r.price <= o.price,
                        (_, Side::Sell) => r.price >= o.price,
                    }
            })
            .collect();
        idx.sort_by_key(|&i| {
            let r = &self.resting[i];
            let p = if o.side == Side::Buy { r.price as i128 } else { -(r.price as i128) };
            (p, r.id)
        });
        idx
    }
    fn reject(&mut self, id: OrderId, user: UserId, reason: RejectReason, out: &mut Vec<Event>) {
        let seq = self.ev();
        out.push(Event::Rejected { seq, id, user, reason });
    }
    fn process(&mut self, c: &Command, out: &mut Vec<Event>) {
        match *c {
            Command::Place(o) => {
                let bad = if o.qty == 0 {
                    Some(RejectReason::InvalidQty)
                } else if o.qty > self.cfg.max_qty {
                    Some(RejectReason::QtyTooLarge)
                } else if o.kind == OrderType::Market && o.price != 0 {
                    Some(RejectReason::MarketHasPrice)
                } else if o.kind == OrderType::Market && !matches!(o.tif, Tif::Ioc | Tif::Fok) {
                    Some(RejectReason::MarketNeedsIocOrFok)
                } else if o.kind == OrderType::Limit && o.price == 0 {
                    Some(RejectReason::InvalidPrice)
                } else if o.kind == OrderType::Limit && o.price % self.cfg.tick != 0 {
                    Some(RejectReason::PriceNotOnTick)
                } else if self.cfg.max_open_per_user > 0
                    && matches!(o.tif, Tif::Gtc | Tif::PostOnly)
                    && self.open_of(o.user) >= self.cfg.max_open_per_user
                {
                    Some(RejectReason::TooManyOpenOrders)
                } else {
                    None
                };
                if let Some(r) = bad {
                    return self.reject(0, o.user, r, out);
                }
                let q = self.queue(&o);
                if o.tif == Tif::PostOnly && !q.is_empty() {
                    return self.reject(0, o.user, RejectReason::PostOnlyWouldCross, out);
                }
                if o.tif == Tif::Fok {
                    let mut sum = 0;
                    for &i in &q {
                        if self.resting[i].user == o.user {
                            break;
                        }
                        sum += self.resting[i].qty;
                    }
                    if sum < o.qty {
                        return self.reject(0, o.user, RejectReason::FokNotFillable, out);
                    }
                }
                let id = self.next_id;
                self.next_id += 1;
                let seq = self.ev();
                out.push(Event::Accepted { seq, id, order: o });
                let mut left = o.qty;
                let mut self_stop = false;
                let mut filled_out = Vec::new();
                for &i in &q {
                    if left == 0 {
                        break;
                    }
                    let m = self.resting[i];
                    if m.user == o.user {
                        self_stop = true;
                        break;
                    }
                    let f = left.min(m.qty);
                    left -= f;
                    self.resting[i].qty -= f;
                    if self.resting[i].qty == 0 {
                        filled_out.push(m.id);
                    }
                    let seq = self.ev();
                    out.push(Event::Trade {
                        seq,
                        maker: m.id,
                        taker: id,
                        maker_user: m.user,
                        taker_user: o.user,
                        taker_side: o.side,
                        price: m.price,
                        qty: f,
                        maker_left: m.qty - f,
                        taker_left: left,
                    });
                }
                self.resting.retain(|r| !filled_out.contains(&r.id));
                if left == 0 {
                    return;
                }
                if self_stop {
                    let seq = self.ev();
                    out.push(Event::Cancelled { seq, id, user: o.user, left, reason: CancelReason::SelfTrade });
                } else if o.kind == OrderType::Limit && matches!(o.tif, Tif::Gtc | Tif::PostOnly) {
                    self.resting.push(Resting { id, user: o.user, side: o.side, price: o.price, qty: left });
                    let seq = self.ev();
                    out.push(Event::Rested { seq, id, side: o.side, price: o.price, qty: left });
                } else {
                    let seq = self.ev();
                    out.push(Event::Cancelled { seq, id, user: o.user, left, reason: CancelReason::Unfilled });
                }
            }
            Command::Cancel { user, id } => match self.resting.iter().position(|r| r.id == id) {
                None => self.reject(id, user, RejectReason::UnknownOrder, out),
                Some(i) if self.resting[i].user != user => self.reject(id, user, RejectReason::NotOwner, out),
                Some(i) => {
                    let r = self.resting.remove(i);
                    let seq = self.ev();
                    out.push(Event::Cancelled { seq, id, user, left: r.qty, reason: CancelReason::User });
                }
            },
            Command::Reduce { user, id, qty } => match self.resting.iter().position(|r| r.id == id) {
                None => self.reject(id, user, RejectReason::UnknownOrder, out),
                Some(i) if self.resting[i].user != user => self.reject(id, user, RejectReason::NotOwner, out),
                Some(_) if qty == 0 => self.process(&Command::Cancel { user, id }, out),
                Some(i) if qty >= self.resting[i].qty => self.reject(id, user, RejectReason::ReduceNotSmaller, out),
                Some(i) => {
                    self.resting[i].qty = qty;
                    let seq = self.ev();
                    out.push(Event::Reduced { seq, id, user, qty });
                }
            },
        }
    }
}

fn cfg() -> Config {
    Config { tick: 10, max_qty: 120, max_open_per_user: 40 }
}

#[test]
fn mesin_sama_persis_dengan_model_referensi() {
    for seed in 1..=8u64 {
        let mut e = Engine::new(cfg());
        let mut m = Model::new(cfg());
        // Sedikit pengguna dan rentang harga sempit supaya self-trade, FOK gagal,
        // dan post-only bersilang sering terjadi.
        let mut w = Workload::new(seed, 10_000, 10)
            .users(1, 6)
            .spread_ticks(12)
            .max_qty(130) // sesekali melewati max_qty supaya penolakan ikut teruji
            .mix(Mix { cancel: 25, reduce: 5, market: 8, ioc: 8, fok: 8, post_only: 10 });
        let (mut a, mut b) = (Vec::new(), Vec::new());
        for step in 0..4_000 {
            let c = w.next_command();
            a.clear();
            b.clear();
            e.process(&c, &mut a);
            m.process(&c, &mut b);
            assert_eq!(a, b, "seed {seed}, langkah {step}, perintah {c:?}");
            e.check_invariants().unwrap_or_else(|err| panic!("seed {seed}, langkah {step}: {err}"));
            w.observe(&a);
        }
        assert!(e.trades() > 300, "seed {seed}: transaksi terlalu sedikit untuk tes yang berarti");
    }
}

#[test]
fn kuantitas_setiap_order_kekal() {
    let mut e = Engine::new(cfg());
    let mut w = Workload::new(42, 50_000, 10).users(1, 50).spread_ticks(40);
    // id -> (awal, terisi, dibatalkan)
    let mut book: HashMap<OrderId, (Qty, Qty, Qty)> = HashMap::new();
    let mut out = Vec::new();
    for _ in 0..100_000 {
        let c = w.next_command();
        out.clear();
        e.process(&c, &mut out);
        for ev in &out {
            match *ev {
                Event::Accepted { id, order, .. } => {
                    book.insert(id, (order.qty, 0, 0));
                }
                Event::Trade { maker, taker, qty, .. } => {
                    book.get_mut(&maker).unwrap().1 += qty;
                    book.get_mut(&taker).unwrap().1 += qty;
                }
                Event::Cancelled { id, left, .. } => book.get_mut(&id).unwrap().2 += left,
                Event::Reduced { id, qty, .. } => {
                    // Pengurangan = pembatalan sebagian.
                    let r = e.order(id).unwrap();
                    assert_eq!(r.qty, qty);
                    let ent = book.get_mut(&id).unwrap();
                    ent.2 = ent.0 - ent.1 - qty;
                }
                _ => {}
            }
        }
        w.observe(&out);
    }
    e.check_invariants().unwrap();
    for (id, (orig, filled, cancelled)) in &book {
        let resting = e.order(*id).map(|r| r.qty).unwrap_or(0);
        assert_eq!(filled + cancelled + resting, *orig, "order {id}");
    }
    assert!(e.trades() > 10_000);
}

#[test]
fn replay_jurnal_menghasilkan_hash_identik() {
    let c = Config { tick: 1_000, max_qty: 500, max_open_per_user: 100 };
    let mut e = Engine::new(c);
    let mut w = Workload::new(7, 1_500_000, 1_000).users(1, 200);
    let mut jw = JournalWriter::new(Vec::new(), &c, true).unwrap();
    let mut out = Vec::new();
    let mut events = 0u64;
    for _ in 0..50_000 {
        let cmd = w.next_command();
        jw.append(&cmd).unwrap();
        out.clear();
        e.process(&cmd, &mut out);
        events += out.len() as u64;
        w.observe(&out);
    }
    let text = jw.into_inner();
    let (again, report) = journal::replay(&text[..], |_| {}).unwrap();
    assert_eq!(report.commands, 50_000);
    assert_eq!(report.events, events);
    assert_eq!(report.event_hash, e.event_hash());
    assert_eq!(report.state_hash, e.state_hash());
    assert_eq!(again.depth(50), e.depth(50));

    // Satu baris diubah sedikit saja, hash harus berbeda.
    let s = String::from_utf8(text).unwrap();
    let pos = s.find("\nP ").unwrap() + 1;
    let line_end = pos + s[pos..].find('\n').unwrap();
    let line = &s[pos..line_end];
    let (head, qty) = line.rsplit_once(' ').unwrap();
    let tampered = format!("{}{} {}{}", &s[..pos], head, qty.parse::<u64>().unwrap() + 1, &s[line_end..]);
    let (_, r2) = journal::replay(tampered.as_bytes(), |_| {}).unwrap();
    assert_ne!(r2.event_hash, report.event_hash);
}

#[test]
fn encode_decode_bolak_balik() {
    let mut w = Workload::new(3, 100_000, 10);
    for _ in 0..10_000 {
        let c = w.next_command();
        assert_eq!(journal::decode(&journal::encode(&c)).unwrap(), c);
    }
    assert!(journal::decode("P 1 X L GTC 10 1").is_err());
    assert!(journal::decode("P 1 B L GTC -5 1").is_err());
    assert!(journal::decode("Z").is_err());
    assert!(journal::decode("C 99999999999 1").is_err());
}
