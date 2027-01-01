/* 工作台。版式与交互以 _collab/golden/m0-ui-v3/workbench.html 为准 */
const $ = s => document.querySelector(s), $$ = s => [...document.querySelectorAll(s)], clone = o => JSON.parse(JSON.stringify(o));
const body = a => clone({name:a.name, sec:a.sec, team:a.team, open:a.open, loop:a.loop}), same = (a, b) => JSON.stringify(a) === JSON.stringify(b);

const syncCaretFocus = () => document.documentElement.classList.toggle("workbench-focused", document.hasFocus());
addEventListener("focus", syncCaretFocus);
addEventListener("blur", syncCaretFocus);
syncCaretFocus();

/* ---------- 读存档。第一次打开用自带的轴 ---------- */
const boot = await invoke("load"), readonly = !!boot.readonly, loadedAxes = readAxes(boot.doc.axes), mig = syncBuiltinAxes(loadedAxes, boot.doc.builtinVer);
if (!readonly && (mig.changed || loadedAxes.length < boot.doc.axes?.length)){
  for (let attempt = 0; attempt <= 3; attempt++){
    try { await invoke("backup"); break; }
    catch { if (attempt < 3) await new Promise(resolve => setTimeout(resolve, 100)); }
  }
}
const DEFAULT_AXES = clone(AXES);
AXES.splice(0, AXES.length, ...mig.axes);
const defFixed = normalizeDefs(AXES);
AXES.forEach(a => { delete a._p; a.origin = a.origin || body(a); a.saved = body(a); });
let env = boot.env, failed = boot.failed, saveErr = "", restarting = false, appConfigCleared = false, view = normView(boot.doc.view), auto = {team:true, follow:true, ...boot.doc.auto}, team = boot.team, standby = !!boot.doc.standby, standbyErr = "";
let card = {wide:!!boot.doc.card?.wide, note:boot.doc.card?.note !== false, by:typeof boot.doc.card?.by === "string" ? boot.doc.card.by.slice(0, 20) : ""};
const teamKey = t => [...t].sort().join(), num = s => `<span class="l">${esc(s)}</span>`, zh = s => `<span class="c">${esc(s)}</span>`;
let cur = AXES.find(a => a.id === boot.doc.cur) || AXES[0], row = 0, caret = 0, binds = normBinds(boot.doc.binds);

/* 改完停手一小会儿就存。内容没变不写盘 */
const wrote = {}, waits = {};
const markUserEdit = () => { appConfigCleared = false; };
async function store(key, value){ const s = JSON.stringify(value); if (wrote[key] === s) return; wrote[key] = s; try { await invoke("put", {key, value}); if (saveErr){ saveErr = ""; drawLive(); } } catch (e){ delete wrote[key]; if (!readonly){ saveErr = String(e); drawLive(); } } }
const flush = async () => { Object.values(waits).forEach(clearTimeout); if (appConfigCleared) return; await store("axes", AXES.map(({saved, ...a}) => a)); await store("cur", cur.id); };
const save = () => { if (appConfigCleared) return; clearTimeout(waits.axes); waits.axes = setTimeout(flush, 250); }, saveView = () => { markUserEdit(); clearTimeout(waits.view); waits.view = setTimeout(() => store("view", view), 60); };
const all = () => [...cur.open, ...cur.loop], locate = i => i < cur.open.length ? [cur.open, i] : [cur.loop, i - cur.open.length];

/* ---------- 撤销、重做、保存、还原（按轴隔离） ---------- */
const hist = new Map();
const histOf = id => { let h = hist.get(id); if (!h) hist.set(id, h = {past:[], future:[]}); return h; };
const shot = () => JSON.stringify({id:cur.id, d:body(cur), row, caret});
const snap = () => { markUserEdit(); dismissRemoval?.(); const h = histOf(cur.id); h.past.push(shot()); if (h.past.length > 80) h.past.shift(); h.future = []; };
function restore(s){ markUserEdit(); dismissRemoval?.(); closePop(); const o = JSON.parse(s), a = AXES.find(x => x.id === o.id); if (!a) return; cur = a; Object.assign(a, o.d); normalizeDefs(AXES); row = o.row; caret = o.caret; draw({head:1, lib:1}); }
const undo = () => { const h = histOf(cur.id); if (h.past.length){ h.future.push(shot()); restore(h.past.pop()); } }, redo = () => { const h = histOf(cur.id); if (h.future.length){ h.past.push(shot()); restore(h.future.pop()); } };
const dirty = (a = cur) => !same(body(a), a.saved);
function drawHist(noSave){ if (!noSave) save(); const h = histOf(cur.id), d = dirty(); $("#undo").disabled = !h.past.length; $("#redo").disabled = !h.future.length; $("#save").disabled = !d; $("#save").classList.toggle("on", d); $("#reset").disabled = !d; $("#reset").classList.toggle("dirty", d); }
async function saveCur(){
  if (readonly) return;
  const target = cur, snapBody = body(cur);
  if (!same(snapBody, target.saved)) markUserEdit();
  await flush();
  if (!readonly && !saveErr){ target.saved = snapBody; drawHist(true); }
}
$("#undo").onclick = undo; $("#redo").onclick = redo; $("#save").onclick = saveCur;
$("#reset").onclick = e => {
  const back = to => { snap(); Object.assign(cur, clone(to)); row = 0; caret = 99; draw({head:1, lib:1}); };
  const items = [];
  if (!same(body(cur), cur.saved)) items.push(["恢复至上次保存", () => back(cur.saved)]);
  if (!same(body(cur), cur.origin) && !same(cur.origin, cur.saved)) items.push([cur.src === "自建" ? "清空重写" : "重置为初始版本", () => back(cur.origin)]);
  if (items.length) menu(e.currentTarget, items);
};
function open(a, r = 0){ dismissRemoval?.(); cur = a; row = r; caret = 99; draw({head:1, lib:1}); }

/* ---------- 轴库：一队一行，同队的其他轴缩进在下面 ---------- */
function axRow(a, sub, multi){ return `<button class="ax${a === cur ? " on" : ""}${sub ? " sub" : ""}" data-id="${a.id}" title="${esc(a.name)}"><span class="t3">${sub ? "" : a.team.map(avatar).join("")}</span><span><b>${esc(a.name)}</b><small>${a.team.map(c => CH[c]?.s || "").join(" ")}${!sub && multi && a.def ? `<em class="def">默认</em>` : ""}</small></span>${num(a.sec ? a.sec + "s" : "")}</button>`; }
function drawLib(){
  save();
  const k = $("#q").value.trim().toLowerCase(), hit = a => !k || a.name.toLowerCase().includes(k) || a.team.some(c => { const h = CH[c]; return h && (h.n.includes(k) || h.s === k || h.py.startsWith(k) || h.ini.startsWith(k) || (h.al && h.al.some(x => x.toLowerCase().startsWith(k)))); }) || [...k].every(x => a.team.some(c => CH[c]?.s === x));
  const sqCount = new Map(); AXES.forEach(a => { const s = squad(a.team); sqCount.set(s, (sqCount.get(s) || 0) + 1); });
  const g = []; AXES.filter(hit).forEach(a => { const t = teamKey(a.team); let x = g.find(y => y.t === t); if (!x) g.push(x = {t, l:[]}); a.def ? x.l.unshift(a) : x.l.push(a); });
  $("#lib").innerHTML = g.map(x => x.l.map((a, i) => axRow(a, i > 0, (sqCount.get(squad(a.team)) || 0) > 1)).join("")).join("") || `<div class="none">无匹配结果，可换关键词或导入新轴</div>`;
}
$("#q").oninput = drawLib;
$(".lib").addEventListener("click", e => {
  const b = e.target.closest("[data-id]");
  if (b){
    const target = AXES.find(a => a.id === b.dataset.id);
    if (!target) return;
    if (team && auto.team){
      markUserEdit();
      const sameTeam = team.every(Boolean) && squad(target.team) === squad(team);
      store("pick", sameTeam ? null : {id:target.id, team});
    }
    open(target); flush(); b.blur();
  }
});
$(".lib").addEventListener("contextmenu", e => {
  const b = e.target.closest("[data-id]"); if (!b) return; e.preventDefault();
  const a = AXES.find(x => x.id === b.dataset.id);
  const items = [];
  if (squadAxes(AXES, a.team).length > 1 && !a.def){
    items.push(["设为默认", () => {
      markUserEdit();
      setDefaultAxis(AXES, a.id);
      if (team && auto.team && team.every(Boolean) && squad(a.team) === squad(team)) store("pick", null);
      open(a); flush();
    }]);
  }
  items.push(["创建副本", () => { markUserEdit(); const c = Object.assign(clone(a), {id:"c" + Date.now(), name:a.name + " 副本", def:false}); c.origin = body(c); c.saved = body(c); AXES.splice(AXES.indexOf(a) + 1, 0, c); normalizeDefs(AXES); open(c); flush(); }]);
  if (a.builtin && a.origin && !same(body(a), a.origin)){
    items.push(["重置为初始版本", () => {
      markUserEdit(); dismissRemoval?.();
      const h = histOf(a.id);
      h.past.push(JSON.stringify({id:a.id, d:body(a), row:a === cur ? row : 0, caret:a === cur ? caret : 99}));
      if (h.past.length > 80) h.past.shift();
      h.future = [];
      Object.assign(a, clone(a.origin));
      if (a === cur){ row = 0; caret = 99; draw({head:1, lib:1}); } else drawLib();
    }]);
  }
  items.push(0, ["删除", () => remove(a)]);
  menu(b, items);
});
let pendingRm = null;
function remove(a){
  if (AXES.length < 2) return;
  markUserEdit(); dismissRemoval?.();
  if (pendingRm) pendingRm.finish();
  const prevDefs = squadAxes(AXES, a.team).map(x => [x, !!x.def]);
  const i = AXES.indexOf(a); AXES.splice(i, 1); normalizeDefs(AXES); if (cur === a) open(AXES[Math.max(0, i - 1)]); else drawLib(); flush();
  const ft = $("#ft"), old = ft.innerHTML; ft.innerHTML = `<p>已移除 ${esc(a.name)}</p><button class="btn" id="unrm">撤回</button>`;
  const clear = () => { clearTimeout(t); ft.innerHTML = old; bindFt(); pendingRm = null; };
  const finish = () => { clear(); hist.delete(a.id); };
  const t = setTimeout(finish, 6000);
  pendingRm = {finish};
  $("#unrm").onclick = () => { clear(); AXES.splice(i, 0, a); for (const [x, d] of prevDefs) x.def = d; normalizeDefs(AXES); open(a); flush(); };
}

/* ---------- 总谱 ---------- */
function drawHead(){ $("#win").classList.toggle("single", isSolo(cur)); $("#nm").value = cur.name; $("#sec").value = cur.sec || ""; $("#secT").textContent = cur.loop.length ? "秒 / 轮" : "秒"; $("#tm").innerHTML = cur.team.map((c, i) => `<span class="u">${isSolo(cur) ? "" : `<span class="tag">${i+1}</span>`}${avatar(c)}${zh(CH[c].s)}</span>`).join(""); }
function segHTML(g, i){
  /* 推进只认切人，所以相邻两段不能是同一个人；循环末段接回首段也算相邻 */
  const A = all(), nx = i + 1 < A.length ? A[i+1] : cur.loop[0], dup = !isSolo(cur) && A.length > 1 && nx && nx !== g && nx.c === g.c, iw = dup || isSolo(cur) ? "" : segIntroWarn(cur, i), on = i === row;
  const t = g.a.map((x, j) => tok(x, ` data-j="${j}"`)); if (on) t.splice(caret, 0, `<span class="caret"></span>`);
  return `<div class="seg${on ? " on" : ""}" data-i="${i}"><span class="grip" title="拖动排序"></span><button class="ch" data-act="ch"><span class="tag">${cur.team.indexOf(g.c) + 1}</span>${avatar(g.c)}<b class="c">${CH[g.c].s}</b></button>
    <div class="body"><div class="acts">${t.join("")}<button class="ex" data-act="ex" title="什么时候切人">${cond(g.x)}</button>${dup ? `<span class="warn">下段仍为 ${CH[g.c].s}，未切人时不会自动推进</span>` : iw ? `<span class="warn">${esc(iw)}</span>` : ""}</div>${g.n || on ? `<input class="nt2" value="${esc(g.n)}" placeholder="备注" aria-label="备注">` : ""}</div>
    <button class="ic mo" data-act="mo" aria-label="更多"><svg class="i"><use href="#s-more"/></svg></button></div>`;
}
function drawRows(){
  const n = cur.open.length, sc = $("#rows"), y = sc.scrollTop;
  sc.classList.toggle("wide-nick", hasLongNick(cur.team));
  sc.innerHTML = `<div class="sect"><div class="lab"><span>启动</span></div><div>${cur.open.map(segHTML).join("")}<button class="addseg" data-add="open">加一段</button></div></div>
    <div class="sect loop${cur.loop.length ? "" : " nil"}"><div class="lab"><span>循环</span></div><div>${cur.loop.map((g, i) => segHTML(g, i + n)).join("")}<button class="addseg" data-add="loop">加一段</button>${cur.loop.length ? "" : "<em>无循环段，行至终段即止</em>"}</div></div>`;
  sc.scrollTop = y; const on = $(".seg.on"); if (on) on.scrollIntoView({block:"nearest"});
}
const pvStrip = new Strip($("#pv"), {axis:cur, n:0}); pvStrip.el.classList.add("bare");
/* 和游戏里一样大：按游戏画面尺寸、系统缩放和用户设的大小换算。放不下才缩，并且如实写出来 */
pvStrip.onlayout = () => { const w = $("#pv").clientWidth, h = $("#pv").clientHeight, v = pvStrip.h - parseFloat(pvStrip.el.style.getPropertyValue("--vgap") || 0), real = unit(env.area) / devicePixelRatio * view.size, k = Math.min(real, (h - 14) / v, (w - 160) / pvStrip.w);
  pvStrip.el.style.transform = `translate(${Math.round(Math.max(120*k, (w - pvStrip.cw*k) / 2))}px,${Math.round((h - v*k) / 2 - 2)}px) scale(${k})`; $("#pvk").textContent = k < real ? "缩放预览" : env.found ? "实机等比预览" : "1:1 预览"; };
function draw(o = {}){ row = Math.max(0, Math.min(row, all().length - 1)); caret = Math.max(0, Math.min(caret, all()[row]?.a.length || 0)); drawRows(); if (o.head) drawHead(); if (o.lib) drawLib(); drawHist(); drawLive(); if (all().length) pvStrip.set(o.move ? {n:row} : {axis:cur, n:row, order:cur.team, refresh:1}); }

/* ---------- 打字就是排轴 ---------- */
const P = (k, cap, key) => ({k, cap, key});
const KEYS = [P("A","普攻","a"),P("Z","重击","z"),P("E","共鸣技能","e"),P("R","解放","r"),P("Q","声骸","q"),P("F","谐度破坏","f"),0,P("变奏","B","b"),P("跳","J","j"),P("闪","S","s"),P("下落","X","x"),P("~自定义","T","t"),0,
  P("~段数","数字"),P("~强","+"),P("~长按","L","l"),P("~连打","*"),P("~有就打","?"),P("~间隔","空格"),0,P("@协奏满","M","m"),P("@合轴","H","h"),P("@","N","n")];
const mixs = s => s.replace(/[A-Z+*?]+/g, m => num(m));
$("#pal").innerHTML = KEYS.map((x, i) => !x ? "<hr>" : `<button data-p="${i}">${x.k[0] === "@" ? cond(x.k.slice(1)) : x.k[0] === "~" ? `<i class="k"><span class="c">${x.k.slice(1)}</span></i>` : tok(x.k)}<small>${mixs(x.cap)}</small></button>`).join("");
function put(k){
  if (isSolo(cur) && (k === "变奏" || k[0] === "@")) return;
  const g = all()[row]; if (!g) return; snap();
  if (k[0] === "@"){ const oldX = g.x; g.x = k.slice(1); linkSwitchChange(cur, row, oldX, g.x); return draw(); }
  const hadIntro = g.a[0] === "变奏", p = g.a[caret-1];
  if (k === "A" && /^A+$/.test(p || "") && p.length < 8) g.a[caret-1] = p + "A";
  else if (k === "跳" && /^跳/.test(p || "")) g.a[caret-1] = "跳×" + (+(p.split("×")[1] || 1) + 1);
  else { g.a.splice(caret, 0, k); caret++; }
  if (!hadIntro && g.a[0] === "变奏") linkIntroChange(cur, row, true);
  draw();
}
/* 改前一个动作：第几段、强化、长按、连打几次、有就打 */
function mod(k){
  const g = all()[row], p = g && g.a[caret-1]; if (!p || p === "|") return; const opt = p.endsWith("?"), s = opt ? p.slice(0, -1) : p; let r = s;
  if (k === "强" || k === "长") r = s[0] === k && /^.[A-Z]/.test(s) ? s.slice(1) : /^[强长]?[A-Z]/.test(s) ? k + s.replace(/^[强长]/, "") : s;
  else if (k === "*"){ const m = s.match(/^(.*?)(?:×(\d+))?$/), n = +(m[2] || 1) + 1; r = n > 9 ? m[1] : m[1] + "×" + n; }
  else if (k === "?") return snap(), g.a[caret-1] = opt ? s : s + "?", draw();
  else if (/\d/.test(k) && /^[强长]?A\d?$/.test(s)) r = s.replace(/\d$/, "") + k;
  if (r !== s){ snap(); g.a[caret-1] = r + (opt ? "?" : ""); draw(); }
}
function gap(){ const g = all()[row]; if (g && caret && g.a[caret-1] !== "|"){ snap(); g.a.splice(caret, 0, "|"); caret++; draw(); } }
function free(){
  const g = all()[row]; if (!g) return; const had = [...new Set(all().filter(x => x.c === g.c).flatMap(x => x.a).filter(t => /[^A-Z0-9×?|强长]/.test(t) && !/^(变奏|延奏|跳|闪|下落)/.test(t)))].slice(0, 8);
  const p = openPop($(".seg.on .caret") || $(".seg.on"), `<input placeholder="输入招式名，回车确认" maxlength="6" aria-label="自写动作">${had.length ? `<div class="sug">${had.map(t => `<button>${esc(t)}</button>`).join("")}</div>` : ""}`), i = p.querySelector("input");
  const go = v => { closePop(); if (v) put(v); }; i.focus(); i.onkeydown = e => { e.stopPropagation(); if (e.key === "Enter") go(i.value.trim()); if (e.key === "Escape") closePop(); }; p.onclick = e => { const b = e.target.closest(".sug button"); if (b) go(b.textContent); };
}
const press = x => x.k === "~自定义" ? free() : x.k === "~强" ? mod("强") : x.k === "~长按" ? mod("长") : x.k === "~连打" ? mod("*") : x.k === "~有就打" ? mod("?") : x.k === "~间隔" ? gap() : x.k === "~段数" ? stage() : put(x.k);
function stage(){ menu($(".seg.on .caret"), [1,2,3,4,5].map(n => [tok("A" + n), () => { const p = all()[row].a[caret-1]; /^[强长]?A\d?$/.test(p || "") ? mod("" + n) : put("A" + n); }])); }
$("#pal").onclick = e => { const b = e.target.closest("[data-p]"); if (b){ e.stopPropagation(); b.blur(); press(KEYS[b.dataset.p]); } };
const guess = c => cur.team[(cur.team.indexOf(c) + 1) % cur.team.length];
function addSeg(arr, at, c){ snap(); arr.splice(at, 0, {c, a:[], x:"", n:""}); row = arr === cur.open ? at : cur.open.length + at; caret = 0; draw(); }
function del(i){ if (all().length < 2) return; snap(); const [arr, k] = locate(i); arr.splice(k, 1); row = Math.max(0, i - 1); caret = 99; draw(); }
function move(i, d){ const n = cur.open.length, j = i + d; if (j < 0 || j >= all().length) return; snap(); const [a, k] = locate(i), [b] = locate(j);
  if (a === b) [a[k], a[k+d]] = [a[k+d], a[k]]; else { const [x] = a.splice(k, 1); d > 0 ? b.unshift(x) : b.push(x); row = d > 0 ? cur.open.length : cur.open.length - 1; return draw(); } row = j; draw(); }
let rebinding = null;
addEventListener("keydown", e => {
  if (rebinding) return rebind(e);
  if (e.isComposing) return;
  if (e.key === "Escape"){ if (!$("#picView").hidden) closePicView(); else if ($("#pop").classList.contains("on")) closePop(); else if ($("#ov").classList.contains("on")) closeImp(); else if ($("#exOv").classList.contains("on")) closeExp(); return; }
  const isText = e.target?.matches?.('textarea,input:not([type="range"])');
  const keepForInput = isText && !e.altKey && /^(Home|End|Insert|Delete|PageUp|PageDown)$/.test(e.key);
  /* 编辑轴时 Delete 是删动作，不当快捷键：默认的切同队轴就是它（ADR-039） */
  const keepForEdit = e.key === "Delete" && !e.ctrlKey && !e.altKey && $("#vEdit").classList.contains("on");
  const hot = !keepForInput && !keepForEdit && Object.keys(binds).find(k => binds[k] === combo(e) || binds[k] === combo(e, true)); if (hot){ e.preventDefault(); if (!e.repeat) invoke("act", {name:hot}); return; }
  if (/^F\d+$/.test(e.key) || e.ctrlKey && /^Key[RPFGJUS]$/.test(e.code)) e.preventDefault();      /* 网页自带的刷新、打印、查找在这里没有意义 */
  if ($("#ov").classList.contains("on") || $("#exOv").classList.contains("on") || !$("#vEdit").classList.contains("on") || $("#pop").classList.contains("on")) return;
  if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && e.code === "KeyS"){ e.preventDefault(); saveCur(); return; }
  const typing = e.target.matches("input,textarea");
  if ((e.ctrlKey || e.metaKey) && !typing){ if (e.code === "KeyZ"){ e.preventDefault(); e.shiftKey ? redo() : undo(); } if (e.code === "KeyY"){ e.preventDefault(); redo(); } return; }
  if (typing){ if (e.key === "Enter") e.target.blur(); return; } if (e.ctrlKey || e.metaKey) return;
  const g = all()[row]; if (!g) return;
  if (e.altKey){ if (/^Arrow(Up|Down)$/.test(e.key)){ e.preventDefault(); move(row, e.key === "ArrowUp" ? -1 : 1); } return; }
  if (e.target.closest("button") && (e.key === "Enter" || e.key === " ")) return;
  const go = (r, c) => { row = r; caret = c; draw({move:1}); };
  const m = {ArrowLeft:() => go(row, caret - 1), ArrowRight:() => go(row, caret + 1), Home:() => go(row, 0), End:() => go(row, 99), ArrowUp:() => go(row - 1, 99), ArrowDown:() => go(row + 1, 99),
    Backspace:() => { if (caret){ snap(); const hadIntro = g.a[0] === "变奏", p = g.a[caret-1]; if (/^A{2,}$/.test(p)) g.a[caret-1] = p.slice(1); else { g.a.splice(caret-1, 1); caret--; } if (hadIntro && g.a[0] !== "变奏") linkIntroChange(cur, row, false); draw(); } else if (!g.a.length) del(row); },
    Delete:() => { if (caret < g.a.length){ snap(); const hadIntro = g.a[0] === "变奏"; g.a.splice(caret, 1); if (hadIntro && g.a[0] !== "变奏") linkIntroChange(cur, row, false); draw(); } }, Enter:() => { const [arr, k] = locate(row); addSeg(arr, k + 1, guess(g.c)); }, " ":gap, "+":() => mod("强"), "=":() => mod("强"), "*":() => mod("*"), "?":() => mod("?"), "？":() => mod("?")}[e.key];
  if (m){ e.preventDefault(); return m(); }
  if (e.code === "Slash"){ e.preventDefault(); return mod("?"); }
  if (/^Digit[1-9]$/.test(e.code) && !e.shiftKey){ const d = e.code[5]; if (!g.a.length && cur.team[d-1]){ snap(); g.c = cur.team[d-1]; draw(); } else mod(d); return; }
  /* 读物理键位，中文输入法开着也照样能打 */
  const k = e.code.startsWith("Key") && KEYS.find(x => x && x.key === e.code[3].toLowerCase()); if (k){ e.preventDefault(); press(k); }
});
$("#rows").addEventListener("pointerdown", e => {
  const s = e.target.closest(".seg"); if (!s || e.target.closest("input")) return; const i = +s.dataset.i;
  if (e.target.closest(".grip")){ e.preventDefault(); row = i; draw({move:1}); $(".seg.on").classList.add("drag");
    const mv = ev => { const o = $$(".seg").find(x => { const r = x.getBoundingClientRect(); return ev.clientY > r.top && ev.clientY < r.bottom; }); if (!o) return; const j = +o.dataset.i, r = o.getBoundingClientRect(), mid = r.top + r.height/2;
      if (j !== row && (j > row ? ev.clientY > mid : ev.clientY < mid)){ move(row, j > row ? 1 : -1); $(".seg.on").classList.add("drag"); } };
    const up = () => { removeEventListener("pointermove", mv); removeEventListener("pointerup", up); $$(".drag").forEach(x => x.classList.remove("drag")); }; addEventListener("pointermove", mv); addEventListener("pointerup", up); return; }
  if (e.target.closest("[data-act]")) return;
  e.preventDefault(); document.activeElement.blur?.(); const k = e.target.closest(".k"); let c = 99; if (k){ const r = k.getBoundingClientRect(); c = +k.dataset.j + (e.clientX > r.left + r.width/2 ? 1 : 0); }
  row = i; caret = c; draw({move:1});
});
$("#rows").addEventListener("click", e => {
  const add = e.target.closest("[data-add]"); if (add){ const arr = cur[add.dataset.add]; add.blur(); return addSeg(arr, arr.length, guess(arr.length ? arr[arr.length-1].c : cur.team.at(-1))); }
  const b = e.target.closest("[data-act]"); if (!b) return; e.stopPropagation(); const i = +b.closest(".seg").dataset.i, act = b.dataset.act; row = i; draw({move:1}); const a = $(`.seg[data-i="${i}"] [data-act="${act}"]`), g = all()[i];
  if (act === "ch" && !isSolo(cur)) menu(a, cur.team.map((c, j) => [`<span class="u"><span class="tag">${j+1}</span>${avatar(c)}${zh(CH[c].n)}</span>`, () => { snap(); g.c = c; draw(); }]));
  if (act === "ex" && !isSolo(cur)) menu(a, [["协奏满切","协奏满"],["同奏切","同奏"],["合轴切","合轴"],["直接切",""],["后撤步切","后撤步"]].map(([t, x]) => [t, () => { snap(); const oldX = g.x; g.x = x; linkSwitchChange(cur, i, oldX, g.x); draw(); }]), v => { snap(); const oldX = g.x; g.x = v.replace(/切$/, ""); linkSwitchChange(cur, i, oldX, g.x); draw(); });
  if (act === "mo"){ const [arr, k] = locate(i), toLoop = arr === cur.open; menu(a, [["复制此段", () => { snap(); arr.splice(k+1, 0, clone(g)); row = i + 1; draw(); }], [toLoop ? "移至循环" : "移至启动", () => { snap(); arr.splice(k, 1); (toLoop ? cur.loop : cur.open).push(g); row = 0; draw(); }], 0, ["删除", () => del(i)]]); }
});
let noteSnap = false;
$("#rows").addEventListener("input", e => { if (!e.target.matches(".nt2")) return; if (!noteSnap){ snap(); noteSnap = true; } all()[+e.target.closest(".seg").dataset.i].n = e.target.value; drawHist(); });
$("#rows").addEventListener("focusin", e => { if (!e.target.matches(".nt2")) return; noteSnap = false; const i = +e.target.closest(".seg").dataset.i; if (i !== row){ row = i; caret = 99; draw({move:1}); $(".seg.on .nt2").focus(); } });

/* ---------- 菜单与选人 ---------- */
function openPop(a, html, cls = ""){ const p = $("#pop"); p.className = "pop on " + cls; p.onclick = null; p.innerHTML = html; const w = $("#win").getBoundingClientRect(), r = a.getBoundingClientRect(); p.style.left = Math.max(10, Math.min(r.left - w.left, w.width - p.offsetWidth - 10)) + "px"; const y = r.bottom - w.top + 5; p.style.top = Math.max(8, y + p.offsetHeight > w.height - 8 ? (r.top - w.top - p.offsetHeight - 5 > 8 ? r.top - w.top - p.offsetHeight - 5 : w.height - p.offsetHeight - 8) : y) + "px"; return p; }
function closePop(){ $("#pop").classList.remove("on"); $("#tm").classList.remove("open"); }
function menu(a, items, custom){ const p = openPop(a, items.map((x, i) => x ? `<button data-i="${i}">${x[0]}</button>` : "<hr>").join("") + (custom ? `<hr><input placeholder="自定义条件，回车确认" maxlength="8" aria-label="自定义切人条件">` : ""));
  p.onclick = e => { const b = e.target.closest("[data-i]"); if (b){ closePop(); items[b.dataset.i][1](); } };
  const inp = p.querySelector("input"); if (inp) inp.onkeydown = e => { e.stopPropagation(); if (e.key === "Enter" && inp.value.trim()){ closePop(); custom(inp.value.trim()); } if (e.key === "Escape") closePop(); }; }
document.addEventListener("pointerdown", e => { if (!e.target.closest("#pop")) closePop(); }, true);
/* 选人：六种属性各占一行，63 个一屏放完，不用翻页。队伍模式连点三下就换完一队；拼音、首字母、简称都能搜，回车选第一个 */
function picker(a, team, done){
  let slot = team && team.length < 3 ? team.length : 0; const T = team ? [...team] : null;
  const row = el => `<div class="er"><img src="${ASSET}el-${el[0]}.png" alt="${el[1]}" title="${el[1]}"><div>${Object.values(CH).filter(h => h.el === el[0]).map(h => `<button class="one" data-c="${h.id}">${avatar(h.id)}${h.img === "rover" ? "漂泊者" : h.n.replace("秧秧·", "")}</button>`).join("")}</div></div>`;
  const p = openPop(a, `<header>${T ? `<span id="slots" style="display:flex;gap:6px"></span>` : `<span class="c" style="font-size:14px">选择共鸣者</span>`}<label class="find"><svg class="i"><use href="#s-find"/></svg><input id="pq" placeholder="姓名或拼音首字母" aria-label="搜角色" spellcheck="false"></label></header>` + ELS.map(row).join(""), "pick");
  const paint = () => { if (T) $("#slots").innerHTML = [0,1,2].map(i => {
    const c = T[i], remove = T.length > 1 ? '<span class="cl" title="设为空位"><svg class="i"><use href="#s-x"/></svg></span>' : "";
    return `<button class="slot${c ? "" : " nil"}${i === slot ? " on" : ""}" data-s="${i}"><span class="tag">${i+1}</span>${c ? avatar(c) + zh(CH[c].n.replace("漂泊者·", "漂")) + remove : '<span class="av"></span>' + zh("空位")}</button>`;
  }).join(""); const k = $("#pq").value.trim().toLowerCase(); let first = true;
    p.querySelectorAll(".one").forEach(b => { const h = CH[b.dataset.c], ok = !k || h.n.includes(k) || h.s === k || h.py.startsWith(k) || h.ini.startsWith(k) || (h.al && h.al.some(x => x.toLowerCase().startsWith(k))) || k === "漂" && h.img === "rover"; b.classList.toggle("dim", !ok); b.classList.toggle("hit", !!k && ok && first); if (k && ok) first = false; b.classList.toggle("in", !!T && T.includes(h.id)); }); };
  const take = c => { if (!T){ closePop(); return done(c); } slot = Math.min(slot, T.length); const j = T.indexOf(c); if (j >= 0 && slot === T.length) return; if (j >= 0) T[j] = T[slot]; T[slot] = c; slot = (slot + 1) % 3; $("#pq").value = ""; done([...T]); paint(); $("#pq").focus(); };
  p.onclick = e => { const s = e.target.closest("[data-s]"), c = e.target.closest("[data-c]"); if (s){ slot = +s.dataset.s; if (e.target.closest(".cl") && T.length > 1){ T.splice(slot, 1); slot = T.length; done([...T]); } paint(); } if (c) take(c.dataset.c); };
  const i = $("#pq"); i.oninput = paint; i.onkeydown = e => { e.stopPropagation(); if (e.key === "Enter"){ const h = p.querySelector(".hit"); if (h) take(h.dataset.c); else closePop(); } if (e.key === "Escape") closePop(); }; paint(); i.focus();
}
let dismissRemoval;
$("#tm").onclick = () => {
  $("#tm").classList.add("open");
  picker($("#tm"), cur.team, T => {
    dismissRemoval?.();
    snap();
    const old = cur.team, removed = old.find(c => !T.includes(c)), before = all().length;
    if (T.length < old.length){
      for (const k of ["open","loop"]) cur[k] = cur[k].filter(g => g.c !== removed);
      const count = before - all().length;
      if (!all().length) cur.loop.push({c:T[0], a:[], x:"", n:""});
      if (count){
        const ft = $("#ft"), html = ft.innerHTML, axisId = cur.id, snapshot = histOf(axisId).past.at(-1);
        ft.innerHTML = `<p>已移除 ${esc(CH[removed].s)} 的 ${count} 段</p><button class="btn" id="unrm">撤回</button>`;
        const timer = setTimeout(() => dismissRemoval?.(), 6000);
        dismissRemoval = () => { clearTimeout(timer); ft.innerHTML = html; bindFt(); dismissRemoval = null; };
        $("#unrm").onclick = () => { closePop(); dismissRemoval(); if (cur.id === axisId && histOf(axisId).past.at(-1) === snapshot) undo(); };
      }
    } else if (removed){
      for (const g of all()) if (g.c === removed) g.c = T[old.indexOf(removed)];
    }
    cur.team = T;
    if (squad(old) !== squad(T)){
      cur.def = !AXES.some(x => x !== cur && squad(x.team) === squad(T) && x.def);
      normalizeDefs(AXES);
    }
    draw({head:1, lib:1}); $("#tm").classList.add("open");
  });
};

let nameSnap = false; ["#nm", "#sec"].forEach(s => { $(s).onfocus = () => nameSnap = false; });
$("#nm").oninput = e => { if (!nameSnap){ snap(); nameSnap = true; } cur.name = e.target.value || "未命名"; drawLib(); drawHist(); drawLive(); }; $("#sec").oninput = e => { if (!nameSnap){ snap(); nameSnap = true; } cur.sec = +e.target.value || 0; drawLib(); drawHist(); };
const flash = (b, t) => { const o = b.dataset.o || (b.dataset.o = b.textContent); b.style.minWidth = b.offsetWidth + "px"; b.textContent = t; clearTimeout(b._t); b._t = setTimeout(() => b.textContent = o, 1400); };
$("#copy").onclick = e => { const t = [["启动轴", cur.open], ["循环轴", cur.loop]].filter(x => x[1].length).map(([h, l]) => h + "\n" + l.map(g => `【${CH[g.c].n}】：${g.a.filter(x => x !== "|").map(x => x.endsWith("?") ? x.slice(0, -1) + "（有就打）" : x).join("-")}${cur.team.length > 1 && g.x ? `（${condText(g.x)}）` : ""}`).join("\n")).join("\n"); const b = e.currentTarget; navigator.clipboard.writeText(t).then(() => flash(b, "已复制"), () => flash(b, "复制失败")); };
function bindFt(){ $("#imp").onclick = openImp; $("#blank").onclick = () => { markUserEdit(); const hasDef = AXES.some(x => squad(x.team) === squad(cur.team) && x.def); const a = {id:"n" + Date.now(), name:"未命名", sec:25, src:"自建", def:!hasDef, team:[...cur.team], open:[], loop:[{c:cur.team[0], a:[], x:"", n:""}]}; a.origin = body(a); a.saved = body(a); AXES.unshift(a); normalizeDefs(AXES); open(a); flush(); $("#lib").scrollTop = 0; $("#tm").click(); }; }

/* ---------- 插件与更新 ---------- */
let activeView = "vEdit", plgLoaded = false;
let plgScan = {games:[], active_dir:null, active_source:null, report:null, error:""}, plgBusy = false, plgErr = "", plgNote = "";
let confirmOp = "", confirmTimer = 0, cleanRsCfg = false, cleanAppCfg = false;
let updInfo = {app_version:boot.appVersion || "1.0.6", rev:boot.rev || "", route:"gitee", auto_check:true, last_checked_at:null};
let updCfg = {route:"gitee", auto_check:true, last_checked_at:null};
let updCheck = null, updChecking = false, updCheckGen = 0, updErr = "", appStaged = null, updBootTimer = 0;
let dlTarget = "", dlRoute = "", dlDone = 0, dlTotal = 0, dlPct = 0, dlCancelled = false;

const cleanVer = v => String(v || "").trim().replace(/^[vV]/, "");
const fmtVer = v => { const s = cleanVer(v); return s ? "v" + s : ""; };
const routeLabel = r => r === "github" ? "国际（GitHub）" : "国内（Gitee）";
const otherRouteLabel = r => r === "github" ? "国内（Gitee）" : "国际（GitHub）";
const shortRev = raw => { const s = String(raw || ""); const m = s.match(/\(([^)]+)\)/); return m ? m[1] : s.split(/\s+/)[0] || ""; };
const fmtBytes = n => { const b = Math.max(0, Number(n) || 0); return b >= 1048576 ? (b / 1048576).toFixed(1) + " MB" : Math.max(1, Math.round(b / 1024)) + " KB"; };
const fmtMB = n => { const b = Number(n) || 0; return b >= 1048576 ? (b / 1048576).toFixed(1) + " MB" : b > 0 ? Math.max(1, Math.round(b / 1024)) + " KB" : ""; };
const fmtTime = sec => { if (!sec) return ""; const d = new Date(sec * 1000); return String(d.getHours()).padStart(2, "0") + ":" + String(d.getMinutes()).padStart(2, "0"); };
const plgKey = p => String(p || "").replace(/^\\\\\?\\/, "").replace(/\//g, "\\").replace(/\\+$/, "").toLowerCase();
const isRejected = () => Boolean(plgScan.report?.rejected && env.missing_heartbeat);
const plgReady = () => {
  const r = plgScan.report;
  return !!r && r.addon === "ready" &&
    !["install_both", "upgrade_and_install", "replace", "enable", "blocked", "update_addon"].includes(r.action?.kind) &&
    !(r.duplicates?.length);
};
const hasAnyUpdate = () => Boolean(updCheck?.app_update);
const needsPlugAttn = () => (plgLoaded && (!plgReady() || isRejected())) || hasAnyUpdate();
const clearConfirm = () => { if (confirmTimer){ clearTimeout(confirmTimer); confirmTimer = 0; } confirmOp = ""; cleanRsCfg = false; cleanAppCfg = false; };
const resetUninstallTimer = () => { if (confirmOp !== "uninstall") return; clearTimeout(confirmTimer); confirmTimer = setTimeout(() => { confirmTimer = 0; clearConfirm(); drawPlg(); }, 15000); };
const persistUpd = () => { markUserEdit(); return store("update", {route:updCfg.route, auto_check:updCfg.auto_check, last_checked_at:updCfg.last_checked_at ?? null}); };
const joinNames = list => list.length === 2 ? list.join(" 与 ") : list.join("、");

function plgReshadeText(r){
  if (!r) return "未安装";
  const v = num(r.version || "未知版本");
  if (r.kind === "none") return "未安装";
  if (r.kind === "addon") return `${v} 插件版`;
  if (r.kind === "addon_too_old") return `${v} 插件版（版本过旧）`;
  if (r.kind === "standard") return `${v} 普通版（不支持插件）`;
  if (r.kind === "unknown_reshade") return `${v}（${esc(r.dll)}，无法识别）`;
  if (r.kind === "occupied") return `${esc(r.dll)} 已被 ${esc(r.tool)} 占用`;
  return "未安装";
}
function drawPlugChrome(){
  const tab = $("#tabPlug");
  if (tab) tab.classList.toggle("need", needsPlugAttn());
  const ban = $("#plgBan");
  if (!ban) return;
  if (readonly){
    ban.innerHTML = `<strong>存档暂时无法读取</strong><p>当前显示内置轴，此时的改动不会保存。原有轴未被改动，重启潮轴后重新读取。</p><span class="sp"></span><button class="btn pri" id="restartBtn"${restarting ? " disabled" : ""}>重启潮轴</button>`;
    ban.hidden = false;
    return;
  }
  if (!plgLoaded || (plgReady() && !isRejected()) || activeView === "vPlug"){
    ban.hidden = true;
    return;
  }
  const r = plgScan.report;
  const pendingTxt = r?.pending?.length ? r.pending.join("、") : (r?.action?.reason || "");
  let title = "画面插件未安装", desc = "鸣潮游戏内需通过 ReShade 插件渲染提词条，约 3 秒一键完成，卸载可完整还原。", cta = "前往安装";
  if (!plgScan.active_dir || !r){
    title = "未找到鸣潮目录"; desc = "请前往“插件与更新”手动选择游戏目录后完成安装。"; cta = "前往处理";
  } else if (r.action?.kind === "blocked"){
    title = `${esc(pendingTxt)} 有未完成的安装`; desc = `请先打开 ${esc(pendingTxt)} 完成恢复，再返回此处重新检测。`; cta = "前往处理";
  } else if (r.action?.kind === "upgrade_and_install"){
    title = "需升级 ReShade"; desc = "检测到当前 ReShade 不支持或版本过旧，请前往“插件与更新”备份升级后安装。"; cta = "前往处理";
  } else if (r.action?.kind === "replace"){
    title = "画面插件待处理"; desc = "当前目录的加载入口被占用或无法识别，请前往“插件与更新”查看解决办法。"; cta = "前往处理";
  } else if (r.action?.kind === "enable"){
    title = "插件已停用"; desc = "ReShade 的插件列表中停用了潮轴，请前往“插件与更新”重新启用。"; cta = "前往处理";
  } else if (r.action?.kind === "update_addon"){
    title = "插件待更新"; desc = "已安装插件与当前潮轴不匹配，请前往“插件与更新”更新后再使用。"; cta = "前往处理";
  } else if (r.duplicates?.length){
    title = "检测到两份 ReShade"; desc = "两份 ReShade 会重复加载，请前往“插件与更新”整理并安装。"; cta = "前往处理";
  } else if (isRejected()){
    title = "插件未接入"; desc = "当前 ReShade 未能加载潮轴插件，请前往“插件与更新”更新或换用 6.8.0。"; cta = "前往处理";
  }
  ban.innerHTML = `<strong>${title}</strong><p>${desc}</p><span class="sp"></span><button class="btn pri" id="plgBanBtn">${cta}</button>`;
  ban.hidden = false;
}
function drawPlg(){
  drawPlugChrome();
  const main = $("#plugMain"), rail = $("#plugRail");
  if (!main || !rail) return;

  const r = plgScan.report, ready = plgReady(), rejected = ready && isRejected(), appU = updCheck?.app_update;
  const anyBusy = plgBusy || !!dlTarget;
  const disWrite = anyBusy || env.found;
  const disCheck = updChecking || !!dlTarget;
  const ownersList = Array.isArray(r?.owners) ? r.owners : [];
  const ownersTxt = ownersList.join("、");
  const whoInstalled = ownersTxt ? ` ${ownersTxt} ` : "自行";
  const dupList = r?.duplicates?.length ? [r.entry, ...r.duplicates] : [];
  const dupText = joinNames(dupList);
  const keepDesc = r?.entry ? (ownersTxt ? ` ${ownersTxt} 使用的 ${r.entry}` : ` ${r.entry}`) : "";
  const uninstallDis = disWrite || !r?.can_uninstall ? " disabled" : "";
  const uninstallCls = confirmOp === "uninstall" ? "btn danger confirm" : "btn danger";
  const uninstallTxt = confirmOp === "uninstall" ? "确认卸载" : "卸载插件";

  let heroCls = "hero attn", heroTitle = "", heroDesc = "", heroActs = "";

  if (!plgScan.active_dir || !r){
    heroTitle = "未找到游戏目录";
    heroDesc = "已扫描官方启动器、Steam、Epic 与 WeGame，请手动选择 Wuthering Waves Game 目录。";
    heroActs = `<button class="btn pri" id="plgPick"${anyBusy ? " disabled" : ""}>选择游戏目录</button>`;
  } else if (r.action?.kind === "blocked"){
    const pendingTxt = r.pending?.length ? r.pending.join("、") : (r.action.reason || "其他工具");
    heroTitle = `${esc(pendingTxt)} 有未完成的安装`;
    heroDesc = `请先打开 ${esc(pendingTxt)} 完成恢复，再返回此处重新检测。`;
    heroActs = `<button class="btn pri" id="plgRescan"${anyBusy ? " disabled" : ""}>重新检测</button>`;
  } else if (r.duplicates?.length){
    const isRep = r.action?.kind === "replace";
    const isUpg = r.action?.kind === "upgrade_and_install";
    const tail = isRep ? "替换前会自动备份，卸载潮轴时还原。" : isUpg ? "升级前会自动备份，滤镜与配置保留，卸载时还原。" : "";
    heroTitle = "检测到两份 ReShade";
    heroDesc = `${esc(dupText)} 会重复加载。保留${esc(keepDesc)}，另一份改名备份。${tail}`;
    const btnTxt = isRep && confirmOp === "replace" ? "确认替换" : "整理并安装";
    heroActs = `<button class="btn pri" id="plgActBtn" data-op="${isRep ? "replace" : "install"}"${disWrite ? " disabled" : ""}>${plgBusy ? "处理中…" : btnTxt}</button>`;
  } else if (r.action?.kind === "enable"){
    heroTitle = "插件已停用";
    heroDesc = "ReShade 的插件列表中停用了潮轴，启用后下次启动鸣潮生效。";
    heroActs = `<button class="btn pri" id="plgActBtn" data-op="enable"${disWrite ? " disabled" : ""}>${plgBusy ? "处理中…" : "重新启用"}</button>`;
  } else if (r.action?.kind === "upgrade_and_install"){
    const ver = esc(r.reshade?.version || "未知版本");
    const kindLbl = r.reshade?.kind === "addon_too_old" ? "插件版" : "普通版";
    heroTitle = "需升级 ReShade";
    heroDesc = `当前为 ${ver} ${kindLbl}，无法加载插件。升级前自动备份，滤镜与配置保留，卸载时还原。`;
    heroActs = `<button class="btn pri" id="plgActBtn" data-op="install"${disWrite ? " disabled" : ""}>${plgBusy ? "处理中…" : "升级并安装"}</button>`;
  } else if (r.action?.kind === "replace" && r.reshade?.kind === "occupied"){
    heroTitle = "加载入口已被占用";
    heroDesc = "dxgi.dll 与 d3d12.dll 均由其他工具使用。可备份 dxgi.dll 后替换，替换期间原工具停用，卸载潮轴时还原。";
    const repTxt = confirmOp === "replace" ? "确认替换" : "备份并替换";
    heroActs = `<button class="btn" id="plgRescan"${anyBusy ? " disabled" : ""}>重新检测</button><button class="btn pri" id="plgActBtn" data-op="replace"${disWrite ? " disabled" : ""}>${plgBusy ? "处理中…" : repTxt}</button>`;
  } else if (r.action?.kind === "replace"){
    heroTitle = "无法识别当前 ReShade";
    heroDesc = `${esc(r.reshade?.dll || "dxgi.dll")} 缺少版本信息。可备份后替换为 6.8.0 插件版，滤镜与配置保留，卸载时还原。`;
    const repTxt = confirmOp === "replace" ? "确认替换" : "备份并替换";
    heroActs = `<button class="btn pri" id="plgActBtn" data-op="replace"${disWrite ? " disabled" : ""}>${plgBusy ? "处理中…" : repTxt}</button>`;
  } else if (r.action?.kind === "install_both" && r.entry === "d3d12.dll"){
    const occDll = esc(r.reshade?.dll || "dxgi.dll");
    const occTool = esc(r.reshade?.tool || "其他工具");
    heroTitle = "未安装";
    heroDesc = `${occDll} 由 ${occTool} 使用，ReShade 将改从 d3d12.dll 加载，不改动 ${occTool} 的文件。`;
    heroActs = `<button class="btn pri" id="plgActBtn" data-op="install"${disWrite ? " disabled" : ""}>${plgBusy ? "处理中…" : "安装"}</button>`;
  } else if (r.action?.kind === "install_both"){
    heroTitle = "未安装";
    heroDesc = "将写入 ReShade 6.8.0 插件版与潮轴插件，仅用于提词渲染，不含滤镜。";
    heroActs = `<button class="btn pri" id="plgActBtn" data-op="install"${disWrite ? " disabled" : ""}>${plgBusy ? "处理中…" : "安装"}</button>`;
  } else if (r.action?.kind === "update_addon"){
    heroTitle = "插件待更新";
    heroDesc = "已安装插件与当前潮轴不匹配，更新后即可恢复接入。";
    heroActs = `<button class="btn pri" id="plgActBtn" data-op="update"${disWrite ? " disabled" : ""}>${plgBusy ? "处理中…" : "更新"}</button>`;
  } else if (rejected){
    heroTitle = "插件未接入";
    heroDesc = `当前 ReShade ${esc(r.reshade?.version || "")} 未能加载潮轴插件。请先更新潮轴；也可备份后换用 6.8.0，依赖新版的模组可能失效，卸载潮轴时还原。`;
    const downTxt = confirmOp === "downgrade" ? "确认换用" : "换用 6.8.0";
    heroActs = `<button class="btn" id="plgDowngradeBtn"${disWrite ? " disabled" : ""}>${plgBusy ? "处理中…" : downTxt}</button><button class="btn pri" id="plgCheckBtn"${disCheck ? " disabled" : ""}>${updChecking ? "检查中…" : "检查更新"}</button>`;
  } else if (ready){
    heroCls = "hero ok";
    heroTitle = "已就绪";
    heroDesc = "启动鸣潮后自动接入，提词条显示在游戏画面内。";
    heroActs = (confirmOp === "uninstall" ? `<button class="btn" id="plgUninstallCancelBtn"${plgBusy ? " disabled" : ""}>取消</button>` : "")
      + `<button class="${uninstallCls}" id="plgUninstallBtn"${uninstallDis}>${plgBusy ? "处理中…" : uninstallTxt}</button>`;
  } else {
    heroTitle = "未安装";
    heroDesc = `已有${esc(whoInstalled)}安装的 ReShade，可直接共用。只添加潮轴插件，画质模组与配置保持不变。`;
    heroActs = `<button class="btn pri" id="plgActBtn" data-op="install"${disWrite ? " disabled" : ""}>${plgBusy ? "处理中…" : "安装"}</button>`;
  }

  let callouts = "";
  if (plgScan.active_dir && r && env.found && r.action?.kind !== "blocked" && (!ready || rejected)){
    callouts += `<div class="callout">检测到鸣潮正在运行，请先退出游戏后再操作。</div>`;
  }
  if (plgErr){
    callouts += `<div class="callout">${esc(plgErr)}</div>`;
  } else if (plgScan.error && !plgScan.active_dir){
    callouts += `<div class="callout">${esc(plgScan.error)}</div>`;
  } else if (plgNote){
    callouts += `<div class="callout info">${esc(plgNote)}</div>`;
  }

  const dirActs = [];
  if (plgScan.games.length > 1) dirActs.push(`<button class="lk" id="plgSwitch"${anyBusy ? " disabled" : ""}>切换目录（${plgScan.games.length}）</button>`);
  dirActs.push(`<button class="lk" id="plgPickRow"${anyBusy ? " disabled" : ""}>${plgScan.active_dir ? "更换目录" : "选择目录"}</button>`);

  const dirVal = plgScan.active_dir
    ? esc(plgScan.active_dir)
    : `未检测到<small>已扫描官方启动器、Steam、Epic 与 WeGame</small>`;
  let rsSub = "";
  if (r?.reshade && r.reshade.kind !== "none" && r.reshade.kind !== "occupied"){
    if (ownersTxt) rsSub = `<small>与 ${esc(ownersTxt)} 共用，卸载潮轴时保留</small>`;
    else if (!r.owned) rsSub = `<small>卸载潮轴时保留</small>`;
  }

  const uninstallOpts = (ready && !rejected && confirmOp === "uninstall")
    ? `<div class="plg-unopt" id="plgUnopt">
        ${r.will_remove_reshade && r.has_reshade_config ? `<label><input type="checkbox" id="plgCleanRsCfg"${cleanRsCfg ? " checked" : ""}${disWrite ? " disabled" : ""}><span>同时删除游戏目录中的 ReShade 配置与日志（ReShade.ini、ReShade.log）</span></label>` : ""}
        <label><input type="checkbox" id="plgCleanAppCfg"${cleanAppCfg ? " checked" : ""}${disWrite ? " disabled" : ""}><span>同时清除本机潮轴配置文件（轴库存档、悬浮窗设置与本地缓存）</span></label>
      </div>`
    : "";

  main.innerHTML = `<div class="pm-hd"><h1>画面插件</h1></div>
    <div class="${heroCls}">
      <div class="h-copy"><div class="h-st">${heroTitle}</div><p class="h-desc">${heroDesc}</p></div>
      <div class="h-acts">${heroActs}</div>
    </div>
    ${uninstallOpts}
    ${callouts}
    <div class="specs">
      <div class="srow"><span class="sk">游戏目录</span><span class="sv">${dirVal}</span><span class="sa">${dirActs.join("")}</span></div>
      <div class="srow"><span class="sk">ReShade</span><span class="sv">${plgReshadeText(r?.reshade)}${rsSub}</span><span class="sa"><button class="lk" id="plgRescanRow"${anyBusy ? " disabled" : ""}>重新检测</button></span></div>
    </div>`;

  const appVer = cleanVer(updInfo.app_version || boot.appVersion || "1.0.6");
  const revTitle = shortRev(updInfo.rev || boot.rev);
  let verStCls = "ver-st", verStTxt = "", railBody = "";

  if (dlTarget === "app"){
    const pct = Math.max(0, Math.min(100, dlPct));
    const sizeTxt = dlTotal > 0 ? `${fmtBytes(dlDone)} / ${fmtBytes(dlTotal)}` : fmtBytes(dlDone);
    verStCls = "ver-st new";
    verStTxt = `正在从${routeLabel(dlRoute)}下载…`;
    railBody = `<div class="prog"><div class="bar"><i style="width:${pct}%"></i></div><div class="ptxt"><span>${sizeTxt}</span><span>${dlTotal > 0 ? pct + "%" : "下载中"}</span></div></div>
      <p class="rnote">速度较慢时可取消后切换“${otherRouteLabel(dlRoute)}”线路重试。</p>
      <div class="racts"><button class="btn full" id="updCancelBtn">取消下载</button></div>`;
  } else if (appStaged){
    verStCls = "ver-st new";
    verStTxt = appStaged.message;
    railBody = `<div class="racts"><button class="btn" id="updCheckBtn"${disCheck ? " disabled" : ""}>重新检查</button></div>`;
  } else if (appU){
    verStCls = "ver-st new";
    verStTxt = `可更新至 ${fmtVer(appU.version)}${appU.size ? " · " + fmtMB(appU.size) : ""}`;
    const notesHtml = appU.notes?.length ? `<ul class="notes">${appU.notes.map(n => `<li>${esc(n)}</li>`).join("")}</ul>` : "";
    const disApp = anyBusy || env.found ? " disabled" : "";
    const rnoteTxt = env.found ? "鸣潮运行中，退出游戏后可更新。画面插件一并更新。" : "画面插件一并更新。";
    railBody = `${notesHtml}<div class="racts"><button class="btn pri" id="updAppBtn"${disApp}>更新并重启</button></div><p class="rnote">${rnoteTxt}</p>`;
  } else {
    if (updChecking){
      verStTxt = "正在检查…";
    } else if (updErr){
      verStCls = "ver-st err";
      verStTxt = `${updErr} · 可切换“${otherRouteLabel(updCfg.route)}”重试`;
    } else if (updCheck){
      verStTxt = `已是最新 · ${fmtTime(updCheck.checked_at)} 检查`;
    } else if (updCfg.last_checked_at){
      verStTxt = `上次检查 ${fmtTime(updCfg.last_checked_at)}`;
    } else {
      verStTxt = "尚未检查更新";
    }
    railBody = `<div class="racts"><button class="btn" id="updCheckBtn"${disCheck ? " disabled" : ""}>${updChecking ? "检查中…" : "检查更新"}</button></div>`;
  }

  const routeDis = dlTarget ? " disabled" : "";
  rail.innerHTML = `<div class="rsec">
      <h2>潮轴</h2>
      <div class="ver-hero"><span class="big"${revTitle ? ` title="${esc(revTitle)}"` : ""}>${esc(fmtVer(appVer))}</span></div>
      <p class="${verStCls}">${esc(verStTxt)}</p>
      ${railBody}
    </div>
    <div class="rsec">
      <div class="lab">下载线路<div class="route-opt">
        <button id="routeGitee" data-route="gitee" aria-pressed="${updCfg.route === "gitee"}"${routeDis}>国内（Gitee）</button>
        <button id="routeGithub" data-route="github" aria-pressed="${updCfg.route === "github"}"${routeDis}>国际（GitHub）</button>
      </div></div>
      <div class="fr">启动时自动检查 <button class="sw" role="switch" aria-checked="${updCfg.auto_check}" aria-label="启动时自动检查" id="updAutoSw"></button></div>
    </div>`;
}
async function scanPlugin(keepNote = false){
  try {
    const res = await invoke("plugin_scan");
    plgScan = {games:res?.games || [], active_dir:res?.active_dir || null, active_source:res?.active_source || null, report:res?.report || null, error:res?.error || ""};
    if (!keepNote){ plgNote = ""; plgErr = ""; }
  } catch (err){
    plgScan = {games:[], active_dir:null, active_source:null, report:null, error:String(err || "扫描游戏目录失败")};
  }
  plgLoaded = true;
  drawLive();
  drawPlg();
}
async function pickPlgDir(){
  if (plgBusy || dlTarget) return;
  clearConfirm();
  plgBusy = true; plgErr = ""; drawPlg();
  try {
    const res = await invoke("plugin_pick_dir");
    if (res){
      const key = plgKey(res.active_dir), games = [...plgScan.games];
      const existing = games.find(g => plgKey(g.dir) === key);
      if (!existing) games.unshift({dir:res.active_dir, source:res.active_source});
      plgScan = {games, active_dir:res.active_dir, active_source:existing?.source || res.active_source, report:res.report, error:""};
      plgNote = "";
    }
  } catch (err){
    plgErr = String(err || "选择目录失败");
  } finally {
    plgBusy = false; drawLive(); drawPlg();
  }
}
async function runPlgOp(op){
  if (plgBusy || dlTarget || !plgScan.active_dir) return;
  if (["uninstall", "replace", "downgrade"].includes(op) && confirmOp !== op){
    confirmOp = op;
    cleanRsCfg = false; cleanAppCfg = false;
    clearTimeout(confirmTimer);
    confirmTimer = setTimeout(() => { confirmTimer = 0; clearConfirm(); drawPlg(); }, op === "uninstall" ? 15000 : 5000);
    drawPlg();
    return;
  }
  const wantRs = op === "uninstall" && cleanRsCfg && Boolean(plgScan.report?.will_remove_reshade && plgScan.report?.has_reshade_config);
  const wantApp = op === "uninstall" && cleanAppCfg;
  clearConfirm();
  plgBusy = true; plgErr = ""; plgNote = ""; drawPlg();
  const cmd = op === "uninstall" ? "plugin_uninstall" : op === "update" ? "plugin_update" : "plugin_install";
  const args = cmd === "plugin_install"
    ? {dir:plgScan.active_dir, confirmed:op === "replace" || op === "downgrade", downgrade:op === "downgrade"}
    : cmd === "plugin_uninstall"
      ? {dir:plgScan.active_dir, cleanReshadeConfig:wantRs, cleanAppConfig:wantApp}
      : {dir:plgScan.active_dir};
  try {
    const res = await invoke(cmd, args);
    const notes = Array.isArray(res?.notes) ? res.notes.join(" ") : "";
    if (wantApp){
      Object.values(waits).forEach(clearTimeout);
      if (exByTimer){ clearTimeout(exByTimer); exByTimer = 0; }
      if (updBootTimer){ clearTimeout(updBootTimer); updBootTimer = 0; }
      for (const k of Object.keys(wrote)) delete wrote[k];
      appConfigCleared = true;
      AXES.splice(0, AXES.length, ...clone(DEFAULT_AXES));
      AXES.forEach(a => { delete a._p; a.origin = body(a); a.saved = body(a); });
      hist.clear();
      cur = AXES[0]; row = 0; caret = 0;
      view = normView({}); auto = {team:true, follow:true}; binds = {...BINDS};
      standby = false; standbyErr = "";
      card = {wide:false, note:true, by:""};
      updCfg = {route:"gitee", auto_check:true, last_checked_at:null}; updCheck = null; updErr = ""; appStaged = null;
      cvScene.set({hud:view.hud});
      drawStandby(); drawKb(); drawSeen(); drawView(); open(cur, 0); layCv();
      plgNote = "已卸载插件并清除本机配置文件，现可直接删除程序文件。" + (notes ? " " + notes : "");
    } else {
      plgNote = notes;
    }
    if (res?.report) plgScan = {...plgScan, report:res.report, error:""};
    else await scanPlugin(true);
  } catch (err){
    plgErr = String(err || "操作失败");
  } finally {
    plgBusy = false; drawLive(); drawPlg();
  }
}
async function runUpdateCheck({silent = false} = {}){
  if (updChecking || dlTarget) return;
  clearTimeout(updBootTimer); updBootTimer = 0;
  const route = updCfg.route, gen = ++updCheckGen;
  updChecking = true;
  if (!silent){ updErr = ""; plgErr = ""; }
  drawPlg();
  try {
    const res = await invoke("update_check", {route});
    if (gen !== updCheckGen || updCfg.route !== route) return;
    updCheck = res;
    updCfg = {...updCfg, last_checked_at:res.checked_at};
    await persistUpd();
    updErr = "";
    if (!silent && !res.app_update && plgReady()) plgNote = "";
  } catch (err){
    if (gen !== updCheckGen || updCfg.route !== route) return;
    if (!silent) updErr = String(err || "检查更新失败");
  } finally {
    updChecking = false;
    drawPlg();
  }
}
async function runAppOnlineUpdate(){
  if (plgBusy || dlTarget || env.found) return;
  clearConfirm();
  dlTarget = "app"; dlRoute = updCfg.route; dlDone = 0; dlTotal = 0; dlPct = 0; dlCancelled = false;
  updErr = ""; drawPlg();
  try {
    const res = await invoke("update_download_app", {route:dlRoute});
    appStaged = res;
  } catch (err){
    const msg = String(err || "工作台下载更新失败");
    if (!dlCancelled && !/取消/.test(msg)) updErr = msg;
  } finally {
    dlTarget = ""; dlRoute = ""; dlDone = 0; dlTotal = 0; dlPct = 0; dlCancelled = false;
    drawPlg();
  }
}
function cancelUpdateDownload(){
  if (!dlTarget) return;
  dlCancelled = true;
  invoke("update_cancel").catch(() => {});
}
async function loadUpdateInfo(){
  try {
    const info = await invoke("update_info");
    if (info){
      updInfo = {...updInfo, ...info};
      updCfg = {route:info.route === "github" ? "github" : "gitee", auto_check:info.auto_check !== false, last_checked_at:info.last_checked_at ?? null};
      wrote.update = JSON.stringify({route:updCfg.route, auto_check:updCfg.auto_check, last_checked_at:updCfg.last_checked_at ?? null});
    }
  } catch {}
  drawPlg();
}
function switchTab(id){
  if (activeView === "vOv" && id !== "vOv"){ cvFogGen++; cvFogKeyPending = ""; clearOvResetConfirm(); }
  activeView = id;
  if (id !== "vPlug") clearConfirm();
  $$(".top nav button").forEach(x => x.setAttribute("aria-selected", x.dataset.v === id));
  $$(".view").forEach(v => v.classList.toggle("on", v.id === id));
  drawPlugChrome();
  if (id === "vOv") openView();
  else if (id === "vPlug"){ drawPlg(); scanPlugin(true); }
  else pvStrip.onlayout();
}
$("#plgBan").onclick = async e => {
  const rb = e.target.closest("#restartBtn");
  if (rb){
    if (restarting || rb.disabled) return;
    restarting = true; rb.disabled = true; rb.blur();
    try { await invoke("restart"); }
    catch { restarting = false; rb.disabled = false; }
    return;
  }
  if (e.target.closest("#plgBanBtn")){ e.target.closest("#plgBanBtn").blur(); switchTab("vPlug"); }
};
$("#plugMain").onclick = e => {
  if (e.target.closest("#plgPick") || e.target.closest("#plgPickRow")){ e.stopPropagation(); pickPlgDir(); return; }
  if (e.target.closest("#plgRescan") || e.target.closest("#plgRescanRow")){ e.stopPropagation(); clearConfirm(); scanPlugin(false); return; }
  const sw = e.target.closest("#plgSwitch");
  if (sw){
    e.stopPropagation();
    menu(sw, plgScan.games.map(g => [`<span class="u">${esc(g.dir)}</span><small>${esc(g.source)}</small>`, async () => {
      if (plgBusy || dlTarget) return;
      clearConfirm();
      plgBusy = true; plgErr = ""; plgNote = ""; drawPlg();
      try {
        const res = await invoke("plugin_inspect", {dir:g.dir});
        plgScan = {...plgScan, active_dir:res.active_dir, active_source:res.active_source, report:res.report, error:""};
      } catch (err){ plgErr = String(err || "检测目录失败"); }
      finally { plgBusy = false; drawLive(); drawPlg(); }
    }]));
    return;
  }
  const act = e.target.closest("#plgActBtn");
  if (act){ e.stopPropagation(); runPlgOp(act.dataset.op || "install"); return; }
  if (e.target.closest("#plgDowngradeBtn")){ e.stopPropagation(); runPlgOp("downgrade"); return; }
  if (e.target.closest("#plgUninstallCancelBtn")){ e.stopPropagation(); clearConfirm(); drawPlg(); return; }
  if (e.target.closest("#plgUninstallBtn")){ e.stopPropagation(); runPlgOp("uninstall"); return; }
  if (e.target.closest("#plgCheckBtn")){ e.stopPropagation(); runUpdateCheck({silent:false}); }
};
$("#plugMain").addEventListener("change", e => {
  if (e.target.id === "plgCleanRsCfg"){ cleanRsCfg = e.target.checked; resetUninstallTimer(); }
  else if (e.target.id === "plgCleanAppCfg"){ cleanAppCfg = e.target.checked; resetUninstallTimer(); }
});
$("#plugRail").onclick = e => {
  if (e.target.closest("#updCancelBtn")){ e.stopPropagation(); cancelUpdateDownload(); return; }
  const rt = e.target.closest("[data-route]");
  if (rt){
    const next = rt.dataset.route === "github" ? "github" : "gitee";
    if (!dlTarget && updCfg.route !== next){
      updCheckGen++;
      updCfg = {...updCfg, route:next};
      updCheck = null;
      updErr = "";
      persistUpd();
      drawPlg();
    }
    return;
  }
  if (e.target.closest("#updAutoSw")){
    const next = !updCfg.auto_check;
    updCfg = {...updCfg, auto_check:next};
    if (!next && updBootTimer){ clearTimeout(updBootTimer); updBootTimer = 0; }
    persistUpd();
    drawPlg();
    return;
  }
  if (e.target.closest("#updAppBtn")){ e.stopPropagation(); runAppOnlineUpdate(); return; }
  if (e.target.closest("#updCheckBtn")){ e.stopPropagation(); runUpdateCheck({silent:false}); }
};
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState !== "visible" || !updCfg.auto_check || updChecking || dlTarget) return;
  const nowSec = Math.floor(Date.now() / 1000);
  if (!updCfg.last_checked_at || nowSec - updCfg.last_checked_at > 43200) runUpdateCheck({silent:true});
});

/* ---------- 顶栏状态 ---------- */
function drawLive(){
  let sub = "";
  if (!env.found){
    sub = env.live ? "未启动鸣潮 · 桌面预览" : "未检测到鸣潮";
  } else if (env.plug){
    sub = `鸣潮 ${num(env.area.w + "×" + env.area.h)} · 插件已接入`;
  } else {
    sub = `鸣潮 ${num(env.area.w + "×" + env.area.h)} · <b>插件未接入</b>`;
  }
  $("#live").innerHTML = `<span class="who3">${cur.team.map(avatar).join("")}</span><div><p>${!readonly && saveErr ? `<b title="${esc(saveErr)}">存档写入失败，请检查磁盘空间或权限</b>` : (env.live ? "提词中 · " : "待命 · ") + esc(cur.name)}</p><p>${sub}</p></div>`;
  $("#launch").innerHTML = zh(env.live ? "收起提词" : "开启提词") + num(binds.show); $("#launch").classList.toggle("pri", !env.live); }
$("#launch").onclick = async e => {
  e.currentTarget.blur();
  if (env.found && !env.plug && !env.live){ switchTab("vPlug"); return; }
  await flush(); invoke("live", {on:!env.live});
};

/* ---------- 悬浮窗设置：在矢量示意图里拖，位置按实机截图量过 ---------- */
let cvk = 1;
let cvFogCss = "", cvFogGen = 0, cvFogKeyDone = "", cvFogKeyPending = "", cvFogFailedKey = "", cvFogData = null, cvFogEl = null;
const cvScene = new Scene($("#cv"), {bg:"plan", hud:view.hud, ...units(env.area)}), cvStrip = new Strip(cvScene.el, {axis:cur, n:0, order:cur.team}); cvStrip.el.classList.add("edit");
const makeFogMask = (img, pow) => {
  const c = document.createElement("canvas"); c.width = img.mw; c.height = img.mh;
  const g = c.getContext("2d"), d = g.createImageData(img.mw, img.mh);
  for (let i = 0; i < img.mist.length; i++) d.data[i * 4 + 3] = 255 * (img.mist[i] / 255) ** pow;
  g.putImageData(d, 0, 0);
  return `url(${c.toDataURL()})`;
};
const cvFogKey = () => JSON.stringify([cvStrip.o.axis.id, cvStrip.o.axis.team, cvStrip.o.axis.open, cvStrip.o.axis.loop, cvStrip.o.order, cvStrip.o.lines, cvStrip.o.note, cvStrip.el.offsetWidth, cvStrip.el.offsetHeight]);
function syncCvFogDom(){
  if (!cvFogData || cvFogFailedKey){
    cvFogEl?.remove(); cvFogEl = null;
    cvStrip.el.classList.remove("fogged");
    return;
  }
  cvStrip.el.classList.add("fogged");
  if (view.scrim <= 0){
    cvFogEl?.remove(); cvFogEl = null;
    return;
  }
  if (!cvFogEl || !cvFogEl.isConnected){
    cvFogEl = document.createElement("div");
    cvFogEl.className = "fog";
    cvFogEl.innerHTML = `<i class="soft"></i><i class="dark"></i>`;
    cvStrip.el.prepend(cvFogEl);
  }
  if (cvFogEl.dataset.gen !== String(cvFogData.gen)){
    cvFogEl.dataset.gen = String(cvFogData.gen);
    cvFogEl.style.cssText = `left:${-PLUG_LEFT}px;top:${-PLUG_PAD}px;width:${cvFogData.w}px;height:${cvFogData.h}px`;
    const [softEl, darkEl] = cvFogEl.children;
    softEl.style.webkitMaskImage = softEl.style.maskImage = cvFogData.softMask;
    darkEl.style.webkitMaskImage = darkEl.style.maskImage = cvFogData.darkMask;
  }
  cvFogEl.children[1].style.opacity = dimOf(view.scrim);
}
function updateCvFog(){
  if (activeView !== "vOv") return;
  if (!cvStrip.el.offsetWidth || !cvStrip.el.offsetHeight) return;
  const key = cvFogKey();
  if (key === cvFogKeyDone || key === cvFogKeyPending || key === cvFogFailedKey){ syncCvFogDom(); return; }
  const gen = ++cvFogGen;
  cvFogKeyPending = key;
  cvFogFailedKey = "";
  syncCvFogDom();
  (async () => {
    try {
      if (!cvFogCss){
        const sheet = [...document.styleSheets].find(s => s.href?.endsWith("/core.css"));
        try { if (sheet) cvFogCss = [...sheet.cssRules].map(r => r.cssText).join("\n"); } catch {}
        if (!cvFogCss) cvFogCss = await (await fetch("core.css")).text();
      }
      const img = await stripImage(cvStrip.el, cvFogCss, 1, {soft:true});
      if (gen !== cvFogGen || activeView !== "vOv" || cvFogKey() !== key){
        if (gen === cvFogGen) cvFogKeyPending = "";
        return;
      }
      if (!img || img.mw * img.mh !== img.mist.length) throw new Error("mist size mismatch");
      cvFogData = {gen, w:img.w, h:img.h, softMask:makeFogMask(img, 0.6), darkMask:makeFogMask(img, 1)};
      cvFogKeyDone = key;
      cvFogKeyPending = "";
      cvFogFailedKey = "";
      syncCvFogDom();
    } catch {
      if (gen !== cvFogGen) return;
      cvFogKeyPending = "";
      cvFogKeyDone = "";
      cvFogData = null;
      cvFogFailedKey = key;
      syncCvFogDom();
    }
  })();
}
function layCv(){
  const w = $("#cv").clientWidth, h = $("#cv").clientHeight; if (!w) return;
  cvk = Math.min((w - 48)/cvScene.W, (h - 96)/cvScene.H); const s = cvScene.el.style; s.transform = `scale(${cvk})`; s.setProperty("--inv", (1/cvk).toFixed(2)); s.left = (w - cvScene.W*cvk)/2 + "px"; s.top = (h - 24 - cvScene.H*cvk)/2 + "px";
  const hit = placeStrip(cvScene, cvStrip, view.pos); $("#cvcap").innerHTML = hit.length ? `<b>遮挡提醒：与 ${hit.join("、")} 重叠</b>` : "无界面遮挡" + (view.pos.dock ? " · 可在预览区内直接拖拽定位" : "");
  $$("#dock button").forEach(b => b.setAttribute("aria-pressed", b.dataset.d === view.pos.dock)); $$("#lines button").forEach(b => b.setAttribute("aria-pressed", b.dataset.l === String(cvStrip.o.lines))); $$("#hudsw button").forEach(b => b.setAttribute("aria-pressed", b.dataset.h === view.hud));
  updateCvFog();
}
let ovResetConfirm = false, ovResetTimer = 0, ovResetDoneTimer = 0;
const isOvDefault = () => {
  const def = normView({});
  return !!view.pos && view.pos.dock === "keys" && view.lines === def.lines && !!view.note === def.note &&
    Math.abs(view.size - def.size) < 1e-6 && Math.abs(view.scrim - def.scrim) < 1e-6 &&
    normHud(view.hud) === def.hud &&
    auto.team === true && auto.follow === true &&
    Object.keys(BINDS).every(k => binds[k] === BINDS[k]);
};
function clearOvResetConfirm(){
  if (ovResetTimer){ clearTimeout(ovResetTimer); ovResetTimer = 0; }
  if (ovResetDoneTimer){ clearTimeout(ovResetDoneTimer); ovResetDoneTimer = 0; }
  ovResetConfirm = false;
  drawOvReset();
}
function drawOvReset(){
  const b = $("#ovReset"); if (!b) return;
  if (ovResetDoneTimer) return;
  const isDef = isOvDefault();
  if (isDef && ovResetConfirm){ clearTimeout(ovResetTimer); ovResetTimer = 0; ovResetConfirm = false; }
  b.disabled = isDef;
  b.classList.toggle("confirm", ovResetConfirm && !isDef);
  b.textContent = ovResetConfirm && !isDef ? "确认恢复默认" : "恢复默认设置";
}
$("#ovReset").onclick = async () => {
  const b = $("#ovReset"); if (b.disabled) return;
  if (!ovResetConfirm){
    ovResetConfirm = true;
    clearTimeout(ovResetDoneTimer); ovResetDoneTimer = 0;
    clearTimeout(ovResetTimer);
    ovResetTimer = setTimeout(() => { ovResetTimer = 0; ovResetConfirm = false; drawOvReset(); }, 5000);
    drawOvReset();
    return;
  }
  clearTimeout(ovResetTimer); ovResetTimer = 0; ovResetConfirm = false;
  if (rebinding){ rebinding.classList.remove("wait"); rebinding = null; }
  clearTimeout(waits.view);
  markUserEdit();
  view = normView({});
  auto = {team:true, follow:true};
  binds = {...BINDS};
  cvScene.set({hud:view.hud});
  drawView(); drawSeen(); drawKb(); drawLive(); layCv();
  await Promise.all([store("view", view), store("auto", auto), store("binds", binds)]);
  b.disabled = true; b.classList.remove("confirm"); b.textContent = "已恢复默认";
  clearTimeout(ovResetDoneTimer);
  ovResetDoneTimer = setTimeout(() => { ovResetDoneTimer = 0; drawOvReset(); }, 1400);
};
cvStrip.onlayout = layCv; editable(cvScene, cvStrip, p => { view.pos = p; clearOvResetConfirm(); saveView(); layCv(); }, () => cvk, on => cvScene.el.classList.toggle("edit", on));
$("#hudsw").onclick = e => { const b = e.target.closest("button"); if (!b) return; const next = normHud(b.dataset.h); if (view.hud === next) return; view.hud = next; clearOvResetConfirm(); saveView(); cvScene.set({hud:view.hud}); layCv(); };
$("#dock").onclick = e => { const b = e.target.closest("button"); if (b){ view.pos = {dock:b.dataset.d}; clearOvResetConfirm(); saveView(); layCv(); } };
$("#lines").onclick = e => { const b = e.target.closest("button"); if (b){ view.lines = b.dataset.l === "auto" ? "auto" : +b.dataset.l; clearOvResetConfirm(); saveView(); drawView(); } };
$("#size").oninput = e => { view.size = e.target.value/100; clearOvResetConfirm(); saveView(); drawView(); }; $("#scrim").oninput = e => { view.scrim = e.target.value/100; clearOvResetConfirm(); saveView(); drawView(); };
$("#note").onclick = () => { view.note = !view.note; clearOvResetConfirm(); saveView(); drawView(); };
/* 控件、示意图、下方预览都照 view 画；在游戏里拖了位置也走这里 */
function drawView(){ $("#size").value = Math.round(view.size*100); $("#sizeV").textContent = $("#size").value + "%"; $("#scrim").value = Math.round(view.scrim*100); $("#scrimV").textContent = $("#scrim").value + "%"; $("#note").setAttribute("aria-checked", view.note);
  if (pvStrip.o.note !== view.note) pvStrip.set({note:view.note}); else pvStrip.onlayout(); cvStrip.set({lines:view.lines, size:view.size, scrim:view.scrim, note:view.note}); drawOvReset(); }
function openView(){ cvScene.o.team = cur.team; cvScene.o.on = segAt(cur, 0)?.c || ""; cvScene.o.hud = view.hud; cvScene.set(units(env.area)); cvStrip.set({axis:cur, n:0, order:cur.team, refresh:1}); drawView(); drawOvReset(); }
const drawKb = () => { $$(".kb").forEach(b => { const no = failed.includes(b.dataset.b); b.classList.toggle("no", no); b.innerHTML = num(binds[b.dataset.b]) + (no ? zh("键位被占") : ""); }); $("#soon").innerHTML = auto.team && auto.follow ? `切人自动推进，重开副本自动回到启动；偶有错位可按 ${num(binds.next)} / ${num(binds.prev)} 手动微调。` : `按 ${num(binds.next)} / ${num(binds.prev)} 手动翻段；重开副本时连按两次 ${num(binds.show)} 即可归位启动。`; drawOvReset(); };

/* ---------- 自动认队 ---------- */
/* 漂泊者认不出属性，不配属性图标 */
const who = c => !c ? `<div class="no">未识别</div>` : c === "rover" ? `<div><span class="av"><img class="f" src="${ASSET}av/rover.webp" alt="漂泊者" draggable="false"></span>${zh("漂泊者")}</div>` : CH[c] ? `<div>${avatar(c)}${zh(CH[c].n)}</div>` : "";
function drawSeen(){ $("#auto").setAttribute("aria-checked", auto.team); $("#follow").setAttribute("aria-checked", auto.follow); $("#follow").disabled = !auto.team; $("#seenBox").style.display = auto.team ? "" : "none"; $("#seen").innerHTML = team ? team.map(who).join("") : "<p>进入游戏后自动识别</p>"; drawOvReset(); }
$("#auto").onclick = e => { e.currentTarget.blur(); markUserEdit(); auto = {...auto, team:!auto.team}; if (!auto.team){ team = null; store("pick", null); } clearOvResetConfirm(); drawSeen(); drawKb(); store("auto", auto); };
$("#follow").onclick = e => { e.currentTarget.blur(); if (!auto.team) return; markUserEdit(); auto = {...auto, follow:!auto.follow}; clearOvResetConfirm(); drawSeen(); drawKb(); store("auto", auto); };
function drawStandby(){ $("#standby").setAttribute("aria-checked", standby); const n = $("#standbyNote"); n.classList.toggle("err", !!standbyErr); n.textContent = standbyErr ? standbyErr : standby ? "关闭窗口仅收至托盘，右键托盘图标可彻底退出。" : "开机静默驻留托盘，启动鸣潮后自动唤起。"; }
$("#standby").onclick = async e => { const b = e.currentTarget; b.blur(); if (b.disabled) return; b.disabled = true; const next = !standby; try { await invoke("set_standby", {on:next}); standby = next; standbyErr = ""; } catch (err){ standbyErr = (next ? "开启后台待命失败：" : "关闭后台待命失败：") + err; } finally { b.disabled = false; drawStandby(); } };
$$(".kb").forEach(b => b.onclick = () => { drawKb(); $$(".kb").forEach(x => x.classList.remove("wait")); rebinding = b; b.classList.add("wait"); b.textContent = "请按键…"; });
async function rebind(e){ e.preventDefault(); if (/^(Control|Shift|Alt|Meta)$/.test(e.key)) return; const b = rebinding, id = b.dataset.b;
  if (e.key !== "Escape"){ const v = combo(e);
    if (e.key === "F12"){ b.textContent = v + " 键位被占"; return; }
    if (Object.entries(binds).some(([k, x]) => k !== id && x === v)){ b.textContent = v + " 已绑定"; return; }
    if (!await invoke("bindable", {text:v})){ b.textContent = "仅限功能键或组合键"; return; }      /* 单个字母数字登记了，游戏就收不到 */
    markUserEdit(); binds[id] = v; clearOvResetConfirm(); store("binds", binds); }
  rebinding = null; b.classList.remove("wait"); drawKb(); drawLive(); }
$$(".top nav button").forEach(b => b.onclick = () => { switchTab(b.dataset.v); b.blur(); });

/* ---------- 导入：左边贴文字、框选截屏或选择图片（先验暗码、无码转 L1 WinRT OCR，支持 1–4 张多图追加与一键拼图） ---------- */
const SAMPLE = "启动轴\n【千咲】：EAAAAA-R-E【齿轨轮回】-A（长按三段）-Q（满协奏切人）\n【达妮娅】：A（变奏入场期间）-E-R-EE-AAAA-R-Q（满协奏切人）\n【爱弥斯】：A3A4-R-E【光翼共奏】-F-Z-A3A4-E【光翼共奏】-Z-R-AAAA-Q（满协奏切人）";
const MORE_IDLE = `<div class="more-row"><span>识字不准或纯头像图？</span><span><button class="lk" data-m="ai">复制 AI 整理指令</button></span></div>`;
const NOTHING_HTML = `剪贴板中未检测到文字或图片。<br>请右键复制图片后再按 Ctrl+V。`;
const CARD_MAX_PX = 40_000_000, PIC_MAX_DIM = 4096, OCR_MAX_DIM = 8192, OCR_MAX_PX = 16_000_000, OCR_UPS = [1, 2, 3], MAX_IMP_PICS = 4;
const PROMPT_AI = `请把我提供的《鸣潮》输出轴内容（图片、文字或图文混合）整理成“潮轴”标准文字轴。严格遵守以下规则，只输出整理后的纯文字轴，不要解释、不要寒暄、不要多余说明：

1. 识图、读文与分段规则：
   - 按“启动”和“循环”分段（原内容只有一轮或只有循环时直接写“循环”；“启动轮/启动轴”统一写“启动”，“循环轮/循环轴”统一写“循环”）。
   - 标成“第一轮 / 第二轮 / 第三轮”时：写明“循环”的那一轮写进“循环”；都没写明就把最后一轮写进“循环”，前面几轮按顺序全部写进“启动”，一轮都不要丢。
   - 若图片由多张截图拼合（例如左/上是启动轴、右/下是循环轴），请按“启动 → 循环”顺序合并整理为同一套完整轴。
   - 若同时提供了截图与补充文字/初识别文本，请结合两者相互补全；若存在出入，以画面清晰可见的动作或更完整的表述为准。
   - 每名角色单次上场独占一行，格式：【角色全称】：动作-动作（切人条件）。
   - 竖向轴条：同一角色连续多行且中间无其他人上场时合并为一行；遇到“E→变奏X”把箭头前动作归入上一段末尾，再为 X 起新段并加“变奏”。
   - 横向多轨合轴流程图：严格顺着切人箭头从左到右按时间顺序逐段输出，不要按轨道分别抄完再换轨。
   - 单行连写快切（空格、逗号、“切”、“变奏X”、“变X”相连）：按切人顺序拆成每段一行。
   - 纯头像无字图 / 头像加动作小字的流程图：一个格子就是一段，从左到右、从上到下依次输出；先用标题简称（如爱安莫、卡夏千、守心今）确定是哪三名角色，再按头像对号，不要写标题以外的角色。
   - 忽略图例说明、配装、共鸣效率、注、水印与弹幕文字。

2. 角色名称规范：
   - 一律写官方全称，漂泊者写明属性（漂泊者·衍射 / 漂泊者·湮灭 / 漂泊者·气动 / 漂泊者·导电）。
   - 注意区分易混角色：安娜 / 安可、洛瑟菈 / 洛可可、今汐（常见简写为“今”或“汐”）、秧秧·玄翎（简称“秧”）、布兰特（简称“船”）、尤诺（简称“月”）、奥古斯塔（简称“日”）、漂泊者·导电（常见简写为“雷”或“雷主”）、锁暝、心、穗穗、绯雪、爱弥斯、莫宁、卡提希娅、夏空、千咲、守岸人。
   - “机兵”不是单独角色，是爱弥斯的机兵形态：“变机兵”“机兵a4E”都写成【爱弥斯】，并在动作后加备注（机兵形态）。

3. 动作统一写法（用短横线 - 连接）：
   - 普攻：A；数字在前表示次数（2A→AA、3A→AAA、4A→AAAA、5A→AAAAA）；小写 a 带连段数字如 a1234→AAAA、a123→AAA、a12→AA、a1→A；非1起头保留段位（a2→A2、a23→A2A3、a34→A3A4、a234→A2A3A4）。
   - 重击 / 蓄力：Z
   - 共鸣技能：E（强化技能写 强E，长按写 长E / 长A，多段技能可写 E1 / E2）
   - 共鸣解放 / 大招：R（大招终结段可写 R 或 R2）
   - 声骸：Q
   - 谐度破坏 / 处决：F
   - 变奏入场：变奏（原内容里的“变”标、“变X”、“→变奏X”均转成该角色段首的 变奏）
   - 跳跃：跳（跳A / 跳+A 写 跳-A；连跳写 跳×2 / 跳×3）
   - 闪避 / 闪反：闪
   - 下落攻击 / 下落A / A落 / A下落：下落（A落 / A下落 写 A-下落）
   - 可选动作：如 (A)、(E) 写 A?、E?；短招式名（如电锯终结、居合）可用【招式名】保留；看不清写 ?；简短提示放括号备注如（自动）、（后续正常打一套），带说明的段也要保留，一段都不要丢。

4. 切人条件（写在每段末尾括号里）：
   - 满协奏切人（或切人箭头标了“变奏”、或下段开头为“变/变奏”）：写（协奏满切）；循环最后一段的下段就是循环第一段
   - 例外（同奏体系）：本段和下段都是锁暝、心、今汐之一，且下段带变奏：写（同奏切）
   - 未满协奏快切 / 合轴（如普通切人箭头，且下段没有“变”标）：写（合轴切）；后撤步切写（后撤步切）`;

let R = null, qMode = "声骸", impGen = 0, impUrl = "", impTimer = 0, impAxis = null, impImgSize = null, impReading = false, impBusy = false, namePicks = new Map(), lastAsks = [];
let impPics = [], impOcrMode = "", impOcrErr = "", impTxtDirty = false, impNotice = "", impNoticeTimer = 0, impMoreMode = "";
const impRevoke = () => { if (impUrl){ URL.revokeObjectURL(impUrl); impUrl = ""; } impImgSize = null; };
const impPicsFree = () => { for (const p of impPics) if (p.url) URL.revokeObjectURL(p.url); impPics = []; impOcrMode = ""; impOcrErr = ""; impTxtDirty = false; closePicView(); };
const clearImpNotice = () => { clearTimeout(impNoticeTimer); impNoticeTimer = 0; impNotice = ""; };
const impFree = () => { clearTimeout(impTimer); impTimer = 0; clearImpNotice(); impRevoke(); };
const cancelCard = () => { if (impReading){ impReading = false; invoke("cancel_card").catch(() => {}); } };
const logImport = line => { const s = String(line || "").replace(/[\r\n]/g, "").slice(0, 300); invoke("import_log", {line:s}).catch(() => {}); };
const resolvedChar = g => nameAsk(g.who) === null ? g.c : (namePicks.get(g.who) || null);
const hidePic = () => { $("#pic").classList.remove("on"); $("#pic").innerHTML = ""; $("#txt").hidden = false; };
function setImpNotice(msg, ms = 2600){
  clearTimeout(impNoticeTimer); impNotice = msg || "";
  if (impNotice && ms > 0){
    const g = impGen;
    impNoticeTimer = setTimeout(() => { impNoticeTimer = 0; if (g === impGen){ impNotice = ""; drawRes(); } }, ms);
  }
  drawRes();
}
function setImpBusy(on){ impBusy = on; $("#snip").disabled = on; $("#pick").disabled = on; }
function openPicView(idx){
  const p = impPics[idx]; if (!p) return;
  $("#picViewCap").textContent = `${impPics.length > 1 ? `图 ${idx + 1} / ${impPics.length} · ` : ""}${p.src} · ${p.w} × ${p.h}`;
  $("#picViewImg").src = p.url;
  $("#picView").hidden = false;
}
function closePicView(){ if ($("#picView")){ $("#picView").hidden = true; $("#picViewImg").removeAttribute("src"); } }
function fitImpPic(){
  const img = $("#pic img"); if (!img || !impImgSize) return;
  const pic = $("#pic"), maxW = Math.min(328, Math.max(80, pic.clientWidth - 44)), maxH = Math.min(400, Math.max(80, pic.clientHeight - 18));
  const k = Math.min(1, maxW / impImgSize[0], maxH / impImgSize[1]);
  img.style.width = Math.round(impImgSize[0] * k) + "px"; img.style.height = Math.round(impImgSize[1] * k) + "px";
}
function drawImpChrome(){
  const ref = $("#ocrRef"), inOcr = impPics.length > 0;
  const singleNoLang = inOcr && impOcrMode === "no_lang" && impPics.length === 1;
  const multiMode = inOcr && !singleNoLang;
  $("#snip").textContent = multiMode ? "追加框选" : "框选屏幕";
  $("#pick").textContent = multiMode ? "追加图片" : "选择图片";
  $("#snip").disabled = impBusy; $("#pick").disabled = impBusy;
  if (!inOcr){
    ref.hidden = true; ref.className = "ocr-ref"; ref.innerHTML = "";
    return;
  }
  if (singleNoLang){
    const p = impPics[0];
    ref.hidden = true; ref.className = "ocr-ref"; ref.innerHTML = "";
    $("#txt").hidden = true;
    const img = document.createElement("img"); img.alt = "原图"; img.src = p.url; img.style.cursor = "pointer"; img.title = "点击查看大图"; img.onclick = () => openPicView(0);
    impImgSize = [p.w, p.h];
    $("#pic").classList.add("on"); $("#pic").replaceChildren(img); fitImpPic();
    return;
  }
  hidePic();
  ref.hidden = false;
  if (impPics.length === 1){
    const p = impPics[0];
    ref.className = "ocr-ref";
    ref.innerHTML = `<div class="ocr-thumb" data-view="0" title="点击查看大图"><img src="${p.url}" alt="原图"></div><div class="ocr-meta"><div class="m1">本地识字<small>· ${esc(p.src)}</small></div><div class="m2"><button class="lk" data-ocr-act="view" data-i="0">看原图</button><button class="lk" data-ocr-act="resnip">重截</button><button class="lk" data-ocr-act="copy">复制原图</button></div></div>`;
  } else {
    ref.className = "ocr-ref multi";
    ref.innerHTML = `<div class="ocr-thumbs">${impPics.map((p, i) => `<div class="ocr-thumb" data-view="${i}" title="图 ${i + 1}：点击查看大图"><img src="${p.url}" alt="原图 ${i + 1}"><span class="idx">${i + 1}</span><button type="button" class="rm" data-rm="${i}" aria-label="移除第 ${i + 1} 张">×</button></div>`).join("")}${impPics.length < MAX_IMP_PICS ? `<button type="button" class="ocr-thumb-add" data-ocr-act="add" title="继续追加图片（最多 4 张）">+</button>` : ""}</div><div class="ocr-meta"><div class="m1">已导入 ${impPics.length} 张<small>· 追加识字</small></div><div class="m2"><button class="lk" data-ocr-act="copy">复制拼图</button></div></div>`;
  }
}
/* 开着导入或导出窗时，后面整块点不到也选不中；#pop 不锁（导入窗改字、选人都靠它） */
const modalLock = keep => [...$("#win").children].forEach(e => { e.inert = !!keep && e.id !== keep && e.id !== "pop"; });
function openImp(){ closePop(); cancelCard(); impGen++; impFree(); impPicsFree(); impAxis = null; namePicks.clear(); lastAsks = []; hidePic(); $("#res").classList.remove("wide-nick"); $("#txt").value = ""; $("#okImp").textContent = "存入轴库"; more(""); drawImpChrome(); parse(); modalLock("ov"); $("#ov").classList.add("on"); $("#txt").focus(); }
function closeImp(){ closePop(); cancelCard(); impGen++; impFree(); impPicsFree(); impAxis = null; namePicks.clear(); lastAsks = []; hidePic(); drawImpChrome(); $("#ov").classList.remove("on"); modalLock(null); }
function more(m = ""){
  impMoreMode = m;
  if (m === "none"){ $("#more").innerHTML = ""; return; }
  if (m === "ai-img"){
    $("#more").innerHTML = `<div class="l2-bar"><strong>已复制 AI 整理指令</strong> · 将${impPics.length > 1 ? "拼图" : "原图"}与指令发给常用 AI，复制结果回此处按 Ctrl+V 即可 <button class="lk" data-m="">返回</button></div>`;
    return;
  }
  if (m === "ai-txt"){
    $("#more").innerHTML = `<div class="l2-bar"><strong>已复制 AI 整理指令</strong> · 发给常用 AI（可直接附图或文字），复制结果回此处按 Ctrl+V 即可 <button class="lk" data-m="">返回</button></div>`;
    return;
  }
  $("#more").innerHTML = MORE_IDLE;
}
/* 图里识出来的字没有一段认得出角色（头像图常见）：不当成轴，直接给 AI 兜底；用户自己动过文字就照常解析 */
const ocrUseless = () => impPics.length > 0 && !impTxtDirty && !(R && [...R.open, ...R.loop].some(g => { const q = nameAsk(g.who); return q === null ? g.c : q.length; }));
function askAI(forceImg = false){
  const hasPic = forceImg || impPics.length > 0 || $("#pic").classList.contains("on");
  const raw = ocrUseless() ? "" : $("#txt").value.trim();      /* 乱码不带进指令，免得误导 AI */
  const payload = raw
    ? `${PROMPT_AI}\n\n${hasPic ? "附参考文字（如同时附带图片请图文互补整理，有出入以清晰画面为准）：" : "原攻略如下："}\n${raw}`
    : PROMPT_AI;
  navigator.clipboard?.writeText(payload).catch(() => {});
  if (hasPic){
    more("ai-img");
  } else {
    more("ai-txt");
    $("#txt").focus();
  }
}
$("#more").onclick = e => { const b = e.target.closest("[data-m]"); if (b) b.dataset.m === "ai" ? askAI(false) : more(b.dataset.m); };
function parse(){ R = $("#txt").value.trim() ? parseText($("#txt").value) : null; qMode = R && R.qAsk && /大招?\s*Q|开\s*Q/.test($("#txt").value) ? "大招" : "声骸"; drawRes(); }
const showT = t => typeof t !== "string" ? t : R && R.qAsk && qMode === "大招" ? t.replace("Q", "R") : t;
const impLn = (g, s, i, rc) => `<div class="row"><span class="ch">${rc ? avatar(rc) + zh(CH[rc].s) : `<button class="bad" data-w="${s},${i}">${esc(g.who)}</button>`}</span><div class="bd"><div class="acts">${g.a.map((t, j) => typeof t === "string" ? tok(showT(t)) : `<button class="bad" data-b="${s},${i},${j}">${esc(t.bad)}</button>`).join("")}${cond(g.x)}</div>${g.n ? `<p>${esc(g.n)}</p>` : ""}</div></div>`;
const impSections = (d, resolve) => ["open", "loop"].map(s => d[s].length ? `<div class="g">${s === "open" ? "启动" : "循环"}</div>` + d[s].map((g, i) => impLn(g, s, i, resolve ? resolve(g) : g.c)).join("") : "").join("");
function drawFallbackBox(title, lines){
  const copyLab = impPics.length > 1 ? "复制拼图" : "复制原图";
  return `<div class="fb-wrap"><div class="fb-box"><h4>${esc(title)}</h4>${lines.map(l => `<p>${esc(l)}</p>`).join("")}<div class="fb-acts"><button class="btn pri" data-ocr-act="l2img">复制 AI 整理指令（免 Key）</button><button class="btn" data-ocr-act="copy">${copyLab}</button><button class="btn" data-ocr-act="resnip">重新框选</button></div></div></div>`;
}
function drawRes(){
  if (impAxis) return;
  $("#okImp").textContent = "存入轴库";
  const hasBrokenQr = impPics.some(p => p.brokenQr);
  if (impPics.length > 0 && impOcrMode === "no_lang"){
    lastAsks = []; $("#res").classList.remove("wide-nick");
    $("#res").innerHTML = drawFallbackBox("未检测到系统简体中文识字组件", [
      hasBrokenQr
        ? "检测到卡片码，但图片压缩过重导致数据残缺；当前 Windows 未安装“中文（简体）”离线识字语言包，无法在本地识字。"
        : "未在图片中检测到潮轴卡片码，且当前 Windows 未安装“中文（简体）”离线识字语言包，无法在本地识字。",
      "可在 Windows 设置 → 时间和语言 → 语言与区域 添加“中文（简体）”后重试；花字图或纯头像一图流也可直接交给常用 AI（豆包 / DeepSeek / Kimi / Gemini）识图。"
    ]);
    $("#st").textContent = impNotice || "等待识图结果或粘贴整理后的文字轴";
    $("#okImp").disabled = true;
    return;
  }
  const L = R && !ocrUseless() ? [...R.open, ...R.loop] : [];
  if (!L.length){
    lastAsks = []; $("#res").classList.remove("wide-nick");
    if (impPics.length > 0){
      if (impOcrMode === "error"){
        $("#res").innerHTML = drawFallbackBox("本地识字失败", [
          impOcrErr || "调用系统识字组件时发生异常。",
          "可直接复制 AI 整理指令与原图交给常用 AI（豆包 / DeepSeek / Kimi / Gemini），或重新框选更清晰的区域。"
        ]);
      } else {
        $("#res").innerHTML = drawFallbackBox("未在图片中识别到有效文字轴", [
          hasBrokenQr
            ? "检测到卡片码，但图片压缩过重导致数据残缺。请使用原图后重试。"
            : "未在图片中检测到潮轴卡片码，本地识字也未提取到标准文字轴段落。",
          "花字图或纯头像一图流可直接交给常用 AI（豆包 / DeepSeek / Kimi / Gemini）识图，再将结果贴回左侧即可。"
        ]);
      }
      $("#st").textContent = impNotice || "等待识图结果或粘贴整理后的文字轴";
      $("#okImp").disabled = true;
      return;
    }
    $("#res").innerHTML = `<div class="no">${R && R.prose ? `检测到攻略解说文本，非标准按键轴。<button class="lk" id="toAI">复制指令交由 AI 整理</button>` : R ? "未能解析出有效段落。请按“角色名：动作序列”每段一行排布。" : `兼容库街区、B站及贴吧常见文字轴写法，支持无分隔连写。<button class="lk" id="smp">填入示例</button>`}</div>`;
    $("#st").textContent = impNotice || "";
    $("#okImp").disabled = true;
    if ($("#smp")) $("#smp").onclick = () => { $("#txt").value = SAMPLE; parse(); };
    if ($("#toAI")) $("#toAI").onclick = () => askAI(false);
    return;
  }
  const askMap = new Map();
  for (const g of L){
    const cands = nameAsk(g.who);
    if (cands === null) continue;
    const it = askMap.get(g.who) || {who:g.who, cands, count:0};
    it.count++; askMap.set(g.who, it);
  }
  lastAsks = [...askMap.values()];
  const askBox = lastAsks.length ? `<div class="ask"><p>以下称呼存在歧义或未收录，请点选对应共鸣者</p>${lastAsks.map((it, qi) => {
    const picked = namePicks.get(it.who) || null;
    const shown = picked && !it.cands.includes(picked) ? [...it.cands, picked] : it.cands;
    return `<div class="q"><span class="w">${zh(it.who)}<small>${it.count} 段</small></span>${shown.map(id => `<button data-qi="${qi}" data-c="${id}" aria-pressed="${picked === id}">${avatar(id)}${zh(CH[id].n.replace("漂泊者·", ""))}</button>`).join("")}<button class="oth" data-oth="${qi}">其他角色</button></div>`;
  }).join("")}</div>` : "";
  const pending = lastAsks.filter(it => !namePicks.get(it.who)).length;
  const badActs = L.reduce((n, g) => n + g.a.filter(t => typeof t !== "string").length, 0);
  const team = [...new Set(L.map(resolvedChar).filter(Boolean))];
  const totalFixes = impPics.reduce((s, p) => s + (p.fixes || 0), 0);
  const ocrTags = [...new Set(impPics.flatMap(p => p.tags || []))].slice(0, 3);
  const ocrSub = impPics.length > 0 ? `<div class="ocr-sub"><span>${impPics.length > 1
    ? `已按顺序合并 ${impPics.length} 张图片识字结果${totalFixes ? ` · 自动修正 ${totalFixes} 处写法${ocrTags.length ? `（${esc(ocrTags.join("、"))}）` : ""}` : ""}`
    : totalFixes ? `自动修正 ${totalFixes} 处识字与写法${ocrTags.length ? ` · ${esc(ocrTags.join("、"))}` : ""}` : "本地识字完成 · 可直接编辑左侧文字轴"}</span></div>` : "";
  $("#res").classList.toggle("wide-nick", hasLongNick(team));
  $("#res").innerHTML = ocrSub + askBox + impSections(R, resolvedChar);
  const parts = [];
  if (impPics.length > 1) parts.push(`${impPics.length} 张图片已合并`);
  else if (impPics.length === 1 && totalFixes) parts.push(`已自动纠错 ${totalFixes} 处`);
  if (pending) parts.push(`<b>${pending} 处角色待确认</b>`);
  if (badActs) parts.push(`<b>${badActs} 处待修正（点击修改）</b>`);
  if (!pending && !badActs) parts.push(team.length > 3 ? `<b>含 ${team.length} 名共鸣者，超出三人编队</b>` : "全部解析");
  $("#st").innerHTML = `<span>共 ${L.length} 段 · ${parts.join(" · ")}${R.prose ? ` · 已略过 ${R.prose} 行解说` : ""}${impNotice ? ` · ${esc(impNotice)}` : ""}${!pending && !badActs && team.length === 2 ? " · 存为双人队" : !pending && !badActs && team.length === 1 ? " · 存为单人队" : ""}</span>` + (R.qAsk ? `<span style="display:flex;align-items:center;gap:4px">文中的 Q 指代<span class="opt"><button data-q="声骸" aria-pressed="${qMode === "声骸"}">声骸</button><button data-q="大招" aria-pressed="${qMode === "大招"}">大招</button></span></span>` : "");
  $("#okImp").disabled = pending > 0 || badActs > 0 || team.length > 3;
}
const bytesEq = (a, b) => a.length === b.length && a.every((v, i) => v === b[i]);
function findSameAxis(axis){
  let want; try { want = packAxis(axis); } catch { return null; }
  return AXES.find(x => { try { return bytesEq(packAxis(x), want); } catch { return false; } }) || null;
}
function drawCardAxis(a){
  R = null; impAxis = a; lastAsks = [];
  const secText = a.sec ? `${a.sec} ${a.loop.length ? "秒 / 轮" : "秒"}` : "";
  $("#res").classList.toggle("wide-nick", hasLongNick(a.team));
  $("#res").innerHTML = `<div class="nm2"><span>${esc(a.name)}</span>${secText ? `<small>${secText}</small>` : ""}</div>` + impSections(a);
  const dup = findSameAxis(a);
  $("#st").textContent = dup ? "轴库已有此轴" : `共 ${a.open.length + a.loop.length} 段 · 卡片校验无误，完整还原`;
  $("#okImp").textContent = dup ? "跳转至该轴" : "存入轴库";
  $("#okImp").disabled = false;
  return !!dup;
}
function drawCardMsg(kind, info = null){
  R = null; impAxis = null; lastAsks = [];
  $("#res").classList.remove("wide-nick");
  const html = kind === "broken" ? "检测到卡片码，但图片压缩过重导致数据残缺。<br>请使用原图后重试。"
    : kind === "newer" ? "此卡片由更高版本潮轴生成，当前版本暂不兼容。<br>请升级至最新版后再导入。"
    : kind === "error" ? `卡片解析异常，请重试。若仍失败，请将下方诊断信息反馈给作者：<br>${esc(info.why)}，${info.w}×${info.h}，${esc(info.mime)}`
    : "无法读取该文件，请更换有效的 PNG 或 JPG 图片重试。";
  $("#res").innerHTML = `<div class="no">${html}</div>`;
  $("#st").textContent = "";
  $("#okImp").textContent = "存入轴库";
  $("#okImp").disabled = true;
}
const ocrScale = (bmp, up) => Math.min(up, OCR_MAX_DIM / Math.max(bmp.width, bmp.height), Math.sqrt(OCR_MAX_PX / Math.max(1, bmp.width * bmp.height)));
function rasterizeForOcr(bmp, scale){
  let w = bmp.width, h = bmp.height;
  w = Math.max(1, Math.floor(w * scale)); h = Math.max(1, Math.floor(h * scale));
  const cv = document.createElement("canvas"); cv.width = w; cv.height = h;
  const ctx = cv.getContext("2d", {willReadFrequently:true});
  ctx.imageSmoothingQuality = "high"; ctx.fillStyle = "#ffffff"; ctx.fillRect(0, 0, w, h); ctx.drawImage(bmp, 0, 0, w, h);
  const rgba = ctx.getImageData(0, 0, w, h).data;
  cv.width = cv.height = 0;
  const buf = new Uint8Array(8 + rgba.length), dv = new DataView(buf.buffer);
  dv.setUint32(0, w, true); dv.setUint32(4, h, true); buf.set(rgba, 8);
  return {w, h, buf};
}
/* 字太小或太大系统组件都会漏字，且不报错：几种倍数各识一遍，交给 pickOcrText 挑最好的（B-022） */
async function recognizeBest(bmp, alive){
  const texts = []; let last = 0, empty = null, failed = null;
  for (const up of OCR_UPS){
    const scale = ocrScale(bmp, up); if (last && scale < last * 1.1) continue; last = scale;
    let r;
    try { r = await invoke("ocr_image", rasterizeForOcr(bmp, scale).buf); } catch (err){ r = {status:"error", text:"", lines:[], why:String(err || "系统识字调用失败")}; }
    if (!alive()) return null;
    if (r?.status === "no_lang") return r;
    if (r?.status === "ok" && r.text) texts.push(ocrRows(r.lines || [r.text], r.boxes)); else if (r?.status === "empty") empty = r; else failed = r;
  }
  return texts.length ? {status:"ok", best:pickOcrText(texts)} : empty || failed || {status:"error", why:"本地识字失败"};
}
async function runOcrOnImage(file, source, bmp, url, origW, origH, gen, {replace = false, brokenQr = false} = {}){
  const res = await recognizeBest(bmp, () => gen === impGen && $("#ov").classList.contains("on"));
  if (gen !== impGen || !$("#ov").classList.contains("on")){
    if (url) URL.revokeObjectURL(url);
    return false;
  }
  if (replace) impPicsFree();
  impRevoke(); impAxis = null;
  const status = res?.status || "error";
  if (status === "no_lang"){
    impPics.push({url, w:origW, h:origH, src:source, blob:file, ocrText:"", fixes:0, tags:[], brokenQr:!!brokenQr});
    impOcrMode = "no_lang"; impOcrErr = res?.why || "";
    more(impMoreMode === "ai-img" ? "ai-img" : "");
    drawImpChrome(); drawRes();
    return true;
  }
  if (status === "ok" && res.best.text){
    const cleaned = res.best;
    const firstPic = impPics.length === 0;
    impPics.push({url, w:origW, h:origH, src:source, blob:file, ocrText:cleaned.text, fixes:cleaned.fixes, tags:cleaned.tags, brokenQr:!!brokenQr});
    impOcrMode = "ok"; impOcrErr = "";
    if (firstPic || !$("#txt").value.trim()){
      $("#txt").value = cleaned.text; impTxtDirty = false;
    } else {
      $("#txt").value = $("#txt").value.replace(/\s+$/, "") + "\n" + cleaned.text;
    }
    more(impMoreMode === "ai-img" ? "ai-img" : "");
    drawImpChrome(); parse();
    return true;
  }
  impPics.push({url, w:origW, h:origH, src:source, blob:file, ocrText:"", fixes:0, tags:[], brokenQr:!!brokenQr});
  if (status === "error"){
    impOcrMode = $("#txt").value.trim() ? "ok" : "error";
    impOcrErr = res?.why || "本地识字失败";
  } else {
    impOcrMode = $("#txt").value.trim() ? "ok" : "empty";
    impOcrErr = "";
  }
  more(impMoreMode === "ai-img" ? "ai-img" : "");
  drawImpChrome();
  if ($("#txt").value.trim()) parse(); else { R = null; drawRes(); }
  return true;
}
async function readCardFile(file, source = "粘贴", {replace = false, append = false} = {}){
  const gen = ++impGen, t0 = performance.now();
  const mime = String(file?.type || "未知").replace(/[\r\n]/g, "").slice(0, 60), bytes = Number(file?.size) || 0;
  const log = (result, w, h, step = 0, why = "") => logImport(`${source} | ${mime} | ${bytes}B | ${w}×${h} | ${result} | ${step ? `第${step}档` : "-"} | ${Math.round(performance.now() - t0)}ms | ${why || "-"}`);
  cancelCard(); impReading = true;
  clearTimeout(impTimer); impTimer = 0; clearImpNotice(); closePop();
  if (!append){
    impAxis = null; R = null; lastAsks = [];
    $("#res").classList.remove("wide-nick"); $("#res").innerHTML = "";
    $("#st").textContent = ""; $("#okImp").textContent = "存入轴库"; $("#okImp").disabled = true;
    impTimer = setTimeout(() => { impTimer = 0; if (gen === impGen && $("#ov").classList.contains("on")) $("#res").innerHTML = `<div class="no">正在解析图片…</div>`; }, 200);
  }
  let bmp = null, url = "", origW = 0, origH = 0;
  const showAsCard = img => {
    impPicsFree(); impRevoke(); impUrl = url; url = ""; impImgSize = [origW, origH];
    drawImpChrome();
    $("#txt").hidden = true; more("none");
    $("#pic").classList.add("on"); $("#pic").replaceChildren(img); fitImpPic();
  };
  try {
    try { bmp = await createImageBitmap(file); } catch (err) {
      const em = String(err?.message || err || "").replace(/[\r\n]/g, "").slice(0, 80);
      if (gen !== impGen || !$("#ov").classList.contains("on")){ log("已取消", 0, 0); return; }
      impReading = false;
      if (append){ setImpNotice("无法读取该文件，请更换有效的 PNG 或 JPG 图片重试。"); log("打不开", 0, 0, 0, em); return; }
      impFree(); impPicsFree(); hidePic(); $("#txt").value = ""; more(""); drawImpChrome(); drawCardMsg("unreadable"); log("打不开", 0, 0, 0, em); return;
    }
    origW = bmp.width; origH = bmp.height;
    if (gen !== impGen || !$("#ov").classList.contains("on")){ log("已取消", origW, origH); return; }
    url = URL.createObjectURL(file);
    const img = document.createElement("img"); img.alt = "卡片"; img.src = url;
    await img.decode();
    if (gen !== impGen || !$("#ov").classList.contains("on")){ URL.revokeObjectURL(url); url = ""; log("已取消", origW, origH); return; }
    if (!append) showAsCard(img);

    let w = origW, h = origH;
    if (w * h > CARD_MAX_PX){ const s = Math.sqrt(CARD_MAX_PX / (w * h)); w = Math.max(1, Math.floor(w * s)); h = Math.max(1, Math.floor(h * s)); }
    const cv = document.createElement("canvas"); cv.width = w; cv.height = h;
    const ctx = cv.getContext("2d", {willReadFrequently: true});
    ctx.fillStyle = "#fff"; ctx.fillRect(0, 0, w, h); ctx.drawImage(bmp, 0, 0, w, h);
    const rgba = ctx.getImageData(0, 0, w, h).data;
    cv.width = cv.height = 0;
    const buf = new Uint8Array(8 + w * h), dv = new DataView(buf.buffer);
    dv.setUint32(0, w, true); dv.setUint32(4, h, true);
    for (let i = 0, p = 8; i < rgba.length; i += 4, p++) buf[p] = Math.round(rgba[i] * 0.299 + rgba[i + 1] * 0.587 + rgba[i + 2] * 0.114);

    let res, cmdErr = "";
    try { res = await invoke("read_card", buf); } catch (err){ cmdErr = String(err || "读图命令失败"); res = null; }
    if (gen !== impGen || !$("#ov").classList.contains("on")){ if (url){ URL.revokeObjectURL(url); url = ""; } log("已取消", origW, origH, res?.step || 0, res?.why || cmdErr); return; }
    impReading = false; clearTimeout(impTimer); impTimer = 0;
    if (res?.cancelled){ if (url){ URL.revokeObjectURL(url); url = ""; } log("已取消", origW, origH); return; }
    const why = cmdErr || res?.why || "";
    if (why){
      log("出错", origW, origH, res?.step || 0, why);
      if (append){
        if (url){ URL.revokeObjectURL(url); url = ""; }
        setImpNotice("卡片解析异常，请重试");
        return;
      }
      return drawCardMsg("error", {why, w:origW, h:origH, mime});
    }
    const fallbackOcr = async (brokenQr = false) => {
      if (append && impPics.length >= MAX_IMP_PICS){
        if (url){ URL.revokeObjectURL(url); url = ""; }
        setImpNotice("最多支持合并 4 张图片");
        return;
      }
      log("转识字", origW, origH, 0);
      const handedUrl = append ? url : impUrl;
      if (append) url = ""; else { impUrl = ""; impImgSize = null; }
      await runOcrOnImage(file, source, bmp, handedUrl, origW, origH, gen, {replace: !append, brokenQr});
    };
    if (!res || !res.text){
      await fallbackOcr(!!res?.seen);
      return;
    }

    let decoded;
    try { decoded = await decodeCard(res.text); } catch (err){
      if (gen !== impGen || !$("#ov").classList.contains("on")){ if (url){ URL.revokeObjectURL(url); url = ""; } return; }
      const m = err?.message || "";
      if (m === "卡片来自更新的版本" || m === "卡片里有新角色"){
        log("新版", origW, origH, res.step);
        if (append){
          if (url){ URL.revokeObjectURL(url); url = ""; }
          setImpNotice("此卡片由更高版本潮轴生成，当前版本暂不兼容。请升级至最新版后再导入。");
          return;
        }
        return drawCardMsg("newer");
      }
      if (m === "不是潮轴的码"){ await fallbackOcr(false); return; }
      await fallbackOcr(true); return;
    }
    if (gen !== impGen || !$("#ov").classList.contains("on")){ if (url){ URL.revokeObjectURL(url); url = ""; } return; }
    const badCtl = [...(decoded.open || []), ...(decoded.loop || [])].some(g => Array.isArray(g?.a) && g.a.some(t => typeof t === "string" && /[\r\n]/.test(t)));
    if (badCtl || !okAxis({id: "i" + Date.now(), ...decoded})){
      await fallbackOcr(true); return;
    }
    try {
      const dup = drawCardAxis(decoded);
      if (append) showAsCard(img);
      log(dup ? "已有" : "新轴", origW, origH, res.step);
    } catch {
      impAxis = null;
      await fallbackOcr(true); return;
    }
  } catch (err) {
    const em = String(err?.message || err || "").replace(/[\r\n]/g, "").slice(0, 80);
    if (url){ URL.revokeObjectURL(url); url = ""; }
    if (gen !== impGen || !$("#ov").classList.contains("on")){ log("已取消", origW, origH); return; }
    impReading = false;
    if (append){ setImpNotice("无法读取该文件，请重试"); log("打不开", origW, origH, 0, em); return; }
    impFree(); impPicsFree(); hidePic(); $("#txt").value = ""; more(""); drawImpChrome(); drawCardMsg("unreadable"); log("打不开", origW, origH, 0, em);
  } finally {
    if (bmp) bmp.close();
  }
}
async function appendOcrFiles(files, source = "选图"){
  const room = MAX_IMP_PICS - impPics.length;
  if (room <= 0){ setImpNotice("最多支持合并 4 张图片"); return; }
  const take = files.slice(0, room), dropped = files.length - take.length;
  const gen = ++impGen;
  cancelCard(); clearTimeout(impTimer); impTimer = 0; clearImpNotice(); closePop(); impAxis = null;
  for (const file of take){
    let bmp = null, url = "";
    try {
      bmp = await createImageBitmap(file);
      if (gen !== impGen || !$("#ov").classList.contains("on")) return;
      url = URL.createObjectURL(file);
      const ok = await runOcrOnImage(file, source, bmp, url, bmp.width, bmp.height, gen, {replace:false});
      url = "";
      if (!ok) return;
    } catch {
      if (url) URL.revokeObjectURL(url);
      if (gen !== impGen || !$("#ov").classList.contains("on")) return;
      setImpNotice("部分文件不是有效图片，已跳过");
    } finally {
      if (bmp) bmp.close();
    }
  }
  if (gen === impGen && dropped > 0) setImpNotice(`最多支持合并 4 张图片，已忽略多余 ${dropped} 张`);
}
async function handleIncomingImages(files, source = "选图", {replace = false} = {}){
  const list = [...(files || [])].filter(Boolean);
  if (!list.length) return;
  if (list.length === 1){
    await readCardFile(list[0], source, {replace, append: !replace && impPics.length > 0});
    return;
  }
  await appendOcrFiles(list, source);
}
function unpackPicked(raw){
  const u = raw instanceof ArrayBuffer ? new Uint8Array(raw) : ArrayBuffer.isView(raw) ? new Uint8Array(raw.buffer, raw.byteOffset, raw.byteLength) : null;
  if (!u || !u.length) return null;
  if (u.length < 2) throw new Error("图片数据不完整");
  const ml = new DataView(u.buffer, u.byteOffset, u.byteLength).getUint16(0, true);
  if (u.length < 2 + ml) throw new Error("图片类型数据不完整");
  const mime = new TextDecoder().decode(u.subarray(2, 2 + ml)) || "application/octet-stream";
  return new Blob([u.subarray(2 + ml)], {type: mime});
}
function unpackMultiPicked(raw){
  const u = raw instanceof ArrayBuffer ? new Uint8Array(raw) : ArrayBuffer.isView(raw) ? new Uint8Array(raw.buffer, raw.byteOffset, raw.byteLength) : null;
  if (!u || !u.length) return [];
  if (u.length < 4) throw new Error("多图数据不完整");
  const dv = new DataView(u.buffer, u.byteOffset, u.byteLength);
  const count = dv.getUint32(0, true);
  const out = [];
  let off = 4;
  for (let i = 0; i < count; i++){
    if (off + 4 > u.length) throw new Error("多图长度字段越界");
    const len = dv.getUint32(off, true); off += 4;
    if (off + len > u.length) throw new Error("多图条目数据截断");
    const blob = unpackPicked(u.subarray(off, off + len));
    if (blob) out.push(blob);
    off += len;
  }
  return out;
}
async function copyImpImage(triggerBtn = null){
  if (impBusy || !impPics.length || !$("#ov").classList.contains("on")) return;
  const gen = impGen, isMulti = impPics.length > 1;
  setImpBusy(true);
  const bmps = [];
  try {
    for (const p of impPics) bmps.push(await createImageBitmap(p.blob));
    if (gen !== impGen || !$("#ov").classList.contains("on")) return;
    const GAP = 16;
    let cw = 0, ch = 0, placements = [];
    if (bmps.length === 1){
      const b = bmps[0];
      const sc = Math.min(1, PIC_MAX_DIM / Math.max(b.width, b.height), Math.sqrt(OCR_MAX_PX / Math.max(1, b.width * b.height)));
      cw = Math.max(1, Math.floor(b.width * sc)); ch = Math.max(1, Math.floor(b.height * sc));
      placements = [{b, x:0, y:0, w:cw, h:ch}];
    } else {
      const avgRatio = bmps.reduce((s, b) => s + b.width / Math.max(1, b.height), 0) / bmps.length;
      const horizontal = avgRatio < 1;
      if (horizontal){
        const baseH = Math.max(...bmps.map(b => b.height));
        const items = bmps.map(b => ({b, w:Math.max(1, Math.round(b.width * (baseH / b.height))), h:baseH}));
        const rawW = items.reduce((s, it) => s + it.w, 0) + GAP * (items.length - 1);
        const sc = Math.min(1, 8192 / Math.max(rawW, baseH), Math.sqrt(OCR_MAX_PX / Math.max(1, rawW * baseH)));
        const g = Math.max(1, Math.round(GAP * sc));
        ch = Math.max(1, Math.floor(baseH * sc));
        let x = 0;
        for (const it of items){
          const w = Math.max(1, Math.floor(it.w * sc));
          placements.push({b:it.b, x, y:0, w, h:ch});
          x += w + g;
        }
        cw = Math.max(1, x - g);
      } else {
        const baseW = Math.max(...bmps.map(b => b.width));
        const items = bmps.map(b => ({b, w:baseW, h:Math.max(1, Math.round(b.height * (baseW / b.width)))}));
        const rawH = items.reduce((s, it) => s + it.h, 0) + GAP * (items.length - 1);
        const sc = Math.min(1, 8192 / Math.max(baseW, rawH), Math.sqrt(OCR_MAX_PX / Math.max(1, baseW * rawH)));
        const g = Math.max(1, Math.round(GAP * sc));
        cw = Math.max(1, Math.floor(baseW * sc));
        let y = 0;
        for (const it of items){
          const h = Math.max(1, Math.floor(it.h * sc));
          placements.push({b:it.b, x:0, y, w:cw, h});
          y += h + g;
        }
        ch = Math.max(1, y - g);
      }
    }
    const cv = document.createElement("canvas"); cv.width = cw; cv.height = ch;
    const ctx = cv.getContext("2d", {willReadFrequently:true});
    ctx.fillStyle = "#17181A"; ctx.fillRect(0, 0, cw, ch);
    for (const pl of placements) ctx.drawImage(pl.b, pl.x, pl.y, pl.w, pl.h);
    const rgba = ctx.getImageData(0, 0, cw, ch).data;
    cv.width = cv.height = 0;
    const buf = new Uint8Array(8 + rgba.length), dv = new DataView(buf.buffer);
    dv.setUint32(0, cw, true); dv.setUint32(4, ch, true); buf.set(rgba, 8);
    await invoke("copy_image_clipboard", buf);
    if (gen !== impGen || !$("#ov").classList.contains("on")) return;
    const msg = isMulti ? "已复制拼图" : "已复制原图";
    setImpNotice(msg, 2400);
    if (triggerBtn && triggerBtn.isConnected) flash(triggerBtn, msg);
  } catch (err){
    if (gen !== impGen || !$("#ov").classList.contains("on")) return;
    setImpNotice("复制图片失败：" + String(err?.message || err || "剪贴板忙"), 3000);
  } finally {
    for (const b of bmps) b.close();
    setImpBusy(false);
  }
}
async function triggerSnip({replace = false} = {}){
  if (impBusy || !$("#ov").classList.contains("on")) return;
  if (!replace && impPics.length >= MAX_IMP_PICS){ setImpNotice("最多支持合并 4 张图片"); return; }
  setImpBusy(true);
  try {
    const raw = await invoke("snip_screen");
    if (!$("#ov").classList.contains("on")) return;
    const blob = unpackPicked(raw);
    if (blob) await handleIncomingImages([blob], "框选屏幕", {replace});
  } catch (err){
    if (!$("#ov").classList.contains("on")) return;
    const why = String(err?.message || err || "框选截屏失败").replace(/[\r\n]/g, "").slice(0, 120);
    logImport(`框选屏幕 | 未知 | 0B | 0×0 | 出错 | - | 0ms | ${why}`);
    if (impPics.length) setImpNotice("框选截屏失败：" + why, 3000);
    else drawCardMsg("error", {why, w:0, h:0, mime:"未知"});
  } finally {
    setImpBusy(false);
  }
}
async function triggerPick(){
  if (impBusy || !$("#ov").classList.contains("on")) return;
  const remain = impPics.length > 0 ? MAX_IMP_PICS - impPics.length : MAX_IMP_PICS;
  if (remain <= 0){ setImpNotice("最多支持合并 4 张图片"); return; }
  setImpBusy(true);
  try {
    const raw = await invoke("pick_cards", {maxCount: remain});
    if (!$("#ov").classList.contains("on")) return;
    const blobs = unpackMultiPicked(raw);
    if (blobs.length) await handleIncomingImages(blobs, "选图", {replace:false});
  } catch (err){
    if (!$("#ov").classList.contains("on")) return;
    const why = String(err?.message || err || "无法打开选择图片窗口").replace(/[\r\n]/g, "").slice(0, 120);
    logImport(`选图 | 未知 | 0B | 0×0 | 出错 | - | 0ms | ${why}`);
    if (impPics.length) setImpNotice("选择图片失败：" + why, 3000);
    else drawCardMsg("error", {why, w:0, h:0, mime:"未知"});
  } finally {
    setImpBusy(false);
  }
}
function removeImpPic(idx){
  if (idx < 0 || idx >= impPics.length) return;
  const [gone] = impPics.splice(idx, 1);
  if (gone?.url) URL.revokeObjectURL(gone.url);
  if (!impPics.length){
    impOcrMode = ""; impOcrErr = "";
    if (!impTxtDirty) $("#txt").value = "";
    drawImpChrome(); more(""); parse();
    return;
  }
  if (!impTxtDirty && impOcrMode !== "no_lang"){
    const merged = impPics.map(p => p.ocrText).filter(Boolean).join("\n");
    $("#txt").value = merged;
    impOcrMode = merged ? "ok" : "empty";
  }
  drawImpChrome(); parse();
}
$("#ocrRef").onclick = e => {
  const rm = e.target.closest("[data-rm]");
  if (rm){ e.stopPropagation(); return removeImpPic(+rm.dataset.rm); }
  const act = e.target.closest("[data-ocr-act]");
  if (act){
    const k = act.dataset.ocrAct;
    if (k === "view") return openPicView(+act.dataset.i || 0);
    if (k === "resnip") return triggerSnip({replace:true});
    if (k === "copy") return copyImpImage(act);
    if (k === "add") return triggerPick();
    return;
  }
  const th = e.target.closest("[data-view]");
  if (th) openPicView(+th.dataset.view || 0);
};
$("#picView").onclick = e => { if (e.target === $("#picView") || e.target.closest("#xPicView")) closePicView(); };
$("#st").onclick = e => { const b = e.target.closest("[data-q]"); if (b){ qMode = b.dataset.q; drawRes(); } };
$("#res").onclick = e => {
  const oa = e.target.closest("[data-ocr-act]");
  if (oa){
    const k = oa.dataset.ocrAct;
    if (k === "l2img") return askAI(true);
    if (k === "copy") return copyImpImage(oa);
    if (k === "resnip") return triggerSnip({replace:true});
    return;
  }
  const m = e.target.closest("[data-m]"); if (m) return m.dataset.m === "ai" ? askAI(false) : more(m.dataset.m);
  const qi = e.target.closest("[data-qi]"), oth = e.target.closest("[data-oth]");
  if (qi){ const it = lastAsks[+qi.dataset.qi]; if (it){ namePicks.set(it.who, qi.dataset.c); drawRes(); } return; }
  if (oth){ const it = lastAsks[+oth.dataset.oth]; if (it) picker(oth, null, c => { namePicks.set(it.who, c); drawRes(); }); return; }
  const b = e.target.closest("[data-b]"), w = e.target.closest("[data-w]");
  if (b){ const [s, i, j] = b.dataset.b.split(","), a = R[s][i].a; menu(b, [...["A","Z","E","强E","R","Q","F"].map(k => [tok(k), () => { a[j] = k; drawRes(); }]), 0, ["保留原文", () => { a[j] = a[j].bad.slice(0, 6); drawRes(); }], ["移除此项", () => { a.splice(j, 1); drawRes(); }]]); }
  if (w){ const [s, i] = w.dataset.w.split(","), who = R[s][i].who; picker(w, null, c => { namePicks.set(who, c); drawRes(); }); }
};
$("#txt").oninput = () => {
  if (impPics.length > 0){
    impTxtDirty = true;
    if (impOcrMode === "empty" || impOcrMode === "error") impOcrMode = $("#txt").value.trim() ? "ok" : "empty";
    parse();
    return;
  }
  cancelCard(); impGen++; impFree(); impAxis = null; parse();
};
$("#snip").onclick = e => { e.currentTarget.blur(); triggerSnip({replace:false}); };
/* 管理员提权下 WebView2 的 <input type="file"> 静默无反应，统一走后台原生 IFileOpenDialog 多选 */
$("#pick").onclick = e => { e.currentTarget.blur(); triggerPick(); };
addEventListener("paste", e => {
  if (!$("#ov").classList.contains("on") || e.target?.closest?.("#pop")) return;
  const cd = e.clipboardData;
  const plain = cd?.getData("text/plain") || "";
  const imgItems = [...(cd?.items || [])].filter(i => i.type.startsWith("image/")).map(i => i.getAsFile()).filter(Boolean);
  const imgFiles = imgItems.length ? imgItems : [...(cd?.files || [])].filter(f => f.type.startsWith("image/"));
  if (plain.trim()){
    if ($("#pic").classList.contains("on") || e.target !== $("#txt")){
      e.preventDefault(); cancelCard(); impGen++; impFree(); impPicsFree(); impAxis = null; hidePic(); more(""); drawImpChrome(); $("#txt").value = plain; $("#txt").focus(); parse();
    }
    return;
  }
  if (imgFiles.length){ e.preventDefault(); handleIncomingImages(imgFiles, "粘贴"); return; }
  const types = [...(cd?.types || [])].map(s => String(s).replace(/[\r\n]/g, "")).join(",");
  e.preventDefault();
  const gen = impGen;
  const showNothing = extra => {
    logImport(`粘贴 | 无可用内容 | 格式=${types || "无"}${extra ? ` | ${extra}` : ""}`);
    if (!$("#pic").classList.contains("on") && !impPics.length && !$("#txt").value.trim() && !impReading){
      lastAsks = [];
      $("#res").classList.remove("wide-nick");
      $("#res").innerHTML = `<div class="no">${NOTHING_HTML}</div>`;
      $("#st").textContent = ""; $("#okImp").textContent = "存入轴库"; $("#okImp").disabled = true;
    }
  };
  invoke("read_clipboard_image").then(raw => {
    if (gen !== impGen || !$("#ov").classList.contains("on")) return;
    const blob = unpackPicked(raw);
    if (blob) return handleIncomingImages([blob], "粘贴");
    showNothing("");
  }).catch(err => {
    if (gen !== impGen || !$("#ov").classList.contains("on")) return;
    showNothing("兜底失败=" + String(err?.message || err || "未知").replace(/[\r\n]/g, "").slice(0, 80));
  });
});
addEventListener("dragover", e => { e.preventDefault(); });
addEventListener("drop", e => {
  if (e.dataTransfer?.files.length) e.preventDefault();
  if (!$("#ov").classList.contains("on")) return;
  const files = [...(e.dataTransfer?.files || [])];
  if (files.length) handleIncomingImages(files, "拖入");
});
$("#clr").onclick = () => { cancelCard(); impGen++; impFree(); impPicsFree(); impAxis = null; hidePic(); $("#txt").value = ""; more(""); drawImpChrome(); parse(); $("#txt").focus(); };
$("#xImp").onclick = $("#noImp").onclick = closeImp;
$("#okImp").onclick = () => {
  if (impAxis){
    const dup = findSameAxis(impAxis);
    if (dup){ closeImp(); open(dup); return; }
    markUserEdit();
    const mate = AXES.find(x => teamKey(x.team) === teamKey(impAxis.team)), hasDef = AXES.some(x => squad(x.team) === squad(impAxis.team) && x.def);
    const a = {id:"i" + Date.now(), name:impAxis.name, sec:impAxis.sec, src:"导入", team:[...impAxis.team], def:!hasDef, open:clone(impAxis.open), loop:clone(impAxis.loop)};
    a.origin = body(a); a.saved = body(a); AXES.splice(mate ? AXES.indexOf(mate) + 1 : 0, 0, a); normalizeDefs(AXES); closeImp(); open(a); flush(); return;
  }
  markUserEdit();
  const f = g => ({c:resolvedChar(g), a:g.a.map(showT), x:g.x, n:g.n}), team = [...new Set([...R.open, ...R.loop].map(resolvedChar))];
  const mate = AXES.find(a => teamKey(a.team) === teamKey(team)), hasDef = AXES.some(x => squad(x.team) === squad(team) && x.def), a = {id:"i" + Date.now(), name:"新导入轴", sec:25, src:"导入", team:mate ? [...mate.team] : team, def:!hasDef, open:R.open.map(f), loop:R.loop.map(f)}; a.origin = body(a); a.saved = body(a); AXES.splice(mate ? AXES.indexOf(mate) + 1 : 0, 0, a); normalizeDefs(AXES); closeImp(); open(a); flush(); $("#nm").focus(); $("#nm").select();
};

/* ---------- 导出卡片：左边就是成图，右边版式、备注、署名 ---------- */
let exGen = 0, exPic = null, exUrl = "", exSaving = false, exByTimer = 0;
const exFree = () => { if (exUrl){ URL.revokeObjectURL(exUrl); exUrl = ""; } };
const exBtns = () => { $("#exSave").disabled = !exPic || exSaving; $("#exCopy").disabled = !exPic; };
function drawExpUI(){
  $$("#exMode button").forEach(b => b.setAttribute("aria-pressed", (b.dataset.w === "1") === card.wide));
  $("#exNote").setAttribute("aria-checked", card.note);
  if (document.activeElement !== $("#exBy")) $("#exBy").value = card.by;
  $("#exSay").textContent = card.wide ? "16:9 一屏排布，适于视频剪辑与演示。整条轴已编码至右上角二维码，截图亦可导入。" : "适配社区发帖与群聊分享。整条轴已编码至右下角二维码，存图即可一键导入。";
}
async function renderExp(){
  const g = ++exGen, shot = $("#exShot"), st = $("#exSt");
  exPic = null; exBtns();
  try {
    const p = await cardImage(cur, card);
    if (g !== exGen || !$("#exOv").classList.contains("on")) return;
    if (!p){ exFree(); shot.innerHTML = `<div class="no">当前轴较长，超出横版一屏容量。建议改用竖版或隐藏备注。</div>`; st.classList.remove("err"); st.textContent = ""; exBtns(); return; }
    const url = URL.createObjectURL(p.blob), maxW = Math.min(640, Math.max(200, shot.clientWidth - 40)), maxH = card.wide ? Math.min(440, Math.max(160, shot.clientHeight - 40)) : 1e9, k = Math.min(maxW / p.w, maxH / p.h);
    const img = document.createElement("img"); img.alt = "卡片"; img.src = url; img.style.width = Math.round(p.w * k) + "px"; img.style.height = Math.round(p.h * k) + "px";
    await img.decode();
    if (g !== exGen || !$("#exOv").classList.contains("on")){ URL.revokeObjectURL(url); return; }
    exFree(); exUrl = url; exPic = p; shot.replaceChildren(img); st.classList.remove("err"); st.textContent = `${p.w} × ${p.h}`; exBtns();
  } catch (e){
    if (g !== exGen || !$("#exOv").classList.contains("on")) return;
    exFree();
    const msg = /轴太长|放不下/.test(e?.message || "") ? "内容超出单码容量，请精简备注后再试。" : String(e?.message || e);
    shot.innerHTML = `<div class="no">${esc(msg)}</div>`; st.classList.remove("err"); st.textContent = ""; exBtns();
  }
}
function openExp(){ closePop(); modalLock("exOv"); $("#exOv").classList.add("on"); $("#exShot").innerHTML = ""; $("#exSt").classList.remove("err"); $("#exSt").textContent = ""; drawExpUI(); $("#exBy").value = card.by; renderExp(); }
function closeExp(){ if (exByTimer){ clearTimeout(exByTimer); exByTimer = 0; store("card", card); } exGen++; exPic = null; exFree(); $("#exShot").innerHTML = ""; $("#exOv").classList.remove("on"); modalLock(null); }
$("#exp").onclick = e => { e.currentTarget.blur(); openExp(); };
$("#xExp").onclick = closeExp;
$("#exMode").onclick = e => { const b = e.target.closest("button"); if (!b) return; const w = b.dataset.w === "1"; if (card.wide === w) return; markUserEdit(); card = {...card, wide:w}; store("card", card); drawExpUI(); renderExp(); };
$("#exNote").onclick = e => { e.currentTarget.blur(); markUserEdit(); card = {...card, note:!card.note}; store("card", card); drawExpUI(); renderExp(); };
$("#exBy").oninput = e => { markUserEdit(); card = {...card, by:[...e.target.value].slice(0, 20).join("")}; exGen++; exPic = null; exBtns(); clearTimeout(exByTimer); exByTimer = setTimeout(() => { exByTimer = 0; store("card", card); renderExp(); }, 250); };
$("#exCopy").onclick = async e => { if (!exPic) return; const b = e.currentTarget; b.blur(); try { await navigator.clipboard.write([new ClipboardItem({"image/png": exPic.blob})]); flash(b, "已复制"); } catch { flash(b, "复制失败"); } };
$("#exSave").onclick = async e => {
  if (!exPic || exSaving) return; const b = e.currentTarget, pic = exPic; b.blur(); exSaving = true; exBtns();
  try {
    const teamS = cur.team.map(c => CH[c]?.s || "").join(""), axNm = [...(cur.name || "未命名")].slice(0, 40).join("");
    const fn = new TextEncoder().encode(`潮轴 ${teamS} ${axNm}.png`), png = new Uint8Array(await pic.blob.arrayBuffer());
    const buf = new Uint8Array(2 + fn.length + png.length); new DataView(buf.buffer).setUint16(0, fn.length, true); buf.set(fn, 2); buf.set(png, 2 + fn.length);
    const saved = await invoke("save_card", buf);
    if (saved){ flash(b, "已保存"); if (exPic && $("#exSt").classList.contains("err")){ $("#exSt").classList.remove("err"); $("#exSt").textContent = `${exPic.w} × ${exPic.h}`; } }
  } catch (err){ $("#exSt").classList.add("err"); $("#exSt").textContent = "保存失败：" + err; }
  finally { exSaving = false; exBtns(); }
};

addEventListener("resize", () => { pvStrip.onlayout(); layCv(); fitImpPic(); });
addEventListener("contextmenu", e => { if (!e.target.matches("input,textarea")) e.preventDefault(); });

/* ---------- 窗口与后台 ---------- */
const win = window.__TAURI__.window.getCurrentWindow(), bye = async () => { if (!appConfigCleared){ if (exByTimer){ clearTimeout(exByTimer); exByTimer = 0; await store("card", card); } await flush(); await store("view", view); } invoke("quit"); };
$("#wMin").onclick = () => win.minimize(); $("#wMax").onclick = () => win.toggleMaximize(); $("#wX").onclick = bye; $("#brand").title = "潮轴 " + boot.rev;
$(".top").addEventListener("mousedown", e => { if (e.button || e.target.closest("button")) return; e.detail === 2 ? win.toggleMaximize() : win.startDragging(); });
const seen = now => { const was = env; env = now; if (was.area.w !== env.area.w || was.area.h !== env.area.h) cvScene.set(units(env.area)), layCv(), pvStrip.onlayout(); drawLive(); if (was.found !== env.found || was.missing_heartbeat !== env.missing_heartbeat){ if (env.found) clearConfirm(); drawPlg(); } };
await Promise.all([listen("closing", bye), listen("env", e => seen(e.payload)), listen("failed", e => { failed = e.payload; if (!rebinding) drawKb(); }),
  listen("team", e => { if (!same(team, e.payload) && (boot.doc.pick || wrote.pick)) store("pick", null); team = e.payload; drawSeen(); }),
  listen("update-progress", e => {
    const p = e.payload; if (!p || !dlTarget || p.target !== dlTarget) return;
    dlDone = Number(p.downloaded) || 0; dlTotal = Number(p.total) || 0; dlPct = Number(p.percent) || (dlTotal > 0 ? Math.min(100, Math.floor(dlDone * 100 / dlTotal)) : 0);
    drawPlg();
  }),
  listen("put", e => { const p = e.payload; if (p.from === "main") return;
    if (p.key === "view"){ view = normView(p.value); wrote.view = JSON.stringify(view); clearOvResetConfirm(); if (cvScene.o.hud !== view.hud) cvScene.set({hud:view.hud}); drawView(); }
    if (p.key === "pick"){ wrote.pick = JSON.stringify(p.value); }
    if (p.key === "cur"){ wrote.cur = JSON.stringify(p.value); const a = AXES.find(x => x.id === p.value); if (a && a !== cur){ closePop(); open(a); if ($("#vOv").classList.contains("on")) openView(); if ($("#exOv").classList.contains("on")) renderExp(); } } })]);     /* 认队换了轴：跟过去，不进撤销记录 */

bindFt(); drawKb(); drawSeen(); drawStandby(); more(); open(cur, 0); drawPlugChrome(); drawView(); pvStrip.onlayout(); layCv();
if (mig.changed || defFixed){ await flush(); if (mig.changed) await store("builtinVer", mig.ver); }
await store("binds", binds); seen((await invoke("load")).env); invoke("ready");
await Promise.all([loadUpdateInfo(), scanPlugin()]);
if (updCfg.auto_check) updBootTimer = setTimeout(() => { updBootTimer = 0; if (updCfg.auto_check) runUpdateCheck({silent:true}); }, 3000);
