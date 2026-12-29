// 真 ReShade 里测潮轴插件：假游戏（perf-bench 的 game12：D3D12、10 位 HDR，配置照鸣潮）加一份 ReShade 6.8.0 的副本。
// 环境变量 CZ_RESHADE 指向 ReShade 的 dxgi.dll，没设就跳过。占住屏幕约 2 分钟，不收发任何键鼠输入。先关掉潮轴和别的虚幻引擎游戏。
//   node tools/smoke/addon.mjs [截图目录]      CZ_EXE 可指定要测的潮轴，默认调试版
import { spawn, execFileSync } from "node:child_process"; import fs from "node:fs"; import os from "node:os"; import path from "node:path";
const root = path.resolve(import.meta.dirname, "../.."), out = process.argv[2], PORT = 9335, LIFE = 110, sleep = t => new Promise(r => setTimeout(r, t));
const dll = process.env.CZ_RESHADE; if (!dll){ console.log("跳过：没设环境变量 CZ_RESHADE（指向 ReShade 6.8.0 的 dxgi.dll），真 ReShade 这一项没有测"); process.exit(0); }
const win = path.join(root, "tools/smoke/win.py"), plug = path.join(root, "tools/smoke/plug.py"), pyEnv = {...process.env, PYTHONIOENCODING:"utf8"};
const py = (file, ...a) => execFileSync("python", ["-I", file, ...a], {encoding:"utf8", env:pyEnv}).trim(), info = () => JSON.parse(py(win, "info")), strip = () => JSON.parse(py(plug, "read"));
if (py(win, "others") !== "0"){ console.log("有别的虚幻引擎游戏开着，不测"); process.exit(2); }
const cargo = path.join(os.homedir(), ".cargo/bin/cargo.exe"), sh = (cmd, ...a) => execFileSync(cmd, a, {cwd:root, stdio:["ignore", "ignore", "inherit"]});
sh(cargo, "build", "-q", "--manifest-path", "_collab/reference/perf-bench/Cargo.toml", "--bin", "game12"); sh("powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "addon/build.ps1"); sh("powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "addon/build.ps1", "-Bench");
if (!process.env.CZ_EXE) sh(cargo, "build", "-q", "--manifest-path", "src-tauri/Cargo.toml");

const prodBin = fs.readFileSync(path.join(root, "addon/build/chaozhou.addon64"));
const hasBenchSym = prodBin.toString("utf16le").includes("ChaoZhouBench") || prodBin.toString("ascii").includes("ChaoZhouBench");

const dir = fs.mkdtempSync(path.join(os.tmpdir(), "chaozhou-addon-")), at = f => path.join(dir, f), shots = out || at("shots"); fs.mkdirSync(shots, {recursive:true});
fs.copyFileSync(dll, at("dxgi.dll")); fs.copyFileSync(path.join(root, "_collab/reference/perf-bench/target/debug/game12.exe"), at("game12.exe")); fs.copyFileSync(path.join(root, "addon/build/chaozhou.addon64"), at("chaozhou.addon64"));
fs.writeFileSync(at("ReShade.ini"), "[OVERLAY]\nTutorialProgress=4\nShowFPS=0\n[GENERAL]\nEffectSearchPaths=.\\none\nTextureSearchPaths=.\\none\n");
const env = {...pyEnv, CZ_DATA:at("data"), __COMPAT_LAYER:"RunAsInvoker", WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:"--remote-debugging-port=" + PORT};
let bad = 0; const ok = (name, pass, extra = "") => { if (!pass) bad++; console.log(`${pass ? "通过" : "失败"}  ${name}${extra !== "" ? "  " + extra : ""}`); };

async function page(which){
  let t; for (let i = 0; i < 80 && !t; i++){ try { t = (await (await fetch(`http://127.0.0.1:${PORT}/json`)).json()).find(x => x.url.includes(which)); } catch {} if (!t) await sleep(120); }
  if (!t) throw new Error("页面没打开 " + which);
  const ws = new WebSocket(t.webSocketDebuggerUrl); await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; });
  let id = 0; const wait = new Map(), errors = [];
  ws.onmessage = e => { const m = JSON.parse(e.data); if (m.id){ wait.get(m.id)?.(m); wait.delete(m.id); } else if (m.method === "Runtime.exceptionThrown") errors.push(m.params.exceptionDetails.exception?.description || m.params.exceptionDetails.text); else if (m.method === "Log.entryAdded" && m.params.entry.level === "error") errors.push(m.params.entry.text); };
  const send = (method, params = {}) => new Promise(r => { wait.set(++id, r); ws.send(JSON.stringify({id, method, params})); });
  await send("Runtime.enable"); await send("Log.enable");
  const ev = async s => (await send("Runtime.evaluate", {expression:s, awaitPromise:true, returnByValue:true})).result.result.value;
  return {errors, call:(cmd, args = {}) => ev(`window.__TAURI__.core.invoke(${JSON.stringify(cmd)}, ${JSON.stringify(args)}).then(r => r ?? null)`)};
}
let app, w, o;
async function start(){
  app = spawn(process.env.CZ_EXE || path.join(root, "src-tauri/target/debug/chaozhou.exe"), {env, stdio:"ignore"});
  w = await page("workbench.html"); o = await page("overlay.html"); await sleep(1500);
}
const act = async (name, then = 380) => { await w.call("act", {name}); await sleep(then); };
/* 截一张游戏画面，拿递给插件的那张图当尺子：实心白字处和只有雾处的平均亮度。字画出来了，两处差得很开。keep = 用上一把尺子（潮轴关了就读不到新的） */
const look = (name, keep = false) => { const ruler = at("ruler.bin"), file = path.join(shots, name + ".png"); if (!keep) py(plug, "ruler", ruler); py(win, "grab=" + file); return JSON.parse(py(plug, "check", file, ruler)); };

let game, code;
try {
  ok("正式构建插件不含 ChaoZhouBench 测量代码", !hasBenchSym);
  await start();
  /* 假游戏右上角贴着老板的实机队伍栏（心、漂泊者、穗穗），插件抄给潮轴认 */
  py(plug, "scene", path.join(root, "_collab/golden/m0-ui-v3/assets/scene-pad.jpg"), at("party.raw"));
  game = spawn(at("game12.exe"), [at("frames.txt"), String(LIFE), "6"], {cwd:dir, stdio:"ignore", env:{...process.env, GAME_PIC:at("party.raw")}}); const exited = new Promise(r => game.once("exit", r));
  await sleep(2500); py(win, "front=game"); await act("show", 3000); py(win, "front=game"); await sleep(500);
  const state = await w.call("load");
  ok("插件接上了：自己的窗口不露面，不截屏", state.env.plug && !info().visible, `画面 ${state.env.back?.join("x")}`);
  const crop = JSON.parse(py(plug, "party", path.join(shots, "party.png")));
  ok("插件抄来的队伍栏认得出人，轴换成这队的，全程不截屏", state.team?.join() === "xin,rover,suisui" && state.doc.cur === "b_xin_leisui" && crop.ask - crop.got <= 1 && crop.got > 0, `${state.team} 轴 ${state.doc.cur}，问 ${crop.ask} 答 ${crop.got}，${crop.size.join("x")} 格式 ${crop.kind} 色彩 ${crop.space}`);
  const on = look("on"); ok("游戏画面里看得到提词条", on.n_ink > 300 && on.ink - on.fog > 60, `字 ${on.ink} 雾 ${on.fog}`);
  await act("next", 900); const turned = look("next"), moved = strip(); ok("翻段后画面跟着变", turned.ink - turned.fog > 60, `字 ${turned.ink} 雾 ${turned.fog} 图 ${moved.image}`);
  await act("show", 900); const off = look("off"); ok("按显示隐藏后画面里没有了", off.ink - off.fog < 30, `字 ${off.ink} 雾 ${off.fog}`);

  /* 开销：显卡频率稳下来之后，隐藏、显示一段接一段，只比相邻的两段 */
  await sleep(6000);
  const span = async (ms, skip) => { const from = Date.now() + skip; await sleep(ms); return [from, Date.now()]; };
  const pairs = [];
  for (let i = 0; i < 5; i++){
    const hidden = await span(4000, 700); await act("show", 0); const shown = await span(5500, 2200); await act("show", 0); if (i) pairs.push({shown, hidden});      // 第一组显卡频率多半还没稳，不算
  }
  await act("show", 3000);
  /* 快翻：静止 2 秒，接着 2 秒里连翻 10 次（来回翻，不会停在末段） */
  const flips = [];
  for (let i = 0; i < 3; i++){
    const still = await span(2000, 0), from = Date.now(); for (let n = 0; n < 10; n++) await act(n % 4 < 2 ? "next" : "prev", 180); flips.push({still, fast:[from, Date.now()]}); await sleep(600);
  }
  const af = look("after-flips"), afs = strip();
  ok("连续快翻之后画面还在", af.ink - af.fog > 60, `字 ${af.ink} 雾 ${af.fog} n=${af.n_ink} op=${afs.opacity} img=${afs.image} cnt=${afs.move?.count} body=${afs.move?.body_top}..${afs.move?.body_bottom}`);
  /* 挪到左下角：图四周的留白伸出画面，超出的部分裁掉，其余照画 */
  const view = (await w.call("load")).doc.view || {};
  await w.call("put", {key:"view", value:{...view, pos:{dx:-3000, by:0}}}); await sleep(900); const edge = strip(), corner = look("corner");
  ok("贴着画面边：超出部分裁掉，不整块不画", edge.x < 0 && edge.y + edge.h > state.env.back[1] &&corner.ink - corner.fog > 60 && game.exitCode === null, `图 ${edge.x},${edge.y} ${edge.w}x${edge.h}，字 ${corner.ink} 雾 ${corner.fog}`);
  await w.call("put", {key:"view", value:{...view, pos:{dock:"left"}}}); await sleep(900);

  /* 潮轴关掉再开 */
  app.kill(); await sleep(1600); const dead = look("app-closed", true); ok("潮轴关掉，提词条随即消失，游戏没崩", game.exitCode === null && dead.ink - dead.fog < 30, `字 ${dead.ink} 雾 ${dead.fog}`);
  await start(); py(win, "front=game"); await act("show", 3000); py(win, "front=game"); await sleep(500);
  const again = look("app-again"); ok("潮轴再开，提词条回来", (await w.call("load")).env.plug && again.ink - again.fog > 60, `字 ${again.ink} 雾 ${again.fog}`);
  ok("网页没有报错", !w.errors.length && !o.errors.length, [...w.errors, ...o.errors].join(" / "));

  code = await Promise.race([exited, sleep((LIFE + 20) * 1000).then(() => "超时")]); await sleep(1500);
  const end = (await w.call("load")).env; ok("假游戏正常退出，潮轴还在", code === 0 && !end.plug && !end.found && app.exitCode === null, `退出码 ${code}`);

  const rows = fs.readFileSync(at("frames.txt"), "utf8").trim().split("\n").map(l => l.split(" ").map(Number));
  const within = ([a, b]) => rows.filter(r => r[0] >= a && r[0] < b), mean = r => r.reduce((s, x) => s + x[1], 0) / r.length, worst = r => Math.max(...r.map(x => x[1])), middle = a => [...a].sort((x, y) => x - y)[a.length >> 1];
  const cost = pairs.map(p => mean(within(p.shown)) - mean(within(p.hidden))), extra = middle(cost);
  ok("显示比隐藏每帧多花不超过 0.1 毫秒", extra <= .1, `每帧 ${mean(within(pairs[0].hidden)).toFixed(3)} 毫秒，相邻四组差 ${cost.map(v => v.toFixed(3)).join(" ")}，取中间 ${extra.toFixed(3)}`);
  const spikes = flips.map(f => worst(within(f.fast)) - worst(within(f.still))), spike = middle(spikes);
  ok("快翻时最慢一帧比静止多不超过 1 毫秒", spike <= 1, `静止最慢 ${flips.map(f => worst(within(f.still)).toFixed(2)).join(" ")}，快翻最慢 ${flips.map(f => worst(within(f.fast)).toFixed(2)).join(" ")}，差取中间 ${spike.toFixed(2)}`);
  const names = {0:"系统合成", 1:"叠加层直出", 2:"直出"}, modes = {}; pairs.flatMap(p => within(p.shown)).forEach(r => modes[names[r[2]] ?? r[2]] = (modes[names[r[2]] ?? r[2]] || 0) + 1);
  console.log("显示期间的出画方式：" + Object.entries(modes).map(([k, v]) => `${k} ${v} 帧`).join("，"));

  // T-P5 专项验收：用 -Bench 测量版验证慢放 3 帧位置精度（<=2px）、动画结束与重发静止图一致（<=2/255）、越界动画表不画
  const bdir = path.join(dir, "bench"); fs.mkdirSync(bdir, {recursive:true});
  fs.copyFileSync(dll, path.join(bdir, "dxgi.dll"));
  fs.copyFileSync(path.join(root, "_collab/reference/perf-bench/target/debug/game12.exe"), path.join(bdir, "game12.exe"));
  fs.copyFileSync(path.join(root, "addon/build/bench/chaozhou.addon64"), path.join(bdir, "chaozhou.addon64"));
  fs.writeFileSync(path.join(bdir, "ReShade.ini"), "[OVERLAY]\nTutorialProgress=4\nShowFPS=0\n[GENERAL]\nEffectSearchPaths=.\\none\nTextureSearchPaths=.\\none\n");
  game = spawn(path.join(bdir, "game12.exe"), [path.join(bdir, "frames.txt"), "35", "6"], {cwd:bdir, stdio:"ignore", env:process.env});
  const bexited = new Promise(r => game.once("exit", r));
  await sleep(2500); py(win, "front=game"); await act("show", 2500); py(win, "front=game"); await sleep(400);
  // 设慢放 30 倍（240ms -> 7200ms）
  const SLOW = 30;
  py(plug, "slow", String(SLOW));
  const beforeAnim = strip();
  await w.call("act", {name:"next"});
  let curAnim = beforeAnim, tStart = Date.now();
  for (let i = 0; i < 60; i++){
    curAnim = strip();
    if (curAnim.image > beforeAnim.image && (curAnim.moved || 0) > (beforeAnim.moved || 0)){ tStart = Date.now(); break; }
    await sleep(15);
  }
  const animRuler = at("anim-ruler.bin"); py(plug, "ruler", animRuler);
  // 选出第一个有明显垂直位移的终点可见行（新当前段 cur，从 y0 往上滑到 y1）
  const mvPieces = curAnim.move?.pieces || [];
  const mainPc = mvPieces.find(p => p.a1 === 1 && Math.abs(p.y0 - p.y1) > 10) || mvPieces[0];
  const ease = t => {
    if (t <= 0) return 0; if (t >= 1) return 1;
    const cx = 3 * .22, bx = 3 * (.24 - .22) - cx, ax = 1 - cx - bx;
    const cy = 3 * .8, by = 3 * (1 - .8) - cy, ay = 1 - cy - by;
    const sx = u => ((ax * u + bx) * u + cx) * u, sdx = u => (3 * ax * u + 2 * bx) * u + cx, sy = u => ((ay * u + by) * u + cy) * u;
    let u = t; for (let i = 0; i < 6; i++){ const e = sx(u) - t, d = sdx(u); if (Math.abs(e) < 1e-6 || Math.abs(d) < 1e-6) break; u -= e / d; }
    return sy(u);
  };
  const tracks = [];
  for (const [idx, waitMs] of [[1, 450], [2, 1200], [3, 2400]]){
    const rem = tStart + waitMs - Date.now(); if (rem > 0) await sleep(rem);
    const tA = Date.now();
    const f = path.join(shots, `slow-${idx}.png`); py(win, "grab=" + f);
    const tB = Date.now();
    const animMs = (((tA + tB) / 2) - tStart) / SLOW;
    const p = ease(animMs / 240);
    const ex = mainPc.x0 + (mainPc.x1 - mainPc.x0) * p;
    const ey = mainPc.y0 + (mainPc.y1 - mainPc.y0) * p;
    const es = mainPc.s0 + (mainPc.s1 - mainPc.s0) * p;
    const r = JSON.parse(py(plug, "anim_pos", f, animRuler, String(mainPc.sx), String(mainPc.sy), String(mainPc.sw), String(mainPc.sh), String(ex), String(ey), String(es)));
    tracks.push({ms: Math.round(animMs), ...r});
  }
  const slowOk = !!mainPc && tracks.length === 3 && tracks.every(t => t.n > 50 && t.diff <= 2) && Math.abs(tracks[0].best_y - tracks[2].best_y) > 8;
  ok("慢放三帧行位置与网页同一进度相差不超过 2 像素", slowOk, tracks.map(t => `${t.ms}ms:实${t.best_y}/期${t.expected_y}(差${t.diff})`).join(" "));

  // 恢复正常速度，等动画播完截屏；再强制重发一张纯静止图截屏逐点比对
  py(plug, "slow", "1"); await sleep(700);
  const endState = strip();
  const endRuler = at("end-ruler.bin"); py(plug, "ruler", endRuler);
  const fEnd = path.join(shots, "after-anim.png"); py(win, "grab=" + fEnd);
  const curView = (await w.call("load")).doc.view || {};
  const baseScrim = curView.scrim ?? .6;
  await w.call("put", {key:"view", value:{...curView, scrim: baseScrim > 0 ? 0 : .6}}); await sleep(350);
  await w.call("put", {key:"view", value:{...curView, scrim: baseScrim}}); await sleep(500);
  const staticState = strip();
  const fStatic = path.join(shots, "after-static.png"); py(win, "grab=" + fStatic);
  const cmp = JSON.parse(py(plug, "same_shot", fEnd, fStatic, endRuler));
  ok("动画结束后画面与重发静止图一致（误差 <= 2/255）", staticState.image > endState.image && (staticState.move?.count ?? 1) === 0 && endState.hash === staticState.hash && cmp.n > 200 && cmp.max_diff <= 2, `图${endState.image}→${staticState.image} cnt=${staticState.move?.count} hash同=${endState.hash === staticState.hash} 点=${cmp.n} 最大差=${cmp.max_diff} 均值=${cmp.mean_diff}`);

  // 越界动画表不画动画，直接画终点
  const beforeBad = strip();
  py(plug, "bad_move"); await sleep(350);
  const afterBad = strip(), badLook = look("bad-move");
  ok("越界的动画表不进入动画，直接画终点", (afterBad.moved || 0) === (beforeBad.moved || 0) && badLook.ink - badLook.fog > 60, `moved ${beforeBad.moved}→${afterBad.moved} 字 ${badLook.ink} 雾 ${badLook.fog}`);
  await Promise.race([bexited, sleep(35000)]);
} catch (e){ bad++; console.log("失败  " + e.stack); }
finally {
  try { const log = fs.readFileSync(at("ReShade.log"), "utf8").split(/\r?\n/); console.log(log.filter(l => /ChaoZhou:/.test(l)).slice(0, 8).join("\n")); if (log.some(l => /ChaoZhou: not drawing/.test(l))){ bad++; console.log("失败  插件报了画不了"); } } catch {}
  app?.kill(); if (game && game.exitCode === null) game.kill(); await sleep(600); try { fs.rmSync(dir, {recursive:true, force:true}); } catch {}
}
console.log(bad ? `有 ${bad} 项没过` : "全部通过"); process.exit(bad ? 1 : 0);
