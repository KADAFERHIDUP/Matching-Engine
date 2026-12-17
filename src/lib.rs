//! # matching-engine
//!
//! Mesin pencocokan order book untuk bursa aset kripto, ditulis dengan Rust standar
//! tanpa dependensi luar.
//!
//! - Prioritas harga lalu waktu, harga transaksi = harga maker.
//! - Tipe order: limit dan market; time in force GTC, IOC, FOK, dan post-only.
//! - Pembatalan, pengurangan kuantitas tanpa kehilangan antrian, pencegahan self-trade.
//! - Jurnal perintah yang bisa diputar ulang dengan hasil identik (dibuktikan dengan hash).
//!
//! ```
//! use matching_engine::{Engine, Config, Command, NewOrder, Side, OrderType, Tif, Event};
//!
//! let mut e = Engine::new(Config::default());
//! let mut out = Vec::new();
//! let jual = NewOrder { user: 1, side: Side::Sell, kind: OrderType::Limit, tif: Tif::Gtc, price: 100, qty: 5 };
//! let beli = NewOrder { user: 2, side: Side::Buy, kind: OrderType::Market, tif: Tif::Ioc, price: 0, qty: 3 };
//! e.process(&Command::Place(jual), &mut out);
//! e.process(&Command::Place(beli), &mut out);
//! assert!(out.iter().any(|ev| matches!(ev, Event::Trade { price: 100, qty: 3, .. })));
//! assert_eq!(e.best_ask(), Some(100));
//! ```

pub mod engine;
pub mod hash;
pub mod journal;
pub mod rng;
pub mod types;
pub mod workload;

pub use engine::{Config, DepthLevel, Engine, Resting};
pub use types::*;
