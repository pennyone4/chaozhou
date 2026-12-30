/* 悬浮窗。平时窗口只有提词条那么大，鼠标穿透；调整位置时才铺满游戏画面。
   游戏里装着插件时（env.plug）自己的窗口不露面，提词条转成图片交给插件画进画面（见下面“插件模式”）。
   样子以 _collab/golden/m0-ui-v3/overlay.html 为准 */
const boot = await invoke("load"), wait = ms => new Promise(r => setTimeout(r, ms));
let axes = syncBuiltinAxes(readAxes(boot.doc.axes), boot.doc.builtinVer).axes, curId = boot.doc.cur, view = normView(boot.doc.view), env = boot.env;
normalizeDefs(axes);
let auto = {team:true, follow:true, ...boot.doc.auto}, fieldSlot = boot.field ?? null;
const pick = () => axes.find(a => a.id === curId) || axes[0];
let seen = boot.team, was = null, team = null;          /* seen = 游戏里认到的，按号位排，没认出的是 null；was = 上一次认全的；team = 现在按哪三个人算 */
let manual = boot.doc.pick;
if (seen) team = guessTeam(axes, seen, null, curId);
if (seen?.every(Boolean)) was = seen;
const order = a => orderFor(a, team);
const matchTeam = a => !!(team && a && squad(a.team) === squad(team));

const scene = new Scene(document.body, {bg:"none", hud:view.hud, ...units(env.area)}), stage = scene.el; stage.classList.add("gone");
const hint = document.createElement("div"); hint.id = "hint"; stage.appendChild(hint);
const strip = new Strip(stage, {axis:pick(), n:0, order:order(pick()), lines:view.lines, size:view.size, scrim:view.scrim, note:view.note});

/* 调整位置时还用自己的窗口，其余时候交给插件；ADR-020 游戏里未连插件也不显外置窗 */
const direct = () => env.plug && !env.editing;
const noOverlay = () => env.found && !env.plug && !env.editing;
/* 按哪个画面摆位置：插件画的时候按它报的画面大小 */
const picture = () => direct() && env.back[0] ? {w:env.back[0], h:env.back[1]} : env.area;
function fit(){ const u = units(picture()); if (u.w !== scene.o.w || u.h !== scene.o.h) scene.set(u); }

/* ---------- 摆位置 ----------
   提词条四周留出底衬渐隐和换段动画要用的边。先藏、再挪窗口、再露出来，看不到半路的样子 */
const PADX = 132, PADY = 42;
let box = "", busy = false, again = false;
function target(){
  const a = env.area, u = unit(a), r = strip.rect, k = strip.o.size;
  if (env.editing) return {x:0, y:0, w:a.w, h:a.h};
  const x = Math.max(0, Math.floor((r.x - PADX*k)*u)), y = Math.max(0, Math.floor((r.y - PADY*k)*u));
  return {x, y, w:Math.min(a.w, Math.ceil((r.x + r.w + PADX*k)*u)) - x, h:Math.min(a.h, Math.ceil((r.y + r.h + PADY*k)*u)) - y};
}
function settle(t){ const s = stage.style, d = devicePixelRatio; s.transform = `scale(${unit(env.area)/d})`; s.left = -t.x/d + "px"; s.top = -t.y/d + "px"; }
async function seat(){
  const hits = placeStrip(scene, strip, view.pos), r = strip.rect;
  hint.innerHTML = (hits.length ? `<b>与 ${hits.join("、")} 重叠</b>` : view.pos.dock === HOME ? "默认位置" : view.pos.dock ? DOCKS[view.pos.dock].n : "自由位置") + ` · ${Math.round(strip.o.size*100)}%　拖拽定位 · 滚轮缩放 · Enter 确认`;
  hint.style.left = Math.max(12, r.x - 18) + "px"; hint.style.top = (r.y > 60 ? r.y - 36 : r.y + r.h + 24) + "px";
  if (direct()) return kick();
  if (noOverlay()){ box = ""; await invoke("place", {area:null}); return; }
  if (!env.live || !env.area.w || (!env.shown && !box)) return;
  if (busy){ again = true; return; }
  busy = true;
  do {
    again = false; const t = target(), key = JSON.stringify([env.area, t]);
    if (key === box) continue;
    stage.classList.add("moving"); await wait(34); if (!env.live || direct() || noOverlay()) break;
    await invoke("place", {area:{x:env.area.x + t.x, y:env.area.y + t.y, w:t.w, h:t.h}});
    for (let i = 0; i < 20 && Math.abs(innerWidth*devicePixelRatio - t.w) > 2; i++) await wait(16);
    settle(t); box = key; await wait(34); if (!again) stage.classList.remove("moving");
  } while (env.live && !direct() && !noOverlay() && (again || JSON.stringify([env.area, target()]) !== box));
  stage.classList.remove("moving"); busy = false;
  if (direct()){ box = ""; await invoke("place", {area:null}); kick(); }      /* 挪到一半插件接上了 */
  else if (noOverlay()){ box = ""; await invoke("place", {area:null}); }     /* 挪到一半插件断开了 */
}
strip.onlayout = seat;
addEventListener("resize", () => { if (box && !busy) settle(target()); });

/* ---------- 插件模式 ----------
   内容、位置、大小、深浅、提示语变了才重发，静止时不发；切轴和提示语只出一张图连同动画表交给插件逐帧画；显示隐藏只改不透明度 */
let cssText = "", dirty = false, pumping = false, sent = "", faded = -1, lastMist = null, lastMistFrom = null, lastAnimAt = 0, pendingSnap = null;
const frameKey = () => [picture().w, picture().h, view.scrim, strip.el.outerHTML.replace(/ off\b/, "")].join();
function kick(){
  dirty = true;
  if (direct() && strip.rect){
    const key = frameKey();
    if (key !== sent && pendingSnap?.key !== key) pendingSnap = {key, snap: captureMotion(strip.el)};
    pump();
  }
}      /* 还没摆过位置就不出图 */
function currentMist(len){
  if (lastMist?.length !== len) return null;
  if (lastMistFrom?.length === len && lastAnimAt > 0){
    const p = Math.min(1, (performance.now() - lastAnimAt) / 240);
    if (p < 1){
      const out = new Uint8Array(len);
      for (let i = 0; i < len; i++) out[i] = Math.round(lastMistFrom[i] + (lastMist[i] - lastMistFrom[i]) * p);
      return out;
    }
  }
  return lastMist;
}
/* 发一张图。起点快照必须在第一个 await 之前取好，连按时才接得上 */
async function paint(key, opacity){
  let motion = null;
  if (pendingSnap?.key === key){ motion = pendingSnap.snap; pendingSnap = null; }
  if (!motion) motion = captureMotion(strip.el);
  cssText ||= [...[...document.styleSheets].find(s => s.href?.endsWith("/core.css")).cssRules].map(r => r.cssText).join("\n");
  const u = unit(picture()), k = u * strip.o.size;
  const img = await stripImage(strip.el, cssText, k, {soft: view.scrim > 0, motion});
  if (frameKey() !== key || img.mw * img.mh !== img.mist.length) return false;
  if (img.move?.count > 0){
    const fromMist = currentMist(img.mist.length) || img.mist;
    img.mist2 = fromMist;
    lastMistFrom = fromMist; lastMist = img.mist; lastAnimAt = performance.now();
  } else {
    lastMistFrom = null; lastMist = img.mist; lastAnimAt = 0;
  }
  if (direct() && strip.rect) await invoke("plug_strip", stripOrder(img, {x: strip.rect.x * u, y: strip.rect.y * u}, dimOf(view.scrim), opacity));
  return true;
}
async function pump(){
  if (pumping) return;
  pumping = true;
  try {
    let errs = 0;
    while (direct()){
      dirty = false; const began = performance.now();
      try {
        const fading = stage.getAnimations().length + strip.el.getAnimations().length > 0;
        const opacity = +(getComputedStyle(stage).opacity * getComputedStyle(strip.el).opacity).toFixed(3);
        const key = frameKey();
        if (opacity > 0 && key !== sent){
          if (await paint(key, opacity)) sent = key;
          else { sent = ""; dirty = true; }
        }
        else if (opacity !== faded) await invoke("plug_fade", {opacity});
        else if (!fading && !dirty) break;
        faded = opacity;
        errs = 0;
      } catch (err){
        sent = ""; errs++;
        console.warn("plug frame failed", err);
        if (errs >= 3) break;
        dirty = true;
      }
      await wait(Math.max(0, 15 - (performance.now() - began))); await new Promise(requestAnimationFrame);      /* 仅用于整条淡入淡出，切轴只发一张图 */
    }
  } finally { pumping = false; }
}
new MutationObserver(kick).observe(strip.el, {subtree:true, childList:true, attributes:true, characterData:true});
new MutationObserver(kick).observe(stage, {attributes:true, attributeFilter:["class"]});

/* ---------- 开关、换轴、换段 ---------- */
const title = a => `${a.team.map(c => CH[c].s).join("")}　${esc(a.name)}`;
/* 队伍没有轴时：提示 5 秒后收起（lost），直到队伍变了或用户换了轴。调整位置时照样露出来 */
let hinting = false, lost = false, fading = 0;
function calm(){ clearTimeout(fading); if (hinting) strip.unsay(); hinting = lost = false; strip.el.classList.remove("off"); }
/* 只有认到了这队、当前轴正是这队、且没在显示没认出/没有轴时才跟轴 */
const canFollow = a => !isSolo(a) && auto.team && auto.follow && !hinting && !lost && matchTeam(a);
const charOfSlot = (a, slot) => slot >= 1 && slot <= a.team.length && matchTeam(a) ? orderFor(a, team)[slot - 1] : null;
const chosen = a => manual?.id === a.id && JSON.stringify(manual.team) === JSON.stringify(seen);
const mismatch = a => auto.team && seen && !matchTeam(a) && !chosen(a);
function noAxis(){
  clearTimeout(fading);
  const miss = seen.flatMap((c, i) => c ? [] : [i + 1]).join("、");
  strip.say(miss ? `${miss} 号位未识别<small>请在工作台手动选轴</small>` : "当前配队暂无轴<small>可在工作台新建或导入</small>");
  hinting = true;
  fading = setTimeout(() => { lost = true; show(); }, 5000);
}
function start(msg){
  calm(); strip.unsay(); show();
  const a = pick();
  if (mismatch(a) && !env.editing) return noAxis();
  strip.set({axis:a, n:0, order:order(a), refresh:1}, true);
  strip.begin(canFollow(a) ? charOfSlot(a, fieldSlot) : null);
  strip.say(msg || title(a), 1500);
}
function show(){ stage.classList.toggle("gone", !env.shown); stage.classList.toggle("edit", env.editing); strip.el.classList.toggle("edit", env.editing); strip.el.classList.toggle("off", lost && !env.editing); }
/* 认到的队伍变了：换成这队的轴。正在用的本来就是这队的，只更新号位 */
function follow(){
  calm(); team = seen && guessTeam(axes, seen, was, curId); if (!seen){ was = null; fieldSlot = null; } else if (seen.every(Boolean)) was = seen;
  if (!seen || !auto.team || chosen(pick())) return;
  const a = team && axisFor(axes, team, curId);
  if (!a) return noAxis();
  if (a.id === curId && strip.o.axis === a){ strip.set({order:order(a)}); if (canFollow(a) && fieldSlot){ const c = charOfSlot(a, fieldSlot); if (c) strip.here(c); } return; }
  if (a.id !== curId){ curId = a.id; invoke("put", {key:"cur", value:curId}); }
  start();
}
let hiding = 0;
async function change(now){
  const was = env, before = direct(); env = now; clearTimeout(hiding);
  if (direct() !== before){
    box = ""; sent = ""; faded = -1; pendingSnap = null; lastMistFrom = null; lastAnimAt = 0;
    if (direct()){ stage.classList.remove("moving"); invoke("place", {area:null}); }
    else {
      invoke("plug_fade", {opacity:0});
      if (noOverlay()) invoke("place", {area:null});
    }
  }
  fit();
  if (now.live && (!was.live || (now.editing !== was.editing && mismatch(pick())))) start();
  show(); await seat();
  if (!now.live && was.live && !direct()) hiding = setTimeout(() => { if (env.live) return; box = ""; invoke("place", {area:null}); }, 260);
}
const ears = [listen("env", e => change(e.payload)), listen("act", e => {
  const a = e.payload;
  if (a === "edit") return invoke("edit", {on:!env.editing});
  if (a === "cycle"){
    if (env.editing) return;
    const refTeam = auto.team ? (seen ? team : pick()?.team) : pick()?.team;
    if (!refTeam) return;
    const {list, next, nextIndex} = nextSquadAxis(axes, refTeam, curId);
    if (!list.length) return;
    if (list.length === 1){
      if (pick()?.id === list[0].id && !hinting && !lost && !mismatch(pick())) return strip.say("当前配队仅有一套轴", 1200);
      curId = list[0].id; manual = null;
      invoke("put", {key:"pick", value:null});
      invoke("put", {key:"cur", value:curId});
      return start();
    }
    curId = next.id; manual = null;
    invoke("put", {key:"pick", value:null});
    invoke("put", {key:"cur", value:curId});
    return start(`${title(next)}<small>${nextIndex + 1}/${list.length}</small>`);
  }
  if (isSolo(pick()) || (!env.editing && (hinting || mismatch(pick())))) return;
  const n = strip.o.n + (a === "next" ? 1 : -1); if (segAt(strip.o.axis, n)){ strip.unsay(); strip.flip(n); }
}), listen("put", e => {
  const {from, key, value} = e.payload; if (from === "overlay") return;
  if (key === "view"){ view = normView(value); if (scene.o.hud !== view.hud) scene.set({hud:view.hud}); strip.set({lines:view.lines, size:view.size, scrim:view.scrim, note:view.note}, true); }
  else if (key === "auto"){ auto = {team:true, follow:true, ...value}; if (!auto.team || !auto.follow) fieldSlot = null; if (!auto.team){ const wasHint = hinting; seen = team = was = manual = null; calm(); if (env.live && (wasHint || strip.o.axis !== pick())) start(); } }
  else if (key === "pick"){ manual = value; if (chosen(pick()) && (hinting || lost || strip.o.axis !== pick())) start(); }
  else if (key === "cur"){ if (value !== curId){ curId = value; if (seen) team = guessTeam(axes, seen, was, curId); calm(); show(); if (env.live) start(); } }
  else if (key === "axes"){
    axes = readAxes(value); normalizeDefs(axes);
    if (seen) team = guessTeam(axes, seen, was, curId);
    if (!axes.some(x => x.id === curId)){
      const fb = (auto.team && team && axisFor(axes, team, null)) || axes[0];
      if (fb) curId = fb.id;
    }
    const a = pick();
    if (a){
      if (env.live && !env.editing && mismatch(a)){ if (!hinting) noAxis(); return; }
      const wasBlocked = hinting || lost, swapped = strip.o.axis?.id !== a.id;
      if (wasBlocked){ calm(); show(); }
      strip.set({axis:a, n:!swapped && segAt(a, strip.o.n) ? strip.o.n : 0, order:order(a), refresh:1}, true);
      if (swapped || wasBlocked || strip.o.n === 0) strip.begin(canFollow(a) ? charOfSlot(a, fieldSlot) : null);
    }
  }
}), listen("team", e => { if (JSON.stringify(e.payload) !== JSON.stringify(seen)){ fieldSlot = null; manual = null; } seen = e.payload; follow(); }), listen("field", e => {
  const {slot, moved, dt} = e.payload || {};
  fieldSlot = slot ?? null;
  if (!env.live || !canFollow(strip.o.axis)) return;
  const c = charOfSlot(strip.o.axis, slot); if (!c) return;
  if (moved){ strip.unsay(); strip.switchTo(c, dt ?? null); }
  else strip.here(c);
}), listen("gap", e => {
  if (!env.live || !canFollow(strip.o.axis)) return;
  if (e.payload === "restart"){ strip.restart(); strip.say(title(strip.o.axis), 1500); }
  else if (e.payload === "suspect") strip.suspect();
})];

/* ---------- 调整位置 ---------- */
let saving = 0;
const keep = () => { clearTimeout(saving); saving = setTimeout(() => invoke("put", {key:"view", value:view}), 120); };
editable(scene, strip, p => { view.pos = p; keep(); seat(); }, () => unit(env.area)/devicePixelRatio);
addEventListener("wheel", e => { if (!env.editing) return; e.preventDefault(); view.size = Math.max(.8, Math.min(1.5, +(view.size + (e.deltaY < 0 ? .05 : -.05)).toFixed(2))); keep(); strip.set({size:view.size}); }, {passive:false});
addEventListener("keydown", e => { if (/^F\d+$/.test(e.key) || e.ctrlKey || e.altKey) e.preventDefault(); if (env.editing && (e.key === "Enter" || e.key === "Escape")) invoke("edit", {on:false}); });
addEventListener("contextmenu", e => e.preventDefault());

await Promise.all(ears); const loaded = await invoke("load"); fieldSlot = loaded.field ?? null; if (seen || loaded.team){ seen = loaded.team; follow(); } /* 认队可能早于这个网页打开：队伍没变也要换成这队的轴 */ const now = loaded.env; env = {...now, live:false}; change(now);
