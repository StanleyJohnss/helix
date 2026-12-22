// Renders the Coil logo. Run: sh logo/build.sh, or node logo/render-coil.mjs <name> for one image
// One tube wound into a coil. Its color runs through the app's own hues: mint, azure, iris, rose.
import { deflateSync } from 'node:zlib'; import { writeFileSync } from 'node:fs';
const mix = (a, b, t) => a.map((v, i) => v + (b[i] - v) * t), dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2], norm = a => { const l = Math.hypot(...a); return a.map(v => v / l); };
const cl = (x, a = 0, b = 1) => x < a ? a : x > b ? b : x, hex = h => [1, 3, 5].map(i => parseInt(h.slice(i, i + 2), 16) / 255), ss = (a, b, x) => { x = cl((x - a) / (b - a)); return x * x * (3 - 2 * x); };
const HUES = ['#5cf0cb', '#5fb2ff', '#8d72ff', '#ff86c8'].map(hex);
const hue = u => { const s = cl(u) * 3, i = Math.min(2, s | 0); return mix(HUES[i], HUES[i + 1], s - i); };
const L = norm([-.55, .9, .75]), H = norm([-.55, .9, 1.75]);

function scene({ turns, r, rad, height, tilt, lean, phase }) {
  const K = 1440, ST = 24, ct = Math.cos(tilt), st = Math.sin(tilt), cL = Math.cos(lean), sL = Math.sin(lean);
  const P = Array.from({ length: K + 1 }, (_, i) => { const u = i / K, p = u * turns * 2 * Math.PI + phase, x = rad * Math.cos(p), y = height * (.5 - u), z = rad * Math.sin(p), Y = y * ct - z * st, Z = y * st + z * ct; return [x * cL - Y * sL, x * sL + Y * cL, Z]; });
  return p => {
    let bi = 0, bd = 1e9; for (let i = 0; i <= K; i += ST) { const a = P[i], d = (p[0] - a[0]) ** 2 + (p[1] - a[1]) ** 2 + (p[2] - a[2]) ** 2; if (d < bd) { bd = d; bi = i; } }
    let best = 1e9, q, at = 0; for (let i = Math.max(0, bi - ST); i < Math.min(K, bi + ST); i++) { const a = P[i], b = P[i + 1], dx = b[0] - a[0], dy = b[1] - a[1], dz = b[2] - a[2], px = p[0] - a[0], py = p[1] - a[1], pz = p[2] - a[2], t = cl((px * dx + py * dy + pz * dz) / (dx * dx + dy * dy + dz * dz)), ex = px - t * dx, ey = py - t * dy, ez = pz - t * dz, d = ex * ex + ey * ey + ez * ez; if (d < best) { best = d; q = [ex, ey, ez]; at = (i + t) / K; } }
    const l = Math.sqrt(best) || 1e-6; return [l - r, q.map(v => v / l), at];
  };
}
function shade(near, x, y, dark) {
  let z = 1.9, hit; for (let k = 0; k < 70 && z > -1.9; k++) { const q = near([x, y, z]); if (q[0] < .0015) { hit = q; break; } z -= q[0]; }
  if (!hit) return null;
  const [, n, u] = hit, p = [x, y, z], d = Math.max(0, dot(n, L)), f = Math.pow(1 - cl(n[2]), 2.4), at = t => near([p[0] + n[0] * t, p[1] + n[1] * t, p[2] + n[2] * t])[0];
  let sh = 1; for (let k = 0, t = .1; k < 26 && t < 3; k++) { const q = near([p[0] + L[0] * t, p[1] + L[1] * t, p[2] + L[2] * t])[0]; sh = Math.min(sh, 4 * q / t + .15); if (sh < .25) { sh = .25; break; } t += Math.max(.04, q); }
  let ao = 1; for (let k = 1; k < 5; k++) ao -= Math.max(0, k * .1 - at(k * .1)) * .8 / k; ao = cl(ao);
  const g = hue(u), deep = g.map(v => v * v * .92);                       // shade keeps its color instead of going grey
  let c = mix(deep, g, cl(.3 + .85 * d * sh)); c = c.map((v, i) => v * (.62 + .38 * ao) + deep[i] * .05);
  c = mix(c, [1, 1, 1], .2 * ss(.2, 1, n[1]) * sh);                         // sky from above
  c = mix(c, mix(g, [1, 1, 1], dark ? .45 : .7), f * (dark ? .5 : .55));    // rim
  const s = Math.pow(Math.max(0, dot(n, H)), 110) * .95 * sh + Math.pow(Math.max(0, dot(n, H)), 14) * .16 * sh;
  return c.map(v => cl(v + s));
}
const tileD = (x, y) => { const R = 186, q = [Math.abs(x - 512) - 412 + R, Math.abs(y - 512) - 412 + R], a = Math.max(q[0], 0), b = Math.max(q[1], 0); return Math.pow(a ** 2.3 + b ** 2.3, 1 / 2.3) + Math.min(Math.max(q[0], q[1]), 0) - R; };
function png(N, px) {
  const raw = Buffer.alloc(N * (N * 4 + 1)); for (let j = 0; j < N; j++) for (let i = 0; i < N; i++) { const o = (j * N + i) * 4, r = j * (N * 4 + 1) + 1 + i * 4, a = px[o + 3]; for (let k = 0; k < 3; k++) raw[r + k] = a ? Math.round(255 * cl(px[o + k] / a)) : 0; raw[r + 3] = Math.round(255 * cl(a)); }
  const T = Array.from({ length: 256 }, (_, n) => { for (let k = 0; k < 8; k++) n = n & 1 ? 0xedb88320 ^ n >>> 1 : n >>> 1; return n >>> 0; }), crc = b => { let c = ~0; for (const x of b) c = T[(c ^ x) & 255] ^ c >>> 8; return ~c >>> 0; };
  const chunk = (t, d) => { const b = Buffer.concat([Buffer.from(t), d]), h = Buffer.alloc(4), e = Buffer.alloc(4); h.writeUInt32BE(d.length); e.writeUInt32BE(crc(b)); return Buffer.concat([h, b, e]); }, ih = Buffer.alloc(13); ih.writeUInt32BE(N, 0); ih.writeUInt32BE(N, 4); ih[8] = 8; ih[9] = 6;
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk('IHDR', ih), chunk('IDAT', deflateSync(raw, { level: 9 })), chunk('IEND', Buffer.alloc(0))]);
}
// tile: null draws the coil alone, 'light' or 'dark' the full Dock icon on Apple's 1024 grid
function render(file, N, geo, tile, view) {
  const near = scene(geo), S = 2, px = new Float32Array(N * N * 4), scale = tile ? 1024 / view : 0;
  for (let j = 0; j < N * S; j++) for (let i = 0; i < N * S; i++) {
    const X = (i + .5) / N / S * 1024, Y = (j + .5) / N / S * 1024; let col, a = 0;
    if (tile) {
      const d = tileD(X, Y), t = cl((Y - 100) / 824), dk = tile === 'dark';
      if (d < 0) {
        a = 1; col = dk ? mix(hex('#2a2c35'), hex('#111216'), t) : mix(hex('#ffffff'), hex('#dfe0f4'), t);
        const e = Math.hypot((X - 520) / 270, (Y - 822) / 52), s = Math.exp(-e * e * 1.6) * (dk ? .55 : .3); col = mix(col, dk ? [0, 0, 0] : [.33, .25, .62], s);
        col = mix(col, dk ? [1, 1, 1] : [.4, .38, .6], (dk ? .16 : .12) * cl(1 + d / 5));
      } else { const e = Math.max(0, tileD(X, Y - 12) + 6); a = .26 * Math.exp(-e * e / 520) * ss(80, 420, Y); col = [0, 0, 0]; }
    }
    const x = tile ? (X - 512) / 1024 * view : (X / 1024 - .5) * view, y = tile ? (496 - Y) / 1024 * view : (.5 - Y / 1024) * view, c = Math.abs(x) < 1.7 && Math.abs(y) < 1.7 ? shade(near, x, y, tile === 'dark') : null;
    if (c) { col = c; a = 1; } if (!a) continue;
    const o = ((j / S | 0) * N + (i / S | 0)) * 4, w = 1 / S / S; for (let k = 0; k < 3; k++) px[o + k] += col[k] * a * w; px[o + 3] += a * w;
  }
  writeFileSync(new URL(file, import.meta.url), png(N, px));
}
const BIG = { turns: 2.62, r: .235, rad: .84, height: 1.95, tilt: .34, lean: -.24, phase: Math.PI * .98 };
const SMALL = { turns: 1.72, r: .33, rad: .82, height: 1.7, tilt: .3, lean: -.24, phase: Math.PI * .98 };   // 32 px and below
const JOBS = {
  coil: () => render('coil.png', 512, BIG, null, 3.1),
  light: () => render('icon-light.png', 1024, BIG, 'light', 4.2),
  dark: () => render('icon-dark.png', 1024, BIG, 'dark', 4.2),
  'small-light': () => render('icon-small-light.png', 256, SMALL, 'light', 3.75),
  'small-dark': () => render('icon-small-dark.png', 256, SMALL, 'dark', 3.75)
};
for (const k of process.argv[2] ? [process.argv[2]] : Object.keys(JOBS)) JOBS[k]();
