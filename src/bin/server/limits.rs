//! Pembatas laju per alamat IP (token bucket). Setiap jenis permintaan punya ember sendiri,
//! jadi membaca buku tidak menghabiskan jatah memasang order, dan sebaliknya.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Bucket {
    Read,
    Write,
    Session,
    Stream,
    Heavy,
    /// Per pengguna (sesi), bukan per IP: tetap adil walau banyak pengunjung terlihat
    /// dari satu alamat, misalnya di belakang proxy hosting atau NAT kampus.
    Order,
}

/// Kunci ember: alamat IP, atau nomor pengguna untuk permintaan yang sudah punya sesi.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Key {
    Ip(IpAddr),
    User(u32),
}

impl From<IpAddr> for Key {
    fn from(ip: IpAddr) -> Self {
        Key::Ip(ip)
    }
}

impl Bucket {
    /// (kapasitas, isi ulang per detik)
    fn spec(self) -> (f64, f64) {
        match self {
            // Batas per IP sengaja longgar: kalau proxy hosting membuat banyak pengunjung
            // tampak dari satu IP, mereka tidak saling mengunci. Batas ketat ada di Order.
            Bucket::Read => (240.0, 80.0),
            Bucket::Write => (120.0, 40.0),
            Bucket::Session => (30.0, 2.0),
            Bucket::Stream => (40.0, 2.0),
            Bucket::Heavy => (4.0, 0.1),
            Bucket::Order => (20.0, 5.0),
        }
    }
}

/// (token tersisa, terakhir diisi) per (kunci, ember), plus waktu pembersihan terakhir.
type Buckets = (HashMap<(Key, Bucket), (f64, Instant)>, Instant);

pub struct RateLimiter {
    inner: Mutex<Buckets>,
}

impl RateLimiter {
    pub fn new() -> Self {
        RateLimiter { inner: Mutex::new((HashMap::new(), Instant::now())) }
    }

    pub fn allow(&self, key: impl Into<Key>, b: Bucket) -> bool {
        let key = key.into();
        let (cap, rate) = b.spec();
        let now = Instant::now();
        let mut g = self.inner.lock().unwrap();
        let (map, last_sweep) = &mut *g;
        // Bersihkan ember yang sudah penuh lagi supaya peta tidak tumbuh tanpa batas.
        if now.duration_since(*last_sweep).as_secs() >= 60 || map.len() > 100_000 {
            map.retain(|(_, b), (tokens, t)| {
                let (cap, rate) = b.spec();
                (*tokens + now.duration_since(*t).as_secs_f64() * rate) < cap
            });
            *last_sweep = now;
        }
        let e = map.entry((key, b)).or_insert((cap, now));
        e.0 = (e.0 + now.duration_since(e.1).as_secs_f64() * rate).min(cap);
        e.1 = now;
        if e.0 >= 1.0 {
            e.0 -= 1.0;
            true
        } else {
            false
        }
    }
}
