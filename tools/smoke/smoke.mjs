// 冒烟测试：真的把程序开起来，盖在一个假的鸣潮窗口上，逐项核对。用独立存档目录，不碰用户的轴。
// 用法：node tools/smoke/smoke.mjs [截图目录]。环境变量 CZ_EXE 可指定要测的程序，默认测调试版。先关掉正在运行的潮轴。快捷键走后台同一入口触发，不模拟按键。
import { spawn, execFileSync } from "node:child_process"; import crypto from "node:crypto"; import fs from "node:fs"; import http from "node:http"; import os from "node:os"; import path from "node:path"; import { fileURLToPath } from "node:url";
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../.."), win = path.join(root, "tools/smoke/win.py"), out = process.argv[2], PORT = 9333, sleep = ms => new Promise(r => setTimeout(r, ms));
const mkBmp = (w, h, r, g, b) => {
  const stride = (w * 3 + 3) & ~3, imgBytes = stride * h, total = 54 + imgBytes, buf = Buffer.alloc(total);
  buf.write("BM", 0, "ascii"); buf.writeUInt32LE(total, 2); buf.writeUInt32LE(54, 10);
  buf.writeUInt32LE(40, 14); buf.writeInt32LE(w, 18); buf.writeInt32LE(h, 22);
  buf.writeUInt16LE(1, 26); buf.writeUInt16LE(24, 28); buf.writeUInt32LE(imgBytes, 34);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++){ const p = 54 + y * stride + x * 3; buf[p] = b; buf[p + 1] = g; buf[p + 2] = r; }
  return buf;
};
const sha256 = buf => crypto.createHash("sha256").update(buf).digest("hex");
const bundledAddonBytes = fs.readFileSync(path.join(root, "addon/build/chaozhou.addon64"));
const fakeExeBytes = Buffer.concat([
  Buffer.from("MZ"),
  Buffer.alloc(128, 0),
  Buffer.from('<assembly><trustInfo><security><requestedPrivileges><requestedExecutionLevel level="requireAdministrator" uiAccess="false"/></requestedPrivileges></security></trustInfo></assembly>'),
  Buffer.alloc(256 * 1024, 0x90),
]);
const updSrv = {mode:"empty", delayMs:0, hits:{gitee:0, github:0}};
const mockServer = http.createServer((req, res) => {
  const addr = mockServer.address();
  const base = `http://127.0.0.1:${addr.port}`;
  const sendJson = obj => { res.writeHead(200, {"content-type":"application/json; charset=utf-8"}); res.end(JSON.stringify(obj)); };
  if (req.url === "/gitee/manifest.json" || req.url === "/github/manifest.json"){
    const isGithub = req.url.startsWith("/github/");
    const mode = updSrv.mode, delay = updSrv.delayMs;
    updSrv.hits[isGithub ? "github" : "gitee"]++;
    const reply = () => {
      if (mode !== "updates") return sendJson({schema:1, published_at:"2026-12-25T00:00:00Z", app:null, addon:null});
      return sendJson({
        schema:1,
        published_at:"2026-12-25T00:00:00Z",
        app:{
          version:isGithub ? "1.1.1" : "1.1.0",
          sha256:sha256(fakeExeBytes),
          size:fakeExeBytes.length,
          url:`${base}/files/chaozhou-update.exe`,
          notes:[isGithub ? "国际线路更新说明" : "国内线路更新说明", "支持工作台与画面插件双端在线更新"]
        },
        addon:{
          version:isGithub ? "0.4.2" : "0.4.1",
          api_version:20,
          sha256:sha256(bundledAddonBytes),
          size:bundledAddonBytes.length,
          url:`${base}/files/chaozhou.addon64`,
          notes:[isGithub ? "国际线路插件更新说明。" : "优化 HDR10 底衬混合精度，仅覆盖更新 chaozhou.addon64。"]
        }
      });
    };
    if (delay > 0) setTimeout(reply, delay); else reply();
    return;
  }
  if (req.url === "/files/chaozhou.addon64"){ res.writeHead(200, {"content-type":"application/octet-stream", "content-length":bundledAddonBytes.length}); return res.end(bundledAddonBytes); }
  if (req.url === "/files/chaozhou-update.exe"){ res.writeHead(200, {"content-type":"application/octet-stream", "content-length":fakeExeBytes.length}); return res.end(fakeExeBytes); }
  res.writeHead(404); res.end("not found");
});
await new Promise(r => mockServer.listen(0, "127.0.0.1", r));
const mockBase = `http://127.0.0.1:${mockServer.address().port}`;
// __COMPAT_LAYER：正式版要求管理员身份，测试时按普通身份起，不然起不来
const data = fs.mkdtempSync(path.join(os.tmpdir(), "chaozhou-smoke-")), saveFile = path.join(data, "card-save.png"), pickFile = path.join(data, "pick-input.bin"), clipFile = path.join(data, "clip-input.bin"), fakeGameDir = path.join(data, "fake-game", "Wuthering Waves Game"), env = {...process.env, CZ_DATA:data, CZ_SAVE:saveFile, CZ_PICK:pickFile, CZ_PICK_MULTI:pickFile, CZ_CLIP:clipFile, CZ_GAME_DIRS:"none", CZ_PICK_DIR:fakeGameDir, CZ_UPDATE_MANIFEST_GITEE:`${mockBase}/gitee/manifest.json`, CZ_UPDATE_MANIFEST_GITHUB:`${mockBase}/github/manifest.json`, __COMPAT_LAYER:"RunAsInvoker",WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:"--remote-debugging-port=" + PORT, PYTHONIOENCODING:"utf8"};
let activeGame = null;
const checkGame = () => { if (activeGame && activeGame._expired) throw new Error("假窗口到点"); };
const closeGame = (p = activeGame) => { if (p) p._closing = true; if (p === activeGame) activeGame = null; };
const spawnGame = (args, opts = {env, stdio:"ignore"}) => {
  const p = spawn("python", ["-I", win, "fake", ...args], opts);
  p._closing = false; p._expired = false;
  p.once("exit", () => { if (!p._closing) p._expired = true; });
  activeGame = p;
  return p;
};
const py = (...a) => {
  if (a.includes("close")) closeGame(); else checkGame();
  try { return execFileSync("python", ["-I", win, ...a], {encoding:"utf8", env}).trim(); }
  catch (e) {
    if (activeGame?._expired || /假窗口不在了/.test(String(e.stderr || e.message))) throw new Error("假窗口到点");
    throw e;
  }
}, info = () => JSON.parse(py("info"));
let bad = 0; const ok = (name, pass, extra = "") => { checkGame(); if (!pass) bad++; console.log(`${pass ? "通过" : "失败"}  ${name}${extra !== "" ? "  " + extra : ""}`); };

async function page(which){
  let t; for (let i = 0; i < 80 && !t; i++){ try { t = (await (await fetch(`http://127.0.0.1:${PORT}/json`)).json()).find(x => x.url.includes(which)); } catch {} if (!t) await sleep(120); }
  if (!t) throw new Error("页面没打开 " + which);
  const ws = new WebSocket(t.webSocketDebuggerUrl); await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; });
  let id = 0; const wait = new Map(), errors = [];
  ws.onmessage = e => { const m = JSON.parse(e.data); if (m.id){ wait.get(m.id)?.(m); wait.delete(m.id); } else if (m.method === "Runtime.exceptionThrown"){ const x = m.params.exceptionDetails; errors.push(x.exception?.description || JSON.stringify(x.exception?.value) || x.text); } else if (m.method === "Log.entryAdded" && m.params.entry.level === "error") errors.push(m.params.entry.text); };
  const send = (method, params = {}) => new Promise(r => { wait.set(++id, r); ws.send(JSON.stringify({id, method, params})); });
  await send("Runtime.enable"); await send("Log.enable");
  const ev = async s => { const r = (await send("Runtime.evaluate", {expression:s, awaitPromise:true, returnByValue:true, userGesture:true})).result; if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description || r.exceptionDetails.text); return r.result.value; };
  const mouse = (type, x, y, more = {}) => send("Input.dispatchMouseEvent", {type, x, y, button:"left", buttons:1, clickCount:1, ...more});
  const shot = async f => fs.writeFileSync(f, Buffer.from((await send("Page.captureScreenshot")).result.data, "base64"));
  return {ev, mouse, shot, errors, send, call:(cmd, args = {}) => ev(`window.__TAURI__.core.invoke(${JSON.stringify(cmd)}, ${JSON.stringify(args)}).then(r => r ?? null)`),
    click:async s => { const p = await ev(`(() => { const r = document.querySelector(${JSON.stringify(s)}).getBoundingClientRect(); return [r.x + r.width/2, r.y + r.height/2]; })()`); await mouse("mousePressed", ...p); await mouse("mouseReleased", ...p); await sleep(60); },
    key:async (key, code, vk, modifiers = 0) => { for (const type of ["rawKeyDown", "keyUp"]) await send("Input.dispatchKeyEvent", {type, key, code, windowsVirtualKeyCode:vk, modifiers}); await sleep(60); }};
}

if (py("others") !== "0"){ console.log("有别的虚幻引擎游戏开着，先不测，免得碰到它。关掉游戏再来。"); process.exit(2); }
// ADR-041：假装刚更新完，程序旁边留着旧版备份
const appExe = process.env.CZ_EXE || path.join(root, "src-tauri/target/debug/chaozhou.exe"), oldExe = appExe + ".old", oldBak = oldExe + ".bak";
for (const f of [oldExe, oldBak]) fs.writeFileSync(f, "MZ");
const began = Date.now(), app = spawn(appExe, {env, stdio:"ignore"});
const readCardProcs = () => {
  const ps = String.raw`[Console]::OutputEncoding = [Text.Encoding]::UTF8; Get-CimInstance Win32_Process -Filter 'ParentProcessId = ${app.pid}' -ErrorAction Stop | Where-Object { $_.CommandLine -match '(?:^|\s)--read-card(?:\s|$)' } | ForEach-Object { "$($_.ProcessId):$($_.Name)" }`;
  return execFileSync("powershell", ["-NoProfile", "-Command", ps], {encoding:"utf8"}).trim().split(/\r?\n/).filter(Boolean);
};
const game = spawnGame([path.join(root, "_collab/golden/m0-ui-v3/assets/plate-16x10.jpg"), "200", "100", "1600", "1000", "300"]);
const plugPy = path.join(root, "tools/smoke/plug.py");
const startBeat = async (bw, bh, sec, sceneFile = null, bEnv = env) => {
  const args = ["-I", plugPy, "beat", String(bw), String(bh), String(sec)];
  if (sceneFile) args.push(sceneFile);
  const p = spawn("python", args, {env:bEnv, stdio:["pipe", "pipe", "ignore"]});
  const lines = []; p.stdout.setEncoding("utf8");
  p.stdout.on("data", s => lines.push(...s.split(/\r?\n/).filter(Boolean)));
  await new Promise((r, j) => {
    const timer = setTimeout(() => j(new Error("假插件启动超时")), 8000);
    const onData = s => { if (String(s).includes("beating")){ clearTimeout(timer); p.stdout.off("data", onData); r(); } };
    p.stdout.on("data", onData);
    p.once("exit", () => { clearTimeout(timer); j(new Error("假插件没起来")); });
  });
  p._lines = lines;
  return p;
};
const read = (f, rEnv = env) => JSON.parse(execFileSync("python", ["-I", plugPy, "read", ...(f ? [f] : [])], {encoding:"utf8", env:rEnv}));
const party = (pEnv = env) => JSON.parse(execFileSync("python", ["-I", plugPy, "party"], {encoding:"utf8", env:pEnv}));
let game2, game5, beat;
try {
  const w = await page("workbench.html"), o = await page("overlay.html"); await sleep(1300);
  const load = () => w.call("load"), until = async (f, ms) => { const end = Date.now() + ms; while (Date.now() < end){ checkGame(); if (await f()) return true; await sleep(100); } checkGame(); return false; };
  const cur = () => o.ev(`document.querySelector(".ln.cur").innerText.replace(/\\s+/g, " ")`), doc = async () => (await load()).doc, text = s => w.ev(`document.querySelector(${JSON.stringify(s)}).innerText.replace(/\\s+/g, " ").trim()`), act = async n => { await w.call("act", {name:n}); await sleep(380); };

  const oldGone = await until(() => !fs.existsSync(oldExe), 6000), bakKept = fs.existsSync(oldBak); fs.rmSync(oldBak, {force:true});
  ok("ADR-041 工作台打开后自动删掉旧版备份，旁边别的文件不动", oldGone && bakKept && fs.existsSync(appExe), `备份已删=${oldGone} 其他文件还在=${bakKept}`);

  const caretState = () => w.ev(`(() => {
    const caret = document.querySelector(".caret");
    const style = caret && getComputedStyle(caret);
    return {
      focused: document.hasFocus(),
      blinking: document.getAnimations().some(a => a.animationName === "bl" && a.playState === "running"),
      visible: !!caret?.getClientRects().length && style.visibility === "visible" && style.opacity === "1",
    };
  })()`);
  // ADR-020 + T-M5-6：假鸣潮运行中但未接插件时，外置窗不露面、不开截屏；顶栏不重复“立即安装”，横幅可见且点主开关切到“插件与更新”
  py("front=game");
  const caretAway = await caretState();
  await until(() => w.ev(`!document.querySelector("#plgBan").hidden`), 4000);
  const topUninstalled = await text("#live");
  const banInfo = await w.ev(`(() => { const b = document.querySelector("#plgBan"); const cs = getComputedStyle(b); return {vis:!b.hidden, text:b.innerText.replace(/\\s+/g, " ").trim(), bl:cs.borderLeftWidth, bls:cs.borderLeftStyle, dot:b.innerText.includes("●"), need:document.querySelector("#tabPlug").classList.contains("need")}; })()`);
  if (out) await w.shot(path.join(out, "m5-v2-edit-uninstalled.png"));
  await act("show"); await sleep(800);
  const adrNoPlug = {vis:info().visible, live:(await load()).env.live, plug:(await load()).env.plug};
  await act("show"); await sleep(300);
  await w.click("#launch"); await sleep(200);
  const switchedToPlug = await w.ev(`document.querySelector("#vPlug").classList.contains("on") && document.querySelector("#plgBan").hidden`);
  await w.click("[data-v=vEdit]"); await sleep(150);
  const banBackOnEdit = await w.ev(`!document.querySelector("#plgBan").hidden`);
  ok("ADR-020 未接插件：不显外置窗、不开截屏、顶栏无立即安装、横幅无圆点 3px 竖线，点主开关切到插件页签",
    !topUninstalled.includes("立即安装") && !topUninstalled.includes("安装画面插件") && /插件未接入/.test(topUninstalled) &&
    banInfo.vis && banInfo.bls === "solid" && Math.abs(parseFloat(banInfo.bl) - 3) <= 0.5 && !banInfo.dot && banInfo.need &&
    !adrNoPlug.vis && adrNoPlug.live && !adrNoPlug.plug && switchedToPlug && banBackOnEdit,
    `${topUninstalled} ${JSON.stringify(banInfo)} ${JSON.stringify(adrNoPlug)} 切页=${switchedToPlug}/${banBackOnEdit}`);

  // 挂上假 ReShade 插件（1600×1000）跑游戏内提词、翻段、调位与全部既有功能回归
  beat = await startBeat(1600, 1000, 600);
  const plugUp = await until(async () => (await load()).env.plug, 2500);
  ok("认出鸣潮窗口与尺寸（插件已接入）", plugUp && /1600×1000/.test(await text("#live")) && /插件已接入/.test(await text("#live")), await text("#live"));
  py("front=game"); await act("show"); await sleep(1600);
  let i = info(), s = read(out && path.join(out, "plug.png")); const now1 = await load();
  ok("插件接入提词：外置窗不露面、不截屏、图递过去了", !i.visible && i.front === "game" && now1.env.plug && s.opacity === 1 && s.ink > 1000 && s.fog > 500 && s.dim === .5, `${s.w}x${s.h} at ${s.x},${s.y} 墨 ${s.ink} 雾 ${s.fog} 压暗 ${s.dim}`);
  ok("从启动开始", /^启动 爱/.test(await cur()), await cur());
  await act("next"); ok("往后翻", /^莫/.test(await cur())); await act("prev"); ok("往前翻", /^启动 爱/.test(await cur())); await act("prev"); ok("启动再往前翻不动", /^启动 爱/.test(await cur()));
  for (let k = 0; k < 7; k++) await act("next"); ok("循环末段接回循环首段", /^循环 莫/.test(await cur()), await cur());
  await act("show"); await sleep(400); ok("关掉就藏起来", !info().visible && read().opacity === 0); await act("show"); await sleep(600); ok("再打开回到启动", /^启动 爱/.test(await cur()) && read().opacity === 1);

  await act("edit"); await sleep(500); i = info(); ok("调整位置时铺满画面、可以点到、插件那份藏起", i.rect.join() === "200,100,1600,1000" && !(i.ex & 0x20) && i.front === "overlay" && read().opacity === 0, i.rect.join() + " 前台 " + i.front);
  let waited = 0; while (waited < 2500 && await o.ev(`!document.querySelector(".strip.edit") || !!document.querySelector(".stage.moving")`)){ await sleep(50); waited += 50; }
  const p = await o.ev(`(() => { const r = document.querySelector(".strip").getBoundingClientRect(); return [r.x + 60, r.y + 20]; })()`), under = await o.ev(`!!document.elementFromPoint(${p[0]}, ${p[1]})?.closest(".strip")`); ok("提词条就位、能抓住", waited < 2500 && under, `又等了 ${waited}ms，前台 ${info().front}`);
  // 默认位置：k = 1080p 单位换成页面像素；box = 提词条在页面上的 左 上 右 下
  const k = await o.ev(`new DOMMatrix(getComputedStyle(document.querySelector(".stage")).transform).a`), box = () => o.ev(`(() => { const r = document.querySelector(".strip").getBoundingClientRect(); return [r.left, r.top, r.right, r.bottom]; })()`);
  const same = (a, b, e = .5) => a.every((v, n) => Math.abs(v - b[n]) <= e), onHome = () => o.ev(`!!document.querySelector(".home.on")`), isHome = v => JSON.stringify(v) === '{"dock":"keys"}';
  const drag = async (dx, dy) => { const [x, y] = await box(), q = [x + 60, y + 20]; await o.mouse("mousePressed", ...q); for (let n = 1; n <= 8; n++) await o.mouse("mouseMoved", q[0] + dx*n/8, q[1] + dy*n/8); await o.mouse("mouseReleased", q[0] + dx, q[1] + dy); await sleep(350); };
  const home = await box(), [vw, vh, hint] = await o.ev(`[innerWidth, innerHeight, document.querySelector("#hint").innerText]`);
  ok("新存档默认停在技能上方，整块在画面内", await onHome() && /^默认位置/.test(hint) && home[0] >= 0 && home[1] >= 0 && home[2] <= vw && home[3] <= vh && Math.abs(home[0] - (vw - 476*k)) <= 1 && Math.abs(home[1] - (vh - 449*k)) <= 1, home.map(Math.round).join() + " " + hint);
  await drag(-100, -176);
  if (out) py("grab=" + path.join(out, "adjust.png"));
  const at = (await doc()).view?.pos, moved = await box(); ok("拖动后位置已存", at?.dx > 100 && !at.dock && same(moved, [home[0] - 100, home[1] - 176, home[2] - 100, home[3] - 176], 2), JSON.stringify(at) + " 前台 " + info().front);
  await drag(home[0] - moved[0] - 30*k, home[1] - moved[1] - 30*k); const snapped = (await doc()).view?.pos, back = await box();
  ok("拖回默认位置附近自动吸回", isHome(snapped) && same(back, home) && await onHome(), JSON.stringify(snapped) + " " + back.map(Math.round).join());
  await drag(-100, -176); const away = (await doc()).view?.pos; await o.click(".home"); await sleep(350); const clicked = (await doc()).view?.pos, again = await box();
  ok("拖远后点默认位置框回来", !away?.dock && isHome(clicked) && same(again, home) && await onHome(), JSON.stringify(away) + " → " + JSON.stringify(clicked));
  if (out) py("grab=" + path.join(out, "home.png"));
  await o.key("Enter", "Enter", 13); await sleep(700); i = info(); ok("回车完成，焦点还给游戏并收起外置窗", i.front === "game" && !i.visible && (i.ex & 0x20) !== 0 && read().opacity === 1);
  await act("edit"); await sleep(400); py("front=main"); await sleep(400); i = info(); ok("调整到一半切走，自动恢复穿透并收起外置窗", (i.ex & 0x20) && !i.visible);
  const caretBack = await caretState();
  ok("工作台切走后光标常亮，切回来继续闪", !caretAway.focused && !caretAway.blinking && caretAway.visible && caretBack.focused && caretBack.blinking,
    JSON.stringify({away:caretAway, back:caretBack}));

  await w.click("[data-v=vOv]"); const bind = async (...k) => { await w.click("[data-b=next]"); await w.key(...k); await sleep(200); return text("[data-b=next]"); };
  ok("单个字母不收为快捷键", /仅限功能键或组合键/.test(await bind("e", "KeyE", 69))); await w.key("Escape", "Escape", 27); ok("重复的键不收", /已绑定/.test(await bind("F10", "F10", 0x79))); await w.key("Escape", "Escape", 27);
  {
    // ADR-039：切同队轴排在显隐提词条下面、默认 Delete；编辑轴时 Delete 照样删动作，不换轴
    const order = await w.ev(`[...document.querySelectorAll(".kb")].map(b => b.dataset.b + "=" + b.innerText.trim()).join()`);
    if (out) await w.shot(path.join(out, "keys-order.png"));
    await w.click("[data-v=vEdit]"); await sleep(150);
    const state = () => w.ev(`JSON.stringify({id:document.querySelector("#lib .ax.on").dataset.id, n:document.querySelectorAll("#rows .seg.on .k").length})`), before = JSON.parse(await state());
    await w.key("Home", "Home", 0x24); await w.key("Delete", "Delete", 0x2E); await sleep(150);
    const after = JSON.parse(await state()); await w.click("#undo"); await sleep(400); for (let n = 0; n < before.n; n++) await w.key("ArrowRight", "ArrowRight", 0x27);      /* 光标放回行尾，后面的项从那里接着打 */
    ok("ADR-039 切同队轴在第二行、默认 Delete，编辑轴时 Delete 仍删动作", order === "show=End,cycle=Delete,next=F9,prev=Ctrl+F9,edit=F10" && after.id === before.id && after.n === before.n - 1 && JSON.parse(await state()).n === before.n, `${order} ${JSON.stringify({before, after})}`);
    await w.click("[data-v=vOv]");
  }
  {
    const f12Txt = await bind("F12", "F12", 0x7B);
    const f12Wait = await w.ev(`document.querySelector("[data-b=next]").classList.contains("wait")`);
    await w.key("Escape", "Escape", 27);
    ok("T-P1 4.2 改键按 F12 提示被占并保持等待", f12Txt === "F12 键位被占" && f12Wait, `${f12Txt} wait=${f12Wait}`);
    await w.click("[data-b=cycle]"); await w.key("F8", "F8", 0x77); await sleep(200);      /* 先把 Delete 让出来 */
    await bind("Delete", "Delete", 0x2E);
    await w.click("[data-v=vEdit]"); await sleep(200);
    const segBefore = await cur();
    const checkInput = async (sel, focusFn, readFn, restoreFn) => {
      await w.ev(focusFn); await sleep(80);
      await w.key("Delete", "Delete", 0x2E);
      const afterDel = await w.ev(readFn);
      await w.key("Delete", "Delete", 0x2E, 2);
      const afterCtrlDel = await w.ev(readFn);
      await w.key("End", "End", 0x23);
      const afterEnd = await w.ev(`document.querySelector(${JSON.stringify(sel)}).selectionStart`);
      const segNow = await cur();
      if (restoreFn) await w.ev(restoreFn);
      return {afterDel, afterCtrlDel, afterEnd, stayed: segNow === segBefore};
    };
    const nmOld = await w.ev(`document.querySelector("#nm").value`);
    const nmChk = await checkInput("#nm", `(() => { const e = document.querySelector("#nm"); e.focus(); e.value = "ab cd"; e.setSelectionRange(0, 0); })()`, `document.querySelector("#nm").value`, `(() => { const e = document.querySelector("#nm"); e.value = ${JSON.stringify(nmOld)}; e.dispatchEvent(new Event("input", {bubbles:true})); e.blur(); })()`);
    const ntChk = await checkInput(".seg.on .nt2", `(() => { const e = document.querySelector(".seg.on .nt2"); e.focus(); e.value = "xy zw"; e.setSelectionRange(0, 0); })()`, `document.querySelector(".seg.on .nt2").value`, `(() => { const e = document.querySelector(".seg.on .nt2"); e.value = ""; e.dispatchEvent(new Event("input", {bubbles:true})); e.blur(); })()`);
    await w.click("#imp"); await sleep(120);
    const txtChk = await checkInput("#txt", `(() => { const e = document.querySelector("#txt"); e.focus(); e.value = "pq rs"; e.setSelectionRange(0, 0); })()`, `document.querySelector("#txt").value`, null);
    await w.click("#xImp"); await sleep(120);
    await w.click("[data-v=vOv]"); await bind("F9", "F9", 0x78); await w.click("[data-b=cycle]"); await w.key("Delete", "Delete", 0x2E); await sleep(200);
    await w.click("[data-v=vEdit]");
    const delOk = c => c.afterDel.length === 4 && c.afterCtrlDel.length < c.afterDel.length && c.afterEnd === c.afterCtrlDel.length && c.stayed;
    ok("T-P1 4.1 绑 Delete 后在轴名/备注/导入框按 Delete/Ctrl+Delete/End 归输入框且不翻段",
      delOk(nmChk) && delOk(ntChk) && delOk(txtChk),
      JSON.stringify({nm:nmChk, nt:ntChk, txt:txtChk}));
    await w.click("[data-v=vOv]");
  }
  await w.click("[data-d=sub]"); await w.click("[data-v=vEdit]"); await w.key("f", "KeyF", 70); await sleep(700); ok("改轴立刻同步到悬浮窗", /AAAA F/.test(await cur())); await w.click("#undo"); await sleep(600); ok("撤销也同步", !/ F /.test(await cur()));
  {
    const click = s => w.ev(`document.querySelector(${JSON.stringify(s)}).click()`);
    const count = () => w.ev('document.querySelectorAll("#tm .u").length');
    const firstTeam = await w.ev("AXES[0].team");
    await click("#tm"); await click("#slots [data-s='1'] .cl");
    const two = await count(); await click("#slots [data-s='1'] .cl");
    const one = await count(), last = await w.ev('!document.querySelector("#slots .cl")');
    await click("#unrm"); const restored = await count();
    await click("#tm"); await click("#slots .nil"); await click("#pop .one[data-c=" + firstTeam[1] + "]");
    const three = await count(); await click("#undo"); await click("#undo");
    ok("选人三转二转一，撤回再加回三人", two === 2 && one === 1 && last && restored === 2 && three === 3 && await count() === 3);
    await sleep(500);
  }
  let over = 0, n = 0; for (const id of await w.ev("AXES.map(a => a.id)")){ await w.ev(`document.querySelector('[data-id="${id}"]').click()`); await sleep(420); const r = await o.ev(`(() => { const el = document.querySelector(".strip"), st = document.querySelector(".stage"), m = new DOMMatrix(el.style.transform); return {x:m.e, y:m.f, w:el.offsetWidth*m.a, h:el.offsetHeight*m.d, W:st.offsetWidth, H:st.offsetHeight}; })()`); const pImg = read(); n++; if (r.x < 0 || r.y < 0 || r.x + r.w > r.W + 1 || r.y + r.h > r.H + 1 || pImg.ink <= 0) over++; } ok("每条轴的提词条都在画面内", !over && n === 14, n + " 条");
  const savedView = (await doc()).view, axesIds = await w.ev("AXES.filter(a => a.team.length === 3).map(a => a.id)"), freePts = new Set(), keyPts = new Set();
  await w.call("put", {key:"view", value:{...savedView, pos:{dock:"keys"}}}); await sleep(150);
  for (const id of axesIds){ await w.call("put", {key:"cur", value:id}); await sleep(100); keyPts.add(await o.ev(`document.querySelector(".strip").style.transform`)); }
  await w.call("put", {key:"view", value:{...savedView, pos:{dx:200, by:300}}}); await sleep(150);
  for (const id of axesIds){ await w.call("put", {key:"cur", value:id}); await sleep(100); freePts.add(await o.ev(`document.querySelector(".strip").style.transform`)); }
  ok("13 条轴在技能上方与自由位置各自只有一个起点", axesIds.length === 13 && keyPts.size === 1 && freePts.size === 1, `技能上方 ${[...keyPts].join(" / ")}；自由 ${[...freePts].join(" / ")}`);
  await w.call("put", {key:"view", value:savedView}); await sleep(150);

  // T-P6 1.1 & B-044：按轴隔离撤销/重做、#save 与 Ctrl+S 熄灭还原、右键重置内置轴
  {
    const idA = await w.ev("AXES[0].id"), idB = await w.ev("AXES[1].id");
    const axisOf = async id => (await doc()).axes.find(a => a.id === id);
    await w.ev(`document.querySelector('[data-id="${idA}"]').click()`); await sleep(120);
    const aInit = await w.ev(`(() => ({
      undo: document.querySelector("#undo").disabled,
      redo: document.querySelector("#redo").disabled,
      save: document.querySelector("#save").disabled,
      saveOn: document.querySelector("#save").classList.contains("on"),
      reset: document.querySelector("#reset").disabled,
      resetDirty: document.querySelector("#reset").classList.contains("dirty"),
      nm: document.querySelector("#nm").value
    }))()`);
    const aInitBody = await w.ev(`document.querySelector("#rows").innerText`);
    // 编辑轴 A
    await w.key("f", "KeyF", 70); await sleep(120);
    const aDirty = await w.ev(`(() => ({
      undo: document.querySelector("#undo").disabled,
      save: document.querySelector("#save").disabled,
      saveOn: document.querySelector("#save").classList.contains("on"),
      reset: document.querySelector("#reset").disabled,
      resetDirty: document.querySelector("#reset").classList.contains("dirty"),
      rows: document.querySelector("#rows").innerText
    }))()`);
    // 切到轴 B：撤销不可用，Ctrl+Z 不影响轴 A
    await w.ev(`document.querySelector('[data-id="${idB}"]').click()`); await sleep(120);
    const bState = await w.ev(`(() => ({undo:document.querySelector("#undo").disabled, save:document.querySelector("#save").disabled, reset:document.querySelector("#reset").disabled}))()`);
    await w.key("z", "KeyZ", 0x5A, 2); await sleep(120);
    await w.ev(`document.querySelector('[data-id="${idA}"]').click()`); await sleep(120);
    const aStillDirty = await w.ev(`({undo:document.querySelector("#undo").disabled, rows:document.querySelector("#rows").innerText})`);
    // 在轴 A 点 #save 保存：#save 与 #reset 均变禁用且去掉高亮与琥珀点
    await w.click("#save"); await sleep(180);
    const aSaved = await w.ev(`(() => ({
      save: document.querySelector("#save").disabled,
      saveOn: document.querySelector("#save").classList.contains("on"),
      reset: document.querySelector("#reset").disabled,
      resetDirty: document.querySelector("#reset").classList.contains("dirty")
    }))()`);
    // 在输入框 #nm 中改名后按 Ctrl+S 直接保存
    await w.ev(`(() => { const el = document.querySelector("#nm"); el.focus(); el.value = ${JSON.stringify(aInit.nm + "改")}; el.dispatchEvent(new Event("input", {bubbles:true})); })()`);
    await sleep(100);
    const nmDirty = await w.ev(`!document.querySelector("#save").disabled && document.querySelector("#reset").classList.contains("dirty")`);
    await w.key("s", "KeyS", 0x53, 2); await sleep(180);
    const nmSaved = await w.ev(`document.querySelector("#save").disabled && !document.querySelector("#save").classList.contains("on") && document.querySelector("#reset").disabled && !document.querySelector("#reset").classList.contains("dirty")`);
    // 左侧轴库右键已改动的内置轴 -> 显示“重置为初始版本”，点击后恢复初始版本并可撤销
    await w.ev(`document.querySelector('[data-id="${idA}"]').dispatchEvent(new MouseEvent("contextmenu", {bubbles:true, cancelable:true}))`);
    await sleep(80);
    const ctxHasReset = await w.ev(`[...document.querySelectorAll("#pop button")].some(b => b.innerText.trim() === "重置为初始版本")`);
    await w.ev(`[...document.querySelectorAll("#pop button")].find(b => b.innerText.trim() === "重置为初始版本")?.click()`);
    await sleep(180);
    const afterCtxReset = await w.ev(`({nm:document.querySelector("#nm").value, rows:document.querySelector("#rows").innerText})`);
    // 删轴 6 秒内撤回保留其撤销栈（此时轴 A 刚右键重置过，栈内有一条“重置前”快照）
    await w.ev(`document.querySelector('[data-id="${idA}"]').dispatchEvent(new MouseEvent("contextmenu", {bubbles:true, cancelable:true}))`);
    await sleep(60);
    await w.ev(`[...document.querySelectorAll("#pop button")].find(b => b.innerText.trim() === "删除")?.click()`);
    await sleep(100);
    await w.click("#unrm"); await sleep(100);
    const rmUndoKept = await w.ev(`document.querySelector('.ax.on')?.dataset.id === ${JSON.stringify(idA)} && !document.querySelector("#undo").disabled`);
    ok("T-P6 删除轴后 6 秒内撤回保留该轴历史记录", rmUndoKept, `kept=${rmUndoKept}`);
    // 保存还原后的轴 A 并清掉其测试改动（把栈内历史退干净再保存）
    await w.click("#save"); await sleep(180);
    const aDisk = await axisOf(idA);
    const p6SaveUndoOk = aInit.save && !aInit.saveOn && aInit.reset && !aInit.resetDirty &&
      !aDirty.undo && !aDirty.save && aDirty.saveOn && !aDirty.reset && aDirty.resetDirty && aDirty.rows !== aInitBody &&
      bState.undo && bState.save && bState.reset &&
      !aStillDirty.undo && aStillDirty.rows === aDirty.rows &&
      aSaved.save && !aSaved.saveOn && aSaved.reset && !aSaved.resetDirty &&
      nmDirty && nmSaved && ctxHasReset && afterCtxReset.nm === aInit.nm && afterCtxReset.rows === aInitBody &&
      aDisk?.name === aInit.nm;
    ok("T-P6/B-044 排轴撤销按轴隔离、#save 与 Ctrl+S 熄灭还原、右键重置内置轴", p6SaveUndoOk,
      JSON.stringify({aInit, aDirty:{u:aDirty.undo,s:aDirty.save,so:aDirty.saveOn,r:aDirty.reset,rd:aDirty.resetDirty}, bState, aSaved, nmDirty, nmSaved, ctxHasReset, afterCtxResetNm:afterCtxReset.nm, diskNm:aDisk?.name}));
  }

  // T-P6 1.2：悬浮窗恢复默认设置（防误触二次确认、超时/改项清除、不影响轴库）
  {
    const axesSnap = JSON.stringify((await doc()).axes);
    const curBeforeOv = (await doc()).cur;
    await w.click("[data-v=vOv]"); await sleep(120);
    await w.click("[data-d=keys]"); await sleep(150);
    const defInitDis = await w.ev(`document.querySelector("#ovReset").disabled`);
    await w.click("[data-d=sub]"); await sleep(100);
    await w.click("#auto"); await sleep(100);
    const dirtyEn = await w.ev(`!document.querySelector("#ovReset").disabled && document.querySelector("#ovReset").innerText.trim() === "恢复默认设置"`);
    await w.click("#ovReset"); await sleep(80);
    const confirmTxt = await w.ev(`document.querySelector("#ovReset").innerText.trim()`);
    // 修改设置应退出确认态
    await w.click("#note"); await sleep(80);
    const clearedByChange = await w.ev(`document.querySelector("#ovReset").innerText.trim() === "恢复默认设置"`);
    // 再次二次确认执行恢复
    await w.click("#ovReset"); await sleep(60);
    await w.click("#ovReset"); await sleep(180);
    const flashed = await w.ev(`document.querySelector("#ovReset").innerText.trim()`);
    await sleep(1500);
    const afterDom = await w.ev(`({dis:document.querySelector("#ovReset").disabled, txt:document.querySelector("#ovReset").innerText.trim()})`);
    const afterDoc = await doc();
    const ovResetOk = defInitDis && dirtyEn && confirmTxt === "确认恢复默认" && clearedByChange &&
      flashed === "已恢复默认" && afterDom.dis && afterDom.txt === "恢复默认设置" &&
      afterDoc.view?.pos?.dock === "keys" && afterDoc.view?.lines === "auto" && afterDoc.view?.note === false &&
      afterDoc.view?.size === 1 && afterDoc.view?.scrim === 0.6 && afterDoc.view?.hud === "key" &&
      afterDoc.auto?.team === true && afterDoc.auto?.follow === true &&
      afterDoc.binds?.show === "End" && afterDoc.binds?.next === "F9" && afterDoc.binds?.prev === "Ctrl+F9" && afterDoc.binds?.cycle === "Delete" && afterDoc.binds?.edit === "F10" &&
      JSON.stringify(afterDoc.axes) === axesSnap && afterDoc.cur === curBeforeOv;
    ok("T-P6 悬浮窗恢复默认设置：防误触、改项取消确认、恢复三项且不动轴库", ovResetOk,
      JSON.stringify({defInitDis, dirtyEn, confirmTxt, clearedByChange, flashed, afterDom, view:afterDoc.view, auto:afterDoc.auto, binds:afterDoc.binds, axesSame:JSON.stringify(afterDoc.axes) === axesSnap, curSame:afterDoc.cur === curBeforeOv}));
    await w.call("put", {key:"view", value:savedView}); await sleep(150);
    await w.click("[data-v=vEdit]"); await sleep(100);
  }

  await w.click("#imp"); await w.click("#smp"); await sleep(150); await w.click("#okImp"); await sleep(600); ok("导入存为新轴", (await doc()).axes.length === 15);

  // T-M2-1：导出排轴卡片冒烟（测完把轴与选择都恢复原样）
  {
    const curBefore = (await doc()).cur;
    const hasExp = await w.ev(`(() => { const b = document.querySelector("#exp"); return !!b && !b.disabled; })()`);
    if (!hasExp){
      ok("导出卡片：打开导出窗宽 1080、左下角一致，切横版 1920x1080", false, "找不到可用的 #exp 按钮");
      ok("导出卡片：竖版与横版图里的二维码逐格一致", false, "导出窗未实现");
      ok("导出卡片：关备注变矮码不变、填署名图变码不变、选择落盘", false, "导出窗未实现");
      ok("导出卡片：复制图片与预览逐字节相同", false, "导出窗未实现");
      ok("导出卡片：存成图片与预览逐字节相同", false, "导出窗未实现");
      ok("导出卡片：横版放不下与码放不下两种提示正确且按钮变灰", false, "导出窗未实现");
      ok("导出卡片：开窗按 f 不改轴、Esc 关窗", false, "导出窗未实现");
    } else {
      await w.ev(`(() => { const m = window.__cardBlobs = new Map(), orig = URL.createObjectURL.bind(URL); window.__origCreateObjUrl = orig; URL.createObjectURL = b => { const u = orig(b); m.set(u, b); return u; }; })()`);
      const waitImg = async (prevSrc = "") => {
        const end = Date.now() + 5000;
        while (Date.now() < end){
          const r = await w.ev(`(() => { const im = document.querySelector("#exShot img"); if (!im || !im.complete || !im.naturalWidth) return null; return {src:im.src, w:im.naturalWidth, h:im.naturalHeight, st:document.querySelector("#exSt").textContent.trim()}; })()`);
          if (r && r.src !== prevSrc) return r;
          await sleep(40);
        }
        return null;
      };
      const imgB64 = () => w.ev(`(async () => { const im = document.querySelector("#exShot img"), blob = im && window.__cardBlobs?.get(im.src); if (!blob) return ""; const u = new Uint8Array(await blob.arrayBuffer()); let s = ""; for (let i = 0; i < u.length; i += 8192) s += String.fromCharCode(...u.subarray(i, i + 8192)); return btoa(s); })()`);
      const checkQR = () => w.ev(`(async () => {
        const im = document.querySelector("#exShot img"); if (!im) return {ok:false, why:"无图"};
        const cv = document.createElement("canvas"); cv.width = im.naturalWidth; cv.height = im.naturalHeight;
        const g = cv.getContext("2d", {willReadFrequently:true}); g.drawImage(im, 0, 0);
        const d = g.getImageData(0, 0, cv.width, cv.height).data;
        let x0 = cv.width, x1 = -1, y0 = cv.height, y1 = -1;
        for (let y = 0; y < cv.height; y++) for (let x = 0; x < cv.width; x++){
          const i = (y * cv.width + x) * 4;
          if (d[i] === 241 && d[i + 1] === 242 && d[i + 2] === 244){ if (x < x0) x0 = x; if (x > x1) x1 = x; if (y < y0) y0 = y; if (y > y1) y1 = y; }
        }
        if (x1 < x0) return {ok:false, why:"没找到 #F1F2F4 码底"};
        const a = AXES.find(x => x.id === "b_aimisi_daniya"), code = await encodeCard({name:a.name, sec:a.sec, team:a.team, open:a.open, loop:a.loop}), q = cardQR(code);
        const bw = x1 - x0 + 1, bh = y1 - y0 + 1, want = (q.size + 8) * q.px;
        if (bw !== want || bh !== want) return {ok:false, why:\`框 \${bw}x\${bh} 应为 \${want}x\${want}\`};
        let diff = 0, bits = "";
        for (let my = 0; my < q.size; my++) for (let mx = 0; mx < q.size; mx++){
          const px = x0 + (mx + 4) * q.px + (q.px >> 1), py = y0 + (my + 4) * q.px + (q.px >> 1), i = (py * cv.width + px) * 4;
          const dark = (d[i] + d[i + 1] + d[i + 2]) < 300 ? 1 : 0;
          bits += dark; if (dark !== q.m[my][mx]) diff++;
        }
        return {ok:diff === 0, diff, size:q.size, px:q.px, bits};
      })()`);

      await w.ev(`document.querySelector('[data-id="b_aimisi_daniya"]').click()`); await sleep(150);
      await w.click("#exp");
      const tall = await waitImg();
      const tallQr = tall ? await checkQR() : {ok:false, why:"未出图"};
      if (out && tall){
        await w.shot(path.join(out, "export-tall.png"));
        fs.writeFileSync(path.join(out, "card-tall.png"), Buffer.from(await imgB64(), "base64"));
      }
      await w.click('#exMode [data-w="1"]');
      const wide = await waitImg(tall?.src || "");
      const wideQr = wide ? await checkQR() : {ok:false, why:"未出图"};
      if (out && wide){
        await w.shot(path.join(out, "export-wide.png"));
        fs.writeFileSync(path.join(out, "card-wide.png"), Buffer.from(await imgB64(), "base64"));
      }
      ok("导出卡片：打开导出窗宽 1080、左下角一致，切横版 1920x1080",
        !!tall && tall.w === 1080 && tall.st === `${tall.w} × ${tall.h}` && !!wide && wide.w === 1920 && wide.h === 1080 && wide.st === "1920 × 1080",
        `竖 ${tall?.w}x${tall?.h} (${tall?.st}) / 横 ${wide?.w}x${wide?.h} (${wide?.st})`);
      ok("导出卡片：竖版与横版图里的二维码逐格一致", tallQr.ok && wideQr.ok,
        `竖 diff=${tallQr.diff ?? tallQr.why} / 横 diff=${wideQr.diff ?? wideQr.why}`);

      // 切回竖版测关备注、填署名、持久化
      await w.click('#exMode [data-w="0"]');
      const t0 = await waitImg(wide?.src || "");
      await w.click("#exNote");
      const tNoNote = await waitImg(t0?.src || "");
      const qrNoNote = tNoNote ? await checkQR() : {ok:false};
      const b64NoNote = tNoNote ? await imgB64() : "";
      await w.ev(`(() => { const i = document.querySelector("#exBy"); i.value = "整理：测试署名"; i.dispatchEvent(new Event("input", {bubbles:true})); })()`);
      const tBy = await waitImg(tNoNote?.src || "");
      const qrBy = tBy ? await checkQR() : {ok:false};
      const b64By = tBy ? await imgB64() : "";
      await w.click("#xExp"); await sleep(200);
      const savedCard = (await doc()).card;
      await w.click("#exp");
      const tReopen = await waitImg("");
      const keptUi = await w.ev(`({wide:document.querySelector('#exMode [data-w="1"]').getAttribute("aria-pressed")==="true", note:document.querySelector("#exNote").getAttribute("aria-checked")==="true", by:document.querySelector("#exBy").value})`);
      ok("导出卡片：关备注变矮码不变、填署名图变码不变、选择落盘",
        !!t0 && !!tNoNote && tNoNote.h < t0.h && qrNoNote.ok && qrNoNote.bits === tallQr.bits &&
        !!tBy && b64By !== b64NoNote && qrBy.ok && qrBy.bits === tallQr.bits &&
        savedCard?.wide === false && savedCard?.note === false && savedCard?.by === "整理：测试署名" &&
        keptUi.wide === false && keptUi.note === false && keptUi.by === "整理：测试署名" && !!tReopen,
        `高 ${t0?.h}→${tNoNote?.h} 存档=${JSON.stringify(savedCard)}`);

      // 复制图片：替换 navigator.clipboard.write，绝不真写系统剪贴板
      const previewBuf = Buffer.from(await imgB64(), "base64");
      const copiedB64 = await w.ev(`(async () => {
        const orig = navigator.clipboard.write.bind(navigator.clipboard);
        let got = "";
        navigator.clipboard.write = async items => {
          const blob = await items[0].getType("image/png"), ab = await blob.arrayBuffer(), u = new Uint8Array(ab);
          let s = ""; for (let i = 0; i < u.length; i += 8192) s += String.fromCharCode(...u.subarray(i, i + 8192));
          got = btoa(s);
        };
        try {
          document.querySelector("#exCopy").click();
          for (let i = 0; i < 40 && !got; i++) await new Promise(r => setTimeout(r, 30));
          return got;
        } finally { navigator.clipboard.write = orig; }
      })()`);
      ok("导出卡片：复制图片与预览逐字节相同", !!copiedB64 && Buffer.compare(Buffer.from(copiedB64, "base64"), previewBuf) === 0,
        `预览 ${previewBuf.length}B / 复制 ${Buffer.from(copiedB64, "base64").length}B`);

      // 存成图片：走 CZ_SAVE
      try { fs.rmSync(saveFile, {force:true}); } catch {}
      await w.click("#exSave");
      let savedBuf = null;
      for (let i = 0; i < 60; i++){
        if (fs.existsSync(saveFile) && await w.ev(`!document.querySelector("#exSave").disabled`)){ savedBuf = fs.readFileSync(saveFile); break; }
        await sleep(50);
      }
      ok("导出卡片：存成图片与预览逐字节相同", !!savedBuf && Buffer.compare(savedBuf, previewBuf) === 0,
        `预览 ${previewBuf.length}B / 文件 ${savedBuf?.length ?? 0}B`);

      // 恢复备注开启、署名清空，再测两种放不下
      await w.click("#exNote"); await waitImg(tReopen?.src || "");
      await w.ev(`(() => { const i = document.querySelector("#exBy"); i.value = ""; i.dispatchEvent(new Event("input", {bubbles:true})); })()`);
      await sleep(360);
      await w.click("#xExp"); await sleep(120);

      // 两种放不下：临时修改内存里的 b_aimisi_daniya，测完立刻还原
      const origA2 = await w.ev(`JSON.stringify(AXES.find(x => x.id === "b_aimisi_daniya"))`);
      await w.ev(`(() => {
        const a = AXES.find(x => x.id === "b_aimisi_daniya");
        a.open = Array.from({length:16}, (_, i) => ({c:a.team[i % 3], a:["E","AAAA","R","强E","长A","Q"], x:"协奏满", n:"这一段有很多说明用来把横版一屏撑满测试放不下"}));
        a.loop = Array.from({length:16}, (_, i) => ({c:a.team[i % 3], a:["E","AAAA","R","强E","长A","Q"], x:"协奏满", n:"循环段同样加上很长的备注把横版一屏撑满"}));
      })()`);
      await w.click("#exp"); await sleep(200);
      await w.click('#exMode [data-w="1"]'); await sleep(400);
      const fullRes = await w.ev(`({no:document.querySelector("#exShot .no")?.textContent?.trim() || "", st:document.querySelector("#exSt").textContent.trim(), d1:document.querySelector("#exSave").disabled, d2:document.querySelector("#exCopy").disabled})`);
      if (out) await w.shot(path.join(out, "export-full.png"));

      await w.ev(`(() => {
        const a = AXES.find(x => x.id === "b_aimisi_daniya");
        a.open = Array.from({length:60}, (_, i) => ({c:a.team[i % 3], a:["E"], x:"", n:[...Array(14)].map((_, j) => String.fromCharCode(0x4e00 + (i * 977 + j * 3571) % 20000)).join("")}));
        a.loop = [];
      })()`);
      await w.click('#exMode [data-w="0"]'); await sleep(400);
      const longRes = await w.ev(`({no:document.querySelector("#exShot .no")?.textContent?.trim() || "", st:document.querySelector("#exSt").textContent.trim(), d1:document.querySelector("#exSave").disabled, d2:document.querySelector("#exCopy").disabled})`);
      if (out) await w.shot(path.join(out, "export-long.png"));
      ok("导出卡片：横版放不下与码放不下两种提示正确且按钮变灰",
        fullRes.no === "当前轴较长，超出横版一屏容量。建议改用竖版或隐藏备注。" && fullRes.st === "" && fullRes.d1 && fullRes.d2 &&
        longRes.no === "内容超出单码容量，请精简备注后再试。" && longRes.st === "" && longRes.d1 && longRes.d2,
        `横满=${fullRes.no} / 码满=${longRes.no}`);

      // 还原 b_aimisi_daniya，重开导出窗测按键隔离与 Esc 关窗
      await w.click("#xExp"); await sleep(100);
      await w.ev(`(() => { const a = AXES.find(x => x.id === "b_aimisi_daniya"), o = ${origA2}; Object.assign(a, o); })()`);
      await w.ev(`document.querySelector('[data-id="b_aimisi_daniya"]').click()`); await sleep(150);
      const actsBefore = await w.ev(`JSON.stringify(AXES.find(x => x.id === "b_aimisi_daniya").open)`);
      await w.click("#exp"); await waitImg("");
      await w.key("f", "KeyF", 70); await sleep(150);
      const actsAfter = await w.ev(`JSON.stringify(AXES.find(x => x.id === "b_aimisi_daniya").open)`);
      await w.key("Escape", "Escape", 27); await sleep(150);
      const closedByEsc = await w.ev(`!document.querySelector("#exOv").classList.contains("on")`);
      ok("导出卡片：开窗按 f 不改轴、Esc 关窗", actsBefore === actsAfter && closedByEsc, `关窗=${closedByEsc}`);

      // R-M2-1：键盘只在导出窗里转，碰到能打字的地方就打一个字，后面的轴不许变；关窗后后面照常能用
      const a2Json = () => w.ev(`JSON.stringify((({name, sec, team, open, loop}) => ({name, sec, team, open, loop}))(AXES.find(x => x.id === "b_aimisi_daniya")))`), a2Before = await a2Json(), tabs = [];
      await w.click("#exp"); await waitImg("");
      for (let i = 0; i < 12; i++){      // 打完字按钮会先变灰，等新图画好再接着按；转满一圈时焦点可以落空，但不许落到后面的东西上
        await w.key("Tab", "Tab", 9);
        tabs.push(await w.ev(`(() => { const e = document.activeElement; if (e.matches("input,textarea")) document.execCommand("insertText", false, "x"); return e === document.body ? "空" : (e.closest("#exOv") ? "内 " : "外 ") + (e.id || e.textContent.trim() || e.className || e.tagName); })()`));
        for (let k = 0; k < 60 && await w.ev(`document.querySelector("#exCopy").disabled`); k++) await sleep(40);
      }
      const a2Tab = await a2Json(), byTyped = await w.ev(`document.querySelector("#exBy").value`);
      await w.ev(`Object.assign(AXES.find(x => x.id === "b_aimisi_daniya"), ${origA2})`);

      // 署名刚打完：按钮要先变灰，再亮时已经是最终那张图。换了版式马上打字也一样，画到一半的旧图不许把按钮点亮
      const litFinal = (by, mode) => w.ev(`(async () => {
        const c = document.querySelector("#exCopy"), s = document.querySelector("#exSave"), i = document.querySelector("#exBy"), src = () => document.querySelector("#exShot img")?.src, nap = ms => new Promise(r => setTimeout(r, ms));
        ${mode ? `document.querySelector('#exMode [data-w="${mode}"]').click();` : ""}
        i.value = ${JSON.stringify(by)}; i.dispatchEvent(new Event("input", {bubbles:true}));
        const off = c.disabled && s.disabled, end = performance.now() + 4000; while (c.disabled && performance.now() < end) await nap(10);
        const lit = !c.disabled, first = src(); await nap(900); return {off, lit, same:!!first && first === src()};
      })()`);
      const lit1 = await litFinal("甲", ""), lit2 = await litFinal("乙", "1"), lit3 = await litFinal("", "0"), litOk = r => r.off && r.lit && r.same;
      ok("导出卡片：署名刚打完按钮先变灰，再亮时就是最终那张图", [lit1, lit2, lit3].every(litOk), JSON.stringify([lit1, lit2, lit3]));

      await w.click("#xExp"); await sleep(150);
      await w.key("f", "KeyF", 70); await sleep(150); const a2Typed = await a2Json(); await w.click("#undo"); await sleep(150); const a2Undo = await a2Json();
      ok("导出卡片：Tab 只在窗内转、打字不改后面的轴，关窗后照常能改能点",
        tabs.slice(0, 7).every(t => t.startsWith("内 ")) && !tabs.some(t => t.startsWith("外 ")) && a2Tab === a2Before && /^x+$/.test(byTyped) && a2Typed !== a2Before && a2Undo === a2Before,
        `${tabs.join("、")}；轴${a2Tab === a2Before ? "没变" : "变了"}，署名框=${byTyped}，关窗后能改=${a2Typed !== a2Before} 能撤=${a2Undo === a2Before}`);

      // 恢复当前轴、钩子与存档
      await w.ev(`(() => { if (window.__origCreateObjUrl){ URL.createObjectURL = window.__origCreateObjUrl; delete window.__origCreateObjUrl; delete window.__cardBlobs; } })()`);
      await w.ev(`document.querySelector('[data-id="${curBefore}"]').click()`); await sleep(350);
    }
  }

  // T-M2-2：导入排轴卡片冒烟（测完把轴与当前轴恢复原样，末尾“存档完整”仍是 14 条）
  {
    const curBefore = (await doc()).cur, axesCountBefore = (await doc()).axes.length;
    const impReady = await w.ev(`(() => { const b = document.querySelector("#pick"), f = document.querySelector("#pickFile"); return !!b && !b.disabled && !f; })()`);
    if (!impReady){
      ok("导入卡片：贴新轴卡片还原逐字段一致，存为新轴且不选中轴名", false, "找不到可用的 #pick 或残留了旧 #pickFile");
      ok("导入卡片：同一张再贴提示已有，点按钮打开原轴且轴数不变", false, "导入卡片未实现");
      ok("导入卡片：横版缩到六成存 JPEG 0.5 再贴照样读对", false, "导入卡片未实现");
      ok("导入卡片：选图片走通一次且选完清空可重选", false, "导入卡片未实现");
      ok("导入卡片：无码、码坏、新版 CZ2、非图片四种文案正确且按钮灰", false, "导入卡片未实现");
      ok("导入卡片：有图时贴文字换回输入框解析，文字和图片都有时按文字", false, "导入卡片未实现");
      ok("导入卡片：连贴两张只认后一张，读到一半关窗干净且无残留图地址", false, "导入卡片未实现");
      ok("导入卡片：开窗 Tab/Shift+Tab 不落到后面，弹出菜单能选人打字，关窗后恢复", false, "导入卡片未实现");
      ok("导入卡片：读完无残留 --read-card 进程", false, "导入卡片未实现");
    } else {
      // 跟踪导入期间创建/释放的对象 URL
      await w.ev(`(() => {
        const live = window.__impLiveUrls = new Set();
        const oCreate = URL.createObjectURL.bind(URL), oRevoke = URL.revokeObjectURL.bind(URL);
        window.__impOrigUrl = [oCreate, oRevoke];
        URL.createObjectURL = b => { const u = oCreate(b); live.add(u); return u; };
        URL.revokeObjectURL = u => { live.delete(u); return oRevoke(u); };
      })()`);
      const waitImpDone = async (checkExpr, ms = 8000) => {
        const end = Date.now() + ms;
        while (Date.now() < end){
          const r = await w.ev(checkExpr);
          if (r) return r;
          await sleep(40);
        }
        return null;
      };
      const pasteBlob = (blobExpr, extraText = "") => w.ev(`(async () => {
        const blob = await (${blobExpr});
        const dt = new DataTransfer();
        ${extraText ? `dt.items.add(${JSON.stringify(extraText)}, "text/plain");` : ""}
        if (blob) dt.items.add(new File([blob], "card.png", {type: blob.type || "image/png"}));
        const target = document.activeElement || document.body;
        target.dispatchEvent(new ClipboardEvent("paste", {clipboardData: dt, bubbles: true, cancelable: true}));
      })()`);
      const snapB030 = async tag => {
        const logFile = path.join(data, "import.log");
        const tail = fs.existsSync(logFile) ? fs.readFileSync(logFile, "utf8").split(/\r?\n/).filter(Boolean).slice(-8) : ["(无 import.log)"];
        const procs = readCardProcs().join(",") || "无";
        const vis = await w.ev("document.visibilityState");
        const st = await impState();
        console.log(`B-030留证[${tag}] vis=${vis} read-card=${procs} rows=${st.rows} st=${st.st} pic=${st.picOn} ok=${st.okText}/${st.okDisabled}`);
        console.log(`B-030留证[${tag}] import.log:\n  ${tail.join("\n  ")}`);
      };
      const traceB030 = async (label, okFlag) => {
        if (okFlag) return;
        await snapB030(`${label} 超时即刻`);
        await sleep(6000);
        await snapB030(`${label} 再等6秒`);
      };
      const impState = () => w.ev(`({
        picOn: document.querySelector("#pic").classList.contains("on"),
        txtHidden: document.querySelector("#txt").hidden,
        more: document.querySelector("#more").innerText.trim(),
        resText: document.querySelector("#res").innerText.replace(/\\s+/g, " ").trim(),
        rows: document.querySelectorAll("#res .row").length,
        nm2: document.querySelector("#res .nm2")?.innerText.replace(/\\s+/g, " ").trim() || "",
        st: document.querySelector("#st").innerText.trim(),
        okText: document.querySelector("#okImp").innerText.trim(),
        okDisabled: document.querySelector("#okImp").disabled,
      })`);

      // 1. 现画一张库里没有的新轴并粘贴
      const newAxis = {
        name: "冒烟导入新轴",
        sec: 28,
        team: ["qianxiao", "daniya", "aimisi"],
        open: [
          {c:"qianxiao", a:["E","AAA","R"], x:"协奏满", n:"起手备注"},
          {c:"daniya", a:["变奏","E","R","Q"], x:"合轴", n:""},
        ],
        loop: [
          {c:"aimisi", a:["A3","A4","强E","F","Z"], x:"协奏满", n:"循环备注"},
          {c:"qianxiao", a:["E","长A","Q?"], x:"", n:""},
        ],
      };
      await w.ev(`window.__smokeAxis = ${JSON.stringify(newAxis)}`);
      await w.click("#imp"); await sleep(120);
      await pasteBlob(`cardImage(window.__smokeAxis, {wide:false, note:true, by:"整理：冒烟"}).then(p => p.blob)`);
      const s1 = await waitImpDone(`(() => { const b = document.querySelector("#okImp"); return !b.disabled && document.querySelectorAll("#res .row").length === 4; })()`);
      await traceB030("贴新轴卡片", s1);
      const st1 = await impState();
      if (out) await w.shot(path.join(out, "import.png"));
      await w.click("#okImp");
      let doc1 = await doc(), savedNew = null;
      await until(async () => {
        doc1 = await doc();
        savedNew = doc1.axes.find(x => x.name === "冒烟导入新轴");
        return !!savedNew && doc1.axes.length === axesCountBefore + 1 && doc1.cur === savedNew.id;
      }, 2500);
      const afterSave1 = await w.ev(`(() => {
        const d = document.activeElement, nm = document.querySelector("#nm");
        const selected = d === nm && nm.selectionStart !== nm.selectionEnd;
        const a = AXES.find(x => x.name === "冒烟导入新轴");
        return {selected, active: d?.id || d?.tagName || "", found: a ? {name:a.name, sec:a.sec, src:a.src, team:a.team, open:a.open, loop:a.loop, id:a.id} : null};
      })()`);
      const fieldsMatch = !!savedNew &&
        savedNew.name === newAxis.name && savedNew.sec === newAxis.sec && savedNew.src === "导入" &&
        JSON.stringify(savedNew.team) === JSON.stringify(newAxis.team) &&
        JSON.stringify(savedNew.open) === JSON.stringify(newAxis.open) &&
        JSON.stringify(savedNew.loop) === JSON.stringify(newAxis.loop);
      ok("导入卡片：贴新轴卡片还原逐字段一致，存为新轴且不选中轴名",
        !!s1 && st1.picOn && st1.txtHidden && st1.more === "" && st1.rows === 4 &&
        st1.st === "共 4 段 · 卡片校验无误，完整还原" && st1.okText === "存入轴库" && !st1.okDisabled &&
        fieldsMatch && doc1.axes.length === axesCountBefore + 1 && doc1.cur === savedNew.id && !afterSave1.selected,
        `rows=${st1.rows} st=${st1.st} match=${fieldsMatch} sel=${afterSave1.selected} pic=${st1.picOn} hid=${st1.txtHidden} more=${JSON.stringify(st1.more)} btn=${st1.okText} dis=${st1.okDisabled} n=${doc1.axes.length}/${axesCountBefore + 1} cur=${doc1.cur}/${savedNew?.id}`);

      // 2. 切到另一条轴，再贴同一张：提示已有，点“跳转至该轴”打开它且轴数不变
      await w.ev(`document.querySelector('[data-id="b_aimisi_anna"]').click()`); await sleep(200);
      await w.click("#imp"); await sleep(120);
      await pasteBlob(`cardImage(window.__smokeAxis, {wide:false, note:true, by:"整理：冒烟"}).then(p => p.blob)`);
      const s2 = await waitImpDone(`document.querySelector("#st").innerText.trim() === "轴库已有此轴"`);
      await traceB030("同图复贴", s2);
      const st2 = await impState();
      if (out) await w.shot(path.join(out, "import-have.png"));
      await w.click("#okImp"); await sleep(450);
      const doc2 = await doc();
      ok("导入卡片：同一张再贴提示已有，点按钮打开原轴且轴数不变",
        !!s2 && st2.okText === "跳转至该轴" && !st2.okDisabled &&
        doc2.cur === savedNew?.id && doc2.axes.length === axesCountBefore + 1,
        `st=${st2.st} btn=${st2.okText} cur=${doc2.cur} n=${doc2.axes.length}`);

      // 3. 横版缩到六成（0.6x）存 JPEG 0.5 再贴（含高备注 4px 的 b_aimisi_daniya），照样读对
      await w.click("#imp"); await sleep(120);
      const thumbJpeg = expr => pasteBlob(`(async () => {
        const p = await cardImage(${expr}, {wide:true, note:true});
        const bmp = await createImageBitmap(p.blob);
        const cv = document.createElement("canvas");
        cv.width = Math.round(bmp.width * 0.6); cv.height = Math.round(bmp.height * 0.6);
        const ctx = cv.getContext("2d"); ctx.fillStyle = "#fff"; ctx.fillRect(0, 0, cv.width, cv.height);
        ctx.drawImage(bmp, 0, 0, cv.width, cv.height); bmp.close();
        return new Promise(r => cv.toBlob(r, "image/jpeg", 0.5));
      })()`);
      await thumbJpeg("window.__smokeAxis");
      const s3 = await waitImpDone(`document.querySelector("#st").innerText.trim() === "轴库已有此轴" && document.querySelectorAll("#res .row").length === 4`);
      await traceB030("横版六成新轴", s3);
      await w.click("#clr"); await sleep(80);
      await thumbJpeg(`AXES.find(x => x.id === "b_aimisi_daniya")`);
      const s3a15 = await waitImpDone(`document.querySelector("#st").innerText.trim() === "轴库已有此轴" && document.querySelector("#res .nm2")?.innerText.includes("聚爆标准轴")`);
      await traceB030("横版六成聚爆", s3a15);
      ok("导入卡片：横版缩到六成存 JPEG 0.5 再贴照样读对（含 4px 的 b_aimisi_daniya）", !!s3 && !!s3a15, `新轴=${!!s3} b_aimisi_daniya=${!!s3a15} ${JSON.stringify(await impState())}`);

      // 4. 真实点击“选择图片”按钮（走 Rust 原生 pick_card + CZ_PICK），可连续重选且按钮恢复可用
      await w.click("#clr"); await sleep(100);
      const clickPickWith = async src => { fs.copyFileSync(src, pickFile); await w.click("#pick"); };
      const pickPng = path.join(data, "pick-card.png");
      const pickB64 = await w.ev(`(async () => {
        const p = await cardImage(AXES.find(x => x.id === "b_aimisi_daniya"), {wide:false, note:true});
        const u = new Uint8Array(await p.blob.arrayBuffer());
        let s = ""; for (let i = 0; i < u.length; i += 8192) s += String.fromCharCode(...u.subarray(i, i + 8192));
        return btoa(s);
      })()`);
      fs.writeFileSync(pickPng, Buffer.from(pickB64, "base64"));
      await clickPickWith(pickPng);
      const s4 = await waitImpDone(`document.querySelector("#st").innerText.trim() === "轴库已有此轴" && document.querySelector("#res .nm2")?.innerText.includes("聚爆标准轴")`);
      // 清空后再点一次 #pick，确认重选同一张图依然走通且按钮不锁死
      await w.click("#clr"); await sleep(80);
      await clickPickWith(pickPng);
      const s4Again = await waitImpDone(`document.querySelector("#st").innerText.trim() === "轴库已有此轴" && document.querySelector("#res .nm2")?.innerText.includes("聚爆标准轴")`);
      const pickDis = await w.ev(`document.querySelector("#pick").disabled`);
      ok("导入卡片：选图片走通一次且选完清空可重选", !!s4 && !!s4Again && !pickDis, `first=${!!s4} again=${!!s4Again} dis=${pickDis}`);

      // 5. 四种失败/特殊状态文案各对一次，按钮灰（顺便截 import-none / import-broken / import-newer / import-unreadable / import-reading）
      // 5a. 没有码（临时目录生成 240×160 纯色无字小图，无暗码也无文字，稳定触发本地 OCR 兜底）
      const noQrFile = path.join(data, "no-qr.bmp");
      fs.writeFileSync(noQrFile, mkBmp(240, 160, 43, 45, 48));
      await clickPickWith(noQrFile);
      const sNone = await waitImpDone(`document.querySelector("#res").innerText.includes("未在图片中检测到潮轴卡片码")`);
      const stNone = await impState();
      if (out) await w.shot(path.join(out, "import-none.png"));

      // 5b. 码盖坏但图上有清楚轴文：按 T-P1 4.5 自动转本地识字，直接得到轴且不提二维码
      await pasteBlob(`(async () => {
        const p = await cardImage(AXES.find(x => x.id === "b_aimisi_daniya"), {wide:false, note:true});
        const bmp = await createImageBitmap(p.blob);
        const cv = document.createElement("canvas"); cv.width = bmp.width; cv.height = bmp.height;
        const ctx = cv.getContext("2d", {willReadFrequently:true}); ctx.drawImage(bmp, 0, 0); bmp.close();
        const d = ctx.getImageData(0, 0, cv.width, cv.height).data;
        let x0 = cv.width, x1 = -1, y0 = cv.height, y1 = -1;
        for (let y = 0; y < cv.height; y++) for (let x = 0; x < cv.width; x++){
          const i = (y * cv.width + x) * 4;
          if (d[i] === 241 && d[i + 1] === 242 && d[i + 2] === 244){ if (x < x0) x0 = x; if (x > x1) x1 = x; if (y < y0) y0 = y; if (y > y1) y1 = y; }
        }
        const bw = x1 - x0 + 1, bh = y1 - y0 + 1;
        ctx.fillStyle = "#131416";
        ctx.fillRect(x0 + Math.round(bw * 0.32), y0 + Math.round(bh * 0.32), Math.round(bw * 0.56), Math.round(bh * 0.56));
        return new Promise(r => cv.toBlob(r, "image/png"));
      })()`);
      const sBroken = await waitImpDone(`document.querySelectorAll("#res .row").length > 0 || document.querySelector("#res .fb-box h4")?.innerText?.includes("简体中文识字组件")`, 20000);
      const stBroken = await impState();
      if (out) await w.shot(path.join(out, "import-broken.png"));

      // 5b2. 只有残缺二维码、没有字的图：显示 4.5 写明的兜底框（5b 识出后后面的图会按追加处理，先关再开导入窗）
      await w.click("#xImp"); await sleep(100);
      await w.click("#imp"); await sleep(120);
      await pasteBlob(`(async () => {
        const q = cardQR(await encodeCard(AXES[0])), n = q.size + 8, px = 6, cv = document.createElement("canvas");
        cv.width = n * px; cv.height = n * px;
        const ctx = cv.getContext("2d"); ctx.fillStyle = "#F1F2F4"; ctx.fillRect(0, 0, cv.width, cv.height);
        ctx.fillStyle = "#131416"; q.m.forEach((r, y) => r.forEach((v, x) => { if (v) ctx.fillRect((x + 4) * px, (y + 4) * px, px, px); }));
        ctx.fillRect(Math.round(cv.width * 0.34), Math.round(cv.height * 0.34), Math.round(cv.width * 0.45), Math.round(cv.height * 0.45));
        return new Promise(r => cv.toBlob(r, "image/png"));
      })()`);
      const sBrokenOnly = await waitImpDone(`!!document.querySelector("#res .fb-box")`, 20000);
      const stBrokenOnly = await impState();

      // 5c. CZ2: 新版码（用 cardQR 现画，嵌在卡片底图上便于视觉对照）
      await w.click("#xImp"); await sleep(100);
      await w.click("#imp"); await sleep(120);
      await pasteBlob(`(async () => {
        const p = await cardImage(AXES.find(x => x.id === "b_aimisi_daniya"), {wide:false, note:true, by:"整理：示例署名"});
        const bmp = await createImageBitmap(p.blob);
        const cv = document.createElement("canvas"); cv.width = bmp.width; cv.height = bmp.height;
        const ctx = cv.getContext("2d", {willReadFrequently:true}); ctx.drawImage(bmp, 0, 0); bmp.close();
        const d = ctx.getImageData(0, 0, cv.width, cv.height).data;
        let x0 = cv.width, x1 = -1, y0 = cv.height, y1 = -1;
        for (let y = 0; y < cv.height; y++) for (let x = 0; x < cv.width; x++){
          const i = (y * cv.width + x) * 4;
          if (d[i] === 241 && d[i + 1] === 242 && d[i + 2] === 244){ if (x < x0) x0 = x; if (x > x1) x1 = x; if (y < y0) y0 = y; if (y > y1) y1 = y; }
        }
        const bw = x1 - x0 + 1, bh = y1 - y0 + 1, q = cardQR("CZ2:FUTURE"), n = q.size + 8, px = Math.floor(Math.min(bw, bh) / n);
        const ox = x0 + Math.floor((bw - n * px) / 2), oy = y0 + Math.floor((bh - n * px) / 2);
        ctx.fillStyle = "#F1F2F4"; ctx.fillRect(x0, y0, bw, bh);
        ctx.fillStyle = "#131416";
        q.m.forEach((r, y) => r.forEach((v, x) => { if (v) ctx.fillRect(ox + (x + 4) * px, oy + (y + 4) * px, px, px); }));
        return new Promise(r => cv.toBlob(r, "image/png"));
      })()`);
      const sNewer = await waitImpDone(`document.querySelector("#res").innerText.includes("此卡片由更高版本潮轴生成，当前版本暂不兼容")`);
      const stNewer = await impState();
      if (out) await w.shot(path.join(out, "import-newer.png"));

      // 5d. 不是图片的文件
      await w.click("#xImp"); await sleep(100);
      await w.click("#imp"); await sleep(120);
      const badFile = path.join(data, "not-an-image.png");
      fs.writeFileSync(badFile, "hello not an image", "utf8");
      await clickPickWith(badFile);
      const sUnreadable = await waitImpDone(`document.querySelector("#res").innerText.includes("无法读取该文件，请更换有效的 PNG 或 JPG 图片重试")`);
      const stUnreadable = await impState();
      if (out) await w.shot(path.join(out, "import-unreadable.png"));

      // 5e. 顺带抓一张超过 0.2 秒的“正在读图…”截图（仅在指定截图目录时采集：保持卡片比例放大到 2400 宽并虚化码，让扫图稳定超过 0.2 秒）
      if (out){
        const readingShot = path.join(out, "import-reading.png");
        await pasteBlob(`(async () => {
          const p = await cardImage(AXES.find(x => x.id === "b_aimisi_daniya"), {wide:false, note:true, by:"整理：示例署名"});
          const bmp = await createImageBitmap(p.blob);
          const w = 2400, h = Math.round(bmp.height * (w / bmp.width));
          const cv = document.createElement("canvas"); cv.width = w; cv.height = h;
          const ctx = cv.getContext("2d"); ctx.drawImage(bmp, 0, 0, w, h); bmp.close();
          ctx.fillStyle = "#1D1E20"; ctx.fillRect(Math.round(w * 0.65), Math.round(h * 0.75), Math.round(w * 0.35), Math.round(h * 0.25));
          return new Promise(r => cv.toBlob(r, "image/png"));
        })()`);
        const sawReading = await waitImpDone(`document.querySelector("#res").innerText.includes("正在解析图片…")`, 2500);
        if (sawReading) await w.shot(readingShot);
        await waitImpDone(`!document.querySelector("#res").innerText.includes("正在解析图片…")`, 8000);
      }

      const brokenTextOk = stBroken.resText.includes("简体中文识字组件")
        ? stBroken.okDisabled && stBroken.resText.includes("检测到卡片码，但图片压缩过重导致数据残缺；当前 Windows 未安装“中文（简体）”离线识字语言包，无法在本地识字。")
        : stBroken.rows > 0 && !stBroken.resText.includes("检测到卡片码");
      const brokenOnlyOk = stBrokenOnly.okDisabled && (
        stBrokenOnly.resText.includes("检测到卡片码，但图片压缩过重导致数据残缺。请使用原图后重试。") ||
        stBrokenOnly.resText.includes("检测到卡片码，但图片压缩过重导致数据残缺；当前 Windows 未安装“中文（简体）”离线识字语言包，无法在本地识字。")
      );
      ok("导入卡片：无码、码坏转识字（有字直出/无字兜底）、新版 CZ2、非图片文案正确",
        !!sNone && stNone.okDisabled && stNone.resText.includes("未在图片中检测到潮轴卡片码") && stNone.resText.includes("复制 AI 整理指令（免 Key）") &&
        !!sBroken && brokenTextOk && !!sBrokenOnly && brokenOnlyOk &&
        !!sNewer && stNewer.okDisabled && stNewer.resText.includes("此卡片由更高版本潮轴生成，当前版本暂不兼容。") && stNewer.resText.includes("请升级至最新版后再导入。") &&
        !!sUnreadable && stUnreadable.okDisabled && !stUnreadable.picOn && !stUnreadable.txtHidden && stUnreadable.resText.includes("无法读取该文件，请更换有效的 PNG 或 JPG 图片重试。"),
        `无码=${!!sNone} 码坏有字=${!!sBroken}/${brokenTextOk} 码坏无字=${!!sBrokenOnly}/${brokenOnlyOk} 新版=${!!sNewer} 坏文件=${!!sUnreadable}${!sNone ? " res=" + stNone.resText : ""}`);

      // 6. 有图时贴文字换回输入框并解析；文字和图片都有时按文字
      await clickPickWith(pickPng);
      await waitImpDone(`document.querySelector("#pic").classList.contains("on") && document.querySelectorAll("#res .row").length > 0`);
      await pasteBlob(`null`, "起手\n【守岸人】：E-Q（协奏满）");
      await sleep(150);
      const afterTextOverPic = await impState();
      // 再切回有图，同时贴文字+图片 -> 仍按文字处理
      await clickPickWith(pickPng);
      await waitImpDone(`document.querySelector("#pic").classList.contains("on") && document.querySelectorAll("#res .row").length > 0`);
      await pasteBlob(`cardImage(window.__smokeAxis, {wide:false}).then(p => p.blob)`, "起手\n【离歌】：E-R-Q");
      await sleep(250);
      const afterBoth = await impState();
      ok("导入卡片：有图时贴文字换回输入框解析，文字和图片都有时按文字",
        !afterTextOverPic.picOn && !afterTextOverPic.txtHidden && afterTextOverPic.rows === 1 && afterTextOverPic.resText.includes("守") &&
        !afterBoth.picOn && !afterBoth.txtHidden && afterBoth.rows === 1 && afterBoth.resText.includes("离"),
        `图后贴字=${afterTextOverPic.rows}/${afterTextOverPic.picOn} 图字同贴=${afterBoth.rows}/${afterBoth.picOn}`);

      // 7. 连贴两张只认后一张；读到一半关窗，再开是干净的；关窗后没有活着的图地址
      await pasteBlob(`cardImage(AXES.find(x => x.id === "b_aimisi_daniya"), {wide:false}).then(p => p.blob)`);
      await pasteBlob(`cardImage(window.__smokeAxis, {wide:false}).then(p => p.blob)`);
      const sLast = await waitImpDone(`document.querySelector("#res .nm2")?.innerText.includes("冒烟导入新轴")`);
      await sleep(600);
      const nmAfterWait = await w.ev(`document.querySelector("#res .nm2")?.innerText || ""`);
      // 读到一半关窗
      await pasteBlob(`cardImage(AXES.find(x => x.id === "b_aimisi_daniya"), {wide:false}).then(p => p.blob)`);
      await sleep(20);
      await w.click("#xImp");
      await sleep(900);
      const urlsAfterClose = await w.ev(`window.__impLiveUrls.size`);
      await w.click("#imp"); await sleep(150);
      const reopenedClean = await impState();
      ok("导入卡片：连贴两张只认后一张，读到一半关窗干净且无残留图地址",
        !!sLast && nmAfterWait.includes("冒烟导入新轴") && urlsAfterClose === 0 &&
        !reopenedClean.picOn && !reopenedClean.txtHidden && reopenedClean.rows === 0 && reopenedClean.okDisabled,
        `后一张=${nmAfterWait} 活URL=${urlsAfterClose} 重开干净=${!reopenedClean.picOn && reopenedClean.rows === 0}`);

      // 8. 开窗后 Tab 和 Shift+Tab 各转一整圈不落到后面，打字不改后面的轴；弹出菜单能挑角色能打字；关窗后后面恢复
      await w.click("#xImp"); await sleep(100);
      await w.ev(`document.querySelector('[data-id="b_aimisi_daniya"]').click()`); await sleep(150);
      const a2Snap = () => w.ev(`JSON.stringify((({name, sec, team, open, loop}) => ({name, sec, team, open, loop}))(AXES.find(x => x.id === "b_aimisi_daniya")))`);
      const a2Orig = await a2Snap();
      await w.click("#imp"); await sleep(120);
      const tabFwd = [], tabBack = [];
      for (let i = 0; i < 12; i++){
        await w.key("Tab", "Tab", 9, 0);
        tabFwd.push(await w.ev(`(() => { const e = document.activeElement; return e === document.body ? "空" : (e.closest("#ov") ? "内 " : "外 ") + (e.id || e.textContent.trim() || e.tagName); })()`));
      }
      for (let i = 0; i < 12; i++){
        await w.key("Tab", "Tab", 9, 8);
        tabBack.push(await w.ev(`(() => { const e = document.activeElement; return e === document.body ? "空" : (e.closest("#ov") ? "内 " : "外 ") + (e.id || e.textContent.trim() || e.tagName); })()`));
      }
      await w.key("f", "KeyF", 70); await sleep(100);
      const a2DuringImp = await a2Snap();
      // 弹出菜单里挑角色 + 打字：填一段含未知角色与未知招式的文字
      await w.ev(`(() => { const t = document.querySelector("#txt"); t.value = "起手\\n【未知人】：E-未知招"; t.dispatchEvent(new Event("input", {bubbles:true})); })()`);
      await sleep(120);
      await w.click("#res [data-w]"); await sleep(120);
      const popOpen1 = await w.ev(`document.querySelector("#pop").classList.contains("on") && !document.querySelector("#pop").inert`);
      await w.ev(`(() => { const i = document.querySelector("#pq"); i.focus(); i.value = "守岸人"; i.dispatchEvent(new Event("input", {bubbles:true})); })()`);
      await w.key("Enter", "Enter", 13); await sleep(120);
      const charPicked = await w.ev(`document.querySelector("#res").innerText.includes("守")`);
      await w.click("#res [data-b]"); await sleep(120);
      const popOpen2 = await w.ev(`document.querySelector("#pop").classList.contains("on") && document.querySelectorAll("#pop button").length > 0`);
      await w.ev(`document.querySelector('#pop [data-i="0"]').click()`); await sleep(120);
      const badFixed = await w.ev(`!document.querySelector("#okImp").disabled`);
      await w.click("#xImp"); await sleep(150);
      await w.key("f", "KeyF", 70); await sleep(150);
      const a2AfterClose = await a2Snap();
      await w.click("#undo"); await sleep(150);
      const a2AfterUndo = await a2Snap();
      ok("导入卡片：开窗 Tab/Shift+Tab 不落到后面，弹出菜单能选人打字，关窗后恢复",
        tabFwd.some(t => t.startsWith("内 ")) && !tabFwd.some(t => t.startsWith("外 ")) &&
        tabBack.some(t => t.startsWith("内 ")) && !tabBack.some(t => t.startsWith("外 ")) &&
        a2DuringImp === a2Orig && popOpen1 && charPicked && popOpen2 && badFixed &&
        a2AfterClose !== a2Orig && a2AfterUndo === a2Orig,
        `fwd外=${tabFwd.filter(t => t.startsWith("外 ")).length} back外=${tabBack.filter(t => t.startsWith("外 ")).length} pop=${popOpen1}/${charPicked}/${popOpen2}/${badFixed} 恢复=${a2AfterClose !== a2Orig && a2AfterUndo === a2Orig}`);

      // 9. 没有残留的 --read-card 进程
      await sleep(300);
      const stray = readCardProcs();
      ok("导入卡片：读完无残留 --read-card 进程", stray.length === 0, `残留=${stray.length} 进程=${stray.join(",") || "无"}`);

      // 恢复轴库（删掉冒烟导入新轴）、恢复当前轴与 URL 钩子
      await w.ev(`(() => {
        if (window.__impOrigUrl){ URL.createObjectURL = window.__impOrigUrl[0]; URL.revokeObjectURL = window.__impOrigUrl[1]; delete window.__impOrigUrl; delete window.__impLiveUrls; }
        delete window.__smokeAxis;
        const i = AXES.findIndex(x => x.name === "冒烟导入新轴");
        if (i >= 0) AXES.splice(i, 1);
      })()`);
      await w.ev(`document.querySelector('[data-id="${curBefore}"]').click()`); await sleep(500);
    }
  }

  // T-M2-3：导入确认名字、新简称、读图报错与记录、R-M2-2 五条 NIT 冒烟（测完恢复原样）
  {
    const curBefore = (await doc()).cur, axesCountBefore = (await doc()).axes.length;
    const logPath = path.join(data, "import.log");
    const readLog = () => fs.existsSync(logPath) ? fs.readFileSync(logPath, "utf8").split(/\r?\n/).filter(Boolean) : [];
    const setTxt = t => w.ev(`(() => { const e = document.querySelector("#txt"); e.value = ${JSON.stringify(t)}; e.dispatchEvent(new Event("input", {bubbles:true})); })()`);
    const pasteEmpty = (extraType = "text/html", secret = "SECRET_CLIPBOARD_TOKEN_987") => w.ev(`(() => {
      const dt = new DataTransfer();
      if (${JSON.stringify(extraType)}) dt.setData(${JSON.stringify(extraType)}, ${JSON.stringify(secret)});
      document.activeElement.dispatchEvent(new ClipboardEvent("paste", {clipboardData: dt, bubbles: true, cancelable: true}));
    })()`);
    const pasteFile = blobExpr => w.ev(`(async () => {
      const blob = await (${blobExpr});
      const dt = new DataTransfer();
      dt.items.add(new File([blob], "test.png", {type: blob.type || "image/png"}));
      document.activeElement.dispatchEvent(new ClipboardEvent("paste", {clipboardData: dt, bubbles: true, cancelable: true}));
    })()`);
    const waitExpr = async (expr, ms = 8000) => { const end = Date.now() + ms; while (Date.now() < end){ const v = await w.ev(expr); if (v) return v; await sleep(40); } return null; };

    // 0. 空窗提示（截图 empty.png）
    await w.click("#imp"); await sleep(120);
    const moreEmpty = await w.ev(`document.querySelector("#more").innerText.trim()`);
    if (out) await w.shot(path.join(out, "empty.png"));

    // 1. 贴含 安、岸宝、漂泊者 的文字：确认框 3 行，存不了；逐个点完能存，存档编号正确
    const askTxt = "启动轴\n安：E-AAA-Q（满协奏切人）\n岸宝：E-AAA-Z-Q-R（满协奏切人）\n漂泊者：E-Z-R-Q（合轴切人）\n循环轴\n安：E-AAA-R-Z（满协奏切人）\n岸宝：E-AAA-Q（满协奏切人）\n漂泊者：E-R-Q（满协奏切人）";
    await setTxt(askTxt); await sleep(120);
    const askInit = await w.ev(`({rows:document.querySelectorAll(".ask .q").length, pressed:document.querySelectorAll(".ask button[aria-pressed=true]").length, st:document.querySelector("#st").innerText.trim(), dis:document.querySelector("#okImp").disabled, bads:document.querySelectorAll("#res .bad[data-w]").length})`);
    // 先点“岸宝 -> 守岸人”（对照 ask.png）
    await w.ev(`document.querySelector('.ask .q:nth-of-type(2) button[data-c="shouanren"]').click()`); await sleep(100);
    const askMid = await w.ev(`({st:document.querySelector("#st").innerText.trim(), dis:document.querySelector("#okImp").disabled, bads:document.querySelectorAll("#res .bad[data-w]").length})`);
    if (out) await w.shot(path.join(out, "ask.png"));
    // 再点 安 -> 安可、漂泊者 -> 衍射（对照 asked.png）
    await w.ev(`document.querySelector('.ask .q:nth-of-type(1) button[data-c="anke"]').click()`); await sleep(60);
    await w.ev(`document.querySelector('.ask .q:nth-of-type(3) button[data-c="rover_guang"]').click()`); await sleep(100);
    const askDone = await w.ev(`({st:document.querySelector("#st").innerText.trim(), dis:document.querySelector("#okImp").disabled, bads:document.querySelectorAll("#res .bad[data-w]").length})`);
    if (out) await w.shot(path.join(out, "asked.png"));

    // 2. 改一下左边文字，已点过的仍在；关窗再开是空的
    await setTxt(askTxt + "\n安：E-Q"); await sleep(120);
    const keptAfterEdit = await w.ev(`({st:document.querySelector("#st").innerText.trim(), dis:document.querySelector("#okImp").disabled, cnt0:document.querySelector(".ask .q:nth-of-type(1) .w small").textContent, pressed:document.querySelectorAll(".ask button[aria-pressed=true]").length})`);
    // 真的存一条核对存档编号，再删掉还原
    await setTxt(askTxt); await sleep(100);
    await w.click("#okImp"); await sleep(450);
    const docAsk = await doc();
    const savedAsk = docAsk.axes.find(x => x.id !== curBefore && x.name === "新导入轴" && x.open.length === 3 && x.loop.length === 3 && x.open[0].c === "anke");
    const askIdsOk = !!savedAsk &&
      savedAsk.open.map(g => g.c).join() === "anke,shouanren,rover_guang" &&
      savedAsk.loop.map(g => g.c).join() === "anke,shouanren,rover_guang";
    if (savedAsk){
      await w.ev(`(() => { const i = AXES.findIndex(x => x.id === ${JSON.stringify(savedAsk.id)}); if (i >= 0) AXES.splice(i, 1); })()`);
      await w.ev(`document.querySelector('[data-id="${curBefore}"]').click()`); await sleep(350);
    }
    // 关窗再开确认清空
    await w.click("#imp"); await sleep(120);
    await setTxt(askTxt); await sleep(100);
    const reopenedUnpicked = await w.ev(`({pressed:document.querySelectorAll(".ask button[aria-pressed=true]").length, dis:document.querySelector("#okImp").disabled, st:document.querySelector("#st").innerText.trim()})`);
    ok("导入确认名字：3 行未预选、逐个点完可存、改字保留、关窗清空",
      moreEmpty.includes("识字不准或纯头像图？") && moreEmpty.includes("复制 AI 整理指令") &&
      askInit.rows === 3 && askInit.pressed === 0 && askInit.dis && askInit.bads === 6 && askInit.st === "共 6 段 · 3 处角色待确认" &&
      askMid.dis && askMid.bads === 4 && askMid.st === "共 6 段 · 2 处角色待确认" &&
      !askDone.dis && askDone.bads === 0 && askDone.st === "共 6 段 · 全部解析" &&
      keptAfterEdit.pressed === 3 && !keptAfterEdit.dis && keptAfterEdit.cnt0 === "3 段" &&
      askIdsOk && reopenedUnpicked.pressed === 0 && reopenedUnpicked.dis && reopenedUnpicked.st === "共 6 段 · 3 处角色待确认",
      `init=${JSON.stringify(askInit)} mid=${askMid.st} done=${askDone.st} kept=${JSON.stringify(keptAfterEdit)} ids=${askIdsOk} reopen=${JSON.stringify(reopenedUnpicked)}`);

    // 3. “换别人”选一个人，所有同名段一起变，并作为选中候选显示出来
    await w.ev(`document.querySelector('.ask .q:nth-of-type(1) .oth').click()`); await sleep(100);
    await w.ev(`(() => { const i = document.querySelector("#pq"); i.focus(); i.value = "散华"; i.dispatchEvent(new Event("input", {bubbles:true})); })()`);
    await w.key("Enter", "Enter", 13); await sleep(120);
    const afterOth = await w.ev(`({
      picked: document.querySelector('.ask .q:nth-of-type(1) button[data-c="sanhua"]')?.getAttribute("aria-pressed"),
      rowChars: [...document.querySelectorAll("#res .row .ch")].map(e => e.textContent.trim()),
      st: document.querySelector("#st").innerText.trim()
    })`);
    ok("导入确认名字：换别人选散华，所有同名段一起变并显示为选中候选",
      afterOth.picked === "true" && afterOth.rowChars[0] === "散" && afterOth.rowChars[3] === "散" && afterOth.st === "共 6 段 · 2 处角色待确认",
      JSON.stringify(afterOth));

    // 顺带验证 NIT 3：有字（讲解文字）时点“复制指令交由 AI 整理”，不清掉刚贴的字
    const prose = "① 普攻打满第一层共鸣回路之后立刻放强化升空\n② 落地补一套打到第三段";
    await setTxt(prose); await sleep(100);
    const origClip = await w.ev(`(() => { const o = navigator.clipboard?.writeText; if (navigator.clipboard) navigator.clipboard.writeText = async () => {}; window.__origClipWrite = o; return true; })()`);
    await w.click("#toAI"); await sleep(100);
    const keptProse = await w.ev(`({txt:document.querySelector("#txt").value, more:document.querySelector("#more").innerText.trim()})`);
    await w.ev(`(() => { if (navigator.clipboard && window.__origClipWrite) navigator.clipboard.writeText = window.__origClipWrite; delete window.__origClipWrite; })()`);
    ok("导入确认名字：讲解文字点借 AI 不清掉刚贴的攻略",
      origClip && keptProse.txt === prose && keptProse.more.includes("已复制 AI 整理指令"),
      JSON.stringify(keptProse));

    // 4. 空的粘贴事件显示 nothing.png 的话，并多一行记录；记录里没有剪贴板内容；有内容时不动
    await w.click("#clr"); await sleep(100);
    const logBeforeEmpty = readLog().length;
    await pasteEmpty("text/html", "SECRET_CLIPBOARD_TOKEN_987");
    await sleep(250);
    const nothingText = await w.ev(`document.querySelector("#res").innerText.trim()`);
    if (out) await w.shot(path.join(out, "nothing.png"));
    const logsAfterEmpty = readLog();
    const emptyLine = logsAfterEmpty[logsAfterEmpty.length - 1] || "";
    // 有文字时再贴空的，不动原来内容
    await setTxt("起手\n守岸人：E-Q"); await sleep(100);
    await pasteEmpty("text/html", "SECRET_CLIPBOARD_TOKEN_654");
    await sleep(200);
    const keptWithText = await w.ev(`document.querySelector("#res").innerText.includes("守") && !document.querySelector("#res").innerText.includes("剪贴板中未检测到文字或图片")`);
    ok("导入空粘贴：显示 nothing 文案、新增格式记录且不含剪贴板内容、有字时不动",
      nothingText.includes("剪贴板中未检测到文字或图片。") &&
      nothingText.includes("请右键复制图片后再按 Ctrl+V。") &&
      logsAfterEmpty.length === logBeforeEmpty + 1 &&
      emptyLine.includes("text/html") && !logsAfterEmpty.join("\n").includes("SECRET_CLIPBOARD_TOKEN") &&
      keptWithText,
      `n=${logBeforeEmpty}->${logsAfterEmpty.length} line=${emptyLine} kept=${keptWithText}`);

    // 4b. 网页剪贴板无图时走 Rust 原生剪贴板兜底（CZ_CLIP）且同权限拖入 drop 可直接读码
    await w.click("#clr"); await sleep(80);
    fs.copyFileSync(path.join(data, "pick-card.png"), clipFile);
    await pasteEmpty("", "");
    const sClipFallback = await waitExpr(`document.querySelector("#st").innerText.trim() === "轴库已有此轴" && document.querySelector("#res .nm2")?.innerText.includes("聚爆标准轴")`);
    try { fs.rmSync(clipFile, {force:true}); } catch {}
    await w.click("#clr"); await sleep(80);
    await w.ev(`(async () => {
      const p = await cardImage(AXES.find(x => x.id === "b_aimisi_daniya"), {wide:false, note:true});
      const dt = new DataTransfer();
      dt.items.add(new File([p.blob], "drop-card.png", {type:"image/png"}));
      window.dispatchEvent(new DragEvent("drop", {dataTransfer: dt, bubbles: true, cancelable: true}));
    })()`);
    const sDrop = await waitExpr(`document.querySelector("#st").innerText.trim() === "轴库已有此轴" && document.querySelector("#res .nm2")?.innerText.includes("聚爆标准轴")`);
    ok("导入加固：网页无图时走原生剪贴板兜底，同权限拖入亦可还原", !!sClipFallback && !!sDrop, `clip=${!!sClipFallback} drop=${!!sDrop}`);

    // 5. 让读码命令报错，显示 error.png 的话；没有码的图仍显示原来的话；NIT 5 动作含换行算读不全
    await w.click("#clr"); await sleep(80);
    await w.ev(`(() => {
      window.__origFetch = window.fetch;
      window.__mockReadCard = () => new Response(JSON.stringify({text:"", seen:false, step:0, why:"超时（8 秒）", cancelled:false}), {
        status: 200, headers: {"content-type":"application/json", "Tauri-Response":"ok"}
      });
      window.fetch = async (url, init) => String(url).includes("/read_card") && window.__mockReadCard ? window.__mockReadCard() : window.__origFetch(url, init);
    })()`);
    await pasteFile(`cardImage(AXES.find(x => x.id === "b_aimisi_daniya"), {wide:false, note:true, by:"整理：示例署名"}).then(p => p.blob)`);
    const sErr = await waitExpr(`document.querySelector("#res").innerText.includes("卡片解析异常，请重试。")`);
    const errText = await w.ev(`document.querySelector("#res").innerText.trim()`);
    const errDis = await w.ev(`document.querySelector("#okImp").disabled`);
    if (out) await w.shot(path.join(out, "error.png"));
    // 再测命令本身 reject
    await w.ev(`(() => {
      window.__mockReadCard = () => new Response(JSON.stringify("模拟命令拒绝"), {
        status: 200, headers: {"content-type":"application/json", "Tauri-Response":"error"}
      });
    })()`);
    await pasteFile(`cardImage(AXES.find(x => x.id === "b_aimisi_daniya"), {wide:false}).then(p => p.blob)`);
    const sRej = await waitExpr(`document.querySelector("#res").innerText.includes("模拟命令拒绝")`);
    // 恢复 fetch，测无码图仍显示原来的话
    await w.ev(`(() => { window.fetch = window.__origFetch; delete window.__origFetch; delete window.__mockReadCard; })()`);
    await pasteFile(`(async () => { const c = document.createElement("canvas"); c.width = 200; c.height = 120; const g = c.getContext("2d"); g.fillStyle = "#333"; g.fillRect(0, 0, 200, 120); return new Promise(r => c.toBlob(r, "image/png")); })()`);
    const sStillNone = await waitExpr(`document.querySelector("#res").innerText.includes("未在图片中检测到潮轴卡片码")`);
    // NIT 5：动作里带换行的纯二维码卡片（无正文）转识字后仍进残缺码兜底框，不显示“文件打不开”
    await pasteFile(`(async () => {
      const bad = {name:"换行测试", sec:20, team:["shouanren","changli","daniya"], open:[], loop:[{c:"shouanren", a:["A\\nB"], x:"", n:""}]};
      const code = await encodeCard(bad), q = cardQR(code), n = q.size + 8, px = q.px;
      const cv = document.createElement("canvas"); cv.width = n * px; cv.height = n * px;
      const g = cv.getContext("2d"); g.fillStyle = "#F1F2F4"; g.fillRect(0, 0, cv.width, cv.height); g.fillStyle = "#131416";
      q.m.forEach((r, y) => r.forEach((v, x) => { if (v) g.fillRect((x + 4) * px, (y + 4) * px, px, px); }));
      return new Promise(r => cv.toBlob(r, "image/png"));
    })()`);
    const sNewlineBroken = await waitExpr(`document.querySelector("#res .fb-box")?.innerText?.includes("检测到卡片码，但图片压缩过重导致数据残缺")`, 20000);
    const sNewlineDis = await w.ev(`document.querySelector("#okImp").disabled`);
    ok("导入读码出错：why 与命令拒绝都显示 error 文案、无码仍说没找到码、换行动作转识字进残缺框",
      !!sErr && errDis && errText.includes("超时（8 秒），1080×") && errText.includes("image/png") &&
      !!sRej && !!sStillNone && !!sNewlineBroken && sNewlineDis,
      `err=${!!sErr} rej=${!!sRej} none=${!!sStillNone} nl=${!!sNewlineBroken} dis=${sNewlineDis} txt=${errText.replace(/\n/g, "/")}`);

    // 6. 连贴 6 张难读的图，读码进程同时最多 1 个；关窗后为 0
    await w.ev(`(async () => {
      const cv = document.createElement("canvas"); cv.width = 1600; cv.height = 1600;
      const g = cv.getContext("2d"), im = g.createImageData(1600, 1600), d = im.data;
      let s = 1234567;
      for (let i = 0; i < d.length; i += 4){ s = (s * 1664525 + 1013904223) >>> 0; const v = s >>> 24; d[i] = d[i+1] = d[i+2] = v; d[i+3] = 255; }
      g.putImageData(im, 0, 0);
      window.__noiseBlob = await new Promise(r => cv.toBlob(r, "image/png"));
    })()`);
    let maxProcs = 0;
    for (let k = 0; k < 6; k++){
      await pasteFile(`window.__noiseBlob`);
      await sleep(90);
      maxProcs = Math.max(maxProcs, readCardProcs().length);
    }
    await sleep(180);
    maxProcs = Math.max(maxProcs, readCardProcs().length);
    await w.click("#xImp");
    let endProcs = -1;
    for (let k = 0; k < 15; k++){ await sleep(100); endProcs = readCardProcs().length; if (endProcs === 0) break; }
    await w.ev(`delete window.__noiseBlob`);
    ok("导入并发控制：连贴 6 张难读图读码进程同时最多 1 个，关窗后为 0",
      maxProcs === 1 && endProcs === 0, `最多=${maxProcs} 关窗后=${endProcs}`);

    // 7. 有洛可可的队：提词条、编辑器、导入窗、横竖两种卡片，名字都不压动作、不折行
    const lkAxis = {
      id: "tmp_lk", name: "看简称", sec: 25, src: "示例", def: false,
      team: ["luokeke", "luosela", "sanhua"],
      open: [{c:"luosela", a:["E","长E","R"], x:"合轴", n:""}],
      loop: [
        {c:"luokeke", a:["变奏","长E","Z","R","Q"], x:"协奏满", n:""},
        {c:"luosela", a:["变奏","长E","R","长A","Q"], x:"协奏满", n:""},
        {c:"sanhua", a:["变奏","E","R","Z"], x:"合轴", n:""},
      ],
    };
    const checkRowFn = `const checkRow = (nameSel, actSel, root) => {
      const rows = [...root.querySelectorAll(nameSel)];
      if (!rows.length) return {ok:false, why:"无行"};
      for (const nm of rows){
        const r = nm.getBoundingClientRect();
        const lineEl = nm.closest(".seg,.row,.r0,.rw");
        const act = lineEl?.querySelector(actSel);
        const ar = act?.getBoundingClientRect();
        const range = document.createRange(); range.selectNodeContents(nm);
        const lines = [...range.getClientRects()].filter(x => x.width > 1 && x.height > 1);
        const topY = lines[0]?.top ?? r.top;
        const wrapped = lines.some(x => Math.abs(x.top - topY) > 6);
        if (wrapped) return {ok:false, why:"折行:" + nm.textContent};
        if (ar && r.right > ar.left + 0.5) return {ok:false, why:"压住:" + nm.textContent + " " + r.right.toFixed(1) + ">" + ar.left.toFixed(1)};
      }
      return {ok:true, count:rows.length};
    };`;
    // 导入窗：用真实 UI 填入并校验
    await w.click("#imp"); await sleep(120);
    await setTxt("启动轴\n洛瑟菈：E-长E-R（合轴切人）\n循环轴\n洛可可：变奏-长E-Z-R-Q（满协奏切人）\n洛瑟菈：变奏-长E-R-长A-Q（满协奏切人）\n散华：变奏-E-R-Z（合轴切人）");
    await sleep(160);
    const impCheck = await w.ev(`(() => { ${checkRowFn} return {wideClass:document.querySelector("#res").classList.contains("wide-nick"), ...checkRow("#res .row .ch .c", ".acts .k", document.querySelector("#res"))}; })()`);
    if (out) await w.shot(path.join(out, "nickrows.png"));
    // 点存为新轴进入真实编辑器与预览提词条（并切到洛可可那一段量提词条）
    await w.click("#okImp");
    // 等写盘完成再清理临时轴，避免取到上一次的 cur。
    const lkId = await w.ev('document.querySelector(".ax.on").dataset.id');
    ok("洛可可临时轴已写盘", lkId !== curBefore && await until(async () => (await doc()).cur === lkId, 3000));
    await w.ev(`document.querySelector('.seg[data-i="1"]')?.dispatchEvent(new PointerEvent("pointerdown", {bubbles:true, button:0}))`);
    await sleep(220);
    const edAndStrip = await w.ev(`(async () => {
      ${checkRowFn}
      await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)));
      return {
        edWide: document.querySelector("#rows").classList.contains("wide-nick"),
        ed: checkRow(".seg .ch b", ".acts .k", document.querySelector("#rows")),
        stripWide: document.querySelector("#pv .strip").classList.contains("wide-nick"),
        strip: checkRow(".ln.cur .who b", ".ln.cur .k", document.querySelector("#pv")),
      };
    })()`);
    if (out) await w.shot(path.join(out, "nickeditor.png"));
    // 横竖两种卡片（影子节点内真实量位置）
    const cardRes = await w.ev(`(async () => {
      ${checkRowFn}
      const a = ${JSON.stringify(lkAxis)};
      const checkCard = async wide => {
        const css = cardCSS(), html = await cardHTML(a, {wide}), host = document.createElement("div");
        host.style.cssText = "all:initial;position:fixed;left:-9999px;top:0;visibility:hidden";
        const box = host.attachShadow({mode:"open"}); box.innerHTML = "<style>" + css + "</style>" + html; document.body.append(host);
        try {
          const c = box.querySelector(".card"), im = [...c.querySelectorAll("img")];
          await Promise.all(im.map(i => i.decode().catch(() => {})));
          layCard(c); if (wide) fitWide(c);
          return {wideClass:c.classList.contains("wide-nick"), ...checkRow(".r0 .ch b", ".ln2 .k", c)};
        } finally { host.remove(); }
      };
      const ct = await checkCard(false), cw = await checkCard(true);
      const tImg = ${out ? "await cardImage(a, {wide:false})" : "null"}, wImg = ${out ? "await cardImage(a, {wide:true})" : "null"};
      const toB64 = async blob => { const u = new Uint8Array(await blob.arrayBuffer()); let s = ""; for (let i = 0; i < u.length; i += 8192) s += String.fromCharCode(...u.subarray(i, i + 8192)); return btoa(s); };
      return {ct, cw, tB64: tImg ? await toB64(tImg.blob) : "", wB64: wImg ? await toB64(wImg.blob) : ""};
    })()`);
    if (out){
      fs.writeFileSync(path.join(out, "nickcard.png"), Buffer.from(cardRes.tB64, "base64"));
      fs.writeFileSync(path.join(out, "nickcard-wide.png"), Buffer.from(cardRes.wB64, "base64"));
    }
    const nickRes = {imp:impCheck, ed:edAndStrip.ed, edWide:edAndStrip.edWide, strip:edAndStrip.strip, stripWide:edAndStrip.stripWide, ct:cardRes.ct, cw:cardRes.cw};
    // 清理临时轴并还原 curBefore
    await w.ev(`(() => { const i = AXES.findIndex(x => x.id === ${JSON.stringify(lkId)}); if (i >= 0 && ${JSON.stringify(lkId)} !== ${JSON.stringify(curBefore)}) AXES.splice(i, 1); document.querySelector('[data-id="${curBefore}"]').click(); })()`);
    await sleep(450);
    ok("新简称洛可可：提词条、编辑器、导入窗、横竖卡片都不压动作、不折行",
      nickRes.ed.ok && nickRes.edWide && nickRes.strip.ok && nickRes.stripWide &&
      nickRes.imp.ok && nickRes.imp.wideClass && nickRes.ct.ok && nickRes.ct.wideClass && nickRes.cw.ok && nickRes.cw.wideClass,
      JSON.stringify(nickRes));

    // 确认 import.log 含读图记录字段且不含轴名/码内容
    const allLogs = readLog();
    ok("导入记录：包含时间、来源、类型、字节、宽高、结果、档位、耗时且不含码内容",
      allLogs.some(l => / 选图 \| image\/png \| \d+B \| \d+×\d+ \| 已有 \| 第\d+档 \| \d+ms \| -$/.test(l)) &&
      allLogs.some(l => / 粘贴 \| image\/png \| \d+B \| \d+×\d+ \| 出错 \| - \| \d+ms \| 超时（8 秒）$/.test(l)) &&
      !allLogs.join("\n").includes("CZ1:") && !allLogs.join("\n").includes("冒烟导入新轴"),
      `共 ${allLogs.length} 行，末行=${allLogs[allLogs.length - 1] || ""}`);

    // 确认轴数恢复原样
    ok("清理临时导入轴后恢复原存档数量", await until(async () => (await doc()).axes.length === axesCountBefore, 3000));
  }

  // 这里悬浮窗开着、用的是默认键位。放在靠后处：切来切去不会影响前面那些看焦点的项
  const keys = ["Delete", "F9", "Ctrl+F9", "F10", "End"], held = () => JSON.parse(py("taken=" + keys.join(",")));
  py("front=game"); await sleep(300); let h = held(); ok("游戏在前时五个快捷键都占住了", h.length === keys.length, "占住 " + h.join(" ") + " 前台 " + info().front);
  py("front=main"); await sleep(300); h = held(); ok("切到工作台后全部放开", !h.length, "还占着 " + h.join(" ") + " 前台 " + info().front);

  // 同队多套轴：工作台右键“设为默认” + 左栏默认徽标 + 游戏内快捷键（cycle）轮切同队轴并同步工作台
  {
    const baseLen = (await doc()).axes.length, prevCur = (await doc()).cur;
    await w.click("[data-v=vEdit]"); await sleep(100);
    await w.click(`[data-id="b_katixiya_xiaqian"]`); await sleep(200);
    // 右键自带卡夏千轴 -> 创建副本
    await w.ev(`document.querySelector('[data-id="b_katixiya_xiaqian"]').dispatchEvent(new MouseEvent("contextmenu", {bubbles:true, cancelable:true, clientX:80, clientY:120}))`);
    await sleep(120);
    await w.ev(`[...document.querySelectorAll("#pop > button")].find(b => b.textContent.trim() === "创建副本")?.click()`);
    await sleep(250);
    const copyId = (await doc()).cur;
    const beforeSet = await w.ev(`({rows:[...document.querySelectorAll("#lib .ax")].filter(e => e.dataset.id === "b_katixiya_xiaqian" || e.dataset.id === ${JSON.stringify(copyId)}).map(e => ({id:e.dataset.id, sub:e.classList.contains("sub"), def:!!e.querySelector(".def")}))})`);
    // 右键副本 -> 设为默认
    await w.ev(`document.querySelector('[data-id="${copyId}"]').dispatchEvent(new MouseEvent("contextmenu", {bubbles:true, cancelable:true, clientX:80, clientY:160}))`);
    await sleep(120);
    const hasSetDefBtn = await w.ev(`[...document.querySelectorAll("#pop > button")].some(b => b.textContent.trim() === "设为默认")`);
    await w.ev(`[...document.querySelectorAll("#pop > button")].find(b => b.textContent.trim() === "设为默认")?.click()`);
    await sleep(250);
    const afterSet = await w.ev(`({rows:[...document.querySelectorAll("#lib .ax")].filter(e => e.dataset.id === "b_katixiya_xiaqian" || e.dataset.id === ${JSON.stringify(copyId)}).map(e => ({id:e.dataset.id, sub:e.classList.contains("sub"), def:!!e.querySelector(".def")}))})`);
    if (out) await w.shot(path.join(out, "multi-axis-default.png"));
    // 游戏内按 cycle 快捷键切回自带卡夏千轴，验证工作台自动同步
    py("front=game"); await sleep(300);
    await act("cycle"); await sleep(500);
    const afterCycleCur = (await doc()).cur;
    py("front=main"); await sleep(200);
    // 清理临时副本并把自带卡夏千还原为默认
    await w.ev(`document.querySelector('[data-id="${copyId}"]').dispatchEvent(new MouseEvent("contextmenu", {bubbles:true, cancelable:true, clientX:80, clientY:160}))`);
    await sleep(100);
    await w.ev(`[...document.querySelectorAll("#pop > button")].find(b => b.textContent.trim() === "删除")?.click()`);
    await sleep(250);
    const restored = await doc();
    const kxqRestoredDef = !!restored.axes.find(a => a.id === "b_katixiya_xiaqian")?.def;
    await w.click(`[data-id="${prevCur}"]`); await sleep(200);
    const multiOk = copyId !== "b_katixiya_xiaqian" && hasSetDefBtn &&
      beforeSet.rows[0]?.id === "b_katixiya_xiaqian" && beforeSet.rows[0]?.def &&
      afterSet.rows[0]?.id === copyId && !afterSet.rows[0]?.sub && afterSet.rows[0]?.def &&
      afterSet.rows[1]?.id === "b_katixiya_xiaqian" && afterSet.rows[1]?.sub && !afterSet.rows[1]?.def &&
      afterCycleCur === "b_katixiya_xiaqian" &&
      restored.axes.length === baseLen && kxqRestoredDef;
    ok("同队多套轴：右键设为默认置顶标徽、游戏内快捷键轮切并同步、删后自动补回默认", multiOk,
      JSON.stringify({copyId, hasSetDefBtn, beforeSet, afterSet, afterCycleCur, len:restored.axes.length, kxqRestoredDef}));
  }

  // ReShade 插件版：继续用当前假插件验证逐帧换段、淡出不重发、静止不发、调位新位置、无雾、断连不回外置窗
  py("front=game"); await sleep(500); const view = (await doc()).view;
  const s0 = read();
  await act("next"); await sleep(400); const turned = read(out && path.join(out, "plug-next.png")); ok("往后翻，只发 1 张图且带动画表", turned.image - s0.image === 1 && (turned.move?.count || 0) > 0 && turned.hash !== s0.hash, `发了 ${turned.image - s0.image} 张，动画小图 ${turned.move?.count ?? 0}`);
  await act("show"); await sleep(300); const off = read(); ok("按显示隐藏：不透明度逐步到 0，图不重发", off.opacity === 0 && off.image === turned.image && off.seq - turned.seq >= 8, `不透明度 ${off.opacity} 图 ${turned.image} → ${off.image}，分 ${(off.seq - turned.seq)/2} 步`);
  await act("show"); await sleep(2600); const still = read(); await sleep(1000); const later = read(); ok("显示回来后静止 1 秒，一点不发", still.opacity === 1 && later.seq === still.seq, `序号 ${still.seq} → ${later.seq}`);
  await act("edit"); await sleep(900); i = info(); ok("调整位置：自己的窗口出来能点到，插件那份藏起", i.visible && !(i.ex & 0x20) && i.rect.join() === "200,100,1600,1000" && i.front === "overlay" && read().opacity === 0, `可见 ${i.visible} ${i.rect.join()} 前台 ${i.front}`);
  const dpr = await o.ev("devicePixelRatio"); await drag(100, -120); await o.key("Enter", "Enter", 13); await sleep(900); i = info(); const set = read();
  ok("调整完收起窗口，图停在新位置", !i.visible && i.front === "game" && set.opacity === 1 && Math.abs(set.x - still.x - 100*dpr) <= 3 && Math.abs(set.y - still.y + 120*dpr) <= 3, `可见 ${i.visible} 前台 ${i.front} 图 ${still.x},${still.y} → ${set.x},${set.y}（缩放 ${dpr}）`);
  await w.call("put", {key:"view", value:{...(await doc()).view, scrim:0}}); await sleep(700); const bare = read(); ok("底衬调到 0：没有雾，只剩文字", bare.dim === 0 && bare.fog === 0 && bare.ink > 1000, `压暗 ${bare.dim} 雾 ${bare.fog} 墨 ${bare.ink}`);
  beat.kill(); beat = null; const gone3 = Date.now(), dropped = await until(async () => !(await load()).env.plug, 2000), took3 = Date.now() - gone3; await sleep(500); i = info();
  ok("心跳停了 2 秒内断开：外置窗不露面、不开截屏", dropped && !i.visible && !(await load()).env.plug && read().opacity === 0, `${took3}ms vis=${i.visible}`);
  await w.call("put", {key:"view", value:view}); py("front=main"); await sleep(600);

  // T-P4：悬浮窗页雾面预览（两层雾、隐网页底衬、换轴重算、拖动不重算）、键鼠/手柄界面切换、避让区差异、游戏内调位同步
  {
    const readZones = pg => pg.ev(`(() => Object.fromEntries([...document.querySelectorAll(".zone")].map(e => [e.textContent.trim(), [parseFloat(e.style.left), parseFloat(e.style.top), parseFloat(e.style.width), parseFloat(e.style.height)].map(Math.round).join()])))()`);
    const readStageWH = pg => pg.ev(`(() => { const st = document.querySelector(".stage"); return [st.offsetWidth, st.offsetHeight]; })()`);
    const readFog = () => w.ev(`(() => { const s = document.querySelector("#cv .strip"), f = s?.querySelector(".fog"), soft = f?.querySelector("i.soft"), dark = f?.querySelector("i.dark"); return {fogged:!!s?.classList.contains("fogged"), beforeDisplay:s ? getComputedStyle(s, "::before").display : "", layers:f ? f.children.length : 0, gen:f?.dataset.gen || "", softMask:soft?.style.webkitMaskImage || soft?.style.maskImage || "", darkMask:dark?.style.webkitMaskImage || dark?.style.maskImage || "", darkOp:dark?.style.opacity || ""}; })()`);
    const waitFog = async (pred, ms = 4000) => { const end = Date.now() + ms; while (Date.now() < end){ const f = await readFog(); if (pred(f)) return f; await sleep(50); } return readFog(); };
    const cleanView = {...view, pos:{dock:"keys"}, lines:"auto", note:false, size:1, scrim:.6, hud:"key"};
    await o.call("put", {key:"view", value:cleanView});
    await w.click("[data-v=vOv]");
    const fog1 = await waitFog(f => f.fogged && f.layers === 2 && f.softMask.startsWith("url("));
    if (out) await w.shot(path.join(out, "vOv-key.png"));
    const curBeforeFog = (await doc()).cur;
    const altAxisId = await w.ev(`(() => { const cur = AXES.find(a => a.id === ${JSON.stringify(curBeforeFog)}); return AXES.find(a => a.id !== ${JSON.stringify(curBeforeFog)} && (a.team.length === 1) !== (cur?.team.length === 1))?.id || AXES.find(a => a.id !== ${JSON.stringify(curBeforeFog)})?.id; })()`);
    await o.call("put", {key:"cur", value:altAxisId});
    const fog2 = await waitFog(f => f.layers === 2 && f.gen !== fog1.gen && f.softMask !== fog1.softMask);
    await o.call("put", {key:"cur", value:curBeforeFog});
    const fog3 = await waitFog(f => f.layers === 2 && f.gen !== fog2.gen && f.softMask.startsWith("url("));
    const dragPts = await w.ev(`(() => { const r = document.querySelector("#cv .strip").getBoundingClientRect(); return [r.left + 40, r.top + 20]; })()`);
    await w.mouse("mousePressed", dragPts[0], dragPts[1]);
    await w.mouse("mouseMoved", dragPts[0] - 90, dragPts[1] - 60);
    await w.mouse("mouseReleased", dragPts[0] - 90, dragPts[1] - 60);
    const dragMoved = await w.ev(`(() => { const r = document.querySelector("#cv .strip").getBoundingClientRect(); return Math.hypot((r.left + 40) - ${dragPts[0]}, (r.top + 20) - ${dragPts[1]}) > 40; })()`);
    await sleep(1000);
    const fogAfterDrag = await readFog();
    ok("T-P4 雾面预览：两层雾且隐网页底衬，换轴蒙版变化，拖动 1 秒内不重算",
      fog1.fogged && fog1.beforeDisplay === "none" && fog1.layers === 2 && fog1.darkOp === "0.5" &&
      fog2.layers === 2 && fog2.softMask !== fog1.softMask && dragMoved &&
      fogAfterDrag.gen === fog3.gen && fogAfterDrag.softMask === fog3.softMask,
      `fog1=${fog1.layers}/${fog1.beforeDisplay}/${fog1.darkOp} changed=${fog2.softMask !== fog1.softMask} moved=${dragMoved} dragGen=${fog3.gen}->${fogAfterDrag.gen}`);

    // 同一位置：放在 (W-490, H-260) 附近、单段，手柄报“技能键”，键鼠不报
    const [cvW, cvH] = await readStageWH(w);
    const overlapPos = {dx:Math.round(cvW/2 - 320), by:113};
    await o.call("put", {key:"view", value:{...cleanView, lines:1, pos:overlapPos, hud:"key"}}); await sleep(200);
    const capKey = await text("#cvcap");
    await w.click("#hudsw [data-h=pad]"); await sleep(250);
    const capPad = await text("#cvcap");
    const padSaved = await until(() => { try { return JSON.parse(fs.readFileSync(path.join(data, "data.json"), "utf8")).view?.hud === "pad"; } catch { return false; } }, 2000);
    const cvZonesPad = await readZones(w);
    ok("T-P4 两种界面避让区与遮挡提醒：同位置手柄报技能键、键鼠不报，切换即落盘",
      padSaved && !capKey.includes("技能键") && capPad.includes("技能键") &&
      cvZonesPad["队伍栏"] === `${cvW - 204},187,164,381` && cvZonesPad["技能键"] === `${cvW - 490},${cvH - 290},428,264`,
      `key=${capKey} pad=${capPad} saved=${padSaved} padZones=${cvZonesPad["队伍栏"]}|${cvZonesPad["技能键"]}`);

    // 恢复默认位拍手柄定稿图，再进游戏内调位核对手柄避让区与实时同步
    await o.call("put", {key:"view", value:{...cleanView, hud:"pad"}}); await sleep(250);
    if (out) await w.shot(path.join(out, "vOv-pad.png"));
    py("front=game"); await sleep(200);
    await act("edit");
    await until(() => o.ev(`!!document.querySelector(".strip.edit")`), 3000);
    const [ovW, ovH] = await readStageWH(o);
    const ovZonesPad = await readZones(o);
    await w.call("put", {key:"view", value:{...cleanView, hud:"key"}}); await sleep(250);
    const ovZonesKey = await readZones(o);
    await w.call("put", {key:"view", value:{...cleanView, hud:"pad"}}); await sleep(250);
    await o.key("Enter", "Enter", 13); await sleep(500);
    py("front=main"); await sleep(250);
    ok("T-P4 游戏内调位按 view.hud 画避让区并跟随工作台切换",
      ovZonesPad["队伍栏"] === `${ovW - 204},187,164,381` && ovZonesPad["技能键"] === `${ovW - 490},${ovH - 290},428,264` &&
      ovZonesKey["队伍栏"] === `${ovW - 192},200,122,360` && ovZonesKey["技能键"] === `${ovW - 490},${ovH - 150},428,128`,
      `pad=${ovZonesPad["队伍栏"]}|${ovZonesPad["技能键"]} key=${ovZonesKey["队伍栏"]}|${ovZonesKey["技能键"]}`);
  }

  if (!(await load()).env.found) throw new Error("假窗口到点");
  py("move=100,60,1280,720"); await sleep(1000); const movedEnv = (await load()).env; if (!movedEnv.found) throw new Error("假窗口到点"); ok("游戏窗口移动缩小，后台尺寸跟着走且外置窗不露面", movedEnv.area.x === 100 && movedEnv.area.y === 60 && movedEnv.area.w === 1280 && movedEnv.area.h === 720 && !info().visible, JSON.stringify(movedEnv));
  py("close"); await sleep(1000); const end = (await w.call("load")).env; ok("游戏关了，悬浮窗跟着关", !info().visible && !end.live, `可见 ${info().visible} 后台 ${JSON.stringify(end)}`);

  // 认队换轴：再开一个假窗口并挂插件模拟画面（老板手柄界面实机截图：心、漂泊者、穗穗）
  game2 = spawnGame([path.join(root, "_collab/golden/m0-ui-v3/assets/scene-pad.jpg"), "200", "100", "1600", "900", "300"]); await sleep(900);
  beat = await startBeat(1600, 900, 240, path.join(root, "_collab/golden/m0-ui-v3/assets/scene-pad.jpg"));
  await until(async () => (await load()).env.plug, 2500);
  await w.click("[data-v=vOv]"); const before = await text("#seen"); await act("show"); const from = Date.now(); py("front=game");

  const swapped = await until(async () => { return (await doc()).cur === "b_xin_leisui"; }, 5000), took = Date.now() - from; await sleep(700);
  ok("插件认出队伍，5 秒内换到这队的轴且不截屏", swapped && /穗/.test(await cur()), `${took}ms ${await cur()} 认到 ${JSON.stringify((await load()).team)}`);
  const seen = await text("#seen"), name = await w.ev(`document.querySelector("#nm").value`); ok("工作台“当前阵容”是心、漂泊者、穗穗，轴也跟着切过去", before === "进入游戏后自动识别" && seen === "心 漂泊者 穗穗" && name === "电磁标准轴", `${before} → ${seen}，当前 ${name}`);
  if (out) await w.shot(path.join(out, "workbench.png"));
  await w.click("#auto"); await sleep(900); const stop0a = party().ask; await sleep(1200); const stop0b = party().ask;
  ok("关掉自动认队开关就停止问图", stop0a === stop0b && (await doc()).auto?.team === false, `ask ${stop0a} → ${stop0b}`);
  await w.click("#auto"); const reopened = await until(async () => { const s = await load(); return s.env.plug && !!s.team; }, 5000); py("front=main"); await sleep(700); const pStopA = party().ask; await sleep(900); const pStopB = party().ask;
  ok("切到工作台后停止问图与截屏", reopened && pStopA === pStopB, `重开后又认到 ${reopened} ask ${pStopA} → ${pStopB}`);
  // 没有轴的队：假画面里换不出来，直接给两个窗口发一次认队事件
  const tellTeam = async t => { await o.ev(`window.__TAURI__.event.emit("team", ${JSON.stringify(t)})`); await sleep(300); }, msg = () => o.ev(`[document.querySelector(".strip").classList.contains("has-msg"), document.querySelector(".strip").classList.contains("off"), document.querySelector(".strip .msg").innerText.replace(/\\s+/g, " ")]`);
  await tellTeam(["jingran", "xin", "rover"]); const hint5 = await msg(); await sleep(5000); const folded = await msg(); await tellTeam(["xin", "rover", "suisui"]); const shownAgain = await msg();
  ok("没有这队的轴就提示，5 秒后收起，换回来再露出", hint5[0] && !hint5[1] && /当前配队暂无轴/.test(hint5[2]) && folded[1] && !shownAgain[0] && !shownAgain[1] && (await doc()).cur === "b_xin_leisui", `${hint5[2]} 收起 ${folded[1]}`);
  // B-026
  const noAxis = m => m[0] && !m[1] && /当前配队暂无轴/.test(m[2]);
  await tellTeam(["anna","suoming","moning"]); const trial = await msg();
  await act("next"); const afterNext = await msg(); await sleep(5000);
  const expired = await msg(); await act("show"); await act("show"); const reopenedTrial = await msg();
  ok("B-026 翻段不抹提示", noAxis(trial) && noAxis(afterNext), JSON.stringify(afterNext));
  ok("B-026 五秒收起，重开仍提示", expired[1] && noAxis(reopenedTrial), JSON.stringify(reopenedTrial));
  await w.ev('document.querySelector("[data-id=b_aimisi_anna]").click()'); await sleep(1900);
  const manual = await msg(); await act("show"); await act("show"); await sleep(1600);
  const manualAgain = await msg(), manualDoc = await doc(), manualId = manualDoc.cur;
  await tellTeam(["jingran","xin","rover"]);
  ok("B-026 手选跨显隐保留，换队失效", !manual[0] && !manual[1] && !manualAgain[0] && !manualAgain[1] && manualId === "b_aimisi_anna" && manualDoc.pick?.id === manualId && manualDoc.pick.team.join() === "anna,suoming,moning" && noAxis(await msg()));
  // B-026 end
  // B-028：在心雷穗队时选中另一队的轴，再发那一队时显示新轴且能翻段
  {
    const savedAxes = (await doc()).axes;
    const chunAxis = {id:"test_b028", name:"椿队临时轴", sec:25, src:"导入", team:["chun","danjin","taoqi"], open:[], loop:[{c:"chun",a:["E"],x:"",n:""},{c:"danjin",a:["Q"],x:"",n:""}]};
    await tellTeam(["xin","rover","suisui"]); await sleep(400);
    await w.call("put", {key:"axes", value:[...savedAxes, chunAxis]});
    await w.call("put", {key:"cur", value:"test_b028"});
    await sleep(400);
    const b28Hint = await msg();
    await act("next");
    const b28HintAfterNext = await msg();
    await tellTeam(["chun","danjin","taoqi"]); await sleep(1700);
    const b28Shown = await cur(), b28Msg = await msg();
    await act("next");
    const b28Flipped = await cur();
    ok("B-028 选中他队轴后换到该队，显示新轴且能翻段",
      noAxis(b28Hint) && noAxis(b28HintAfterNext) && !b28Msg[0] && !b28Msg[1] && /椿/.test(b28Shown) && /丹/.test(b28Flipped),
      `提示=${JSON.stringify(b28Hint)} 翻段提示=${JSON.stringify(b28HintAfterNext)} 换队后=${b28Shown} 翻段后=${b28Flipped}`);
    await tellTeam(["xin","rover","suisui"]);
    await w.call("put", {key:"axes", value:savedAxes});
    await sleep(400);
  }
  {
    const emit = (name, value) => o.ev(`window.__TAURI__.event.emit(${JSON.stringify(name)},${JSON.stringify(value)})`);
    await tellTeam(["katixiya"]); await sleep(2000);
    const soloRows = () => o.ev('document.querySelector(".strip .solo")?.outerHTML || ""');
    const beforeSolo = await soloRows(), beforeImage = read().image;
    await emit("field", {slot:1,moved:true}); await emit("gap","restart"); await act("next"); await sleep(400);
    ok("卡提单人四段铺开，切人、重开和翻段不动也不重发", (await doc()).cur === "b_katixiya_solo" &&
      (beforeSolo.match(/class="sr/g) || []).length === 4 && beforeSolo === await soloRows() && !(await msg())[0] && read().image === beforeImage);
    const savedAxes = (await doc()).axes, team = ["xin","suisui"];
    const duoAxis = {id:"test_duo",name:"双人",team,open:[],loop:team.map(c => ({c,a:["E"],x:"",n:""}))};
    await w.call("put",{key:"axes",value:[...savedAxes,duoAxis]});
    await tellTeam(team); await sleep(1600);
    await emit("field",{slot:1,moved:false}); await sleep(150);
    const fromDuo = await cur(); await emit("field",{slot:2,moved:true,dt:4}); await sleep(400);
    ok("双人队切人滚动", (await doc()).cur === "test_duo" && /心/.test(fromDuo) && /穗/.test(await cur()), fromDuo + " → " + await cur());
    await tellTeam(["xin","rover","suisui"]);
    await w.call("put",{key:"axes",value:savedAxes});
    // B-029：单人轴与三人轴快速切换，无网页报错，停下后插件里的图就是最后那条轴且发图循环存活
    {
      async function stableImage(){
        await sleep(2100);
        let last = read();
        for (let n = 0; n < 10; n++){
          await sleep(150);
          const current = read();
          if (last.hash === current.hash && last.ink === current.ink) return current;
          last = current;
        }
        throw new Error("B-029 标题淡出后图仍未稳定");
      }
      const prevErrs = o.errors.length, prevAuto = (await doc()).auto || {team:true, follow:true};
      await w.call("put", {key:"auto", value:{...prevAuto, team:false}}); await sleep(150);
      await emit("put", {from:"main", key:"cur", value:"b_katixiya_solo"});
      const soloSz = await stableImage();
      await emit("put", {from:"main", key:"cur", value:"b_aimisi_daniya"});
      const trioSz = await stableImage();
      await o.ev(`(async () => {
        const ids = ["b_katixiya_solo", "b_aimisi_daniya"], nap = ms => new Promise(r => setTimeout(r, ms));
        for (let r = 0; r < 2; r++){
          for (let i = 0; i < 30; i++){
            window.__TAURI__.event.emit("put", {from:"main", key:"cur", value:ids[i % 2]});
            await nap(r === 0 ? 2 : (i % 5) * 4);
          }
          await nap(60);
        }
        window.__TAURI__.event.emit("put", {from:"main", key:"cur", value:"b_katixiya_solo"});
      })()`);
      const endSolo = await stableImage();
      await emit("put", {from:"main", key:"cur", value:"b_aimisi_daniya"});
      const endTrio = await stableImage();
      const newErrs = o.errors.slice(prevErrs);
      ok("B-029 单人与三人快速切换：无网页报错，停下后插件图是最后那条轴",
        !newErrs.length && soloSz.ink > 0 && trioSz.ink > 0 &&
        (soloSz.w !== trioSz.w || soloSz.h !== trioSz.h) &&
        endSolo.w === soloSz.w && endSolo.h === soloSz.h && endSolo.hash === soloSz.hash && endSolo.ink === soloSz.ink &&
        endTrio.w === trioSz.w && endTrio.h === trioSz.h && endTrio.hash === trioSz.hash && endTrio.ink === trioSz.ink,
        `solo=${soloSz.w}x${soloSz.h} trio=${trioSz.w}x${trioSz.h} end=${endSolo.w}x${endSolo.h}/${endTrio.w}x${endTrio.h} errs=${newErrs.join(" / ")}`);
      await w.call("put", {key:"auto", value:prevAuto});
      await w.call("put", {key:"cur", value:"b_xin_leisui"});
      await tellTeam(["xin","rover","suisui"]); await sleep(400);
    }
  }
  // 有人没认出：提示，5 秒后收起；工作台那一格写“没认出”。只认出两个人、这两人又只在一队里：直接换过去
  const curId = async () => (await doc()).cur;
  await w.ev(`document.querySelector('[data-id="b_aimisi_anna"]').click()`); await sleep(600);
  await tellTeam(["chun", null, "zhezhi"]); const miss = await msg(), cell = await text("#seen"); if (out) await w.shot(path.join(out, "workbench-unknown.png"));
  await sleep(5000); const missFolded = await msg(); await tellTeam([null, null, "zhezhi"]); const miss2 = await msg();
  ok("有人没认出就提示，5 秒后收起，工作台写未识别", miss[0] && !miss[1] && /^2 号位未识别 ?请在工作台手动选轴$/.test(miss[2]) && missFolded[1] && /^1、2 号位/.test(miss2[2]) && !miss2[1] && cell === "椿 未识别 折枝" && await curId() === "b_aimisi_anna", `${miss[2]} / ${miss2[2]} / ${cell} 收起 ${missFolded[1]}`);
  await tellTeam(null); await tellTeam([null, "xin", "suisui"]); const guessed = await msg();
  ok("只认出两个人，含这两人的只有一队：换到那队的轴", await curId() === "b_xin_leisui" && !/未识别/.test(guessed[2]) && !guessed[1], `${await curId()} ${guessed[2]}`);
  await tellTeam(["xin", "rover", "suisui"]); await tellTeam(["chun", null, "zhezhi"]); await sleep(5200); const missHidden = await msg(); await tellTeam(["xin", "rover", "suisui"]); const backShown = await msg();
  ok("报过没认出来收起后，再收到原队，提词条回来", missHidden[1] && !backShown[0] && !backShown[1] && await curId() === "b_xin_leisui", `收起 ${missHidden[1]} 回来 ${!backShown[1]} 提示 ${backShown[0]}`);

  // 插件模式下认队：验证 ask 区域与关着自动认队不问图
  beat.kill(); beat = null; await sleep(1300);
  await w.ev(`document.querySelector('[data-id="b_aimisi_anna"]').click()`); await sleep(400); await w.click("#auto"); await sleep(500);
  beat = await startBeat(1600, 900, 120, path.join(root, "_collab/golden/m0-ui-v3/assets/scene-pad.jpg"));
  py("front=game"); await sleep(1500); const quiet = party(), blind = (await load()).team; await w.click("#auto"); const from3 = Date.now();
  const viaPlug = await until(async () => { return await curId() === "b_xin_leisui"; }, 5000), took4 = Date.now() - from3, asked = party(); await sleep(300);
  ok("插件模式：问插件要画面，5 秒内换到这队的轴，全程不截屏", viaPlug && (await load()).env.plug && !info().visible && asked.want.join() === "1408,117,167,367" && (await load()).team?.join() === "xin,rover,suisui", `${took4}ms 问了 ${asked.ask - quiet.ask} 次 要 ${asked.want.join()}`);
  await w.click("#auto"); await sleep(1200); const stop1 = party(); await sleep(2500); const stop2 = party();
  ok("关着自动认队，一块都不要", blind === null && quiet.ask === quiet.got && stop1.ask === stop2.ask && stop1.ask > quiet.ask, `关着时 ${stop1.ask} → ${stop2.ask}`);
  await w.click("#auto"); beat.kill(); beat = null; await sleep(1200);

  // T-M4-2 A+B：插件模式下运行中换画面，验证换队不跳段、切人跟轴（<=500ms）、重开回起手、短黑不误判、关跟轴降频不动
  const liveDir = path.join(root, "_collab/reference/party-live"), livePadDir = path.join(root, "_collab/reference/party-live-pad"), fewDir = path.join(root, "_collab/reference/party-few");
  const beat2 = spawn("python", ["-I", plugPy, "beat", "1600", "900", "260"], {env, stdio:["pipe", "pipe", "ignore"]});
  beat = beat2;
  const beatLines = []; beat2.stdout.setEncoding("utf8"); beat2.stdout.on("data", s => beatLines.push(...s.split(/\r?\n/).filter(Boolean)));
  const waitBeatLine = async want => { const end = Date.now() + 4000; while (Date.now() < end){ const i = beatLines.indexOf(want); if (i >= 0){ beatLines.splice(0, i + 1); return true; } await sleep(15); } return false; };
  await waitBeatLine("beating");
  const sendBeat = async (cmd, want = "swapped") => { beatLines.length = 0; beat2.stdin.write(cmd + "\n"); if (!await waitBeatLine(want)) throw new Error("假插件超时 " + cmd); };
  const swapTo = cmd => sendBeat(cmd, "swapped");
  const stripPq = (name, dir = liveDir) => swapTo("strip_pq " + path.join(dir, name));


  // 回归（R-M4-2 BLOCKER 1）：旧队 3 号在场 -> 换到心雷穗队且 1 号在场 -> 再切 3 号穗穗，应停在“起手 穗”，不可跳成“循环 穗”
  await stripPq("aimisi-linnai-moning_3_064917.png", livePadDir); py("front=game");
  const onOldTeam = await until(async () => { const s = await load(); return s.team?.join() === "aimisi,linnai,moning" && s.field === 3; }, 8000);
  await stripPq("xin-rover-suisui_1_000.png");
  const onNewTeam1 = await until(async () => { const s = await load(); return s.doc.cur === "b_xin_leisui" && s.field === 1; }, 8000);
  await stripPq("xin-rover-suisui_3_072.png");
  const onNewTeam3 = await until(async () => { return (await load()).field === 3; }, 2000);
  await sleep(150);
  const afterSwapCur = await cur();
  ok("换队后第一次切人不跳错段（3 号旧队换心雷穗 1 号再切 3 号仍是启动 穗）", onOldTeam && onNewTeam1 && onNewTeam3 && /^启动 穗/.test(afterSwapCur), `旧队=${onOldTeam} 新队1号=${onNewTeam1} 新队3号=${onNewTeam3} 当前=${afterSwapCur}`);

  const readyFollow = onNewTeam3 && /^启动 穗/.test(afterSwapCur);
  const askFast1 = party().ask; await sleep(1000); const askFastDelta = party().ask - askFast1;
  const stepTo = async (file, re) => {
    await stripPq(file); const t0 = Date.now();
    let hit = false;
    while (Date.now() - t0 < 1500){ if (re.test(await cur())){ hit = true; break; } await sleep(15); }
    return [hit, Date.now() - t0, await cur()];
  };
  await sleep(1500);
  const s1 = await stepTo("xin-rover-suisui_2_065.png", /^雷/);
  await sleep(1500);
  const s2 = await stepTo("xin-rover-suisui_1_000.png", /^心/);
  await sleep(1500);
  const s3 = await stepTo("xin-rover-suisui_3_090.png", /^循环 穗/);
  ok("切人跟轴：依次换在场图按 b_xin_leisui 走，每次 <=500ms 且不截屏", readyFollow && s1[0] && s2[0] && s3[0] && s1[1] <= 500 && s2[1] <= 500 && s3[1] <= 500, `开着问 ${askFastDelta}/s；耗时 ${s1[1]}ms / ${s2[1]}ms / ${s3[1]}ms`);
  // 连切 12 次量“换图到提词条动”：按 b_xin_leisui 真实循环 3 步（雷→心→循环 穗）跑 4 轮，中位 <=220ms，最慢 <=350ms
  // 换图前先留 >=420ms 站场时间，计时严格从换图后开始
  const seq12 = [
    ["xin-rover-suisui_2_065.png", /^雷/],
    ["xin-rover-suisui_1_000.png", /^心/],
    ["xin-rover-suisui_3_090.png", /^循环 穗/],
  ];
  const times12 = []; let ok12 = true;
  for (let k = 0; k < 12; k++){
    await sleep(420 + (k % 5) * 23);
    const [f, re] = seq12[k % 3], r = await stepTo(f, re);
    ok12 &&= r[0]; times12.push(r[1]);
  }
  const sorted12 = [...times12].sort((a, b) => a - b);
  const med12 = Math.round((sorted12[5] + sorted12[6]) / 2), max12 = sorted12[sorted12.length - 1];
  ok("连切 12 次响应提速：中位 <=220ms，最慢 <=350ms", ok12 && med12 <= 220 && max12 <= 350, `中位 ${med12}ms 最慢 ${max12}ms（${times12.join("/")}）`);

  // 黑一下马上换别的画面、不到 1 秒回来 -> 停在原段（循环 穗）
  await swapTo("black"); await sleep(150); await swapTo("pattern 1"); await sleep(200); await swapTo("pattern 2"); await sleep(200); await stripPq("xin-rover-suisui_3_090.png"); await sleep(600);
  const stayCur = await cur();
  ok("短黑后不到 1 秒回来，停在原段不误判重开", /^循环 穗/.test(stayCur), stayCur);

  // 黑 0.5 秒、换一张不动的普通画面 2 秒、再回来 -> 回到起手
  await stripPq("black_0_185.png"); await sleep(550); await swapTo("pattern 9"); await sleep(2100); await stripPq("xin-rover-suisui_3_072.png");
  const restarted = await until(async () => { return /^启动 穗/.test(await cur()); }, 1500);
  ok("黑 0.5 秒加定住 2 秒后回来，自动回到启动且不截屏", restarted, await cur());

  // T-M4-2-fix1 A 回归（B-011）：先切离起手，黑屏只答 1 次、停 0.4 秒、换不动的画面 2 秒、回来 -> 回起手
  await sleep(1500);
  const leftStart = await stepTo("xin-rover-suisui_2_065.png", /^雷/);
  await sendBeat("pause", "paused");
  await stripPq("black_0_185.png");
  await sendBeat("once", "answered");
  await sleep(400);
  await swapTo("pattern 9");
  await sendBeat("resume", "resumed");
  await sleep(2050);
  await stripPq("xin-rover-suisui_3_072.png");
  const restarted1 = await until(async () => { return /^启动 穗/.test(await cur()); }, 1500);
  ok("黑屏只答 1 次、停 0.4 秒、定住 2 秒后回来，自动回到启动且不截屏", leftStart[0] && restarted1, await cur());

  // 关掉切人跟轴：换图不动，1 秒内问的次数回到原来的水平
  await w.click("#follow"); await sleep(500);
  const askOff1 = party().ask; await sleep(1000); const askOffDelta = party().ask - askOff1;
  await stripPq("xin-rover-suisui_2_065.png"); await sleep(500); await stripPq("xin-rover-suisui_1_000.png"); await sleep(500);
  const frozenCur = await cur();
  ok("关掉切人跟轴：换图不动，问频回落原水平", /^启动 穗/.test(frozenCur) && askOffDelta <= 2 && askFastDelta >= 6 && askFastDelta <= 11 && (await doc()).auto?.follow === false, `关着 ${askOffDelta}/s（开着 ${askFastDelta}/s），当前 ${frozenCur}`);
  await w.click("#follow"); await sleep(200);

  // T-M4E-1：单人、双人队认出（team 事件长度 1 和 2）与双人切人出 field（不删任何旧断言）
  await w.ev(`(async () => { window.__m4e = {teams:[], fields:[]}; window.__m4eUn = [await window.__TAURI__.event.listen("team", e => window.__m4e.teams.push(e.payload)), await window.__TAURI__.event.listen("field", e => window.__m4e.fields.push(e.payload))]; })()`);
  // 1) 先消失满 6 秒（was_gone；IDLE 每 ~1.1 秒读一次，留足 8.6 秒跨过隔次半格与满 6 秒那一拍），再喂真实键鼠双人图序列，认出长度为 2 且 1 号在场
  await swapTo("pattern 3"); await sleep(8600);
  const duoFiles = ["xin-rover_1_13_key.png", "xin-rover_1_14_key.png", "xin-rover_1_15_key.png", "xin-rover_1_16_key.png", "xin-rover_1_17_key.png", "xin-rover_1_18_key.png", "xin-rover_1_19_key.png", "xin-rover_1_20_key.png", "xin-rover_1_21_key.png", "xin-rover_1_22_key.png"];
  let duoOk = false;
  for (let i = 0; i < 16; i++){
    await stripPq(duoFiles[i % duoFiles.length], fewDir);
    await sleep(520);

    const s = await load();
    if (Array.isArray(s.team) && s.team.length === 2 && s.team.join() === "xin,rover"){ duoOk = true; break; }
  }
  const duoField1 = await until(async () => (await load()).field === 1, 2000);
  await swapTo("strip_duo_key " + path.join(liveDir, "xin-rover-suisui_2_065.png"));
  const duoField2 = await until(async () => (await load()).field === 2, 2000);
  const duoEv = await w.ev(`({teams: window.__m4e.teams.slice(), fields: window.__m4e.fields.slice()})`);
  const gotDuoEvent = duoEv.teams.some(t => Array.isArray(t) && t.length === 2 && t.join() === "xin,rover");
  const gotDuoSwitch = duoEv.fields.some(f => f && f.slot === 2 && f.moved === true);
  ok("双人队认出（team 长度 2）且切人出 field（1 → 2）", duoOk && gotDuoEvent && duoField1 && duoField2 && gotDuoSwitch, `认出=${duoOk} 事件=${gotDuoEvent} 1号=${duoField1} 2号=${duoField2} 切人=${gotDuoSwitch}`);

  // 2) 再消失满 6 秒，喂真实手柄单人图序列，认出长度为 1 且不产生 field
  await swapTo("pattern 5"); await sleep(8600);
  await w.ev(`window.__m4e.fields.length = 0`);
  const soloFiles = ["xin_1_00_pad.png", "xin_1_02_pad.png", "xin_1_04_pad.png", "xin_1_05_pad.png", "xin_1_06_pad.png", "xin_1_08_pad.png", "xin_1_09_pad.png", "xin_1_23_pad.png", "xin_1_25_pad.png", "xin_1_28_pad.png"];
  let soloOk = false;
  for (let i = 0; i < 16; i++){
    await stripPq(soloFiles[i % soloFiles.length], fewDir);
    await sleep(520);

    const s = await load();
    if (Array.isArray(s.team) && s.team.length === 1 && s.team[0] === "xin"){ soloOk = true; break; }
  }
  await sleep(600);
  const soloState = await load();
  const soloEv = await w.ev(`({teams: window.__m4e.teams.slice(), fields: window.__m4e.fields.slice()})`);
  await w.ev(`(window.__m4eUn || []).forEach(fn => fn())`);
  const gotSoloEvent = soloEv.teams.some(t => Array.isArray(t) && t.length === 1 && t[0] === "xin");
  ok("单人队认出（team 长度 1）且不产生 field", soloOk && gotSoloEvent && soloState.field === null && soloEv.fields.length === 0, `认出=${soloOk} 事件=${gotSoloEvent} field=${soloState.field} field事件=${soloEv.fields.length}`);

  // T-M4E-4（B-032）：大世界短时切队（1.5 秒空图 < 6 秒）冒烟：单人 → 三人 → 键鼠双人 → 三人
  await swapTo("pattern 3"); await sleep(1500);
  await stripPq("feixue-luosela-suisui_1_197.png");
  const shortTrio1 = await until(async () => { const s = await load(); return Array.isArray(s.team) && s.team.length === 3 && s.team.join() === "feixue,luosela,suisui"; }, 6000);
  await swapTo("pattern 3"); await sleep(1500);
  let shortDuo = false;
  for (let i = 0; i < 16; i++){
    await stripPq(duoFiles[i % duoFiles.length], fewDir);
    await sleep(520);

    const s = await load();
    if (Array.isArray(s.team) && s.team.length === 2 && s.team.join() === "xin,rover"){ shortDuo = true; break; }
  }
  await swapTo("pattern 3"); await sleep(1500);
  await stripPq("xin-rover-suisui_1_000.png");
  const shortTrio2 = await until(async () => { const s = await load(); return Array.isArray(s.team) && s.team.length === 3 && s.team.join() === "xin,rover,suisui"; }, 6000);
  ok("大世界短时切队（1.5 秒空图 < 6 秒）：单人→三人→键鼠双人→三人均自动换队且不截屏", shortTrio1 && shortDuo && shortTrio2, `三人1=${shortTrio1} 双人=${shortDuo} 三人2=${shortTrio2}`);

  beat2.kill(); beat = null; await sleep(2500); py("front=game"); await sleep(300);
  py("close"); await sleep(1000); const gone2 = await load(); ok("游戏关了，认到的队伍清掉", gone2.team === null && await text("#seen") === "进入游戏后自动识别", JSON.stringify(gone2.team));

  // T-M5-6：“插件与更新”独立板块、双路线在线更新与启动自动检查全流程冒烟（本地 127.0.0.1 模拟更新服，绝不访问外网）
  {
    const win64 = path.join(fakeGameDir, "Client", "Binaries", "Win64");
    const dxgiPath = path.join(win64, "dxgi.dll");
    const addonPath = path.join(win64, "chaozhou.addon64");
    const licPath = path.join(win64, "LICENSE-ReShade.txt");
    const iniPath = path.join(win64, "ReShade.ini");
    const recPath = path.join(data, "plugin-install.json");
    const plgState = () => w.ev(`({
      on: document.querySelector("#vPlug").classList.contains("on"),
      banVis: !document.querySelector("#plgBan").hidden,
      banTxt: document.querySelector("#plgBan").innerText.replace(/\\s+/g, " ").trim(),
      tabNeed: document.querySelector("#tabPlug").classList.contains("need"),
      main: document.querySelector("#plugMain").innerText.replace(/\\s+/g, " ").trim(),
      rail: document.querySelector("#plugRail").innerText.replace(/\\s+/g, " ").trim(),
      actTxt: document.querySelector("#plgActBtn")?.innerText?.trim() || "",
      actDis: document.querySelector("#plgActBtn")?.disabled ?? null,
      onlineTxt: document.querySelector("#plgOnlineBtn")?.innerText?.trim() || "",
      onlineDis: document.querySelector("#plgOnlineBtn")?.disabled ?? null,
      unTxt: document.querySelector("#plgUninstallBtn")?.innerText?.trim() || "",
      unDis: document.querySelector("#plgUninstallBtn")?.disabled ?? null,
      hasCheck: !!document.querySelector("#plgCheckBtn"),
      routeGitee: document.querySelector("#routeGitee")?.getAttribute("aria-pressed") === "true",
      routeGithub: document.querySelector("#routeGithub")?.getAttribute("aria-pressed") === "true",
      autoOn: document.querySelector("#updAutoSw")?.getAttribute("aria-checked") === "true",
      heroSt: document.querySelector("#plugMain .h-st")?.innerText?.trim() || "",
      noPlgSide: !document.querySelector("#plgSideSt") && !document.querySelector("#plgSideBtn") && !document.querySelector("#plgSideNote"),
      live: document.querySelector("#live").innerText.replace(/\\s+/g, " ").trim(),
    })`);
    const waitPlg = async (expr, ms = 8000) => { const end = Date.now() + ms; while (Date.now() < end){ const v = await w.ev(expr); if (v) return v; await sleep(50); } return null; };

    // 1. 首页横幅可见、顶栏无立即安装；点横幅“前往处理”切入 #vPlug 并收起横幅，且无圆点/无底层工程废话
    await w.click("[data-v=vEdit]"); await sleep(150);
    await waitPlg(`!document.querySelector("#plgBan").hidden`);
    const pHome = await plgState();
    const autoHitOk = await until(() => updSrv.hits.gitee >= 1, 5000);
    await w.click("#plgBanBtn");
    await waitPlg(`document.querySelector("#vPlug").classList.contains("on") && document.querySelector("#plugMain").innerText.includes("未找到游戏目录")`);
    const pMissing = await plgState();
    if (out) await w.shot(path.join(out, "m5-v2-missing.png"));
    ok("插件板块：启动自动检查命中 Gitee、横幅切页收起、无圆点无底层废话",
      autoHitOk && pHome.banVis && pHome.banTxt.includes("未找到鸣潮目录") && pHome.tabNeed && !pHome.live.includes("立即安装") && !pHome.live.includes("安装画面插件") && /未检测到鸣潮/.test(pHome.live) &&
      pMissing.on && !pMissing.banVis && pMissing.heroSt === "未找到游戏目录" && pMissing.tabNeed && pMissing.noPlgSide &&
      pMissing.main.includes("已扫描官方启动器、Steam、Epic 与 WeGame") &&
      !pMissing.main.includes("●") && !pMissing.rail.includes("●") && !pMissing.rail.includes("SHA-256") && !pMissing.rail.includes("副本"),
      `autoHit=${autoHitOk} hits=${JSON.stringify(updSrv.hits)} ban=${pHome.banVis}->${pMissing.banVis} hero=${pMissing.heroSt}`);

    // 2. 选无 ReShade 假目录 -> 安装变已就绪，右栏仅一处版本号、无检查更新按钮在左区，横幅收起
    fs.mkdirSync(win64, {recursive:true});
    fs.writeFileSync(path.join(win64, "Client-Win64-Shipping.exe"), "fake-game-exe");
    await w.click("#plgPick");
    await waitPlg(`document.querySelector("#plgActBtn")?.innerText?.trim() === "安装" && !document.querySelector("#plgActBtn").disabled`);
    const pNone = await plgState();
    if (out) await w.shot(path.join(out, "m5-v2-uninstalled.png"));
    await w.click("#plgActBtn");
    await waitPlg(`document.querySelector("#plugMain .h-st")?.innerText?.trim() === "已就绪" && !!document.querySelector("#plgUninstallBtn")`);
    const pReady = await plgState();
    await w.click("[data-v=vEdit]"); await sleep(120);
    const banAfterInstall = await w.ev(`!document.querySelector("#plgBan").hidden`);
    await w.click("#tabPlug"); await sleep(120);
    const installedFiles = fs.existsSync(dxgiPath) && fs.existsSync(addonPath) && fs.existsSync(licPath) && fs.existsSync(recPath) && Buffer.compare(fs.readFileSync(addonPath), bundledAddonBytes) === 0;
    const verHits = ((pReady.main + " " + pReady.rail).match(/\bv\d+\.\d+\.\d+\b/g) || []).length;
    const revMeta = await w.ev(`({title: document.querySelector("#plugRail .ver-hero .big")?.getAttribute("title") || "", hasRev: !!document.querySelector("#plugRail .rev")})`);
    if (out) await w.shot(path.join(out, "m5-v2-ready.png"));
    ok("插件板块：假目录安装变已就绪，版本号全页仅一处，首页横幅自动收起",
      pNone.actTxt === "安装" && pNone.main.includes("ReShade 6.8.0 插件版") &&
      pReady.heroSt === "已就绪" && !pReady.hasCheck && verHits === 1 && !!revMeta.title && !revMeta.hasRev && pReady.unTxt === "卸载插件" && !pReady.unDis &&
      !pReady.tabNeed && !banAfterInstall && installedFiles,
      `files=${installedFiles} st=${pReady.heroSt} verHits=${verHits} revTitle=${!!revMeta.title} hasRev=${revMeta.hasRev} un=${pReady.unTxt} ban=${banAfterInstall}`);

    // 3. 写旧插件变“插件待更新”并更新回已就绪
    fs.writeFileSync(addonPath, "old-chaozhou-addon");
    await w.click("#plgRescanRow");
    await waitPlg(`document.querySelector("#plgActBtn")?.innerText?.trim() === "更新" && document.querySelector("#plugMain").innerText.includes("插件待更新")`);
    const pOld = await plgState();
    if (out) await w.shot(path.join(out, "m5-v2-outdated.png"));
    await w.click("#plgActBtn");
    await waitPlg(`document.querySelector("#plugMain .h-st")?.innerText?.trim() === "已就绪" && !!document.querySelector("#plgUninstallBtn")`);
    const updatedOk = Buffer.compare(fs.readFileSync(addonPath), bundledAddonBytes) === 0;
    ok("插件板块：写旧插件变插件待更新并更新回已就绪",
      pOld.heroSt === "插件待更新" && pOld.tabNeed && pOld.actTxt === "更新" && !pOld.actDis && updatedOk,
      `old=${pOld.heroSt}/${pOld.actTxt} hashOk=${updatedOk}`);

    // 4. ReShade.ini 禁用提醒 -> 点“重新启用”只删潮轴项并保留其他项
    fs.writeFileSync(iniPath, "[ADDON]\r\nDisabledAddons=other, ChaoZhou@chaozhou.addon64\r\n");
    await w.click("#plgRescanRow");
    await waitPlg(`document.querySelector("#plugMain").innerText.includes("插件已停用") && document.querySelector("#plgActBtn")?.innerText?.trim() === "重新启用"`);
    const pDisabled = await plgState();
    if (out) await w.shot(path.join(out, "m5-v2-disabled.png"));
    await w.click("#plgActBtn");
    await waitPlg(`document.querySelector("#plugMain .h-st")?.innerText?.trim() === "已就绪" && !!document.querySelector("#plgUninstallBtn")`);
    const iniAfter = fs.readFileSync(iniPath, "utf8");
    fs.rmSync(iniPath, {force:true});
    await w.click("#plgRescanRow");
    await waitPlg(`document.querySelector("#plugMain .h-st")?.innerText?.trim() === "已就绪"`);
    ok("插件板块：ini 停用提示准确，点重新启用仅移除潮轴项",
      pDisabled.heroSt === "插件已停用" && pDisabled.tabNeed && iniAfter === "[ADDON]\r\nDisabledAddons=other\r\n",
      `ini=${JSON.stringify(iniAfter)}`);

    // 5. 本地模拟更新服：切换双路线、切换自动检查开关、检查更新（合并更新，无单独插件按钮）与工作台暂存
    updSrv.mode = "updates";
    const ghBefore = updSrv.hits.github, gtBefore = updSrv.hits.gitee;
    await w.click("#updAutoSw"); await sleep(150);
    const autoOffSaved = await until(() => { try { return JSON.parse(fs.readFileSync(path.join(data, "data.json"), "utf8")).update?.auto_check === false; } catch { return false; } }, 2000);
    await w.click("#updAutoSw"); await sleep(150);
    const autoOnSaved = await until(() => { try { return JSON.parse(fs.readFileSync(path.join(data, "data.json"), "utf8")).update?.auto_check === true; } catch { return false; } }, 2000);
    await w.click("#routeGithub"); await sleep(150);
    const ghSaved = await until(() => { try { return JSON.parse(fs.readFileSync(path.join(data, "data.json"), "utf8")).update?.route === "github"; } catch { return false; } }, 2000);
    await w.click("#updCheckBtn");
    await waitPlg(`document.querySelector("#plugRail").innerText.includes("可更新至 v1.1.1")`);
    const pUpdGh = await plgState();

    await w.click("#routeGitee"); await sleep(120);
    await w.click("#updCheckBtn");
    await waitPlg(`document.querySelector("#plugRail").innerText.includes("可更新至 v1.1.0")`);
    const pUpdGt = await plgState();
    if (out) await w.shot(path.join(out, "m5-v2-updates.png"));

    await w.click("#updAppBtn");
    await waitPlg(`document.querySelector("#plugRail").innerText.includes("替换脚本已就绪")`);
    const pAppDone = await plgState();
    const stagedExe = path.join(data, "updates", "chaozhou-1.1.0.exe");
    const stagedCmd = path.join(data, "updates", "apply-update.cmd");
    const appStagedOk = fs.existsSync(stagedExe) && fs.existsSync(stagedCmd) && sha256(fs.readFileSync(stagedExe)) === sha256(fakeExeBytes) && app.exitCode === null;
    ok("在线更新（本地模拟服）：双路线切换、自动检查开关、合并更新与工作台校验暂存全通",
      autoOffSaved && autoOnSaved && ghSaved &&
      updSrv.hits.github > ghBefore && updSrv.hits.gitee > gtBefore &&
      pUpdGh.routeGithub && pUpdGh.tabNeed && !pUpdGh.onlineTxt &&
      pUpdGt.routeGitee && pUpdGt.rail.includes("更新并重启") && !pUpdGt.rail.includes("检查全部更新") &&
      pAppDone.rail.includes("替换脚本已就绪") && appStagedOk,
      `gh=${updSrv.hits.github - ghBefore} gt=${updSrv.hits.gitee - gtBefore} staged=${appStagedOk}`);

    // 5b. T-P4：检查更新途中换线路，丢弃旧线路结果并恢复“检查更新”按钮
    await w.click("#routeGithub"); await sleep(120);
    await waitPlg(`!!document.querySelector("#updCheckBtn") && !document.querySelector("#updCheckBtn").disabled`);
    const raceCheckedBefore = JSON.parse(fs.readFileSync(path.join(data, "data.json"), "utf8")).update?.last_checked_at ?? null;
    const raceGhBefore = updSrv.hits.github;
    updSrv.delayMs = 1000;
    try {
      await w.click("#updCheckBtn");
      await waitPlg(`document.querySelector("#updCheckBtn")?.disabled === true`, 2000);
      await sleep(150);
      await w.click("#routeGitee");
      const raceBack = await waitPlg(`!!document.querySelector("#updCheckBtn") && !document.querySelector("#updCheckBtn").disabled && document.querySelector("#updCheckBtn").innerText.trim() !== "检查中…"`, 4000);
      await sleep(250);
      const pRace = await plgState();
      const raceDoc = JSON.parse(fs.readFileSync(path.join(data, "data.json"), "utf8")).update || {};
      ok("T-P4 更新检查途中换线路：旧结果丢弃，按钮离开检查中且可点",
        !!raceBack && updSrv.hits.github === raceGhBefore + 1 &&
        pRace.routeGitee && !pRace.rail.includes("v1.1.1") &&
        raceDoc.route === "gitee" && (raceDoc.last_checked_at ?? null) === raceCheckedBefore,
        `hits=${updSrv.hits.github - raceGhBefore} rail=${pRace.rail} ts=${raceCheckedBefore}->${raceDoc.last_checked_at ?? null}`);
    } finally {
      updSrv.delayMs = 0;
    }

    // 6. 常态卸载二次确认防误触（含取消按钮、选项默认不勾选）-> 不勾选保留配置并完整删净还原
    const rsLogPath = path.join(win64, "ReShade.log");
    fs.writeFileSync(iniPath, "[ADDON]\n", "utf8");
    fs.writeFileSync(rsLogPath, "log\n", "utf8");
    await w.click("#plgRescanRow");
    await waitPlg(`document.querySelector("#plgUninstallBtn") && !document.querySelector("#plgUninstallBtn").disabled`);
    await w.click("#plgUninstallBtn"); await sleep(120);
    const unUi = await w.ev(`({
      confirmTxt: document.querySelector("#plgUninstallBtn")?.innerText?.trim() || "",
      hasCancel: document.querySelector("#plgUninstallCancelBtn")?.innerText?.trim() === "取消",
      hasRsChk: !!document.querySelector("#plgCleanRsCfg"),
      rsChk: !!document.querySelector("#plgCleanRsCfg")?.checked,
      hasAppChk: !!document.querySelector("#plgCleanAppCfg"),
      appChk: !!document.querySelector("#plgCleanAppCfg")?.checked
    })`);
    const stillThere = fs.existsSync(addonPath);
    // 点取消退出确认态
    await w.click("#plgUninstallCancelBtn"); await sleep(80);
    const afterCancelTxt = await w.ev(`document.querySelector("#plgUninstallBtn")?.innerText?.trim() || ""`);
    // 共用 ReShade（存在其他 .addon64）时隐藏 #plgCleanRsCfg
    const otherAddonPath = path.join(win64, "other.addon64");
    fs.writeFileSync(otherAddonPath, "other", "utf8");
    await w.click("#plgRescanRow");
    await waitPlg(`document.querySelector("#plgUninstallBtn") && !document.querySelector("#plgUninstallBtn").disabled`);
    await w.click("#plgUninstallBtn"); await sleep(100);
    const sharedUi = await w.ev(`({hasRsChk: !!document.querySelector("#plgCleanRsCfg"), hasAppChk: !!document.querySelector("#plgCleanAppCfg")})`);
    await w.click("#plgUninstallCancelBtn"); await sleep(80);
    fs.rmSync(otherAddonPath, {force:true});
    await w.click("#plgRescanRow");
    await waitPlg(`document.querySelector("#plgUninstallBtn") && !document.querySelector("#plgUninstallBtn").disabled`);
    await w.click("#plgUninstallBtn"); await sleep(80);
    await w.click("#plgUninstallBtn");
    await waitPlg(`document.querySelector("#plgActBtn")?.innerText?.trim() === "安装"`);
    const removedAll = !fs.existsSync(dxgiPath) && !fs.existsSync(addonPath) && !fs.existsSync(licPath) && !fs.existsSync(recPath);
    const keptConfigs = fs.existsSync(iniPath) && fs.existsSync(rsLogPath) && fs.existsSync(path.join(data, "data.json"));
    fs.rmSync(iniPath, {force:true});
    fs.rmSync(rsLogPath, {force:true});
    ok("插件板块：卸载二次确认防误触、选项默认不勾选且共用时隐藏配置删除、未勾选保留配置",
      unUi.confirmTxt === "确认卸载" && unUi.hasCancel && unUi.hasRsChk && !unUi.rsChk && unUi.hasAppChk && !unUi.appChk &&
      afterCancelTxt === "卸载插件" && !sharedUi.hasRsChk && sharedUi.hasAppChk && stillThere && removedAll && keptConfigs,
      JSON.stringify({unUi, afterCancelTxt, sharedUi, stillThere, removedAll, keptConfigs}));

    // 7. 普通版显示“升级并安装”；OptiScaler 在 dxgi.dll 时改走 d3d12.dll 共存；两者都占时两次确认替换
    const d3d12Path = path.join(win64, "d3d12.dll");
    fs.writeFileSync(dxgiPath, Buffer.from("ReShade\0Skipped loading add-on from\0"));
    await w.click("#plgRescanRow");
    await waitPlg(`document.querySelector("#plgActBtn")?.innerText?.trim() === "升级并安装"`);
    const pStd = await plgState();
    if (out) await w.shot(path.join(out, "m5-v2-standard.png"));
    fs.writeFileSync(dxgiPath, Buffer.from("OptiScaler\0"));
    await w.click("#plgRescanRow");
    await waitPlg(`document.querySelector("#plugMain").innerText.includes("d3d12.dll") && document.querySelector("#plgActBtn")?.innerText?.trim() === "安装"`);
    const pOpti = await plgState();
    if (out) await w.shot(path.join(out, "m5-v2-opti.png"));
    fs.writeFileSync(d3d12Path, Buffer.from("OtherTool\0"));
    await w.click("#plgRescanRow");
    await waitPlg(`document.querySelector("#plugMain").innerText.includes("加载入口已被占用") && document.querySelector("#plgActBtn")?.innerText?.trim() === "备份并替换"`);
    const pOcc = await plgState();
    await w.click("#plgActBtn"); await sleep(100);
    const repConfirmTxt = await w.ev(`document.querySelector("#plgActBtn")?.innerText?.trim() || ""`);
    fs.rmSync(d3d12Path, {force:true});
    if (out) await w.shot(path.join(out, "m5-v2-occupied.png"));
    ok("插件板块：普通版升级、OptiScaler 改走 d3d12.dll、双入口占用两次确认替换",
      pStd.main.includes("普通版（不支持插件）") && pStd.actTxt === "升级并安装" && !pStd.actDis &&
      pOpti.main.includes("OptiScaler") && pOpti.main.includes("d3d12.dll") && pOpti.actTxt === "安装" &&
      pOcc.main.includes("加载入口已被占用") && pOcc.actTxt === "备份并替换" && repConfirmTxt === "确认替换",
      `std=${pStd.actTxt} opti=${pOpti.actTxt} rep=${pOcc.actTxt}->${repConfirmTxt}`);

    // 8. 假游戏开着时提示“检测到鸣潮正在运行”并禁用写盘按钮
    fs.rmSync(dxgiPath, {force:true});
    await w.click("#plgRescanRow");
    await waitPlg(`document.querySelector("#plgActBtn")?.innerText?.trim() === "安装"`);
    game5 = spawnGame([path.join(root, "_collab/golden/m0-ui-v3/assets/plate-16x10.jpg"), "200", "100", "1280", "720", "60"]);
    await until(async () => (await load()).env.found, 4000);
    await waitPlg(`document.querySelector("#plugMain").innerText.includes("检测到鸣潮正在运行") && document.querySelector("#plgActBtn")?.disabled`);
    const pRun = await plgState();
    if (out) await w.shot(path.join(out, "m5-v2-running.png"));
    py("close"); closeGame(game5); game5.kill(); game5 = null;
    await until(async () => !(await load()).env.found, 3000);
    ok("插件板块：鸣潮运行时提示请先退出游戏并禁用写盘按钮",
      pRun.main.includes("检测到鸣潮正在运行，请先退出游戏后再操作。") && pRun.actDis,
      `dis=${pRun.actDis}`);

    // 9. T-P6 1.4（含 B-038）：多分辨率布局矩阵（三页贴底 + .sh/.pal 零裁切溢出 + 超宽屏限宽 + placeStrip 坐标合法）
    await w.click("#plgRescanRow");
    await waitPlg(`document.querySelector("#plgActBtn")?.innerText?.trim() === "安装"`);
    await w.click("#plgActBtn");
    await waitPlg(`document.querySelector("#plugMain .h-st")?.innerText?.trim() === "已就绪"`);
    const edgeBad = [];
    try {
      for (const [ww, hh] of [[1080, 640], [1120, 700], [1232, 640], [1380, 860], [1512, 792], [1920, 1032], [2560, 1440], [3440, 1440]]){
        await w.send("Emulation.setDeviceMetricsOverride", {width:ww, height:hh, deviceScaleFactor:0, mobile:false});
        await sleep(180);
        for (const tab of ["vEdit", "vOv", "vPlug"]){
          await w.click(`[data-v=${tab}]`); await sleep(100);
          const m = await w.ev(`(() => {
            const b = document.querySelector("#plgBan"), v = document.querySelector("#${tab}").getBoundingClientRect();
            const top = document.querySelector(".top");
            const res = {ban:b.hidden, bottom:v.bottom, ih:innerHeight, topOver: top.scrollWidth > top.clientWidth + 1};
            if ("${tab}" === "vEdit"){
              const sh = document.querySelector(".sh"), shr = sh.getBoundingClientRect();
              const shOver = sh.scrollWidth > sh.clientWidth + 1 || [...sh.querySelectorAll("button,input")].some(el => {
                const r = el.getBoundingClientRect();
                return r.width > 0 && (r.right > shr.right + 1 || r.left < shr.left - 1);
              });
              const pal = document.querySelector(".pal"), palr = pal.getBoundingClientRect();
              const palOver = pal.scrollWidth > pal.clientWidth + 1 || [...pal.querySelectorAll("button")].some(el => {
                const r = el.getBoundingClientRect();
                return r.width > 0 && (r.right > palr.right + 1 || r.left < palr.left - 1);
              });
              const libClips = [...document.querySelectorAll("#lib .ax b")].filter(el => [...el.textContent.trim()].length <= 6 && el.scrollWidth > el.clientWidth + 1)
                .map(el => el.textContent.trim() + ":" + el.scrollWidth + "/" + el.clientWidth);
              res.shOver = shOver; res.palOver = palOver; res.libClips = libClips;
              res.shInfo = sh.scrollWidth + "/" + sh.clientWidth;
              res.palInfo = pal.scrollWidth + "/" + pal.clientWidth;
            }
            if ("${tab}" === "vPlug"){
              res.heroW = document.querySelector("#plugMain .hero")?.getBoundingClientRect().width || 0;
            }
            return res;
          })()`);
          if (!m.ban || Math.abs(m.bottom - m.ih) > 1.5) edgeBad.push(`${ww}x${hh}:${tab}:ban=${m.ban}:${m.bottom}/${m.ih}`);
          if (m.topOver) edgeBad.push(`${ww}x${hh}:${tab}:topOver`);
          if (tab === "vEdit" && m.shOver) edgeBad.push(`${ww}x${hh}:shOver(${m.shInfo})`);
          if (tab === "vEdit" && m.palOver) edgeBad.push(`${ww}x${hh}:palOver(${m.palInfo})`);
          if (tab === "vEdit" && m.libClips?.length) edgeBad.push(`${ww}x${hh}:libClip(${m.libClips.join(",")})`);
          if (tab === "vPlug" && ww >= 1920 && m.heroW > 961) edgeBad.push(`${ww}x${hh}:heroW=${Math.round(m.heroW)}`);
        }
      }
    } finally {
      await w.send("Emulation.clearDeviceMetricsOverride").catch(() => {});
    }
    const stripBad = await w.ev(`(() => {
      const bad = [], host = document.createElement("div");
      host.style.cssText = "position:fixed;left:-99999px;top:0;visibility:hidden";
      document.body.appendChild(host);
      try {
        for (const [pw, ph] of [[1920,1080],[1920,1200],[2560,1440],[3840,2160],[3440,1440],[5120,1440]]){
          const u = units({w:pw, h:ph});
          const sc = new Scene(host, {w:u.w, h:u.h, bg:"none", team:AXES[0].team});
          const st = new Strip(sc.el, {axis:AXES[0], n:0});
          for (const sz of [1, 1.5]){
            st.set({size:sz});
            for (const d of ["keys","left","sub","timer"]){
              placeStrip(sc, st, {dock:d});
              const r = st.rect;
              if (![r.x,r.y,r.w,r.h].every(Number.isFinite) || r.x < -0.5 || r.y < -0.5 || r.x + r.w > sc.W + 1 || r.y + r.h > sc.H + 1)
                bad.push(pw+"x"+ph+"@"+sz+":"+d+":"+JSON.stringify(r));
            }
          }
          sc.el.remove();
        }
      } finally { host.remove(); }
      return bad;
    })()`);
    await sleep(150);
    await w.click("[data-v=vPlug]"); await sleep(100);
    ok("T-P6/B-038 多分辨率布局矩阵（8 尺寸三页贴底+顶栏/.sh/.pal 零裁切+左侧6字标题不截断+超宽屏限宽+6 比例坐标合法）",
      !edgeBad.length && !stripBad.length, [...edgeBad, ...stripBad].join(" / ") || "全过");

    // 10. B-039：ReShade 被别的工具卸掉只剩潮轴插件时，各处都显示未安装且横幅出现
    fs.rmSync(dxgiPath, {force:true});
    await w.click("#plgRescanRow");
    await waitPlg(`document.querySelector("#plugMain .h-st")?.innerText?.trim() === "未安装" && document.querySelector("#tabPlug").classList.contains("need")`);
    const pNoRs = await plgState();
    await w.click("[data-v=vEdit]"); await sleep(120);
    const pNoRsEdit = await plgState();
    await w.click("[data-v=vOv]"); await sleep(120);
    const pNoRsOv = await plgState();
    await w.click("[data-v=vPlug]"); await sleep(100);
    ok("B-039：ReShade 丢失只剩潮轴插件时各处状态一致且横幅出现",
      pNoRs.heroSt === "未安装" && pNoRs.tabNeed && pNoRs.noPlgSide &&
      pNoRsEdit.banVis && pNoRsEdit.banTxt.includes("画面插件未安装") &&
      pNoRsOv.banVis && pNoRsOv.banTxt.includes("画面插件未安装") && pNoRsOv.tabNeed && pNoRsOv.heroSt === "未安装",
      `hero=${pNoRs.heroSt} need=${pNoRs.tabNeed} ban=${pNoRsEdit.banVis}/${pNoRsOv.banVis} banTxt=${pNoRsEdit.banTxt}`);
  }
  // 试玩版：报一下认队耗时和存了几组样本
  const book = path.join(data, "samples");
  if (fs.existsSync(book)){
    const lines = fs.readFileSync(path.join(book, "log.txt"), "utf8").split("\n"), stat = re => { const t = lines.filter(l => re.test(l)).map(l => +l.match(/([\d.]+) 毫秒/)[1]).sort((a, b) => a - b); return t.length ? `${t.length} 次，中位 ${t[t.length >> 1]} 最慢 ${t[t.length - 1]} 毫秒` : "0 次"; };
    console.log(`耗时  认出三个人：${stat(/ 认出 /)}；没认出：${stat(/ 没认出 /)}；样本 ${fs.readdirSync(book).filter(f => f.endsWith("-strip.bmp")).length} 组`);
    if (out) fs.cpSync(book, path.join(out, "samples"), {recursive:true});
  }
  ok("网页没有报错", !w.errors.length && !o.errors.length, [...w.errors, ...o.errors].join(" / "));
  const gone = new Promise(r => app.once("exit", () => r(true))); w.click("#wX").catch(() => {}); ok("关工作台就退出", await Promise.race([gone, sleep(3000).then(() => false)]));
  const saved = JSON.parse(fs.readFileSync(path.join(data, "data.json"), "utf8")); ok("存档完整", saved.builtinVer === 5 && saved.axes.length === 15 && saved.binds.show === "End" && saved.binds.next === "F9" && saved.binds.cycle === "Delete" && saved.binds.edit === "F10" && saved.view?.hud === "pad");

  // T-P4：用同一份存档重开工作台，仍保持手柄界面
  const PORT_RE = 9335, exeRe = process.env.CZ_EXE || path.join(root, "src-tauri/target/debug/chaozhou.exe");
  let appRe;
  try {
    appRe = spawn(exeRe, [], {env:{...env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:"--remote-debugging-port=" + PORT_RE}, stdio:"ignore"});
    let tRe; for (let k = 0; k < 60 && !tRe; k++){ try { tRe = (await (await fetch(`http://127.0.0.1:${PORT_RE}/json`)).json()).find(x => x.url.includes("workbench.html")); } catch {} if (!tRe) await sleep(100); }
    if (!tRe) throw new Error("重开工作台没连上");
    const wsRe = new WebSocket(tRe.webSocketDebuggerUrl); await new Promise((r, j) => { wsRe.onopen = r; wsRe.onerror = j; });
    let idRe = 0; const waitRe = new Map();
    wsRe.onmessage = e => { const m = JSON.parse(e.data); if (m.id){ waitRe.get(m.id)?.(m); waitRe.delete(m.id); } };
    const sendRe = (method, params = {}) => new Promise(r => { waitRe.set(++idRe, r); wsRe.send(JSON.stringify({id:idRe, method, params})); });
    const evRe = async s => (await sendRe("Runtime.evaluate", {expression:s, awaitPromise:true, returnByValue:true, userGesture:true})).result.result.value;
    const waitReopen = async (expr, ms = 8000) => { const end = Date.now() + ms; while (Date.now() < end){ const v = await evRe(expr); if (v) return v; await sleep(50); } return null; };
    await waitReopen(`!!document.querySelector("#lib .ax") && !!document.querySelector('[data-v="vOv"]') && document.querySelector("#hudsw [data-h=pad]")?.getAttribute("aria-pressed") !== null`);
    await evRe(`document.querySelector("[data-v=vOv]").click()`);
    await waitReopen(`document.querySelector("#cv .stage")?.offsetWidth > 0 && document.querySelectorAll("#cv .zone").length >= 2`);
    const reState = await evRe(`(() => { const st = document.querySelector("#cv .stage"), z = Object.fromEntries([...document.querySelectorAll("#cv .zone")].map(e => [e.textContent.trim(), [parseFloat(e.style.left), parseFloat(e.style.top), parseFloat(e.style.width), parseFloat(e.style.height)].map(Math.round).join()])); return {padPressed:document.querySelector("#hudsw [data-h=pad]")?.getAttribute("aria-pressed"), keyPressed:document.querySelector("#hudsw [data-h=key]")?.getAttribute("aria-pressed"), W:st.offsetWidth, H:st.offsetHeight, team:z["队伍栏"], skills:z["技能键"]}; })()`);
    ok("T-P4 重开工作台仍是手柄界面",
      reState.padPressed === "true" && reState.keyPressed === "false" &&
      reState.team === `${reState.W - 204},187,164,381` && reState.skills === `${reState.W - 490},${reState.H - 290},428,264`,
      JSON.stringify(reState));
    const reGone = new Promise(r => appRe.once("exit", () => r(true)));
    await evRe(`document.querySelector("#wX").click()`).catch(() => {});
    wsRe.close();
    if (!await Promise.race([reGone, sleep(3000).then(() => false)])) appRe.kill();
  } finally {
    if (appRe && appRe.exitCode === null) appRe.kill();
  }

  // T-M4-2 D：后台待命 5 项冒烟（独立目录，绝不碰系统计划任务和 Program Files），顺带端到端验证 B-016 老存档升级
  const PORT2 = 9334, exePath = process.env.CZ_EXE || path.join(root, "src-tauri/target/debug/chaozhou.exe");
  const data2 = fs.mkdtempSync(path.join(os.tmpdir(), "chaozhou-standby-"));
  const oldAxis = {id:"a99", name:"旧占位轴", sec:0, src:"示例", def:false, team:["shouanren","weilinai","baizhi"], open:[], loop:[{c:"shouanren", a:["E","Q"], x:"协奏满", n:""}]};
  const userAxis = {id:"n_keep", name:"老用户自建轴", sec:25, src:"自建", def:true, team:["chun","danjin","taoqi"], open:[], loop:[{c:"chun", a:["E","R"], x:"协奏满", n:""}]};
  const fewSaved = [1,2].map(n => ({...userAxis, id:"n_few" + n, team:userAxis.team.slice(0,n)}));
  fs.writeFileSync(path.join(data2, "data.json"), JSON.stringify({standby:true, cur:"a99", axes:[oldAxis, userAxis, ...fewSaved]}));
  const env2 = {...process.env, CZ_DATA:data2, CZ_GAME_DIRS:"none", __COMPAT_LAYER:"RunAsInvoker", WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:"--remote-debugging-port=" + PORT2, PYTHONIOENCODING:"utf8"};
  const pageOn = async (port, which) => {
    let t; for (let i = 0; i < 60 && !t; i++){ try { t = (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).find(x => x.url.includes(which)); } catch {} if (!t) await sleep(100); }
    if (!t) throw new Error("页面没打开 " + which);
    const ws = new WebSocket(t.webSocketDebuggerUrl); await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; });
    let id = 0; const wait = new Map();
    ws.onmessage = e => { const m = JSON.parse(e.data); if (m.id){ wait.get(m.id)?.(m); wait.delete(m.id); } };
    const send = (method, params = {}) => new Promise(r => { wait.set(++id, r); ws.send(JSON.stringify({id, method, params})); });
    const ev = async s => (await send("Runtime.evaluate", {expression:s, awaitPromise:true, returnByValue:true, userGesture:true})).result.result.value;
    const mouse = (type, x, y) => send("Input.dispatchMouseEvent", {type, x, y, button:"left", buttons:1, clickCount:1});
    return {ws, ev, click:async s => { const p = await ev(`(() => { const r = document.querySelector(${JSON.stringify(s)}).getBoundingClientRect(); return [r.x + r.width/2, r.y + r.height/2]; })()`); await mouse("mousePressed", ...p); await mouse("mouseReleased", ...p); await sleep(80); }};
  };
  const webviewChildren = rootPid => {
    const ps = `$all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, Name; $set = [Collections.Generic.HashSet[int]]::new(); [void]$set.Add(${rootPid}); $changed = $true; while ($changed) { $changed = $false; foreach ($p in $all) { if ($set.Contains([int]$p.ParentProcessId) -and $set.Add([int]$p.ProcessId)) { $changed = $true } } }; ($all | Where-Object { $set.Contains([int]$_.ProcessId) -and $_.Name -eq 'msedgewebview2.exe' }).Count`;
    return Number(execFileSync("powershell", ["-NoProfile", "-Command", ps], {encoding:"utf8"}).trim() || "0");
  };
  const findPidByExe = exe => {
    const ps = `(Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -eq '${exe.replace(/'/g, "''")}' } | Select-Object -First 1 -ExpandProperty ProcessId)`;
    return Number(execFileSync("powershell", ["-NoProfile", "-Command", ps], {encoding:"utf8"}).trim() || "0");
  };
  let app2, game3, game4, beatS = null, v2Pid = 0;
  try {
    app2 = spawn(exePath, ["--standby"], {env:env2, stdio:"ignore"});
    await sleep(1600);
    const wv0 = webviewChildren(app2.pid), vis0 = info().visible;
    let cdpUp = false; try { cdpUp = (await (await fetch(`http://127.0.0.1:${PORT2}/json`)).json()).length > 0; } catch {}
    ok("后台待命：--standby 启动无窗口且无潮轴自己的 msedgewebview2 进程", app2.exitCode === null && !vis0 && wv0 === 0 && !cdpUp, `webview=${wv0} visible=${vis0}`);

    // 打开无队伍栏假鸣潮（挂假插件）：认到队伍前不露面也不出图
    game3 = spawnGame([path.join(root, "_collab/golden/m0-ui-v3/assets/plate-16x10.jpg"), "200", "100", "1600", "900", "120"], {env:env2, stdio:"ignore"});
    beatS = await startBeat(1600, 900, 120, null, env2);
    await sleep(600); py("front=game"); await sleep(1600);
    const hiddenBeforeTeam = !info().visible && read(null, env2).opacity === 0;
    beatS.kill(); beatS = null; py("close"); closeGame(game3); game3.kill(); game3 = null; await sleep(1300);

    // 打开有队伍栏的假鸣潮（挂假插件）：认到后插件出图 <= 8 秒，外置窗保持隐藏
    const openAt = Date.now();
    game4 = spawnGame([path.join(root, "_collab/golden/m0-ui-v3/assets/scene-pad.jpg"), "200", "100", "1600", "900", "150"], {env:env2, stdio:"ignore"});
    beatS = await startBeat(1600, 900, 180, path.join(root, "_collab/golden/m0-ui-v3/assets/scene-pad.jpg"), env2);
    await sleep(600); py("front=game");
    const revealed = await until(() => read(null, env2).opacity === 1, 8000), revealMs = Date.now() - openAt;
    ok("后台待命：认到队伍前不露面，认到后插件出图（<=8 秒）", hiddenBeforeTeam && revealed && !info().visible && revealMs <= 8000, `认前藏=${hiddenBeforeTeam} 露面耗时=${revealMs}ms`);

    // 启动同一个 exe：打开工作台，进程没变；关掉工作台，进程与提词条都在
    spawn(exePath, [], {env:env2, stdio:"ignore"});
    const w2 = await pageOn(PORT2, "workbench.html"); await sleep(500);
    const samePidOpen = app2.exitCode === null && /电磁标准轴/.test(await w2.ev(`document.querySelector("#nm").value`));
    const migSaved = await until(() => { try { return JSON.parse(fs.readFileSync(path.join(data2, "data.json"), "utf8")).builtinVer === 5; } catch { return false; } }, 3000);
    const migDoc = migSaved ? JSON.parse(fs.readFileSync(path.join(data2, "data.json"), "utf8")) : {};
    ok("老存档无损升级（B-016）：清旧占位轴、保留自建轴、写入 builtinVer=5",
      migSaved && migDoc.axes?.length === 17 && !migDoc.axes.some(a => a.id === "a99") && migDoc.axes.some(a => a.id === "n_keep" && a.name === "老用户自建轴") && migDoc.axes.some(a => a.id === "b_aimisi_anna") && migDoc.axes.some(a => a.id === "b_feixue_luosui"),
      `ver=${migDoc.builtinVer} n=${migDoc.axes?.length}`);
    await w2.click("#wX").catch(() => {}); w2.ws.close(); await sleep(800);
    const stillUp = app2.exitCode === null && read(null, env2).opacity === 1 && !info().visible;
    ok("后台待命：再开同一个 exe 打开工作台，关掉工作台进程与提词条都在", samePidOpen && stillUp, `打开=${samePidOpen} 关窗存活=${stillUp}`);

    // 启动末尾多 1 字节的副本：旧的退出、新的接上，5 秒内完成
    beatS.kill(); beatS = null;
    const v2Exe = path.join(data2, "chaozhou-v2.exe");
    fs.writeFileSync(v2Exe, Buffer.concat([fs.readFileSync(exePath), Buffer.from([0])]));
    const yieldAt = Date.now();
    const oldExited = new Promise(r => app2.once("exit", () => r(true)));
    spawn(v2Exe, [], {env:env2, stdio:"ignore"});
    const died = await Promise.race([oldExited, sleep(5000).then(() => false)]);
    const w3 = died ? await pageOn(PORT2, "workbench.html").catch(() => null) : null;
    const yieldMs = Date.now() - yieldAt;
    v2Pid = findPidByExe(v2Exe);
    ok("后台待命：启动不同副本时旧的退出、新的接上（<=5 秒）", died && !!w3 && v2Pid > 0 && v2Pid !== app2.pid && yieldMs <= 5000, `耗时=${yieldMs}ms old=${app2.pid} new=${v2Pid}`);

    // 关掉工作台和假鸣潮：回到没有网页进程的状态
    ok("存着单人、双人轴重开不丢", w3 && await w3.ev('AXES.some(a => a.id === "n_few1" && a.team.length === 1) && AXES.some(a => a.id === "n_few2" && a.team.length === 2)'));
    if (w3){ await w3.click("#wX").catch(() => {}); w3.ws.close(); }
    await sleep(500); py("close"); closeGame(game4); game4.kill(); game4 = null;
    const zeroWv = await until(() => webviewChildren(v2Pid) === 0, 6000);
    ok("后台待命：关掉假鸣潮回到无网页进程状态", zeroWv, `webview=${webviewChildren(v2Pid)}`);
  } finally {
    try { beatS?.kill(); closeGame(game3); closeGame(game4); game3?.kill(); game4?.kill(); app2?.kill(); } catch {}
    if (v2Pid) try { process.kill(v2Pid); } catch {}
    await sleep(400);
    try { fs.rmSync(data2, {recursive:true, force:true}); } catch {}
  }

  // T-M3-2：L1 框选/多图 OCR 图文对照与自动纠错、复制拼图、缺语言包 no_lang 兜底与 L2 提示词冒烟
  {
    const dataM3 = fs.mkdtempSync(path.join(os.tmpdir(), "chaozhou-m3-"));
    const snipBmp = path.join(dataM3, "snip1.bmp"), pick1Bmp = path.join(dataM3, "pick1.bmp"), pick2Bmp = path.join(dataM3, "pick2.bmp");
    fs.writeFileSync(snipBmp, mkBmp(180, 260, 42, 48, 56));
    fs.writeFileSync(pick1Bmp, mkBmp(180, 260, 56, 44, 48));
    fs.writeFileSync(pick2Bmp, mkBmp(180, 260, 46, 56, 48));
    const runM3Page = async (port, extraEnv, fn) => {
      const d = fs.mkdtempSync(path.join(os.tmpdir(), "chaozhou-m3-run-"));
      const e = {...process.env, CZ_DATA:d, CZ_GAME_DIRS:"none", __COMPAT_LAYER:"RunAsInvoker", WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:"--remote-debugging-port=" + port, PYTHONIOENCODING:"utf8", ...extraEnv};
      const proc = spawn(exePath, [], {env:e, stdio:"ignore"});
      try {
        let t; for (let i = 0; i < 80 && !t; i++){ try { t = (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).find(x => x.url.includes("workbench.html")); } catch {} if (!t) await sleep(120); }
        if (!t) throw new Error("M3 冒烟页面没打开");
        const ws = new WebSocket(t.webSocketDebuggerUrl); await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; });
        let id = 0; const wait = new Map(), errs = [];
        ws.onmessage = ev => { const m = JSON.parse(ev.data); if (m.id){ wait.get(m.id)?.(m); wait.delete(m.id); } else if (m.method === "Runtime.exceptionThrown") errs.push(m.params.exceptionDetails.text); };
        const send = (method, params = {}) => new Promise(r => { wait.set(++id, r); ws.send(JSON.stringify({id, method, params})); });
        await send("Runtime.enable");
        const ev = async s => { const r = (await send("Runtime.evaluate", {expression:s, awaitPromise:true, returnByValue:true, userGesture:true})).result; if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description || r.exceptionDetails.text); return r.result.value; };
        const mouse = (type, x, y) => send("Input.dispatchMouseEvent", {type, x, y, button:"left", buttons:1, clickCount:1});
        const click = async s => { const p = await ev(`(() => { const r = document.querySelector(${JSON.stringify(s)}).getBoundingClientRect(); return [r.x + r.width/2, r.y + r.height/2]; })()`); await mouse("mousePressed", ...p); await mouse("mouseReleased", ...p); await sleep(60); };
        const key = async (k, code, vk) => { for (const type of ["rawKeyDown", "keyUp"]) await send("Input.dispatchKeyEvent", {type, key:k, code, windowsVirtualKeyCode:vk}); await sleep(60); };
        const waitFor = async (expr, ms = 6000) => { const end = Date.now() + ms; while (Date.now() < end){ const v = await ev(expr); if (v) return v; await sleep(40); } return null; };
        await waitFor(`!!document.querySelector("#imp") && document.querySelector("#nm").value.length > 0`, 6000);
        await fn({ev, click, key, waitFor, errs});
        try { await click("#wX"); } catch {}
        ws.close();
        await Promise.race([new Promise(r => proc.once("exit", r)), sleep(2500)]);
      } finally {
        try { proc.kill(); } catch {}
        await sleep(250);
        try { fs.rmSync(d, {recursive:true, force:true}); } catch {}
      }
    };
    try {
      // M3-A：单图框选 OCR 自动纠错 + 看大图 + 2 张多图追加 + 删单张 + 复制拼图载荷校验 + URL 释放
      await runM3Page(9335, {
        CZ_SNIP: snipBmp,
        CZ_PICK_MULTI: `${pick1Bmp};${pick2Bmp}`,
        CZ_OCR_FAKE: "启 动\n爱 弥 斯 ： 变 奏 E 强 E A A A A R （ 满 切 ）\n守 岸 人 ： 3A-闪-2A-重击-(A)-处决（协奏满切）"
      }, async ({ev, click, key, waitFor, errs}) => {
        await ev(`(() => {
          const live = window.__m3Urls = new Set(), oC = URL.createObjectURL.bind(URL), oR = URL.revokeObjectURL.bind(URL);
          URL.createObjectURL = b => { const u = oC(b); live.add(u); return u; };
          URL.revokeObjectURL = u => { live.delete(u); return oR(u); };
          const oFetch = window.fetch;
          window.__m3ClipPayload = null;
          window.fetch = async (url, init) => {
            if (String(url).includes("/copy_image_clipboard")){
              const ab = init?.body instanceof ArrayBuffer ? init.body : ArrayBuffer.isView(init?.body) ? init.body.buffer.slice(init.body.byteOffset, init.body.byteOffset + init.body.byteLength) : await new Response(init?.body).arrayBuffer();
              const u = new Uint8Array(ab), dv = new DataView(u.buffer);
              const w = dv.getUint32(0, true), h = dv.getUint32(4, true);
              const midX = Math.floor(w / 2), midY = Math.floor(h / 2), off = 8 + (midY * w + midX) * 4;
              window.__m3ClipPayload = {len:u.length, w, h, gapRgb:[u[off], u[off+1], u[off+2]]};
              return new Response("null", {status:200, headers:{"content-type":"application/json", "Tauri-Response":"ok"}});
            }
            return oFetch(url, init);
          };
        })()`);
        await click("#imp"); await sleep(120);
        const snipReady = await ev(`!document.querySelector("#snip").disabled && document.querySelector("#snip").innerText.trim() === "框选屏幕"`);
        await click("#snip");
        const s1 = await waitFor(`!document.querySelector("#ocrRef").hidden && document.querySelectorAll("#res .row").length === 2 && !document.querySelector("#okImp").disabled`);
        const st1 = await ev(`({
          multi: document.querySelector("#ocrRef").classList.contains("multi"),
          snipTxt: document.querySelector("#snip").innerText.trim(),
          pickTxt: document.querySelector("#pick").innerText.trim(),
          sub: document.querySelector("#res .ocr-sub")?.innerText.trim() || "",
          bads: document.querySelectorAll("#res .bad").length,
          st: document.querySelector("#st").innerText.trim(),
          urls: window.__m3Urls.size,
        })`);
        // 看大图浮层 + Esc 先关大图不关导入窗
        await click('#ocrRef [data-view="0"]'); await sleep(80);
        const picOpen = await ev(`!document.querySelector("#picView").hidden`);
        await key("Escape", "Escape", 27); await sleep(80);
        const picEsc = await ev(`document.querySelector("#picView").hidden && document.querySelector("#ov").classList.contains("on")`);
        ok("M3 单图 OCR：框选识字自动纠错零标红、图文对照、看大图 Esc 关闭",
          snipReady && !!s1 && !st1.multi && st1.snipTxt === "追加框选" && st1.pickTxt === "追加图片" &&
          st1.sub.includes("自动修正") && st1.sub.includes("空格合并") && st1.bads === 0 && st1.urls === 1 && picOpen && picEsc && !errs.length,
          `${JSON.stringify(st1)} view=${picOpen}/${picEsc}`);

        // 追加 2 张（总计 3 张）-> 删掉第 3 张剩 2 张 -> 复制拼图
        await click("#pick");
        const sMulti = await waitFor(`document.querySelectorAll("#ocrRef .ocr-thumb").length === 3 && document.querySelectorAll("#res .row").length === 6`);
        const stMulti = await ev(`({
          multi: document.querySelector("#ocrRef").classList.contains("multi"),
          hasAdd: !!document.querySelector("#ocrRef .ocr-thumb-add"),
          sub: document.querySelector("#res .ocr-sub")?.innerText.trim() || "",
          urls: window.__m3Urls.size,
        })`);
        await click('#ocrRef [data-rm="2"]'); await sleep(120);
        const afterRm = await ev(`({thumbs:document.querySelectorAll("#ocrRef .ocr-thumb").length, urls:window.__m3Urls.size})`);
        await click('#ocrRef [data-ocr-act="copy"]');
        const clipGot = await waitFor(`!!window.__m3ClipPayload`);
        const clipRes = await ev(`({p:window.__m3ClipPayload, st:document.querySelector("#st").innerText.trim()})`);
        await click("#xImp"); await sleep(120);
        const urlsClosed = await ev(`window.__m3Urls.size`);
        ok("M3 多图追加与复制拼图：3张追加、单删释放、2张竖图横拼载荷与间距正确、关窗零泄漏",
          !!sMulti && stMulti.multi && stMulti.hasAdd && stMulti.sub.includes("已按顺序合并 3 张图片识字结果") && stMulti.urls === 3 &&
          afterRm.thumbs === 2 && afterRm.urls === 2 && !!clipGot &&
          clipRes.p.w === 180 * 2 + 16 && clipRes.p.h === 260 && clipRes.p.len === 8 + clipRes.p.w * clipRes.p.h * 4 &&
          clipRes.p.gapRgb.join() === "23,24,26" && clipRes.st.includes("已复制拼图") && urlsClosed === 0 && !errs.length,
          `multi=${JSON.stringify(stMulti)} rm=${JSON.stringify(afterRm)} clip=${JSON.stringify(clipRes)} endUrls=${urlsClosed}`);
      });

      // M3-B：缺语言包 no_lang 兜底块 + L2 提示词 v2 校验 + 清空复位
      await runM3Page(9336, {
        CZ_SNIP: snipBmp,
        CZ_OCR_FAKE: "no_lang"
      }, async ({ev, click, waitFor, errs}) => {
        await ev(`(() => {
          const live = window.__m3Urls = new Set(), oC = URL.createObjectURL.bind(URL), oR = URL.revokeObjectURL.bind(URL);
          URL.createObjectURL = b => { const u = oC(b); live.add(u); return u; };
          URL.revokeObjectURL = u => { live.delete(u); return oR(u); };
          window.__m3CopiedTxt = "";
          if (navigator.clipboard) navigator.clipboard.writeText = async t => { window.__m3CopiedTxt = t; };
        })()`);
        await click("#imp"); await sleep(120);
        await click("#snip");
        const sNoLang = await waitFor(`document.querySelector("#res .fb-box h4")?.innerText.trim() === "未检测到系统简体中文识字组件"`);
        const stNoLang = await ev(`({
          picOn: document.querySelector("#pic").classList.contains("on"),
          txtHid: document.querySelector("#txt").hidden,
          res: document.querySelector("#res").innerText.replace(/\\s+/g, " ").trim(),
          st: document.querySelector("#st").innerText.trim(),
          dis: document.querySelector("#okImp").disabled,
        })`);
        await click('#res [data-ocr-act="l2img"]'); await sleep(100);
        const l2State = await ev(`({
          copied: window.__m3CopiedTxt,
          more: document.querySelector("#more").innerText.replace(/\\s+/g, " ").trim(),
          hasBar: !!document.querySelector("#more .l2-bar"),
        })`);
        await click('#more [data-m=""]'); await sleep(80);
        const moreBack = await ev(`document.querySelector("#more").innerText.includes("复制 AI 整理指令")`);
        await click("#clr"); await sleep(100);
        const afterClr = await ev(`({
          picOn: document.querySelector("#pic").classList.contains("on"),
          txtHid: document.querySelector("#txt").hidden,
          snipTxt: document.querySelector("#snip").innerText.trim(),
          urls: window.__m3Urls.size,
        })`);
        await click('#more [data-m="ai"]'); await sleep(80);
        const blankCopied = await ev(`window.__m3CopiedTxt`);
        ok("M3 缺语言包 no_lang 兜底：提示块与原图准确、图文统一 AI 指令一致、清空彻底复位",
          !!sNoLang && stNoLang.picOn && stNoLang.txtHid && stNoLang.dis &&
          stNoLang.res.includes("时间和语言") && stNoLang.res.includes("复制 AI 整理指令（免 Key）") && stNoLang.res.includes("复制原图") &&
          stNoLang.st === "等待识图结果或粘贴整理后的文字轴" &&
          l2State.hasBar && l2State.more.includes("已复制 AI 整理指令") &&
          l2State.copied.includes("请把我提供的《鸣潮》输出轴内容（图片、文字或图文混合）整理成“潮轴”标准文字轴") && l2State.copied.includes("同奏体系") &&
          blankCopied === l2State.copied &&
          moreBack && !afterClr.picOn && !afterClr.txtHid && afterClr.snipTxt === "框选屏幕" && afterClr.urls === 0 && !errs.length,
          `nolang=${JSON.stringify({pic:stNoLang.picOn, dis:stNoLang.dis, bar:l2State.hasBar, back:moreBack, same:blankCopied === l2State.copied, clr:afterClr})}`);
      });

      // M3-C：头像图识出一堆乱码（B站头像流程图的真识字原文）→ 不当成轴，直接给 AI 兜底，乱码也不带进指令
      await runM3Page(9338, {
        CZ_SNIP: snipBmp,
        CZ_OCR_FAKE: "心宙檫准牺\n0 ，2 0\n孬 12\n012\n0 ，23\nby 謡石双到"
      }, async ({ev, click, waitFor, errs}) => {
        await ev(`(() => { window.__m3CopiedTxt = ""; if (navigator.clipboard) navigator.clipboard.writeText = async t => { window.__m3CopiedTxt = t; }; })()`);
        await click("#imp"); await sleep(120);
        await click("#snip");
        const box = await waitFor(`document.querySelector("#res .fb-box h4")?.innerText.trim() === "未在图片中识别到有效文字轴"`);
        await click('#res [data-ocr-act="l2img"]'); await sleep(100);
        const got = await ev(`({dis:document.querySelector("#okImp").disabled, txt:window.__m3CopiedTxt})`);
        ok("M3 头像图乱码：直接给 AI 兜底，指令不夹带乱码", !!box && got.dis && got.txt.includes("第一轮 / 第二轮") && !got.txt.includes("孬") && !errs.length, `box=${!!box} len=${got.txt.length}`);
      });

      // M3-D：不走假数据，真图真识字（没装简体中文识字组件的电脑跳过）
      await runM3Page(9339, {CZ_SNIP: path.join(root, "_collab/reference/ocr-live-sample.png"), CZ_OCR_FAKE: ""}, async ({ev, click, waitFor, errs}) => {
        await click("#imp"); await sleep(120);
        const t0 = Date.now();
        await click("#snip");
        await waitFor(`document.querySelectorAll("#res .row").length > 0 || !!document.querySelector("#res .fb-box")`, 20000);
        const ms = Date.now() - t0, got = await ev(`({rows:document.querySelectorAll("#res .row").length, box:document.querySelector("#res .fb-box h4")?.innerText || "", txt:document.querySelector("#txt").value, st:document.querySelector("#st").innerText.trim()})`);
        if (got.box.includes("简体中文识字组件")) return console.log("跳过  M3 真图真识字：本机没装简体中文识字组件");
        ok("M3 真图真识字：标准写法 6 段全出，三名角色都读得到", got.rows === 6 && /穗穗/.test(got.txt) && /秧秧/.test(got.txt) && !errs.length, `${ms}ms rows=${got.rows} st=${got.st}`);
      });

      // M3-E：评论区密排写法，一行放不下自动换行，含机兵与末段说明（B-024）
      await runM3Page(9341, {CZ_SNIP: path.join(root, "_collab/reference/ocr-chat-sample.png"), CZ_OCR_FAKE: ""}, async ({ev, click, waitFor, errs}) => {
        await click("#imp"); await sleep(120); await click("#snip");
        await waitFor(`document.querySelectorAll("#res .row").length > 0 || !!document.querySelector("#res .fb-box")`, 20000);
        const got = await ev(`({rows:document.querySelectorAll("#res .row").length, box:document.querySelector("#res .fb-box h4")?.innerText || "", res:document.querySelector("#res").innerText.replace(/\\s+/g, " "), st:document.querySelector("#st").innerText.trim()})`);
        if (got.box.includes("简体中文识字组件")) return console.log("跳过  M3 评论区密排：本机没装简体中文识字组件");
        const tint = await ev(`(() => { const c = s => { const e = [...document.querySelectorAll("#res .cond")].find(x => x.textContent.trim() === s); return e ? getComputedStyle(e).color : ""; }; return [c("协奏满切"), c("合轴切")]; })()`);
        ok("切人高亮：协奏满切琥珀，合轴切普通字", tint[0] === "rgb(240, 162, 99)" && !!tint[1] && tint[1] !== tint[0], tint.join(" / "));
        ok("M3 评论区密排：换行接回、23 段全在、机兵归爱弥斯、末段说明进备注", got.rows === 23 && got.res.includes("机兵形态") && got.res.includes("后续正常打一套") && !errs.length, `rows=${got.rows} st=${got.st}`);
      });

      // T-P1 4.5：先识两张图并手改一个字，再追加坏文件、新版卡片各一次：图还是两张，手改还在，有提示，无临时地址泄漏
      await runM3Page(9342, {
        CZ_PICK_MULTI: `${pick1Bmp};${pick2Bmp}`,
        CZ_OCR_FAKE: "启动\n【守岸人】：E-Q（协奏满切人）"
      }, async ({ev, click, waitFor, errs}) => {
        await ev(`(() => {
          const live = window.__m3Urls = new Set(), oC = URL.createObjectURL.bind(URL), oR = URL.revokeObjectURL.bind(URL);
          URL.createObjectURL = b => { const u = oC(b); live.add(u); return u; };
          URL.revokeObjectURL = u => { live.delete(u); return oR(u); };
        })()`);
        await click("#imp"); await sleep(120);
        await click("#pick");
        const got2 = await waitFor(`document.querySelectorAll("#ocrRef .ocr-thumb").length === 2 && document.querySelectorAll("#res .row").length === 2`);
        await ev(`(() => { const t = document.querySelector("#txt"); t.value = t.value.replace("E-Q", "E-R-Q"); t.dispatchEvent(new Event("input", {bubbles:true})); })()`);
        const edited = await ev(`document.querySelector("#txt").value`);
        // 追加坏文件
        await ev(`(() => { const dt = new DataTransfer(); dt.items.add(new File(["not an image"], "bad.png", {type:"image/png"})); window.dispatchEvent(new ClipboardEvent("paste", {clipboardData:dt, bubbles:true, cancelable:true})); })()`);
        const badNotice = await waitFor(`document.querySelector("#st").innerText.includes("无法读取该文件")`);
        const afterBad = await ev(`({thumbs:document.querySelectorAll("#ocrRef .ocr-thumb").length, txt:document.querySelector("#txt").value, urls:window.__m3Urls.size, st:document.querySelector("#st").innerText.trim()})`);
        // 追加新版 CZ2 卡片
        await ev(`(async () => {
          const q = cardQR("CZ2:FUTURE"), n = q.size + 8, px = 4, cv = document.createElement("canvas");
          cv.width = n * px; cv.height = n * px;
          const g = cv.getContext("2d"); g.fillStyle = "#F1F2F4"; g.fillRect(0, 0, cv.width, cv.height); g.fillStyle = "#131416";
          q.m.forEach((r, y) => r.forEach((v, x) => { if (v) g.fillRect((x + 4) * px, (y + 4) * px, px, px); }));
          const blob = await new Promise(r => cv.toBlob(r, "image/png"));
          const dt = new DataTransfer(); dt.items.add(new File([blob], "cz2.png", {type:"image/png"}));
          window.dispatchEvent(new ClipboardEvent("paste", {clipboardData:dt, bubbles:true, cancelable:true}));
        })()`);
        const newerNotice = await waitFor(`document.querySelector("#st").innerText.includes("更高版本潮轴")`);
        const afterNewer = await ev(`({thumbs:document.querySelectorAll("#ocrRef .ocr-thumb").length, txt:document.querySelector("#txt").value, urls:window.__m3Urls.size, st:document.querySelector("#st").innerText.trim()})`);
        await click("#xImp"); await sleep(120);
        const endUrls = await ev(`window.__m3Urls.size`);
        ok("T-P1 4.5 追加坏文件与新版卡片不丢前两张图和手改文字且有提示",
          !!got2 && !!badNotice && afterBad.thumbs === 2 && afterBad.txt === edited && afterBad.urls === 2 &&
          !!newerNotice && afterNewer.thumbs === 2 && afterNewer.txt === edited && afterNewer.urls === 2 && endUrls === 0 && !errs.length,
          JSON.stringify({afterBad, afterNewer, endUrls}));
      });
    } finally {
      try { fs.rmSync(dataM3, {recursive:true, force:true}); } catch {}
    }

    // T-P1 4.6：存档被独占占用时显示只读横幅、顶栏无写入失败；释放后点“重启潮轴”读回原轴且原件逐字节未变
    const dataRo = fs.mkdtempSync(path.join(os.tmpdir(), "chaozhou-ro-"));
    const roFile = path.join(dataRo, "data.json");
    const roAxisBody = {name:"只读原轴测试", sec:28, team:["shouanren","jinxi","zhezhi"], open:[], loop:[{c:"shouanren", a:["E","Q"], x:"协奏满", n:""}]};
    const roPayload = JSON.stringify({
      builtinVer: 5,
      cur: "ro_axis",
      axes: [{id:"ro_axis", ...roAxisBody, src:"自建", def:true, origin:roAxisBody}],
      binds: {show:"End", next:"F9", prev:"Ctrl+F9", cycle:"Delete", edit:"F10"},
      view: {pos:{dock:"keys"}, lines:"auto", note:false, size:1, scrim:0.6, hud:"key"}
    }, null, 2);
    fs.writeFileSync(roFile, roPayload, "utf8");
    const roOrigBytes = fs.readFileSync(roFile);
    const PORT_RO = 9343;
    const roEnv = {...process.env, CZ_DATA:dataRo, CZ_GAME_DIRS:"none", __COMPAT_LAYER:"RunAsInvoker", WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:"--remote-debugging-port=" + PORT_RO, PYTHONIOENCODING:"utf8"};
    let holder = null, appRo = null, appRo2Pid = 0;
    try {
      const lockCmd = `$f = [IO.File]::Open('${roFile.replace(/'/g, "''")}', 'Open', 'Read', 'None'); [Console]::Out.WriteLine('LOCKED'); [Console]::Out.Flush(); [void][Console]::In.ReadLine(); $f.Close()`;
      holder = spawn("powershell", ["-NoProfile", "-Command", lockCmd], {stdio:["pipe", "pipe", "ignore"]});
      await new Promise((resolve, reject) => {
        const tm = setTimeout(() => reject(new Error("锁文件超时")), 4000);
        holder.stdout.on("data", chunk => { if (String(chunk).includes("LOCKED")){ clearTimeout(tm); resolve(); } });
      });
      appRo = spawn(exePath, [], {env:roEnv, stdio:"ignore"});
      const waitCdp = async () => {
        for (let i = 0; i < 100; i++){
          try { const t = (await (await fetch(`http://127.0.0.1:${PORT_RO}/json`)).json()).find(x => x.url.includes("workbench.html")); if (t) return t; } catch {}
          await sleep(120);
        }
        throw new Error("只读测试页面没打开");
      };
      const conn = async t => {
        const ws = new WebSocket(t.webSocketDebuggerUrl); await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; });
        let id = 0; const wait = new Map();
        ws.onmessage = e => { const m = JSON.parse(e.data); if (m.id){ wait.get(m.id)?.(m); wait.delete(m.id); } };
        const send = (method, params = {}) => new Promise(r => { wait.set(++id, r); ws.send(JSON.stringify({id, method, params})); });
        const ev = async s => (await send("Runtime.evaluate", {expression:s, awaitPromise:true, returnByValue:true, userGesture:true})).result.result.value;
        return {ws, ev};
      };
      const c1 = await conn(await waitCdp());
      await sleep(500);
      const roChecks = [];
      for (const tab of ["vEdit", "vOv", "vPlug"]){
        await c1.ev(`document.querySelector('[data-v="${tab}"]').click()`); await sleep(120);
        roChecks.push(await c1.ev(`({tab:"${tab}", hidden:document.querySelector("#plgBan").hidden, title:document.querySelector("#plgBan strong")?.innerText?.trim() || "", desc:document.querySelector("#plgBan p")?.innerText?.trim() || "", btn:document.querySelector("#restartBtn")?.innerText?.trim() || "", live:document.querySelector("#live")?.innerText || ""})`));
      }
      const holderExit = new Promise(r => holder.once("exit", () => r(true)));
      holder.stdin.write("release\n");
      await Promise.race([holderExit, sleep(3000)]);
      holder = null;
      const oldExit = new Promise(r => appRo.once("exit", () => r(true)));
      const disAfterClick = await c1.ev(`(() => { const b = document.querySelector("#restartBtn"); b.click(); return b.disabled; })()`);
      c1.ws.close();
      const exited = await Promise.race([oldExit, sleep(6000).then(() => false)]);
      const bytesSameOld = Buffer.compare(fs.readFileSync(roFile), roOrigBytes) === 0;
      await sleep(400);
      const c2 = exited ? await conn(await waitCdp()) : null;
      await sleep(600);
      const afterRestart = c2 ? await c2.ev(`({nm:document.querySelector("#nm")?.value || "", banTxt:document.querySelector("#plgBan")?.innerText || "", live:document.querySelector("#live")?.innerText || ""})`) : null;
      const bytesSameNew = Buffer.compare(fs.readFileSync(roFile), roOrigBytes) === 0;
      appRo2Pid = findPidByExe(exePath);
      if (c2){ await c2.ev(`document.querySelector("#wX")?.click()`).catch(() => {}); c2.ws.close(); await sleep(300); }
      const bannerOk = roChecks.every(r => !r.hidden && r.title === "存档暂时无法读取" && r.desc === "当前显示内置轴，此时的改动不会保存。原有轴未被改动，重启潮轴后重新读取。" && r.btn === "重启潮轴" && !r.live.includes("存档写入失败"));
      ok("T-P1 4.6 存档只读横幅三页可见无写入失败，重启后读回原轴且原件逐字节未变",
        bannerOk && disAfterClick && exited && !!afterRestart && afterRestart.nm === "只读原轴测试" && !afterRestart.banTxt.includes("存档暂时无法读取") && bytesSameOld && bytesSameNew,
        JSON.stringify({bannerOk, disAfterClick, exited, afterRestart, bytesSameOld, bytesSameNew}));
    } finally {
      try { holder?.stdin.write("release\n"); holder?.kill(); } catch {}
      try { appRo?.kill(); } catch {}
      if (appRo2Pid) try { process.kill(appRo2Pid); } catch {}
      await sleep(300);
      try { fs.rmSync(dataRo, {recursive:true, force:true}); } catch {}
    }

    // T-P6 1.3：独占 installed_both 勾选两项清理配置后卸载并关窗，验证 ReShade 配置与 data.json 全删且关窗不回写
    const dataCln = fs.mkdtempSync(path.join(os.tmpdir(), "chaozhou-cln-"));
    const gameCln = fs.mkdtempSync(path.join(os.tmpdir(), "chaozhou-gcln-"));
    const win64Cln = path.join(gameCln, "Client", "Binaries", "Win64");
    fs.mkdirSync(win64Cln, {recursive:true});
    fs.writeFileSync(path.join(win64Cln, "Client-Win64-Shipping.exe"), "fake-game-exe");
    const PORT_CLN = 9344;
    const clnEnv = {...process.env, CZ_DATA:dataCln, CZ_GAME_DIRS:gameCln, __COMPAT_LAYER:"RunAsInvoker", WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS:"--remote-debugging-port=" + PORT_CLN, PYTHONIOENCODING:"utf8"};
    let appCln = null;
    try {
      appCln = spawn(exePath, [], {env:clnEnv, stdio:"ignore"});
      let target = null;
      for (let i = 0; i < 100; i++){
        try { target = (await (await fetch(`http://127.0.0.1:${PORT_CLN}/json`)).json()).find(x => x.url.includes("workbench.html")); if (target) break; } catch {}
        await sleep(120);
      }
      if (!target) throw new Error("清理配置测试窗口未打开");
      const ws = new WebSocket(target.webSocketDebuggerUrl); await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; });
      let id = 0; const wait = new Map();
      ws.onmessage = e => { const m = JSON.parse(e.data); if (m.id){ wait.get(m.id)?.(m); wait.delete(m.id); } };
      const send = (method, params = {}) => new Promise(r => { wait.set(++id, r); ws.send(JSON.stringify({id, method, params})); });
      const ev = async s => (await send("Runtime.evaluate", {expression:s, awaitPromise:true, returnByValue:true, userGesture:true})).result.result.value;
      const waitCln = async (expr, ms = 8000) => { const end = Date.now() + ms; while (Date.now() < end){ const v = await ev(expr); if (v) return v; await sleep(50); } return false; };
      await waitCln(`!!document.querySelector("#tabPlug")`);
      await ev(`document.querySelector("#tabPlug").click()`);
      await waitCln(`document.querySelector("#plgActBtn")?.innerText?.trim() === "安装"`);
      await ev(`document.querySelector("#plgActBtn").click()`);
      await waitCln(`document.querySelector("#plugMain .h-st")?.innerText?.trim() === "已就绪"`);
      const rsIni = path.join(win64Cln, "ReShade.ini"), rsLog = path.join(win64Cln, "ReShade.log"), cfgJson = path.join(dataCln, "data.json");
      fs.writeFileSync(rsIni, "[ADDON]\n", "utf8");
      fs.writeFileSync(rsLog, "log\n", "utf8");
      await ev(`document.querySelector("#plgRescanRow").click()`);
      await waitCln(`document.querySelector("#plgUninstallBtn") && !document.querySelector("#plgUninstallBtn").disabled`);
      const hadBefore = fs.existsSync(rsIni) && fs.existsSync(rsLog) && fs.existsSync(cfgJson);
      await ev(`document.querySelector("#plgUninstallBtn").click()`);
      await waitCln(`!!document.querySelector("#plgCleanRsCfg") && !!document.querySelector("#plgCleanAppCfg")`);
      await ev(`(() => { const a = document.querySelector("#plgCleanRsCfg"), b = document.querySelector("#plgCleanAppCfg"); a.click(); b.click(); return a.checked && b.checked; })()`);
      await ev(`document.querySelector("#plgUninstallBtn").click()`);
      const doneMsg = await waitCln(`document.querySelector("#plugMain").innerText.includes("已卸载插件并清除本机配置文件，现可直接删除程序文件。")`);
      const goneAfterUn = !fs.existsSync(path.join(win64Cln, "dxgi.dll")) && !fs.existsSync(path.join(win64Cln, "chaozhou.addon64")) && !fs.existsSync(rsIni) && !fs.existsSync(rsLog) && !fs.existsSync(cfgJson);
      const exitedP = new Promise(r => appCln.once("exit", () => r(true)));
      await ev(`document.querySelector("#wX").click()`).catch(() => {});
      ws.close();
      const exited = await Promise.race([exitedP, sleep(5000).then(() => false)]);
      const stillGoneAfterExit = !fs.existsSync(cfgJson);
      ok("T-P6 卸载同时清理 ReShade 与本机配置文件且关窗不回写 data.json",
        hadBefore && !!doneMsg && goneAfterUn && exited && stillGoneAfterExit,
        JSON.stringify({hadBefore, doneMsg:!!doneMsg, goneAfterUn, exited, stillGoneAfterExit}));
    } finally {
      try { appCln?.kill(); } catch {}
      await sleep(300);
      try { fs.rmSync(dataCln, {recursive:true, force:true}); } catch {}
      try { fs.rmSync(gameCln, {recursive:true, force:true}); } catch {}
    }
  }
} catch (e){ bad++; console.log("失败  " + (e.message === "假窗口到点" ? "假窗口到点" : e.stack)); }
finally { closeGame(game); closeGame(game2); closeGame(game5); try { mockServer.close(); } catch {} try { if (info().idle < (Date.now() - began)/1000) console.log("注意  测试期间有人动过键鼠，和焦点有关的结果可能不准，请重跑"); if (py("others") !== "0") console.log("注意  测试期间开了别的虚幻引擎游戏"); } catch {} app.kill(); game.kill(); game2?.kill(); game5?.kill(); beat?.kill(); await sleep(300); try { fs.rmSync(data, {recursive:true, force:true}); } catch {} }
console.log(bad ? `有 ${bad} 项没过` : "全部通过"); process.exit(bad ? 1 : 0);
