// Sumber data untuk halaman: server asli (live) atau rekaman 60 detik dari server asli.
// Alamat API diambil dari <meta name="me-api">. Kosong = server yang sama dengan halaman.

const meta = document.querySelector('meta[name="me-api"]');
export const API = (meta?.content || '').trim().replace(/\/$/, '');

const idr = new Intl.NumberFormat('id-ID');
export const fmt = {
  idr: (p) => (p == null ? '–' : idr.format(p)),
  lots(q, dec = 4) {
    return (q / 10 ** dec).toLocaleString('id-ID', { minimumFractionDigits: dec, maximumFractionDigits: dec });
  },
  int: (n) => idr.format(n),
  time(ms) {
    if (!ms) return '–';
    return new Date(ms).toLocaleTimeString('id-ID', { hour12: false });
  },
  short(n) {
    if (n >= 1e6) return `${(n / 1e6).toLocaleString('id-ID', { maximumFractionDigits: 1 })} jt`;
    if (n >= 1e3) return `${(n / 1e3).toLocaleString('id-ID', { maximumFractionDigits: 1 })} rb`;
    return String(n);
  },
};

async function getJSON(url, opts = {}, timeout = 4000) {
  const ctl = new AbortController();
  const t = setTimeout(() => ctl.abort(), timeout);
  try {
    const r = await fetch(url, { ...opts, signal: ctl.signal });
    const body = await r.json().catch(() => ({}));
    return { ok: r.ok, status: r.status, body };
  } finally {
    clearTimeout(t);
  }
}

export async function serverUp() {
  try {
    const r = await getJSON(`${API}/api/health`, {}, 2500);
    return r.ok && r.body.status === 'UP';
  } catch {
    return false;
  }
}

// ---------- sesi ----------
const KEY = 'me.session.v1';
function loadSession() {
  try { return JSON.parse(localStorage.getItem(KEY) || 'null'); } catch { return null; }
}
function saveSession(s) {
  try { localStorage.setItem(KEY, JSON.stringify(s)); } catch { /* mode privat: sesi hanya di memori */ }
}
let session = loadSession();

export async function ensureSession(force = false) {
  if (session && !force) return session;
  const r = await getJSON(`${API}/api/session`, { method: 'POST' });
  if (!r.ok) throw new Error(r.body.message || 'Sesi tidak bisa dibuat.');
  session = r.body;
  saveSession(session);
  return session;
}

/** Panggil API dengan sesi. Kalau sesi kedaluwarsa (server restart), buat baru sekali. */
export async function call(method, path, body) {
  for (let attempt = 0; attempt < 2; attempt++) {
    const s = await ensureSession(attempt > 0);
    const r = await getJSON(`${API}${path}`, {
      method,
      headers: { Authorization: `Bearer ${s.token}`, ...(body ? { 'Content-Type': 'application/json' } : {}) },
      body: body ? JSON.stringify(body) : undefined,
    });
    if (r.status === 401 && attempt === 0) continue;
    return r;
  }
}

export const snapshot = (withMine) =>
  withMine ? call('GET', '/api/orders?depth=20') : getJSON(`${API}/api/snapshot?depth=20`);
export const verify = () => getJSON(`${API}/api/verify`, {}, 15000);

// ---------- aliran data ----------
/**
 * Sambungkan halaman ke pasar. `h` berisi fungsi opsional:
 * mode(m), snapshot(s), book(b), trade(t), journal(j), stats(s), reset().
 * Mengembalikan 'live' atau 'rec'.
 */
export async function connect(h) {
  if (await serverUp()) {
    const snap = await snapshot(false).catch(() => null);
    if (snap?.ok) {
      h.mode?.('live');
      h.snapshot?.(snap.body);
      // Aliran data menjaga server tetap bangun, dan hosting gratis punya jatah jam terbatas.
      // Jadi aliran ditutup kalau tab tidak dilihat selama satu menit, dan dibuka lagi saat kembali.
      let es = null;
      let pauseTimer = 0;
      const open = () => {
        es = new EventSource(`${API}/api/stream`);
        const on = (name, fn) => es.addEventListener(name, (e) => { try { fn?.(JSON.parse(e.data)); } catch { /* abaikan pesan rusak */ } });
        on('book', h.book);
        on('trade', h.trade);
        on('journal', h.journal);
        on('stats', h.stats);
        on('reset', h.reset);
        es.onerror = () => h.mode?.(es.readyState === EventSource.CLOSED ? 'off' : 'reconnecting');
        es.onopen = () => h.mode?.('live');
      };
      open();
      document.addEventListener('visibilitychange', async () => {
        if (document.hidden) {
          pauseTimer = setTimeout(() => { es?.close(); es = null; h.mode?.('paused'); }, 60000);
          return;
        }
        clearTimeout(pauseTimer);
        if (!es) {
          const again = await snapshot(false).catch(() => null);
          if (again?.ok) h.snapshot?.(again.body);
          open();
        }
      });
      return 'live';
    }
  }
  await playRecording(h);
  // Container gratis bisa sedang tidur dan butuh sekitar satu menit untuk bangun.
  // Permintaan pertama tadi sudah membangunkannya; cek berkala, lalu pindah ke live.
  if (API) {
    const started = Date.now();
    const poll = async () => {
      if (Date.now() - started > 5 * 60 * 1000) return;
      if (await serverUp()) {
        h.mode?.('waking');
        setTimeout(() => location.reload(), 1200);
        return;
      }
      setTimeout(poll, 10000);
    };
    setTimeout(poll, 8000);
  }
  return 'rec';
}

async function playRecording(h) {
  const r = await fetch('data/rekaman.json');
  const rec = await r.json();
  h.mode?.('rec');
  const frames = rec.frames;
  const total = frames.at(-1)[0] + 1500;
  let start = performance.now();
  let i = 0;
  const now0 = Date.now();
  h.snapshot?.({ ...rec.snapshot, trades: rec.snapshot.trades.map((t) => ({ ...t, ms: now0 })) });
  const tick = () => {
    const now = performance.now() - start;
    while (i < frames.length && frames[i][0] <= now) {
      const [, name, data] = frames[i++];
      h[name]?.(name === 'trade' ? { ...data, ms: Date.now() } : data);
    }
    if (now > total) {
      // Ulangi dari awal.
      i = 0;
      start = performance.now();
      h.reset?.();
      h.snapshot?.(rec.snapshot);
    }
    setTimeout(tick, 60);
  };
  tick();
}
