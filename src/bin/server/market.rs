//! Thread pasar: satu-satunya pemilik `Engine`. Semua perintah masuk lewat satu antrian,
//! jadi urutannya tunggal dan jelas, persis seperti yang tertulis di jurnal.
//!
//! Tugas thread ini:
//! - memutar ulang jurnal saat server menyala (keadaan dibangun ulang dari nol),
//! - menulis setiap perintah ke jurnal *sebelum* hasilnya dikirim ke klien,
//! - menjalankan bot market maker supaya buku selalu hidup,
//! - menyiarkan transaksi, buku, dan baris jurnal ke pelanggan SSE.

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, BufWriter};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use matching_engine::hash::hex;
use matching_engine::journal::{self, JournalWriter};
use matching_engine::rng::Rng;
use matching_engine::*;

use crate::json;

#[derive(Clone)]
pub struct MarketConfig {
    pub engine: Config,
    pub pair: String,
    pub lot_decimals: u32,
    pub journal: PathBuf,
    pub bot: bool,
    pub seed: u64,
    pub start_price: Price,
    /// Batas harga limit order terhadap harga acuan, dalam basis poin (100 = 1%).
    pub band_bps: u64,
    /// Batas order terbuka milik pengguna manusia di seluruh buku, supaya memori server
    /// (512 MB di hosting gratis) tidak bisa dihabiskan dengan banyak sesi.
    pub max_total_open: usize,
    pub max_journal_commands: u64,
}

pub enum Msg {
    Command { cmd: Command, reply: SyncSender<Result<Vec<Event>, String>> },
    Snapshot { user: Option<UserId>, depth: usize, reply: SyncSender<String> },
    Subscribe(SyncSender<Arc<str>>),
    VerifyPoint { reply: SyncSender<VerifyPoint> },
}

pub struct VerifyPoint {
    pub path: PathBuf,
    pub commands: u64,
    pub event_hash: u64,
    pub state_hash: u64,
}

struct TradeRow {
    seq: Seq,
    price: Price,
    qty: Qty,
    side: Side,
    ms: u64,
}

struct Market {
    cfg: MarketConfig,
    engine: Engine,
    journal: JournalWriter<BufWriter<File>>,
    journal_dirty: bool,
    trades: VecDeque<TradeRow>,
    subs: Vec<SyncSender<Arc<str>>>,
    book_dirty: bool,
    last_price: Option<Price>,
    started_ms: u64,
    replayed: u64,
    rng: Rng,
    mid: Price,
    buf: Vec<Event>,
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Hasil membuka jurnal: mesin yang sudah diputar ulang, jumlah perintah yang diputar,
/// harga terakhir, transaksi terakhir, dan penulis untuk perintah berikutnya.
type Opened = (Engine, u64, Option<Price>, Vec<TradeRow>, JournalWriter<BufWriter<File>>);

fn open_journal(cfg: &MarketConfig) -> std::io::Result<Opened> {
    if let Some(dir) = cfg.journal.parent() {
        fs::create_dir_all(dir)?;
    }
    let exists = cfg.journal.metadata().map(|m| m.len() > 0).unwrap_or(false);
    let (engine, replayed, last, trades) = if exists {
        let t = Instant::now();
        let f = File::open(&cfg.journal)?;
        let mut last = None;
        let mut trades: VecDeque<TradeRow> = VecDeque::new();
        let (mut e, report) = journal::replay(BufReader::new(f), |ev| {
            if let Event::Trade { seq, price, qty, taker_side, .. } = *ev {
                last = Some(price);
                trades.push_back(TradeRow { seq, price, qty, side: taker_side, ms: 0 });
                if trades.len() > 60 {
                    trades.pop_front();
                }
            }
        })
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
        if e.config().tick != cfg.engine.tick {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "konfigurasi jurnal berbeda dengan konfigurasi server; pindahkan jurnal lama",
            ));
        }
        eprintln!(
            "[pasar] jurnal diputar ulang: {} perintah, {} transaksi, hash kejadian {}, hash keadaan {} ({:.2} dtk)",
            report.commands,
            report.trades,
            hex(report.event_hash),
            hex(report.state_hash),
            t.elapsed().as_secs_f64()
        );
        let _ = &mut e;
        (e, report.commands, last, trades.into_iter().collect())
    } else {
        (Engine::with_capacity(cfg.engine, 1 << 14), 0, None, Vec::new())
    };
    let file = OpenOptions::new().create(true).append(true).open(&cfg.journal)?;
    let jw = JournalWriter::new(BufWriter::new(file), &cfg.engine, !exists)?;
    Ok((engine, replayed, last, trades, jw))
}

pub fn spawn(cfg: MarketConfig, rx: Receiver<Msg>) -> std::io::Result<()> {
    let (engine, replayed, last, trades, journal) = open_journal(&cfg)?;
    let mid = last.unwrap_or(cfg.start_price);
    let mut m = Market {
        rng: Rng::new(cfg.seed ^ now_ms()),
        mid: mid - mid % cfg.engine.tick,
        cfg,
        engine,
        journal,
        journal_dirty: false,
        trades: trades.into_iter().collect(),
        subs: Vec::new(),
        book_dirty: true,
        last_price: last,
        started_ms: now_ms(),
        replayed,
        buf: Vec::with_capacity(64),
    };
    std::thread::Builder::new().name("pasar".into()).spawn(move || m.run(rx))?;
    Ok(())
}

impl Market {
    fn run(&mut self, rx: Receiver<Msg>) {
        let bot_every = Duration::from_millis(220);
        let book_every = Duration::from_millis(120);
        let stats_every = Duration::from_secs(1);
        let (mut next_bot, mut next_book, mut next_stats) = (Instant::now(), Instant::now(), Instant::now());
        loop {
            let now = Instant::now();
            let wake = next_bot.min(next_book).min(next_stats);
            match rx.recv_timeout(wake.saturating_duration_since(now)) {
                Ok(msg) => self.handle(msg),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            let now = Instant::now();
            if self.cfg.bot && now >= next_bot {
                self.bot_step();
                next_bot = now + bot_every;
            }
            if now >= next_book {
                if self.book_dirty {
                    let msg = format!("event: book\ndata: {}\n\n", self.book_json(20));
                    self.broadcast(msg);
                    self.book_dirty = false;
                }
                if self.journal_dirty {
                    let _ = self.journal.flush();
                    self.journal_dirty = false;
                }
                next_book = now + book_every;
            }
            if now >= next_stats {
                let msg = format!("event: stats\ndata: {}\n\n", self.stats_json());
                self.broadcast(msg);
                next_stats = now + stats_every;
            }
        }
        let _ = self.journal.flush();
    }

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Command { cmd, reply } => {
                let r = self.execute(cmd, true);
                let _ = reply.try_send(r);
            }
            Msg::Snapshot { user, depth, reply } => {
                let _ = reply.try_send(self.snapshot_json(user, depth));
            }
            Msg::Subscribe(tx) => {
                let hello = format!("event: book\ndata: {}\n\n", self.book_json(20));
                if tx.try_send(hello.into()).is_ok() {
                    self.subs.push(tx);
                }
            }
            Msg::VerifyPoint { reply } => {
                let _ = self.journal.flush();
                self.journal_dirty = false;
                let _ = reply.try_send(VerifyPoint {
                    path: self.cfg.journal.clone(),
                    commands: self.engine.commands(),
                    event_hash: self.engine.event_hash(),
                    state_hash: self.engine.state_hash(),
                });
            }
        }
    }

    fn reference_price(&self) -> Price {
        self.last_price.unwrap_or(self.mid)
    }

    /// Jalankan satu perintah. Penolakan di lapisan server (pita harga) tidak masuk jurnal
    /// karena tidak pernah sampai ke mesin; penolakan oleh mesin masuk jurnal seperti biasa.
    fn execute(&mut self, cmd: Command, flush_now: bool) -> Result<Vec<Event>, String> {
        if let Command::Place(o) = cmd {
            if o.user >= crate::FIRST_HUMAN_USER
                && matches!(o.tif, Tif::Gtc | Tif::PostOnly)
                && self.engine.open_orders() >= self.cfg.max_total_open
            {
                return Err("BOOK_FULL: buku sedang penuh, coba lagi nanti atau pakai IOC".to_string());
            }
            if o.kind == OrderType::Limit && self.cfg.band_bps > 0 {
                let r = self.reference_price() as u128;
                let band = r * self.cfg.band_bps as u128 / 10_000;
                let p = o.price as u128;
                if p + band < r || p > r + band {
                    return Err(format!(
                        "PRICE_OUT_OF_BAND: harga limit harus dalam ±{}% dari harga acuan {}",
                        self.cfg.band_bps as f64 / 100.0,
                        r
                    ));
                }
            }
        }
        if self.engine.commands() >= self.cfg.max_journal_commands {
            self.rotate();
        }
        // Tulis ke jurnal dulu. Kalau gagal, perintah tidak dijalankan.
        self.journal.append(&cmd).map_err(|e| format!("JOURNAL_WRITE_FAILED: {e}"))?;
        if flush_now {
            self.journal.flush().map_err(|e| format!("JOURNAL_WRITE_FAILED: {e}"))?;
        } else {
            self.journal_dirty = true;
        }
        self.buf.clear();
        let mut buf = std::mem::take(&mut self.buf);
        self.engine.process(&cmd, &mut buf);
        let line = journal::encode(&cmd);
        let n = self.engine.commands();
        self.broadcast(format!("event: journal\ndata: {{\"n\":{n},\"line\":{}}}\n\n", json::string(&line)));
        let ms = now_ms();
        for e in &buf {
            match *e {
                Event::Trade { seq, price, qty, taker_side, .. } => {
                    self.last_price = Some(price);
                    self.trades.push_back(TradeRow { seq, price, qty, side: taker_side, ms });
                    if self.trades.len() > 60 {
                        self.trades.pop_front();
                    }
                    self.broadcast(format!(
                        "event: trade\ndata: {{\"seq\":{seq},\"price\":{price},\"qty\":{qty},\"side\":\"{}\",\"ms\":{ms}}}\n\n",
                        taker_side.name()
                    ));
                    self.book_dirty = true;
                }
                Event::Rested { .. } | Event::Cancelled { .. } | Event::Reduced { .. } => self.book_dirty = true,
                _ => {}
            }
        }
        let out = buf.clone();
        self.buf = buf;
        Ok(out)
    }

    /// Jurnal terlalu besar: simpan sebagai .prev dan mulai sesi baru dari buku kosong.
    fn rotate(&mut self) {
        let _ = self.journal.flush();
        let prev = self.cfg.journal.with_extension("prev.journal");
        let _ = fs::rename(&self.cfg.journal, &prev);
        match open_journal(&self.cfg) {
            Ok((engine, replayed, _, _, jw)) => {
                self.engine = engine;
                self.replayed = replayed;
                self.journal = jw;
                self.trades.clear();
                self.book_dirty = true;
                eprintln!("[pasar] jurnal dirotasi ke {}", prev.display());
                self.broadcast("event: reset\ndata: {}\n\n".to_string());
            }
            Err(e) => eprintln!("[pasar] gagal rotasi jurnal: {e}"),
        }
    }

    /// Bot market maker: pengguna 1-4 memasang kuotasi di sekitar harga tengah dan
    /// membatalkan yang lama; pengguna 5-8 sesekali menjadi taker. Semua lewat jurnal.
    fn bot_step(&mut self) {
        let tick = self.cfg.engine.tick;
        if let Some(p) = self.last_price {
            // Harga tengah perlahan mengikuti transaksi terakhir, plus sedikit acak.
            self.mid = (self.mid * 3 + p) / 4;
        }
        let drift = self.rng.below(5) as i64 - 2;
        self.mid = (self.mid as i64 + drift * tick as i64).max(tick as i64 * 100) as Price;
        self.mid -= self.mid % tick;

        let steps = 1 + self.rng.below(3);
        for _ in 0..steps {
            let roll = self.rng.below(100);
            let maker = 1 + self.rng.below(4) as UserId;
            let open = self.engine.orders_of(maker);
            let cmd = if roll < 20 && !open.is_empty() || open.len() >= 14 {
                // Batalkan kuotasi yang paling jauh dari harga tengah.
                let far = open.iter().max_by_key(|o| o.price.abs_diff(self.mid)).unwrap();
                Command::Cancel { user: maker, id: far.id }
            } else if roll < 32 {
                let taker = 5 + self.rng.below(4) as UserId;
                let side = if self.rng.chance(50) { Side::Buy } else { Side::Sell };
                let qty = self.rng.range(1, 40);
                if self.rng.chance(60) {
                    Command::Place(NewOrder {
                        user: taker,
                        side,
                        kind: OrderType::Market,
                        tif: Tif::Ioc,
                        price: 0,
                        qty,
                    })
                } else {
                    let off = self.rng.range(0, 4) * tick;
                    let price = match side {
                        Side::Buy => self.mid + off,
                        Side::Sell => self.mid - off,
                    };
                    Command::Place(NewOrder { user: taker, side, kind: OrderType::Limit, tif: Tif::Ioc, price, qty })
                }
            } else {
                let side = if self.rng.chance(50) { Side::Buy } else { Side::Sell };
                let off = (1 + (self.rng.below(24) + self.rng.below(24)) / 2) * tick;
                let price = match side {
                    Side::Buy => self.mid.saturating_sub(off),
                    Side::Sell => self.mid + off,
                };
                let qty = self.rng.range(2, 120);
                let tif = if self.rng.chance(30) { Tif::PostOnly } else { Tif::Gtc };
                Command::Place(NewOrder { user: maker, side, kind: OrderType::Limit, tif, price, qty })
            };
            let _ = self.execute(cmd, true);
        }
    }

    fn broadcast(&mut self, msg: String) {
        if self.subs.is_empty() {
            return;
        }
        let msg: Arc<str> = msg.into();
        // Pelanggan yang lambat (antriannya penuh) diputus, supaya satu klien tidak
        // bisa menahan thread pasar.
        self.subs.retain(|tx| match tx.try_send(msg.clone()) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => false,
        });
    }

    pub fn subscribers(&self) -> usize {
        self.subs.len()
    }

    fn book_json(&self, depth: usize) -> String {
        let (bids, asks) = self.engine.depth(depth);
        let rows = |v: &[DepthLevel]| {
            v.iter().map(|l| format!("[{},{},{}]", l.price, l.qty, l.orders)).collect::<Vec<_>>().join(",")
        };
        format!(
            "{{\"seq\":{},\"last\":{},\"bids\":[{}],\"asks\":[{}]}}",
            self.engine.seq(),
            self.last_price.map(|p| p.to_string()).unwrap_or_else(|| "null".into()),
            rows(&bids),
            rows(&asks)
        )
    }

    fn stats_json(&self) -> String {
        format!(
            "{{\"commands\":{},\"seq\":{},\"trades\":{},\"volume\":{},\"open_orders\":{},\"event_hash\":\"{}\",\
\"state_hash\":\"{}\",\"replayed\":{},\"uptime_s\":{},\"subscribers\":{}}}",
            self.engine.commands(),
            self.engine.seq(),
            self.engine.trades(),
            self.engine.volume(),
            self.engine.open_orders(),
            hex(self.engine.event_hash()),
            hex(self.engine.state_hash()),
            self.replayed,
            (now_ms() - self.started_ms) / 1000,
            self.subscribers()
        )
    }

    fn snapshot_json(&self, user: Option<UserId>, depth: usize) -> String {
        let trades = self
            .trades
            .iter()
            .rev()
            .take(40)
            .map(|t| {
                format!(
                    "{{\"seq\":{},\"price\":{},\"qty\":{},\"side\":\"{}\",\"ms\":{}}}",
                    t.seq,
                    t.price,
                    t.qty,
                    t.side.name(),
                    t.ms
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let mine = match user {
            Some(u) => {
                let rows = self
                    .engine
                    .orders_of(u)
                    .iter()
                    .map(|o| {
                        format!(
                            "{{\"id\":{},\"side\":\"{}\",\"price\":{},\"qty\":{}}}",
                            o.id,
                            o.side.name(),
                            o.price,
                            o.qty
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(",");
                format!("[{rows}]")
            }
            None => "null".into(),
        };
        let c = self.cfg.engine;
        format!(
            "{{\"market\":{{\"pair\":{},\"tick\":{},\"max_qty\":{},\"max_open\":{},\"lot_decimals\":{},\"band_bps\":{}}},\
\"book\":{},\"trades\":[{}],\"stats\":{},\"orders\":{}}}",
            json::string(&self.cfg.pair),
            c.tick,
            c.max_qty,
            c.max_open_per_user,
            self.cfg.lot_decimals,
            self.cfg.band_bps,
            self.book_json(depth),
            trades,
            self.stats_json(),
            mine
        )
    }
}

/// Ubah kejadian jadi JSON untuk respons API.
pub fn event_json(e: &Event) -> String {
    match *e {
        Event::Accepted { seq, id, order } => format!(
            "{{\"seq\":{seq},\"type\":\"accepted\",\"id\":{id},\"side\":\"{}\",\"order_type\":\"{}\",\"tif\":\"{}\",\"price\":{},\"qty\":{}}}",
            order.side.name(),
            order.kind.name(),
            order.tif.code(),
            order.price,
            order.qty
        ),
        Event::Rejected { seq, id, reason, .. } => {
            format!("{{\"seq\":{seq},\"type\":\"rejected\",\"id\":{id},\"reason\":\"{}\"}}", reason.code())
        }
        Event::Trade { seq, maker, taker, taker_side, price, qty, maker_left, taker_left, .. } => format!(
            "{{\"seq\":{seq},\"type\":\"trade\",\"maker\":{maker},\"taker\":{taker},\"side\":\"{}\",\"price\":{price},\"qty\":{qty},\"maker_left\":{maker_left},\"taker_left\":{taker_left}}}",
            taker_side.name()
        ),
        Event::Rested { seq, id, side, price, qty } => format!(
            "{{\"seq\":{seq},\"type\":\"rested\",\"id\":{id},\"side\":\"{}\",\"price\":{price},\"qty\":{qty}}}",
            side.name()
        ),
        Event::Cancelled { seq, id, left, reason, .. } => format!(
            "{{\"seq\":{seq},\"type\":\"cancelled\",\"id\":{id},\"left\":{left},\"reason\":\"{}\"}}",
            reason.code()
        ),
        Event::Reduced { seq, id, qty, .. } => format!("{{\"seq\":{seq},\"type\":\"reduced\",\"id\":{id},\"qty\":{qty}}}"),
    }
}

pub type MarketTx = Sender<Msg>;
