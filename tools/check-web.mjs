// 界面代码的静态检查：语法、页面引用的文件是否存在、脚本里用到的 id 页面上有没有。
import { spawnSync } from "node:child_process"; import fs from "node:fs"; import path from "node:path"; import vm from "node:vm";import { fileURLToPath } from "node:url";
const src = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../src"), read = f => fs.readFileSync(path.join(src, f), "utf8"); let bad = 0; const fail = m => { bad++; console.log("失败  " + m); };
const rust = path.resolve(src, "../src-tauri/src");
for (const f of fs.readdirSync(rust).filter(f => f.endsWith(".rs")))
  if (read("../src-tauri/src/" + f).includes("GraphicsCapture")) fail(f + " 出现旧截屏路径");
for (const f of fs.readdirSync(src).filter(f => f.endsWith(".js"))){
  const mod = /^(overlay|workbench)\.js$/.test(f), r = spawnSync(process.execPath, [...(mod ? ["--input-type=module"] : []), "--check", "-"], {input:read(f), encoding:"utf8"}); if (r.status) fail(`${f} 语法\n${r.stderr}`);
}
for (const f of ["overlay.html", "workbench.html"]) for (const [, u] of read(f).matchAll(/(?:src|href)="([^"#:]+)"/g)) if (!fs.existsSync(path.join(src, u))) fail(`${f} 引用了不存在的 ${u}`);
const js = read("workbench.js"), html = read("workbench.html"), all = js + html; for (const id of new Set([...js.matchAll(/\$\("#([\w-]+)"\)/g)].map(m => m[1]))) if (!all.includes(`id="${id}"`)) fail(`工作台里没有 #${id}`);
for (const f of ["core.css", "overlay.js", "overlay.html"])
  if (/backdrop-filter/i.test(read(f))) fail(`${f} 不应出现 backdrop-filter（墓碑-08）`);
for (const f of fs.readdirSync(src).filter(f => /\.(js|css|html)$/.test(f)))
  if (/plgSide/.test(read(f))) fail(`${f} 不应再残留 plgSide`);
if (/id="plgOv"/.test(all)) fail("已废弃的旧弹窗 #plgOv 不应再出现");
for (const id of ["tabPlug", "plgBan", "vPlug", "plugMain", "plugRail"]) if (!html.includes(`id="${id}"`)) fail(`工作台缺少 #${id}`);
if (/SHA-256|副本同步|立即安装|安装画面插件|●/.test(js + html)) fail("界面中出现已禁止的文案或状态圆点");
if (/update_download_addon|addon_update|plgOnlineBtn|updCheckAllBtn|检查全部更新|潮轴工作台/.test(js + html)) fail("界面中仍残留已移除的插件单独在线更新或旧标题");
{
  const plugMainTpl = js.match(/main\.innerHTML\s*=\s*`([\s\S]*?)`;/)?.[1] || "";
  const plugRailTpl = js.match(/rail\.innerHTML\s*=\s*`([\s\S]*?)`;/)?.[1] || "";
  const mainFn = js.match(/function drawPlg\(\)\{([\s\S]*?)\nfunction |function drawPlg\(\)\{([\s\S]*?)\nasync function /)?.[0] || "";
  const beforeRail = mainFn.split("const appVer =")[0] || "";
  if (!plugMainTpl || !plugRailTpl) fail("未找到插件页渲染模板");
  if (/fmtVer\(|\bv\d+\.\d+\.\d+\b/.test(beforeRail)) fail("插件页左区不应再出现插件版本号");
  const railVerHits = [...plugRailTpl.matchAll(/fmtVer\(appVer\)/g)].length;
  if (railVerHits !== 1) fail(`插件页右栏版本号应只有 1 处，实际 ${railVerHits} 处`);
  if (/class="rev"/.test(plugRailTpl)) fail("提交编号只允许放在版本号 title 里，不应单独显示 .rev");
  if (!/\.view\{[^}]*grid-row\s*:\s*3/.test(read("workbench.css"))) fail("workbench.css 缺少 .view { grid-row: 3 }（B-038）");
}
if (/https?:\/\//.test(js + read("overlay.js") + read("bridge.js") + read("core.js") + read("axes.js"))) fail("界面代码里不该有网址：程序不联网");
const refCardPath = path.resolve(src, "../_collab/reference/card-code.js"); if (fs.existsSync(refCardPath) && read("card-code.js").replace(/\r\n/g, "\n") !== fs.readFileSync(refCardPath, "utf8").replace(/\r\n/g, "\n")) fail("src/card-code.js 与参考实现不一致");
const cardNoNs = (read("card-code.js") + "\n" + read("card.js")).replace(/http:\/\/www\.w3\.org\/(?:2000\/svg|1999\/xhtml)/g, "");
if (/https?:\/\//.test(cardNoNs)) fail("card-code.js 或 card.js 里有命名空间以外的网址");
/* 认队换轴：按队挑轴的规则 */
vm.runInThisContext(read("axes.js"));
const {AXES, axisFor, guessTeam, orderFor, findChar, parseText, Follow, Tracker, squadAxes, normalizeDefs, setDefaultAxis, nextSquadAxis} = globalThis, seen = ["suisui", "xin", "rover"], pickId = (team, cur) => axisFor(AXES, team, cur)?.id ?? null;
/* 新角色不和已有同名开头撞车：露希尔≠露西、安娜≠安可，繁体露希爾也认得 */
const newParsed = parseText("露希尔E>安娜A>露希爾R>安可Q>露西E");
for (const [name, got, want] of [
  ["露希尔不被认成露西", findChar("露希尔"), "luxier"],
  ["安娜不被认成安可", findChar("安娜"), "anna"],
  ["连写与繁体分得清露希尔/安娜/露西/安可", newParsed.loop.map(g => g.c).join(), "luxier,anna,luxier,anke,luxi"],
  ["风主常见写法直接认出且不错认光主", ["风主", "气动漂泊者", "气动主", "漂泊者（气动）", "风属性漂泊者"].map(findChar).join(), "rover_feng,rover_feng,rover_feng,rover_feng,rover_feng"],
  ["工作台别名表含风主与气动主", `${globalThis.CH.rover_feng.al.includes("风主")}:${globalThis.CH.rover_feng.al.includes("气动主")}`, "true:true"],
]) if (got !== want) fail(`${name}：得到 ${got}，应为 ${want}`);
const withAlt = [...AXES, {...AXES[4], id:"b_xin_leisui_alt", def:false}];
for (const [name, got, want] of [["认到队伍给第一条", pickId(seen, "b_aimisi_anna"), "b_xin_leisui"], ["正在用这队的轴就不换", axisFor(withAlt, seen, "b_xin_leisui_alt")?.id ?? null, "b_xin_leisui_alt"], ["没有这队的轴", pickId(["jinran", "xin", "rover"], "b_aimisi_anna"), null],
  ["默认轴优先", axisFor(withAlt.map(a => ({...a, def:a.id === "b_xin_leisui_alt"})), seen, "b_aimisi_anna").id, "b_xin_leisui_alt"], ["都没标默认给第一条", axisFor(withAlt.map(a => ({...a, def:false})), seen, "b_aimisi_anna").id, "b_xin_leisui"], ["号位按认到的顺序", orderFor(AXES.find(a => a.id === "b_xin_leisui"), seen).join(), "suisui,xin,rover_lei"], ["别的队号位不动", orderFor(AXES[0], seen).join(), AXES[0].team.join()]])
  if (got !== want) fail(`${name}：得到 ${got}，应为 ${want}`);
/* B-046/B-047：空动作段不触发 NaN 锁死；同队多套轴默认唯一化、设为默认与循环轮切顺序 */
{
  const kxqEmpty = {id:"u_kxq", name:"自建卡夏千", team:["katixiya", "xiakong", "qianxiao"], def:false, open:[{c:"xiakong", a:[], x:"", n:""}, {c:"qianxiao", a:["E"], x:"", n:""}], loop:[{c:"katixiya", a:["A"], x:"", n:""}]};
  const f = new Follow(kxqEmpty, 0); f.begin(); f.here("xiakong");
  f.see("katixiya", 0);
  const fAfter = f.see("qianxiao", 1.0);
  const tr = new Tracker(kxqEmpty, 0);
  tr.see("katixiya", 0);
  const trAfter = tr.see("qianxiao", 1.0);
  const list = [
    {id:"k1", team:["xiakong", "qianxiao", "katixiya"], def:true},
    {id:"k2", team:["katixiya", "xiakong", "qianxiao"], def:true},
    {id:"k3", team:["qianxiao", "katixiya", "xiakong"], def:false},
    {id:"s1", team:["katixiya"], def:false},
    {id:"s2", team:["katixiya"], def:false},
  ];
  const fixed = normalizeDefs(list), afterNorm = list.map(x => +!!x.def).join("");
  const setOk = setDefaultAxis(list, "k3");
  const cyc1 = nextSquadAxis(list, ["katixiya", "xiakong", "qianxiao"], "k3");
  const cyc2 = nextSquadAxis(list, ["katixiya", "xiakong", "qianxiao"], cyc1.next.id);
  const cyc3 = nextSquadAxis(list, ["katixiya", "xiakong", "qianxiao"], cyc2.next.id);
  const soloCyc = nextSquadAxis(list, ["katixiya"], "s1");
  const oneOnly = nextSquadAxis(AXES, ["xiakong", "qianxiao", "katixiya"], "b_katixiya_xiaqian");
  for (const [name, got, want] of [
    ["B-046 Follow 空动作段 dt=0 不锁死", `${f.st.size > 0}:${fAfter}`, "true:1"],
    ["B-046 Tracker 空动作段 dt=0 不锁死", `${tr.st.size > 0}:${trAfter}`, "true:1"],
    ["normalizeDefs 去重双默认并补齐无默认", `${fixed}:${afterNorm}`, "true:10010"],
    ["setDefaultAxis 唯一切换默认并置顶", `${setOk}:${squadAxes(list, ["katixiya", "xiakong", "qianxiao"]).map(x => x.id).join()}`, "true:k3,k1,k2"],
    ["axisFor 换队切回优先新默认轴", axisFor(list, ["katixiya", "xiakong", "qianxiao"], "s1")?.id, "k3"],
    ["nextSquadAxis 三套轴循环轮切", `${cyc1.next.id}->${cyc2.next.id}->${cyc3.next.id}`, "k1->k2->k3"],
    ["nextSquadAxis 单人队多套轴也可轮切", soloCyc.next?.id, "s2"],
    ["nextSquadAxis 同队仅 1 套轴不切", `${oneOnly.list.length}:${oneOnly.next}`, "1:null"],
  ]) if (got !== want) fail(`${name}：得到 ${got}，应为 ${want}`);
}
/* 有人没认出：两个人里猜 */
const two = [null, "xin", "suisui"], twoAmb = [null, "rover", "suisui"], guess = (axes, seen, was, cur) => guessTeam(axes, seen, was, cur)?.join() ?? null, other = {...AXES.find(a => a.id === "b_xin_leisui"), id:"zz", team:["chun", "rover_an", "suisui"]};
for (const [name, got, want] of [["含这两人的只有一队，补上第三个", guess(AXES, two, null, "b_aimisi_anna"), "rover,xin,suisui"], ["刚才认全的就是那队，不算", guess(AXES, two, ["suisui", "xin", "rover"], "b_xin_leisui"), null],
  ["含这两人的有两队，不猜", guess([...AXES, other], twoAmb, null, "b_aimisi_anna"), null], ["正在用的轴含这两人，就当是它", guess([...AXES, other], twoAmb, ["xin", "rover", "suisui"], "zz"), "chun,rover,suisui"],
  ["只认出一个不猜", guess(AXES, [null, null, "suisui"], null, "b_xin_leisui"), null], ["没有含这两人的轴", guess(AXES, ["jingran", null, "rover"], null, "b_aimisi_anna"), null], ["三个都认出就是它", guess(AXES, ["a", "b", "c"], null, "b_aimisi_anna"), "a,b,c"]])
  if (got !== want) fail(`${name}：得到 ${got}，应为 ${want}`);
/* 默认位置（技能上方）：14 条轴各自宽、高不同，起点必须只有一个，且旧停靠位 team 自动回落到默认位 */
vm.runInThisContext(read("core.js") + "\nObject.assign(globalThis, {CAP, ROW2, STEP, ROOM, STRIP_LEFT_OUT, dockAt, placeStrip, editable, steps, zoneList});");
const {CAP, ROW2, STEP, STRIP_LEFT_OUT, dockAt, placeStrip, editable, segCount, segAt, steps, zoneList} = globalThis, stage16x9 = {W:1920, H:1080, off:0};
const bridgeCtx = vm.createContext({window:{__TAURI__:{core:{}, event:{}}}});
vm.runInContext(read("bridge.js") + "\nglobalThis.__bridge = {VIEW, BINDS, normHud, normView, normBinds};", bridgeCtx);
const {VIEW: bridgeView, BINDS: bridgeBinds, normHud, normView, normBinds} = bridgeCtx.__bridge;
const legBinds = normBinds({show:"End", next:"F9", prev:"Ctrl+F9", edit:"F10"});
const clashBinds = normBinds({show:"Delete", next:"F9", prev:"Ctrl+F9", edit:"F10"});
for (const [name, got, want] of [
  ["BINDS 默认切同队轴为 Delete", bridgeBinds.cycle, "Delete"],
  ["normBinds 老存档自动补 cycle=Delete", legBinds.cycle, "Delete"],
  ["normBinds 老存档已占 Delete 时 cycle 自动避让", `${clashBinds.show}|${clashBinds.cycle}`, "Delete|End"],
]) if (got !== want) fail(`${name}：得到 ${got}，应为 ${want}`);
const pickZones = hud => Object.fromEntries(zoneList(1920, 1080, 0, normHud(hud)).map(([n, x, y, w, h]) => [n, [x, y, w, h].join()]));
const zKey = pickZones("key"), zPad = pickZones("pad"), zEmpty = pickZones(""), zBad = pickZones("gamepad");
const sameOther5 = ["小地图与挑战进度", "Boss 血条", "计时器", "状态图标", "能量条与血条"].every(n => zKey[n] === zPad[n]);
for (const [name, got, want] of [
  ["VIEW 默认 hud 为 key", bridgeView.hud, "key"],
  ["hud 为空/乱写时按 key", [normHud(undefined), normHud(null), normHud(""), normHud("gamepad"), normHud("pad"), normHud("key")].join(), "key,key,key,key,pad,key"],
  ["normView 归一旧存档与非法值", [normView({scrim:.4}).hud, normView({hud:"bad"}).hud, normView({hud:"pad"}).hud].join(), "key,key,pad"],
  ["键鼠界面队伍栏与技能键避让区", `${zKey["队伍栏"]}|${zKey["技能键"]}`, "1728,200,122,360|1430,930,428,128"],
  ["手柄界面队伍栏与技能键避让区", `${zPad["队伍栏"]}|${zPad["技能键"]}`, "1716,187,164,381|1430,790,428,264"],
  ["其余五块避让区在两种界面下相同", sameOther5, true],
  ["非法或空 hud 的避让区回落键鼠", `${zEmpty["队伍栏"]}|${zEmpty["技能键"]}|${zBad["队伍栏"]}|${zBad["技能键"]}`, "1728,200,122,360|1430,930,428,128|1728,200,122,360|1430,930,428,128"],
]) if (got !== want) fail(`${name}：得到 ${got}，应为 ${want}`);
const keyPts = new Set(AXES.map((a, i) => {
  const N = segCount(a), gs = Array.from({length:N}, (_, j) => segAt(a, j));
  const w = Math.min(CAP, 320 + (i * 17) % (CAP - 319)), max = gs.some(g => steps(g) <= 3) ? 3 : 2, h = 44 + (gs.some(g => steps(g) > 7) ? ROW2 : 0) + (max - 1) * STEP;
  const p = dockAt("keys", stage16x9, w, h, w * .85, 1); return `${p.x},${p.y}`;
}));
const legacy = dockAt("team", stage16x9, 400, 112, 340, 1);
for (const [name, got, want] of [["14 条轴固定高度在技能上方只有一个起点", `${AXES.length}:${[...keyPts].join("|")}`, "14:1444,631"], ["旧停靠位 team 回落到技能上方", `${legacy.x},${legacy.y}`, "1444,631"]])
  if (got !== want) fail(`${name}：得到 ${got}，应为 ${want}`);
/* 插件模式：底衬换成压暗，递给后台的二进制开头和 plug.rs v3 读的一致 */
vm.runInThisContext(read("strip-image.js") + "\nglobalThis.__plugPad = {PLUG_LEFT, PLUG_PAD, PLUG_GAP, PLUG_MAX_PIECES, easeBezier, parseTransform, copyBytesOk, buildMotionSpec, planPieces};");
const {PLUG_LEFT, PLUG_PAD, PLUG_GAP, PLUG_MAX_PIECES, easeBezier, copyBytesOk, buildMotionSpec, planPieces} = globalThis.__plugPad;
/* T-P1 4.3：左边伸出 62 单位不出画面，停靠/摆放/拖动一致，窄屏左边优先 */
const mkBox = (W, H) => ({W, H, off:0, zones:[], home:{style:{}, classList:{toggle(){}}}, guide:{classList:{toggle(){}, remove(){}}}, el:{addEventListener(){}}});
const mkFakeStrip = size => {
  const listeners = {};
  return {w:460, h:147, cw:400, o:{size}, rect:{x:0, y:0, w:460 * size, h:147 * size, c:400 * size}, el:{style:{transform:"", getPropertyValue(){ return "0"; }}, classList:{contains:c => c === "edit"}, setPointerCapture(){}, addEventListener:(t, fn) => { listeners[t] = fn; }}, _ev:listeners};
};
const placed100 = mkFakeStrip(1), placed150 = mkFakeStrip(1.5), narrowStrip = mkFakeStrip(1.5);
placeStrip(mkBox(1920, 1080), placed100, {dx:-2000, by:0});
placeStrip(mkBox(1920, 1080), placed150, {dx:-2000, by:0});
placeStrip(mkBox(400, 1080), narrowStrip, {dx:-2000, by:0});
let dragPos = null;
const dragScene = mkBox(1920, 1080), dragStrip = mkFakeStrip(1.5);
dragStrip.rect = {x:200, y:300, w:690, h:220, c:600};
editable(dragScene, dragStrip, p => { dragPos = p; }, () => 1);
dragStrip._ev.pointerdown({pointerId:1, clientX:200, clientY:300, preventDefault(){}});
dragStrip._ev.pointermove({clientX:-999, clientY:300});
dragStrip._ev.pointerup({});
const dragPlaced = mkFakeStrip(1.5);
placeStrip(dragScene, dragPlaced, dragPos || {});
for (const [name, got, want] of [
  ["左伸出常量与 strip-image.js 一致", STRIP_LEFT_OUT, PLUG_LEFT - PLUG_PAD],
  ["150% 角色左侧左边界 93", dockAt("left", stage16x9, 690, 220, 500, 1.5).x, 93],
  ["100% 技能上方不变", `${dockAt("keys", stage16x9, 460, 147, 400, 1).x},${dockAt("keys", stage16x9, 460, 147, 400, 1).y}`, "1444,631"],
  ["150% 技能上方不变", `${dockAt("keys", stage16x9, 690, 220, 600, 1.5).x},${dockAt("keys", stage16x9, 690, 220, 600, 1.5).y}`, "1214,557.5"],
  ["100% 摆放最左不小于 62", placed100.rect.x, 62],
  ["150% 摆放最左不小于 93", placed150.rect.x, 93],
  ["窄屏停靠与摆放左边优先", `${dockAt("left", {W:400, H:1080, off:0}, 690, 220, 500, 1.5).x},${narrowStrip.rect.x}`, "93,93"],
  ["150% 拖到最左不小于 93", dragPlaced.rect.x, 93],
]) if (got !== want) fail(`${name}：得到 ${got}，应为 ${want}`);
const {dimOf, stripOrder, packRuns} = globalThis, packed = stripOrder({k:2, w:4, h:4, text:new Uint8Array(64).fill(7), mist:new Uint8Array(1).fill(9)}, {x:300, y:100}, .5, 1), head = new DataView(packed.buffer);
/* 这一例和 plug.rs 的单测是同一组数 */
const sparse = new Uint32Array(20); sparse[3] = 0xff000001; sparse[4] = 0x80000002; sparse[10] = 0x01000003;
for (const [name, got, want] of [["底衬 60% 压暗一半", dimOf(.6), .5], ["底衬为 0 不压暗", dimOf(0), 0], ["压暗最多 0.9", dimOf(1.2), .9], ["图比提词条往左上多出留白", [head.getInt32(0, true), head.getInt32(4, true)].join(), "40,-36"], ["宽高、压暗、柔化、不透明度、小图数、行范围", [head.getUint32(8, true), head.getUint32(12, true), head.getFloat32(16, true), head.getFloat32(20, true), head.getFloat32(24, true), head.getUint32(28, true), head.getUint32(32, true), head.getUint32(36, true), head.getUint32(40, true), head.getUint32(44, true)].join(), "4,4,0.5,19.5,1,0,0,4,0,4"], ["文字后面接雾", [packed.length, head.getUint32(48, true), head.getUint32(52, true), packed[56], packed[119], packed[120]].join(), "121,0,16,7,7,9"],
  ["透明处只记跳过几个", new Uint32Array(packRuns(new Uint8Array(sparse.buffer)).buffer.slice(0, 36)).join(), [3, 2, 0xff000001, 0x80000002, 5, 1, 0x01000003, 9, 0].join()], ["空档只有两个点不拆段", new Uint32Array(packRuns(new Uint8Array(Uint32Array.of(0xff000001, 0, 0, 0xff000002).buffer)).buffer.slice(0, 24)).join(), [0, 4, 0xff000001, 0, 0, 0xff000002].join()]])
  if (got !== want) fail(`${name}：得到 ${got}，应为 ${want}`);

/* T-P5 切轴动画纯函数单测：曲线精度、四种场景排布与进度 1 归位 */
for (const [t, want] of [[.1, .3597], [.25, .7348], [.5, .9388], [.75, .9900]]){
  const got = easeBezier(t);
  if (Math.abs(got - want) > .002) fail(`曲线 t=${t}：得到 ${got.toFixed(4)}，应为 ${want}`);
}
{
  const mkLn = (idx, {isCur = false, hasGrp = false, hasTag = true, from, fromOp, to, toOp, tagFromOp = 0, tagToOp = 0, contentW = 360, curBottom = 44}) =>
    ({idx, isCur, hasGrp, hasTag, from, fromOp, to, toOp, tagFromOp, tagToOp, contentW, curBottom, offBottom: 48});
  const checkScenario = (name, snap, stripW, stripH, k = 1.5) => {
    const W = stripW + PLUG_LEFT + PLUG_PAD, H = stripH + PLUG_PAD * 2;
    const w = Math.ceil(W * k), h = Math.ceil(H * k);
    const plan = planPieces(buildMotionSpec(snap, W, H, w, h, k));
    if (plan.count < 1 || plan.count > PLUG_MAX_PIECES) return fail(`${name}：小图数异常 ${plan.count}`);
    if (!copyBytesOk(w, h, plan.usedBottom - plan.usedTop)) fail(`${name}：拷贝量超改前 used=${plan.usedTop}..${plan.usedBottom}/${h}`);
    const bodyPieces = [], offPieces = [];
    for (const pc of plan.pieces){
      if (pc.sy >= plan.bodyTop && pc.sy + pc.sh <= plan.bodyBottom) bodyPieces.push(pc);
      else offPieces.push(pc);
      if (pc.sx < 0 || pc.sy < plan.usedTop || pc.sx + pc.sw > w || pc.sy + pc.sh > plan.usedBottom)
        fail(`${name}：小图越界 ${JSON.stringify(pc)}`);
    }
    // 任意两个小图源矩形不重叠
    for (let i = 0; i < plan.pieces.length; i++){
      for (let j = i + 1; j < plan.pieces.length; j++){
        const a = plan.pieces[i], b = plan.pieces[j];
        const ov = a.sx < b.sx + b.sw && a.sx + a.sw > b.sx && a.sy < b.sy + b.sh && a.sy + a.sh > b.sy;
        if (ov) fail(`${name}：小图 ${i} 与 ${j} 重叠`);
      }
    }
    // 留白小图不压正文（隔至少 4px）且彼此之间隔至少 4px
    for (let i = 0; i < offPieces.length; i++){
      const a = offPieces[i];
      if (a.sy + a.sh > plan.bodyTop - PLUG_GAP && a.sy < plan.bodyBottom + PLUG_GAP)
        fail(`${name}：留白小图 ${i} 压正文/间距不足 4px`);
      for (let j = i + 1; j < offPieces.length; j++){
        const b = offPieces[j];
        const near = a.sx < b.sx + b.sw + PLUG_GAP && a.sx + a.sw + PLUG_GAP > b.sx && a.sy < b.sy + b.sh + PLUG_GAP && a.sy + a.sh + PLUG_GAP > b.sy;
        if (near) fail(`${name}：留白小图 ${i} 与 ${j} 间距不足 4px`);
      }
    }
    // 进度 1 时正文内每行正好落在正文原位
    for (const pc of bodyPieces){
      if (Math.abs(pc.x1 - pc.sx) > .01 || Math.abs(pc.y1 - pc.sy) > .01 || Math.abs(pc.s1 - 1) > 1e-4 || Math.abs(pc.a1 - 1) > 1e-4)
        fail(`${name}：进度 1 未归位 ${JSON.stringify(pc)}`);
    }
  };

  // 1. 往后翻
  checkScenario("往后翻", {
    hasMsg: false, linesFromOp: 1, linesToOp: 1, msgFromOp: 0, msgToOp: 0, msgW: 360,
    lines: [
      mkLn(0, {hasGrp: true, from: {ty: 0, s: 1}, fromOp: 1, to: {ty: -26, s: .8}, toOp: 0, tagFromOp: 0, tagToOp: 0}),
      mkLn(1, {isCur: true, from: {ty: 39, s: .75}, fromOp: .8, to: {ty: 0, s: 1}, toOp: 1, tagFromOp: 1, tagToOp: 0}),
      mkLn(2, {from: {ty: 73, s: .75}, fromOp: .58, to: {ty: 39, s: .75}, toOp: .8, tagFromOp: 1, tagToOp: 1}),
      mkLn(3, {from: {ty: 107, s: .75}, fromOp: 0, to: {ty: 73, s: .75}, toOp: .58, tagFromOp: 1, tagToOp: 1}),
    ]
  }, 420, 112);

  // 2. 往前翻（新 nx 的号牌从 0 淡入，底部旧行淡出）
  checkScenario("往前翻", {
    hasMsg: false, linesFromOp: 1, linesToOp: 1, msgFromOp: 0, msgToOp: 0, msgW: 360,
    lines: [
      mkLn(0, {isCur: true, hasGrp: true, from: {ty: -26, s: .8}, fromOp: 0, to: {ty: 0, s: 1}, toOp: 1, tagFromOp: 0, tagToOp: 0}),
      mkLn(1, {from: {ty: 0, s: 1}, fromOp: 1, to: {ty: 39, s: .75}, toOp: .8, tagFromOp: 0, tagToOp: 1}),
      mkLn(2, {from: {ty: 39, s: .75}, fromOp: .8, to: {ty: 73, s: .75}, toOp: .58, tagFromOp: 1, tagToOp: 1}),
      mkLn(3, {from: {ty: 73, s: .75}, fromOp: .58, to: {ty: 107, s: .75}, toOp: 0, tagFromOp: 1, tagToOp: 1}),
    ]
  }, 420, 112);

  // 3. 连按（半路接力）
  checkScenario("连按", {
    hasMsg: false, linesFromOp: 1, linesToOp: 1, msgFromOp: 0, msgToOp: 0, msgW: 360,
    lines: [
      mkLn(0, {from: {ty: 14, s: .91}, fromOp: .93, to: {ty: -26, s: .8}, toOp: 0, tagFromOp: .4, tagToOp: 0}),
      mkLn(1, {isCur: true, from: {ty: 51, s: .75}, fromOp: .71, to: {ty: 0, s: 1}, toOp: 1, tagFromOp: 1, tagToOp: 0}),
      mkLn(2, {from: {ty: 86, s: .75}, fromOp: .35, to: {ty: 39, s: .75}, toOp: .8, tagFromOp: 1, tagToOp: 1}),
      mkLn(3, {from: {ty: 112, s: .75}, fromOp: 0, to: {ty: 73, s: .75}, toOp: .58, tagFromOp: 1, tagToOp: 1}),
    ]
  }, 420, 112);

  // 4. 5 段加提示语（超过留白容量时按规则丢最淡的，其余不重叠不压正文不超拷贝量）
  checkScenario("5段加提示语(出现)", {
    hasMsg: true, linesFromOp: 1, linesToOp: 0, msgFromOp: 0, msgToOp: 1, msgW: 380,
    lines: [
      mkLn(0, {isCur: true, from: {ty: 0, s: 1}, fromOp: 1, to: {ty: 0, s: 1}, toOp: 1, tagFromOp: 0, tagToOp: 0}),
      mkLn(1, {from: {ty: 39, s: .75}, fromOp: .8, to: {ty: 39, s: .75}, toOp: .8, tagFromOp: 1, tagToOp: 1}),
      mkLn(2, {from: {ty: 73, s: .75}, fromOp: .58, to: {ty: 73, s: .75}, toOp: .58, tagFromOp: 1, tagToOp: 1}),
      mkLn(3, {from: {ty: 107, s: .75}, fromOp: .58, to: {ty: 107, s: .75}, toOp: .58, tagFromOp: 1, tagToOp: 1}),
      mkLn(4, {from: {ty: 141, s: .75}, fromOp: .58, to: {ty: 141, s: .75}, toOp: .58, tagFromOp: 1, tagToOp: 1}),
    ]
  }, 440, 180);
  checkScenario("5段加提示语(收起)", {
    hasMsg: false, linesFromOp: 0, linesToOp: 1, msgFromOp: 1, msgToOp: 0, msgW: 380,
    lines: [
      mkLn(0, {isCur: true, from: {ty: 0, s: 1}, fromOp: 1, to: {ty: 0, s: 1}, toOp: 1, tagFromOp: 0, tagToOp: 0}),
      mkLn(1, {from: {ty: 39, s: .75}, fromOp: .8, to: {ty: 39, s: .75}, toOp: .8, tagFromOp: 1, tagToOp: 1}),
      mkLn(2, {from: {ty: 73, s: .75}, fromOp: .58, to: {ty: 73, s: .75}, toOp: .58, tagFromOp: 1, tagToOp: 1}),
      mkLn(3, {from: {ty: 107, s: .75}, fromOp: .58, to: {ty: 107, s: .75}, toOp: .58, tagFromOp: 1, tagToOp: 1}),
      mkLn(4, {from: {ty: 141, s: .75}, fromOp: .58, to: {ty: 141, s: .75}, toOp: .58, tagFromOp: 1, tagToOp: 1}),
    ]
  }, 440, 180);
}
if (!bad) console.log("通过  界面代码静态检查"); process.exit(bad ? 1 : 0);
