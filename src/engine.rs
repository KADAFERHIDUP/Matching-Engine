//! Mesin pencocokan. Satu instance = satu pasar (misalnya BTC/IDR).
//!
//! Aturan utama:
//! 1. **Prioritas harga lalu waktu.** Harga terbaik dicocokkan dulu; di harga yang sama,
//!    order yang lebih dulu masuk dicocokkan lebih dulu.
//! 2. **Harga transaksi = harga maker** (order yang sudah di buku).
//! 3. **Deterministik.** Keluaran hanya bergantung pada urutan perintah. Tidak ada jam,
//!    acak, atau iterasi `HashMap` yang memengaruhi hasil.
//! 4. **Kekekalan kuantitas.** Untuk setiap order: terisi + sisa di buku + dibatalkan = kuantitas awal.

use std::collections::{BTreeMap, VecDeque};

use crate::hash::{Fnv, IdMap};
use crate::types::*;

#[derive(Clone, Copy, Debug)]
pub struct Config {
    /// Kelipatan harga, misalnya 10.000 rupiah.
    pub tick: Price,
    /// Kuantitas maksimum per order, dalam lot.
    pub max_qty: Qty,
    /// Batas order terbuka per pengguna. 0 = tanpa batas.
    pub max_open_per_user: u32,
}

impl Default for Config {
    fn default() -> Self {
        Config { tick: 1, max_qty: 1_000_000_000, max_open_per_user: 0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resting {
    pub id: OrderId,
    pub user: UserId,
    pub side: Side,
    pub price: Price,
    pub qty: Qty,
}

#[derive(Default, Debug)]
struct Level {
    /// Antrian ID sesuai waktu masuk. Order yang dibatalkan tidak langsung dibuang dari antrian
    /// (penghapusan malas); ID-nya dilewati saat ditemui karena sudah tidak ada di `orders`.
    queue: VecDeque<OrderId>,
    total: Qty,
    live: u32,
}

/// Satu baris kedalaman buku: harga, total kuantitas, jumlah order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DepthLevel {
    pub price: Price,
    pub qty: Qty,
    pub orders: u32,
}

pub struct Engine {
    cfg: Config,
    bids: BTreeMap<Price, Level>,
    asks: BTreeMap<Price, Level>,
    orders: IdMap<OrderId, Resting>,
    open_per_user: IdMap<UserId, u32>,
    next_id: OrderId,
    seq: Seq,
    commands: u64,
    trades: u64,
    volume: u128,
    event_hash: Fnv,
}

impl Engine {
    pub fn new(cfg: Config) -> Engine {
        assert!(cfg.tick > 0, "tick harus lebih dari 0");
        Engine {
            cfg,
            bids: BTreeMap::new(),
            asks: BTreeMap::new(),
            orders: IdMap::default(),
            open_per_user: IdMap::default(),
            next_id: 1,
            seq: 0,
            commands: 0,
            trades: 0,
            volume: 0,
            event_hash: Fnv::default(),
        }
    }

    /// Seperti `new`, tapi menyiapkan ruang untuk `n` order terbuka di depan, supaya
    /// tabel order tidak perlu membesar (dan menyalin isinya) di tengah perdagangan.
    pub fn with_capacity(cfg: Config, n: usize) -> Engine {
        let mut e = Engine::new(cfg);
        e.orders.reserve(n);
        e
    }

    pub fn config(&self) -> Config {
        self.cfg
    }
    pub fn seq(&self) -> Seq {
        self.seq
    }
    pub fn commands(&self) -> u64 {
        self.commands
    }
    pub fn trades(&self) -> u64 {
        self.trades
    }
    /// Total kuantitas yang sudah bertransaksi, dalam lot.
    pub fn volume(&self) -> u128 {
        self.volume
    }
    pub fn open_orders(&self) -> usize {
        self.orders.len()
    }
    pub fn best_bid(&self) -> Option<Price> {
        self.bids.keys().next_back().copied()
    }
    pub fn best_ask(&self) -> Option<Price> {
        self.asks.keys().next().copied()
    }
    pub fn order(&self, id: OrderId) -> Option<Resting> {
        self.orders.get(&id).copied()
    }

    /// Order terbuka milik satu pengguna, urut ID.
    pub fn orders_of(&self, user: UserId) -> Vec<Resting> {
        let mut v: Vec<Resting> = self.orders.values().filter(|o| o.user == user).copied().collect();
        v.sort_by_key(|o| o.id);
        v
    }

    /// Kedalaman buku: bid dari harga tertinggi, ask dari harga terendah.
    pub fn depth(&self, n: usize) -> (Vec<DepthLevel>, Vec<DepthLevel>) {
        let row = |(p, l): (&Price, &Level)| DepthLevel { price: *p, qty: l.total, orders: l.live };
        (self.bids.iter().rev().take(n).map(row).collect(), self.asks.iter().take(n).map(row).collect())
    }

    /// Sidik jari seluruh aliran kejadian sejak awal.
    pub fn event_hash(&self) -> u64 {
        self.event_hash.finish()
    }

    /// Sidik jari keadaan buku saat ini: setiap order hidup, urut sesuai prioritas.
    pub fn state_hash(&self) -> u64 {
        let mut h = Fnv::default();
        h.word(self.next_id);
        h.word(self.seq);
        for (tag, side) in [(1u64, &self.bids), (2u64, &self.asks)] {
            h.word(tag);
            let levels: Box<dyn Iterator<Item = (&Price, &Level)>> =
                if tag == 1 { Box::new(side.iter().rev()) } else { Box::new(side.iter()) };
            for (price, level) in levels {
                h.word(*price);
                h.word(level.total);
                for id in &level.queue {
                    if let Some(o) = self.orders.get(id) {
                        h.word(o.id);
                        h.word(o.user as u64);
                        h.word(o.qty);
                    }
                }
            }
        }
        h.finish()
    }

    /// Jalankan satu perintah. Kejadian ditambahkan ke `out` (tidak dikosongkan dulu,
    /// supaya pemanggil bisa memakai ulang buffer tanpa alokasi).
    pub fn process(&mut self, cmd: &Command, out: &mut Vec<Event>) {
        self.commands += 1;
        let start = out.len();
        match *cmd {
            Command::Place(o) => self.place(o, out),
            Command::Cancel { user, id } => self.cancel(user, id, out),
            Command::Reduce { user, id, qty } => self.reduce(user, id, qty, out),
        }
        for e in &out[start..] {
            hash_event(&mut self.event_hash, e);
        }
    }

    fn next_seq(&mut self) -> Seq {
        self.seq += 1;
        self.seq
    }

    fn reject(&mut self, id: OrderId, user: UserId, reason: RejectReason, out: &mut Vec<Event>) {
        let seq = self.next_seq();
        out.push(Event::Rejected { seq, id, user, reason });
    }

    fn validate(&self, o: &NewOrder) -> Result<(), RejectReason> {
        if o.qty == 0 {
            return Err(RejectReason::InvalidQty);
        }
        if o.qty > self.cfg.max_qty {
            return Err(RejectReason::QtyTooLarge);
        }
        match o.kind {
            OrderType::Market => {
                if o.price != 0 {
                    return Err(RejectReason::MarketHasPrice);
                }
                if !matches!(o.tif, Tif::Ioc | Tif::Fok) {
                    return Err(RejectReason::MarketNeedsIocOrFok);
                }
            }
            OrderType::Limit => {
                if o.price == 0 {
                    return Err(RejectReason::InvalidPrice);
                }
                if o.price % self.cfg.tick != 0 {
                    return Err(RejectReason::PriceNotOnTick);
                }
            }
        }
        // Batas order terbuka hanya berlaku untuk order yang bisa tinggal di buku.
        if self.cfg.max_open_per_user > 0
            && matches!(o.tif, Tif::Gtc | Tif::PostOnly)
            && self.open_per_user.get(&o.user).copied().unwrap_or(0) >= self.cfg.max_open_per_user
        {
            return Err(RejectReason::TooManyOpenOrders);
        }
        Ok(())
    }

    /// Apakah harga lawan `level_price` bisa dicocokkan oleh order ini?
    #[inline]
    fn crosses(o: &NewOrder, level_price: Price) -> bool {
        match (o.kind, o.side) {
            (OrderType::Market, _) => true,
            (OrderType::Limit, Side::Buy) => level_price <= o.price,
            (OrderType::Limit, Side::Sell) => level_price >= o.price,
        }
    }

    /// Kuantitas yang bisa terisi sekarang, berhenti di order milik sendiri karena pencocokan
    /// juga akan berhenti di sana (pencegahan self-trade). Dipakai untuk FOK.
    fn fillable(&self, o: &NewOrder) -> Qty {
        let mut sum: Qty = 0;
        let levels: Box<dyn Iterator<Item = (&Price, &Level)>> = match o.side {
            Side::Buy => Box::new(self.asks.iter()),
            Side::Sell => Box::new(self.bids.iter().rev()),
        };
        for (price, level) in levels {
            if !Self::crosses(o, *price) {
                break;
            }
            for id in &level.queue {
                if let Some(m) = self.orders.get(id) {
                    if m.user == o.user {
                        return sum;
                    }
                    sum += m.qty;
                    if sum >= o.qty {
                        return sum;
                    }
                }
            }
        }
        sum
    }

    fn place(&mut self, o: NewOrder, out: &mut Vec<Event>) {
        if let Err(r) = self.validate(&o) {
            self.reject(0, o.user, r, out);
            return;
        }
        if o.tif == Tif::PostOnly {
            let best = match o.side {
                Side::Buy => self.best_ask(),
                Side::Sell => self.best_bid(),
            };
            if best.is_some_and(|p| Self::crosses(&o, p)) {
                self.reject(0, o.user, RejectReason::PostOnlyWouldCross, out);
                return;
            }
        }
        if o.tif == Tif::Fok && self.fillable(&o) < o.qty {
            self.reject(0, o.user, RejectReason::FokNotFillable, out);
            return;
        }

        let id = self.next_id;
        self.next_id += 1;
        let seq = self.next_seq();
        out.push(Event::Accepted { seq, id, order: o });

        let (left, stopped_by_self) = self.match_incoming(id, &o, out);

        if left == 0 {
            return;
        }
        if stopped_by_self {
            let seq = self.next_seq();
            out.push(Event::Cancelled { seq, id, user: o.user, left, reason: CancelReason::SelfTrade });
            return;
        }
        match o.tif {
            Tif::Gtc | Tif::PostOnly if o.kind == OrderType::Limit => {
                self.rest(Resting { id, user: o.user, side: o.side, price: o.price, qty: left });
                let seq = self.next_seq();
                out.push(Event::Rested { seq, id, side: o.side, price: o.price, qty: left });
            }
            _ => {
                // FOK tidak akan sampai sini karena sudah dicek penuh di awal.
                debug_assert!(o.tif != Tif::Fok);
                let seq = self.next_seq();
                out.push(Event::Cancelled { seq, id, user: o.user, left, reason: CancelReason::Unfilled });
            }
        }
    }

    /// Cocokkan order masuk dengan sisi lawan. Mengembalikan (sisa, berhenti karena self-trade).
    fn match_incoming(&mut self, taker: OrderId, o: &NewOrder, out: &mut Vec<Event>) -> (Qty, bool) {
        let mut left = o.qty;
        while left > 0 {
            let book = match o.side {
                Side::Buy => &mut self.asks,
                Side::Sell => &mut self.bids,
            };
            let mut entry = match o.side {
                Side::Buy => match book.first_entry() {
                    Some(e) => e,
                    None => break,
                },
                Side::Sell => match book.last_entry() {
                    Some(e) => e,
                    None => break,
                },
            };
            let price = *entry.key();
            if !Self::crosses(o, price) {
                break;
            }
            let level = entry.get_mut();
            // Buang ID yang sudah dibatalkan dari depan antrian.
            while let Some(front) = level.queue.front() {
                if self.orders.contains_key(front) {
                    break;
                }
                level.queue.pop_front();
            }
            let maker_id = match level.queue.front() {
                Some(id) => *id,
                None => {
                    // Tidak boleh terjadi: level tanpa order hidup selalu dihapus.
                    debug_assert!(false, "level kosong tertinggal di harga {price}");
                    entry.remove();
                    continue;
                }
            };
            let maker = self.orders.get_mut(&maker_id).expect("order di antrian harus ada");
            if maker.user == o.user {
                return (left, true);
            }
            let fill = left.min(maker.qty);
            maker.qty -= fill;
            left -= fill;
            level.total -= fill;
            let maker_left = maker.qty;
            let maker_user = maker.user;
            if maker_left == 0 {
                level.queue.pop_front();
                level.live -= 1;
                if level.live == 0 {
                    entry.remove();
                }
                self.orders.remove(&maker_id);
                self.dec_open(maker_user);
            }
            self.trades += 1;
            self.volume += fill as u128;
            self.seq += 1;
            out.push(Event::Trade {
                seq: self.seq,
                maker: maker_id,
                taker,
                maker_user,
                taker_user: o.user,
                taker_side: o.side,
                price,
                qty: fill,
                maker_left,
                taker_left: left,
            });
        }
        (left, false)
    }

    fn rest(&mut self, r: Resting) {
        let book = match r.side {
            Side::Buy => &mut self.bids,
            Side::Sell => &mut self.asks,
        };
        let level = book.entry(r.price).or_default();
        level.queue.push_back(r.id);
        level.total += r.qty;
        level.live += 1;
        self.orders.insert(r.id, r);
        *self.open_per_user.entry(r.user).or_insert(0) += 1;
    }

    fn dec_open(&mut self, user: UserId) {
        if let Some(n) = self.open_per_user.get_mut(&user) {
            *n -= 1;
            if *n == 0 {
                self.open_per_user.remove(&user);
            }
        }
    }

    /// Cari order milik `user`. Pesan tolakan sama untuk "tidak ada" dan "bukan milikmu"
    /// tidak dipakai di sini karena ID order bersifat publik di aliran transaksi.
    fn owned(&self, user: UserId, id: OrderId) -> Result<Resting, RejectReason> {
        match self.orders.get(&id) {
            None => Err(RejectReason::UnknownOrder),
            Some(o) if o.user != user => Err(RejectReason::NotOwner),
            Some(o) => Ok(*o),
        }
    }

    fn cancel(&mut self, user: UserId, id: OrderId, out: &mut Vec<Event>) {
        let o = match self.owned(user, id) {
            Ok(o) => o,
            Err(r) => return self.reject(id, user, r, out),
        };
        self.orders.remove(&id);
        self.dec_open(user);
        let book = match o.side {
            Side::Buy => &mut self.bids,
            Side::Sell => &mut self.asks,
        };
        let level = book.get_mut(&o.price).expect("level order harus ada");
        level.total -= o.qty;
        level.live -= 1;
        if level.live == 0 {
            book.remove(&o.price);
        } else if level.queue.len() > 2 * level.live as usize + 32 {
            // Rapikan antrian kalau terlalu banyak ID mati, supaya memori tidak membengkak.
            let orders = &self.orders;
            level.queue.retain(|id| orders.contains_key(id));
        }
        let seq = self.next_seq();
        out.push(Event::Cancelled { seq, id, user, left: o.qty, reason: CancelReason::User });
    }

    fn reduce(&mut self, user: UserId, id: OrderId, qty: Qty, out: &mut Vec<Event>) {
        let o = match self.owned(user, id) {
            Ok(o) => o,
            Err(r) => return self.reject(id, user, r, out),
        };
        if qty == 0 {
            return self.cancel(user, id, out);
        }
        if qty >= o.qty {
            return self.reject(id, user, RejectReason::ReduceNotSmaller, out);
        }
        let diff = o.qty - qty;
        self.orders.get_mut(&id).expect("ada").qty = qty;
        let book = match o.side {
            Side::Buy => &mut self.bids,
            Side::Sell => &mut self.asks,
        };
        book.get_mut(&o.price).expect("level ada").total -= diff;
        let seq = self.next_seq();
        out.push(Event::Reduced { seq, id, user, qty });
    }

    /// Pemeriksaan menyeluruh untuk tes: buku tidak bersilang, total level cocok,
    /// tidak ada level kosong, dan hitungan order terbuka per pengguna benar.
    pub fn check_invariants(&self) -> Result<(), String> {
        if let (Some(b), Some(a)) = (self.best_bid(), self.best_ask()) {
            if b >= a {
                return Err(format!("buku bersilang: bid {b} >= ask {a}"));
            }
        }
        let mut seen = 0usize;
        let mut per_user: IdMap<UserId, u32> = IdMap::default();
        for (side, book) in [(Side::Buy, &self.bids), (Side::Sell, &self.asks)] {
            for (price, level) in book {
                let mut total = 0;
                let mut live = 0;
                let mut last_id = 0;
                for id in &level.queue {
                    if let Some(o) = self.orders.get(id) {
                        if o.price != *price || o.side != side {
                            return Err(format!("order {id} ada di level yang salah"));
                        }
                        if o.qty == 0 {
                            return Err(format!("order {id} kuantitasnya 0 tapi masih di buku"));
                        }
                        if o.id <= last_id {
                            return Err(format!("antrian di {price} tidak urut waktu"));
                        }
                        last_id = o.id;
                        total += o.qty;
                        live += 1;
                        *per_user.entry(o.user).or_insert(0) += 1;
                    }
                }
                if live == 0 {
                    return Err(format!("level kosong tertinggal di {price}"));
                }
                if total != level.total || live != level.live {
                    return Err(format!("total level {price} tidak cocok"));
                }
                seen += live as usize;
            }
        }
        if seen != self.orders.len() {
            return Err(format!("ada {} order yang tidak berada di antrian mana pun", self.orders.len() - seen));
        }
        if per_user != self.open_per_user {
            return Err("hitungan order terbuka per pengguna tidak cocok".into());
        }
        Ok(())
    }
}

fn hash_event(h: &mut Fnv, e: &Event) {
    match *e {
        Event::Accepted { seq, id, order } => {
            h.word(1);
            h.word(seq);
            h.word(id);
            h.word(order.user as u64);
            h.word(order.side as u64);
            h.word(order.kind as u64);
            h.word(order.tif as u64);
            h.word(order.price);
            h.word(order.qty);
        }
        Event::Rejected { seq, id, user, reason } => {
            h.word(2);
            h.word(seq);
            h.word(id);
            h.word(user as u64);
            h.word(reason as u64);
        }
        Event::Trade { seq, maker, taker, maker_user, taker_user, taker_side, price, qty, maker_left, taker_left } => {
            h.word(3);
            h.word(seq);
            h.word(maker);
            h.word(taker);
            h.word(maker_user as u64);
            h.word(taker_user as u64);
            h.word(taker_side as u64);
            h.word(price);
            h.word(qty);
            h.word(maker_left);
            h.word(taker_left);
        }
        Event::Rested { seq, id, side, price, qty } => {
            h.word(4);
            h.word(seq);
            h.word(id);
            h.word(side as u64);
            h.word(price);
            h.word(qty);
        }
        Event::Cancelled { seq, id, user, left, reason } => {
            h.word(5);
            h.word(seq);
            h.word(id);
            h.word(user as u64);
            h.word(left);
            h.word(reason as u64);
        }
        Event::Reduced { seq, id, user, qty } => {
            h.word(6);
            h.word(seq);
            h.word(id);
            h.word(user as u64);
            h.word(qty);
        }
    }
}
