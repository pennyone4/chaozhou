/* 排轴卡片的暗码：一条轴 <-> 一串 CZ1: 开头的字 -> 二维码点阵。纯函数，网页和 Node 都能直接跑。
   自测：node _collab/reference/card-code-check.mjs
   两张表只许往后加，不许插队、不许删：老卡片里存的是序号。 */
const CARD_WHO = ("anna jingran daniya aimisi moning jiabeilina lupa bulante changli anke chixia motefei suisui luosela feixue kelaita zhezhi lingyang youhu baizhi sanhua " +
  "suoming xin rover_lei libeika aogusita xiangliyao yinlin kakaluo buling dengdeng yuanwu qingxiao xigelika qiuyuan younuo xiakong katixiya jiyan rover_feng jianxin yangyang qiushui " +
  "luxier lili luxi luhesi linnai zanni feibi shouanren jinxi rover_guang weilinai xuanling qianxiao fuluoluo kanteleila luokeke chun rover_an danjin taoqi").split(" ");
const CARD_ACT = "| 变奏 延奏 A AA AAA AAAA AAAAA A1 A2 A3 A4 A5 Z E R Q F 闪 跳 下落 强A 强AA 强AAA 强AAAA 强Z 强E 强R 强Q 长A 长Z 长E 长R 长Q 跳×2 跳×3".split(" ");
const CARD_END = ["", "协奏满", "合轴", "后撤步"], OWN = 127, OPT = 128;

/* ---------- 一条轴 <-> 字节 ----------
   数都按“每字节 7 位、最高位表示还有”存，长短不限。秒数乘 10 存，留一位小数
   秒数 | 名字 | 三个人的序号 | 起手段数 | 循环段数 | 每段：[谁 2 位, 怎么切 3 位, 有备注 1 位] 动作数 动作... 备注
   表里没有的动作和切法原样存字；动作最高位表示“有就打” */
function packAxis(a){
  const o = [], num = n => { for (; n > 127; n = Math.floor(n / 128)) o.push(n % 128 | 128); o.push(n); }, str = s => { const b = new TextEncoder().encode(s); num(b.length); o.push(...b); };
  num(Math.max(0, Math.round((a.sec || 0) * 10))); str(a.name);
  if (!a.team.length || a.team.length > 3 || new Set(a.team).size !== a.team.length) throw Error("码不对");
  for (const c of a.team){ const i = CARD_WHO.indexOf(c); if (i < 0 || i >= OWN) throw Error("角色表里没有 " + c); o.push(i); }
  for (let i = a.team.length; i < 3; i++) o.push(127);
  num(a.open.length); num(a.loop.length);
  for (const g of [...a.open, ...a.loop]){
    const e = CARD_END.indexOf(g.x || ""); o.push(a.team.indexOf(g.c) | (e < 0 ? 7 : e) << 2 | (g.n ? 32 : 0)); num(g.a.length); if (e < 0) str(g.x);
    for (const t of g.a){ const opt = t.endsWith("?") ? OPT : 0, b = opt ? t.slice(0, -1) : t, i = CARD_ACT.indexOf(b); if (i < 0){ o.push(OWN | opt); str(b); } else o.push(i | opt); }
    if (g.n) str(g.n);
  }
  return Uint8Array.from(o);
}
function unpackAxis(b){
  let p = 0; const u = () => { if (p >= b.length) throw Error("码不完整"); return b[p++]; }, num = () => { let n = 0, k = 1, x; do { x = u(); n += (x & 127) * k; k *= 128; if (n > 1e6) throw Error("码不对"); } while (x & 128); return n; }, str = () => { const n = num(); if (p + n > b.length) throw Error("码不完整"); p += n; return new TextDecoder("utf-8", {fatal:true}).decode(b.slice(p - n, p)); };
  const sec = num() / 10, name = str(), slots = [u(), u(), u()];
  while (slots.at(-1) === 127) slots.pop();
  if (!slots.length || slots.includes(127) || new Set(slots).size !== slots.length) throw Error("码不对");
  const team = slots.map(i => { if (!CARD_WHO[i]) throw Error("卡片里有新角色"); return CARD_WHO[i]; }), no = num(), nl = num();
  const seg = () => { const h = u(), n = num(), e = h >> 2 & 7, c = team[h & 3]; if (!c) throw Error("码不对"); const x = e === 7 ? str() : CARD_END[e]; if (x === undefined) throw Error("卡片来自更新的版本"); const a = [];
    for (let i = 0; i < n; i++){ const t = u(), k = t & 127, s = k === OWN ? str() : CARD_ACT[k]; if (s === undefined) throw Error("卡片来自更新的版本"); a.push(t & OPT ? s + "?" : s); }
    return {c, a, x, n:h & 32 ? str() : ""}; };
  const open = Array.from({length:no}, seg), loop = Array.from({length:nl}, seg); if (p !== b.length) throw Error("码不对");
  return {name, sec, team, open, loop};
}

/* ---------- 字节 <-> 字 ----------
   首字节说明压没压缩，末两字节校验；base45（RFC 9285）正好是二维码的“字母数字”模式，一个字只占 5.5 位 */
const B45 = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:", HEAD = "CZ1:";
const crc16 = b => { let c = 0xFFFF; for (const x of b){ c ^= x << 8; for (let i = 0; i < 8; i++) c = c & 0x8000 ? (c << 1 ^ 0x1021) & 0xFFFF : c << 1 & 0xFFFF; } return c; };
const pump = async (b, S, limit = 1e5) => { const r = new Blob([b]).stream().pipeThrough(S).getReader(), out = []; let n = 0; for (;;){ const {done, value} = await r.read(); if (done) break; n += value.length; if (n > limit) throw Error("码不对"); out.push(...value); } return Uint8Array.from(out); };
async function encodeCard(axis){
  const raw = packAxis(axis), z = await pump(raw, new CompressionStream("deflate-raw")), b = z.length < raw.length ? [1, ...z] : [0, ...raw], c = crc16(b); b.push(c >> 8, c & 255);
  let s = HEAD; for (let i = 0; i < b.length; i += 2){ if (i + 1 < b.length){ const n = b[i] * 256 + b[i+1]; s += B45[n % 45] + B45[(n / 45 | 0) % 45] + B45[n / 2025 | 0]; } else s += B45[b[i] % 45] + B45[b[i] / 45 | 0]; }
  return s;
}
async function decodeCard(s){
  s = s.trim(); if (!/^CZ\d+:/.test(s)) throw Error("不是潮轴的码"); if (!s.startsWith(HEAD)) throw Error("卡片来自更新的版本");
  const v = [...s.slice(HEAD.length)].map(c => B45.indexOf(c)), b = []; if (v.includes(-1) || v.length % 3 === 1) throw Error("码不完整");
  for (let i = 0; i < v.length; i += 3){ if (i + 2 < v.length){ const n = v[i] + v[i+1] * 45 + v[i+2] * 2025; if (n > 65535) throw Error("码不完整"); b.push(n >> 8, n & 255); } else { const n = v[i] + v[i+1] * 45; if (n > 255) throw Error("码不完整"); b.push(n); } }
  if (b.length < 4 || crc16(b.slice(0, -2)) !== b[b.length-2] * 256 + b[b.length-1]) throw Error("码不完整");
  const body = Uint8Array.from(b.slice(1, -2)); return unpackAxis(b[0] ? await pump(body, new DecompressionStream("deflate-raw")) : body);
}

/* ---------- 二维码（ISO 18004），只做字母数字模式。纠错三档：H 约三成的格子坏了还能读，Q 两成五，M 一成五 ---------- */
const QR_EC = {M:{bits:0, per:[10,16,26,18,24,16,18,22,22,26,30,22,22,24,24,28,28,26,26,26], n:[1,1,1,2,2,4,4,4,5,5,5,8,9,9,10,10,11,13,14,16]},
  Q:{bits:3, per:[13,22,18,26,18,24,18,22,20,24,28,26,24,20,30,24,28,28,26,30], n:[1,1,2,2,4,4,6,6,8,8,8,10,12,16,12,17,16,18,21,20]},
  H:{bits:2, per:[17,28,22,16,22,28,26,26,24,28,24,28,22,24,24,30,28,28,26,28], n:[1,1,2,4,4,4,5,6,8,8,11,11,16,16,18,16,19,21,25,25]}};
const qrRaw = v => { let r = (16 * v + 128) * v + 64; if (v >= 2){ const n = (v / 7 | 0) + 2; r -= (25 * n - 10) * n - 55; if (v >= 7) r -= 36; } return r >> 3; };
const qrData = (v, L) => qrRaw(v) - QR_EC[L].per[v-1] * QR_EC[L].n[v-1];
const gmul = (x, y) => { let z = 0; for (let i = 7; i >= 0; i--){ z = z << 1 ^ (z >> 7) * 0x11D; z ^= (y >> i & 1) * x; } return z; };
function rsParity(data, n){
  const g = Array(n).fill(0); g[n-1] = 1; let root = 1;
  for (let i = 0; i < n; i++){ for (let j = 0; j < n; j++){ g[j] = gmul(g[j], root); if (j + 1 < n) g[j] ^= g[j+1]; } root = gmul(root, 2); }
  const r = Array(n).fill(0); for (const b of data){ const f = b ^ r.shift(); r.push(0); g.forEach((c, i) => r[i] ^= gmul(c, f)); } return r;
}
function qrWords(text, L){
  let v = 1, bits; for (; ; v++){ if (v > 20) throw Error("轴太长，一张码放不下"); const head = 4 + (v < 10 ? 9 : 11), need = head + (text.length >> 1) * 11 + text.length % 2 * 6; if (need <= qrData(v, L) * 8) break; }
  bits = []; const put = (x, n) => { for (let i = n - 1; i >= 0; i--) bits.push(x >> i & 1); };
  put(2, 4); put(text.length, v < 10 ? 9 : 11); for (let i = 0; i < text.length; i += 2) i + 1 < text.length ? put(B45.indexOf(text[i]) * 45 + B45.indexOf(text[i+1]), 11) : put(B45.indexOf(text[i]), 6);
  const cap = qrData(v, L) * 8; put(0, Math.min(4, cap - bits.length)); put(0, -bits.length & 7); for (let p = 0xEC; bits.length < cap; p ^= 0xEC ^ 0x11) put(p, 8);
  const data = []; for (let i = 0; i < bits.length; i += 8) data.push(bits.slice(i, i + 8).reduce((a, b) => a << 1 | b, 0));
  const nb = QR_EC[L].n[v-1], ec = QR_EC[L].per[v-1], raw = qrRaw(v), short = nb - raw % nb, len = (raw / nb | 0) - ec, blocks = []; for (let i = 0, k = 0; i < nb; i++){ const d = data.slice(k, k += len + (i < short ? 0 : 1)); blocks.push({d, e:rsParity(d, ec)}); }
  const out = [], from = []; for (let i = 0; i <= len; i++) blocks.forEach((b, j) => { if (i < b.d.length){ out.push(b.d[i]); from.push(j); } }); for (let i = 0; i < ec; i++) blocks.forEach((b, j) => { out.push(b.e[i]); from.push(j); });
  return {v, out, from, ec, data, blocks};
}
function qrMatrix(text, L = "H"){
  const w = qrWords(text, L), v = w.v, S = 17 + 4 * v, m = Array.from({length:S}, () => Array(S).fill(0)), fn = Array.from({length:S}, () => Array(S).fill(false)), at = Array.from({length:S}, () => Array(S).fill(-1));
  const F = (x, y, d) => { m[y][x] = +d; fn[y][x] = true; };
  for (let i = 0; i < S; i++){ F(6, i, i % 2 === 0); F(i, 6, i % 2 === 0); }
  for (const [cx, cy] of [[3, 3], [S-4, 3], [3, S-4]]) for (let dy = -4; dy <= 4; dy++) for (let dx = -4; dx <= 4; dx++){ const x = cx + dx, y = cy + dy, d = Math.max(Math.abs(dx), Math.abs(dy)); if (x >= 0 && y >= 0 && x < S && y < S) F(x, y, d !== 2 && d !== 4); }
  if (v > 1){ const n = (v / 7 | 0) + 2, step = Math.ceil((v * 4 + 4) / (n * 2 - 2)) * 2, P = [6]; for (let p = S - 7; P.length < n; p -= step) P.splice(1, 0, p);
    P.forEach((x, i) => P.forEach((y, j) => { if (i === 0 && j === 0 || i === 0 && j === n - 1 || i === n - 1 && j === 0) return; for (let dy = -2; dy <= 2; dy++) for (let dx = -2; dx <= 2; dx++) F(x + dx, y + dy, Math.max(Math.abs(dx), Math.abs(dy)) !== 1); })); }
  const format = k => { const d = QR_EC[L].bits << 3 | k; let r = d; for (let i = 0; i < 10; i++) r = r << 1 ^ (r >> 9) * 0x537; const b = (d << 10 | r) ^ 0x5412, q = i => b >> i & 1;
    for (let i = 0; i < 6; i++) F(8, i, q(i)); F(8, 7, q(6)); F(8, 8, q(7)); F(7, 8, q(8)); for (let i = 9; i < 15; i++) F(14 - i, 8, q(i));
    for (let i = 0; i < 8; i++) F(S - 1 - i, 8, q(i)); for (let i = 8; i < 15; i++) F(8, S - 15 + i, q(i)); F(8, S - 8, 1); };
  format(0);
  if (v >= 7){ let r = v; for (let i = 0; i < 12; i++) r = r << 1 ^ (r >> 11) * 0x1F25; const b = v << 12 | r; for (let i = 0; i < 18; i++){ const x = S - 11 + i % 3, y = i / 3 | 0; F(x, y, b >> i & 1); F(y, x, b >> i & 1); } }
  let k = 0; for (let r = S - 1; r >= 1; r -= 2){ if (r === 6) r = 5; for (let t = 0; t < S; t++) for (let j = 0; j < 2; j++){ const x = r - j, y = (r + 1 & 2) === 0 ? S - 1 - t : t; if (!fn[y][x] && k < w.out.length * 8){ m[y][x] = w.out[k >> 3] >> 7 - (k & 7) & 1; at[y][x] = k++; } } }
  const MASK = [(x, y) => (x + y) % 2, (x, y) => y % 2, x => x % 3, (x, y) => (x + y) % 3, (x, y) => ((x / 3 | 0) + (y / 2 | 0)) % 2, (x, y) => x * y % 2 + x * y % 3, (x, y) => (x * y % 2 + x * y % 3) % 2, (x, y) => ((x + y) % 2 + x * y % 3) % 2];
  const flip = i => { for (let y = 0; y < S; y++) for (let x = 0; x < S; x++) if (!fn[y][x] && MASK[i](x, y) === 0) m[y][x] ^= 1; };
  const cost = () => { let c = 0, dark = 0; const line = a => { let run = 1; for (let i = 1; i <= S; i++){ if (i < S && a[i] === a[i-1]) run++; else { if (run >= 5) c += run - 2; run = 1; } } const s = a.join(""); for (const p of ["10111010000", "00001011101"]) for (let i = s.indexOf(p); i >= 0; i = s.indexOf(p, i + 1)) c += 40; };
    for (let i = 0; i < S; i++){ line(m[i]); line(m.map(r => r[i])); m[i].forEach(d => dark += d); } for (let y = 1; y < S; y++) for (let x = 1; x < S; x++) if (m[y][x] === m[y-1][x] && m[y][x] === m[y][x-1] && m[y][x] === m[y-1][x-1]) c += 3; return c + Math.floor(Math.abs(dark / S / S - .5) * 20) * 10; };
  let best = 0, low = Infinity; for (let i = 0; i < 8; i++){ flip(i); format(i); const c = cost(); if (c < low){ low = c; best = i; } flip(i); } flip(best); format(best);
  return {size:S, m, mask:best, version:v, at, from:w.from, ec:w.ec, level:L};
}
/* 码在图上约 300 见方（连四周 4 格白边）。三档里挑格子画得最大的，一样大就用纠错高的：实测图被缩小以后，先坏的是格子太小、找不到码，不是个别格子认错
   一格最少 4 像素，轴太长时码会超过 300；连 M 档都放不下就报错。返回里的 px 是一格几像素 */
function cardQR(text){ let best = null; for (const L of ["H", "Q", "M"]){ let v = 1; while (v <= 20 && 4 + (v < 10 ? 9 : 11) + (text.length >> 1) * 11 + text.length % 2 * 6 > qrData(v, L) * 8) v++; if (v > 20) continue; const n = 25 + 4 * v, px = Math.max(4, Math.floor(300 / n)); if (!best || px > best.px || px === 4 && best.n * 4 > 300 && n < best.n) best = {L, px, n}; }
  if (!best) throw Error("轴太长，一张码放不下"); return {...qrMatrix(text, best.L), px:best.px}; }
Object.assign(globalThis, {cardQR, CARD_WHO, CARD_ACT, packAxis, unpackAxis, encodeCard, decodeCard, qrWords, qrMatrix, qrData});
