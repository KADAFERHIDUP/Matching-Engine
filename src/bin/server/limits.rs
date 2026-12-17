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
}

impl Bucket {
    /// (kapasitas, isi ulang per detik)
    fn spec(self) -> (f64, f64) {
        match self {
            Bucket::Read => (60.0, 20.0),
            Bucket::Write => (30.0, 10.0),
            Bucket::Session => (5.0, 0.2),
            Bucket::Stream => (6.0, 0.2),
            Bucket::Heavy => (2.0, 0.05),
        }
    }
}

/// (token tersisa, terakhir diisi) per (IP, ember), plus waktu pembersihan terakhir.
type Buckets = (HashMap<(IpAddr, Bucket), (f64, Instant)>, Instant);

pub struct RateLimiter {
    inner: Mutex<Buckets>,
}

impl RateLimiter {
    pub fn new() -> Self {
        RateLimiter { inner: Mutex::new((HashMap::new(), Instant::now())) }
    }

    pub fn allow(&self, ip: IpAddr, b: Bucket) -> bool {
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
        let e = map.entry((ip, b)).or_insert((cap, now));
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
