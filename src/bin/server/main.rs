//! Server HTTP untuk matching engine: REST API, data pasar real-time (Server-Sent Events),
//! berkas statis untuk konsol web, dan bukti replay jurnal.
//!
//! Konfigurasi lewat variabel lingkungan (semua punya nilai bawaan):
//!
//! | Variabel          | Bawaan                     | Arti                                      |
//! |-------------------|----------------------------|-------------------------------------------|
//! | `PORT`            | 8080                       | port HTTP                                 |
//! | `DATA_DIR`        | ./data                     | folder jurnal                             |
//! | `STATIC_DIR`      | ./docs                     | folder konsol web                         |
//! | `PAIR`            | BTC/IDR                    | nama pasar                                |
//! | `TICK`            | 10000                      | kelipatan harga                           |
//! | `START_PRICE`     | 1500000000                 | harga awal bot kalau jurnal kosong        |
//! | `MAX_QTY`         | 100000                     | kuantitas maksimum per order (lot)        |
//! | `MAX_OPEN`        | 50                         | order terbuka maksimum per pengguna       |
//! | `MAX_TOTAL_OPEN`  | 20000                      | order terbuka maksimum seluruh pengguna   |
//! | `BAND_BPS`        | 500                        | pita harga limit, basis poin (500 = 5%)   |
//! | `BOT`             | 1                          | 0 untuk mematikan bot market maker        |
//! | `ALLOWED_ORIGINS` | (kosong)                   | origin lain yang boleh memanggil API      |
//! | `TRUST_PROXY`     | 0                          | 1 kalau di belakang reverse proxy         |

mod http;
mod json;
mod limits;
mod market;

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use matching_engine::hash::hex;
use matching_engine::journal;
use matching_engine::*;

use http::{read_request, write_response, ReadError, Request, Response};
use json::Value;
use limits::{Bucket, Key, RateLimiter};
use market::{MarketConfig, MarketTx, Msg};

const MAX_CONNECTIONS: usize = 256;
const MAX_STREAMS: usize = 200;
const FIRST_HUMAN_USER: UserId = 1000;
const MAX_SESSIONS: usize = 20_000;

struct Sessions {
    by_token: HashMap<String, (UserId, Instant)>,
    next_user: UserId,
}

struct App {
    market: Mutex<MarketTx>,
    sessions: Mutex<Sessions>,
    static_dir: PathBuf,
    allowed_origins: Vec<String>,
    trust_proxy: bool,
    limiter: RateLimiter,
    connections: AtomicUsize,
    streams: AtomicUsize,
    last_verify: Mutex<Option<Instant>>,
    lot_decimals: u32,
}

fn env<T: std::str::FromStr>(k: &str, d: T) -> T {
    std::env::var(k).ok().and_then(|v| v.replace('_', "").parse().ok()).unwrap_or(d)
}

fn main() {
    let port: u16 = env("PORT", 8080);
    let data = PathBuf::from(std::env::var("DATA_DIR").unwrap_or_else(|_| "data".into()));
    let pair = std::env::var("PAIR").unwrap_or_else(|_| "BTC/IDR".into());
    let slug: String =
        pair.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let cfg = MarketConfig {
        engine: Config {
            tick: env("TICK", 10_000),
            max_qty: env("MAX_QTY", 100_000),
            max_open_per_user: env("MAX_OPEN", 50),
        },
        pair,
        lot_decimals: env("LOT_DECIMALS", 4),
        journal: data.join(format!("{slug}.journal")),
        bot: env("BOT", 1u8) == 1,
        seed: env("SEED", 20_261_217),
        start_price: env("START_PRICE", 1_500_000_000),
        band_bps: env("BAND_BPS", 500),
        max_total_open: env("MAX_TOTAL_OPEN", 20_000),
        max_journal_commands: env("MAX_JOURNAL", 3_000_000),
    };
    let lot_decimals = cfg.lot_decimals;
    let (tx, rx) = mpsc::channel();
    if let Err(e) = market::spawn(cfg, rx) {
        eprintln!("[server] gagal menyiapkan pasar: {e}");
        std::process::exit(1);
    }
    let app = Arc::new(App {
        market: Mutex::new(tx),
        sessions: Mutex::new(Sessions { by_token: HashMap::new(), next_user: FIRST_HUMAN_USER }),
        static_dir: PathBuf::from(std::env::var("STATIC_DIR").unwrap_or_else(|_| "docs".into())),
        allowed_origins: std::env::var("ALLOWED_ORIGINS")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        trust_proxy: env("TRUST_PROXY", 0u8) == 1,
        limiter: RateLimiter::new(),
        connections: AtomicUsize::new(0),
        streams: AtomicUsize::new(0),
        last_verify: Mutex::new(None),
        lot_decimals,
    });

    let listener = TcpListener::bind(("0.0.0.0", port)).unwrap_or_else(|e| {
        eprintln!("[server] tidak bisa membuka port {port}: {e}");
        std::process::exit(1);
    });
    eprintln!("[server] berjalan di http://0.0.0.0:{port}");
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        if app.connections.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            app.connections.fetch_sub(1, Ordering::SeqCst);
            let mut s = stream;
            let _ = write_response(
                &mut s,
                &Response::error(503, "BUSY", "Server sedang penuh, coba lagi sebentar."),
                false,
                false,
            );
            continue;
        }
        let app = app.clone();
        let spawned = std::thread::Builder::new().stack_size(256 * 1024).spawn(move || {
            serve(&app, stream);
            app.connections.fetch_sub(1, Ordering::SeqCst);
        });
        if spawned.is_err() {
            eprintln!("[server] gagal membuat thread koneksi");
        }
    }
}

fn client_ip(app: &App, req: &Request, peer: IpAddr) -> IpAddr {
    if app.trust_proxy {
        // Ambil entri paling kanan: yang ditambahkan proxy kita sendiri, bukan yang dikirim klien.
        if let Some(ip) =
            req.header("x-forwarded-for").and_then(|v| v.rsplit(',').next()).and_then(|s| s.trim().parse().ok())
        {
            return ip;
        }
    }
    peer
}

fn serve(app: &App, stream: TcpStream) {
    let Ok(peer) = stream.peer_addr() else { return };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_nodelay(true);
    let Ok(write_half) = stream.try_clone() else { return };
    let mut writer = write_half;
    let mut reader = BufReader::with_capacity(4096, stream);
    for _ in 0..100 {
        let req = match read_request(&mut reader) {
            Ok(r) => r,
            Err(ReadError::Closed) | Err(ReadError::Io(_)) => return,
            Err(ReadError::TooLarge) => {
                let _ = write_response(
                    &mut writer,
                    &Response::error(413, "TOO_LARGE", "Permintaan terlalu besar."),
                    false,
                    false,
                );
                return;
            }
            Err(ReadError::Bad(what)) => {
                let _ = write_response(&mut writer, &Response::error(400, "BAD_REQUEST", what), false, false);
                return;
            }
        };
        let ip = client_ip(app, &req, peer.ip());
        let keep = !req.header("connection").is_some_and(|v| v.eq_ignore_ascii_case("close"));

        if req.method == "GET" && req.path == "/api/stream" {
            stream_events(app, &req, ip, writer);
            return;
        }
        let mut res = route(app, &req, ip);
        if let Some(origin) = req.header("origin") {
            let o = origin.trim_end_matches('/');
            if app.allowed_origins.iter().any(|a| a == o) {
                res = res
                    .with("Access-Control-Allow-Origin", o)
                    .with("Vary", "Origin")
                    .with("Access-Control-Allow-Headers", "Authorization, Content-Type")
                    .with("Access-Control-Allow-Methods", "GET, POST, PATCH, DELETE, OPTIONS")
                    .with("Access-Control-Max-Age", "600");
            }
        }
        if write_response(&mut writer, &res, keep, req.method == "HEAD").is_err() || !keep {
            return;
        }
    }
}

fn route(app: &App, req: &Request, ip: IpAddr) -> Response {
    let path = req.path.as_str();
    let m = req.method.as_str();
    if m == "OPTIONS" {
        return Response { status: 204, content_type: "text/plain", body: Vec::new(), headers: Vec::new() };
    }
    if !path.starts_with("/api/") {
        if m != "GET" && m != "HEAD" {
            return Response::error(405, "METHOD_NOT_ALLOWED", "Metode tidak diizinkan.");
        }
        if !app.limiter.allow(ip, Bucket::Read) {
            return too_many();
        }
        return static_file(app, path);
    }
    let write = m != "GET" && m != "HEAD";
    if !app.limiter.allow(ip, if write { Bucket::Write } else { Bucket::Read }) {
        return too_many();
    }
    let res = match (m, path) {
        ("GET", "/api/health") => Response::json(200, "{\"status\":\"UP\"}".into()),
        ("POST", "/api/session") => new_session(app, ip),
        ("GET", "/api/snapshot") => snapshot(app, req),
        ("GET", "/api/orders") => match auth(app, req) {
            Ok(_) => snapshot(app, req),
            Err(r) => r,
        },
        ("POST", "/api/orders") => place(app, req),
        ("GET", "/api/verify") => verify(app),
        ("GET", "/api/journal") => journal_download(app, ip),
        ("GET", "/api/market") => market_info(app),
        (_, p) if p.starts_with("/api/orders/") => {
            let id = p["/api/orders/".len()..].parse::<OrderId>();
            match (m, id) {
                ("DELETE", Ok(id)) => cancel(app, req, id),
                ("PATCH", Ok(id)) => reduce(app, req, id),
                (_, Err(_)) => Response::error(404, "NOT_FOUND", "ID order tidak valid."),
                _ => Response::error(405, "METHOD_NOT_ALLOWED", "Metode tidak diizinkan."),
            }
        }
        _ => Response::error(404, "NOT_FOUND", "Endpoint tidak ada."),
    };
    res.with("Cache-Control", "no-store")
}

fn too_many() -> Response {
    Response::error(429, "RATE_LIMITED", "Terlalu banyak permintaan, pelan-pelan sedikit.").with("Retry-After", "1")
}

fn random_token() -> String {
    let mut b = [0u8; 24];
    File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).expect("/dev/urandom harus tersedia");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn new_session(app: &App, ip: IpAddr) -> Response {
    if !app.limiter.allow(ip, Bucket::Session) {
        return too_many();
    }
    let token = random_token();
    let mut s = app.sessions.lock().unwrap();
    if s.by_token.len() >= MAX_SESSIONS {
        // Buang sesi tertua.
        if let Some(oldest) = s.by_token.iter().min_by_key(|(_, (_, t))| *t).map(|(k, _)| k.clone()) {
            s.by_token.remove(&oldest);
        }
    }
    let user = s.next_user;
    s.next_user = s.next_user.checked_add(1).unwrap_or(FIRST_HUMAN_USER);
    s.by_token.insert(token.clone(), (user, Instant::now()));
    Response::json(201, format!("{{\"token\":\"{token}\",\"user\":{user}}}"))
}

fn auth(app: &App, req: &Request) -> Result<UserId, Response> {
    let token = req
        .header("authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|t| t.len() == 48 && t.bytes().all(|b| b.is_ascii_hexdigit()));
    let Some(token) = token else {
        return Err(Response::error(401, "NO_SESSION", "Butuh sesi. Panggil POST /api/session dulu."));
    };
    let mut s = app.sessions.lock().unwrap();
    match s.by_token.get_mut(token) {
        Some((user, seen)) => {
            *seen = Instant::now();
            Ok(*user)
        }
        None => Err(Response::error(401, "SESSION_EXPIRED", "Sesi tidak dikenal atau kedaluwarsa. Buat sesi baru.")),
    }
}

fn ask_market<T>(app: &App, make: impl FnOnce(mpsc::SyncSender<T>) -> Msg) -> Option<T> {
    let (tx, rx) = sync_channel(1);
    app.market.lock().unwrap().send(make(tx)).ok()?;
    rx.recv_timeout(Duration::from_secs(5)).ok()
}

fn snapshot(app: &App, req: &Request) -> Response {
    let user = match req.header("authorization") {
        Some(_) => match auth(app, req) {
            Ok(u) => Some(u),
            Err(r) => return r,
        },
        None => None,
    };
    let depth = req.query_param("depth").and_then(|v| v.parse().ok()).unwrap_or(20usize).clamp(1, 100);
    match ask_market(app, |reply| Msg::Snapshot { user, depth, reply }) {
        Some(body) => Response::json(200, body),
        None => Response::error(503, "MARKET_UNAVAILABLE", "Pasar tidak merespons."),
    }
}

fn market_info(app: &App) -> Response {
    Response::json(200, format!("{{\"lot_decimals\":{}}}", app.lot_decimals))
}

fn submit(app: &App, cmd: Command) -> Response {
    let user = match cmd {
        Command::Place(o) => o.user,
        Command::Cancel { user, .. } | Command::Reduce { user, .. } => user,
    };
    if !app.limiter.allow(Key::User(user), Bucket::Order) {
        return too_many();
    }
    match ask_market(app, |reply| Msg::Command { cmd, reply }) {
        Some(Ok(events)) => {
            let status = if events.iter().any(|e| matches!(e, Event::Rejected { .. })) { 422 } else { 200 };
            let list = events.iter().map(market::event_json).collect::<Vec<_>>().join(",");
            Response::json(status, format!("{{\"events\":[{list}]}}"))
        }
        Some(Err(msg)) => {
            let (code, text) = msg.split_once(": ").unwrap_or(("REJECTED", msg.as_str()));
            Response::error(if code == "JOURNAL_WRITE_FAILED" { 503 } else { 422 }, code, text)
        }
        None => Response::error(503, "MARKET_UNAVAILABLE", "Pasar tidak merespons."),
    }
}

fn body(req: &Request) -> Result<json::Object, Response> {
    if !req.header("content-type").is_some_and(|v| v.starts_with("application/json")) {
        return Err(Response::error(415, "BAD_CONTENT_TYPE", "Kirim JSON dengan Content-Type: application/json."));
    }
    json::parse_object(&req.body).map_err(|e| Response::error(400, "BAD_JSON", e))
}

fn get_str<'a>(o: &'a json::Object, k: &str) -> Option<&'a str> {
    match o.get(k) {
        Some(Value::Str(s)) => Some(s),
        _ => None,
    }
}
fn get_num(o: &json::Object, k: &str) -> Option<u64> {
    match o.get(k) {
        Some(Value::Num(n)) => Some(*n),
        _ => None,
    }
}

fn place(app: &App, req: &Request) -> Response {
    let user = match auth(app, req) {
        Ok(u) => u,
        Err(r) => return r,
    };
    let o = match body(req) {
        Ok(o) => o,
        Err(r) => return r,
    };
    let Some(side) = get_str(&o, "side").and_then(Side::parse) else {
        return Response::error(400, "BAD_FIELD", "side harus buy atau sell.");
    };
    let kind = match get_str(&o, "type").map(OrderType::parse) {
        Some(Some(k)) => k,
        None => OrderType::Limit,
        Some(None) => return Response::error(400, "BAD_FIELD", "type harus limit atau market."),
    };
    let tif = match get_str(&o, "tif").map(Tif::parse) {
        Some(Some(t)) => t,
        None if kind == OrderType::Market => Tif::Ioc,
        None => Tif::Gtc,
        Some(None) => return Response::error(400, "BAD_FIELD", "tif harus GTC, IOC, FOK, atau POST."),
    };
    let Some(qty) = get_num(&o, "qty") else {
        return Response::error(400, "BAD_FIELD", "qty wajib, bilangan bulat dalam lot.");
    };
    let price = get_num(&o, "price").unwrap_or(0);
    submit(app, Command::Place(NewOrder { user, side, kind, tif, price, qty }))
}

fn cancel(app: &App, req: &Request, id: OrderId) -> Response {
    match auth(app, req) {
        Ok(user) => submit(app, Command::Cancel { user, id }),
        Err(r) => r,
    }
}

fn reduce(app: &App, req: &Request, id: OrderId) -> Response {
    let user = match auth(app, req) {
        Ok(u) => u,
        Err(r) => return r,
    };
    let o = match body(req) {
        Ok(o) => o,
        Err(r) => return r,
    };
    match get_num(&o, "qty") {
        Some(qty) => submit(app, Command::Reduce { user, id, qty }),
        None => Response::error(400, "BAD_FIELD", "qty baru wajib."),
    }
}

/// Bukti determinisme di server yang sedang berjalan: ambil titik (jumlah perintah + hash)
/// dari mesin hidup, lalu putar ulang jurnal di disk sampai titik itu di mesin baru.
fn verify(app: &App) -> Response {
    {
        let mut last = app.last_verify.lock().unwrap();
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(5)) {
            return Response::error(429, "RATE_LIMITED", "Verifikasi bisa dijalankan setiap 5 detik.")
                .with("Retry-After", "5");
        }
        *last = Some(Instant::now());
    }
    let Some(point) = ask_market(app, |reply| Msg::VerifyPoint { reply }) else {
        return Response::error(503, "MARKET_UNAVAILABLE", "Pasar tidak merespons.");
    };
    let t = Instant::now();
    let file = match File::open(&point.path) {
        Ok(f) => f,
        Err(e) => return Response::error(503, "JOURNAL_UNAVAILABLE", &e.to_string()),
    };
    // Baca hanya sebanyak perintah yang sudah dijalankan mesin saat titik diambil.
    let mut text = Vec::new();
    let mut n = 0u64;
    for line in BufReader::new(file).lines() {
        let Ok(line) = line else { break };
        let is_cmd = !line.trim().is_empty() && !line.starts_with('#');
        if is_cmd {
            if n == point.commands {
                break;
            }
            n += 1;
        }
        text.extend_from_slice(line.as_bytes());
        text.push(b'\n');
    }
    match journal::replay(&text[..], |_| {}) {
        Ok((_, r)) => {
            let ok =
                r.commands == point.commands && r.event_hash == point.event_hash && r.state_hash == point.state_hash;
            Response::json(
                200,
                format!(
                    "{{\"match\":{ok},\"commands\":{},\"live\":{{\"event_hash\":\"{}\",\"state_hash\":\"{}\"}},\
\"replay\":{{\"commands\":{},\"event_hash\":\"{}\",\"state_hash\":\"{}\"}},\"replay_ms\":{}}}",
                    point.commands,
                    hex(point.event_hash),
                    hex(point.state_hash),
                    r.commands,
                    hex(r.event_hash),
                    hex(r.state_hash),
                    t.elapsed().as_millis()
                ),
            )
        }
        Err(e) => Response::error(500, "REPLAY_FAILED", &e.to_string()),
    }
}

fn journal_download(app: &App, ip: IpAddr) -> Response {
    if !app.limiter.allow(ip, Bucket::Heavy) {
        return too_many();
    }
    let Some(point) = ask_market(app, |reply| Msg::VerifyPoint { reply }) else {
        return Response::error(503, "MARKET_UNAVAILABLE", "Pasar tidak merespons.");
    };
    match std::fs::read(&point.path) {
        Ok(bytes) => {
            Response { status: 200, content_type: "text/plain; charset=utf-8", body: bytes, headers: Vec::new() }
                .with("Content-Disposition", "attachment; filename=\"matching-engine.journal\"")
        }
        Err(e) => Response::error(503, "JOURNAL_UNAVAILABLE", &e.to_string()),
    }
}

fn stream_events(app: &App, req: &Request, ip: IpAddr, mut w: TcpStream) {
    if !app.limiter.allow(ip, Bucket::Stream) || app.streams.fetch_add(1, Ordering::SeqCst) >= MAX_STREAMS {
        if app.streams.load(Ordering::SeqCst) > 0 {
            app.streams.fetch_sub(1, Ordering::SeqCst);
        }
        let _ = write_response(&mut w, &too_many(), false, false);
        return;
    }
    struct Guard<'a>(&'a AtomicUsize);
    impl Drop for Guard<'_> {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }
    let _g = Guard(&app.streams);

    let mut head = String::from(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-store\r\nConnection: keep-alive\r\nX-Accel-Buffering: no\r\n",
    );
    for (k, v) in http::SECURITY_HEADERS {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some(o) = req.header("origin").map(|o| o.trim_end_matches('/')) {
        if app.allowed_origins.iter().any(|a| a == o) {
            head.push_str(&format!("Access-Control-Allow-Origin: {o}\r\nVary: Origin\r\n"));
        }
    }
    head.push_str("\r\nretry: 3000\n\n");
    if w.write_all(head.as_bytes()).is_err() {
        return;
    }
    let (tx, rx) = sync_channel::<Arc<str>>(512);
    if app.market.lock().unwrap().send(Msg::Subscribe(tx)).is_err() {
        return;
    }
    loop {
        match rx.recv_timeout(Duration::from_secs(15)) {
            Ok(msg) => {
                // Kirim sekaligus semua yang sudah menumpuk.
                let mut batch = msg.to_string();
                while let Ok(more) = rx.try_recv() {
                    batch.push_str(&more);
                    if batch.len() > 64 * 1024 {
                        break;
                    }
                }
                if w.write_all(batch.as_bytes()).is_err() {
                    return;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if w.write_all(b": ping\n\n").is_err() {
                    return;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn content_type(p: &Path) -> &'static str {
    match p.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "txt" | "journal" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn static_file(app: &App, path: &str) -> Response {
    let rel = path.trim_start_matches('/');
    let rel = if rel.is_empty() || rel.ends_with('/') { format!("{rel}index.html") } else { rel.to_string() };
    // Tolak apa pun yang bisa keluar dari folder statis.
    if rel
        .split('/')
        .any(|seg| seg.is_empty() || seg == ".." || seg == "." || seg.starts_with('.') && seg != ".well-known")
        || rel.contains('\\')
        || rel.contains('\0')
        || rel.contains('%')
    {
        return Response::error(404, "NOT_FOUND", "Berkas tidak ada.");
    }
    let mut full = app.static_dir.join(&rel);
    if full.is_dir() {
        full = full.join("index.html");
    }
    match std::fs::read(&full) {
        Ok(bytes) => {
            let cache = if rel.starts_with("vendor/") || rel.starts_with("fonts/") {
                "public, max-age=604800"
            } else {
                "no-cache"
            };
            Response { status: 200, content_type: content_type(&full), body: bytes, headers: Vec::new() }
                .with("Cache-Control", cache)
        }
        Err(_) => Response::error(404, "NOT_FOUND", "Berkas tidak ada."),
    }
}
