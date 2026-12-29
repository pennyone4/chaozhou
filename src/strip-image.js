/* 插件模式用：把提词条的网页元素转成带透明度的像素，再算出雾面的形状，经后台交给 ReShade 插件画进游戏（做法见 _collab/reference/strip-image.js）。
   切轴动画时只出一张图：中间是终点样子的完整提词条，上下留白放退场小图，把起点终点和动画表交给插件逐帧画。 */

/* 图片最大多大，和 src-tauri/src/plug.rs 是同一对数。四周留白给雾渐隐，左边再多留 62：“起手、循环”和号码牌伸在元素左边外面 */
const PLUG_MAX_W = 5120, PLUG_MAX_H = 1792, PLUG_PAD = 68, PLUG_LEFT = PLUG_PAD + 62;
const PLUG_MAX_PIECES = 10, PLUG_GAP = 4;
/* 背后压暗多少：跟着“底衬”走，默认 60% 时是 0.5 */
function dimOf(scrim){ return Math.min(.9, scrim * 5 / 6); }

/* cubic-bezier(.22,.8,.24,1)，与 core.css 的 --ease 和插件里的 ease_bezier 一致 */
function easeBezier(t){
  if (t <= 0) return 0;
  if (t >= 1) return 1;
  const x1 = .22, y1 = .8, x2 = .24, y2 = 1;
  const cx = 3 * x1, bx = 3 * (x2 - x1) - cx, ax = 1 - cx - bx;
  const cy = 3 * y1, by = 3 * (y2 - y1) - cy, ay = 1 - cy - by;
  const sx = u => ((ax * u + bx) * u + cx) * u, sdx = u => (3 * ax * u + 2 * bx) * u + cx, sy = u => ((ay * u + by) * u + cy) * u;
  let u = t;
  for (let i = 0; i < 6; i++){
    const err = sx(u) - t, d = sdx(u);
    if (Math.abs(err) < 1e-6 || Math.abs(d) < 1e-6) break;
    u -= err / d;
  }
  if (u < 0 || u > 1 || Math.abs(sx(u) - t) > 1e-5){
    let lo = 0, hi = 1; u = t;
    for (let i = 0; i < 20; i++){
      const x = sx(u);
      if (Math.abs(x - t) < 1e-6) break;
      if (x < t) lo = u; else hi = u;
      u = (lo + hi) * .5;
    }
  }
  return sy(u);
}

/* 解析 getComputedStyle().transform 或 inline transform 里的位移与缩放 */
function parseTransform(s){
  if (!s || s === "none") return {ty: 0, s: 1};
  const m = s.match(/^matrix\(([^)]+)\)$/);
  if (m){ const v = m[1].split(",").map(Number); return {ty: v[5] || 0, s: v[0] || 1}; }
  const ty = +(s.match(/translateY\(([^)p]+)/)?.[1] || 0);
  const sc = +(s.match(/scale\(([^)]+)\)/)?.[1] || 1);
  return {ty, s: sc};
}

function copyBytesOk(w, h, usedH){
  const mw = Math.ceil(w / 4), mh = Math.ceil(h / 4), up = (v, s) => Math.ceil(v / s) * s;
  const raw = usedH * w * 4 + 2 * mw * mh <= h * w * 4 + mw * mh;
  const aligned = usedH * up(w * 4, 256) + 2 * up(mw, 256) * mh <= h * up(w * 4, 256) + up(mw, 256) * mh;
  return raw && aligned;
}

/* 计算一个小图在起点和终点的坐标、缩放、不透明度（全部图内像素）。不碰界面，纯函数 */
function pieceMotion(item, ox, oy, k){
  const orig = (item.originY ?? 22) * k, originY = oy + orig;
  if (item.inBody){
    const s0 = item.from.s / item.to.s, a0 = item.from.op / item.to.op;
    return {
      sx: item.sx, sy: item.sy, sw: item.sw, sh: item.sh,
      x0: ox + (item.sx - ox) * s0,
      y0: originY + item.from.ty * k + (item.sy - (originY + item.to.ty * k)) * s0,
      s0, a0,
      x1: item.sx, y1: item.sy, s1: 1, a1: 1,
      fadeMs: item.fadeMs
    };
  }
  const rs = item.renderS || 1;
  return {
    sx: item.sx, sy: item.sy, sw: item.sw, sh: item.sh,
    x0: ox + item.exMin * k * item.from.s,
    y0: originY + item.from.ty * k + (item.eyMin * k - orig) * item.from.s,
    s0: item.from.s / rs, a0: item.from.op,
    x1: ox + item.exMin * k * item.to.s,
    y1: originY + item.to.ty * k + (item.eyMin * k - orig) * item.to.s,
    s1: item.to.s / rs, a1: item.to.op,
    fadeMs: item.fadeMs
  };
}

/* 把页面快照转成 inBody / offBody 候选小图（纯函数，可直接单测） */
function buildMotionSpec(snap, W, H, w, h, k){
  const ox = PLUG_LEFT * k, oy = PLUG_PAD * k, items = [];
  let order = 0;
  const tagLeft = Math.max(0, Math.floor(ox - 30 * k));
  const rwLeft = Math.max(tagLeft + 1, Math.ceil(ox - 4 * k));
  const makeOffLine = (ln, effFrom, fadeMs) => {
    const tagVis = ln.hasTag && ln.tagFromOp > .004;
    const leftOut = ln.hasGrp && tagVis ? 82 : ln.hasGrp ? 48 : tagVis ? 39 : 4;
    const rs = Math.max(.5, Math.min(1, ln.from.s || 1));
    const maxW = Math.floor(w / (k * rs)) - leftOut - 6;
    const exMin = -leftOut, exMax = Math.min(ln.contentW + 6, Math.max(60, maxW));
    const eyMin = -4, eyMax = Math.min(48, Math.max(44, ln.offBottom || 48));
    const sw = Math.min(w, Math.max(1, Math.ceil((exMax - exMin) * rs * k)));
    const sh = Math.max(1, Math.ceil((eyMax - eyMin) * rs * k));
    return {
      order: order++, inBody: false, kind: "ln", lnIdx: ln.idx,
      sw, sh, exMin, eyMin, renderS: rs, originY: 22,
      tagOp: tagVis ? ln.tagFromOp : 0,
      from: {ty: ln.from.ty, s: ln.from.s, op: effFrom},
      to: {ty: ln.to.ty, s: ln.to.s, op: 0},
      fadeMs
    };
  };

  let bodyTop = Math.max(0, Math.floor(oy - 4 * k));
  let bodyBottom = Math.min(h, Math.ceil(oy + 48 * k));

  if (snap.hasMsg){
    items.push({
      order: order++, inBody: true, kind: "msg",
      sx: 0, sy: bodyTop, sw: w, sh: Math.max(1, bodyBottom - bodyTop),
      originY: 0,
      from: {ty: 0, s: 1, op: snap.msgFromOp},
      to: {ty: 0, s: 1, op: 1},
      fadeMs: 160
    });
    for (const ln of snap.lines){
      const effFrom = ln.fromOp * snap.linesFromOp;
      if (effFrom > .004) items.push(makeOffLine(ln, effFrom, 160));
    }
    return {w, h, k, ox, oy, bodyTop, bodyBottom, items};
  }

  const vis = snap.lines.filter(ln => ln.toOp > .004).sort((a, b) => a.to.ty - b.to.ty);
  if (!vis.length) return {w, h, k, ox, oy, bodyTop: 0, bodyBottom: h, items: []};

  const bounds = vis.map(ln => {
    const s = ln.to.s || 1;
    const top = ln.isCur ? 0 : ln.to.ty + 22 - 22 * s;
    const bot = ln.isCur ? (ln.curBottom || 44) : ln.to.ty + 22 + 22 * s;
    return {ln, top, bot};
  });
  bodyTop = Math.max(0, Math.floor(oy + (bounds[0].top - 4) * k));
  bodyBottom = Math.min(h, Math.ceil(oy + (bounds[bounds.length - 1].bot + 4) * k));
  const cuts = [bodyTop];
  for (let i = 0; i < bounds.length - 1; i++){
    const mid = Math.round(oy + (bounds[i].bot + bounds[i + 1].top) * .5 * k);
    cuts.push(Math.max(cuts[cuts.length - 1] + 1, Math.min(bodyBottom - 1, mid)));
  }
  cuts.push(bodyBottom);

  const rowMap = new Map();
  bounds.forEach((b, i) => rowMap.set(b.ln.idx, [cuts[i], cuts[i + 1]]));
  const lineFade = snap.linesFromOp < .99 ? 160 : 200;

  for (const ln of snap.lines){
    const effFrom = ln.fromOp * snap.linesFromOp;
    const effTo = ln.toOp * snap.linesToOp;
    if (effTo > .004){
      const [y0, y1] = rowMap.get(ln.idx), sh = Math.max(1, y1 - y0);
      const tagFrom = effFrom * ln.tagFromOp, tagTo = effTo * ln.tagToOp;
      const splitTag = ln.hasTag && ln.tagToOp > .004 && Math.abs(ln.tagFromOp - ln.tagToOp) > .01 && tagLeft < rwLeft && rwLeft < w;
      if (splitTag){
        if (ln.hasGrp && tagLeft > 0)
          items.push({order: order++, inBody: true, kind: "ln-grp", lnIdx: ln.idx, sx: 0, sy: y0, sw: tagLeft, sh, originY: 22, from: {ty: ln.from.ty, s: ln.from.s, op: effFrom}, to: {ty: ln.to.ty, s: ln.to.s, op: effTo}, fadeMs: lineFade});
        items.push({order: order++, inBody: true, kind: "ln-tag", lnIdx: ln.idx, sx: tagLeft, sy: y0, sw: rwLeft - tagLeft, sh, originY: 22, from: {ty: ln.from.ty, s: ln.from.s, op: tagFrom}, to: {ty: ln.to.ty, s: ln.to.s, op: tagTo}, fadeMs: 160});
        items.push({order: order++, inBody: true, kind: "ln-rw", lnIdx: ln.idx, sx: rwLeft, sy: y0, sw: w - rwLeft, sh, originY: 22, from: {ty: ln.from.ty, s: ln.from.s, op: effFrom}, to: {ty: ln.to.ty, s: ln.to.s, op: effTo}, fadeMs: lineFade});
      } else {
        items.push({order: order++, inBody: true, kind: "ln", lnIdx: ln.idx, sx: 0, sy: y0, sw: w, sh, originY: 22, from: {ty: ln.from.ty, s: ln.from.s, op: effFrom}, to: {ty: ln.to.ty, s: ln.to.s, op: effTo}, fadeMs: lineFade});
        if (ln.hasTag && ln.tagToOp <= .004 && tagFrom > .004){
          const rs = Math.max(.5, Math.min(1, ln.from.s || .75));
          const exMin = -39, exMax = -6, eyMin = 6, eyMax = 38;
          items.push({
            order: order++, inBody: false, kind: "tag", lnIdx: ln.idx,
            sw: Math.min(w, Math.max(1, Math.ceil((exMax - exMin) * rs * k))),
            sh: Math.max(1, Math.ceil((eyMax - eyMin) * rs * k)),
            exMin, eyMin, renderS: rs, originY: 22,
            from: {ty: ln.from.ty, s: ln.from.s, op: tagFrom},
            to: {ty: ln.to.ty, s: ln.to.s, op: 0},
            fadeMs: 160
          });
        }
      }
    } else if (effFrom > .004){
      items.push(makeOffLine(ln, effFrom, lineFade));
    }
  }
  if (snap.msgFromOp > .004){
    const exMin = -4, exMax = Math.min(snap.msgW + 4, Math.floor(w / k) - 4), eyMin = -4, eyMax = 48;
    items.push({
      order: order++, inBody: false, kind: "msg",
      sw: Math.min(w, Math.max(1, Math.ceil((exMax - exMin) * k))),
      sh: Math.max(1, Math.ceil((eyMax - eyMin) * k)),
      exMin, eyMin, renderS: 1, originY: 0,
      from: {ty: 0, s: 1, op: snap.msgFromOp},
      to: {ty: 0, s: 1, op: 0},
      fadeMs: 160
    });
  }
  return {w, h, k, ox, oy, bodyTop, bodyBottom, items};
}

/* 把候选小图排进上下留白并算好每个小图的起终点（纯函数，可直接单测）。
   规则：挨着正文放、小图与正文及小图之间至少隔 4 像素、拷贝量不超改前、最多 10 个，放不下先丢最淡的，仍不行则不做动画 */
function planPieces(spec){
  const {w, h, k, ox, oy} = spec;
  const fallback = {count: 0, bodyTop: 0, bodyBottom: h, usedTop: 0, usedBottom: h, pieces: [], offPlaced: []};
  if (!spec.items || !spec.items.length) return fallback;
  const bodyTop = Math.max(0, Math.min(h - 1, Math.floor(spec.bodyTop)));
  const bodyBottom = Math.max(bodyTop + 1, Math.min(h, Math.ceil(spec.bodyBottom)));

  const moving = spec.items.some(it =>
    Math.abs(it.from.ty - it.to.ty) > .2 || Math.abs(it.from.s - it.to.s) > .004 || Math.abs(it.from.op - it.to.op) > .004
  );
  if (!moving) return fallback;

  const inBody = spec.items.filter(it => it.inBody);
  const offAll = spec.items.filter(it => !it.inBody && it.from.op > .004);
  if (inBody.length > PLUG_MAX_PIECES) return fallback;
  if (!copyBytesOk(w, h, bodyBottom - bodyTop)) return fallback;

  const tryPack = offList => {
    if (inBody.length + offList.length > PLUG_MAX_PIECES) return null;
    const topShelves = [], botShelves = [];
    let usedTop = bodyTop, usedBottom = bodyBottom;
    const placed = [];
    // 同批里高的先排，方便矮的（比如号码牌）并排塞进同一排
    const sorted = [...offList].sort((a, b) => b.sh - a.sh || b.sw - a.sw);
    for (const it of sorted){
      if (it.sw <= 0 || it.sh <= 0 || it.sw > w) return null;
      let best = null;
      const consider = (sx, sy, newTop, newBot, apply) => {
        if (sx < 0 || sx + it.sw > w || sy < 0 || sy + it.sh > h) return;
        if (sy + it.sh > bodyTop - PLUG_GAP && sy < bodyBottom + PLUG_GAP) return;
        const usedH = newBot - newTop;
        if (!copyBytesOk(w, h, usedH)) return;
        if (!best || usedH < best.usedH) best = {sx, sy, newTop, newBot, usedH, apply};
      };
      for (const sh of topShelves)
        if (it.sh <= sh.bottom - sh.top && sh.nextX + PLUG_GAP + it.sw <= w)
          consider(sh.nextX + PLUG_GAP, sh.bottom - it.sh, usedTop, usedBottom, () => { sh.nextX += PLUG_GAP + it.sw; });
      for (const sh of botShelves)
        if (it.sh <= sh.bottom - sh.top && sh.nextX + PLUG_GAP + it.sw <= w)
          consider(sh.nextX + PLUG_GAP, sh.top, usedTop, usedBottom, () => { sh.nextX += PLUG_GAP + it.sw; });
      const topLim = topShelves.length ? topShelves[topShelves.length - 1].top - PLUG_GAP : bodyTop - PLUG_GAP;
      if (topLim - it.sh >= 0){
        const sy = topLim - it.sh;
        consider(0, sy, Math.min(usedTop, sy), usedBottom, () => { topShelves.push({top: sy, bottom: topLim, nextX: it.sw}); });
      }
      const botLim = botShelves.length ? botShelves[botShelves.length - 1].bottom + PLUG_GAP : bodyBottom + PLUG_GAP;
      if (botLim + it.sh <= h){
        const sy = botLim;
        consider(0, sy, usedTop, Math.max(usedBottom, sy + it.sh), () => { botShelves.push({top: sy, bottom: sy + it.sh, nextX: it.sw}); });
      }
      if (!best) return null;
      best.apply();
      usedTop = best.newTop;
      usedBottom = best.newBot;
      placed.push({...it, sx: best.sx, sy: best.sy});
    }
    return {usedTop, usedBottom, placed};
  };

  // 先丢最淡的（按起点有效不透明度降序保留）
  const offKeep = [...offAll].sort((a, b) => b.from.op - a.from.op).slice(0, PLUG_MAX_PIECES - inBody.length);
  let packed = null;
  while (true){
    packed = tryPack(offKeep);
    if (packed) break;
    if (!offKeep.length) return fallback;
    offKeep.pop();
  }
  const all = [...inBody, ...packed.placed].sort((a, b) => a.order - b.order);
  const pieces = all.map(it => pieceMotion(it, ox, oy, k));
  return {count: pieces.length, bodyTop, bodyBottom, usedTop: packed.usedTop, usedBottom: packed.usedBottom, pieces, offPlaced: packed.placed};
}

/* 同步抓取当前过渡起点与目标终点（必须在第一个 await 之前调用！） */
function captureMotion(el){
  if (!el || el.querySelector(".solo")) return null;
  const linesEl = el.querySelector(".lines"), msgEl = el.querySelector(".msg");
  if (!linesEl || !msgEl) return null;
  const hasMsg = el.classList.contains("has-msg");
  const linesFromOp = parseFloat(getComputedStyle(linesEl).opacity) || 0;
  const msgFromOp = parseFloat(getComputedStyle(msgEl).opacity) || 0;
  const lines = [...linesEl.querySelectorAll(".ln")].map((ln, idx) => {
    const cs = getComputedStyle(ln);
    const from = parseTransform(cs.transform);
    const fromOp = parseFloat(cs.opacity) || 0;
    const to = parseTransform(ln.style.transform);
    const toOp = ln.style.opacity === "" ? 1 : parseFloat(ln.style.opacity);
    const tag = ln.querySelector(":scope > .tag");
    const tagFromOp = tag ? (parseFloat(getComputedStyle(tag).opacity) || 0) : 0;
    const isCur = ln.classList.contains("cur"), isPast = ln.classList.contains("past");
    const tagToOp = !tag || isCur || isPast ? 0 : 1;
    const rws = ln.querySelectorAll(".rw"), nt = ln.querySelector(".nt");
    const rwW = rws.length ? Math.max(...[...rws].map(r => r.scrollWidth)) : el.offsetWidth;
    const curBottom = 44 + (rws.length > 1 ? 35 : 0) + (nt ? 20 : 0);
    return {
      idx, isCur, hasGrp: !!ln.querySelector(".grp"), hasTag: !!tag,
      from, fromOp, to, toOp, tagFromOp, tagToOp,
      contentW: Math.ceil(rwW), curBottom, offBottom: 48
    };
  });
  return {
    hasMsg, linesFromOp, linesToOp: hasMsg ? 0 : 1,
    msgFromOp, msgToOp: hasMsg ? 1 : 0,
    msgW: Math.ceil(Math.max(msgEl.scrollWidth || 0, el.offsetWidth || 320)),
    lines
  };
}

/* SVG 里加载不了外部图片，先转成 data 地址，存着反复用。同源图片用画布转即可 */
const embedded = new Map();
async function embed(src){
  if (!embedded.has(src)){ const i = new Image(); i.src = src; await i.decode(); const c = document.createElement("canvas"); c.width = i.naturalWidth; c.height = i.naturalHeight; c.getContext("2d").drawImage(i, 0, 0); embedded.set(src, c.toDataURL("image/png")); }
  return embedded.get(src);
}

/* el = .strip；css = core.css 的全文；k = 1080p 单位换成像素的倍数（含用户大小），图太大时自动缩小。
   motion = 由 captureMotion 在第一个 await 之前同步拍下的起终点快照；有动画时把退场小图排进上下留白，一次只出一张图。
   返回 {k, w, h, text:RGBA 不预乘, mist:单通道, mw, mh, move} */
async function stripImage(el, css, k, {soft = true, motion = null} = {}){
  const W = el.offsetWidth + PLUG_LEFT + PLUG_PAD, H = el.offsetHeight + PLUG_PAD * 2;
  k = Math.min(k, PLUG_MAX_W / W, PLUG_MAX_H / H);
  const w = Math.min(PLUG_MAX_W, Math.ceil(W * k)), h = Math.min(PLUG_MAX_H, Math.ceil(H * k));
  const move = motion ? planPieces(buildMotionSpec(motion, W, H, w, h, k)) : {count: 0, bodyTop: 0, bodyBottom: h, usedTop: 0, usedBottom: h, pieces: [], offPlaced: []};

  const c = el.cloneNode(true), from = [...el.querySelectorAll("img")];
  c.querySelector(".fog")?.remove();
  await Promise.all([...c.querySelectorAll("img")].map(async (i, n) => i.src = await embed(from[n].src)));
  c.classList.remove("off", "edit", "fogged"); c.classList.add("bare");
  Object.assign(c.style, {transform: "none", transition: "none", opacity: 1, left: PLUG_LEFT + "px", top: PLUG_PAD + "px"});

  let extraHtml = "";
  if (move.count > 0 && move.offPlaced.length){
    const host = document.createElement("div");
    host.className = "strip bare" + (el.classList.contains("wide-nick") ? " wide-nick" : "");
    Object.assign(host.style, {position: "absolute", left: "0px", top: "0px", width: W + "px", height: H + "px", transform: "none", transition: "none", opacity: 1, pointerEvents: "none"});
    const srcLines = [...c.querySelectorAll(".lines > .ln")];
    const srcMsg = c.querySelector(".msg");
    for (const it of move.offPlaced){
      const clip = document.createElement("div");
      Object.assign(clip.style, {position: "absolute", left: (it.sx / k) + "px", top: (it.sy / k) + "px", width: (it.sw / k) + "px", height: (it.sh / k) + "px", overflow: "hidden"});
      if (it.kind === "ln" && srcLines[it.lnIdx]){
        const copy = srcLines[it.lnIdx].cloneNode(true);
        copy.classList.remove("cur");
        if (!copy.classList.contains("past")) copy.classList.add("nx");
        const rs = it.renderS || 1;
        Object.assign(copy.style, {position: "absolute", left: (-it.exMin * rs) + "px", top: (-it.eyMin * rs) + "px", width: el.offsetWidth + "px", transformOrigin: "0 0", transform: `scale(${rs})`, transition: "none", opacity: 1});
        const t = copy.querySelector(":scope > .tag");
        if (t) Object.assign(t.style, {transition: "none", opacity: it.tagOp > .004 ? it.tagOp : 0});
        clip.appendChild(copy);
      } else if (it.kind === "tag" && srcLines[it.lnIdx]){
        const srcTag = srcLines[it.lnIdx].querySelector(":scope > .tag");
        if (srcTag){
          const wrap = document.createElement("div");
          wrap.className = "ln nx";
          const rs = it.renderS || 1;
          Object.assign(wrap.style, {position: "absolute", left: (-it.exMin * rs) + "px", top: (-it.eyMin * rs) + "px", width: el.offsetWidth + "px", transformOrigin: "0 0", transform: `scale(${rs})`, transition: "none", opacity: 1});
          const tc = srcTag.cloneNode(true);
          Object.assign(tc.style, {transition: "none", opacity: 1});
          wrap.appendChild(tc);
          clip.appendChild(wrap);
        }
      } else if (it.kind === "msg" && srcMsg){
        const mc = srcMsg.cloneNode(true);
        Object.assign(mc.style, {position: "absolute", left: (-it.exMin) + "px", top: (-it.eyMin) + "px", width: (c.style.getPropertyValue("--cw") || el.offsetWidth + "px"), transition: "none", opacity: 1});
        clip.appendChild(mc);
      }
      host.appendChild(clip);
    }
    extraHtml = new XMLSerializer().serializeToString(host);
  }

  const safe = css.replace(/&/g, "&amp;").replace(/</g, "&lt;");
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="0 0 ${w / k} ${h / k}"><foreignObject width="${W}" height="${H}"><body xmlns="http://www.w3.org/1999/xhtml" style="margin:0;background:none;position:relative;width:${W}px;height:${H}px"><style>${safe}</style>${new XMLSerializer().serializeToString(c)}${extraHtml}</body></foreignObject></svg>`;
  const im = new Image(); im.src = "data:image/svg+xml;charset=utf-8," + encodeURIComponent(svg); await im.decode();
  const cv = document.createElement("canvas"); cv.width = w; cv.height = h; const g = cv.getContext("2d", {willReadFrequently: true}); g.drawImage(im, 0, 0); const text = g.getImageData(0, 0, w, h).data;
  const q = 4, mw = Math.ceil(w / q), mh = Math.ceil(h / q);

  /* 雾：只扫正文 [bodyTop, bodyBottom) 里的可见文字，留白里的退场小图绝不进入终点雾 */
  const mist = new Uint8Array(mw * mh); if (!soft) return {k, w, h, text, mist, mw, mh, move};
  const rows = []; let open = null;
  for (let y = move.bodyTop; y < move.bodyBottom; y++){
    let a = -1, b = -1;
    for (let x = 0, i = y * w * 4 + 3; x < w; x++, i += 4) if (text[i] > 127){ if (a < 0) a = x; b = x; }
    if (a < 0){ open = null; continue; }
    if (!open) rows.push(open = {y1: y, y2: y, x1: a, x2: b}); else { open.y2 = y; open.x1 = Math.min(open.x1, a); open.x2 = Math.max(open.x2, b); }
  }
  const m = document.createElement("canvas"); m.width = mw; m.height = mh; const f = m.getContext("2d", {willReadFrequently: true}); f.filter = `blur(${18.3 * k / q}px)`;
  const p = new Path2D(); for (const r of rows) if (r.y2 - r.y1 >= 6 * k) p.rect((r.x1 - 10.5 * k) / q, (r.y1 - 6.75 * k) / q, (r.x2 - r.x1 + 21 * k) / q, (r.y2 - r.y1 + 13.5 * k) / q); f.fill(p, "nonzero");
  const d = f.getImageData(0, 0, mw, mh).data; for (let i = 0; i < mist.length; i++) mist[i] = Math.min(255, d[i * 4 + 3] * 1.12);
  return {k, w, h, text, mist, mw, mh, move};
}

/* 文字图大半是透明的，整张传给后台太慢，只传有东西的段：{跳过几个点, 接着几个点, 这些点} 一段段接起来，正好铺满整段。中间只空一两个点的不拆开 */
function packRuns(text){
  const px = new Uint32Array(text.buffer, text.byteOffset, text.length / 4), n = px.length, out = new Uint32Array(n + (n >> 1) + 4), ink = i => i < n && px[i] >>> 24 !== 0;
  let i = 0, o = 0;
  while (i < n){
    const from = i; while (i < n && !ink(i)) i++;
    const start = i; while (ink(i) || ink(i + 1) && i < n || ink(i + 2) && i < n) i++;
    out[o++] = start - from; out[o++] = i - start; out.set(px.subarray(start, i), o); o += i - start;
  }
  return new Uint8Array(out.buffer, 0, o * 4);
}

/* 拼给后台的二进制（格式见 plug.rs v3）：48 字节头 + count*48 小图表 + used 行的文字 runs + 终点雾 (+ count>0 时接起点雾) */
function stripOrder(img, at, dim, opacity){
  const mv = img.move || {count: 0, bodyTop: 0, bodyBottom: img.h, usedTop: 0, usedBottom: img.h, pieces: []};
  const count = mv.count || 0;
  const usedSlice = img.text.subarray(mv.usedTop * img.w * 4, mv.usedBottom * img.w * 4);
  const text = packRuns(usedSlice);
  const piecesLen = count * 48, mist2Len = count > 0 ? img.mist.length : 0;
  const out = new Uint8Array(48 + piecesLen + text.length + img.mist.length + mist2Len), v = new DataView(out.buffer);
  v.setInt32(0, Math.round(at.x - PLUG_LEFT * img.k), true);
  v.setInt32(4, Math.round(at.y - PLUG_PAD * img.k), true);
  v.setUint32(8, img.w, true);
  v.setUint32(12, img.h, true);
  v.setFloat32(16, dim, true);
  v.setFloat32(20, 9.75 * img.k, true);
  v.setFloat32(24, opacity, true);
  v.setUint32(28, count, true);
  v.setUint32(32, mv.bodyTop, true);
  v.setUint32(36, mv.bodyBottom, true);
  v.setUint32(40, mv.usedTop, true);
  v.setUint32(44, mv.usedBottom, true);
  for (let i = 0; i < count; i++){
    const pc = mv.pieces[i], o = 48 + i * 48;
    v.setUint16(o, pc.sx, true); v.setUint16(o + 2, pc.sy, true); v.setUint16(o + 4, pc.sw, true); v.setUint16(o + 6, pc.sh, true);
    v.setFloat32(o + 8, pc.x0, true); v.setFloat32(o + 12, pc.y0, true); v.setFloat32(o + 16, pc.s0, true); v.setFloat32(o + 20, pc.a0, true);
    v.setFloat32(o + 24, pc.x1, true); v.setFloat32(o + 28, pc.y1, true); v.setFloat32(o + 32, pc.s1, true); v.setFloat32(o + 36, pc.a1, true);
    v.setFloat32(o + 40, pc.fadeMs, true); v.setUint32(o + 44, 0, true);
  }
  const textAt = 48 + piecesLen;
  out.set(text, textAt);
  out.set(img.mist, textAt + text.length);
  if (count > 0) out.set(img.mist2?.length === img.mist.length ? img.mist2 : img.mist, textAt + text.length + img.mist.length);
  return out;
}
