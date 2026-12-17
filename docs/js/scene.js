// Order book 3D: tangga bid (kiri) dan ask (kanan) dari batang logam yang tingginya
// mengikuti kuantitas di tiap level harga, dengan koin pencocokan di tengah. Setiap
// transaksi mengirim kubus kecil dari sisi maker ke koin.
import * as THREE from '../vendor/three/three.module.js';
import { RoundedBoxGeometry } from '../vendor/three/RoundedBoxGeometry.js';
import { RoomEnvironment } from '../vendor/three/RoomEnvironment.js';

const LEVELS = 7;
const GAP = 0.54;
const INNER = 0.92;

export function createBookScene(canvas) {
  const reduced = matchMedia('(prefers-reduced-motion: reduce)').matches;
  let renderer;
  try {
    renderer = new THREE.WebGLRenderer({ canvas, antialias: true, alpha: true, powerPreference: 'low-power' });
  } catch {
    return null; // Tanpa WebGL: halaman tetap jalan tanpa objek 3D.
  }
  renderer.setPixelRatio(Math.min(devicePixelRatio || 1, 2));
  renderer.outputColorSpace = THREE.SRGBColorSpace;
  renderer.toneMapping = THREE.ACESFilmicToneMapping;
  renderer.toneMappingExposure = 1.05;

  const scene = new THREE.Scene();
  const pmrem = new THREE.PMREMGenerator(renderer);
  scene.environment = pmrem.fromScene(new RoomEnvironment(), 0.04).texture;

  const camera = new THREE.PerspectiveCamera(26, 1, 0.1, 100);
  camera.position.set(2.6, 5.6, 20);
  camera.lookAt(0, 1.55, 0);

  scene.add(new THREE.HemisphereLight(0xeaf5ef, 0x1d3033, 0.55));
  const key = new THREE.DirectionalLight(0xffffff, 1.6);
  key.position.set(4, 8, 6);
  scene.add(key);
  const rim = new THREE.DirectionalLight(0xbfe3da, 0.9);
  rim.position.set(-6, 3, -5);
  scene.add(rim);

  const graphite = new THREE.MeshStandardMaterial({ color: 0x39464a, metalness: 0.78, roughness: 0.3 });
  const graphiteDark = new THREE.MeshStandardMaterial({ color: 0x262f32, metalness: 0.72, roughness: 0.36 });
  const steel = new THREE.MeshStandardMaterial({ color: 0x9aa6a6, metalness: 0.95, roughness: 0.22 });
  const tealCap = new THREE.MeshStandardMaterial({ color: 0x4b7c7b, metalness: 0.35, roughness: 0.4 });
  const rustCap = new THREE.MeshStandardMaterial({ color: 0x9c5246, metalness: 0.35, roughness: 0.45 });

  const root = new THREE.Group();
  root.rotation.y = -0.22;
  scene.add(root);

  // Alas berbentuk batu bertingkat, seperti pangkal objek di template.
  const slabGeo = new RoundedBoxGeometry(1, 1, 1, 4, 0.08);
  for (const [w, h, d, y, x] of [[8.7, 0.32, 2.2, 0.16, 0], [7.5, 0.22, 1.8, 0.43, 0]]) {
    const s = new THREE.Mesh(slabGeo, graphiteDark);
    s.scale.set(w, h, d);
    s.position.set(x, y, 0);
    root.add(s);
  }
  const base = 0.54;

  const barGeo = new RoundedBoxGeometry(1, 1, 1, 5, 0.09);
  const capGeo = new RoundedBoxGeometry(1, 1, 1, 3, 0.04);
  const bars = { bids: [], asks: [] };
  for (const side of ['bids', 'asks']) {
    for (let i = 0; i < LEVELS; i++) {
      const g = new THREE.Group();
      const x = (INNER + i * GAP) * (side === 'bids' ? -1 : 1);
      g.position.set(x, base, 0);
      const bar = new THREE.Mesh(barGeo, side === 'bids' ? graphite : graphiteDark);
      bar.scale.set(0.44, 1, 0.92);
      const cap = new THREE.Mesh(capGeo, side === 'bids' ? tealCap : rustCap);
      cap.scale.set(0.46, 0.07, 0.94);
      g.add(bar, cap);
      root.add(g);
      bars[side].push({ g, bar, cap, h: 0.3 + 0.2 * (LEVELS - i) / LEVELS, target: 0.4 });
    }
  }

  // Koin pencocokan: cakram berdiri dengan bingkai dan tanda "=" timbul.
  const coin = new THREE.Group();
  const disc = new THREE.Mesh(new THREE.CylinderGeometry(1.08, 1.08, 0.3, 96), graphiteDark);
  disc.rotation.x = Math.PI / 2;
  const ring = new THREE.Mesh(new THREE.TorusGeometry(1.08, 0.075, 24, 120), steel);
  const inner = new THREE.Mesh(new THREE.TorusGeometry(0.84, 0.03, 16, 96), graphite);
  inner.position.z = 0.16;
  const eqGeo = new RoundedBoxGeometry(0.9, 0.17, 0.1, 3, 0.04);
  const eqA = new THREE.Mesh(eqGeo, steel);
  const eqB = new THREE.Mesh(eqGeo, steel);
  eqA.position.set(0, 0.17, 0.17);
  eqB.position.set(0, -0.17, 0.17);
  const back = inner.clone();
  back.position.z = -0.16;
  coin.add(disc, ring, inner, back, eqA, eqB);
  coin.position.set(0, 3.05, 0);
  root.add(coin);

  // Bayangan lembut di bawah objek.
  const sh = document.createElement('canvas');
  sh.width = sh.height = 128;
  const sg = sh.getContext('2d');
  const grad = sg.createRadialGradient(64, 64, 4, 64, 64, 64);
  grad.addColorStop(0, 'rgba(20,35,38,.55)');
  grad.addColorStop(1, 'rgba(20,35,38,0)');
  sg.fillStyle = grad;
  sg.fillRect(0, 0, 128, 128);
  const shadow = new THREE.Mesh(
    new THREE.PlaneGeometry(12.5, 4),
    new THREE.MeshBasicMaterial({ map: new THREE.CanvasTexture(sh), transparent: true, depthWrite: false }),
  );
  shadow.rotation.x = -Math.PI / 2;
  shadow.position.y = 0.005;
  root.add(shadow);

  // Kubus transaksi.
  const cubeGeo = new RoundedBoxGeometry(0.2, 0.2, 0.2, 2, 0.04);
  const pool = Array.from({ length: 28 }, () => {
    const m = new THREE.Mesh(cubeGeo, steel);
    m.visible = false;
    root.add(m);
    return { m, t: 1, from: new THREE.Vector3(), to: new THREE.Vector3() };
  });
  let poolI = 0;

  let pointerX = 0;
  let pointerY = 0;
  addEventListener('pointermove', (e) => {
    pointerX = e.clientX / innerWidth - 0.5;
    pointerY = e.clientY / innerHeight - 0.5;
  }, { passive: true });

  function resize() {
    const w = canvas.clientWidth;
    const h = canvas.clientHeight;
    if (!w || !h) return;
    renderer.setSize(w, h, false);
    camera.aspect = w / h;
    camera.updateProjectionMatrix();
    draw();
  }
  new ResizeObserver(resize).observe(canvas);

  let visible = true;
  new IntersectionObserver(([e]) => { visible = e.isIntersecting; if (visible) loop(); }).observe(canvas);

  let last = performance.now();
  let elapsed = 0;
  let running = false;
  function step(dt, t) {
    for (const side of ['bids', 'asks']) {
      for (const b of bars[side]) {
        b.h += (b.target - b.h) * Math.min(1, dt * 5);
        b.bar.scale.y = b.h;
        b.bar.position.y = b.h / 2;
        b.cap.position.y = b.h + 0.035;
      }
    }
    if (!reduced) {
      coin.rotation.y = Math.sin(t * 0.6) * 0.45;
      coin.position.y = 3.05 + Math.sin(t * 1.1) * 0.06;
      root.rotation.y += ((-0.22 + pointerX * 0.25) - root.rotation.y) * Math.min(1, dt * 2);
      root.rotation.x += ((pointerY * 0.06) - root.rotation.x) * Math.min(1, dt * 2);
    }
    for (const p of pool) {
      if (p.t >= 1) continue;
      p.t = Math.min(1, p.t + dt * 1.6);
      const k = 1 - (1 - p.t) ** 3;
      p.m.position.lerpVectors(p.from, p.to, k);
      p.m.position.y += Math.sin(k * Math.PI) * 0.9;
      p.m.rotation.x += dt * 5;
      p.m.rotation.y += dt * 3;
      p.m.scale.setScalar(1 - k * 0.7);
      if (p.t >= 1) p.m.visible = false;
    }
  }
  function draw() {
    renderer.render(scene, camera);
  }
  function loop() {
    if (running) return;
    running = true;
    const frame = () => {
      if (!visible || document.hidden) { running = false; return; }
      const now = performance.now();
      const dt = Math.min((now - last) / 1000, 0.05);
      last = now;
      elapsed += dt;
      step(dt, elapsed);
      draw();
      requestAnimationFrame(frame);
    };
    last = performance.now();
    requestAnimationFrame(frame);
  }
  document.addEventListener('visibilitychange', () => { if (!document.hidden) loop(); });

  return {
    /** Perbarui tinggi batang dari data buku: [[harga, qty, jumlahOrder], ...] */
    setBook(book) {
      const all = [...book.bids.slice(0, LEVELS), ...book.asks.slice(0, LEVELS)].map((l) => l[1]);
      const max = Math.max(1, ...all);
      for (const side of ['bids', 'asks']) {
        bars[side].forEach((b, i) => {
          const lvl = book[side][i];
          b.target = lvl ? 0.3 + 1.55 * Math.sqrt(lvl[1] / max) : 0.08;
        });
      }
      if (reduced) { step(1, 0); draw(); }
    },
    /** Transaksi: kubus dari sisi maker (lawan taker) ke koin. */
    trade(takerSide) {
      if (reduced) return;
      const p = pool[poolI++ % pool.length];
      const from = takerSide === 'buy' ? bars.asks[0] : bars.bids[0];
      p.from.set(from.g.position.x, base + from.h + 0.2, 0);
      p.to.set(0, 3.05, 0.2);
      p.t = 0;
      p.m.visible = true;
    },
    start: loop,
  };
}
