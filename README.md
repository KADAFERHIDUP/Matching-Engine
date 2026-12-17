# Matching Engine

Mesin pencocokan order book untuk bursa aset kripto, ditulis dengan Rust standar **tanpa dependensi luar**. Lengkap dengan server HTTP, data pasar real-time, konsol trading di browser, jurnal yang bisa diputar ulang, dan benchmark terbuka.

Proyek 01 dari seri sistem bursa oleh **Ahmad Umraithi**.

**Situs:** [matching.kadaferhidup.my.id](https://matching.kadaferhidup.my.id) · **Konsol:** [/konsol.html](https://matching.kadaferhidup.my.id/konsol.html)

| | |
|---|---|
| Throughput | **5,48 juta perintah/detik** (satu inti CPU) |
| Latensi per perintah | p50 166 ns · p99 **733 ns** · p99,9 3,0 µs |
| Tes | 17 tes aturan, differential testing 32.000 langkah melawan model referensi, uji kekekalan 100.000 langkah, uji replay, uji asap server |
| Dependensi | 0 (hanya `std`) |

*Angka di atas adalah median dari lima kali jalan, 2 juta perintah per jalan, di Intel Xeon 2,30 GHz (mesin cloud bersama). Jalankan sendiri dengan `cargo run --release --bin bench`.*

## Fitur

- **Prioritas harga lalu waktu.** Harga terbaik dilayani lebih dulu; di harga yang sama, yang datang lebih awal menang. Harga transaksi selalu harga maker.
- **Tipe order:** limit dan market, dengan masa berlaku **GTC, IOC, FOK, dan post-only**.
- **Batal dan kurangi kuantitas** tanpa kehilangan posisi antrian.
- **Pencegahan self-trade** (cancel newest): order baru tidak pernah bertransaksi dengan order milik pengguna yang sama.
- **Jurnal deterministik.** Hanya perintah yang disimpan. Memutar ulang jurnal yang sama selalu menghasilkan kejadian dan isi buku yang identik, dibuktikan dengan dua hash (hash kejadian dan hash keadaan).
- **Validasi:** kelipatan tick, batas kuantitas, batas order terbuka per pengguna, pita harga ±5% di lapisan server.
- **Server** HTTP/1.1 dengan REST API, Server-Sent Events, sesi, rate limit per IP, header keamanan (CSP ketat), dan bot market maker supaya buku selalu hidup.
- **Konsol web**: buku order, grafik kedalaman, transaksi, form order, order milikmu, aliran jurnal, dan tombol "putar ulang sekarang" yang memverifikasi server yang sedang berjalan.

## Mencoba di komputer sendiri

Butuh [Rust](https://rustup.rs) 1.75 atau lebih baru.

```bash
git clone https://github.com/KADAFERHIDUP/matching-engine.git
cd matching-engine

cargo test --release                        # semua tes
cargo run --release --bin bench             # benchmark
cargo run --release --bin server            # server + konsol di http://localhost:8080
```

Lalu buka `http://localhost:8080` dan `http://localhost:8080/konsol.html`.

Dengan Docker:

```bash
docker build -t matching-engine .
docker run -p 8080:8080 -v me-data:/data matching-engine
```

## Membuktikan determinisme

Setiap kali server menyala, jurnal di `data/btc-idr.journal` diputar ulang dari nol untuk membangun kembali buku. Kamu bisa memeriksanya sendiri:

```bash
# Hash dari server yang sedang berjalan vs hasil replay jurnal di mesin baru:
curl http://localhost:8080/api/verify

# Replay offline:
cargo run --release --bin replay -- data/btc-idr.journal --book 10

# Rekaman sesi asli yang disertakan di repo:
cargo run --release --bin replay -- docs/data/rekaman.journal --expect-event 0644c5a8d7e57c39
```

Format jurnal sengaja berupa teks biasa supaya mudah dibaca dan di-diff:

```text
# matching-engine journal v1 tick=10000 max_qty=100000 max_open=50
P 3 B L GTC 1499860000 7       pasang: pengguna, sisi, tipe, masa berlaku, harga, qty (lot)
C 4 1627                       batal: pengguna, id order
R 7 42 10                      kurangi: pengguna, id order, qty baru
```

## API

Semua harga dalam rupiah (bilangan bulat). Kuantitas dalam lot; 1 lot = 0,0001 BTC.

| Metode | Path | Keterangan |
|---|---|---|
| `POST` | `/api/session` | Buat sesi, dapat `token` dan nomor pengguna |
| `GET` | `/api/snapshot?depth=20` | Pasar, buku, transaksi terakhir, statistik |
| `GET` | `/api/orders` | Sama dengan snapshot, ditambah order terbuka milikmu (butuh sesi) |
| `POST` | `/api/orders` | `{"side":"buy","type":"limit","tif":"GTC","price":1500000000,"qty":25}` |
| `PATCH` | `/api/orders/{id}` | Kurangi kuantitas: `{"qty":10}` |
| `DELETE` | `/api/orders/{id}` | Batalkan order |
| `GET` | `/api/stream` | Server-Sent Events: `book`, `trade`, `journal`, `stats` |
| `GET` | `/api/verify` | Putar ulang jurnal dan bandingkan hash dengan mesin yang hidup |
| `GET` | `/api/journal` | Unduh jurnal |
| `GET` | `/api/health` | `{"status":"UP"}` |

Endpoint yang butuh sesi memakai header `Authorization: Bearer <token>`. Order yang ditolak mesin dibalas `422` beserta kejadian `rejected` dan alasannya.

Konfigurasi server lewat variabel lingkungan: `PORT`, `DATA_DIR`, `STATIC_DIR`, `PAIR`, `TICK`, `START_PRICE`, `MAX_QTY`, `MAX_OPEN`, `BAND_BPS`, `BOT`, `ALLOWED_ORIGINS`, `TRUST_PROXY`. Daftar lengkap dan nilai bawaannya ada di [`src/bin/server/main.rs`](src/bin/server/main.rs).

## Keputusan desain

- **Satu thread memegang mesin.** Semua perintah masuk satu antrian (`mpsc`), jadi tidak ada kunci di jalur pencocokan dan urutan perintah tunggal, persis sama dengan urutan di jurnal.
- **Jurnal ditulis sebelum perintah dijalankan.** Kalau penulisan gagal, perintah tidak dijalankan dan klien menerima `503`.
- **Harga dan kuantitas bilangan bulat.** Tidak ada floating point di jalur pencocokan, jadi tidak ada selisih pembulatan.
- **ID order diberikan mesin**, naik terus dan tidak pernah dipakai ulang. Karena itu antrian di tiap harga bisa memakai *penghapusan malas*: order yang dibatalkan cukup dihapus dari peta order, dan ID-nya dilewati saat ditemui di antrian. Antrian dirapikan kalau ID mati sudah terlalu banyak.
- **`BTreeMap` untuk level harga, `VecDeque` untuk antrian waktu.** Harga terbaik didapat dari ujung pohon; di dalam satu harga, FIFO murni.
- **Kapasitas disiapkan di awal.** Tanpa itu, latensi maksimum selalu sekitar 8 ms karena tabel order disalin ulang saat membesar. Dengan `Engine::with_capacity`, lonjakan itu hilang, sementara throughput tidak turun. Kapasitas yang terlalu besar (1 juta) justru memperlambat karena tabelnya tidak muat di cache.
- **FOK dicek sebelum menyentuh buku.** Ketersediaan dihitung lebih dulu (berhenti di order milik sendiri, karena pencocokan juga akan berhenti di sana), jadi FOK yang gagal tidak meninggalkan transaksi sebagian.

## Pengujian

- `tests/aturan.rs`: satu tes per aturan (prioritas harga, prioritas waktu, harga maker, IOC, FOK, post-only, self-trade, kepemilikan, pengurangan, batas order, nomor urut tanpa celah).
- `tests/acak.rs`:
  - **Differential testing:** 8 seed × 4.000 perintah acak dijalankan di mesin asli dan di model referensi yang sengaja ditulis sesederhana mungkin. Setiap kejadian harus sama persis, dan invarian buku diperiksa setelah setiap perintah.
  - **Kekekalan kuantitas:** untuk setiap order, terisi + sisa + dibatalkan = kuantitas awal (100.000 perintah).
  - **Replay:** jurnal 50.000 perintah diputar ulang dengan hash identik, dan mengubah satu angka di jurnal mengubah hash.
- `scripts/smoke.sh`: menjalankan server sungguhan, memasang dan membatalkan order lewat HTTP, menguji keamanan dasar, lalu me-restart server dan membandingkan hash dengan alat replay offline.

Untuk memastikan tesnya benar-benar menangkap kesalahan, enam bug sengaja ditanam satu per satu (antrian jadi LIFO, harga transaksi memakai harga taker, FOK mengabaikan self-trade, post-only tidak dicek, total level tidak dikurangi saat reduce, hitungan order terbuka tidak dikurangi saat batal). **Keenamnya tertangkap.**

## Batasan yang disengaja

Ini mesin pencocokan, bukan bursa lengkap. Yang belum ada (dan akan menjadi proyek berikutnya dalam seri ini):

- **Saldo dan pengecekan risiko sebelum order.** Siapa pun bisa memasang order tanpa saldo. Ledger dan rekonsiliasi adalah proyek #4.
- **Satu pasar per proses.**
- **Jurnal di-flush ke sistem operasi, belum `fsync`** per perintah. Kalau mesinnya mati mendadak (bukan sekadar prosesnya), beberapa perintah terakhir bisa hilang.
- **Sesi disimpan di memori**, jadi hilang saat server restart. Konsol otomatis membuat sesi baru.

## Struktur

```text
src/
  engine.rs        buku order, pencocokan, validasi, hash, pemeriksaan invarian
  types.rs         order, perintah, kejadian, alasan penolakan
  journal.rs       format jurnal, penulis, replay
  workload.rs      pembangkit beban kerja untuk benchmark dan tes
  bin/bench.rs     benchmark
  bin/replay.rs    alat replay offline
  bin/server/      HTTP, JSON, rate limit, thread pasar
tests/             tes aturan dan tes acak
docs/              situs dan konsol (GitHub Pages), rekaman sesi, hasil benchmark
```

## English summary

A price-time priority order book matching engine in dependency-free Rust: limit and market orders with GTC, IOC, FOK and post-only, cancel and reduce, self-trade prevention, and a plain-text command journal that replays to bit-identical results (proven by event and state hashes). It ships with an HTTP/SSE server, a browser trading console, a live `/api/verify` endpoint, differential tests against a reference model, and an open benchmark: 5.48M commands/s and 733 ns p99 per command on a single core.

## Lisensi

[MIT](LICENSE) © 2026 Ahmad Umraithi. Huruf Urbanist dan Oswald di bawah SIL Open Font License (`docs/fonts/`), three.js di bawah lisensi MIT (`docs/vendor/three/LICENSE`).
