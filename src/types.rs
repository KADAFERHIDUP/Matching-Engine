//! Tipe dasar. Harga dan kuantitas selalu bilangan bulat: harga dalam satuan rupiah,
//! kuantitas dalam lot. Tidak ada floating point di jalur pencocokan.

pub type OrderId = u64;
pub type UserId = u32;
pub type Price = u64;
pub type Qty = u64;
pub type Seq = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Buy,
    Sell,
}

impl Side {
    pub fn opposite(self) -> Side {
        match self {
            Side::Buy => Side::Sell,
            Side::Sell => Side::Buy,
        }
    }
    pub fn code(self) -> &'static str {
        match self {
            Side::Buy => "B",
            Side::Sell => "S",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Side::Buy => "buy",
            Side::Sell => "sell",
        }
    }
    pub fn parse(s: &str) -> Option<Side> {
        match s {
            "B" | "buy" | "BUY" => Some(Side::Buy),
            "S" | "sell" | "SELL" => Some(Side::Sell),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderType {
    Limit,
    Market,
}

impl OrderType {
    pub fn code(self) -> &'static str {
        match self {
            OrderType::Limit => "L",
            OrderType::Market => "M",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            OrderType::Limit => "limit",
            OrderType::Market => "market",
        }
    }
    pub fn parse(s: &str) -> Option<OrderType> {
        match s {
            "L" | "limit" | "LIMIT" => Some(OrderType::Limit),
            "M" | "market" | "MARKET" => Some(OrderType::Market),
            _ => None,
        }
    }
}

/// Time in force.
/// - `Gtc`: sisa yang tidak cocok masuk ke buku.
/// - `Ioc`: cocokkan sebisanya, sisanya dibatalkan.
/// - `Fok`: harus terisi penuh sekaligus, kalau tidak bisa ditolak tanpa transaksi apa pun.
/// - `PostOnly`: hanya boleh masuk buku sebagai maker; ditolak kalau akan langsung cocok.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tif {
    Gtc,
    Ioc,
    Fok,
    PostOnly,
}

impl Tif {
    pub fn code(self) -> &'static str {
        match self {
            Tif::Gtc => "GTC",
            Tif::Ioc => "IOC",
            Tif::Fok => "FOK",
            Tif::PostOnly => "POST",
        }
    }
    pub fn parse(s: &str) -> Option<Tif> {
        match s {
            "GTC" | "gtc" => Some(Tif::Gtc),
            "IOC" | "ioc" => Some(Tif::Ioc),
            "FOK" | "fok" => Some(Tif::Fok),
            "POST" | "post" | "post_only" | "POST_ONLY" => Some(Tif::PostOnly),
            _ => None,
        }
    }
}

/// Order baru dari klien. ID diberikan oleh mesin, bukan klien, supaya tidak pernah dipakai ulang.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NewOrder {
    pub user: UserId,
    pub side: Side,
    pub kind: OrderType,
    pub tif: Tif,
    /// Harga batas. Wajib 0 untuk market order.
    pub price: Price,
    pub qty: Qty,
}

/// Semua masukan ke mesin. Jurnal hanya berisi perintah ini, dan memutar ulang perintah
/// yang sama selalu menghasilkan kejadian dan keadaan yang sama persis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Place(NewOrder),
    Cancel {
        user: UserId,
        id: OrderId,
    },
    /// Mengurangi kuantitas order yang sedang di buku. Prioritas waktu tetap dipertahankan.
    /// Menaikkan kuantitas tidak diizinkan: batalkan lalu pasang order baru.
    Reduce {
        user: UserId,
        id: OrderId,
        qty: Qty,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RejectReason {
    InvalidQty,
    QtyTooLarge,
    InvalidPrice,
    PriceNotOnTick,
    MarketNeedsIocOrFok,
    MarketHasPrice,
    PostOnlyWouldCross,
    FokNotFillable,
    TooManyOpenOrders,
    UnknownOrder,
    NotOwner,
    ReduceNotSmaller,
}

impl RejectReason {
    pub fn code(self) -> &'static str {
        match self {
            RejectReason::InvalidQty => "INVALID_QTY",
            RejectReason::QtyTooLarge => "QTY_TOO_LARGE",
            RejectReason::InvalidPrice => "INVALID_PRICE",
            RejectReason::PriceNotOnTick => "PRICE_NOT_ON_TICK",
            RejectReason::MarketNeedsIocOrFok => "MARKET_NEEDS_IOC_OR_FOK",
            RejectReason::MarketHasPrice => "MARKET_HAS_PRICE",
            RejectReason::PostOnlyWouldCross => "POST_ONLY_WOULD_CROSS",
            RejectReason::FokNotFillable => "FOK_NOT_FILLABLE",
            RejectReason::TooManyOpenOrders => "TOO_MANY_OPEN_ORDERS",
            RejectReason::UnknownOrder => "UNKNOWN_ORDER",
            RejectReason::NotOwner => "NOT_OWNER",
            RejectReason::ReduceNotSmaller => "REDUCE_NOT_SMALLER",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelReason {
    /// Dibatalkan pemiliknya.
    User,
    /// Sisa IOC atau market order yang tidak menemukan lawan.
    Unfilled,
    /// Pencegahan self-trade: order yang masuk akan bertemu order milik sendiri,
    /// jadi sisa order yang masuk dibatalkan (cancel newest).
    SelfTrade,
}

impl CancelReason {
    pub fn code(self) -> &'static str {
        match self {
            CancelReason::User => "USER",
            CancelReason::Unfilled => "UNFILLED",
            CancelReason::SelfTrade => "SELF_TRADE",
        }
    }
}

/// Keluaran mesin. Setiap kejadian punya nomor urut global yang naik terus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Accepted {
        seq: Seq,
        id: OrderId,
        order: NewOrder,
    },
    Rejected {
        seq: Seq,
        /// 0 kalau penolakan terjadi sebelum ID diberikan.
        id: OrderId,
        user: UserId,
        reason: RejectReason,
    },
    Trade {
        seq: Seq,
        maker: OrderId,
        taker: OrderId,
        maker_user: UserId,
        taker_user: UserId,
        taker_side: Side,
        price: Price,
        qty: Qty,
        maker_left: Qty,
        taker_left: Qty,
    },
    Rested {
        seq: Seq,
        id: OrderId,
        side: Side,
        price: Price,
        qty: Qty,
    },
    Cancelled {
        seq: Seq,
        id: OrderId,
        user: UserId,
        left: Qty,
        reason: CancelReason,
    },
    Reduced {
        seq: Seq,
        id: OrderId,
        user: UserId,
        qty: Qty,
    },
}

impl Event {
    pub fn seq(&self) -> Seq {
        match *self {
            Event::Accepted { seq, .. }
            | Event::Rejected { seq, .. }
            | Event::Trade { seq, .. }
            | Event::Rested { seq, .. }
            | Event::Cancelled { seq, .. }
            | Event::Reduced { seq, .. } => seq,
        }
    }
}
