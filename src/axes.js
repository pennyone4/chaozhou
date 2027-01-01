/* 角色表、动作写法、文字轴解析、切人对位。纯数据与纯函数，不碰界面，Node 里也能直接跑（见 _collab/reference/axis-check.mjs）。 */
const ELS = [["fusion","热熔"],["glacio","冷凝"],["electro","导电"],["aero","气动"],["spectro","衍射"],["havoc","湮灭"]];
/* id 名字 简称 拼音 [别名]；简称在全表内唯一 */
const ROSTER = {
  fusion: "安娜 安 an na 娜|景燃 景 jing ran|达妮娅 达 da ni ya|爱弥斯 爱 ai mi si 爱弥|莫宁 莫 mo ning|嘉贝莉娜 嘉 jia bei li na 嘉贝|露帕 帕 lu pa|布兰特 船 bu lan te 布,船长|长离 离 chang li|安可 可 an ke|炽霞 炽 chi xia|莫特斐 斐 mo te fei",
  glacio: "穗穗 穗 sui sui|洛瑟菈 洛 luo se la 瑟,洛瑟|绯雪 绯 fei xue|珂莱塔 珂 ke lai ta|折枝 折 zhe zhi|凌阳 凌 ling yang|釉瑚 釉 you hu|白芷 白 bai zhi|散华 散 san hua",
  electro: "锁暝 锁 suo ming|心 心 xin|漂泊者·导电 雷 lei zhu 雷主,雷漂|丽贝卡 丽 li bei ka|奥古斯塔 日 ao gu si ta 奥|相里要 要 xiang li yao 相里|吟霖 吟 yin lin|卡卡罗 罗 ka ka luo|卜灵 卜 bu ling|灯灯 灯 deng deng|渊武 渊 yuan wu",
  aero: "清宵 清 qing xiao|西格莉卡 西 xi ge li ka|仇远 仇 qiu yuan|尤诺 月 you nuo 尤|夏空 夏 xia kong|卡提希娅 卡 ka ti xi ya 卡提|忌炎 忌 ji yan|漂泊者·气动 风 feng zhu 风主,风漂|鉴心 鉴 jian xin|秧秧 秧秧 yang yang|秋水 秋 qiu shui",
  spectro: "露希尔 希 lu xi er|莉莉 莉 li li|露西 露 lu xi|陆·赫斯 陆 lu he si 陆赫斯|琳奈 琳 lin nai|赞妮 赞 zan ni|菲比 菲 fei bi|守岸人 守 shou an ren 守岸,岸宝|今汐 汐 jin xi 今|漂泊者·衍射 光 guang zhu 光主,光漂|维里奈 维 wei li nai 维里",
  havoc: "秧秧·玄翎 秧 xuan ling 玄,玄翎|千咲 千 qian xiao|弗洛洛 弗 fu luo luo|坎特蕾拉 坎 kan te lei la 坎特|洛可可 洛可可 luo ke ke|椿 椿 chun|漂泊者·湮灭 暗 an zhu 暗主,暗漂|丹瑾 丹 dan jin|桃祈 桃 tao qi"
};
const CH = {}, ALIAS = [];
for (const [el, eln] of ELS) ROSTER[el].split("|").forEach(s => {
  const p = s.split(" "), n = p[0], extra = /[^a-z]/.test(p[p.length-1]) ? p.pop().split(",") : [], py = p.slice(2);
  const rover = n.startsWith("漂泊者"), id = rover ? "rover_" + py[0] : py.join("");
  CH[id] = {id, n, s:p[1], el, eln, img:rover ? "rover" : id, py:py.join(""), ini:py.map(x => x[0]).join(""), al:[...extra]};
  [n, p[1], ...extra].forEach(a => ALIAS.push([a, id]));
});
const FULL_ALIAS = {"洛瑟拉":"luosela"}, ROVER_DEF = "rover_yan" in CH ? "rover_yan" : "rover_guang";
/* 漂泊者四属性的无歧义写法（如风主、气动漂泊者、漂泊者（气动）、风属性漂泊者）一律直接认出，不卡确认也不错认成默认属性 */
const ROVER_FORMS = {
  rover_lei: ["导电", "雷"],
  rover_feng: ["气动", "风", "气"],
  rover_guang: ["衍射", "光"],
  rover_an: ["湮灭", "暗"]
};
for (const [id, tags] of Object.entries(ROVER_FORMS)){
  if (!CH[id]) continue;
  const full = tags[0], sh = tags[1];
  const variants = [
    ...tags.map(t => t + "主"),
    sh + "漂", full + "漂泊者", sh + "漂泊者",
    full + "属性漂泊者", sh + "属性漂泊者",
    "漂泊者" + full, "漂泊者" + sh,
    "漂泊者-" + full, "漂泊者-" + sh,
    "漂泊者·" + sh,
    `漂泊者（${full}）`, `漂泊者(${full})`,
    `漂泊者（${sh}）`, `漂泊者(${sh})`,
    `漂泊者（${full}属性）`, `漂泊者(${full}属性)`,
    `漂泊者（${sh}属性）`, `漂泊者(${sh}属性)`
  ];
  for (const a of variants){
    FULL_ALIAS[a] = id;
    if (!CH[id].al.includes(a)) CH[id].al.push(a);
  }
}
for (const [a, id] of Object.entries(FULL_ALIAS)){
  if (!ALIAS.some(x => x[0] === a && x[1] === id)) ALIAS.push([a, id]);
}
ALIAS.push(["漂泊者", ROVER_DEF], ["漂", ROVER_DEF]);
ALIAS.sort((a, b) => b[0].length - a[0].length);
const FULL = new Map(), SHORT = new Map(), OTHER_ALIAS = new Map(), ROVER_IDS = Object.keys(CH).filter(id => CH[id].img === "rover");
for (const h of Object.values(CH)){ FULL.set(h.n, h.id); SHORT.set(h.s, h.id); }
for (const [a, id] of Object.entries(FULL_ALIAS)) FULL.set(a, id);
for (const [a, id] of ALIAS) if (!FULL.has(a) && !SHORT.has(a) && a !== "漂泊者" && a !== "漂"){
  if (!OTHER_ALIAS.has(a)) OTHER_ALIAS.set(a, []);
  if (!OTHER_ALIAS.get(a).includes(id)) OTHER_ALIAS.get(a).push(id);
}
const hasLongNick = team => Array.isArray(team) && team.some(c => CH[c] && [...CH[c].s].length >= 2);
/* 识字常见的误读，和“同样长、只差一个字的全名”一起当候选；只给候选让用户点，不替他定（ADR-019） */
const MISREAD = {"干呋":"千咲","干咲":"千咲","千呋":"千咲","秧秧吆翎":"秧秧·玄翎","氵各莅":"洛瑟菈"};
const nearNames = w => MISREAD[w] ? [FULL.get(MISREAD[w])] : w.length < 2 ? [] : Object.values(CH).filter(h => h.n.length === w.length && [...h.n].filter((c, i) => c !== w[i]).length === 1).map(h => h.id);
/* null = 直接认；非空数组 = 问用户并给候选；空数组 = 完全不认识，只给“换别人” */
function nameAsk(who){
  const w = simp(String(who || "").trim());
  if (!w) return [];
  if (FULL.has(w)) return null;
  if (w === "漂泊者" || w === "漂") return [...ROVER_IDS];
  if (SHORT.has(w)){
    const owner = SHORT.get(w);
    const others = Object.values(CH).filter(h => h.id !== owner && h.n.includes(w)).map(h => h.id);
    return others.length ? [owner, ...others] : null;
  }
  if (OTHER_ALIAS.has(w)) return [...OTHER_ALIAS.get(w)];
  return nearNames(w);
}
const findChar = s => (ALIAS.find(a => a[0] === s) || [])[1] || null;
const charAt = s => { const a = ALIAS.find(a => s.startsWith(a[0])); return a ? {c:a[1], len:a[0].length} : null; };

/* ---------- OCR 预清洗（仅对 OCR 输出运行，不改手动直贴的原始结构） ---------- */
/* 组件常把同一行拆成几块，先后还会乱：按位置把挨着的块拼回一行，再从上到下排。左右分栏的图（两块隔得很远）保持组件给的先后 */
function ocrRows(lines, boxes){
  if (!Array.isArray(boxes) || boxes.length !== lines.length || boxes.some(b => !(b[3] > 0))) return lines.join("\n");
  const beside = (a, b) => Math.min(a.y + a.h, b.y + b.h) - Math.max(a.y, b.y) > Math.min(a.h, b.h) * .5;
  const rows = [];
  lines.map((text, i) => ({text, i, x:boxes[i][0], y:boxes[i][1], w:boxes[i][2], h:boxes[i][3]})).sort((a, b) => a.x - b.x).forEach(p => {
    const row = rows.find(r => { const q = r[r.length-1]; return beside(p, q) && p.x - (q.x + q.w) < Math.max(p.h, q.h) * 3; });
    if (row) row.push(p); else rows.push([p]);
  });
  const top = r => Math.min(...r.map(p => p.y)), first = r => Math.min(...r.map(p => p.i));
  const columns = rows.some(a => rows.some(b => a !== b && a.some(p => b.some(q => beside(p, q)))));
  return rows.sort((a, b) => columns ? first(a) - first(b) : top(a) - top(b)).map(r => r.map(p => p.text).join(" ")).join("\n");
}
/* 截图里一行放不下会自动换行，后半截没有角色名：接回上一行，不然整截会丢 */
function joinWrapped(lines){
  const out = [];
  for (const l of lines){
    const prev = out[out.length-1];
    const own = /^[【\[]/.test(l) || PROSE_HEAD.test(l) || ROUND_HEAD.test(l) || /^(?:启动|起手|开局|循环)/.test(l);
    const open = prev && !own && !PROSE_HEAD.test(prev) && leadOf(formNames(splitInlineSegs(formNames(prev.replace(/^(?:启动|起手|循环)[轴轮]?\s*[：:]\s*/, ""))).pop() || ""));
    const half = prev && !own && (/^[，,]/.test(l) || /[，,\-变切强长]\s*$|(?:^|[，,：:变切])\s*[\u4e00-\u9fff]$/.test(prev));
    const acts = open && /^[，,\-]?\s*[AaEeZzRrQqFf\d闪跳强长下（(]/.test(l) && !leadOf(formNames(l)) && (p => p.a.some(t => typeof t === "string") && !(p.len > 6 && p.bad / p.len > .45))(parseActs(splitInlineSegs(l)[0] || ""));
    if (acts || half) out[out.length-1] = prev + l; else out.push(l);
  }
  return out;
}
function cleanOcrText(raw){
  let text = String(raw || "").replace(/\r\n?/g, "\n"), fixes = 0;
  const tags = [], mark = (n, tag) => { if (!n) return; fixes += n; if (tag && !tags.includes(tag) && tags.length < 3) tags.push(tag); };
  const sub = (re, rep, tag) => {
    let n = 0;
    text = text.replace(re, (...a) => { n++; return typeof rep === "function" ? rep(...a) : rep; });
    mark(n, tag);
  };
  // 1. 合并 WinRT 简体中文输出在汉字之间、汉字与中文标点之间、强/长与键位之间插入的多余空格
  let spFixes = 0;
  for (let pass = 0; pass < 4; pass++){
    let hit = 0;
    text = text
      .replace(/([\u4e00-\u9fff])[ \t]+([\u4e00-\u9fff])/g, (_, a, b) => (hit++, a + b))
      .replace(/([\u4e00-\u9fff])[ \t]+([：，。、；（）【】？！])/g, (_, a, b) => (hit++, a + b))
      .replace(/([A-Za-z0-9])[ \t]+([（【])/g, (_, a, b) => (hit++, a + b))
      .replace(/([：，。、；（）【】？！])[ \t]+([\u4e00-\u9fffA-Za-z0-9：，。、；（）【】？！])/g, (_, a, b) => (hit++, a + b))
      .replace(/(强化?|长按?|高亮)[ \t]+([AaEeZzRrQq]\d?)/g, (_, a, b) => (hit++, a + b))
      .replace(/\([ \t]+/g, () => (hit++, "("))
      .replace(/[ \t]+\)/g, () => (hit++, ")"));
    spFixes += hit;
    if (!hit) break;
  }
  mark(spFixes, "空格合并");
  // 识字会把行首的【名字】读成〖名字〕（名字〗等，把名字里的间隔点读成别的符号，还会丢掉名字后面的冒号
  const ROVER_EL_NORM = {"导电":"导电","雷":"导电","气动":"气动","风":"气动","气":"气动","衍射":"衍射","光":"衍射","湮灭":"湮灭","暗":"湮灭"};
  sub(/漂泊者[ \t]*[（(][ \t]*(导电|導電|衍射|湮灭|湮滅|气动|氣動|雷|光|暗|风|風|气|氣)(?:[属屬]性)?[ \t]*[）)]/g, (_, e) => "漂泊者·" + ROVER_EL_NORM[simp(e)], "角色名规整");
  sub(/(秧秧|泊者|陆)[ \t]*[．•・。.，,·\-－—][ \t]*(?=玄翎|导电|導電|衍射|湮灭|湮滅|气动|氣動|赫斯)/g, (m, a) => a + "·");
  let hdFixes = 0;
  text = text.split("\n").map(l => l
    .replace(/^\s*([【〖〔\[（(])[ \t]*([\u4e00-\u9fff][^】〗〕\]）)：:]{0,9}?)[ \t]*([】〗〕\]）)])[ \t]*[：:．·。.,，]?[ \t]*/, (m, lb, name, rb) => {
      const n = name.trim(), out = `【${n}】：`;
      if (/[（(]/.test(lb) && /[）)]/.test(rb) && !findChar(n) && !(nameAsk(n) || []).length) return m;      /* 普通括号备注不动 */
      if (m.replace(/\s/g, "") !== out) hdFixes++; return out; })
    .replace(/^(【[^】]+】：)变[ \t]*(æ|奏)?[ \t]*-?[ \t]*(?=[AaEeZzRrQqFf强长跳闪（(])/, (m, a, b) => { if (b !== "奏") hdFixes++; return a + "变奏-"; })).join("\n");
  mark(hdFixes, "角色名规整");
  // 标题后的冒号常读成顿号、句点；“莫”后面跟字母时常读成 Ä（之后照样要用户确认是莫宁还是莫特斐）
  sub(/^([ \t]*(?:启动|起手|循环)[轴轮]?)[ \t]*[、．.。，,;；·][ \t]*/gm, (m, a) => a + "：", "标题规整");
  sub(/^([ \t]*第[一二三四五六七八九十\d]+轮[ \t]*[（(][^）)\n]*[）)])[ \t]*[·．.。、]?[ \t]*(?=[^\s：:])/gm, (m, a) => a + "：", "标题规整");
  // 键位旁边的固定误读：1 读成 l、Q 读成 0、Z 读成乙、E 读成巳、逗号读成 t 或《、爱读成爰
  sub(/([Aa])[ \t]*[lI|][ \t]*(?=[\dA-Z闪跳，,。\s]|$)/gm, (m, a) => a + "1", "键位规整");
  sub(/([Aa]\d*)[ \t]+(?=\d)/g, (m, a) => a, "键位规整");
  sub(/([A-Za-z]\d*)0(?!\d)/g, (m, a) => a + "Q", "键位规整");
  sub(/[ \t]*乙/g, "Z", "键位规整"); sub(/巳/g, "E", "键位规整");
  sub(/([A-Z\d])t(?=\s|$)|[ \t]*《[ \t]*/gm, (m, a) => (a || "") + "，", "标点规整"); sub(/。[ \t]*(?=变|切)/g, "，", "标点规整");
  sub(/爰/g, "爱", "角色名规整"); sub(/(^|[，,：:；;→变切]\s*)右(?=\s*[Aa]\d)/gm, (m, a) => a + "爱", "角色名规整");
  // 单字角色名偶尔读成带点的字母（Ä ü æ）：看不出是谁，留个问号让用户选，不替他猜
  sub(/(^|[，,：:；;→变切]\s*)[ÄäÖöÜüÆæ]+[ \t]*(?=[A-Za-z])/gm, (m, a) => a + "？", "角色名待选");
  // 2. 常见 OCR 箭号规整
  sub(/>>+|-->|->|=>|➡/g, "→", "箭号规整");
  // 3. 常见黑话与 OCR 写法规整
  sub(/下落(?:攻击|[Aa])/g, "下落", "下落a→下落");
  sub(/(?<![协奏值满])满切人?/g, "协奏满切", "满切→协奏满切");
  sub(/大招(?![ \t]*[Qq])/g, "R", "大招→R");
  // 压缩行内多余连续空格，保留换行与段间单空格
  text = text.split("\n").map(l => l.replace(/[ \t]{2,}/g, " ").trim()).filter(Boolean);
  const joined = joinWrapped(text); mark(text.length - joined.length, "换行接回"); text = joined.join("\n");
  return {text, fixes, tags};
}

/* 同一张图按几种倍数各识一遍，挑解析结果最好的一份：动作多、认得出角色、标红少 */
function pickOcrText(texts){
  let best = null, top = -Infinity; const all = [];
  for (const raw of texts){
    const c = cleanOcrText(raw), p = parseText(c.text), L = [...p.open, ...p.loop], acts = L.flatMap(g => g.a);
    all.push(L);
    const keys = (acts.filter(t => typeof t === "string").join("").match(/[AEZRQF]/g) || []).length, bad = acts.filter(t => typeof t !== "string").length;
    const known = L.filter(g => { const q = nameAsk(g.who); return q === null ? g.c : q.length; }).length, score = keys + 3 * known - 2 * bad;
    if (score > top){ top = score; best = {...c, L}; }
  }
  /* 这一份没读出是谁的段：先看别的倍数读到的（动作一样、前后至少一边的人也对得上）；
     再不行看队伍：全轴正好三个人，前后两段已是其中两位，相邻不会是同一人，那就只能是第三位。推不出就留给用户选 */
  if (best){
    const key = g => g ? g.a.map(t => t.bad || t).join() : "", names = [];
    best.L.forEach((g, i) => { if (!/^？\d/.test(g.who)) return;
      const hit = all.filter(L => L !== best.L).flatMap(L => L.filter((o, j) => o.c && key(o) === key(g) && [-1, 1].some(d => L[j+d]?.c && L[j+d].c === best.L[i+d]?.c)));
      const team = [...new Set(best.L.map(o => o.c).filter(Boolean))], a = best.L[i-1]?.c, b = best.L[i+1]?.c, third = team.length === 3 && a && b && a !== b ? team.find(c => c !== a && c !== b) : null;
      names.push(new Set(hit.map(o => o.c)).size === 1 ? hit[0].who : third ? best.L.find(o => o.c === third).who : ""); });
    let k = 0;
    best.text = best.text.replace(/(^|[，,：:；;→变切]\s*)？(?=[A-Za-z])/gm, (m, a) => { const n = names[k++]; if (!n) return m; best.fixes++; return a + n; });
    delete best.L;
  }
  return best || {text:"", fixes:0, tags:[]};
}

/* ---------- 解析 ---------- */
const TRAD = Object.fromEntries([..."愛爱彌弥寧宁閃闪變变啟启動动機机達达婭娅離离維维裡里贊赞諾诺協协滿满軸轴環环聲声擊击長长強强處处決决諧谐開开奧奥達达這这極极轉转爾尔風风氣气導导電电滅灭屬属"].reduce((a, c, i, s) => (i % 2 ? a : [...a, [c, s[i+1]]]), []));
const simp = s => s.replace(/./g, c => TRAD[c] || c);
const TOKEN = /大招?[Qq]|[Qq]大招?|声骸[Qq]|[Qq]声骸|共鸣技能[Ee]|共鸣解放[Rr]|(强化?|高亮|长按?)(?=[AaEeZzRrQq])([AaEeZzRrQq]\d?)|变奏(?:入场|进场|登场)?|变(?=[AaEeZzRrQqFf闪跳落])|延奏|谐度破坏技?|谐破|处决|重击|普攻|共鸣解放|共鸣技能|大招|声骸|闪避反击|闪避|闪反|下落攻击|下落[Aa]|下落|空落|空中?[Ee]|二段跳|(?:跳跃|跳)(?:[*×xX](\d+))?|[Rr]终结|二段[Rr]|([1-9])[Aa]|([Aa])([1-9]+)|闪|[Aa]+|[ZzEeRrQqFf]\d?|落/g;
const NORM = {"大招Q":"R","大Q":"R","Q大招":"R","Q大":"R","声骸Q":"Q","Q声骸":"Q","共鸣技能E":"E","共鸣解放R":"R","重击":"Z","普攻":"A","共鸣解放":"R","共鸣技能":"E","大招":"R","声骸":"Q","闪避":"闪","闪反":"闪","闪避反击":"闪","下落攻击":"下落","下落A":"下落","空落":"下落","落":"下落","处决":"F","谐破":"F","谐度破坏":"F","谐度破坏技":"F","二段跳":"跳×2","空E":"空E","空中E":"空E","R终结":"R2","二段R":"R2"};
const isAscDigits = ds => { for (let i = 1; i < ds.length; i++) if (ds.charCodeAt(i) !== ds.charCodeAt(i - 1) + 1) return false; return true; };
function normToken(m, pre, base, jumpN, countA, aHead, aDigits){
  if (base) return (/长/.test(pre) ? "长" : "强") + base.toUpperCase();
  if (countA){ const n = +countA; return n <= 6 ? "A".repeat(n) : "A×" + n; }
  if (aHead && aDigits){
    if (aDigits.length === 1) return aDigits === "1" ? "A" : "A" + aDigits;
    if (isAscDigits(aDigits)){
      if (aDigits[0] === "1") return aDigits.length <= 6 ? "A".repeat(aDigits.length) : "A×" + aDigits.length;
      return [...aDigits].map(d => "A" + d).join("");
    }
    return null;
  }
  if (/^二段跳$/.test(m)) return "跳×2";
  if (/^(?:跳跃|跳)/.test(m)) return jumpN ? "跳×" + jumpN : "跳";
  if (/^变(?:奏|$|(?=[AaEeZzRrQqFf闪跳落]))/.test(m)) return "变奏";
  const up = m.toUpperCase();
  if (NORM[up]) return NORM[up];
  if (/^空中?[Ee]$/.test(m)) return "空E";
  if (/^(?:[Rr]终结|二段[Rr])$/.test(m)) return "R2";
  if (/^下落[Aa]$/.test(m)) return "下落";
  if (/^[Aa]+$/.test(m)) return up;
  if (/^[ZzEeRrQqFf]\d?$/.test(m)) return up;
  return NORM[m] || m;
}
function parseSingleAct(t){
  const s = t.trim();
  if (!s || s.length > 8 || /[（()）【】\s,，、]/.test(s)) return null;
  const r = parseActs(s);
  if (r.bad || r.x || r.n || r.a.length !== 1 || typeof r.a[0] !== "string") return null;
  return r.a[0];
}
function parseActs(s){
  const out = [], notes = []; let x = "", bad = 0, sep = true;
  const push = t => {
    const p = out[out.length-1];
    if (t === "跳" && p && /^跳/.test(p)) out[out.length-1] = "跳×" + (+(p.split("×")[1] || 1) + 1);
    else if (t === "A" && p && /^A+$/.test(p) && p.length < 8 && out.join) out[out.length-1] = p + "A";
    else out.push(t);
  };
  const SEP = /[\s\-–—+/,，、·]/;
  const eat = seg => {
    if (!seg) return;
    if (/^[\s\-–—+/,，、·]+$/.test(seg)){ sep = true; return; }
    /* 动作后面紧跟的问号是“可选”（AI 指令就这么教的）；单独一个问号是“看不清”，照样标红 */
    const junk = (u, tight) => { const p = out[out.length-1]; if (tight && /^[?？]/.test(u) && typeof p === "string"){ if (!p.endsWith("?")) out[out.length-1] = p + "?"; u = u.slice(1); } if (u){ out.push({bad:u}); bad += u.length; } };
    const glued = !sep && !SEP.test(seg[0]);
    seg.split(/[\s\-–—,，、·+/]+/).filter(Boolean).forEach((p, pi) => {
      let last = 0; p.replace(TOKEN, (m, pre, base, j, countA, aHead, aDigits, at) => {
        if (at > last) junk(p.slice(last, at), last > 0 || !pi && glued);
        const tokVal = normToken(m, pre, base, j, countA, aHead, aDigits);
        if (tokVal === null){ out.push({bad:m}); bad += m.length; }
        else push(tokVal);
        last = at + m.length; return m;
      });
      if (last < p.length) junk(p.slice(last), last > 0 || !pi && glued);
    });
    sep = SEP.test(seg[seg.length - 1]);
  };
  const cond = t => /协奏.{0,2}满|满协奏|^满切人?$/.test(t) ? "协奏满" : /合轴/.test(t) ? "合轴" : /后撤/.test(t) ? "后撤步" : /^同奏(?:切人?)?$|同奏切/.test(t) ? "同奏" : null;
  s = s.replace(/(强化?|长按?|高亮)\s+(?=[AaEeZzRrQq])/g, "$1");
  s = s.replace(/合轴(?!点)切?人?/g, () => (x = "合轴", " "))
    .replace(/(?<![（(])(满协奏|协奏值?满)切?人?(?![）)])/g, () => (x = "协奏满", " "))
    .replace(/(?<![（(])同奏切人?(?![）)])/g, () => (x = "同奏", " "));
  /* 括号紧跟在动作后面：长按 → 改前一个动作；切人条件 → 收尾；单个合法动作如 (A)/(E) → 可选动作 A?/E?；其余进备注。紧挨单字母动作的【招式名】表示强化版；分隔开的短招式名作独立动作 */
  s.split(/(（[^）]*）|\([^)]*\)|【[^】]*】(?:[*×xX]\d+)?)/).forEach(part => {
    if (/^[（(]/.test(part)){ const t = part.slice(1, -1).trim(), c = cond(t), p = out[out.length-1];
      if (c) x = c; else if (/^长按|按住/.test(t) && typeof p === "string"){ out[out.length-1] = "长" + p.replace(/^长/, ""); if (t.length > 2) notes.push(t); }
      else if (t === "?" || t === "？" || /^(可选|有就打)/.test(t)){ if (typeof p === "string") out[out.length-1] = p + "?"; }
      else {
        const optAct = parseSingleAct(t);
        if (optAct) out.push(optAct.endsWith("?") ? optAct : optAct + "?");
        else if (t) notes.push(t);
      }
    }
    else if (/^【/.test(part)){
      const bm = part.match(/^【([^】]+)】(?:[*×xX](\d+))?$/), nm = bm ? bm[1].trim() : "", mul = bm && bm[2] || "", p = out[out.length-1];
      if (nm){
        if (!sep && typeof p === "string" && /^[EZAR]$/.test(p)){ out[out.length-1] = "强" + p + (mul ? "×" + mul : ""); notes.push(nm); }
        else if (sep && !nm.includes("·") && [...nm].length <= 6) push(mul ? nm + "×" + mul : nm);
        else notes.push(nm);
      }
      sep = false;
    }
    else eat(part);
  });
  return {a:out, x, n:[...new Set(notes)].filter(Boolean).join("，"), bad, len:s.replace(/\s/g, "").length};
}
const PROSE_HEAD = /^(?:技能缩写|按键说明|图例|注|注意|说明|提示|备注|小贴士|补充|参考|文字轴|配置|切人|共鸣效率|难度)\s*[：:]|^(?:队伍输出流程|队伍组成|配队思路|输出思路|手法说明|轴说明|推荐配队)(?:[：:\s（(]|$)|^处决位置|^文字轴[^A-Za-z]{0,3}$/;
const ACT_START = /^(?:[1-9][Aa]|[AaEeZzRrQqFf]|强化?|高亮|长按?|变奏|变(?=[AaEeZzRrQqFf闪跳落])|延奏|闪|跳|二段跳|空中?[Ee]|二段[Rr]|下落|空落|落|重击|普攻|大招|声骸|共鸣|处决|谐破|谐度破坏|[（(【])/;
const SYNC_CHARS = new Set(["suoming", "xin", "jinxi"]);
function matchIntroLead(str){
  const m = str.match(/^变(?:奏\s*)?/);
  if (!m) return null;
  const after = str.slice(m[0].length);
  if (/^(?:入场|进场|登场)/.test(after)) return null;
  if (/^？\s*[AaEeZzRrQqFf]/.test(after)) return {c:null, who:"？", rest:after.slice(1).trim(), skip:m[0].length + 1, intro:true};
  const ch = charAt(after);
  if (!ch) return null;
  const who = after.slice(0, ch.len), rawRest = after.slice(ch.len);
  const sp = rawRest.match(/^\s*/)[0], trimRest = rawRest.slice(sp.length);
  const dup = charAt(trimRest);
  if (dup && dup.c === ch.c){
    const afterDup = trimRest.slice(dup.len), cleanDup = afterDup.replace(/^\s*[：:]?\s*/, "");
    if (!cleanDup || ACT_START.test(cleanDup)){
      return {c:ch.c, who, rest:cleanDup, skip:m[0].length + ch.len + sp.length + dup.len, intro:true};
    }
  }
  const cleanRest = rawRest.replace(/^\s*[：:]?\s*/, "");
  if (!cleanRest || ACT_START.test(cleanRest)){
    return {c:ch.c, who, rest:cleanRest, skip:m[0].length + ch.len, intro:true};
  }
  return null;
}
function matchCutLead(str){
  const m = str.match(/^切\s*/);
  if (!m) return null;
  const after = str.slice(m[0].length), ch = charAt(after);
  if (!ch) return null;
  const rest = after.slice(ch.len).replace(/^\s*[：:]?\s*/, "");
  if (rest && ACT_START.test(rest)) return {c:ch.c, who:after.slice(0, ch.len), rest, skip:m[0].length + ch.len, cut:true};
  return null;
}
function matchDirectLead(str){
  const un = str.match(/^[？]\s*(?=[AaEeZzRrQqFf])/);                 /* 识字没读出是谁（见 cleanOcrText） */
  if (un) return {c:null, who:"？", rest:str.slice(un[0].length), skip:1, cut:true};
  const br = str.match(/^[【\[]\s*([^】\]]{1,10})\s*[】\]]\s*[：:]?\s*/);
  if (br){
    const nm = br[1].trim(), c = findChar(nm), rest = str.slice(br[0].length);
    if (c && rest && ACT_START.test(rest)) return {c, who:nm, rest, skip:br[0].length, cut:true};
  }
  const ch = charAt(str);
  if (!ch) return null;
  const rest = str.slice(ch.len).replace(/^\s*[：:]?\s*/, "");
  if (rest && ACT_START.test(rest)) return {c:ch.c, who:str.slice(0, ch.len), rest, skip:ch.len, cut:true};
  return null;
}
/* “可”既是安可的简称，也常作“可以”：只针对“可”做保守消歧，其他单字简称不动 */
const EXPLICIT_ANKE = /安可|[【\[]\s*可\s*[】\]]|可\s*[：:]|(?:变奏?|切)\s*可/;
const KE_HEADER = /^(?:[【\[]\s*[^】\]]{1,10}\s*[】\]]|[^：:\sA-Za-z0-9]{1,10}\s*[：:])/;
const KE_ACT_SRC = "(?:变奏|延奏|谐度破坏技?|谐破|处决|重击|普攻|共鸣解放|共鸣技能|大招|声骸|闪避反击|闪避|闪反|下落攻击|下落[Aa]|下落|空落|空中?[Ee]|二段跳|(?:跳跃|跳)(?:[*×xX]\\d+)?|[Rr]终结|二段[Rr]|(?:强化?|高亮|长按?)[AaEeZzRrQq]\\d?|闪|[1-9][Aa]|[Aa][1-9]+|[Aa]+|[ZzEeRrQqFf]\\d?|落)";
const KE_MAYBE_JIU = new RegExp(`^可\\s*(${KE_ACT_SRC})\\s*就`);
const KE_MAYBE_ACT = new RegExp(`^可\\s*(${KE_ACT_SRC})(?=$|[\\s\\-–—+/,，、·。；;（(])`);
const KE_JIU_FOLD = new RegExp(`(^|[\\s\\-–—+/,，、·])可\\s*(${KE_ACT_SRC})\\s*就\\s*(${KE_ACT_SRC})?`, "g");
const KE_ACT_FOLD = new RegExp(`(^|[\\s\\-–—+/,，、·])可\\s*(${KE_ACT_SRC})(?=$|[\\s\\-–—+/,，、·。；;])`, "g");
function normKeAct(raw){
  const a = parseSingleAct(raw);
  return a ? a.replace(/\?$/, "") : null;
}
function foldKeOptional(s, allowBareKe){
  return s.split(/(（[^）]*）|\([^)]*\)|【[^】]*】)/).map(part => {
    if (/^[（(【]/.test(part)) return part;
    part = part.replace(KE_JIU_FOLD, (m, sep, a1, a2) => {
      const n1 = normKeAct(a1);
      if (!n1) return m;
      if (a2){
        const n2 = normKeAct(a2);
        return n2 && n2 === n1 ? `${sep}${n1}?` : `${sep}${n1}?-${a2}`;
      }
      return `${sep}${n1}?`;
    });
    if (allowBareKe){
      part = part.replace(KE_ACT_FOLD, (m, sep, a1) => {
        const n1 = normKeAct(a1);
        return n1 ? `${sep}${n1}?` : m;
      });
    }
    return part;
  }).join("");
}
/* 括号外识别多角色快切与 变X/变奏X 切分点，不拆散普通单角色行与括号内文本 */
function splitInlineSegs(line, allowKeOpt = false){
  const cuts = [0];
  let depth = 0, skipTo = 0;
  const initIntro = matchIntroLead(line), initCut = !initIntro && matchCutLead(line);
  if (initIntro) skipTo = initIntro.skip;
  else if (initCut) skipTo = initCut.skip;
  for (let i = 0; i < line.length; i++){
    const ch = line[i];
    if (ch === "(" || ch === "（" || ch === "【" || ch === "["){ depth++; continue; }
    if (ch === ")" || ch === "）" || ch === "】" || ch === "]"){ if (depth > 0) depth--; continue; }
    if (depth > 0 || i === 0 || i < skipTo) continue;
    if (/[\s,，;；]/.test(ch)) continue;
    const prev = line[i - 1], isSep = /[\s,，;；]/.test(prev), tail = line.slice(i);
    if (isSep){
      if (ch === "可" && (KE_MAYBE_JIU.test(tail) || (allowKeOpt && KE_MAYBE_ACT.test(tail)))) continue;
      const hit = matchIntroLead(tail) || matchCutLead(tail) || matchDirectLead(tail);
      if (hit){ cuts.push(i); skipTo = i + hit.skip; }
      continue;
    }
    const before = line.slice(0, i);
    const afterCondCut = /(?:合轴|满协奏|协奏值?满|同奏|后撤步?)切人?$/.test(before);
    const introHit = matchIntroLead(tail);
    if (introHit){ cuts.push(i); skipTo = i + introHit.skip; continue; }
    if (afterCondCut){
      const dirHit = matchDirectLead(tail);
      if (dirHit){ cuts.push(i); skipTo = i + dirHit.skip; }
      continue;
    }
    /* 漏了逗号，如“守a23跳a散aQ”，或识字把右括号后面的逗号吞了“变锁Z（备注）散Z”：动作或备注后面紧跟“角色 + 键位”就拆。“可”多半是“可选”，不拆 */
    const glued = /[A-Za-z0-9闪跳落?？）)]/.test(prev) && ch !== "可" && matchDirectLead(tail);
    if (glued && /^[AaEeZzRrQqFf]/.test(glued.rest)){ cuts.push(i); skipTo = i + glued.skip; continue; }
    if (!/(?:合轴|满协奏|协奏值?满|同奏|后撤步?)$/.test(before)){
      const cutHit = matchCutLead(tail);
      if (cutHit){ cuts.push(i); skipTo = i + cutHit.skip; }
    }
  }
  return cuts.map((at, idx) => line.slice(at, cuts[idx + 1] ?? line.length).replace(/[\s,，;；]+$/g, "").trim()).filter(Boolean);
}
/* “机兵”不是角色，是爱弥斯按共鸣技能切出来的第二形态。“变机兵 / 机兵a4E”= 切到爱弥斯，形态记进备注；
   本来就是爱弥斯在场时只记形态，不另起一段 */
const leadOf = s => matchIntroLead(s) || matchCutLead(s) || matchDirectLead(s);
function formNames(line){
  let out = "", last = 0;
  line = line.replace(/(爱弥斯|爱)\s*[（(]\s*(机兵|人)(?:形态|形)?\s*[）)]\s*[：:]\s*/g, "$1：（$2形态）");
  for (const m of line.matchAll(/(【)?(变奏|变身成?为?|变成?|切换[为成到]?|切[为成到]?)?\s*(机兵|人形)(?:形态|态)?】?\s*[：:]?\s*/g)){
    out += line.slice(last, m.index); last = m.index + m[0].length;
    const form = `（${m[3] === "机兵" ? "机兵" : "人"}形态）`, prev = splitInlineSegs(out).pop() || "", head = prev.match(/^[【\[]?\s*(?:变奏?|切)?\s*([^】\]：:A-Za-z0-9（(]+)/);
    if (/[（(]\s*$/.test(out)){ out += m[0]; continue; }                                             /* 已经写在括号里，本来就是备注 */
    if (/(?:爱弥斯|爱)[】\]]?[：:]?\s*$/.test(out) || (leadOf(prev) || {}).c === "aimisi" || head && findChar(head[1].trim()) === "aimisi"){ out += form; continue; }
    out += /^变/.test(m[2] || "") ? "变爱弥斯：" + form : m[2] ? "切爱弥斯：" + form : (out && !/[\s,，;；]$/.test(out) ? "，" : "") + (m[1] ? "【爱弥斯】：" : "爱弥斯：") + form;
  }
  return out + line.slice(last);
}
/* 一行里别的段都读得出来，这一段也写明了角色：后半句是说明就挪进备注，绝不悄悄丢掉（如“变爱a34后续正常打一套”） */
function keepTail(p){
  let k = p.a.length; while (k && typeof p.a[k-1] !== "string") k--;
  const tail = p.a.slice(k).map(t => t.bad).join("").replace(/^[，。、,.;；\s]+|[，。、,.;；\s]+$/g, "");
  if (k && (tail.match(/[\u4e00-\u9fff]/g) || []).length >= 3){ p.a = p.a.slice(0, k); p.n = [p.n, tail].filter(Boolean).join("，"); }
}
/* “第一轮（单处）：”这类标题：写明循环的那轮起算循环，都没写就最后一轮算循环，前面的算启动 */
const ROUND_HEAD = /^第[一二三四五六七八九十\d]+轮\s*(?:[（(]([^）)]*)[）)])?\s*(?:[：:]\s*|$)/;
function roundSecs(lines){
  const heads = lines.map(l => ({m:l.match(ROUND_HEAD), l})).filter(x => x.m), acts = heads.filter(x => { const r = x.l.slice(x.m[0].length); return !r || /[A-Za-z]/.test(r); });
  if (acts.length < 2) return null;
  const at = heads.findIndex(x => /循环/.test(x.m[1] || "")), from = at >= 0 ? at : heads.indexOf(acts[acts.length - 1]);
  return heads.map((_, i) => i < from ? "open" : "loop");
}
function parseText(txt){
  const res = {open:[], loop:[], prose:0, lines:0}; let sec = null, pendingIntro = null, unknown = 0;
  const introSwitchOf = (prev, nextC) => prev && SYNC_CHARS.has(prev.c) && SYNC_CHARS.has(nextC) ? "同奏" : "协奏满";
  const lastSeg = () => {
    if (sec === "loop" && res.loop.length) return res.loop[res.loop.length - 1];
    if (sec === "open" && res.open.length) return res.open[res.open.length - 1];
    return res.loop[res.loop.length - 1] || res.open[res.open.length - 1] || null;
  };
  const simpTxt = simp(txt), hasAnke = EXPLICIT_ANKE.test(simpTxt);
  const lines = simpTxt.split(/\n|→|➡|=>|>|》/).map(s => s.trim().replace(/^(?:\d+[.、)]|[①-⑳])\s*/, "")), rounds = roundSecs(lines);
  let roundAt = 0;
  lines.forEach(l => {
    if (!l) return;
    const rh = rounds && l.match(ROUND_HEAD);
    if (rh){ sec = rounds[roundAt++]; l = l.slice(rh[0].length); if (!l) return; }
    const h = l.match(/^[【\[（(]*\s*(启动[轴轮]?|起手[轴轮]?|开局|循环[轴轮]?|loop)(?:\s*[】\]])?\s*([（(][^）)]*[）)])?\s*[】\]）)]*\s*[：:]?\s*/i);
    if (h && (!/^(启动|循环)$/.test(h[1]) || h[2] || /[：:]/.test(h[0]) || h[0].length === l.length || leadOf(formNames(l.slice(h[0].length))))){ sec = /循环|loop/i.test(h[1]) ? "loop" : "open"; l = l.slice(h[0].length); if (!l) return; }
    if (PROSE_HEAD.test(l)){ res.lines++; res.prose++; return; }
    l = formNames(l);
    const allowKeOpt = !hasAnke && KE_HEADER.test(l);
    const segs = splitInlineSegs(l, allowKeOpt);
    const multi = segs.length > 1, wordy = p => p.len > 6 && p.bad / p.len > .45;
    const solid = multi && segs.filter(s => { const q = leadOf(s), p = q && q.rest && parseActs(foldKeOptional(q.rest, allowKeOpt)); return p && p.a.length && !wordy(p); }).length >= 2;
    segs.forEach((seg, si) => {
      res.lines++;
      let c = null, who = "", rest = seg, fromIntro = false, fromCut = false;
      const introHit = matchIntroLead(seg);
      const cutHit = !introHit && matchCutLead(seg);
      if (introHit){
        c = introHit.c; who = introHit.who; rest = introHit.rest; fromIntro = true;
        if (!rest){
          // 裸切人指示如“→变奏心”，挂起到下一同角色段首
          pendingIntro = {c, who};
          return;
        }
      } else if (cutHit){
        c = cutHit.c; who = cutHit.who; rest = cutHit.rest; fromCut = true;
      } else if (KE_MAYBE_JIU.test(seg)){
        if (pendingIntro){
          c = pendingIntro.c; who = pendingIntro.who; fromIntro = true; pendingIntro = null; rest = seg;
        } else {
          const pOpt = parseActs(foldKeOptional(seg, allowKeOpt));
          const secArr = sec === "loop" ? res.loop : sec === "open" ? res.open : [];
          const prev = secArr.length ? secArr[secArr.length - 1] : null;
          if (prev && pOpt.a.length && !wordy(pOpt)){
            prev.a.push(...pOpt.a);
            if (pOpt.x && !prev.x) prev.x = pOpt.x;
            if (pOpt.n) prev.n = [prev.n, pOpt.n].filter(Boolean).join("，");
            return;
          }
          who = "？"; rest = seg;
        }
      } else {
        // 无动作纯开场引子如“心起手”（紧接同行拆出的下一段）直接略过，不产空段
        if (multi && si === 0){
          const m0 = charAt(seg);
          if (m0 && /^(?:起手|开局|首发|站场)?$/.test(seg.slice(m0.len).trim())) return;
        }
        const br = seg.match(/^[【\[]\s*([^】\]]{1,10})\s*[】\]]\s*[：:]?\s*/), colon = !br && seg.match(/^([^：:\sA-Za-z0-9]{1,8})\s*[：:]\s*/), sp = !br && !colon && seg.match(/^([^：:\sA-Za-z0-9]{1,6})\s+(?=\S)/);
        const lead = br || colon || sp, nm = lead ? lead[1].trim() : "";
        const un = matchDirectLead(seg);
        if (un && un.who === "？"){ who = "？"; rest = un.rest; }
        else if (lead && findChar(nm)){ who = nm; c = findChar(who); rest = seg.slice(lead[0].length); }
        else {
          const m = charAt(seg);
          if (m){
            const r = seg.slice(m.len).replace(/^\s*[：:]?\s*/, "");
            if (!lead && !ACT_START.test(r)){ res.prose++; return; }
            who = seg.slice(0, m.len); c = m.c; rest = r;
          } else if (lead && !/^(变奏|闪|跳)/.test(nm)){ who = nm; rest = seg.slice(lead[0].length); }
        }
        if (multi && si > 0) fromCut = true;
      }
      rest = foldKeOptional(rest, allowKeOpt);
      const p = parseActs(rest); if (!p.a.length) return;
      if (solid && c) keepTail(p);
      else if (wordy(p)){ res.prose++; return; }        /* 大半不是动作：这是讲解，不是轴 */
      if (!who){ res.prose++; return; }
      if (who === "？") who += ++unknown;                                  /* 各选各的，别选一个全跟着变 */
      if (pendingIntro && pendingIntro.c === c){ fromIntro = true; pendingIntro = null; }
      else if (pendingIntro) pendingIntro = null;
      if (fromIntro && p.a[0] !== "变奏") p.a.unshift("变奏");
      const prev = lastSeg();
      if (prev && !prev.x){
        if (fromIntro) prev.x = introSwitchOf(prev, c);
        else if (fromCut) prev.x = "合轴";
      }
      res[sec || (sec = "loop")].push({c, who, a:p.a, x:p.x, n:p.n});
    });
  });
  // 循环首段带变奏入场时，若循环末段未写切人条件则自动补协奏满/同奏
  if (res.loop.length > 1 && res.loop[0].a[0] === "变奏"){
    const tail = res.loop[res.loop.length - 1];
    if (!tail.x) tail.x = introSwitchOf(tail, res.loop[0].c);
  }
  const all = [...res.open, ...res.loop];
  res.team = [...new Set(all.map(g => g.c).filter(Boolean))];
  /* 有人把 Q 写成大招。出现“大招Q / 开Q”，或整篇有 Q 没有 R，就拿不准，要问 */
  res.qAsk = all.some(g => g.a.some(t => typeof t === "string" && /Q/.test(t))) && (/大招?\s*Q|开\s*Q|Q\s*大招/.test(simp(txt)) || !all.some(g => g.a.some(t => typeof t === "string" && /R/.test(t))));
  return res;
}

/* ---------- 轴 ---------- */
const BUILTIN_VER = 5;
function mk(id, name, sec, team, src, text, def){
  const p = parseText(text), f = g => ({c:g.c, a:g.a.map(t => typeof t === "string" ? t : t.bad), x:g.x, n:g.n});
  return {id, name, sec, src, def:!!def, builtin:true, team:team.split(" ").map(findChar), open:p.open.map(f), loop:p.loop.map(f), _p:p};
}
/* 内置 13 队终审定稿录自库街区 WIKI（ADR-023，已补齐全部启动轴、标准单轮秒数并按方案 A 统一变奏与满协奏/同奏切） */
const AXES = [
  mk("b_aimisi_anna", "震谐标准轴", 28, "爱 莫 安", "库街区", "启动轴\n【爱弥斯】：AAAA（后撤步切人）\n【莫宁】：AAA-闪-Z-E-AAA-Z-R-Q（满协奏切人）\n【安娜】：变奏-R-EAE-EAAAE-R（长按）-Q（满协奏切人）\n【爱弥斯】：变奏-A3A4-R-E【光翼共奏】-F-A3A4-E【光翼共奏】-Z-R-AAAA-Q（满协奏切人）\n循环轴\n【莫宁】：变奏-E-AAA-Z-R-Q（满协奏切人）\n【安娜】：变奏-R-EAE-EAAAE-R（长按）-Q（满协奏切人）\n【爱弥斯】：变奏-A3A4-R-E【光翼共奏】-F-A3A4-E【光翼共奏】-Z-R-AAAA-Q（满协奏切人）", 1),
  mk("b_aimisi_daniya", "聚爆标准轴", 28, "千 达 爱", "库街区", "启动轴\n【千咲】：EAAAAA-R-E【齿轨轮回】-A（长按三段）【锯环·疾攻】+【锯环·终结】-Q（满协奏切人）\n【达妮娅】：变奏-A（变奏入场期间）-E-R-EE-AAAA-R-Q（满协奏切人）\n【爱弥斯】：变奏-A3A4-R-E【光翼共奏】-F-Z-A3A4-E【光翼共奏】-Z-R-AAAA-Q（满协奏切人）\n循环轴\n【千咲】：变奏-EAAAAA-R-E【齿轨轮回】-A（长按三段）【锯环·疾攻】+【锯环·终结】-Q（满协奏切人）\n【达妮娅】：变奏-A（变奏入场期间）-E-R-EE-AAAA-R-Q（满协奏切人）\n【爱弥斯】：变奏-A3A4-R-E【光翼共奏】-AAAA-F-E【光翼共奏】-Z-R-AAAA-Q（满协奏切人）", 1),
  mk("b_xigelika_lili", "声骸标准轴", 28, "莉 仇 西", "库街区", "启动轴\n【莉莉】：AAA-E-Z-（直到回路值满）A-R（满协奏切人）\n【仇远】：变奏-Q-E-R-AA-Z（满协奏切人）\n【西格莉卡】：变奏-Q-E-AAA-Z-R-AAAA-Z-E（长按）（满协奏切人）\n循环轴\n【莉莉】：变奏-A-E-Z-（直到回路值满）A-R（满协奏切人）\n【仇远】：变奏-Q-E-R-AA-Z（满协奏切人）\n【西格莉卡】：变奏-Q-E-AAA-Z-R-AAAA-Z-E（长按）（满协奏切人）", 1),
  mk("b_xin_suoli", "同奏标准轴", 28, "莉 锁 心", "库街区", "启动轴\n【莉莉】：AAA-E-Z-（直到回路值满）A-R（满协奏切人）\n【锁暝】：变奏-R（同奏切人）\n【心】：变奏-AA-Z-QR（同奏切人）\n【锁暝】：变奏-AAA-E-Z（满协奏切人）\n【心】：变奏-AA-闪-AAA-Z-R（满协奏切人）\n循环轴\n【莉莉】：变奏-A-E-Z-（直到回路值满）A-R（满协奏切人）\n【锁暝】：变奏-R（同奏切人）\n【心】：变奏-AA-Z-QR（同奏切人）\n【锁暝】：变奏-AAA-E-Z（满协奏切人）\n【心】：变奏-AA-闪-AAA-Z-R（满协奏切人）", 1),
  mk("b_xin_leisui", "电磁标准轴", 28, "穗 雷 心", "库街区", "启动轴\n【穗穗】：E-AAA-E-AAAAA-E-Q-R（满协奏切人）\n【漂泊者·导电】：变奏-EA-R-AAAA-E-Q（满协奏切人）\n【心】：变奏-A-Z-QR-AE-E-AAAA-Z-R（满协奏切人）\n循环轴\n【穗穗】：变奏-A-E-AAAA-Q-R（满协奏切人）\n【漂泊者·导电】：变奏-EA-R-AAAA-E-Q（满协奏切人）\n【心】：变奏-A-Z-QR-AE-E-AAAA-Z-R（满协奏切人）", 1),
  mk("b_jingran_molin", "莫琳标准轴", 28, "莫 琳 景", "库街区", "启动轴\n【莫宁】：AAA-Z-EAAA-Z-R-Q（满协奏切人）\n【琳奈】：变奏-E-R（预输入重击）-Q-Z（Z到琳奈自动打出攻击，2段伤害出来后）-跳-跳-跳-A-E（满协奏切人）\n【景燃】：变奏-R-Z-EA-Z-EA-Z-AAA-Z-Q（满协奏切人）\n循环轴\n【莫宁】：变奏-AAA-E-Z-R-Q（满协奏切人）\n【琳奈】：变奏-E-R（预输入重击）-Q-Z（Z到琳奈自动打出攻击，2段伤害出来后）-跳-跳-跳-A-E（满协奏切人）\n【景燃】：变奏-R-Z-EA-Z-EA-Z-AAA-Z-Q（满协奏切人）", 1),
  mk("b_jingran_shouyou", "重击标准轴", 28, "守 月 景", "库街区", "启动轴\n【守岸人】：AAAA-Z-E-Q-AAAA-Z-R（满协奏切人）\n【尤诺】：变奏-E-R-跳-E-E-AAA-Z-Q（满协奏切人）\n【景燃】：变奏-R-Z-EA-Z-EA-Z-AAA-Z-Q（满协奏切人）\n循环轴\n【守岸人】：变奏-AAAA-Z-E-Q-AAAA-Z-R（满协奏切人）\n【尤诺】：变奏-E-R-跳-E-E-AAA-Z-Q（满协奏切人）\n【景燃】：变奏-R-Z-EA-Z-EA-Z-AAA-Z-Q（满协奏切人）", 1),
  mk("b_qingxiao_moda", "集谐标准轴", 28, "莫 达 清", "库街区", "启动轴\n【莫宁】：AAA-Z-EAAA-Z-R-Q（满协奏切人）\n【达妮娅】：变奏-A（变奏入场期间）-E-R-EE-AAAA-R-Q（满协奏切人）\n【清宵】：变奏-E-AA-E-跳E-F-Z-AAAA-Z-R-Q（满协奏切人）\n循环轴\n【莫宁】：变奏-AAA-E-Z-R-Q（满协奏切人）\n【达妮娅】：变奏-A（变奏入场期间）-E-R-EE-AAAA-R-Q（满协奏切人）\n【清宵】：变奏-E-AA-E-跳E-F-Z-AAAA-Z-R-Q（满协奏切人）", 1),
  mk("b_xuanling_suiqian", "效应标准轴", 28, "穗 千 秧", "库街区", "启动轴\n【穗穗】：E-AAA-E-AAAAA-E-Q-R（满协奏切人）\n【千咲】：变奏-EAAAAA-R-E【齿轨轮回】-A（长按三段）【锯环·疾攻】+【锯环·终结】-Q（满协奏切人）\n【秧秧·玄翎】：变奏-AAAA-E-Z-R-E-Z-Q（满协奏切人）\n循环轴\n【穗穗】：变奏-E-AAAA-Q-R（满协奏切人）\n【千咲】：变奏-EAAAAA-R-E【齿轨轮回】-A（长按三段）【锯环·疾攻】+【锯环·终结】-Q（满协奏切人）\n【秧秧·玄翎】：变奏-AAAA-E-Z-R-E-Z-Q（满协奏切人）", 1),
  mk("b_feixue_luosui", "霜渐标准轴", 28, "穗 洛 绯", "库街区", "启动轴\n【穗穗】：E-AAA-E-AAAAA-E-Q-R（满协奏切人）\n【洛瑟菈】：变奏-E-E（长按至完美聚焦）-R-A（长按至共鸣回路耗尽自动打出二段R）-Q（满协奏切人）\n【绯雪】：变奏-A-Z-R-E-【居合】-AAA-E-【居合】-AAA-【居合】-Z【枯霜·预求身】-R-EZ-Q（满协奏切人）\n循环轴\n【穗穗】：变奏-E-AAAA-Q-R（满协奏切人）\n【洛瑟菈】：变奏-E-E（长按至完美聚焦）-R-A（长按至共鸣回路耗尽自动打出二段R）-Q（满协奏切人）\n【绯雪】：变奏-A-Z-R-E-【居合】-AAA-E-【居合】-AAA-【居合】-Z【枯霜·预求身】-R-EZ-Q（满协奏切人）", 1),
  mk("b_luhesi_molin", "集谐标准轴", 28, "莫 琳 陆", "库街区", "启动轴\n【莫宁】：AAA-Z-AAA-E-Z-R-Q（协奏值满切人）\n【琳奈】：变奏-E-R-Z-跳*3-A-Q（协奏值满切人）\n【陆·赫斯】：变奏-AA-EA-F-AAA-EA-AAA-EA-R-E（协奏值满切人）\n循环轴\n【莫宁】：变奏-AAA-E-Z-R-Q（协奏值满切人）\n【琳奈】：变奏-E-R-Z-跳*3-A-Q（协奏值满切人）\n【陆·赫斯】：变奏-AA-EA-F-AAA-EA-AAA-EA-R-E（协奏值满切人）", 1),
  mk("b_jiabeilina_pabu", "三火标准轴", 28, "帕 船 嘉", "库街区", "启动轴\n【露帕】：R-E-AAAA-E-Q（满协奏切人）\n【布兰特】：变奏-R-AAAA-A-EE-Q（满协奏切人）\n【嘉贝莉娜】：变奏-Z（长按三段）-EA-AA-R-E-AAAAA-闪-AAA-EQ（满协奏切人）\n循环轴\n【露帕】：变奏-R-E-AAAA-E-Q（满协奏切人）\n【布兰特】：变奏-R-AAAA-A-EE-Q（满协奏切人）\n【嘉贝莉娜】：变奏-Z（长按三段）-EA-AA-R-E-AAAAA-闪-AAA-EQ（满协奏切人）", 1),
  mk("b_katixiya_xiaqian", "效应标准轴", 28, "夏 千 卡", "库街区", "启动轴\n【夏空】：跳-AAA-跳-AAA-跳-AAA-E-Z-Q-R（满协奏切人）\n【千咲】：变奏-EAAAAA-R-E【齿轨轮回】-A（长按三段）【锯环·疾攻】+【锯环·终结】-Q（满协奏切人）\n【卡提希娅】：变奏-AAAA-EA-R-E-AAAAAA-EAAAAAA-R-Q（满协奏切人）\n循环轴\n【夏空】：变奏-跳-AAA-跳-AAA-跳-AAA-E-Z-Q-R（满协奏切人）\n【千咲】：变奏-EAAAAA-R-E【齿轨轮回】-A（长按三段）【锯环·疾攻】+【锯环·终结】-Q（满协奏切人）\n【卡提希娅】：变奏-AAAA-EA-R-E-AAAAAA-EAAAAAA-R-Q（满协奏切人）", 1),
{
  "id": "b_katixiya_solo", "name": "单通双下落轴", "sec": 30, "src": "B站", "def": true, "team": ["katixiya"],
  "open": [
    {"c": "katixiya", "a": ["R", "R", "AAAA", "Z", "E", "下落", "|", "R", "E", "E", "普攻至剑落"], "x": "", "n": "Z、E 出手后可闪避取消后摇；普攻到手里的剑落下"},
    {"c": "katixiya", "a": ["R", "AAAA", "Z", "E", "下落", "|", "R", "普攻攒满", "R2"], "x": "", "n": "普攻到二段大招可用"}
  ],
  "loop": [
    {"c": "katixiya", "a": ["AAAA", "Z", "E", "下落", "A?", "|", "R", "E", "E", "普攻至剑落"], "x": "", "n": "能量没满先普攻补满"},
    {"c": "katixiya", "a": ["R", "AAAA", "Z", "E", "下落", "F?", "|", "R", "普攻攒满", "R2"], "x": "", "n": "处决可打可不打"}
  ]
}
];
const segNorm = g => ({c:g.c, a:[...g.a], x:g.x || "", n:g.n || ""});
const bodyNorm = a => JSON.stringify({name:a.name ?? "", sec:a.sec ?? 0, team:Array.isArray(a.team) ? [...a.team] : [], open:Array.isArray(a.open) ? a.open.map(segNorm) : [], loop:Array.isArray(a.loop) ? a.loop.map(segNorm) : []});
const cloneAxis = a => { const c = JSON.parse(JSON.stringify(a)); delete c._p; return c; };
const isOldBuiltinId = id => /^a\d+$/.test(id) || /^b_/.test(id);
const isUserKept = a => a.src === "自建" || a.src === "导入" || (!isOldBuiltinId(a.id) && !a.builtin) || !!(a.origin && bodyNorm(a) !== bodyNorm(a.origin));
/* 老用户存档无损升级（B-016）：保留全部用户自建、导入、副本及改过的旧内置轴，仅替换未改过的旧内置轴 */
function syncBuiltinAxes(savedAxes, savedVer, builtins = AXES, targetVer = BUILTIN_VER){
  const freshBuiltins = () => builtins.map(cloneAxis);
  if (!Array.isArray(savedAxes) || !savedAxes.length) return {axes:freshBuiltins(), ver:targetVer, changed:true};
  const ver = Number(savedVer) || 0;
  if (ver >= targetVer) return {axes:savedAxes, ver, changed:false};
  // v4 的三人轴完全不变，保留原顺序、ID、用户改动和删除记录。
  if (ver === 4 && targetVer === 5){
    const solo = builtins.find(a => a.id === "b_katixiya_solo");
    const axes = [...savedAxes];
    if (solo && !axes.some(a => a.id === solo.id)){
      const added = cloneAxis(solo);
      if (axes.some(a => a.def && squad(a.team) === squad(added.team))) added.def = false;
      axes.push(added);
    }
    return {axes, ver:targetVer, changed:true};
  }
  const fresh = freshBuiltins(), kept = savedAxes.filter(isUserKept), used = new Set(fresh.map(b => b.id));
  const keptClean = kept.map(a => {
    const u = cloneAxis(a);
    if (used.has(u.id)){
      let k = 1, nid = "u_" + u.id;
      while (used.has(nid)) nid = "u_" + u.id + "_" + (++k);
      u.id = nid;
    }
    used.add(u.id);
    return u;
  });
  const userDefSquads = new Set(keptClean.filter(u => u.def).map(u => squad(u.team)));
  for (const b of fresh) if (userDefSquads.has(squad(b.team))) b.def = false;
  return {axes:[...keptClean, ...fresh], ver:targetVer, changed:true};
}
/* 方案 A：变奏入场 <-> 上段协奏满切/同奏切 双向联动与一致性提示 */
const isIntroTrigger = x => x === "协奏满" || x === "同奏";
function nextSegOf(ax, i){
  const open = ax.open || [], loop = ax.loop || [], A = [...open, ...loop], n = open.length;
  if (i < 0 || i >= A.length) return null;
  if (i + 1 < A.length) return {seg:A[i + 1], idx:i + 1};
  return loop.length ? {seg:loop[0], idx:n} : null;
}
function prevSegsOf(ax, i){
  const open = ax.open || [], loop = ax.loop || [], A = [...open, ...loop], n = open.length;
  if (i < 0 || i >= A.length) return [];
  if (i === 0 && n > 0) return [];
  if (i > 0 && i < n) return [{seg:A[i - 1], idx:i - 1}];
  if (i === n){
    const out = [];
    if (n > 0) out.push({seg:open[n - 1], idx:n - 1});
    if (loop.length > 1) out.push({seg:loop[loop.length - 1], idx:A.length - 1});
    return out;
  }
  return [{seg:A[i - 1], idx:i - 1}];
}
function segIntroWarn(ax, i){
  const open = ax.open || [], loop = ax.loop || [], A = [...open, ...loop];
  if (i < 0 || i >= A.length) return "";
  const curSeg = A[i];
  if (i === 0 && curSeg.a[0] === "变奏") return open.length > 0 ? "启动首段开局无协奏，不会触发变奏入场" : "无启动轴时，首段开局无协奏，不会触发变奏入场";
  const prevs = prevSegsOf(ax, i);
  if (curSeg.a[0] === "变奏" && prevs.length && prevs.every(p => !isIntroTrigger(p.seg.x))) return "上段非协奏满切或同奏切，不会触发变奏入场";
  const nx = nextSegOf(ax, i);
  if (nx && isIntroTrigger(curSeg.x) && nx.seg.a[0] !== "变奏") return "已设" + (curSeg.x === "同奏" ? "同奏切" : "协奏满切") + "，下段未标变奏";
  return "";
}
function linkSwitchChange(ax, i, oldX, newX){
  const nx = nextSegOf(ax, i); if (!nx || nx.idx === i) return;
  if (isIntroTrigger(newX)){
    if (nx.seg.a[0] !== "变奏") nx.seg.a.unshift("变奏");
  } else if (isIntroTrigger(oldX) && nx.seg.a[0] === "变奏"){
    if (prevSegsOf(ax, nx.idx).every(p => !isIntroTrigger(p.seg.x))) nx.seg.a.shift();
  }
}
function linkIntroChange(ax, i, added){
  for (const p of prevSegsOf(ax, i)){
    if (added){ if (!isIntroTrigger(p.seg.x)) p.seg.x = "协奏满"; }
    else if (isIntroTrigger(p.seg.x)) p.seg.x = "";
  }
}
const segCount = ax => ax.open.length + ax.loop.length;
const segAt = (ax, n) => n < 0 ? null : n < ax.open.length ? ax.open[n] : ax.loop.length ? ax.loop[(n - ax.open.length) % ax.loop.length] : null;
const rowOf = (ax, n) => n < ax.open.length ? n : ax.open.length + (ax.loop.length ? (n - ax.open.length) % ax.loop.length : 0);

/* ---------- 切人对位 ----------
   只看两件外部看得见的事：切到了谁、上一个人站了多久。同一角色一轮会上场两三次，只挑最近的会认错；
   所以同时留着几种可能，每次切人重新算哪种最省事：正常往下、漏打一两段、临时切出去还会回来。
   站场时间明显不够打完这一段，就更像临时切走。后面的切人会自动把错的可能淘汰掉。 */
const COST = {skip:2, away:2.6, back:.4, early:3.2, perHit:.3};
const hits = g => g.a.reduce((n, t) => n + (t === "|" ? 0 : /^A+$/.test(t) ? t.length : /×(\d+)/.test(t) ? +t.match(/×(\d+)/)[1] : /^长/.test(t) ? 3 : 1), 0);
/* 同一个人连着写的几段算一次上场：中间不切人，外面看不出打到哪一段（B-056）。最多数一整套轴，免得循环里只有一个人时数不完 */
const lastOf = (ax, p) => { const c = segAt(ax, p).c, end = p + segCount(ax); while (p < end && segAt(ax, p + 1)?.c === c) p++; return p; };
const stintHits = (ax, p) => { const c = segAt(ax, p).c, end = lastOf(ax, p); let n = 0; while (p > 0 && end - p < segCount(ax) && segAt(ax, p - 1).c === c) p--; for (; p <= end; p++) n += hits(segAt(ax, p)); return n; };
/* 往后三次上场各从第几段开始 */
const nexts = (ax, p) => { const out = []; while (out.length < 3){ const c = segAt(ax, p).c, q = lastOf(ax, p) + 1, g = segAt(ax, q); if (!g || g.c === c) break; out.push(p = q); } return out; };
class Tracker {
  constructor(ax, n = 0){ this.ax = ax; this.set(n); }
  set(n){ this.st = new Map([[n + ",0", {v:0, t:0}]]); this.n = n; }
  /* c = 切到了谁；dt = 刚下场的人这次站了几秒，不知道就不传 */
  see(c, dt = null){
    const nx = new Map(), ax = this.ax, put = (p, off, v, t) => { const k = p + "," + off, o = nx.get(k); if (!o || v < o.v) nx.set(k, {v, t}); };
    for (const [k, s] of this.st){
      const [p, off] = k.split(",").map(Number), g = segAt(ax, p); if (!g) continue;
      const stay = s.t + (off || dt === null ? 0 : dt), need = stintHits(ax, p) * COST.perHit;
      const early = dt === null || need <= 0 ? 0 : COST.early * Math.max(0, 1 - stay / need), base = s.v + (off ? COST.back : 0);
      if (off && g.c === c) put(p, 0, base, stay);
      nexts(ax, p).forEach((q, j) => { if (segAt(ax, q).c === c) put(q, 0, base + early + j * COST.skip, 0); });
      if (g.c !== c) put(p, 1, s.v + COST.away, stay);
    }
    if (!nx.size) return this.n;
    const lo = Math.min(...[...nx.values()].map(s => s.v)); let best = this.n, top = 1e9;
    this.st = new Map([...nx].filter(e => e[1].v - lo < 9).map(([k, s]) => [k, {v:s.v - lo, t:s.t}]));
    for (const [k, s] of this.st){ const p = +k.split(",")[0], z = s.v + (k.endsWith("1") ? .1 : 0) + Math.abs(p - this.n - 1) * .01; if (z < top){ top = z; best = p; } }
    return this.n = best;
  }
}
/* 开打前等待、手动翻段、重开与可疑时的后手（参考 _collab/reference/follow-sim.mjs） */
const READY = "-1,0", WAIT = 1, BACK = .8, DOUBT = 2.2;
class Follow extends Tracker {
  /* 刚打开、换了轴：从头等 */
  begin(){ this.st = new Map([[READY, {v:0, t:0}]]); this.n = 0; this.pin = false; }
  /* 手动翻段：就认这一段 */
  flip(n){ this.set(n); this.pin = true; }
  /* 证据够：回起手，原来的位置留作后手 */
  restart(){ const was = [...this.st].filter(([k]) => k !== READY).map(([k, s]) => [k, {v:s.v + BACK, t:s.t}]); this.begin(); for (const [k, s] of was) this.st.set(k, s); }
  /* 证据不够：原地不动，“其实重开了”留作后手 */
  suspect(){ if (!this.st.has(READY)) this.st.set(READY, {v:DOUBT, t:0}); }
  /* 不是切人，只是看清了场上是谁（刚进本、动画放完）：是第一段的人就算开打 */
  here(c){ const w = this.st.get(READY); if (!w || c !== segAt(this.ax, 0).c) return; this.st.delete(READY); if (!(this.st.get("0,0")?.v <= w.v)) this.st.set("0,0", w); }
  see(c, dt = null){
    if (this.pin){ this.pin = false; if (segAt(this.ax, this.n)?.c === c) return this.n; }      /* 手动翻到的正是他，不再多走一段 */
    const ax = this.ax, nx = new Map(), put = (p, off, v, t) => { const k = p + "," + off, o = nx.get(k); if (!o || v < o.v) nx.set(k, {v, t}); };
    for (const [k, s] of this.st){
      if (k === READY){
        if (segAt(ax, 0).c === c){ put(0, 0, s.v, 0); continue; }
        put(-1, 0, s.v + WAIT, 0); nexts(ax, 0).forEach((q, j) => { if (segAt(ax, q).c === c) put(q, 0, s.v + (j + 1) * COST.skip, 0); });
        continue;
      }
      /* 以下和 Tracker.see 一字不差 */
      const [p, off] = k.split(",").map(Number), g = segAt(ax, p); if (!g) continue;
      const stay = s.t + (off || dt === null ? 0 : dt), need = stintHits(ax, p) * COST.perHit;
      const early = dt === null || need <= 0 ? 0 : COST.early * Math.max(0, 1 - stay / need), base = s.v + (off ? COST.back : 0);
      if (off && g.c === c) put(p, 0, base, stay);
      nexts(ax, p).forEach((q, j) => { if (segAt(ax, q).c === c) put(q, 0, base + early + j * COST.skip, 0); });
      if (g.c !== c) put(p, 1, s.v + COST.away, stay);
    }
    if (!nx.size) return this.n;
    const lo = Math.min(...[...nx.values()].map(s => s.v)), was = this.n; let best = was, top = 1e9;
    this.st = new Map([...nx].filter(e => e[1].v - lo < 9).map(([k, s]) => [k, {v:s.v - lo, t:s.t}]));
    for (const [k, s] of this.st){ const p = +k.split(",")[0], z = s.v + (k.endsWith(",1") ? .1 : 0) + Math.min(.3, Math.abs(p - was - 1) * .01); if (z < top){ top = z; best = Math.max(0, p); } }
    return this.n = best;
  }
}
/* ---------- 认队换轴 ----------
   游戏里认出来的漂泊者分不出属性，记作 rover，配得上任何属性的漂泊者 */
const person = c => c.startsWith("rover") ? "rover" : c, squad = t => t.map(person).sort().join();
/* 同队轴列表：默认轴固定排第 1 位，其余保持轴库顺序 */
function squadAxes(axes, team){
  if (!Array.isArray(axes) || !Array.isArray(team) || !team.length) return [];
  const k = squad(team), fit = axes.filter(a => squad(a.team) === k), out = [];
  for (const a of fit) a.def ? out.unshift(a) : out.push(a);
  return out;
}
/* 保证每支队伍恰好只有 1 条默认轴：多条默认只保留第一条，全无默认则将第一条设为默认 */
function normalizeDefs(axes){
  if (!Array.isArray(axes)) return false;
  let changed = false;
  const groups = new Map();
  for (const a of axes){
    const k = squad(a.team);
    let g = groups.get(k);
    if (!g) groups.set(k, g = []);
    g.push(a);
  }
  for (const list of groups.values()){
    const firstDef = list.find(a => a.def) || list[0];
    for (const a of list){
      const want = a === firstDef;
      if (!!a.def !== want){ a.def = want; changed = true; }
    }
  }
  return changed;
}
/* 将指定轴设为该队唯一默认轴 */
function setDefaultAxis(axes, id){
  if (!Array.isArray(axes)) return false;
  const target = axes.find(a => a.id === id);
  if (!target) return false;
  const k = squad(target.team);
  let changed = false;
  for (const a of axes){
    if (squad(a.team) !== k) continue;
    const want = a.id === id;
    if (!!a.def !== want){ a.def = want; changed = true; }
  }
  return changed;
}
/* 轮切同队下一套轴（循环顺序与工作台左栏一致：默认轴为第 1 套） */
function nextSquadAxis(axes, team, curId){
  const list = squadAxes(axes, team);
  if (!list.length) return {list, index:-1, next:null, nextIndex:-1};
  const index = list.findIndex(a => a.id === curId);
  if (list.length === 1) return {list, index, next:null, nextIndex:-1};
  const nextIndex = index >= 0 ? (index + 1) % list.length : 0;
  return {list, index, next:list[nextIndex], nextIndex};
}
/* 认到的这一队该用哪条轴：不看顺序；正在用的就是这队的则不换，否则先给默认的，再给第一条；没有返回 null */
function axisFor(axes, team, cur){ const k = squad(team), fit = axes.filter(a => squad(a.team) === k); return fit.find(a => a.id === cur) || fit.find(a => a.def) || fit[0] || null; }
/* 有人没认出（空位是 null）时猜是哪一队，猜不出返回 null。只认出两个人才猜：正在用的轴含这两人就当是它；
   否则含这两人的轴只有一队就当是那队。was = 上一次认全的队伍，不算在内：队伍没变就不会有人认不出 */
function guessTeam(axes, seen, was, cur){
  if (seen.length !== 3) return [1,2].includes(seen.length) && seen.every(Boolean) ? seen : null;
  const known = seen.filter(Boolean), old = was && squad(was); if (known.length !== 2) return known.length === 3 ? seen : null;
  const fit = axes.filter(a => a.team.length === 3 && known.every(c => a.team.some(x => person(x) === c))), now = fit.find(a => a.id === cur && squad(a.team) !== old), one = new Set(fit.map(a => squad(a.team))).size === 1 && squad(fit[0].team) !== old;
  const a = now || (one ? fit[0] : null); return a && seen.map(c => c || person(a.team.find(x => !known.includes(person(x)))));
}
/* 这条轴的号位：是认到的这队就按认到的顺序排 */
const orderFor = (ax, team) => team && squad(team) === squad(ax.team) ? team.map(c => ax.team.find(x => person(x) === person(c))) : ax.team;

/* 旧规则，留着对比 */
function nearest(ax, n, c){ for (let i = n + 1; i <= n + segCount(ax); i++) if (segAt(ax, i)?.c === c) return i; return -1; }
if (typeof globalThis !== "undefined") Object.assign(globalThis, {ELS, CH, AXES, BUILTIN_VER, findChar, nameAsk, hasLongNick, ocrRows, cleanOcrText, pickOcrText, parseText, segCount, segAt, rowOf, hits, Tracker, Follow, nearest, squad, squadAxes, normalizeDefs, setDefaultAxis, nextSquadAxis, axisFor, guessTeam, orderFor, syncBuiltinAxes, isIntroTrigger, nextSegOf, prevSegsOf, segIntroWarn, linkSwitchChange, linkIntroChange});