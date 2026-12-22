// Renders logo/coil.png: one glossy tube wound into a coil. Run: node logo/render-coil.mjs
import { deflateSync } from 'node:zlib'; import { writeFileSync } from 'node:fs';
const N = 640, SS = 2, R = .235, K = 1440, ST = 24, TURNS = 2.5;
// one tube wound into a coil, tilted toward the viewer
const rot = ([x, y, z]) => { const b = .3, a = -.26, Y = y * Math.cos(b) - z * Math.sin(b), Z = y * Math.sin(b) + z * Math.cos(b); return [x * Math.cos(a) - Y * Math.sin(a), x * Math.sin(a) + Y * Math.cos(a), Z]; };
const P = Array.from({ length: K + 1 }, (_, i) => { const u = i / K, p = u * TURNS * 2 * Math.PI + Math.PI; return rot([.86 * Math.cos(p), 1.02 - 2.04 * u, .86 * Math.sin(p)]); });
function near(p) {
  let bi = 0, bd = 1e9; for (let i = 0; i <= K; i += ST) { const a = P[i], d = (p[0] - a[0]) ** 2 + (p[1] - a[1]) ** 2 + (p[2] - a[2]) ** 2; if (d < bd) { bd = d; bi = i; } }
  let best = 1e9, q, at = 0; for (let i = Math.max(0, bi - ST); i < Math.min(K, bi + ST); i++) { const a = P[i], b = P[i + 1], dx = b[0] - a[0], dy = b[1] - a[1], dz = b[2] - a[2], px = p[0] - a[0], py = p[1] - a[1], pz = p[2] - a[2]; let t = (px * dx + py * dy + pz * dz) / (dx * dx + dy * dy + dz * dz); t = t < 0 ? 0 : t > 1 ? 1 : t; const ex = px - t * dx, ey = py - t * dy, ez = pz - t * dz, d = ex * ex + ey * ey + ez * ez; if (d < best) { best = d; q = [ex, ey, ez]; at = (i + t) / K; } }
  const l = Math.sqrt(best); return [l - R, q.map(v => v / l), at];
}
const mix = (a, b, t) => a.map((v, i) => v + (b[i] - v) * t), dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2], norm = a => { const l = Math.hypot(...a); return a.map(v => v / l); };
const L = norm([-.5, .85, .7]), H = norm([-.5, .85, 1.7]);
const W = N * SS, out = new Float32Array(N * N * 4);
for (let j = 0; j < W; j++) for (let i = 0; i < W; i++) {
  const x = (i + .5) / W * 3.2 - 1.6, y = 1.6 - (j + .5) / W * 3.2; let z = 1.7, hit = null;
  for (let k = 0; k < 60 && z > -1.7; k++) { const r = near([x, y, z]); if (r[0] < .002) { hit = r; break; } z -= r[0]; }
  if (!hit) continue;
  const [, n, id] = hit, p = [x, y, z], f = Math.pow(1 - Math.max(0, n[2]), 2.2), d = Math.max(0, dot(n, L));
  let sh = 1; for (let k = 1, t = .12; k < 24 && t < 3; k++) { const q = near([p[0] + L[0] * t, p[1] + L[1] * t, p[2] + L[2] * t])[0]; sh = Math.min(sh, 5 * q / t + .1); if (sh < .1) { sh = .1; break; } t += Math.max(.04, q); }
  let ao = 1; for (let k = 1; k < 5; k++) { const t = k * .1; ao -= Math.max(0, t - near([p[0] + n[0] * t, p[1] + n[1] * t, p[2] + n[2] * t])[0]) * .9 / k; }
  // color runs along the tube: ice, violet, pink
  const g = id < .5 ? mix([.62, .9, 1], [.5, .36, 1], id * 2) : mix([.5, .36, 1], [1, .5, .78], id * 2 - 1);
  let c = mix(g, [1, 1, 1], .18 * (.5 + .5 * n[1])).map(q => q * (.62 + .5 * d * sh) * (.45 + .55 * Math.max(0, ao)));
  c = mix(c, mix(g, [1, 1, 1], .6), f * .6);
  const s = Math.pow(Math.max(0, dot(n, H)), 90) * .85 * Math.max(0, sh), o = ((j / SS | 0) * N + (i / SS | 0)) * 4;
  for (let k = 0; k < 3; k++) out[o + k] += Math.min(1, c[k] + s); out[o + 3] += 1;
}
const raw = Buffer.alloc(N * (N * 4 + 1)); for (let j = 0; j < N; j++) for (let i = 0; i < N; i++) { const o = (j * N + i) * 4, r = j * (N * 4 + 1) + 1 + i * 4, a = out[o + 3]; for (let k = 0; k < 3; k++) raw[r + k] = a ? Math.round(255 * Math.pow(out[o + k] / a, .88)) : 0; raw[r + 3] = Math.round(255 * a / SS / SS); }
const T = Array.from({ length: 256 }, (_, n) => { for (let k = 0; k < 8; k++) n = n & 1 ? 0xedb88320 ^ n >>> 1 : n >>> 1; return n >>> 0; }), crc = b => { let c = ~0; for (const x of b) c = T[(c ^ x) & 255] ^ c >>> 8; return ~c >>> 0; };
const chunk = (t, d) => { const b = Buffer.concat([Buffer.from(t), d]), h = Buffer.alloc(4), e = Buffer.alloc(4); h.writeUInt32BE(d.length); e.writeUInt32BE(crc(b)); return Buffer.concat([h, b, e]); };
const ih = Buffer.alloc(13); ih.writeUInt32BE(N, 0); ih.writeUInt32BE(N, 4); ih[8] = 8; ih[9] = 6;
writeFileSync(new URL('coil.png', import.meta.url), Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk('IHDR', ih), chunk('IDAT', deflateSync(raw, { level: 9 })), chunk('IEND', Buffer.alloc(0))]));
