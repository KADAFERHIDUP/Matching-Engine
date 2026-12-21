import { connect, fmt, verify } from './data.js';
import { createBookScene } from './scene.js';

const $ = (id) => document.getElementById(id);
const scene = createBookScene($('scene'));
scene?.start();

// ---------- benchmark ----------
fetch('data/bench.json')
  .then((r) => r.json())
  .then((b) => {
    const jt = (b.throughput / 1e6).toLocaleString('id-ID', { maximumFractionDigits: 2 });
    $('b-tput').textContent = `${jt} jt`;
    $('f-tput').textContent = `${(b.throughput / 1e6).toLocaleString('id-ID', { maximumFractionDigits: 1 })} jt`;
    $('b-p99').textContent = `${fmt.int(b.latency_ns.p99)} ns`;
    $('f-p99').textContent = `${fmt.int(b.latency_ns.p99)} ns`;
    const rows = [['p50', b.latency_ns.p50], ['p90', b.latency_ns.p90], ['p99', b.latency_ns.p99], ['p99,9', b.latency_ns.p999]];
    const max = Math.max(...rows.map((r) => r[1]));
    const bars = $('b-bars');
    bars.replaceChildren(...rows.map(([label, ns]) => {
      const row = document.createElement('div');
      row.className = 'bar';
      const l = document.createElement('span');
      l.textContent = label;
      const track = document.createElement('div');
      const fill = document.createElement('i');
      fill.style.width = `${Math.max(1, (ns / max) * 100)}%`;
      track.append(fill);
      const v = document.createElement('span');
      v.className = 'num';
      v.textContent = `${fmt.int(ns)} ns`;
      row.append(l, track, v);
      return row;
    }));
    $('b-method').textContent =
      `${fmt.int(b.orders)} perintah, ${fmt.int(b.trades)} transaksi, ${fmt.int(b.events)} kejadian. ` +
      `Mesin: ${b.cpu}. Lima kali jalan: ${b.runs.map((r) => `${(r.throughput / 1e6).toLocaleString('id-ID', { maximumFractionDigits: 2 })} jt`).join(', ')}.`;
  })
  .catch(() => {});

// ---------- data pasar ----------
let mode = 'off';
const modeText = {
  live: 'Data live dari server matching engine',
  rec: 'Server sedang tidur atau tidak terjangkau, memutar rekaman 60 detik dari server asli sambil menunggu',
  reconnecting: 'Menyambung ulang ke server…',
  waking: 'Server sudah bangun, beralih ke data live…',
  paused: 'Dijeda saat tab tidak dilihat',
  off: 'Tidak tersambung',
};
function setStats(s) {
  $('h-event').textContent = s.event_hash;
  $('h-state').textContent = s.state_hash;
  $('h-cmds').textContent = fmt.int(s.commands);
}
connect({
  mode(m) {
    mode = m;
    $('mode-text').textContent = modeText[m] || m;
    $('mode-dot').className = `dot ${m === 'live' ? 'live' : m === 'rec' ? 'rec' : ''}`;
    $('verify').disabled = m !== 'live';
    if (m === 'rec') $('verdict').textContent = 'Tombol ini aktif saat server berjalan. Di mode rekaman, unduh jurnalnya di data/rekaman.journal lalu putar ulang dengan perintah di samping.';
  },
  snapshot(s) {
    scene?.setBook(s.book);
    setStats(s.stats);
  },
  book: (b) => scene?.setBook(b),
  trade: (t) => scene?.trade(t.side),
  stats: setStats,
});

$('verify').addEventListener('click', async () => {
  const btn = $('verify');
  const out = $('verdict');
  btn.disabled = true;
  out.className = 'verdict';
  out.textContent = 'Memutar ulang jurnal di mesin baru…';
  try {
    const r = await verify();
    if (!r.ok) throw new Error(r.body.message || `HTTP ${r.status}`);
    const v = r.body;
    out.className = `verdict ${v.match ? 'ok' : 'bad'}`;
    out.textContent = v.match
      ? `Cocok. ${fmt.int(v.commands)} perintah diputar ulang dalam ${v.replay_ms} ms, kedua hash sama persis dengan mesin yang sedang berjalan.`
      : `Berbeda! live ${v.live.event_hash}, replay ${v.replay.event_hash}.`;
    $('h-event').textContent = v.live.event_hash;
    $('h-state').textContent = v.live.state_hash;
    $('h-cmds').textContent = fmt.int(v.commands);
  } catch (e) {
    out.className = 'verdict bad';
    out.textContent = `Gagal: ${e.message}`;
  } finally {
    setTimeout(() => { btn.disabled = mode !== 'live'; }, 5000);
  }
});
