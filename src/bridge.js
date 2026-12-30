/* 两个窗口共用：和后台通信、默认设置、存档检查、快捷键写法 */
const {invoke} = window.__TAURI__.core, {listen} = window.__TAURI__.event;
const VIEW = {pos:{dock:"keys"},lines:"auto", note:false, size:1, scrim:.6, hud:"key"};
const normHud = h => h === "pad" ? "pad" : "key";
const normView = v => { const o = {...VIEW, ...v}; o.hud = normHud(o.hud); return o; };
const BINDS = {show:"End", cycle:"Delete", next:"F9", prev:"Ctrl+F9", edit:"F10"};
const FALLBACK_BINDS = ["End", "F9", "F10", "F11", "F8", "Ctrl+F9", "Ctrl+F10", "Ctrl+F11", "Ctrl+F8"];
const normBinds = raw => {
  const src = raw && typeof raw === "object" ? raw : {}, out = {}, used = new Set();
  for (const k of Object.keys(BINDS)){
    const v = typeof src[k] === "string" && src[k].trim();
    if (v && !used.has(v)){ out[k] = v; used.add(v); }
  }
  for (const k of Object.keys(BINDS)){
    if (out[k]) continue;
    const pick = [BINDS[k], ...FALLBACK_BINDS].find(c => !used.has(c)) || BINDS[k];
    out[k] = pick; used.add(pick);
  }
  return out;
};

/* 画面像素换成 1080p 单位：按宽高里更紧的一边等比缩放，超宽屏和 16:10 都不变形 */
const unit = a => Math.min(a.w / 1920, a.h / 1080) || 1;
const units = a => ({w:a.w / unit(a) || 1920, h:a.h / unit(a) || 1080});

/* 存档里只收得下的轴：一到三个不同的已知角色，每段都属于这一队 */
const okSeg = (g, team) => g && team.includes(g.c) && Array.isArray(g.a) && g.a.every(t => typeof t === "string");
const okAxis = a => a && a.id && typeof a.name === "string" && Array.isArray(a.team) && a.team.length >= 1 && a.team.length <= 3 && new Set(a.team).size === a.team.length && a.team.every(c => typeof c === "string" && Object.hasOwn(CH, c)) && [a.open, a.loop].every(l => Array.isArray(l) && l.every(g => okSeg(g, a.team))) && a.open.length + a.loop.length > 0;
const readAxes = list => Array.isArray(list) ? list.filter(okAxis) : [];

/* 按键事件写成 Ctrl+F9 这样；bare = 忽略 Shift（按住闪避时也算） */
const combo = (e, bare) => { const m = e.code.match(/^(?:Key([A-Z])|Digit(\d))$/), k = m ? m[1] || m[2] : e.key; return (e.ctrlKey ? "Ctrl+" : "") + (e.altKey ? "Alt+" : "") + (e.shiftKey && !bare ? "Shift+" : "") + k; };
