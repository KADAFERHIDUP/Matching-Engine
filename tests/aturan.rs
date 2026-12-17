//! Tes aturan pencocokan, satu perilaku per tes.

use matching_engine::*;

fn eng() -> Engine {
    Engine::new(Config { tick: 10, max_qty: 1_000, max_open_per_user: 0 })
}

fn lim(user: UserId, side: Side, price: Price, qty: Qty) -> Command {
    Command::Place(NewOrder { user, side, kind: OrderType::Limit, tif: Tif::Gtc, price, qty })
}
fn with_tif(user: UserId, side: Side, price: Price, qty: Qty, tif: Tif) -> Command {
    Command::Place(NewOrder { user, side, kind: OrderType::Limit, tif, price, qty })
}
fn mkt(user: UserId, side: Side, qty: Qty, tif: Tif) -> Command {
    Command::Place(NewOrder { user, side, kind: OrderType::Market, tif, price: 0, qty })
}

fn run(e: &mut Engine, c: Command) -> Vec<Event> {
    let mut out = Vec::new();
    e.process(&c, &mut out);
    e.check_invariants().unwrap();
    out
}

fn trades(ev: &[Event]) -> Vec<(OrderId, Price, Qty)> {
    ev.iter()
        .filter_map(|e| match *e {
            Event::Trade { maker, price, qty, .. } => Some((maker, price, qty)),
            _ => None,
        })
        .collect()
}

fn id_of(ev: &[Event]) -> OrderId {
    ev.iter()
        .find_map(|e| match *e {
            Event::Accepted { id, .. } => Some(id),
            _ => None,
        })
        .expect("order diterima")
}

fn rejected(ev: &[Event]) -> Option<RejectReason> {
    ev.iter().find_map(|e| match *e {
        Event::Rejected { reason, .. } => Some(reason),
        _ => None,
    })
}

#[test]
fn limit_tanpa_lawan_masuk_buku() {
    let mut e = eng();
    let ev = run(&mut e, lim(1, Side::Buy, 100, 5));
    assert!(matches!(ev[1], Event::Rested { price: 100, qty: 5, .. }));
    assert_eq!(e.best_bid(), Some(100));
    assert_eq!(e.best_ask(), None);
}

#[test]
fn harga_terbaik_dicocokkan_lebih_dulu() {
    let mut e = eng();
    let a = id_of(&run(&mut e, lim(1, Side::Sell, 120, 5)));
    let b = id_of(&run(&mut e, lim(1, Side::Sell, 110, 5)));
    let ev = run(&mut e, lim(2, Side::Buy, 120, 7));
    assert_eq!(trades(&ev), vec![(b, 110, 5), (a, 120, 2)]);
}

#[test]
fn di_harga_sama_yang_lebih_dulu_menang() {
    let mut e = eng();
    let first = id_of(&run(&mut e, lim(1, Side::Sell, 100, 3)));
    let second = id_of(&run(&mut e, lim(3, Side::Sell, 100, 3)));
    let ev = run(&mut e, lim(2, Side::Buy, 100, 4));
    assert_eq!(trades(&ev), vec![(first, 100, 3), (second, 100, 1)]);
}

#[test]
fn harga_transaksi_adalah_harga_maker() {
    let mut e = eng();
    run(&mut e, lim(1, Side::Sell, 100, 3));
    let ev = run(&mut e, lim(2, Side::Buy, 150, 3));
    assert_eq!(trades(&ev)[0].1, 100);
}

#[test]
fn sisa_gtc_masuk_buku_setelah_transaksi() {
    let mut e = eng();
    run(&mut e, lim(1, Side::Sell, 100, 3));
    let ev = run(&mut e, lim(2, Side::Buy, 100, 5));
    assert!(ev.iter().any(|x| matches!(x, Event::Rested { qty: 2, price: 100, .. })));
    assert_eq!(e.best_bid(), Some(100));
    assert_eq!(e.best_ask(), None);
}

#[test]
fn market_menyapu_beberapa_level_lalu_sisanya_batal() {
    let mut e = eng();
    run(&mut e, lim(1, Side::Sell, 100, 2));
    run(&mut e, lim(1, Side::Sell, 200, 2));
    let ev = run(&mut e, mkt(2, Side::Buy, 10, Tif::Ioc));
    assert_eq!(trades(&ev).iter().map(|t| t.2).sum::<u64>(), 4);
    assert!(ev.iter().any(|x| matches!(x, Event::Cancelled { left: 6, reason: CancelReason::Unfilled, .. })));
    assert_eq!(e.open_orders(), 0);
}

#[test]
fn market_harus_ioc_atau_fok_dan_tanpa_harga() {
    let mut e = eng();
    assert_eq!(rejected(&run(&mut e, mkt(2, Side::Buy, 1, Tif::Gtc))), Some(RejectReason::MarketNeedsIocOrFok));
    let bad = Command::Place(NewOrder {
        user: 2,
        side: Side::Buy,
        kind: OrderType::Market,
        tif: Tif::Ioc,
        price: 10,
        qty: 1,
    });
    assert_eq!(rejected(&run(&mut e, bad)), Some(RejectReason::MarketHasPrice));
}

#[test]
fn ioc_tidak_pernah_tinggal_di_buku() {
    let mut e = eng();
    run(&mut e, lim(1, Side::Sell, 100, 2));
    let ev = run(&mut e, with_tif(2, Side::Buy, 100, 5, Tif::Ioc));
    assert_eq!(trades(&ev).len(), 1);
    assert!(ev.iter().any(|x| matches!(x, Event::Cancelled { left: 3, .. })));
    assert_eq!(e.best_bid(), None);
}

#[test]
fn fok_terisi_penuh_atau_tidak_sama_sekali() {
    let mut e = eng();
    run(&mut e, lim(1, Side::Sell, 100, 2));
    run(&mut e, lim(3, Side::Sell, 110, 2));
    let hash = e.state_hash();
    // Butuh 5, yang tersedia sampai harga 110 hanya 4: ditolak, buku tidak berubah sedikit pun.
    let ev = run(&mut e, with_tif(2, Side::Buy, 110, 5, Tif::Fok));
    assert_eq!(rejected(&ev), Some(RejectReason::FokNotFillable));
    assert!(trades(&ev).is_empty());
    assert_eq!(e.open_orders(), 2);
    assert_ne!(e.state_hash(), hash, "seq tetap naik karena penolakan juga kejadian");
    // Butuh 4: terisi penuh di dua level.
    let ev = run(&mut e, with_tif(2, Side::Buy, 110, 4, Tif::Fok));
    assert_eq!(trades(&ev).iter().map(|t| t.2).sum::<u64>(), 4);
    assert_eq!(e.open_orders(), 0);
}

#[test]
fn fok_menghormati_batas_harga() {
    let mut e = eng();
    run(&mut e, lim(1, Side::Sell, 100, 2));
    run(&mut e, lim(1, Side::Sell, 200, 10));
    let ev = run(&mut e, with_tif(2, Side::Buy, 150, 5, Tif::Fok));
    assert_eq!(rejected(&ev), Some(RejectReason::FokNotFillable));
}

#[test]
fn post_only_ditolak_kalau_akan_langsung_cocok() {
    let mut e = eng();
    run(&mut e, lim(1, Side::Sell, 100, 2));
    let ev = run(&mut e, with_tif(2, Side::Buy, 100, 1, Tif::PostOnly));
    assert_eq!(rejected(&ev), Some(RejectReason::PostOnlyWouldCross));
    let ev = run(&mut e, with_tif(2, Side::Buy, 90, 1, Tif::PostOnly));
    assert!(ev.iter().any(|x| matches!(x, Event::Rested { price: 90, .. })));
}

#[test]
fn harga_harus_kelipatan_tick() {
    let mut e = eng();
    assert_eq!(rejected(&run(&mut e, lim(1, Side::Buy, 105, 1))), Some(RejectReason::PriceNotOnTick));
    assert_eq!(rejected(&run(&mut e, lim(1, Side::Buy, 0, 1))), Some(RejectReason::InvalidPrice));
    assert_eq!(rejected(&run(&mut e, lim(1, Side::Buy, 100, 0))), Some(RejectReason::InvalidQty));
    assert_eq!(rejected(&run(&mut e, lim(1, Side::Buy, 100, 1_001))), Some(RejectReason::QtyTooLarge));
}

#[test]
fn self_trade_membatalkan_sisa_order_baru() {
    let mut e = eng();
    let other = id_of(&run(&mut e, lim(2, Side::Sell, 100, 1)));
    let own = id_of(&run(&mut e, lim(1, Side::Sell, 100, 5)));
    let ev = run(&mut e, lim(1, Side::Buy, 100, 4));
    // Terisi 1 dari pengguna lain, lalu berhenti di order milik sendiri.
    assert_eq!(trades(&ev), vec![(other, 100, 1)]);
    assert!(ev.iter().any(|x| matches!(x, Event::Cancelled { left: 3, reason: CancelReason::SelfTrade, .. })));
    assert_eq!(e.order(own).unwrap().qty, 5, "order lama milik sendiri tidak tersentuh");
}

#[test]
fn hanya_pemilik_yang_bisa_membatalkan() {
    let mut e = eng();
    let id = id_of(&run(&mut e, lim(1, Side::Buy, 100, 5)));
    assert_eq!(rejected(&run(&mut e, Command::Cancel { user: 2, id })), Some(RejectReason::NotOwner));
    assert_eq!(rejected(&run(&mut e, Command::Cancel { user: 1, id: 999 })), Some(RejectReason::UnknownOrder));
    let ev = run(&mut e, Command::Cancel { user: 1, id });
    assert!(matches!(ev[0], Event::Cancelled { left: 5, reason: CancelReason::User, .. }));
    assert_eq!(e.best_bid(), None);
    // Membatalkan dua kali ditolak.
    assert_eq!(rejected(&run(&mut e, Command::Cancel { user: 1, id })), Some(RejectReason::UnknownOrder));
}

#[test]
fn reduce_tidak_menghilangkan_antrian() {
    let mut e = eng();
    let first = id_of(&run(&mut e, lim(1, Side::Sell, 100, 10)));
    run(&mut e, lim(3, Side::Sell, 100, 10));
    run(&mut e, Command::Reduce { user: 1, id: first, qty: 2 });
    let ev = run(&mut e, lim(2, Side::Buy, 100, 3));
    assert_eq!(trades(&ev)[0], (first, 100, 2), "order yang dikurangi tetap terdepan");
    assert_eq!(
        rejected(&run(&mut e, Command::Reduce { user: 3, id: first + 1, qty: 50 })),
        Some(RejectReason::ReduceNotSmaller)
    );
}

#[test]
fn batas_order_terbuka_per_pengguna() {
    let mut e = Engine::new(Config { tick: 1, max_qty: 100, max_open_per_user: 2 });
    run(&mut e, lim(1, Side::Buy, 10, 1));
    run(&mut e, lim(1, Side::Buy, 11, 1));
    assert_eq!(rejected(&run(&mut e, lim(1, Side::Buy, 12, 1))), Some(RejectReason::TooManyOpenOrders));
    // IOC tetap boleh karena tidak akan tinggal di buku.
    assert_eq!(rejected(&run(&mut e, with_tif(1, Side::Buy, 12, 1, Tif::Ioc))), None);
    // Setelah satu terisi, slot kembali.
    run(&mut e, lim(2, Side::Sell, 11, 1));
    assert_eq!(rejected(&run(&mut e, lim(1, Side::Buy, 12, 1))), None);
}

#[test]
fn nomor_urut_kejadian_selalu_naik_tanpa_celah() {
    let mut e = eng();
    let mut all = Vec::new();
    for c in [
        lim(1, Side::Sell, 100, 5),
        lim(2, Side::Buy, 100, 2),
        mkt(3, Side::Buy, 9, Tif::Ioc),
        lim(1, Side::Buy, 105, 1),
    ] {
        e.process(&c, &mut all);
    }
    for (i, ev) in all.iter().enumerate() {
        assert_eq!(ev.seq(), i as u64 + 1);
    }
}
