/* 共用界面：动作渲染、提词条、场景。数据与对位在 axes.js，悬浮窗与工作台用同一份。定稿见 _collab/golden/m0-ui-v3 */
const ASSET = "assets/";
const esc = s => String(s).replace(/[&<>"]/g, m => ({"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;"}[m]));
/* 中英混排：字母数字与汉字分开包，各自补垂直偏移 */
const mix = s => esc(s).replace(/[A-Za-z0-9.×+]+|[^A-Za-z0-9.×+\s]+/g, m => /[A-Za-z0-9.×+]/.test(m[0]) ? `<span class="l">${m}</span>` : `<span class="c">${m}</span>`);

function tok(t, attr = ""){
  if (t === "|") return `<i class="k gap"${attr}></i>`;
  let cls = "k", s = t;
  if (/\?$/.test(s)){ cls += " opt"; s = s.slice(0, -1); }
  if (s === "变奏" || s === "延奏") return `<i class="${cls} auto"${attr}><span class="c">${s}</span></i>`;
  const m = s.match(/^(.*?)(?:×(\d+))?$/), pre = m[1].match(/^([强长])(?=[A-Z])/), base = pre ? m[1].slice(1) : m[1];
  if (/^R\d?$/.test(base)) cls += " r";
  return `<i class="${cls}"${attr}>${pre ? `<span class="c">${pre[1]}</span>` : ""}${/^[A-Z]+\d*$/.test(base) ? `<span class="l">${base}</span>` : mix(base)}${m[2] ? `<span class="l x">×${m[2]}</span>` : ""}</i>`;
}
const avatar = c => { const h = CH[c]; return h ? `<span class="av"><img class="f" src="${ASSET}av/${h.img}.webp" alt="${h.n}" draggable="false"><img class="e" src="${ASSET}el-${h.el}.png" alt="${h.eln}" draggable="false"></span>` : `<span class="av"></span>`; };
const condText = x => x === "协奏满" ? "协奏满切" : x === "合轴" ? "合轴切" : x ? x + "切" : "切";
const cond = x => `<span class="cond${x === "协奏满" || x === "同奏" ? " full" : ""}"><span class="c">${esc(condText(x))}</span></span>`;
const steps = g => g.a.filter(t => t !== "|").length;

/* ---------- 提词条 ----------
   lines：1 / "auto" / 5。auto = 当前 + 下一段；下一段只有三下以内时再多给一段，连着快切也看得见后手 */
/* 一行最宽 460，和右下角技能键差不多宽；再长就折行。ROOM = 当前段折两行再加两段后续的高度，MID = 常见的一段有多宽 */
const CAP = 460, ROW2 = 35, STEP = 34, NOTE = 24, ROOM = 44 + ROW2 + 2 * STEP, MID = 300;
const SOLO_TIERS = [[24, 34], [20, 29], [17, 25]], SOLO_ROOM = 204, isSolo = ax => ax.team.length === 1;
const soloHTML = (ax, note) => { const row = (g, i, l, t) => `<div class="sr${t === "循环" && !i && ax.open.length ? " lp" : ""}">${i ? "" : `<span class="grp"><span class="c">${t}</span></span>`}<span class="who">${!i && (t === "启动" || !ax.open.length) ? `${avatar(g.c)}<b class="c">${CH[g.c].s}</b>` : ""}</span><div class="ac">${g.a.map(x => tok(x)).join("")}${note && g.n ? `<div class="nt">${esc(g.n)}</div>` : ""}</div></div>`;
  return ax.open.map((g, i, l) => row(g, i, l, "启动")).join("") + ax.loop.map((g, i, l) => row(g, i, l, "循环")).join(""); };

class Strip {
  constructor(host, o = {}){
    this.o = Object.assign({axis:AXES[0], n:0, lines:"auto", size:1, scrim:.6, note:false}, o);
    this.el = document.createElement("div"); this.el.className = "strip"; this.el.setAttribute("aria-label", "潮轴提词条");
    this.el.innerHTML = `<div class="lines"></div><div class="msg"></div><div class="frame"></div>`;
    host.appendChild(this.el); this.box = this.el.firstChild; this.nodes = new Map(); this.track = new Follow(this.o.axis, this.o.n);
    this.measure(); this.draw(true);                                   /* 首次出现直接到位，不走换段动画 */
  }
  /* 号位取自游戏里认出来的队伍顺序，不写死在轴里 */
  slot(c){ return (this.o.order || this.o.axis.team).indexOf(c) + 1 || ""; }
  tail(g, nx){ return `<span class="tail">${cond(g.x)}${this.o.lines === 1 && nx ? `<span class="tag">${this.slot(nx.c)}</span>` : ""}</span>`; }
  line(n){
    const ax = this.o.axis, g = segAt(ax, n), nx = segAt(ax, n + 1), L = ax.loop.length, lay = this.lay[rowOf(ax, n)], b = lay ? lay.b : 0;
    const grp = n === 0 && ax.open.length ? "启动" : L && n >= ax.open.length && (n - ax.open.length) % L === 0 ? "循环" : "";
    const T = a => a.map(t => tok(t)).join(""), end = nx ? this.tail(g, nx) : `<span class="tail"><span class="cond"><span class="c">收尾</span></span></span>`;
    return `${grp ? `<span class="grp"><span class="c">${grp}</span></span>` : ""}<div class="rw"><span class="who">${avatar(g.c)}<b class="c">${CH[g.c].s}</b></span>${b ? T(g.a.slice(0, g.a[b-1] === "|" ? b - 1 : b)) + `<span class="more">…</span>` : T(g.a) + end}</div>${b ? `<div class="rw">${T(g.a.slice(b)) + end}</div>` : ""}${this.o.note && g.n ? `<div class="nt" style="top:${44 + (b ? ROW2 : 0) - 5}px">${esc(g.n)}</div>` : ""}<span class="tag">${this.slot(g.c)}</span>`;
  }
  /* 宽度按整条轴定死，打的时候左右两端不跳。一行放不下就折成两行，断点选在两行最匀的地方，优先断在分组处 */
  measureSolo(){
    this.el.classList.remove("wide-nick");
    const ax = this.o.axis, probe = document.createElement("div"); probe.className = "strip"; probe.style.cssText = "visibility:hidden;width:460px;left:0;top:0"; document.body.append(probe);
    let html, h, w; for (const [fs, rh] of SOLO_TIERS){
      html = `<div class="solo" style="--fs:${fs}px;--rh:${rh}px">${soloHTML(ax, this.o.note)}</div>`; probe.innerHTML = html;
      h = probe.offsetHeight; const x0 = probe.getBoundingClientRect().left; w = Math.max(78, ...[...probe.querySelectorAll(".k,.nt")].map(e => e.getBoundingClientRect().right - x0)); this.tier = fs; if (h <= SOLO_ROOM) break; }
    probe.remove(); this.box.insertAdjacentHTML("beforeend", html);
    this.lay = [...ax.open, ...ax.loop].map(() => ({b:0, w, w1:w, extra:0})); this.w = this.cw = Math.ceil(w); this.h = Math.ceil(h); this.max = 1;
    const s = this.el.style; s.width = this.w + "px"; s.height = this.h + "px"; s.setProperty("--scrim", this.o.scrim); s.setProperty("--cw", this.w + "px"); s.setProperty("--gap", "0px"); s.setProperty("--vgap", "0px");
  }
  measure(){
    this.box.querySelector(".solo")?.remove();
    if (isSolo(this.o.axis)) return this.measureSolo();
    const ax = this.o.axis, N = segCount(ax), wideNick = hasLongNick(ax.team), probe = document.createElement("div");
    this.el.classList.toggle("wide-nick", wideNick);
    probe.className = "strip" + (wideNick ? " wide-nick" : ""); probe.style.cssText = "visibility:hidden;width:max-content;height:0;left:0;top:0"; document.body.appendChild(probe);   /* 挂在 body 上量：所在页签没打开时也量得准 */
    this.lay = [];
    const make = (i, tight) => { const d = document.createElement("div"); d.className = "ln cur" + (tight ? " tight" : ""); d.style.cssText = "position:static;width:max-content"; d.innerHTML = this.line(i); probe.appendChild(d); return d; };
    for (let i = 0; i < N; i++){
      const g = segAt(ax, i); this.lay[i] = {b:0}; let tight = false, d = make(i), w = d.firstElementChild.classList.contains("rw") ? d.firstElementChild.scrollWidth : d.querySelector(".rw").scrollWidth;
      if (w > CAP){
        const split = el => { const rw = el.querySelector(".rw"), x0 = rw.getBoundingClientRect().left, ks = [...rw.querySelectorAll(".k")], s = rw.getBoundingClientRect().width / rw.offsetWidth || 1, R = ks.map(k => (k.getBoundingClientRect().right - x0) / s), full = rw.scrollWidth;
          let bi = 0, bs = 1e9; for (let b = 2; b < ks.length - 1; b++){ if (g.a[b] === "|") continue; const w1 = R[b-1], w2 = 78 + full - R[b-1] - 15, v = Math.max(w1, w2) - (g.a[b-1] === "|" ? 60 : 0); if (v < bs){ bs = v; bi = b; } } return [bi, bs]; };
        let [b, m] = split(d); if (m > CAP){ tight = true; [b] = split(make(i, true)); }
        this.lay[i] = {b, tight}; d = make(i, tight); w = Math.max(...[...d.querySelectorAll(".rw")].map(r => r.scrollWidth));
      }
      const l = this.lay[i]; l.w = Math.ceil(w); l.w1 = Math.ceil(d.querySelector(".rw").scrollWidth); l.extra = (l.b ? ROW2 : 0) + (this.o.note && g.n ? NOTE - 4 : 0); l.short = steps(g) <= 3;
    }
    probe.remove();
    const L = this.lay; this.w = Math.max(320, ...L.map(l => l.w)); this.cw = L.reduce((a, l) => a + l.w, 0) / Math.max(1, L.length);
    this.max = this.o.lines === "auto" ? (L.some(l => l.short) ? 3 : 2) : this.o.lines;
    this.h = 44 + Math.max(0, ...L.map(l => l.extra)) + (this.max - 1) * STEP;
    const st = this.el.style; st.width = this.w + "px"; st.height = this.h + "px"; st.setProperty("--scrim", this.o.scrim); st.setProperty("--cw", Math.round(this.cw) + "px");
  }
  shown(n){ if (this.o.lines !== "auto") return this.o.lines; const l = segAt(this.o.axis, n + 1) && this.lay[rowOf(this.o.axis, n + 1)]; return l && l.short ? 3 : 2; }
  draw(instant){
    if (isSolo(this.o.axis)) return;
    const {n, axis} = this.o, keep = new Set(), vis = this.shown(n), ex = this.lay[rowOf(axis, n)]?.extra || 0;
    if (instant) this.box.querySelectorAll(".ln").forEach(e => e.style.transition = "none");
    for (let i = n - 1; i <= n + this.max; i++){
      if (!segAt(axis, i)) continue; keep.add(i);
      let d = this.nodes.get(i); const fresh = !d, l = this.lay[rowOf(axis, i)];
      if (fresh){ d = document.createElement("div"); d.innerHTML = this.line(i); this.box.appendChild(d); this.nodes.set(i, d); }
      const place = rel => { d.className = "ln" + (rel === 0 ? " cur" : rel < 0 ? " past" : " nx") + (l.tight ? " tight" : "");
        d.style.transform = rel === 0 ? "none" : rel < 0 ? "translateY(-26px) scale(.8)" : `translateY(${39 + ex + (rel - 1) * STEP}px) scale(.75)`;
        d.style.opacity = rel === 0 ? 1 : rel < 0 || rel >= vis ? 0 : rel === 1 ? .8 : .58; };
      if (fresh && !instant){ d.style.transition = "none"; place(Math.min(i - (this.prevN ?? n), this.max + 1) || 1); d.offsetWidth; d.style.transition = ""; }
      place(i - n);
    }
    for (const [i, d] of this.nodes) if (!keep.has(i)){ this.nodes.delete(i); d.remove(); }
    let w = this.lay[rowOf(axis, n)]?.w || 0, cnt = 1; for (let i = n + 1; i < n + vis; i++) if (segAt(axis, i)){ cnt++; const l = this.lay[rowOf(axis, i)]; w = Math.max(w, (l.b ? l.w1 : l.w) * .75); }
    this.el.style.setProperty("--gap", Math.max(0, this.w - w) + "px"); this.el.style.setProperty("--vgap", Math.max(0, this.h - 44 - ex - (cnt - 1) * STEP) + "px");
    this.prevN = n;
    if (instant) requestAnimationFrame(() => this.box.querySelectorAll(".ln").forEach(e => e.style.transition = ""));
  }
  set(o, instant){
    const re = o.axis && o.axis !== this.o.axis || ["lines","scrim","note","refresh","order"].some(k => k in o); Object.assign(this.o, o);
    if (o.axis || o.refresh || "n" in o){ if (o.axis || o.refresh) this.track = new Follow(this.o.axis, this.o.n); else this.track.set(this.o.n); }
    if (re){ this.nodes.forEach(d => d.remove()); this.nodes.clear(); this.measure(); instant = true; }
    this.draw(instant); this.onlayout && this.onlayout();
  }
  /* 打开或换轴：从头等；已知场上人紧接着看清 */
  begin(c = null){ this.track.begin(); if (c) this.track.here(c); }
  /* 不是切人，只是看清了场上是谁 */
  here(c){ this.track.here(c); }
  /* 快捷键手动翻段 */
  flip(n){ this.o.n = n; this.track.flip(n); this.draw(false); this.onlayout && this.onlayout(); }
  /* 重开回到起手，留原来位置作后手 */
  restart(){ const from = this.o.n; this.track.restart(); this.o.n = 0; this.draw(from > this.max + 1); this.onlayout && this.onlayout(); }
  /* 可疑：原地不动，留起手作后手 */
  suspect(){ this.track.suspect(); }
  /* 切到了谁：交给对位规则，提词条滚到它给出的那一段 */
  switchTo(c, dt = null){ const from = this.o.n, n = this.track.see(c, dt); this.o.n = n; this.draw(Math.abs(n - from) > this.max + 1); this.onlayout && this.onlayout(); return n - from; }
  say(html, ms){ clearTimeout(this.mt); this.el.querySelector(".msg").innerHTML = html; this.el.classList.add("has-msg"); if (ms) this.mt = setTimeout(() => this.unsay(), ms); }
  unsay(){ clearTimeout(this.mt); this.el.classList.remove("has-msg"); }
}

/* ---------- 场景 ----------
   尺寸用 1080p 单位。plan = 按实测坐标重画的示意图（工作台）；none = 底下就是真游戏，只画避让区（悬浮窗调整位置时） */
const zoneList = (W, H, off = 0, hud = "key") => {
  const pad = hud === "pad";
  return [
    ["小地图与挑战进度", off + 8, 24, 264, 382, 1],
    ["Boss 血条", W/2 - 376, 12, 672, 80, 1],
    ["计时器", W/2 - 102, 126, 206, 50, 1],
    pad ? ["队伍栏", W - off - 204, 187, 164, 381, 0] : ["队伍栏", W - off - 192, 200, 122, 360, 0],
    pad ? ["技能键", W - off - 490, H - 290, 428, 264, 0] : ["技能键", W - off - 490, H - 150, 428, 128, 0],
    ["状态图标", W/2 - 128, H - 216, 236, 102, 2],
    ["能量条与血条", W/2 - 248, H - 112, 472, 88, 2],
  ];
};
class Scene {
  constructor(host, o = {}){
    this.o = Object.assign({w:1920, h:1080, bg:"plan", team:[], on:"", hud:"key"}, o);
    this.el = document.createElement("div"); this.el.className = "stage"; host.appendChild(this.el);
    this.el.innerHTML = `<div class="hud"></div>`; this.hud = this.el.firstChild; this.build();
  }
  get W(){ return this.o.w; } get H(){ return this.o.h; } get off(){ return 0; }
  scenery(){
    return `<svg class="scenery" viewBox="0 0 1920 1080" preserveAspectRatio="none"><g fill="#4A4F55"><path d="M250 0h120v660H250zM620 90h90v570h-90zM1180 0h170v660h-170zM1600 120h110v540h-110z" opacity=".55"/></g><g stroke="#A9AEB3" fill="none" opacity=".5"><path d="M0 770h1920M0 880h1920M0 1010h1920" stroke-width="3"/><path d="M960 660 420 1080M960 660l540 420M960 660 40 1080M960 660l940 420" stroke-width="3"/></g><path d="M1330 640l330-60 120 90-210 70z" fill="#C9CDD0" opacity=".42"/><path d="M1400 790h360l-60 46h-330z" fill="#2B2E31" opacity=".5"/></svg>`;
  }
  build(){
    const {W, H, off} = this, plan = this.o.bg === "plan", mode = this.o.hud === "pad" ? "pad" : "key";
    this.el.style.width = W + "px"; this.el.style.height = H + "px"; this.el.classList.toggle("plan", plan);
    this.hud.innerHTML = plan ? this.scenery() + (mode === "pad" ? this.padPlan() : this.plan()) + `<div class="roster"></div>` : "";
    if (plan) this.roster(mode);
    this.el.querySelectorAll(".zone,.guide,.home").forEach(e => e.remove());
    this.zones = zoneList(W, H, off, mode)
      .map(([n,x,y,w,h,t]) => { const e = document.createElement("div"); e.className = "zone" + ["", " zt", " zi"][t]; e.style.cssText = `left:${x}px;top:${y}px;width:${w}px;height:${h}px`; e.innerHTML = `<span>${n}</span>`; this.el.appendChild(e); return {n,x,y,w,h,e}; });
    this.guide = document.createElement("div"); this.guide.className = "guide"; this.guide.style.left = W/2 + "px"; this.el.appendChild(this.guide);
    this.home = document.createElement("div"); this.home.className = "home"; this.home.innerHTML = "<span>默认位置 · 点击复位</span>"; this.el.appendChild(this.home);
  }
  plan(){
    const {W, H, off} = this, L = off, R = W - off, C = W/2, s = "rgba(255,255,255,.34)", f = "rgba(255,255,255,.12)", b = H, bar = (x, y, w, h = 8, c = f) => `<rect x="${x}" y="${y}" width="${w}" height="${h}" rx="${h/2}" fill="${c}"/>`;
    const key = (x, k, r) => `<circle cx="${x}" cy="${b-112}" r="${r}" fill="rgba(255,255,255,.05)" stroke="${s}" stroke-width="2"/><rect x="${x-11}" y="${b-77}" width="22" height="22" rx="3" fill="rgba(244,246,249,.7)"/><text x="${x}" y="${b-60.5}" font-size="16" fill="#3B3F46" text-anchor="middle">${k}</text>`;
    return `<svg width="${W}" height="${H}" viewBox="0 0 ${W} ${H}" font-family="Bahnschrift" font-weight="600">
      <ellipse cx="${C}" cy="${H*.665}" rx="${Math.min(700, W*.36)}" ry="96" fill="none" stroke="rgba(255,255,255,.07)" stroke-width="2"/>
      <circle cx="${L+128}" cy="122" r="92" fill="rgba(255,255,255,.04)" stroke="${s}" stroke-width="2"/><path d="M${L+128} 104l13 32-13-8-13 8z" fill="${s}"/>
      ${bar(L+56,276,92,11,s)}${bar(L+56,313,150)}${bar(L+56,346,104)}${bar(L+56,379,116)}
      ${bar(C-172,26,346,10,s)}${bar(C-280,55,568,11)}${bar(C-280,55,186,11,"rgba(255,255,255,.4)")}${bar(C-280,76,568,5)}
      <rect x="${C-101}" y="129" width="202" height="46" rx="23" fill="rgba(0,0,0,.32)"/><text x="${C+18}" y="161" font-size="28" fill="rgba(255,255,255,.72)" text-anchor="middle">00:42:92</text><circle cx="${C-70}" cy="152" r="11" fill="none" stroke="rgba(255,255,255,.6)" stroke-width="2.5"/>
      ${[0,1,2,3,4,5].map(i => `<circle cx="${R-500+i*84}" cy="52" r="17" fill="none" stroke="${s}" stroke-width="2"/>`).join("")}
      ${key(R-393,"T",30)}${key(R-297,"E",36)}${key(R-201,"Q",36)}${key(R-105,"R",36)}
      ${[0,1,2,3,4,5].map(i => { const x = C-108+i*39, y = b-117; return `<path d="M${x} ${y-17}l15 8.5v17l-15 8.5-15-8.5v-17z" fill="${f}" stroke="${s}" stroke-width="1.5"/>`; }).join("")}
      <circle cx="${C-212}" cy="${b-78}" r="26" fill="none" stroke="${s}" stroke-width="3"/>${bar(C-150,b-81,286,6)}${bar(C-162,b-51,312,14,"rgba(255,255,255,.55)")}
    </svg>`;
  }
  padPlan(){
    const {W, H} = this, R = W, C = W/2, b = H, s = "rgba(255,255,255,.42)", f = "rgba(255,255,255,.16)", bar = (x, y, w, h = 8, c = f) => `<rect x="${x}" y="${y}" width="${w}" height="${h}" rx="${h/2}" fill="${c}"/>`;
    const ring = (x, y, r, w = 2) => `<circle cx="${x}" cy="${y}" r="${r}" fill="rgba(255,255,255,.07)" stroke="${s}" stroke-width="${w}"/>`;
    const cap = (x, y, t) => `<rect x="${x-15}" y="${y-11}" width="30" height="22" rx="6" fill="rgba(244,246,249,.78)"/><text x="${x}" y="${y+5.5}" font-size="15" fill="#3B3F46" text-anchor="middle">${t}</text>`;
    const cross = (x, y, on) => [["up",0,-9],["right",9,0],["down",0,9],["left",-9,0]].map(([n, dx, dy]) => `<rect x="${x+dx-4}" y="${y+dy-4}" width="8" height="8" rx="1.5" fill="${n === on ? "rgba(255,255,255,.9)" : "rgba(255,255,255,.3)"}"/>`).join("");
    return `<svg width="${W}" height="${H}" viewBox="0 0 ${W} ${H}" font-family="Bahnschrift" font-weight="600">
      ${ring(128,120,92)}<path d="M128 102l13 32-13-8-13 8z" fill="${s}"/>${cap(147,234,"L1")}${bar(182,230,60)}${bar(56,279,172,11,s)}${bar(56,313,78)}${bar(56,346,172)}${bar(56,379,172)}
      ${bar(C-94,26,196,10,s)}${bar(C-280,56,568,11)}${bar(C-280,56,480,11,"rgba(255,255,255,.5)")}${bar(C-280,76,568,5)}${ring(C-346,62,24)}
      <rect x="${C-101}" y="128" width="200" height="46" rx="23" fill="rgba(0,0,0,.32)"/><text x="${C+18}" y="161" font-size="28" fill="rgba(255,255,255,.8)" text-anchor="middle">04:06:72</text><circle cx="${C-70}" cy="151" r="11" fill="none" stroke="rgba(255,255,255,.6)" stroke-width="2.5"/>
      ${ring(R-375,b-250,30)}${ring(R-443,b-176,33)}${ring(R-303,b-176,36)}${ring(R-372,b-103,33)}${cap(R-375,b-177,"L1")}${ring(R-148,b-207,36)}${cap(R-86,b-209,"L2")}${ring(R-147,b-103,56,3)}${cap(R-83,b-104,"R2")}
      ${[[C-30,b-196],[C+9,b-196],[C-30,b-150],[C+9,b-150]].map(([x, y]) => `<path d="M${x} ${y-17}l15 8.5v17l-15 8.5-15-8.5v-17z" fill="${f}" stroke="${s}" stroke-width="1.5"/>`).join("")}
      ${ring(C-212,b-78,26,3)}${bar(C-150,b-81,296,6)}${bar(C-160,b-51,304,14,"rgba(255,255,255,.6)")}${cross(55,b-56,"left")}${ring(102,b-56,15)}
      ${cross(R-62,361,"right")}${cross(R-62,492.5,"down")}</svg>`;
  }
  roster(mode = this.o.hud === "pad" ? "pad" : "key"){
    const {team, on} = this.o, R = this.hud.querySelector(".roster"), {W, off} = this, pad = mode === "pad";
    const x = pad ? W - 200 : W - off - 166, y0 = pad ? 176 : 197;
    R.innerHTML = team.map((c, i) => CH[c] ? `<div class="ro${c === on ? " on" : ""}" data-c="${c}" style="left:${x}px;top:${y0 + i*131.5}px"><img class="p" src="${ASSET}av/${CH[c].img}.webp" alt="">${pad ? "" : `<span class="tag">${i+1}</span>`}<img class="con" src="${ASSET}el-${CH[c].el}.png" alt=""><div class="hp"></div></div>` : "").join("");
  }
  set(o){ Object.assign(this.o, o); this.build(); }
}

/* 停靠位：第一个是默认位置。技能上方、角色左侧都按“宽 460、高 147”的固定框摆，当前段永远从同一个点开始，和是哪条轴、多长无关。c = 平均段长，居中的两个停靠位用它 */
const HOME = "keys", DOCKS = {
  keys:  {n:"技能上方", at:(s,w,h,c,k) => ({x:s.W - s.off - 16 - CAP*k, y:s.H - 302 - Math.max(h, ROOM*k)})},
  left:  {n:"角色左侧", at:(s,w,h,c,k) => ({x:s.W/2 - 190 - CAP*k, y:s.H - 130 - Math.max(h, ROOM*k)})},
  sub:   {n:"字幕位",   at:(s,w,h,c) => ({x:(s.W - c)/2, y:s.H - 224 - h})},
  timer: {n:"计时器下", at:(s,w,h,c) => ({x:(s.W - c)/2, y:192})}
};
/* 号码牌和“启动、循环”伸在提词条左边外面，最多 62 个单位，与 strip-image.js 的 PLUG_LEFT - PLUG_PAD 一致 */
const STRIP_LEFT_OUT = 62;
/* 停靠位的实际落点：太宽时不出画面（左边优先），吸附和摆放用同一个数 */
const dockAt = (id, s, w, h, c, k) => { const p = (DOCKS[id] || DOCKS[HOME]).at(s, w, h, c, k); p.x = Math.max(STRIP_LEFT_OUT * k, Math.min(s.W - w - 8, p.x)); return p; };
/* 默认位置框：和提词条的四角标记一样大，吸住时两者正好重合 */
function drawHome(scene, strip, pos){
  const k = strip.o.size, {w, h, c} = strip.rect, p = dockAt(HOME, scene, w, h, c, k), v = n => parseFloat(strip.el.style.getPropertyValue(n)) || 0;
  Object.assign(scene.home.style, {transform:`translate(${p.x - 20*k}px,${p.y - 12*k}px)`, width:w - v("--gap")*k + 40*k + "px", height:h - v("--vgap")*k + 24*k + "px"});
  scene.home.classList.toggle("on", pos.dock === HOME);
}
function placeStrip(scene, strip, pos){
  const k = strip.o.size, w = strip.w * k, h = strip.h * k, c = strip.cw * k;
  const p = pos.dock ? dockAt(pos.dock, scene, w, h, c, k) : {x:scene.W/2 + pos.dx - MID*k/2, y:scene.H - pos.by - Math.max(h, ROOM*k)};      /* 自由位置也不随轴变 */
  p.x = Math.max(STRIP_LEFT_OUT * k, Math.min(scene.W - w - 8, p.x)); p.y = Math.max(0, Math.min(scene.H - h, p.y));
  strip.el.style.transform = `translate(${p.x}px,${p.y}px) scale(${k})`; strip.rect = {x:p.x, y:p.y, w, h, c}; drawHome(scene, strip, pos);
  const hits = scene.zones.filter(z => { const o = p.x < z.x+z.w && p.x+w > z.x && p.y-6 < z.y+z.h && p.y+h+6 > z.y; z.e.classList.toggle("hit", o); return o; });
  return hits.map(z => z.n);
}
/* 调整位置：拖动、吸附停靠位与中线，点默认位置框回去。默认位置吸得更远 */
function editable(scene, strip, set, scale, onDrag = () => {}){
  let d = null; const near = (a, b, r = 16) => Math.abs(a - b) < r;
  scene.el.addEventListener("click", e => { if (e.target.closest(".home")) set({dock:HOME}); });
  strip.el.addEventListener("pointerdown", e => { if (!strip.el.classList.contains("edit")) return; e.preventDefault(); strip.el.setPointerCapture(e.pointerId); d = {mx:e.clientX, my:e.clientY, x:strip.rect.x, y:strip.rect.y}; onDrag(true); });
  strip.el.addEventListener("pointermove", e => {
    if (!d) return; const k = scale(), z = strip.o.size, {w, h, c} = strip.rect;
    let x = Math.max(STRIP_LEFT_OUT * z, Math.min(scene.W - w, d.x + (e.clientX - d.mx)/k)), y = Math.max(0, Math.min(scene.H - h, d.y + (e.clientY - d.my)/k));
    for (const id in DOCKS){ const q = dockAt(id, scene, w, h, c, z), r = id === HOME ? 48 : 16; if (near(q.x, x, r) && near(q.y, y, r)){ scene.guide.classList.toggle("on", id === "sub" || id === "timer"); return set({dock:id}); } }
    const m = MID*z, mid = near(x + m/2, scene.W/2); if (mid) x = (scene.W - m)/2; scene.guide.classList.toggle("on", mid);
    set({dx:Math.round(x + m/2 - scene.W/2), by:Math.round(scene.H - y - Math.max(h, ROOM*z))});
  });
  const up = () => { if (d) onDrag(false); d = null; scene.guide.classList.remove("on"); };
  strip.el.addEventListener("pointerup", up); strip.el.addEventListener("pointercancel", up);
}
