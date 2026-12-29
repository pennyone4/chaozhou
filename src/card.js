/* 排轴卡片的预览：动作、头像、切法沿用 src/core.js 的画法，码用 _collab/reference/card-code.js */
const LOGO = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="16 36 228 176" shape-rendering="geometricPrecision"><path fill="#E9EBEE" d="M16 212C26 108 104 38 244 36C158 62 92 122 70 212Z"/><path fill="#E9EBEE" d="M90 212C102 146 156 100 244 92C194 116 156 156 144 212Z"/><path fill="#F0CE86" d="M164 212C172 178 200 154 244 148C226 162 218 184 216 212Z"/></svg>`;
/* 码画成整数像素的方格，四周留 4 格白边；用哪档纠错、一格几像素由 cardQR 定 */
function qrSVG(text){ const q = cardQR(text), n = q.size + 8, px = q.px; let d = ""; q.m.forEach((r, y) => r.forEach((v, x) => { if (v) d += `M${x + 4} ${y + 4}h1v1h-1z`; })); return `<svg width="${n * px}" height="${n * px}" viewBox="0 0 ${n} ${n}" data-n="${q.size}" data-px="${px}"><path d="${d}" fill="#131416"/></svg>`; }
const cardBody = a => ({name:a.name, sec:a.sec, team:a.team, open:a.open, loop:a.loop});
async function cardHTML(a, o = {}){
  const code = await encodeCard(cardBody(a)), wide = !!o.wide, solo = a.team.length === 1, tag = i => solo ? "" : `<span class="tag">${i + 1}</span>`;
  const row = g => `<div class="r0"><span class="ch">${tag(a.team.indexOf(g.c))}${avatar(g.c)}<b class="c">${CH[g.c].s}</b></span><div class="ac"><div class="ln2">${g.a.map(t => tok(t)).join("")}${solo ? "" : cond(g.x)}</div>${o.note !== false && g.n ? `<div class="nt3">${esc(g.n)}</div>` : ""}</div></div>`;
  const sect = (l, t, c) => l.length ? `<div class="sect ${c}${l.length < 2 ? " solo" : ""}"><i><span class="c">${t}</span></i>${l.map(row).join("")}</div>` : "";
  const head = `<div class="hd"><div class="tl"><h1>${esc(a.name)}</h1>${a.sec ? `<span class="sec"><span class="l">${a.sec}</span><span class="c">${a.loop.length ? "秒 / 轮" : "秒"}</span></span>` : ""}</div><div class="team">${a.team.map((c, i) => `<span class="m">${tag(i)}${avatar(c)}<span class="c">${CH[c].n}</span></span>`).join("")}</div></div>`;
  const say = `<div class="say"><div class="bn">${LOGO}<span class="c">潮轴</span></div><p>存图导入潮轴${wide ? "<br>" : "，"}一键载入实战跟轴</p>${o.by ? `<p class="by">${esc(o.by)}</p>` : ""}</div>`;
  /* 横版没有循环、起手又长的，起手对半分两列 */
  const half = Math.ceil(a.open.length / 2), body = wide && !a.loop.length ? `<div>${sect(a.open.slice(0, half), "启动", "")}</div><div>${sect(a.open.slice(half), "", "")}</div>` : wide && !a.open.length ? `<div>${sect(a.loop, "循环", "loop")}</div>` : wide ? `<div>${sect(a.open, "启动", "")}</div><div>${sect(a.loop, "循环", "loop")}</div>` : sect(a.open, "启动", "") + sect(a.loop, "循环", "loop");
  const qr = `<div class="qr">${qrSVG(code)}</div>`, wideNick = hasLongNick(a.team) ? " wide-nick" : "";
  return wide ? `<div class="card wide${wideNick}"><div class="top">${head}${say}${qr}</div><div class="bd">${body}</div></div>` : `<div class="card${wideNick}"><div class="top">${head}</div><div class="bd">${body}</div><div class="bot">${say}${qr}</div></div>`;
}
/* 一行放不下就折成两行：断在两行最匀的地方，优先断在分组点，不让最后一个动作或切法单独落到下一行。循环的括号收到最后一段的中线 */
function layCard(el){
  el.querySelectorAll(".br").forEach(b => b.remove()); el.querySelectorAll(".k.gap").forEach(g => g.style.display = "");
  el.querySelectorAll(".ln2").forEach(l => { const k = [...l.children], W = l.clientWidth, gap = parseFloat(getComputedStyle(l).columnGap), w = k.map(x => x.offsetWidth + gap), sum = (i, j) => w.slice(i, j).reduce((a, b) => a + b, 0) - gap; if (sum(0, k.length) <= W) return;
    const dot = i => k[i].classList.contains("gap"); let at = 0, low = 1e9; for (let i = 2; i < k.length - 1; i++){ if (dot(i)) continue; const a = sum(0, dot(i - 1) ? i - 1 : i), b = sum(i, k.length), v = Math.max(a, b) - (dot(i - 1) ? 120 : 0); if (Math.max(a, b) <= W && v < low){ low = v; at = i; } }
    if (at){ if (dot(at - 1)) k[at - 1].style.display = "none"; const br = document.createElement("span"); br.className = "br"; k[at].before(br); } });
  el.querySelectorAll(".loop").forEach(s => s.style.setProperty("--last", s.lastElementChild.offsetHeight + "px"));
}
/* 横版固定 1920x1080：动作区从大往小试，放得下、没有哪段要折三行、折行的段也不比原大小多，最大的那档就用它（1.4 到 0.6 倍）。0.6 倍还放不下就返回 0：再小看不清，横版不给用 */
function fitWide(el){ const b = el.querySelector(".bd"), H = 1080 - b.offsetTop - 40, cols = [...b.children], cut = () => b.querySelectorAll(".br").length; layCard(el); const was = cut(); for (let z = 1.4; ; z -= .05){ cols.forEach(c => c.style.zoom = z); layCard(el);
  const fits = (z <= 1 || cut() <= was) && Math.max(...cols.map(c => c.getBoundingClientRect().height)) <= H && [...b.querySelectorAll(".ln2")].every(l => l.scrollWidth <= l.clientWidth + 1 && l.offsetHeight < 52 * 2.5); if (fits) return z; if (z <= .6) return 0; } }

/* 样式表全文：SVG 里和影子节点里都要自带一份。和 overlay.js 取 core.css 的办法一样，不用 fetch（内容安全策略不许） */
const cardCSS = () => ["/core.css", "/card.css"].map(n => [...[...document.styleSheets].find(s => s.href?.endsWith(n)).cssRules].map(r => r.cssText).join("\n")).join("\n");
/* 一条轴 → 成图。排版放在影子节点里量，工作台自己的样式碰不到它；再照 strip-image.js 的办法画到画布上。预览、复制、存盘用的是同一张图
   返回 {blob, w, h}；横版放不下返回 null；轴太长一张码放不下就抛错 */
async function cardImage(a, o = {}){
  const css = cardCSS(), html = await cardHTML(a, o), host = document.createElement("div"); host.style.cssText = "all:initial;position:fixed;left:-9999px;top:0;visibility:hidden";
  const box = host.attachShadow({mode:"open"}); box.innerHTML = `<style>${css}</style>${html}`; document.body.append(host);
  try {
    const c = box.querySelector(".card"), im = [...c.querySelectorAll("img")]; for (const i of im) i.src = await embed(i.src); await Promise.all(im.map(i => i.decode())); layCard(c); if (o.wide && !fitWide(c)) return null;
    const w = c.offsetWidth, h = c.offsetHeight, safe = css.replace(/&/g, "&amp;").replace(/</g, "&lt;");
    const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}"><foreignObject width="${w}" height="${h}"><body xmlns="http://www.w3.org/1999/xhtml" style="margin:0"><style>${safe}</style>${new XMLSerializer().serializeToString(c)}</body></foreignObject></svg>`;
    const pic = new Image(); pic.src = "data:image/svg+xml;charset=utf-8," + encodeURIComponent(svg); await pic.decode();
    const cv = document.createElement("canvas"); cv.width = w; cv.height = h; cv.getContext("2d").drawImage(pic, 0, 0); return {blob:await new Promise(r => cv.toBlob(r, "image/png")), w, h};
  } finally { host.remove(); }
}
