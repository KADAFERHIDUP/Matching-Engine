//! Pembangkit beban kerja yang menyerupai pasar sungguhan, dipakai benchmark, tes acak,
//! dan bot market maker di server. Deterministik untuk seed yang sama.
//!
//! Campuran default: kebanyakan limit order di sekitar harga tengah (sebagian jauh dari
//! harga, jadi buku punya kedalaman), ditambah pembatalan, market, IOC, FOK, post-only,
//! dan pengurangan kuantitas.

use crate::rng::Rng;
use crate::types::*;

#[derive(Clone, Debug)]
pub struct Mix {
    pub cancel: u64,
    pub reduce: u64,
    pub market: u64,
    pub ioc: u64,
    pub fok: u64,
    pub post_only: u64,
    // sisanya: limit GTC
}

impl Default for Mix {
    fn default() -> Self {
        Mix { cancel: 30, reduce: 3, market: 5, ioc: 5, fok: 2, post_only: 5 }
    }
}

pub struct Workload {
    rng: Rng,
    mix: Mix,
    pub mid: Price,
    tick: Price,
    /// Jarak maksimum dari harga tengah, dalam tick.
    spread_ticks: u64,
    users: u32,
    first_user: u32,
    max_qty: Qty,
    /// ID order yang (mungkin) masih di buku, dengan pemiliknya.
    open: Vec<(OrderId, UserId, Qty)>,
}

impl Workload {
    pub fn new(seed: u64, mid: Price, tick: Price) -> Workload {
        Workload {
            rng: Rng::new(seed),
            mix: Mix::default(),
            mid: mid - mid % tick,
            tick,
            spread_ticks: 200,
            users: 1000,
            first_user: 1,
            max_qty: 100,
            open: Vec::with_capacity(1 << 16),
        }
    }
    pub fn mix(mut self, mix: Mix) -> Self {
        self.mix = mix;
        self
    }
    pub fn users(mut self, first: u32, count: u32) -> Self {
        self.first_user = first;
        self.users = count.max(1);
        self
    }
    pub fn spread_ticks(mut self, n: u64) -> Self {
        self.spread_ticks = n.max(1);
        self
    }
    pub fn max_qty(mut self, q: Qty) -> Self {
        self.max_qty = q.max(1);
        self
    }

    fn price(&mut self, side: Side) -> Price {
        // Dua dadu: lebih banyak order dekat harga tengah daripada jauh.
        let d = (self.rng.below(self.spread_ticks) + self.rng.below(self.spread_ticks)) / 2;
        // Sebagian kecil order sengaja menyeberang harga tengah supaya ada transaksi.
        let cross = self.rng.chance(15);
        let off = d * self.tick;
        match (side, cross) {
            (Side::Buy, false) | (Side::Sell, true) => self.mid.saturating_sub(off).max(self.tick),
            (Side::Sell, false) | (Side::Buy, true) => self.mid + off,
        }
    }

    pub fn next_command(&mut self) -> Command {
        let r = self.rng.below(100);
        let user = self.first_user + self.rng.below(self.users as u64) as u32;
        let side = if self.rng.chance(50) { Side::Buy } else { Side::Sell };
        let qty = self.rng.range(1, self.max_qty);
        let m = self.mix.clone();
        let mut acc = 0;
        let mut pick = |n: u64| {
            acc += n;
            r < acc
        };
        if pick(m.cancel) && !self.open.is_empty() {
            let i = self.rng.below(self.open.len() as u64) as usize;
            let (id, owner, _) = self.open.swap_remove(i);
            return Command::Cancel { user: owner, id };
        }
        if pick(m.reduce) && !self.open.is_empty() {
            let i = self.rng.below(self.open.len() as u64) as usize;
            let (id, owner, q) = self.open[i];
            return Command::Reduce { user: owner, id, qty: q / 2 };
        }
        let (kind, tif, price) = if pick(m.market) {
            (OrderType::Market, if self.rng.chance(80) { Tif::Ioc } else { Tif::Fok }, 0)
        } else if pick(m.ioc) {
            (OrderType::Limit, Tif::Ioc, self.price(side))
        } else if pick(m.fok) {
            (OrderType::Limit, Tif::Fok, self.price(side))
        } else if pick(m.post_only) {
            (OrderType::Limit, Tif::PostOnly, self.price(side))
        } else {
            (OrderType::Limit, Tif::Gtc, self.price(side))
        };
        Command::Place(NewOrder { user, side, kind, tif, price, qty })
    }

    /// Beri tahu pembangkit apa yang terjadi, supaya pembatalan berikutnya menyasar order yang ada.
    pub fn observe(&mut self, events: &[Event]) {
        for e in events {
            match *e {
                Event::Rested { id, qty, .. } => {
                    if let Some(Event::Accepted { order, .. }) =
                        events.iter().find(|x| matches!(x, Event::Accepted { id: i, .. } if *i == id))
                    {
                        self.open.push((id, order.user, qty));
                    }
                }
                Event::Trade { price, .. } => {
                    // Harga tengah mengikuti transaksi terakhir, jadi pasar "bergerak".
                    self.mid = price;
                }
                _ => {}
            }
        }
        // Daftar bisa berisi ID yang sudah terisi penuh; pembatalannya akan ditolak
        // UNKNOWN_ORDER, dan itu juga beban kerja yang wajar. Batasi ukurannya saja.
        if self.open.len() > 200_000 {
            self.open.drain(..100_000);
        }
    }
}
