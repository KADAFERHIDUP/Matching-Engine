//! Jurnal perintah: satu perintah per baris, teks biasa, mudah dibaca dan di-diff.
//!
//! ```text
//! # matching-engine journal v1 tick=10000 max_qty=100000 max_open=50
//! P 7 B L GTC 1500000000 25        pasang: user sisi tipe tif harga qty
//! C 7 42                           batal:  user id
//! R 7 42 10                        kurangi: user id qty-baru
//! ```
//!
//! Jurnal hanya menyimpan **masukan**. Keluaran (kejadian, transaksi, buku) selalu bisa
//! dibangun ulang dengan memutar jurnal di mesin baru, dan hasilnya identik bit per bit.

use std::io::{self, BufRead, Write};

use crate::engine::{Config, Engine};
use crate::types::*;

pub const HEADER: &str = "# matching-engine journal v1";

pub fn header(cfg: &Config) -> String {
    format!("{HEADER} tick={} max_qty={} max_open={}", cfg.tick, cfg.max_qty, cfg.max_open_per_user)
}

/// Baca konfigurasi dari baris header. Kunci yang tidak dikenal diabaikan.
pub fn parse_header(line: &str) -> Option<Config> {
    let rest = line.strip_prefix(HEADER)?;
    let mut cfg = Config::default();
    for part in rest.split_whitespace() {
        let (k, v) = part.split_once('=')?;
        let v: u64 = v.parse().ok()?;
        match k {
            "tick" if v > 0 => cfg.tick = v,
            "tick" => return None,
            "max_qty" => cfg.max_qty = v,
            "max_open" => cfg.max_open_per_user = u32::try_from(v).ok()?,
            _ => {}
        }
    }
    Some(cfg)
}

pub fn encode(cmd: &Command) -> String {
    match *cmd {
        Command::Place(o) => {
            format!("P {} {} {} {} {} {}", o.user, o.side.code(), o.kind.code(), o.tif.code(), o.price, o.qty)
        }
        Command::Cancel { user, id } => format!("C {user} {id}"),
        Command::Reduce { user, id, qty } => format!("R {user} {id} {qty}"),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct ParseError {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "baris {}: {}", self.line, self.message)
    }
}

pub fn decode(s: &str) -> Result<Command, String> {
    let p: Vec<&str> = s.split_whitespace().collect();
    let num = |i: usize| -> Result<u64, String> {
        p.get(i)
            .ok_or_else(|| "kolom kurang".to_string())?
            .parse::<u64>()
            .map_err(|_| format!("angka tidak valid: {}", p[i]))
    };
    let user =
        |i: usize| -> Result<UserId, String> { u32::try_from(num(i)?).map_err(|_| "user terlalu besar".to_string()) };
    match p.first().copied() {
        Some("P") if p.len() == 7 => Ok(Command::Place(NewOrder {
            user: user(1)?,
            side: Side::parse(p[2]).ok_or("sisi tidak valid")?,
            kind: OrderType::parse(p[3]).ok_or("tipe tidak valid")?,
            tif: Tif::parse(p[4]).ok_or("tif tidak valid")?,
            price: num(5)?,
            qty: num(6)?,
        })),
        Some("C") if p.len() == 3 => Ok(Command::Cancel { user: user(1)?, id: num(2)? }),
        Some("R") if p.len() == 4 => Ok(Command::Reduce { user: user(1)?, id: num(2)?, qty: num(3)? }),
        _ => Err(format!("perintah tidak dikenal: {s}")),
    }
}

/// Hasil memutar ulang jurnal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayReport {
    pub commands: u64,
    pub events: u64,
    pub trades: u64,
    pub seq: Seq,
    pub event_hash: u64,
    pub state_hash: u64,
}

/// Putar ulang jurnal dari pembaca mana pun. Baris kosong dan komentar dilewati,
/// kecuali header di baris pertama yang menentukan konfigurasi pasar.
pub fn replay<R: BufRead>(reader: R, mut on_event: impl FnMut(&Event)) -> Result<(Engine, ReplayReport), ParseError> {
    let mut engine: Option<Engine> = None;
    let mut events = 0u64;
    let mut buf = Vec::with_capacity(16);
    for (i, line) in reader.lines().enumerate() {
        let line = line.map_err(|e| ParseError { line: i + 1, message: e.to_string() })?;
        let t = line.trim();
        if i == 0 && t.starts_with(HEADER) {
            let cfg = parse_header(t).ok_or(ParseError { line: 1, message: "header tidak valid".into() })?;
            engine = Some(Engine::new(cfg));
            continue;
        }
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let cmd = decode(t).map_err(|message| ParseError { line: i + 1, message })?;
        let e = engine.get_or_insert_with(|| Engine::new(Config::default()));
        buf.clear();
        e.process(&cmd, &mut buf);
        events += buf.len() as u64;
        buf.iter().for_each(&mut on_event);
    }
    let e = engine.unwrap_or_else(|| Engine::new(Config::default()));
    let report = ReplayReport {
        commands: e.commands(),
        events,
        trades: e.trades(),
        seq: e.seq(),
        event_hash: e.event_hash(),
        state_hash: e.state_hash(),
    };
    Ok((e, report))
}

/// Penulis jurnal ke file atau buffer mana pun.
pub struct JournalWriter<W: Write> {
    out: W,
}

impl<W: Write> JournalWriter<W> {
    pub fn new(mut out: W, cfg: &Config, write_header: bool) -> io::Result<Self> {
        if write_header {
            writeln!(out, "{}", header(cfg))?;
        }
        Ok(JournalWriter { out })
    }
    pub fn append(&mut self, cmd: &Command) -> io::Result<()> {
        writeln!(self.out, "{}", encode(cmd))
    }
    pub fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
    pub fn into_inner(self) -> W {
        self.out
    }
}
