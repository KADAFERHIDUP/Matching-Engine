import { call, connect, ensureSession, fmt, snapshot, verify } from './data.js';

const $ = (id) => document.getElementById(id);
const el = (tag, cls, text) => {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text != null) e.textContent = text;
  return e;
};

const state = {
  mode: 'off',
  market: { pair: 'BTC/IDR', tick: 10000, lot_decimals: 4, max_qty: 100000, band_bps: 500, max_open: 50 },
  book: { bids: [], asks: [], last: null },
  trades: [],
  journal: [],
  mine: [],
  myIds: new Set(),
};
const LOT = () => 10 ** state.market.lot_decimals;

// ---------- buku ----------
function renderBook() {
  const { bids, asks } = state.book;
  const rows = 12;
  const max = Math.max(1, ...bids.slice(0, rows).map((l) => l[1]), ...asks.slice(0, rows).map((l) => l[1]));
  const mk = (l) => {
    const r = el('div', 'row');
    r.dataset.price = l[0];
    r.append(el('span', 'num', fmt.idr(l[0])), el('span', 'num', fmt.lots(l[1], state.market.lot_decimals)), el('span', 'num', l[2]));
    const bar = el('i');
    bar.style.width = `${(l[1] / max) * 100}%`;
    r.append(bar);
    return r;
  };
  $('asks').replaceChildren(...asks.slice(0, rows).map(mk));
  $('bids').replaceChildren(...bids.slice(0, rows).map(mk));
  const bb = bids[0]?.[0];
  const ba = asks[0]?.[0];
  if (bb && ba) {
    $('mid').textContent = fmt.idr(Math.round((bb + ba) / 2));
    $('spread').textContent = `spread ${fmt.idr(ba - bb)} (${(((ba - bb) / ba) * 100).toLocaleString('id-ID', { maximumFractionDigits: 3 })}%)`;
  }
  if (state.book.last) $('last').textContent = fmt.idr(state.book.last);
  drawDepth();
  updateTotal();
}

for (const id of ['asks', 'bids']) {
  $(id).addEventListener('click', (e) => {
    const row = e.target.closest('.row');
    if (!row) return;
    $('type').value = 'limit';
    syncType();
    $('price').value = fmt.idr(Number(row.dataset.price));
    updateTotal();
    $('price').focus();
  });
}

// ---------- grafik kedalaman ----------
const canvas = $('depth');
function drawDepth() {
  const dpr = Math.min(devicePixelRatio || 1, 2);
  const w = canvas.clientWidth;
  const h = canvas.clientHeight;
  if (!w || !h) return;
  canvas.width = w * dpr;
  canvas.height = h * dpr;
  const g = canvas.getContext('2d');
  g.scale(dpr, dpr);
  g.clearRect(0, 0, w, h);
  const bids = state.book.bids.slice(0, 20);
  const asks = state.book.asks.slice(0, 20);
  if (!bids.length || !asks.length) return;
  const cum = (levels) => { let s = 0; return levels.map((l) => [l[0], (s += l[1])]); };
  const cb = cum(bids);
  const ca = cum(asks);
  const lo = cb.at(-1)[0];
  const hi = ca.at(-1)[0];
  const maxQ = Math.max(cb.at(-1)[1], ca.at(-1)[1]);
  const pad = { l: 10, r: 10, t: 16, b: 26 };
  const X = (p) => pad.l + ((p - lo) / Math.max(1, hi - lo)) * (w - pad.l - pad.r);
  const Y = (q) => h - pad.b - (q / maxQ) * (h - pad.t - pad.b);
  const area = (pts, stroke, fill, dir) => {
    g.beginPath();
    const base = Y(0);
    g.moveTo(X(pts[0][0]), base);
    let prevY = base;
    for (const [p, q] of pts) {
      g.lineTo(X(p), prevY);
      g.lineTo(X(p), Y(q));
      prevY = Y(q);
    }
    g.lineTo(dir < 0 ? pad.l : w - pad.r, prevY);
    g.lineTo(dir < 0 ? pad.l : w - pad.r, base);
    g.closePath();
    g.fillStyle = fill;
    g.fill();
    g.strokeStyle = stroke;
    g.lineWidth = 1.6;
    g.stroke();
  };
  area(cb, '#2f7a5f', 'rgba(47,122,95,.16)', -1);
  area(ca, '#b0473b', 'rgba(176,71,59,.14)', 1);
  g.fillStyle = '#3e5557';
  g.font = '12px Urbanist, sans-serif';
  g.textAlign = 'left';
  g.fillText(fmt.idr(lo), pad.l, h - 8);
  g.textAlign = 'right';
  g.fillText(fmt.idr(hi), w - pad.r, h - 8);
  g.textAlign = 'center';
  g.fillText(`${fmt.lots(maxQ, state.market.lot_decimals)} BTC kumulatif`, w / 2, 12);
}
new ResizeObserver(drawDepth).observe(canvas);

// ---------- transaksi ----------
function renderTape(freshSeq) {
  $('tape').replaceChildren(...state.trades.slice(0, 14).map((t) => {
    const r = el('div', `row${t.seq === freshSeq ? ' fresh' : ''}`);
    r.append(el('span', `num ${t.side}`, fmt.idr(t.price)), el('span', 'num', fmt.lots(t.qty, state.market.lot_decimals)), el('span', 'num', fmt.time(t.ms)));
    return r;
  }));
}

// ---------- jurnal ----------
function renderJournal() {
  $('journal').replaceChildren(...state.journal.slice(0, 40).map((j) => {
    const d = el('div', j.line[0]);
    d.append(el('span', 'n', `#${j.n}`), document.createTextNode(` ${j.line}`));
    return d;
  }));
}

function setStats(s) {
  $('s-seq').textContent = fmt.int(s.seq);
  $('s-trades').textContent = fmt.int(s.trades);
  $('s-open').textContent = fmt.int(s.open_orders);
  $('k-cmds').textContent = fmt.int(s.commands);
  $('k-event').textContent = s.event_hash;
  $('k-state').textContent = s.state_hash;
  $('k-replayed').textContent = fmt.int(s.replayed);
  $('uptime').textContent = state.mode === 'live' ? `server menyala ${fmt.int(s.uptime_s)} dtk` : 'rekaman';
}

// ---------- form order ----------
const tifHelp = {
  GTC: 'Sisa yang tidak cocok masuk buku dan menunggu.',
  IOC: 'Isi sebanyak yang bisa sekarang, sisanya dibatalkan.',
  FOK: 'Harus terisi penuh sekaligus, kalau tidak ditolak.',
  POST: 'Ditolak kalau akan langsung bertransaksi.',
};
const side = () => document.querySelector('input[name="side"]:checked').value;
const tif = () => document.querySelector('input[name="tif"]:checked').value;
// Jumlah BTC: terima "0,01" (gaya Indonesia) maupun "0.01" (gaya internasional).
// Kalau ada koma, koma adalah desimal dan titik adalah pemisah ribuan. Kalau tidak ada koma,
// titik adalah desimal. Bentuk yang ambigu atau aneh menghasilkan NaN dan ditolak.
function parseNum(s) {
  let t = String(s).trim().replace(/\s/g, '');
  if (!/^[\d.,]+$/.test(t)) return NaN;
  if (t.includes(',')) {
    if ((t.match(/,/g) || []).length > 1) return NaN;
    t = t.replace(/\./g, '').replace(',', '.');
  } else if ((t.match(/\./g) || []).length > 1) {
    return NaN;
  }
  return Number(t);
}
const parsePrice = (s) => Number(String(s).replace(/[^\d]/g, ''));

function syncType() {
  const market = $('type').value === 'market';
  for (const v of ['gtc', 'post']) $(`tif-${v}`).disabled = market;
  if (market && (tif() === 'GTC' || tif() === 'POST')) $('tif-ioc').checked = true;
  $('price').disabled = market;
  $('price-help').textContent = market
    ? 'Market memakai harga terbaik yang tersedia.'
    : `Kelipatan ${fmt.idr(state.market.tick)}, maksimal ±${state.market.band_bps / 100}% dari harga terakhir.`;
  $('tif-help').textContent = tifHelp[tif()];
  updateTotal();
}
function syncSide() {
  const b = $('submit');
  b.textContent = side() === 'buy' ? 'Beli BTC' : 'Jual BTC';
}
function updateTotal() {
  const out = $('total');
  const q = parseNum($('qty').value);
  if (!(q > 0)) { out.textContent = '–'; return; }
  if (Math.round(q * LOT()) < 1) { out.textContent = `di bawah minimum ${fmt.lots(1, state.market.lot_decimals)} BTC`; return; }
  if ($('type').value !== 'market') {
    const p = parsePrice($('price').value);
    out.textContent = p > 0 ? `Rp ${fmt.idr(Math.round(q * p))}` : '–';
    return;
  }
  // Market order menyapu beberapa harga: hitung dari buku yang terlihat, bukan hanya harga terbaik.
  const want = Math.round(q * LOT());
  const levels = side() === 'buy' ? state.book.asks : state.book.bids;
  let left = want;
  let cost = 0;
  for (const [price, qty] of levels) {
    const take = Math.min(left, qty);
    cost += (take / LOT()) * price;
    left -= take;
    if (left === 0) break;
  }
  if (!levels.length) { out.textContent = 'tidak ada lawan'; return; }
  out.textContent = left === 0
    ? `Rp ${fmt.idr(Math.round(cost))}`
    : `melebihi buku: hanya ~${fmt.lots(want - left, state.market.lot_decimals)} BTC yang terisi`;
}
$('type').addEventListener('change', syncType);
document.querySelectorAll('input[name="tif"]').forEach((r) => r.addEventListener('change', () => { $('tif-help').textContent = tifHelp[tif()]; }));
document.querySelectorAll('input[name="side"]').forEach((r) => r.addEventListener('change', () => { syncSide(); updateTotal(); }));
$('qty').addEventListener('input', updateTotal);
$('price').addEventListener('input', updateTotal);
$('price').addEventListener('blur', () => {
  const p = parsePrice($('price').value);
  if (p) $('price').value = fmt.idr(p);
});

const reasons = {
  INVALID_QTY: 'Jumlah harus lebih dari 0.',
  QTY_TOO_LARGE: 'Jumlah melebihi batas per order.',
  INVALID_PRICE: 'Harga wajib diisi untuk limit order.',
  PRICE_NOT_ON_TICK: 'Harga harus kelipatan tick.',
  MARKET_NEEDS_IOC_OR_FOK: 'Market order harus IOC atau FOK.',
  MARKET_HAS_PRICE: 'Market order tidak memakai harga.',
  POST_ONLY_WOULD_CROSS: 'Post-only ditolak karena akan langsung bertransaksi. Geser harganya menjauh dari harga lawan.',
  FOK_NOT_FILLABLE: 'FOK ditolak: likuiditas di harga itu tidak cukup untuk mengisi penuh.',
  TOO_MANY_OPEN_ORDERS: 'Order terbukamu sudah mencapai batas. Batalkan sebagian dulu.',
  UNKNOWN_ORDER: 'Order sudah tidak ada di buku.',
  NOT_OWNER: 'Order itu bukan milikmu.',
  REDUCE_NOT_SMALLER: 'Jumlah baru harus lebih kecil.',
};

function describe(e) {
  const lots = (q) => `${fmt.lots(q, state.market.lot_decimals)} BTC`;
  switch (e.type) {
    case 'accepted': return `#${e.seq} diterima: order ${e.id}, ${e.side === 'buy' ? 'beli' : 'jual'} ${lots(e.qty)} ${e.order_type} ${e.tif}${e.price ? ` @ ${fmt.idr(e.price)}` : ''}`;
    case 'trade': return `#${e.seq} transaksi ${lots(e.qty)} @ ${fmt.idr(e.price)} (maker ${e.maker}, sisa kamu ${lots(e.taker_left)})`;
    case 'rested': return `#${e.seq} masuk buku: ${lots(e.qty)} @ ${fmt.idr(e.price)}`;
    case 'cancelled': return `#${e.seq} dibatalkan: sisa ${lots(e.left)} (${({ USER: 'olehmu', UNFILLED: 'tidak ada lawan', SELF_TRADE: 'akan bertemu order sendiri' })[e.reason] || e.reason})`;
    case 'reduced': return `#${e.seq} dikurangi jadi ${lots(e.qty)}`;
    case 'rejected': return `#${e.seq} ditolak: ${reasons[e.reason] || e.reason}`;
    default: return JSON.stringify(e);
  }
}
let firstEvent = true;
function logEvents(events) {
  const box = $('events');
  if (firstEvent) { box.replaceChildren(); firstEvent = false; }
  for (const e of events) box.prepend(el('div', null, describe(e)));
  while (box.children.length > 60) box.lastChild.remove();
}

function showMsg(text, ok) {
  const m = $('msg');
  m.textContent = text;
  m.className = `msg ${ok ? 'ok' : 'err'}`;
}

$('order').addEventListener('submit', async (ev) => {
  ev.preventDefault();
  if (state.mode !== 'live') return;
  const qtyBtc = parseNum($('qty').value);
  if (!(qtyBtc > 0)) return showMsg('Jumlah tidak valid. Tulis seperti 0,0100 atau 0.0100.', false);
  const exact = qtyBtc * LOT();
  const qty = Math.round(exact);
  const min = fmt.lots(1, state.market.lot_decimals);
  if (qty < 1) return showMsg(`Jumlah minimal ${min} BTC (1 lot).`, false);
  if (Math.abs(exact - qty) > 1e-6) return showMsg(`Jumlah harus kelipatan ${min} BTC.`, false);
  if (qty > state.market.max_qty) return showMsg(`Jumlah maksimal ${fmt.lots(state.market.max_qty, state.market.lot_decimals)} BTC per order.`, false);
  const body = { side: side(), type: $('type').value, tif: tif(), qty };
  if (body.type === 'limit') {
    body.price = parsePrice($('price').value);
    if (!body.price) return showMsg('Isi harga limit, atau klik harga di buku order.', false);
  }
  $('submit').disabled = true;
  try {
    const r = await call('POST', '/api/orders', body);
    if (r.body.events) {
      logEvents(r.body.events);
      const rej = r.body.events.find((e) => e.type === 'rejected');
      const filled = r.body.events.filter((e) => e.type === 'trade').reduce((s, e) => s + e.qty, 0);
      const rested = r.body.events.find((e) => e.type === 'rested');
      if (rej) showMsg(reasons[rej.reason] || rej.reason, false);
      else showMsg(
        [filled ? `Terisi ${fmt.lots(filled, state.market.lot_decimals)} BTC.` : '', rested ? `${fmt.lots(rested.qty, state.market.lot_decimals)} BTC menunggu di buku.` : '', !filled && !rested ? 'Tidak ada lawan, sisa dibatalkan.' : ''].join(' ').trim(),
        true,
      );
    } else {
      showMsg(r.body.message || `Gagal (HTTP ${r.status}).`, false);
    }
    refreshMine();
  } catch (e) {
    showMsg(`Gagal terhubung: ${e.message}`, false);
  } finally {
    $('submit').disabled = false;
  }
});

// ---------- order milikku ----------
function renderMine() {
  const box = $('mine');
  $('mine-count').textContent = String(state.mine.length);
  if (!state.mine.length) {
    box.replaceChildren(el('p', 'empty', state.mode === 'live' ? 'Belum ada order terbuka.' : 'Mode rekaman: konsol hanya menonton.'));
    return;
  }
  box.replaceChildren(...state.mine.map((o) => {
    const r = el('div', 'row');
    const left = el('span', `side-${o.side}`, `${o.side === 'buy' ? 'Beli' : 'Jual'} ${fmt.lots(o.qty, state.market.lot_decimals)}`);
    const price = el('span', 'num', fmt.idr(o.price));
    const btn = el('button', null, 'Batal');
    btn.type = 'button';
    btn.setAttribute('aria-label', `Batalkan order ${o.id}`);
    btn.addEventListener('click', async () => {
      btn.disabled = true;
      const res = await call('DELETE', `/api/orders/${o.id}`).catch(() => null);
      if (res?.body.events) logEvents(res.body.events);
      refreshMine();
    });
    r.append(left, price, btn);
    return r;
  }));
}
let mineTimer = 0;
async function refreshMine() {
  if (state.mode !== 'live') return;
  const r = await snapshot(true).catch(() => null);
  if (r?.ok && r.body.orders) {
    state.mine = r.body.orders;
    renderMine();
  }
}
function scheduleMine() {
  if (!state.mine.length || mineTimer) return;
  mineTimer = setTimeout(() => { mineTimer = 0; refreshMine(); }, 1200);
}

// ---------- verifikasi ----------
$('verify').addEventListener('click', async () => {
  const out = $('verdict');
  $('verify').disabled = true;
  out.className = 'msg';
  out.textContent = 'Memutar ulang jurnal di mesin baru…';
  try {
    const r = await verify();
    if (!r.ok) throw new Error(r.body.message || `HTTP ${r.status}`);
    const v = r.body;
    out.className = `msg ${v.match ? 'ok' : 'err'}`;
    out.textContent = v.match
      ? `Cocok: ${fmt.int(v.commands)} perintah, ${v.replay_ms} ms, hash ${v.replay.event_hash}.`
      : `Berbeda: live ${v.live.event_hash} vs replay ${v.replay.event_hash}.`;
  } catch (e) {
    out.className = 'msg err';
    out.textContent = `Gagal: ${e.message}`;
  } finally {
    setTimeout(() => { $('verify').disabled = state.mode !== 'live'; }, 5000);
  }
});

// ---------- sambungkan ----------
function applyPrefill() {
  const q = new URLSearchParams(location.search);
  if (q.get('side') === 'sell') $('side-sell').checked = true;
  if (q.get('qty')) {
    $('qty').value = q.get('qty');
    $('type').value = 'market';
  }
  syncType();
  syncSide();
}
applyPrefill();

const modeText = { live: 'Live', rec: 'Rekaman 60 detik (menunggu server bangun)', waking: 'Server bangun, beralih ke live…', paused: 'Dijeda (tab tidak dilihat)', reconnecting: 'Menyambung ulang…', off: 'Terputus' };
connect({
  async mode(m) {
    state.mode = m;
    $('mode-text').textContent = modeText[m] || m;
    $('mode-dot').className = `dot ${m === 'live' ? 'live' : m === 'rec' ? 'rec' : ''}`;
    const live = m === 'live';
    $('submit').disabled = !live;
    $('verify').disabled = !live;
    $('order').querySelectorAll('input, select').forEach((x) => { x.disabled = !live && x.id !== 'qty'; });
    if (live) {
      syncType();
      try {
        const s = await ensureSession();
        $('s-user').textContent = `#${s.user}`;
      } catch (e) {
        showMsg(e.message, false);
      }
      refreshMine();
    } else if (m === 'rec') {
      showMsg('Mode rekaman: server sedang tidur atau tidak terjangkau, jadi memasang order dimatikan. Halaman ini pindah ke live otomatis begitu server bangun (biasanya kurang dari dua menit).', false);
      renderMine();
    }
  },
  snapshot(s) {
    state.market = { ...state.market, ...s.market };
    $('pair').textContent = state.market.pair;
    $('limits').textContent = `maks ${state.market.max_open} order terbuka`;
    state.book = s.book;
    state.trades = s.trades;
    renderBook();
    renderTape();
    setStats(s.stats);
    syncType();
  },
  book(b) {
    state.book = b;
    renderBook();
    scheduleMine();
  },
  trade(t) {
    state.trades.unshift(t);
    state.trades.length = Math.min(state.trades.length, 40);
    state.book.last = t.price;
    $('last').textContent = fmt.idr(t.price);
    renderTape(t.seq);
  },
  journal(j) {
    state.journal.unshift(j);
    state.journal.length = Math.min(state.journal.length, 60);
    renderJournal();
  },
  stats: setStats,
  reset() {
    state.journal = [];
    renderJournal();
  },
});
