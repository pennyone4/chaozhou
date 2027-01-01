//! 认队伍头像，纯计算，不碰系统。做法照 _collab/reference/party-live.py 与 portrait-match.py：
//! 先去掉大片明暗只留细节，再在头像不透明的范围内做归一化相关。
//! 为了快分两步：32x32 在少数位置上粗筛出几个人选，再用 64x64 在粗筛位置附近细比。

use std::{collections::HashMap, sync::OnceLock};

/// 队伍栏小图的尺寸（1080p 单位），左上角在画面的 (W-230, 140)：队伍栏贴着顶边排，不管画面多高
pub const STRIP_W: usize = 200;
pub const STRIP_H: usize = 440;

const PASS: f32 = 0.45; // 分数够高
const ROVER_PASS: f32 = 0.60; // 半张脸的漂泊者合照裁片在乱画面能凑到 0.50，门槛单提
const LEAD: f32 = 0.20; // 而且比第二个不同的人高出一截
const CLIMB: f32 = 0.25; // 细比第一轮仍不到这个分的不再挪
const RESCUE_LO: f32 = 0.38; // 粗筛落进错误尺寸时，细比得分卡在区间内则补试其余尺寸
const RESCUE_HI: f32 = 0.75;
const SPACING: f32 = 131.5;
/// 单人、双人时，空位分数必须低于此值
pub const FEW_VOID: f32 = 0.45;
/// 手柄双人头像格位（第一格往下 0.5 和 1.5 个格距），实机不准时直接改这两个数
pub const PAD_DUO_POS: [f32; 2] = [0.5, 1.5];
/// 单人、双人每做满这么多次原位比对，就做一次完整识别，防止第三个人入队后一直没发现
const FEW_STILL_LIMIT: u8 = 5;
/// 一号位头像左上角在小图里的位置（按大小 74 算）：手柄界面、键鼠界面
const BASE: [(i32, i32); 2] = [(32, 52), (66, 72)];
/// 一号位属性圆标的圆心：手柄界面、键鼠界面（照 _collab/reference/party-live.py 的 ICON）
const ICON_CENTER: [(i32, i32); 2] = [(107, 105), (140, 127)];
/// 每个角色的头像在游戏里放大的倍数不一样，绯雪要 86 左右才对得上。换大小时头像中心不动
const SIZES: [i32; 4] = [70, 76, 82, 88];
/// 大范围找位置时只求找到一个人，少比两种大小
const WIDE_SIZES: [i32; 2] = [74, 84];
#[cfg_attr(not(feature = "sample"), allow(dead_code))]
pub const LAYOUT: [&str; 2] = ["手柄", "键鼠"];
const NEAR: i32 = 8;
const WIDE: i32 = 40;

/// 明暗图，0 到 255
pub struct Gray {
    pub w: usize,
    pub h: usize,
    pub px: Vec<f32>,
}

/// 一个头像位认出了谁、几分，第二名是谁、几分
#[derive(Clone, Copy, Default, Debug)]
#[cfg_attr(not(feature = "sample"), allow(dead_code))]
pub struct Slot {
    pub name: &'static str,
    pub score: f32,
    pub second: &'static str,
    pub second_score: f32,
    /// 在小图里的左上角和大小
    at: (i32, i32, i32),
}

/// 只有合照裁出的半张脸（rover_f、rover_old）需要 0.60 高门槛；
/// 独立整脸头像（rover_m、rover_m@skin、rover_f@skin）与普通角色面积一致，沿用 0.45
fn pass(name: &str) -> f32 {
    if matches!(name, "rover_f" | "rover_old") {
        ROVER_PASS
    } else {
        PASS
    }
}

/// 细比时这个人最多看几张头像，粗筛最像的在前。时装多了以后全比会超出识别时限；
/// 漂泊者有男有女，多看一张
fn faces_each(name: &str) -> usize {
    if person(name) == "rover" {
        2
    } else {
        1
    }
}

impl Slot {
    pub fn sure(&self) -> bool {
        self.score >= pass(self.name) && self.score - self.second_score >= LEAD
    }
}

/// 按号位排的三个人，漂泊者不分男女都记作 rover
pub type Team = [&'static str; 3];

/// 认出的整支队伍（1 到 3 人，按从上到下排），漂泊者不分男女都记作 rover
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Squad {
    names: [&'static str; 3],
    len: u8,
}

impl Squad {
    pub fn three(names: Team) -> Self {
        Self { names, len: 3 }
    }

    pub fn duo(a: &'static str, b: &'static str) -> Self {
        Self {
            names: [a, b, ""],
            len: 2,
        }
    }

    pub fn solo(a: &'static str) -> Self {
        Self {
            names: [a, "", ""],
            len: 1,
        }
    }

    pub fn len(&self) -> usize {
        self.len as usize
    }

    pub fn as_slice(&self) -> &[&'static str] {
        &self.names[..self.len as usize]
    }

    pub fn is_three(&self) -> bool {
        self.len == 3
    }

    pub fn as_three(self) -> Option<Team> {
        self.is_three().then_some(self.names)
    }
}

/// 单人或双人的候选排布（供 Steady 累积或 Matcher 记原位）
#[derive(Clone, Copy, Debug)]
pub struct FewCand {
    pub squad: Squad,
    pub layout: usize,
    pub pos: [f32; 2],
    pub slots: [Slot; 2],
    pub voids: [f32; 2],
    pub void_len: u8,
}

#[derive(Clone, Copy, Debug)]
pub struct Reading {
    pub team: Option<Team>,
    pub slots: [Slot; 3],
    pub layout: usize,
    /// 手柄双人半格位置认出两位不同人
    pub pad_duo: Option<[Slot; 2]>,
    /// 单人、双人认定后的原位比对命中
    pub held_few: Option<Squad>,
    /// 常规三格都未认准且本次隔次跳过了半格搜索，供 Steady 区分主动跳过与真实未命中
    pub half_skipped: bool,
}

impl Reading {
    /// 认准了几个
    pub fn known(&self) -> usize {
        if let Some(s) = self.held_few {
            return s.len();
        }
        if self.pad_duo.is_some() {
            return 2;
        }
        self.slots.iter().filter(|s| s.sure()).count()
    }

    /// 本次直接认出的整支队伍（三人队、手柄双人、或单/双人原位复核命中）
    pub fn full_squad(&self) -> Option<Squad> {
        if let Some(t) = self.team {
            return Some(Squad::three(t));
        }
        if let Some(s) = self.pad_duo {
            return Some(Squad::duo(person(s[0].name), person(s[1].name)));
        }
        self.held_few
    }

    /// 符合单人、双人排法与空位门槛的候选（含手柄双人半格和其余三种常规格位）
    pub fn few_cand(&self) -> Option<FewCand> {
        if self.team.is_some() {
            return None;
        }
        if let Some(s) = self.pad_duo {
            return Some(FewCand {
                squad: Squad::duo(person(s[0].name), person(s[1].name)),
                layout: 0,
                pos: PAD_DUO_POS,
                slots: s,
                voids: [0.0; 2],
                void_len: 0,
            });
        }
        let s = self.slots;
        let mask = [s[0].sure(), s[1].sure(), s[2].sure()];
        match (self.layout, mask) {
            // 键鼠单人：第 1 格
            (1, [true, false, false]) if s[1].score < FEW_VOID && s[2].score < FEW_VOID => {
                Some(FewCand {
                    squad: Squad::solo(person(s[0].name)),
                    layout: 1,
                    pos: [0.0, 0.0],
                    slots: [s[0], Slot::default()],
                    voids: [s[1].score, s[2].score],
                    void_len: 2,
                })
            }
            // 键鼠双人：第 1、2 格
            (1, [true, true, false])
                if person(s[0].name) != person(s[1].name) && s[2].score < FEW_VOID =>
            {
                Some(FewCand {
                    squad: Squad::duo(person(s[0].name), person(s[1].name)),
                    layout: 1,
                    pos: [0.0, 1.0],
                    slots: [s[0], s[1]],
                    voids: [s[2].score, 0.0],
                    void_len: 1,
                })
            }
            // 手柄单人：第 2 格（整体居中）
            (0, [false, true, false]) if s[0].score < FEW_VOID && s[2].score < FEW_VOID => {
                Some(FewCand {
                    squad: Squad::solo(person(s[1].name)),
                    layout: 0,
                    pos: [1.0, 0.0],
                    slots: [s[1], Slot::default()],
                    voids: [s[0].score, s[2].score],
                    void_len: 2,
                })
            }
            _ => None,
        }
    }

    /// 这次读数是否仍吻合给定队伍（含同一队在手柄、键鼠间切布局）
    pub fn matches_squad(&self, squad: Squad) -> bool {
        self.full_squad() == Some(squad) || self.few_cand().is_some_and(|c| c.squad == squad)
    }

    fn total(&self) -> f32 {
        self.slots.iter().map(|s| s.score).sum()
    }

    /// 测试用：每一位最像谁、认没认准
    #[cfg(test)]
    pub fn fake(names: Team, sure: [bool; 3]) -> Reading {
        let slot = |i: usize| Slot {
            name: names[i],
            score: if sure[i] { 0.6 } else { 0.3 },
            ..Default::default()
        };
        Reading {
            team: (sure == [true; 3]).then_some(names),
            slots: [slot(0), slot(1), slot(2)],
            layout: 1,
            pad_duo: None,
            held_few: None,
            half_skipped: false,
        }
    }
}

/// 头像名对应哪个人：时装头像叫“角色@skin”，漂泊者不分男女
pub fn person(name: &str) -> &str {
    if name.starts_with("rover") {
        "rover"
    } else {
        name.split('@').next().unwrap_or(name)
    }
}

/* ---------- 滤波与缩放 ---------- */

#[cfg(target_arch = "x86_64")]
fn has_avx2() -> bool {
    static AVX2: OnceLock<bool> = OnceLock::new();
    *AVX2.get_or_init(|| std::is_x86_feature_detected!("avx2"))
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn blur_avx2(a: &[f32], n: usize, k: &[f32]) -> Vec<f32> {
    blur_scalar(a, n, k)
}

#[inline(always)]
fn blur_scalar(a: &[f32], n: usize, k: &[f32]) -> Vec<f32> {
    let r = k.len() / 2;
    let (mut tmp, mut out) = (vec![0.0; n * n], vec![0.0; n * n]);
    let mut line = vec![0.0; n + 2 * r];
    for y in 0..n {
        let row = &a[y * n..(y + 1) * n];
        line[..r].fill(row[0]);
        line[r..r + n].copy_from_slice(row);
        line[r + n..].fill(row[n - 1]);
        for (i, &kv) in k.iter().enumerate() {
            for (o, &v) in tmp[y * n..(y + 1) * n].iter_mut().zip(&line[i..i + n]) {
                *o += kv * v;
            }
        }
    }
    for y in 0..n {
        for (i, &kv) in k.iter().enumerate() {
            let src = (y + i).saturating_sub(r).min(n - 1);
            for (o, &v) in out[y * n..(y + 1) * n]
                .iter_mut()
                .zip(&tmp[src * n..(src + 1) * n])
            {
                *o += kv * v;
            }
        }
    }
    out
}

/// 高斯模糊，边缘按最外一圈延伸
fn blur(a: &[f32], n: usize, k: &[f32]) -> Vec<f32> {
    #[cfg(target_arch = "x86_64")]
    if has_avx2() {
        // SAFETY: 已通过 CPUID 确认支持 AVX2，内部仅做纯切片浮点运算
        return unsafe { blur_avx2(a, n, k) };
    }
    blur_scalar(a, n, k)
}

fn gauss(sigma: f32, radius: i32) -> Vec<f32> {
    let k: Vec<f32> = (-radius..=radius)
        .map(|i| (-((i * i) as f32) / (2.0 * sigma * sigma)).exp())
        .collect();
    let sum: f32 = k.iter().sum();
    k.into_iter().map(|v| v / sum).collect()
}

/// 缩放用的权重：每个输出点取哪一段输入、各占多少。放大缩小都用三角滤波
pub struct Taps(Vec<(i32, Vec<f32>)>);

impl Taps {
    /// 把从 0 开始、长 len 的一段缩成 out 个点
    pub fn new(len: f32, out: usize) -> Self {
        let scale = len / out as f32;
        let support = scale.max(1.0);
        Taps(
            (0..out)
                .map(|i| {
                    let center = (i as f32 + 0.5) * scale;
                    let from = (center - support - 0.5).ceil() as i32;
                    let to = (center + support - 0.5).floor() as i32;
                    let mut w: Vec<f32> = (from..=to)
                        .map(|j| 1.0 - ((j as f32 + 0.5 - center) / support).abs())
                        .map(|v| v.max(0.0))
                        .collect();
                    let sum: f32 = w.iter().sum();
                    w.iter_mut().for_each(|v| *v /= sum);
                    (from, w)
                })
                .collect(),
        )
    }
}

/// 从图上 (x0, y0) 起按权重取一块
pub fn resample(img: &Gray, x0: i32, y0: i32, tx: &Taps, ty: &Taps) -> Vec<f32> {
    let at = |v: i32, len: usize| v.clamp(0, len as i32 - 1) as usize;
    let first = ty.0.first().map_or(0, |t| t.0);
    let last = ty.0.last().map_or(0, |t| t.0 + t.1.len() as i32);
    let n = tx.0.len();
    let mut rows = Vec::with_capacity((last - first) as usize * n);
    for j in first..last {
        let row = &img.px[at(y0 + j, img.h) * img.w..][..img.w];
        for (from, w) in &tx.0 {
            let mut v = 0.0;
            for (i, k) in w.iter().enumerate() {
                v += k * row[at(x0 + from + i as i32, img.w)];
            }
            rows.push(v);
        }
    }
    let mut out = vec![0.0; n * ty.0.len()];
    for (o, (from, w)) in out.chunks_mut(n).zip(&ty.0) {
        for (i, &k) in w.iter().enumerate() {
            let src = &rows[(from - first) as usize * n + i * n..][..n];
            for (o, &v) in o.iter_mut().zip(src) {
                *o += k * v;
            }
        }
    }
    out
}

#[inline(always)]
fn dot(a: &[f32], b: &[f32]) -> f32 {
    // 分 8 路累加，编译器才肯用向量指令
    let mut lane = [0.0f32; 8];
    for (x, y) in a.as_chunks::<8>().0.iter().zip(b.as_chunks::<8>().0) {
        for i in 0..8 {
            lane[i] += x[i] * y[i];
        }
    }
    lane.iter().sum()
}

/// 粗筛单条候选：(得分, 模板下标, 尺寸, dx, dy)
type CoarseHit = (f32, usize, i32, i32, i32);

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn score_coarse_avx2(
    lib: &[Face],
    p: &Patch,
    best: &mut [CoarseHit],
    size: i32,
    dx: i32,
    dy: i32,
) {
    for (b, face) in best.iter_mut().zip(lib) {
        let v = face.coarse.score(p);
        if v > b.0 {
            *b = (v, b.1, size, dx, dy);
        }
    }
}

/* ---------- 头像库 ---------- */

struct Template {
    dw: Vec<f32>,
    w: Vec<f32>,
    sum: f32,
    norm: f32,
}

impl Template {
    fn new(gray: &[f32], solid: &[f32], see: &[f32], n: usize, k: &[f32]) -> Self {
        let near: Vec<f32> = blur(solid, n, k).iter().map(|v| v.max(1e-3)).collect();
        let shown: Vec<f32> = gray.iter().zip(solid).map(|(g, s)| g * s).collect();
        let low = blur(&shown, n, k);
        // 边缘一圈会混进背景，不看
        let w: Vec<f32> = (0..n * n)
            .map(|i| solid[i] * see[i] * f32::from(near[i] > 0.6))
            .collect();
        let mut d: Vec<f32> = (0..n * n)
            .map(|i| (gray[i] - low[i] / near[i]) * solid[i])
            .collect();
        let sum: f32 = w.iter().sum();
        let mean = dot(&d, &w) / sum;
        d.iter_mut().for_each(|v| *v -= mean);
        let dw: Vec<f32> = d.iter().zip(&w).map(|(d, w)| d * w).collect();
        let norm = dot(&dw, &d).sqrt();
        Template { dw, w, sum, norm }
    }

    #[inline(always)]
    fn score(&self, p: &Patch) -> f32 {
        let m = dot(&p.d, &self.w) / self.sum;
        let var = (dot(&p.sq, &self.w) - m * m * self.sum).max(1e-6);
        dot(&p.d, &self.dw) / (var.sqrt() * self.norm)
    }
}

/// 待认的一小块：细节和它的平方
struct Patch {
    d: Vec<f32>,
    sq: Vec<f32>,
}

struct Face {
    name: &'static str,
    fine: Template,
    coarse: Template,
}

/// 2x2 合一
fn half(a: &[f32], n: usize, all: bool) -> Vec<f32> {
    let m = n / 2;
    (0..m * m)
        .map(|i| {
            let (x, y) = (i % m * 2, i / m * 2);
            let q = [
                a[y * n + x],
                a[y * n + x + 1],
                a[(y + 1) * n + x],
                a[(y + 1) * n + x + 1],
            ];
            if all {
                q.into_iter().fold(1.0, f32::min)
            } else {
                q.iter().sum::<f32>() / 4.0
            }
        })
        .collect()
}

fn library() -> &'static [Face] {
    static LIB: OnceLock<Vec<Face>> = OnceLock::new();
    LIB.get_or_init(|| {
        let bytes: &'static [u8] = include_bytes!("portraits.bin");
        let (big, small) = (gauss(3.0, 9), gauss(1.5, 5));
        let count = u16::from_le_bytes([bytes[0], bytes[1]]) as usize;
        let mut at = 2;
        (0..count)
            .map(|_| {
                let len = bytes[at] as usize;
                let name = std::str::from_utf8(&bytes[at + 1..at + 1 + len]).expect("头像名");
                at += 1 + len;
                let (gray, flags) = bytes[at..at + 8192].split_at(4096);
                at += 8192;
                let gray: Vec<f32> = gray.iter().map(|&v| f32::from(v)).collect();
                let solid: Vec<f32> = flags.iter().map(|&v| f32::from(v & 1)).collect();
                let see: Vec<f32> = flags.iter().map(|&v| f32::from(v >> 1 & 1)).collect();
                Face {
                    name,
                    fine: Template::new(&gray, &solid, &see, 64, &big),
                    coarse: Template::new(
                        &half(&gray, 64, false),
                        &half(&solid, 64, true),
                        &half(&see, 64, true),
                        32,
                        &small,
                    ),
                }
            })
            .collect()
    })
}

/* ---------- 认 ---------- */

/// 一种取图尺寸：边长，和缩到 n x n 的权重
struct Cut {
    n: usize,
    k: Vec<f32>,
    taps: HashMap<i32, Taps>,
}

impl Cut {
    fn new(n: usize, sigma: f32, radius: i32) -> Self {
        Cut {
            n,
            k: gauss(sigma, radius),
            taps: HashMap::new(),
        }
    }

    fn patch(&mut self, img: &Gray, x: i32, y: i32, size: i32) -> Option<Patch> {
        if x < 0 || y < 0 || x + size > img.w as i32 || y + size > img.h as i32 {
            return None;
        }
        let n = self.n;
        let t = self
            .taps
            .entry(size)
            .or_insert_with(|| Taps::new(size as f32, n));
        let p = resample(img, x, y, t, t);
        let low = blur(&p, n, &self.k);
        let d: Vec<f32> = p.iter().zip(&low).map(|(a, b)| a - b).collect();
        let sq = d.iter().map(|v| v * v).collect();
        Some(Patch { d, sq })
    }
}

#[derive(Clone, Copy)]
struct Anchor {
    squad: Squad,
    layout: usize,
    offset: (i32, i32),
    /// 实际人数在 squad.len()，每项为 (具体模板名, (x, y, size), 格位 pos)
    slots: [(&'static str, (i32, i32, i32), f32); 3],
}

pub struct Matcher {
    coarse: Cut,
    fine: Cut,
    /// 放宽搜索找到的偏移，两套界面各记各的
    offset: [(i32, i32); 2],
    /// 上次认出来的是哪套界面，下次先试它
    last: usize,
    /// 上回三个人都认准时的结果：下回先看他们还在不在原位
    held: Option<Reading>,
    /// 单人、双人认定后的原位缓存与已连续原位比对次数
    few_held: Option<(Anchor, Reading)>,
    few_hits: u8,
    /// 常规三格一个都没认准时，是否本次去半格位置找手柄双人（隔一次才做）
    try_half: bool,
    /// 上次认全的一到三张脸的位置：给“看脸”这道门和消失检测用，独立于 held
    anchor: Option<Anchor>,
    /// Steady 已确认换队但当前帧不全时，记下待恢复原位的目标队伍
    pending_anchor: Option<Squad>,
}

impl Default for Matcher {
    fn default() -> Self {
        Matcher {
            coarse: Cut::new(32, 1.5, 5),
            fine: Cut::new(64, 3.0, 9),
            offset: [(0, 0); 2],
            last: 0,
            held: None,
            few_held: None,
            few_hits: 0,
            try_half: true,
            anchor: None,
            pending_anchor: None,
        }
    }
}

/// 每种属性有谁，顺序同 icons.bin。和 src/axes.js 的角色表对得上（有单测），加角色时两边一起加
const ELEMENTS: [&[&str]; 6] = [
    // fusion
    &[
        "anna",
        "jingran",
        "daniya",
        "aimisi",
        "moning",
        "jiabeilina",
        "lupa",
        "bulante",
        "changli",
        "anke",
        "chixia",
        "motefei",
    ],
    // glacio
    &[
        "suisui", "luosela", "feixue", "kelaita", "zhezhi", "lingyang", "youhu", "baizhi", "sanhua",
    ],
    // electro
    &[
        "suoming",
        "xin",
        "libeika",
        "aogusita",
        "xiangliyao",
        "yinlin",
        "kakaluo",
        "buling",
        "dengdeng",
        "yuanwu",
    ],
    // aero
    &[
        "qingxiao", "xigelika", "qiuyuan", "younuo", "xiakong", "katixiya", "jiyan", "jianxin",
        "yangyang", "qiushui",
    ],
    // spectro
    &[
        "luxier",
        "lili",
        "luxi",
        "luhesi",
        "linnai",
        "zanni",
        "feibi",
        "shouanren",
        "jinxi",
        "weilinai",
    ],
    // havoc
    &[
        "xuanling",
        "qianxiao",
        "fuluoluo",
        "kanteleila",
        "luokeke",
        "chun",
        "danjin",
        "taoqi",
    ],
];
/// 每种属性做了几种大小的圆标模板（tools/portraits.py 的 WIDTHS）
const ICON_WIDTHS: usize = 6;

/// 这个人的圆标可能是哪几种属性：查得到就只比那一种，漂泊者和不认识的六种都比
fn elements_of(name: &str) -> std::ops::Range<usize> {
    let name = person(name);
    match ELEMENTS.iter().position(|who| who.contains(&name)) {
        Some(e) => e..e + 1,
        None => 0..ELEMENTS.len(),
    }
}

/// 减掉整块的平均亮度，以及从一边亮到另一边的斜坡：圆标底盘半透明，亮光从背后透出来会盖过图案（B-052）。
/// 取的点上下左右对称，横竖两个方向可以分开算
fn level(v: &mut [f32], pts: &[(i32, i32)]) {
    let (mut sum, mut sx, mut sy, mut xx) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for (&a, &(x, y)) in v.iter().zip(pts) {
        let (x, y) = (x as f32, y as f32);
        sum += a;
        sx += a * x;
        sy += a * y;
        xx += x * x;
    }
    let (mean, kx, ky) = (sum / pts.len() as f32, sx / xx, sy / xx);
    for (a, &(x, y)) in v.iter_mut().zip(pts) {
        *a -= mean + kx * x as f32 + ky * y as f32;
    }
}

struct IconLib {
    pts: Vec<(i32, i32)>,
    /// 先按属性再按大小排，每种属性 ICON_WIDTHS 张
    tpls: Vec<(Vec<f32>, f32)>,
}

fn icon_lib() -> &'static IconLib {
    static LIB: OnceLock<IconLib> = OnceLock::new();
    LIB.get_or_init(|| {
        let bytes: &[u8] = include_bytes!("icons.bin");
        assert_eq!(bytes.len(), ELEMENTS.len() * ICON_WIDTHS * 17 * 17);
        let mut pts = Vec::new();
        let mut idxs = Vec::new();
        for dy in -8..=8i32 {
            for dx in -8..=8i32 {
                if dx * dx + dy * dy <= 49 {
                    pts.push((dx, dy));
                    idxs.push(((dy + 8) * 17 + (dx + 8)) as usize);
                }
            }
        }
        let tpls = bytes
            .as_chunks::<{ 17 * 17 }>()
            .0
            .iter()
            .map(|raw| {
                let mut u: Vec<f32> = idxs.iter().map(|&i| f32::from(raw[i])).collect();
                level(&mut u, &pts);
                let uu = u.iter().map(|v| v * v).sum::<f32>();
                (u, uu)
            })
            .collect();
        IconLib { pts, tpls }
    })
}

/// 这个位置有没有 name 的属性圆标。游戏里各属性的圆标大小不一，几种大小都比，取最高分
fn icon_score(pq_img: &Gray, cx: i32, cy: i32, name: &str) -> f32 {
    let lib = icon_lib();
    let els = elements_of(name);
    let tpls = &lib.tpls[els.start * ICON_WIDTHS..els.end * ICON_WIDTHS];
    let mut best = -1.0f32;
    let mut patch = vec![0.0f32; lib.pts.len()];
    for dy in -2..=2 {
        for dx in -2..=2 {
            let (ox, oy) = (cx + dx, cy + dy);
            if ox - 8 < 0 || ox + 8 >= pq_img.w as i32 || oy - 8 < 0 || oy + 8 >= pq_img.h as i32 {
                continue;
            }
            for (dst, &(px, py)) in patch.iter_mut().zip(&lib.pts) {
                *dst = pq_img.px[(oy + py) as usize * pq_img.w + (ox + px) as usize];
            }
            level(&mut patch, &lib.pts);
            let dd = patch.iter().map(|v| v * v).sum::<f32>();
            for (u, uu) in tpls {
                let mut du = 0.0f32;
                for (&d, &uv) in patch.iter().zip(u) {
                    du += d * uv;
                }
                let s = du / (dd * uu + 1e-6).sqrt();
                if s > best {
                    best = s;
                }
            }
        }
    }
    best
}

/// 不看脸，直接用 PQ 码图算三个号位的属性圆标分与在场号位（1..=3）。names = 各号位是谁
pub fn on_field_raw(
    pq_img: &Gray,
    layout: usize,
    offset: (i32, i32),
    names: Team,
) -> (Option<u8>, [f32; 3]) {
    let (bx, by) = ICON_CENTER[layout];
    let v = [0, 1, 2].map(|k| {
        let cx = bx + offset.0;
        let cy = by + (SPACING * k as f32).round() as i32 + offset.1;
        icon_score(pq_img, cx, cy, names[k])
    });
    let mut s = v;
    s.sort_by(f32::total_cmp);
    let who = if s[1] >= 0.5 && s[1] - s[0] >= 0.15 {
        let mut min_i = 0;
        if v[1] < v[min_i] {
            min_i = 1;
        }
        if v[2] < v[min_i] {
            min_i = 2;
        }
        Some((min_i + 1) as u8)
    } else {
        None
    };
    (who, v)
}

/// 双人队属性圆标在场判断：两个圆标分，高的 >= 0.5 且两者差 >= 0.15 时低的那位在场（1 或 2）
fn on_field_duo(
    pq_img: &Gray,
    layout: usize,
    offset: (i32, i32),
    pos: [f32; 2],
    names: [&str; 2],
) -> (Option<u8>, [f32; 3]) {
    let (bx, by) = ICON_CENTER[layout];
    let v0 = icon_score(
        pq_img,
        bx + offset.0,
        by + (SPACING * pos[0]).round() as i32 + offset.1,
        names[0],
    );
    let v1 = icon_score(
        pq_img,
        bx + offset.0,
        by + (SPACING * pos[1]).round() as i32 + offset.1,
        names[1],
    );
    let (hi, lo, who_slot) = if v0 >= v1 {
        (v0, v1, 2u8)
    } else {
        (v1, v0, 1u8)
    };
    let who = (hi >= 0.5 && hi - lo >= 0.15).then_some(who_slot);
    (who, [v0, v1, 0.0])
}

impl Matcher {
    fn origin(&self, layout: usize, slot: usize) -> (i32, i32) {
        let (x, y) = BASE[layout];
        let (dx, dy) = self.offset[layout];
        (x + dx, y + (SPACING * slot as f32) as i32 + dy)
    }

    fn origin_pos(&self, layout: usize, pos: f32) -> (i32, i32) {
        let (x, y) = BASE[layout];
        let (dx, dy) = self.offset[layout];
        (x + dx, y + (SPACING * pos).round() as i32 + dy)
    }

    /// 在一个头像位附近认人。reach = 上下左右各找多远
    fn slot(
        &mut self,
        img: &Gray,
        (x, y): (i32, i32),
        sizes: &[i32],
        reach: i32,
    ) -> (Slot, (i32, i32)) {
        let corner = |size: i32, dx: i32, dy: i32| (x + dx + 37 - size / 2, y + dy + 37 - size / 2);
        let lib = library();
        // 粗筛：按尺寸各自保留每个头像最像的位置，避免真头像落在尺寸缝隙中时被错尺寸的局部峰带偏
        let mut per_size: Vec<Vec<CoarseHit>> = (0..sizes.len())
            .map(|_| (0..lib.len()).map(|i| (f32::MIN, i, 0, 0, 0)).collect())
            .collect();
        #[cfg(target_arch = "x86_64")]
        let use_avx2 = has_avx2();
        for (si, &size) in sizes.iter().enumerate() {
            let bucket = &mut per_size[si];
            for dy in (-reach..=reach).step_by(4) {
                for dx in (-reach..=reach).step_by(4) {
                    let (left, top) = corner(size, dx, dy);
                    let Some(p) = self.coarse.patch(img, left, top, size) else {
                        continue;
                    };
                    #[cfg(target_arch = "x86_64")]
                    if use_avx2 {
                        // SAFETY: 已通过 CPUID 确认支持 AVX2，内部仅做纯切片浮点乘加
                        unsafe { score_coarse_avx2(lib, &p, bucket, size, dx, dy) };
                        continue;
                    }
                    for (b, face) in bucket.iter_mut().zip(lib) {
                        let v = face.coarse.score(&p);
                        if v > b.0 {
                            *b = (v, b.1, size, dx, dy);
                        }
                    }
                }
            }
        }
        let mut best: Vec<CoarseHit> = (0..lib.len())
            .map(|i| {
                per_size
                    .iter()
                    .map(|b| b[i])
                    .max_by(|a, b| a.0.total_cmp(&b.0))
                    .unwrap_or((f32::MIN, i, 0, 0, 0))
            })
            .collect();
        best.sort_by(|a, b| b.0.total_cmp(&a.0));
        // 细比：前 4 个不同的人，每人最多 faces_each 张头像
        let mut people: Vec<(&str, usize)> = Vec::new();
        let mut seen: HashMap<(i32, i32, i32), Option<Patch>> = HashMap::new();
        let mut scores: Vec<(f32, &'static str, i32, i32, i32)> = Vec::new();
        let climb = |fine: &mut Cut,
                     seen: &mut HashMap<(i32, i32, i32), Option<Patch>>,
                     face: &Face,
                     start_size: i32,
                     start_dx: i32,
                     start_dy: i32| {
            let mut top = (f32::MIN, face.name, start_dx, start_dy, start_size);
            'climb: for r in [2, 1] {
                for _ in 0..5 {
                    let (prev, _, cx, cy, cs) = top;
                    for s in [cs - r, cs, cs + r] {
                        for ey in [cy - r, cy, cy + r] {
                            for ex in [cx - r, cx, cx + r] {
                                let (left, up) = corner(s, ex, ey);
                                let p = seen
                                    .entry((s, ex, ey))
                                    .or_insert_with(|| fine.patch(img, left, up, s));
                                if let Some(p) = p {
                                    let v = face.fine.score(p);
                                    if v > top.0 + 1e-6 {
                                        top = (v, face.name, ex, ey, s);
                                    }
                                }
                            }
                        }
                    }
                    if top.0 < CLIMB {
                        break 'climb;
                    }
                    if top.0 <= prev + 1e-6 || (top.2, top.3, top.4) == (cx, cy, cs) {
                        break;
                    }
                }
            }
            top
        };
        for &(v, i, size, dx, dy) in &best {
            let face = &lib[i];
            if v == f32::MIN {
                continue;
            }
            match people.iter().position(|p| p.0 == person(face.name)) {
                Some(k) if people[k].1 < faces_each(face.name) => people[k].1 += 1,
                None if people.len() < 4 => people.push((person(face.name), 1)),
                _ => continue,
            }
            let mut top = climb(&mut self.fine, &mut seen, face, size, dx, dy);
            // 细比分数卡在半高区间时，补试其他粗筛尺寸，防局部峰把真头像拦在 0.5x（空画面 <0.38 不触发，不增空帧耗时）
            if top.0 >= RESCUE_LO && top.0 < RESCUE_HI {
                for bucket in &per_size {
                    let (bv, _, bs, bdx, bdy) = bucket[i];
                    if bv == f32::MIN || bs == size {
                        continue;
                    }
                    let cand = climb(&mut self.fine, &mut seen, face, bs, bdx, bdy);
                    if cand.0 > top.0 {
                        top = cand;
                    }
                }
            }
            scores.push(top);
        }
        scores.sort_by(|a, b| b.0.total_cmp(&a.0));
        let Some(&(score, name, dx, dy, size)) = scores.first() else {
            return (Slot::default(), (0, 0));
        };
        let other = scores.iter().find(|s| person(s.1) != person(name));
        let slot = Slot {
            name,
            score,
            second: other.map_or("", |s| s.1),
            second_score: other.map_or(0.0, |s| s.0),
            at: (corner(size, dx, dy).0, corner(size, dx, dy).1, size),
        };
        (slot, (dx, dy))
    }

    /// 按一套界面认三个人
    fn layout(&mut self, img: &Gray, layout: usize) -> Reading {
        let slots = [0, 1, 2].map(|i| self.slot(img, self.origin(layout, i), &SIZES, NEAR).0);
        let names = slots.map(|s| person(s.name));
        let ok = slots.iter().all(Slot::sure)
            && names[0] != names[1]
            && names[0] != names[2]
            && names[1] != names[2];
        Reading {
            team: ok.then_some(names),
            slots,
            layout,
            pad_duo: None,
            held_few: None,
            half_skipped: false,
        }
    }

    /// 手柄双人半格位置找两位不同的人
    fn pad_duo(&mut self, img: &Gray) -> Option<[Slot; 2]> {
        let s0 = self
            .slot(img, self.origin_pos(0, PAD_DUO_POS[0]), &SIZES, NEAR)
            .0;
        let s1 = self
            .slot(img, self.origin_pos(0, PAD_DUO_POS[1]), &SIZES, NEAR)
            .0;
        if s0.sure() && s1.sure() && person(s0.name) != person(s1.name) {
            Some([s0, s1])
        } else {
            None
        }
    }

    /// 上回认准的三个人还在原位吗。只比这三张脸，不翻全库
    fn still(&mut self, img: &Gray) -> Option<Reading> {
        let mut now = self.held.take()?;
        for s in &mut now.slots {
            let (x, y, size) = s.at;
            let face = library().iter().find(|f| f.name == s.name)?;
            s.score = f32::MIN;
            for (dx, dy) in (0..9).map(|i| (i % 3 * 2 - 2, i / 3 * 2 - 2)) {
                if let Some(p) = self.fine.patch(img, x + dx, y + dy, size) {
                    s.score = s.score.max(face.fine.score(&p));
                }
            }
            if s.score < pass(s.name) {
                return None;
            }
        }
        self.held = Some(now);
        Some(now)
    }

    /// 单人、双人认定后的原位比对：只比这 1 或 2 张脸；每做满 5 次后第 6 次回退做完整识别，防止第三个人入队后一直没发现
    fn still_few(&mut self, img: &Gray) -> Option<Reading> {
        let (anchor, mut now) = self.few_held.take()?;
        if self.few_hits >= FEW_STILL_LIMIT {
            self.few_hits = 0;
            return None;
        }
        let lib = library();
        let n = anchor.squad.len();
        let mut scores = [0.0f32; 2];
        for (i, &(name, (x, y, size), _)) in anchor.slots[..n].iter().enumerate() {
            let face = lib.iter().find(|f| f.name == name)?;
            let mut best = f32::MIN;
            for (dx, dy) in (0..9).map(|k| (k % 3 * 2 - 2, k / 3 * 2 - 2)) {
                if let Some(p) = self.fine.patch(img, x + dx, y + dy, size) {
                    best = best.max(face.fine.score(&p));
                }
            }
            if best < pass(name) {
                self.few_hits = 0;
                return None;
            }
            scores[i] = best;
        }
        if let Some(duo) = now.pad_duo.as_mut() {
            duo[0].score = scores[0];
            duo[1].score = scores[1];
        } else {
            for (i, &(_, _, pos)) in anchor.slots[..n].iter().enumerate() {
                let idx = pos.round() as usize;
                if idx < 3 {
                    now.slots[idx].score = scores[i];
                }
            }
        }
        now.held_few = Some(anchor.squad);
        now.half_skipped = false;
        self.few_hits += 1;
        self.few_held = Some((anchor, now));
        Some(now)
    }

    fn anchor_from_three(&self, r: &Reading, team: Team) -> Anchor {
        Anchor {
            squad: Squad::three(team),
            layout: r.layout,
            offset: self.offset[r.layout],
            slots: [
                (r.slots[0].name, r.slots[0].at, 0.0),
                (r.slots[1].name, r.slots[1].at, 1.0),
                (r.slots[2].name, r.slots[2].at, 2.0),
            ],
        }
    }

    fn anchor_from_few(&self, cand: &FewCand) -> Anchor {
        let mut slots = [("", (0, 0, 0), 0.0f32); 3];
        for i in 0..cand.squad.len() {
            slots[i] = (cand.slots[i].name, cand.slots[i].at, cand.pos[i]);
        }
        Anchor {
            squad: cand.squad,
            layout: cand.layout,
            offset: self.offset[cand.layout],
            slots,
        }
    }

    fn hold_few(&mut self, anchor: Anchor, mut r: Reading) {
        r.held_few = Some(anchor.squad);
        self.held = None;
        self.few_held = Some((anchor, r));
        self.few_hits = 0;
    }

    pub fn read(&mut self, img: &Gray) -> Reading {
        if let Some(same) = self.still(img) {
            return same;
        }
        if let Some(same) = self.still_few(img) {
            return same;
        }
        let mut r = self.layout(img, self.last);
        // 认准了一个就是这套界面，另一套不用看了
        if r.known() == 0 {
            let other = self.layout(img, 1 - self.last);
            if other.known() > 0 {
                self.last = other.layout;
            }
            if other.known() > 0 || other.total() > r.total() {
                r = other;
            }
        }
        // 原来的三格一个都没认准时，隔一次去半格位置找手柄双人（命中或未命中都严格交替）
        if r.known() == 0 {
            if self.try_half {
                self.try_half = false;
                if let Some(duo) = self.pad_duo(img) {
                    r.pad_duo = Some(duo);
                    r.layout = 0;
                    self.last = 0;
                }
            } else {
                self.try_half = true;
                r.half_skipped = true;
            }
        }
        if let Some(team) = r.team {
            self.held = Some(r);
            self.few_held = None;
            self.few_hits = 0;
            self.set_anchor_three(&r, team);
        } else if let Some(cand) = r.few_cand() {
            // 已经认出的是这支单/双人队（周期完整识别、手柄键鼠切换或待恢复原位）：更新原位并回到省事路
            if self.pending_anchor == Some(cand.squad)
                || (self.pending_anchor.is_none()
                    && self.anchor.is_some_and(|a| a.squad == cand.squad))
            {
                let a = self.anchor_from_few(&cand);
                self.anchor = Some(a);
                self.pending_anchor = None;
                self.hold_few(a, r);
            }
        }
        r
    }

    fn set_anchor_three(&mut self, r: &Reading, team: Team) {
        let squad = Squad::three(team);
        if let Some(want) = self.pending_anchor {
            if want == squad {
                self.anchor = Some(self.anchor_from_three(r, team));
                self.pending_anchor = None;
            }
            return;
        }
        // 已有锚点且这次是别的队时，等 Steady 真正确认换队后由 accept_anchor 切换，避免未确认帧打断消失判定
        if self.anchor.is_none_or(|a| a.squad == squad) {
            self.anchor = Some(self.anchor_from_three(r, team));
        }
    }

    /// Steady 确认换到新队时更新锚点（1/2/3 人通用）；若当前帧不完整，先使旧原位失效，待首张完整帧恢复
    pub fn accept_anchor(&mut self, r: &Reading, squad: Squad) {
        self.anchor = None;
        self.held = None;
        self.few_held = None;
        self.few_hits = 0;
        self.pending_anchor = Some(squad);
        self.sync_anchor(r, squad);
    }

    /// 已有已确认队伍但原位暂空时，收到匹配该队的完整帧即恢复原位
    pub fn sync_anchor(&mut self, r: &Reading, squad: Squad) {
        if self.anchor.is_some() {
            return;
        }
        if let Some(team) = squad.as_three() {
            if r.team == Some(team) {
                self.anchor = Some(self.anchor_from_three(r, team));
                self.held = Some(*r);
                self.pending_anchor = None;
            }
            return;
        }
        if let Some(cand) = r.few_cand().filter(|c| c.squad == squad) {
            let a = self.anchor_from_few(&cand);
            self.anchor = Some(a);
            self.pending_anchor = None;
            self.hold_few(a, *r);
        }
    }

    pub fn has_anchor(&self) -> bool {
        self.anchor.is_some()
    }

    pub fn clear_anchor(&mut self) {
        self.anchor = None;
        self.pending_anchor = None;
        self.held = None;
        self.few_held = None;
        self.few_hits = 0;
    }

    /// 上次认全的一到三张脸，有几张还在原位且过关（0 到实际人数）。不动 held
    pub fn faces_at(&mut self, srgb_img: &Gray) -> usize {
        let Some(anchor) = self.anchor else {
            return 0;
        };
        let lib = library();
        let mut count = 0;
        for &(name, (x, y, size), _) in &anchor.slots[..anchor.squad.len()] {
            let Some(face) = lib.iter().find(|f| f.name == name) else {
                continue;
            };
            let mut best = f32::MIN;
            for (dx, dy) in (0..9).map(|i| (i % 3 * 2 - 2, i / 3 * 2 - 2)) {
                if let Some(p) = self.fine.patch(srgb_img, x + dx, y + dy, size) {
                    best = best.max(face.fine.score(&p));
                }
            }
            if best >= pass(name) {
                count += 1;
            }
        }
        count
    }

    /// 看脸这道门 + 属性圆标：至少两张脸还在原位且过关，圆标的结果才算数；单人队不判在场
    pub fn field(&mut self, srgb_img: &Gray, pq_img: &Gray) -> (usize, Option<u8>, [f32; 3]) {
        let Some(anchor) = self.anchor else {
            return (0, None, [0.0; 3]);
        };
        let faces = self.faces_at(srgb_img);
        if anchor.squad.len() < 2 || faces < 2 {
            return (faces, None, [0.0; 3]);
        }
        let (who, scores) = if anchor.squad.len() == 2 {
            on_field_duo(
                pq_img,
                anchor.layout,
                anchor.offset,
                [anchor.slots[0].2, anchor.slots[1].2],
                [anchor.slots[0].0, anchor.slots[1].0],
            )
        } else {
            let names = anchor.slots.map(|s| s.0);
            on_field_raw(pq_img, anchor.layout, anchor.offset, names)
        };
        (faces, who, scores)
    }

    /// 都认不出时用：拿一个头像位在大范围里找，找到了而且三个人都对得上，才记住偏移
    pub fn widen(&mut self, img: &Gray, slot: usize) -> Option<Reading> {
        for layout in 0..2 {
            let was = self.offset[layout];
            self.offset[layout] = (0, 0);
            let at = self.origin(layout, slot);
            let (found, shift) = self.slot(img, at, &WIDE_SIZES, WIDE);
            if found.sure() {
                self.offset[layout] = shift;
                let r = self.layout(img, layout);
                if let Some(team) = r.team {
                    self.last = layout;
                    self.held = Some(r);
                    self.few_held = None;
                    self.few_hits = 0;
                    self.set_anchor_three(&r, team);
                    return Some(r);
                }
            }
            self.offset[layout] = was;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::Path};

    fn root(p: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(p)
    }

    /// PQ 码换成普通屏的明暗（203 尼特 = 255），同 _collab/reference/party-live.py 的 plain
    fn plain(v: f32) -> f32 {
        let e = (f64::from(v) / 255.0).powf(32.0 / 2523.0);
        let l = (e - 3424.0 / 4096.0).max(0.0) / (2413.0 / 128.0 - 2392.0 / 128.0 * e);
        let l = l.powf(16384.0 / 2610.0) * 10000.0 / 203.0;
        let s = if l <= 0.0031308 {
            l * 12.92
        } else {
            1.055 * l.powf(1.0 / 2.4) - 0.055
        };
        (s * 255.0) as f32
    }

    /// 参考样本是小图里 (0, 20) 起的 140x400 一块；(sx, sy) 是再故意挪开多少
    fn strip(name: &str, sx: i32, sy: i32) -> Gray {
        let file = fs::File::open(root("_collab/reference").join(name)).unwrap();
        let mut reader = png::Decoder::new(std::io::BufReader::new(file))
            .read_info()
            .unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        let ch = info.color_type.samples();
        let hdr = name != "party-pad.png";
        let mut img = Gray {
            w: STRIP_W,
            h: STRIP_H,
            px: vec![0.0; STRIP_W * STRIP_H],
        };
        for y in 0..info.height as i32 {
            for x in 0..info.width as i32 {
                let (tx, ty) = (x + sx, y + 20 + sy);
                if tx < 0 || ty < 0 || tx >= STRIP_W as i32 || ty >= STRIP_H as i32 {
                    continue;
                }
                let p = &buf[(y as usize * info.width as usize + x as usize) * ch..];
                let g = 0.299 * f32::from(p[0]) + 0.587 * f32::from(p[1]) + 0.114 * f32::from(p[2]);
                img.px[ty as usize * STRIP_W + tx as usize] = if hdr { plain(g) } else { g };
            }
        }
        img
    }

    #[test]
    fn knows_the_party_in_the_reference_shots() {
        for name in ["party-pad.png", "party-pad-hdr.png"] {
            let r = Matcher::default().read(&strip(name, 0, 0));
            assert_eq!(r.team, Some(["xin", "rover", "suisui"]), "{name} {r:?}");
            assert_eq!(r.layout, 0);
        }
    }

    #[test]
    fn refuses_to_guess_when_the_crop_is_off() {
        for (x, y) in [(100, 0), (-100, 0), (0, 100), (0, -100)] {
            let img = strip("party-pad.png", x, y);
            let mut m = Matcher::default();
            let r = m.read(&img);
            assert_eq!(r.team, None, "挪了 {x},{y} {r:?}");
            for slot in 0..3 {
                assert!(m.widen(&img, slot).is_none(), "挪了 {x},{y} 还认出来了");
            }
        }
    }

    #[test]
    fn widening_finds_a_shifted_party_and_remembers() {
        let img = strip("party-pad.png", -20, 24);
        let mut m = Matcher::default();
        assert_eq!(m.read(&img).team, None);
        let r = m.widen(&img, 0).expect("放宽后该认出来");
        assert_eq!(r.team, Some(["xin", "rover", "suisui"]));
        assert_eq!(m.read(&img).team, r.team, "记住了偏移");
    }

    /// 老板键鼠与手柄界面、2560x1600 HDR 的实机小图（灰度，已从画面顶边往下 140 单位取好）。
    /// 文件名就是答案：队伍_在场号位_编号；none = 没有队伍栏，black = 重开时的黑屏
    #[test]
    fn knows_the_live_samples() {
        let mut wrong = Vec::new();
        for (dir, expect) in [
            ("_collab/reference/party-live", 20),
            ("_collab/reference/party-live-pad", 14),
        ] {
            let mut files = 0;
            for f in fs::read_dir(root(dir)).unwrap() {
                let path = f.unwrap().path();
                let name = path.file_stem().unwrap().to_string_lossy().into_owned();
                let who = name.split('_').next().unwrap();
                let want: Vec<&str> = who.split('-').filter(|_| who.contains('-')).collect();
                let mut reader =
                    png::Decoder::new(std::io::BufReader::new(fs::File::open(&path).unwrap()))
                        .read_info()
                        .unwrap();
                let mut buf = vec![0; reader.output_buffer_size().unwrap()];
                let info = reader.next_frame(&mut buf).unwrap();
                assert_eq!((info.width, info.height), (STRIP_W as u32, STRIP_H as u32));
                let img = Gray {
                    w: STRIP_W,
                    h: STRIP_H,
                    px: buf[..STRIP_W * STRIP_H]
                        .iter()
                        .map(|&v| plain(f32::from(v)))
                        .collect(),
                };
                let r = Matcher::default().read(&img);
                if r.team.map_or(vec![], |t| t.to_vec()) != want {
                    wrong.push(format!("{name} {:?}", r.slots.map(|s| (s.name, s.score))));
                }
                files += 1;
            }
            assert_eq!(files, expect);
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// 没有头像的乱画面（真实非队伍栏截帧偏移 + 各种噪点纹理）不少于 300 处，误认 0
    #[test]
    fn no_false_positives_on_non_face_crops() {
        let mut checked = 0;
        let mut false_pos = Vec::new();
        // 真实实机中完全没有头像的 none / black 样本（排除 none_0_065550：该帧 1 号位露着半遮挡的真实爱弥斯头像），加多组错位与双布局
        for dir in [
            "_collab/reference/party-live",
            "_collab/reference/party-live-pad",
        ] {
            for f in fs::read_dir(root(dir)).unwrap() {
                let path = f.unwrap().path();
                let name = path.file_stem().unwrap().to_string_lossy().into_owned();
                if (!name.starts_with("none_") && !name.starts_with("black_"))
                    || name == "none_0_065550"
                {
                    continue;
                }
                let mut reader =
                    png::Decoder::new(std::io::BufReader::new(fs::File::open(&path).unwrap()))
                        .read_info()
                        .unwrap();
                let mut buf = vec![0; reader.output_buffer_size().unwrap()];
                reader.next_frame(&mut buf).unwrap();
                let base: Vec<f32> = buf[..STRIP_W * STRIP_H]
                    .iter()
                    .map(|&v| plain(f32::from(v)))
                    .collect();
                for (dx, dy) in [(0i32, 0i32), (17, 23), (-19, 31), (29, -27)] {
                    let mut px = vec![0.0; STRIP_W * STRIP_H];
                    for y in 0..STRIP_H {
                        for x in 0..STRIP_W {
                            let sx = (x as i32 + dx).rem_euclid(STRIP_W as i32) as usize;
                            let sy = (y as i32 + dy).rem_euclid(STRIP_H as i32) as usize;
                            px[y * STRIP_W + x] = base[sy * STRIP_W + sx];
                        }
                    }
                    let img = Gray {
                        w: STRIP_W,
                        h: STRIP_H,
                        px,
                    };
                    for layout in 0..2 {
                        let r = Matcher::default().layout(&img, layout);
                        for s in r.slots {
                            checked += 1;
                            if s.sure() {
                                false_pos.push(format!("{name} ({dx},{dy}) L{layout} {s:?}"));
                            }
                        }
                    }
                }
            }
        }
        // 再补合成纹理（粗噪点、中噪点、竖条纹、斜纹等）
        let mut seed = 42u32;
        let mut dice = |n: i32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((seed >> 8) % n as u32) as i32
        };
        for round in 0..60 {
            let (cw, ch) = match round % 3 {
                0 => (10, 22),
                1 => (25, 55),
                _ => (50, 110),
            };
            let coarse: Vec<f32> = (0..cw * ch).map(|_| dice(256) as f32).collect();
            let back = Gray {
                w: cw,
                h: ch,
                px: coarse,
            };
            let img = Gray {
                w: STRIP_W,
                h: STRIP_H,
                px: resample(
                    &back,
                    0,
                    0,
                    &Taps::new(cw as f32, STRIP_W),
                    &Taps::new(ch as f32, STRIP_H),
                ),
            };
            let r = Matcher::default().layout(&img, round % 2);
            for s in r.slots {
                checked += 1;
                if s.sure() {
                    false_pos.push(format!("noise#{round} {s:?}"));
                }
            }
        }
        assert!(checked >= 300, "只测了 {checked} 处");
        assert!(
            false_pos.is_empty(),
            "乱画面误认 {} / {checked}: {false_pos:#?}",
            false_pos.len()
        );
    }

    /// 每个角色的头像在游戏里放大的倍数不一样（B-005）：全库头像按随机大小贴进乱糟糟的背景
    #[test]
    fn knows_faces_of_any_size() {
        let bytes: &[u8] = include_bytes!("portraits.bin");
        let count = u16::from_le_bytes([bytes[0], bytes[1]]) as usize;
        let mut at = 2;
        let raw: Vec<(&str, &[u8], &[u8])> = (0..count)
            .map(|_| {
                let len = bytes[at] as usize;
                let name = std::str::from_utf8(&bytes[at + 1..at + 1 + len]).unwrap();
                at += 1 + len + 8192;
                (name, &bytes[at - 8192..at - 4096], &bytes[at - 4096..at])
            })
            .collect();
        let mut seed = 7u32;
        let mut dice = |n: i32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((seed >> 8) % n as u32) as i32
        };
        let (mut right, mut wrong, mut all) = (0, Vec::new(), 0);
        for round in 0..100 {
            let coarse: Vec<f32> = (0..15 * 7).map(|_| dice(200) as f32).collect();
            let back = Gray {
                w: 7,
                h: 15,
                px: coarse,
            };
            let mut img = Gray {
                w: STRIP_W,
                h: STRIP_H,
                px: resample(
                    &back,
                    0,
                    0,
                    &Taps::new(7.0, STRIP_W),
                    &Taps::new(15.0, STRIP_H),
                ),
            };
            let mut names = [""; 3];
            for (k, name) in names.iter_mut().enumerate() {
                let (who, gray, flags) = raw[(round * 3 + k) % raw.len()];
                *name = who;
                let size = 68 + 2 * dice(12);
                let t = Taps::new(64.0, size as usize);
                let scale = |v: &mut dyn Iterator<Item = f32>| {
                    let small = Gray {
                        w: 64,
                        h: 64,
                        px: v.collect(),
                    };
                    resample(&small, 0, 0, &t, &t)
                };
                let face = scale(&mut gray.iter().map(|&v| f32::from(v)));
                let solid = scale(&mut flags.iter().map(|&v| f32::from(v & 1)));
                let x0 = BASE[1].0 + 37 - size / 2 + dice(7) - 3;
                let y0 = BASE[1].1 + (SPACING * k as f32) as i32 + 37 - size / 2 + dice(7) - 3;
                for y in 0..size {
                    for x in 0..size {
                        let (i, j) = ((y * size + x) as usize, (y0 + y) * STRIP_W as i32 + x0 + x);
                        let o = &mut img.px[j as usize];
                        *o += (face[i] - *o) * solid[i];
                    }
                }
            }
            let r = Matcher::default().layout(&img, 1);
            for (s, want) in r.slots.iter().zip(names) {
                all += 1;
                if s.sure() && person(s.name) == person(want) {
                    right += 1;
                } else if s.sure() {
                    wrong.push((want, *s));
                }
            }
        }
        eprintln!("knows_faces_of_any_size: {right} / {all}");
        assert!(wrong.is_empty(), "认错了 {wrong:?}");
        assert!(right * 10 >= all * 9, "只认出 {right} / {all}");
    }

    #[test]
    fn recognition_speed_within_budget() {
        let load = |rel: &str| {
            let mut reader =
                png::Decoder::new(std::io::BufReader::new(fs::File::open(root(rel)).unwrap()))
                    .read_info()
                    .unwrap();
            let mut buf = vec![0; reader.output_buffer_size().unwrap()];
            reader.next_frame(&mut buf).unwrap();
            Gray {
                w: STRIP_W,
                h: STRIP_H,
                px: buf[..STRIP_W * STRIP_H]
                    .iter()
                    .map(|&v| plain(f32::from(v)))
                    .collect(),
            }
        };
        let team = load("_collab/reference/party-live-pad/aimisi-linnai-moning_1_065002.png");
        let empty = load("_collab/reference/party-live/none_0_093.png");
        // 先预热头像库
        let _ = library();

        let mut firsts = Vec::new();
        let mut nones = Vec::new();
        let mut stills = Vec::new();
        for _ in 0..5 {
            let mut m = Matcher::default();
            let t0 = std::time::Instant::now();
            let r = m.read(&team);
            firsts.push(t0.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(r.team, Some(["aimisi", "linnai", "moning"]));

            let t1 = std::time::Instant::now();
            let r2 = m.read(&team);
            stills.push(t1.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(r2.team, Some(["aimisi", "linnai", "moning"]));

            let mut m2 = Matcher::default();
            let t2 = std::time::Instant::now();
            let r3 = m2.read(&empty);
            nones.push(t2.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(r3.team, None);
        }
        firsts.sort_by(f64::total_cmp);
        nones.sort_by(f64::total_cmp);
        stills.sort_by(f64::total_cmp);
        let (first_ms, none_ms, still_ms) = (firsts[2], nones[2], stills[2]);
        eprintln!(
            "speed median: first={first_ms:.2}ms (all={firsts:.2?}, <=45), none={none_ms:.2}ms (all={nones:.2?}, <=60), still={still_ms:.2}ms (all={stills:.2?}, <=2)"
        );
        #[cfg(not(debug_assertions))]
        {
            assert!(first_ms <= 45.0, "首次认准超时: {first_ms:.2}ms");
            assert!(none_ms <= 60.0, "没有队伍栏超时: {none_ms:.2}ms");
            assert!(still_ms <= 2.0, "原位复核超时: {still_ms:.2}ms");
        }
    }

    #[test]
    fn library_covers_every_portrait() {
        let have: Vec<&str> = library().iter().map(|f| f.name).collect();
        let mut files = 0;
        for dir in ["src/assets/av", "tools/portraits"] {
            for f in fs::read_dir(root(dir)).unwrap() {
                let name = f.unwrap().path();
                let name = name.file_stem().unwrap().to_string_lossy().into_owned();
                // 合照拆出女漂泊者和留着感应空位的旧半脸，真正的男漂泊者在 tools/portraits/
                let want = if name == "rover" { "rover_f" } else { &name };
                assert!(have.contains(&want), "缺 {want}，重跑 tools/portraits.py");
                files += 1;
            }
        }
        assert_eq!(have.len(), files + 1);
        assert!(have.contains(&"rover_m") && have.contains(&"rover_old"));
        // 时装头像必须挂在已有的人名下，拼错了会凭空多出一个人
        for skin in have.iter().filter(|n| n.contains('@')) {
            assert!(have.contains(&skin.split('@').next().unwrap()), "{skin}");
        }
    }

    /// 加载一张实机 200x440 PNG 为 PQ 灰度图和 sRGB（plain）图
    fn load_live_pair(path: &Path) -> (Gray, Gray) {
        let mut reader = png::Decoder::new(std::io::BufReader::new(fs::File::open(path).unwrap()))
            .read_info()
            .unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (STRIP_W as u32, STRIP_H as u32));
        let pq = Gray {
            w: STRIP_W,
            h: STRIP_H,
            px: buf[..STRIP_W * STRIP_H]
                .iter()
                .map(|&v| f32::from(v))
                .collect(),
        };
        let srgb = Gray {
            w: STRIP_W,
            h: STRIP_H,
            px: pq.px.iter().map(|&v| plain(v)).collect(),
        };
        (pq, srgb)
    }

    /// 加载 party-pad.png / party-pad-hdr.png 为 (raw, srgb)
    fn load_pad_pair(name: &str) -> (Gray, Gray) {
        let file = fs::File::open(root("_collab/reference").join(name)).unwrap();
        let mut reader = png::Decoder::new(std::io::BufReader::new(file))
            .read_info()
            .unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        let ch = info.color_type.samples();
        let hdr = name != "party-pad.png";
        let mut raw = vec![0.0f32; STRIP_W * STRIP_H];
        let mut srgb = vec![0.0f32; STRIP_W * STRIP_H];
        let sample = |x: i32, y: i32| {
            let sx = x.clamp(0, info.width as i32 - 1) as usize;
            let sy = (y - 20).clamp(0, info.height as i32 - 1) as usize;
            let p = &buf[(sy * info.width as usize + sx) * ch..];
            0.299 * f32::from(p[0]) + 0.587 * f32::from(p[1]) + 0.114 * f32::from(p[2])
        };
        for y in 0..STRIP_H {
            for x in 0..STRIP_W {
                let g = sample(x as i32, y as i32);
                raw[y * STRIP_W + x] = g;
                srgb[y * STRIP_W + x] = if hdr { plain(g) } else { g };
            }
        }
        (
            Gray {
                w: STRIP_W,
                h: STRIP_H,
                px: raw,
            },
            Gray {
                w: STRIP_W,
                h: STRIP_H,
                px: srgb,
            },
        )
    }

    /// 36 张参考图的在场号位与文件名一致，文件名是 0 的不出结果
    #[test]
    fn knows_on_field_in_all_36_reference_shots() {
        let mut wrong = Vec::new();
        let mut total = 0;
        for dir in [
            "_collab/reference/party-live",
            "_collab/reference/party-live-pad",
        ] {
            for f in fs::read_dir(root(dir)).unwrap() {
                let path = f.unwrap().path();
                let name = path.file_stem().unwrap().to_string_lossy().into_owned();
                let parts: Vec<&str> = name.split('_').collect();
                let want_slot: Option<u8> = match parts[1].parse::<u8>().unwrap() {
                    0 => None,
                    n => Some(n),
                };
                let (pq, srgb) = load_live_pair(&path);
                let mut m = Matcher::default();
                let r = m.read(&srgb);
                let got = if r.team.is_some() {
                    m.field(&srgb, &pq).1
                } else {
                    None
                };
                if got != want_slot {
                    wrong.push(format!("{name}: got {got:?}, want {want_slot:?}"));
                }
                total += 1;
            }
        }
        for name in ["party-pad.png", "party-pad-hdr.png"] {
            let (pq, srgb) = load_pad_pair(name);
            let mut m = Matcher::default();
            let r = m.read(&srgb);
            assert!(r.team.is_some(), "{name} 应认出队伍");
            let got = m.field(&srgb, &pq).1;
            if got != Some(1) {
                wrong.push(format!("{name}: got {got:?}, want Some(1)"));
            }
            total += 1;
        }
        assert_eq!(total, 36);
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// 角色的属性要和 src/axes.js 的角色表一致；头像库里除漂泊者外人人都查得到
    #[test]
    fn everyone_has_the_same_element_as_in_the_roster() {
        let js = include_str!("../../src/axes.js");
        let ids = ["fusion", "glacio", "electro", "aero", "spectro", "havoc"];
        let mut total = 0;
        for (e, id) in ids.iter().enumerate() {
            let head = format!("\n  {id}: \"");
            let list = js.split(&head).nth(1).unwrap().split('"').next().unwrap();
            let mut want: Vec<String> = list
                .split('|')
                .filter(|c| !c.starts_with("漂泊者"))
                .map(|c| {
                    let is_pinyin = |p: &&str| p.bytes().all(|b| b.is_ascii_lowercase());
                    c.split(' ').skip(2).filter(is_pinyin).collect()
                })
                .collect();
            let mut got: Vec<String> = ELEMENTS[e].iter().map(|s| s.to_string()).collect();
            want.sort();
            got.sort();
            assert_eq!(got, want, "{id}");
            total += got.len();
        }
        let known = library().iter().filter(|f| person(f.name) != "rover");
        let faces = known.clone().filter(|f| !f.name.contains('@'));
        assert_eq!(faces.count(), total);
        for f in known {
            assert_eq!(elements_of(f.name).len(), 1, "{}", f.name);
        }
    }

    /// 气动没有别的实机样本：老板 2026-12-23 手柄录像里截的卡提希娅、夏空、漂泊者（B-048）
    #[test]
    fn knows_on_field_with_real_aero_icons() {
        let mut total = 0;
        for f in fs::read_dir(root("_collab/reference/party-aero")).unwrap() {
            let (pq, srgb) = load_live_pair(&f.unwrap().path());
            let mut m = Matcher::default();
            let r = m.read(&srgb);
            assert_eq!(r.team, Some(["katixiya", "xiakong", "rover"]));
            let (_, who, scores) = m.field(&srgb, &pq);
            assert_eq!(who, Some(1), "{scores:?}");
            assert!(scores[1] >= 0.8 && scores[0] < 0.45, "{scores:?}");
            total += 1;
        }
        assert_eq!(total, 3);
    }

    /// B-052：亮光从圆标背后透出来，圆标糊掉，深塔录像里截的两张都是 1 号在场
    #[test]
    fn knows_on_field_with_bright_light_behind_icons() {
        let mut total = 0;
        for f in fs::read_dir(root("_collab/reference/party-bright")).unwrap() {
            let path = f.unwrap().path();
            let (pq, srgb) = load_live_pair(&path);
            let mut m = Matcher::default();
            let r = m.read(&srgb);
            assert_eq!(r.team, Some(["katixiya", "xiakong", "rover"]), "{path:?}");
            let (_, who, scores) = m.field(&srgb, &pq);
            assert_eq!(who, Some(1), "{path:?} {scores:?}");
            total += 1;
        }
        assert_eq!(total, 2);
    }

    /// B-054、B-055：菲比、男漂泊者的头像用错过图，时装有单独的头像。
    /// 没有实机图，样本由 _collab/reference/party-synth.py 用游戏资源里的头像拼成；三个号位轮流在场，队伍和在场的人都要认对
    #[test]
    fn knows_feibi_male_rover_and_every_outfit() {
        let (mut wrong, mut total) = (Vec::new(), 0);
        for f in fs::read_dir(root("_collab/reference/party-synth")).unwrap() {
            let path = f.unwrap().path();
            let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
            let parts: Vec<&str> = stem.split('_').collect();
            let want: Vec<&str> = parts[0].split('-').collect();
            let on: u8 = parts[1].parse().unwrap();
            let (pq, srgb) = load_live_pair(&path);
            let mut m = Matcher::default();
            let r = m.read(&srgb);
            let who = m.field(&srgb, &pq).1;
            if r.team.map(|t| t.to_vec()) != Some(want) || who != Some(on) {
                let faces = r.slots.map(|s| (s.name, s.score, s.second_score));
                wrong.push(format!("{stem}: 在场 {who:?} {faces:?}"));
            }
            total += 1;
        }
        assert_eq!(total, 15);
        assert!(wrong.is_empty(), "{} / {total} {wrong:#?}", wrong.len());
    }

    /// B-057：男漂泊者（原皮与星火永明）放在实机偏移位置 (dx=+6, dy=-2, sz=80) 时，
    /// 旧代码粗筛落在 sz=70、细比爬山卡在 0.55-0.58，被一刀切的 0.60 门槛全部判失；
    /// 修后整脸模板用 0.45 门槛且半高区间补试其余尺寸，直接爬回 0.85+ 并全过
    #[test]
    fn knows_male_rover_at_real_game_offset_and_size() {
        // 核对门槛区分：仅半脸合照裁片用 0.60，整脸头像沿用 0.45
        assert_eq!(pass("rover_f"), ROVER_PASS);
        assert_eq!(pass("rover_old"), ROVER_PASS);
        assert_eq!(pass("rover_m"), PASS);
        assert_eq!(pass("rover_m@skin"), PASS);
        assert_eq!(pass("rover_f@skin"), PASS);

        let bytes: &[u8] = include_bytes!("portraits.bin");
        let count = u16::from_le_bytes([bytes[0], bytes[1]]) as usize;
        let mut at = 2;
        let mut raw_faces: HashMap<&str, (&[u8], &[u8])> = HashMap::new();
        for _ in 0..count {
            let len = bytes[at] as usize;
            let name = std::str::from_utf8(&bytes[at + 1..at + 1 + len]).unwrap();
            at += 1 + len + 8192;
            raw_faces.insert(name, (&bytes[at - 8192..at - 4096], &bytes[at - 4096..at]));
        }
        let paste = |img: &mut Gray, who: &str, bx: i32, by: i32, sz: i32, dx: i32, dy: i32| {
            let &(gray, flags) = raw_faces.get(who).expect("缺漂泊者模板");
            let t = Taps::new(64.0, sz as usize);
            let scale = |v: Vec<f32>| {
                let small = Gray {
                    w: 64,
                    h: 64,
                    px: v,
                };
                resample(&small, 0, 0, &t, &t)
            };
            let face = scale(gray.iter().map(|&v| f32::from(v)).collect());
            let solid = scale(flags.iter().map(|&v| f32::from(v & 1)).collect());
            let x0 = bx + 37 + dx - sz / 2;
            let y0 = by + 37 + dy - sz / 2;
            for y in 0..sz {
                for x in 0..sz {
                    let (i, j) = ((y * sz + x) as usize, (y0 + y) * STRIP_W as i32 + x0 + x);
                    let o = &mut img.px[j as usize];
                    *o += (face[i] - *o) * solid[i];
                }
            }
        };
        let bgs = [
            ("_collab/reference/party-live/none_0_093.png", 1usize),
            ("_collab/reference/party-live-pad/none_0_064349.png", 0usize),
            (
                "_collab/reference/party-bright/katixiya-xiakong-rover_1_154_pad.png",
                0usize,
            ),
        ];
        let mut wrong = Vec::new();
        for who in ["rover_m", "rover_m@skin", "rover_f@skin"] {
            for (bg_rel, layout) in bgs {
                let (_, base_img) = load_live_pair(&root(bg_rel));
                for &(sz, dx, dy) in &[(80i32, 6i32, -2i32), (84, 6, 1), (78, 6, -3)] {
                    let mut img = Gray {
                        w: base_img.w,
                        h: base_img.h,
                        px: base_img.px.clone(),
                    };
                    let (bx, by) = BASE[layout];
                    paste(&mut img, who, bx, by, sz, dx, dy);
                    let mut m = Matcher::default();
                    let (slot, _) = m.slot(&img, BASE[layout], &SIZES, NEAR);
                    if !slot.sure() || person(slot.name) != "rover" || slot.score < 0.80 {
                        wrong.push(format!(
                            "{who} @ {bg_rel} sz={sz} ({dx},{dy}): got {} {:.3} vs {} {:.3}",
                            slot.name, slot.score, slot.second, slot.second_score
                        ));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{} 处失败: {wrong:#?}", wrong.len());

        // 整队闭环：在实机卡夏队 3 号位贴上偏移男漂泊者，Matcher::read() 与二次 still() 复核均须认出整队
        let (_, mut team_img) = load_live_pair(&root(
            "_collab/reference/party-aero/katixiya-xiakong-rover_1_010_pad.png",
        ));
        let (bx, by) = (BASE[0].0, BASE[0].1 + (SPACING * 2.0) as i32);
        paste(&mut team_img, "rover_m@skin", bx, by, 80, 6, -2);
        let mut m = Matcher::default();
        let r1 = m.read(&team_img);
        assert_eq!(r1.team, Some(["katixiya", "xiakong", "rover"]));
        let r2 = m.read(&team_img);
        assert_eq!(r2.team, Some(["katixiya", "xiakong", "rover"]));
    }
    /// B-048：游戏里六种属性的圆标大小各不相同，按一种大小做模板时湮灭会认不出，
    /// 卡夏千只有千咲在场时认得准，永远等不到“换人了”。
    /// 把各种属性的圆标按 17 到 24.5 像素画到实机图的圆标位上，三个号位轮流在场都要认对
    #[test]
    fn on_field_works_for_every_element_at_every_icon_size() {
        let (bg, _) = load_live_pair(&root("_collab/reference/party-live-pad/none_0_064349.png"));
        let alpha = |el: &str| -> Vec<f32> {
            let path = root("src/assets").join(format!("el-{el}.png"));
            let mut d = png::Decoder::new(std::io::BufReader::new(fs::File::open(path).unwrap()));
            d.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA);
            let mut r = d.read_info().unwrap();
            let mut buf = vec![0; r.output_buffer_size().unwrap()];
            let info = r.next_frame(&mut buf).unwrap();
            assert_eq!((info.width, info.height), (90, 90));
            let ch = info.color_type.samples();
            (0..90 * 90)
                .map(|i| f32::from(buf[i * ch + ch - 1]) / 255.0)
                .collect()
        };
        let art = ["fusion", "glacio", "electro", "aero", "spectro", "havoc"].map(alpha);
        // 深色圆底上画亮图案；每个点取素材里对应一小块的平均
        let paint = |img: &mut Gray, slot: usize, el: usize, width: f32| {
            let (cx, cy) = (107, 105 + (SPACING * slot as f32).round() as i32);
            let k = 90.0 / width;
            for dy in -11..=11i32 {
                for dx in -11..=11i32 {
                    if dx * dx + dy * dy > 121 {
                        continue;
                    }
                    let mut a = 0.0;
                    for s in 0..64 {
                        let (ox, oy) = ((s % 8) as f32 / 8.0 - 0.44, (s / 8) as f32 / 8.0 - 0.44);
                        let (x, y) = (45.0 + (dx as f32 + ox) * k, 45.0 + (dy as f32 + oy) * k);
                        if (0.0..90.0).contains(&x) && (0.0..90.0).contains(&y) {
                            a += art[el][y as usize * 90 + x as usize] / 64.0;
                        }
                    }
                    let at = (cy + dy) as usize * STRIP_W + (cx + dx) as usize;
                    img.px[at] = 40.0 + 110.0 * a;
                }
            }
        };
        let teams: [Team; 4] = [
            ["xiakong", "qianxiao", "katixiya"],
            ["qianxiao", "daniya", "aimisi"],
            ["suisui", "qianxiao", "xuanling"],
            ["lili", "suoming", "xin"],
        ];
        let mut wrong = Vec::new();
        for names in teams {
            for step in 0..=15 {
                let width = 17.0 + step as f32 * 0.5;
                for on in 0..3 {
                    let mut img = Gray {
                        w: bg.w,
                        h: bg.h,
                        px: bg.px.clone(),
                    };
                    for slot in (0..3).filter(|&s| s != on) {
                        paint(&mut img, slot, elements_of(names[slot]).start, width);
                    }
                    let (who, scores) = on_field_raw(&img, 0, (0, 0), names);
                    if who != Some(on as u8 + 1) {
                        wrong.push(format!("{names:?} 宽 {width} 在场 {}: {scores:?}", on + 1));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{} 处 {wrong:#?}", wrong.len());
    }

    /// 设置面板盖住队伍栏时（none_0_065550），加上“看脸”这道门不出结果；去掉这道门会误报
    #[test]
    fn face_gate_blocks_settings_panel_false_positive() {
        let (_pq0, srgb0) = load_live_pair(&root(
            "_collab/reference/party-live-pad/aimisi-linnai-moning_1_065002.png",
        ));
        let mut m = Matcher::default();
        let r = m.read(&srgb0);
        assert_eq!(r.team, Some(["aimisi", "linnai", "moning"]));
        assert_eq!(r.layout, 0);

        let (pq_set, srgb_set) =
            load_live_pair(&root("_collab/reference/party-live-pad/none_0_065550.png"));
        // 去掉看脸这道门：设置面板上的“100%”会被当成圆标而误报
        let (raw_who, raw_scores) = on_field_raw(&pq_set, 0, (0, 0), [""; 3]);
        assert!(
            raw_who.is_some(),
            "去掉看脸门时 none_0_065550 必须误报，否则无法证明门有效: {raw_scores:?}"
        );
        // 加上看脸这道门：不出结果
        let (faces, gated_who, _) = m.field(&srgb_set, &pq_set);
        assert!(faces < 2, "设置面板下不应有 2 张以上脸过关，实际 {faces}");
        assert_eq!(gated_who, None, "看脸门应拦住设置面板误报");
    }

    /// 把 party-live-pad/ 的三人图前两格整体下移半格（+66px）拼成手柄双人图（没有实机样本，仅单测用）
    fn synth_pad_duo(shot: &str) -> (Gray, Gray) {
        let (pq_src, _) = load_live_pair(&root("_collab/reference/party-live-pad").join(shot));
        let (pq_bg, _) =
            load_live_pair(&root("_collab/reference/party-live-pad/none_0_064349.png"));
        let dy = (SPACING * PAD_DUO_POS[0]).round() as usize;
        let mut pq_px = pq_bg.px;
        for y in 0..270usize {
            let ty = y + dy;
            if ty < STRIP_H {
                pq_px[ty * STRIP_W..(ty + 1) * STRIP_W]
                    .copy_from_slice(&pq_src.px[y * STRIP_W..(y + 1) * STRIP_W]);
            }
        }
        let srgb = Gray {
            w: STRIP_W,
            h: STRIP_H,
            px: pq_px.iter().map(|&v| plain(v)).collect(),
        };
        (
            Gray {
                w: STRIP_W,
                h: STRIP_H,
                px: pq_px,
            },
            srgb,
        )
    }

    /// 任务单 5.1：party-few/ 全部 33 张实机图人对、人数对、在场对（含 7 张带计时小标的试玩三人队）
    #[test]
    fn party_few_all_33_samples_match() {
        let mut wrong = Vec::new();
        let mut total = 0;
        let mut trial_three = 0;
        for f in fs::read_dir(root("_collab/reference/party-few")).unwrap() {
            let path = f.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("png") {
                continue;
            }
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            let parts: Vec<&str> = name.split('_').collect();
            let want: Vec<&str> = parts[0].split('-').collect();
            let want_on: u8 = parts[1].parse().unwrap();
            let want_layout: usize = if parts[3] == "pad" { 0 } else { 1 };
            let (pq, srgb) = load_live_pair(&path);
            let mut m = Matcher::default();
            let r = m.read(&srgb);
            if want.len() == 3 {
                trial_three += 1;
                let got: Vec<&str> = r.team.map_or(vec![], |t| t.to_vec());
                let on = m.field(&srgb, &pq).1;
                if got != want || r.layout != want_layout || on != Some(want_on) {
                    wrong.push(format!(
                        "{name}: team={got:?} layout={} on={on:?}",
                        r.layout
                    ));
                }
            } else {
                let Some(cand) = r.few_cand() else {
                    wrong.push(format!(
                        "{name}: few_cand=None layout={} slots={:?}",
                        r.layout,
                        r.slots.map(|s| (s.name, s.score, s.sure()))
                    ));
                    total += 1;
                    continue;
                };
                if cand.squad.as_slice() != want.as_slice() || cand.layout != want_layout {
                    wrong.push(format!(
                        "{name}: got {:?} layout={}, want {want:?} layout={want_layout}",
                        cand.squad.as_slice(),
                        cand.layout
                    ));
                }
                m.accept_anchor(&r, cand.squad);
                let (faces, on, scores) = m.field(&srgb, &pq);
                if want.len() == 2 {
                    if faces != 2 || on != Some(want_on) {
                        wrong.push(format!(
                            "{name}: duo faces={faces} on={on:?} scores={scores:?}, want {want_on}"
                        ));
                    }
                } else if faces != 1 || on.is_some() {
                    wrong.push(format!("{name}: solo faces={faces} on={on:?}"));
                }
            }
            total += 1;
        }
        assert_eq!(total, 33);
        assert_eq!(trial_three, 7);
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// 任务单 5.3：手柄双人（半格拼图）可认出两位不同人、正确判断 1/2 号在场，且常规空画面隔一次才查半格
    #[test]
    fn pad_duo_synthetic_recognition_field_and_half_cadence() {
        let (pq1, srgb1) = synth_pad_duo("aimisi-linnai-moning_1_065002.png");
        let (pq2, srgb2) = synth_pad_duo("aimisi-linnai-moning_2_064916.png");

        let mut m = Matcher::default();
        let r1 = m.read(&srgb1);
        assert!(r1.team.is_none());
        let duo1 = r1.pad_duo.expect("手柄双人半格拼图第 1 次应搜索并认出两位");
        assert_eq!(
            [person(duo1[0].name), person(duo1[1].name)],
            ["aimisi", "linnai"]
        );
        assert_eq!(r1.layout, 0);
        // 4.2.1 隔一次才做半格搜索：命中后下一次也必须跳过并标 half_skipped，再下一次恢复搜索并命中
        assert!(!r1.half_skipped);
        let r2 = m.read(&srgb1);
        assert!(
            r2.pad_duo.is_none() && r2.half_skipped,
            "手柄双人命中后下一次应隔次跳过半格搜索"
        );
        let r3 = m.read(&srgb1);
        assert!(
            r3.pad_duo.is_some() && !r3.half_skipped,
            "跳过一次后第 3 次应恢复半格搜索并命中"
        );
        let r4 = m.read(&srgb1);
        assert!(
            r4.pad_duo.is_none() && r4.half_skipped,
            "第 4 次应再次跳过半格搜索"
        );
        let r5 = m.read(&srgb1);
        assert!(
            r5.pad_duo.is_some() && !r5.half_skipped,
            "第 5 次应再次搜索并命中"
        );

        let squad = Squad::duo("aimisi", "linnai");
        m.accept_anchor(&r5, squad);
        let (f1, on1, s1) = m.field(&srgb1, &pq1);
        assert_eq!((f1, on1), (2, Some(1)), "手柄双人 1 号在场判错: {s1:?}");
        let (f2, on2, s2) = m.field(&srgb2, &pq2);
        assert_eq!((f2, on2), (2, Some(2)), "手柄双人 2 号在场判错: {s2:?}");

        // 隔一次才查半格：空画面真实未命中与主动跳过可明确区分
        let (_pq_e, srgb_e) = load_live_pair(&root("_collab/reference/party-live/none_0_093.png"));
        let mut m_cad = Matcher::default();
        let re1 = m_cad.read(&srgb_e); // 第 1 次空画面查半格真实未命中 -> 下次跳过
        assert!(re1.pad_duo.is_none() && !re1.half_skipped);
        let re2 = m_cad.read(&srgb1);
        assert!(
            re2.pad_duo.is_none() && re2.half_skipped,
            "空画面后紧接着的下一次应跳过半格搜索"
        );
        let re3 = m_cad.read(&srgb1);
        assert!(
            re3.pad_duo.is_some() && !re3.half_skipped,
            "跳过一次后下一次应恢复半格搜索"
        );
        let re4 = m_cad.read(&srgb1);
        assert!(
            re4.pad_duo.is_none() && re4.half_skipped,
            "命中后紧接着的下一次仍应跳过半格搜索"
        );

        // 禁止换队场景：已确认单人原位，连续送 5 次手柄双人拼图，只应搜索 3 次（第 1、3、5 次）
        let (_pq_solo, srgb_solo) =
            load_live_pair(&root("_collab/reference/party-few/xin_1_29_key.png"));
        let mut m_blk = Matcher::default();
        let rs = m_blk.read(&srgb_solo);
        m_blk.accept_anchor(&rs, rs.few_cand().unwrap().squad);
        let seq: Vec<(bool, bool)> = (0..5)
            .map(|_| {
                let r = m_blk.read(&srgb1);
                (r.pad_duo.is_some(), r.half_skipped)
            })
            .collect();
        assert_eq!(
            seq,
            vec![
                (true, false),
                (false, true),
                (true, false),
                (false, true),
                (true, false),
            ],
            "禁止换队时连续 5 次手柄双人拼图仍须严格隔次搜索"
        );
    }

    /// 任务单 4.2.5 & 4.3：单人/双人每 5 次原位比对做一次完整识别，同队手柄键鼠切换原位跟着换
    #[test]
    fn few_still_runs_five_times_then_full_and_follows_layout_switch() {
        let (_pq_pad, srgb_pad) =
            load_live_pair(&root("_collab/reference/party-few/xin_1_00_pad.png"));
        let (_pq_key, srgb_key) =
            load_live_pair(&root("_collab/reference/party-few/xin_1_29_key.png"));
        let (_pq_key2, srgb_key2) =
            load_live_pair(&root("_collab/reference/party-few/xin_1_35_key.png"));
        let fresh_key2 = Matcher::default().read(&srgb_key2);

        // R-M4E-1 BLOCKER 3：用 xin_1_29_key 确认并原位比对 5 次后，第 6 次换 xin_1_35_key 必须真做完整识别（含已占格第二名与位置更新）
        let mut mk = Matcher::default();
        let rk0 = mk.read(&srgb_key);
        let ck0 = rk0.few_cand().expect("键鼠单人应匹配");
        mk.accept_anchor(&rk0, ck0.squad);
        for i in 1..=5 {
            let r = mk.read(&srgb_key);
            assert_eq!(r.held_few, Some(Squad::solo("xin")), "第 {i} 次应走原位");
        }
        let rk6 = mk.read(&srgb_key2);
        assert_eq!(rk6.held_few, None, "满 5 次原位后第 6 次应做完整识别");
        assert!(
            (rk6.slots[0].second_score - fresh_key2.slots[0].second_score).abs() < 1e-6
                && rk6.slots[0].second == fresh_key2.slots[0].second
                && rk6.slots[0].at == fresh_key2.slots[0].at,
            "第 6 次已占格须真正重新完整比对：实际 second={} {:.8} at={:?}，完整识别 second={} {:.8} at={:?}",
            rk6.slots[0].second,
            rk6.slots[0].second_score,
            rk6.slots[0].at,
            fresh_key2.slots[0].second,
            fresh_key2.slots[0].second_score,
            fresh_key2.slots[0].at
        );
        // 第 7 次自动回到省事原位路
        assert_eq!(mk.read(&srgb_key2).held_few, Some(Squad::solo("xin")));

        let mut m = Matcher::default();
        let r0 = m.read(&srgb_pad);
        let cand = r0.few_cand().expect("手柄单人应匹配");
        assert_eq!(cand.squad, Squad::solo("xin"));
        assert_eq!(cand.layout, 0);
        m.accept_anchor(&r0, cand.squad);

        // 连续 5 次走原位比对（held_few 有值），第 6 次做完整识别（held_few 为 None，再自动续上原位）
        for i in 1..=5 {
            let r = m.read(&srgb_pad);
            assert_eq!(r.held_few, Some(Squad::solo("xin")), "第 {i} 次应走原位");
        }
        let r6 = m.read(&srgb_pad);
        assert_eq!(r6.held_few, None, "满 5 次原位后第 6 次应做完整识别");
        assert_eq!(r6.few_cand().map(|c| c.squad), Some(Squad::solo("xin")));
        // 第 7 次又回到省事路
        assert_eq!(m.read(&srgb_pad).held_few, Some(Squad::solo("xin")));

        // 同队从手柄切到键鼠：原位对不上立刻完整识别，并自动把原位换到键鼠
        let r_sw = m.read(&srgb_key);
        assert_eq!(r_sw.layout, 1);
        assert_eq!(r_sw.few_cand().map(|c| c.squad), Some(Squad::solo("xin")));
        // 下一次在键鼠图上已走省事原位路
        let r_after = m.read(&srgb_key);
        assert_eq!(r_after.held_few, Some(Squad::solo("xin")));
        assert_eq!(r_after.layout, 1);

        // 双人队满 5 次原位比对后，第 6 次若第 3 人入队（变成三人队），立刻识别出三人队
        let (_pq_duo, srgb_duo) =
            load_live_pair(&root("_collab/reference/party-few/xin-rover_1_13_key.png"));
        let (_pq_trio, srgb_trio) = load_live_pair(&root(
            "_collab/reference/party-live/xin-rover-suisui_1_000.png",
        ));
        let mut m2 = Matcher::default();
        let rd = m2.read(&srgb_duo);
        m2.accept_anchor(&rd, rd.few_cand().unwrap().squad);
        for _ in 0..5 {
            assert_eq!(
                m2.read(&srgb_duo).held_few,
                Some(Squad::duo("xin", "rover"))
            );
        }
        let r_join = m2.read(&srgb_trio);
        assert_eq!(
            r_join.team,
            Some(["xin", "rover", "suisui"]),
            "满 5 次原位后第 3 人入队应立刻发现三人队"
        );
    }

    /// 任务单 5.7：单人、双人原位比对耗时不超过三人；记录带半格位置的完整识别均值与最大值
    #[test]
    fn few_still_speed_and_half_full_read_latency() {
        let (_pq3, srgb3) = load_live_pair(&root(
            "_collab/reference/party-live-pad/aimisi-linnai-moning_1_065002.png",
        ));
        let (_pq2, srgb2) =
            load_live_pair(&root("_collab/reference/party-few/xin-rover_1_13_key.png"));
        let (_pq1, srgb1) = load_live_pair(&root("_collab/reference/party-few/xin_1_29_key.png"));
        let (_pq_e, srgb_e) = load_live_pair(&root("_collab/reference/party-live/none_0_093.png"));
        let _ = library();

        let mut m3 = Matcher::default();
        assert!(m3.read(&srgb3).team.is_some());
        let mut m2 = Matcher::default();
        let r2 = m2.read(&srgb2);
        m2.accept_anchor(&r2, r2.few_cand().unwrap().squad);
        let mut m1 = Matcher::default();
        let r1 = m1.read(&srgb1);
        m1.accept_anchor(&r1, r1.few_cand().unwrap().squad);

        // 预热
        let _ = m3.still(&srgb3);
        let _ = m2.still_few(&srgb2);
        let _ = m1.still_few(&srgb1);

        // 同一循环内交错测三人/双人/单人，避免并行 cargo test 突发抢核只打中其中一组
        let rounds = 21;
        let (mut r3, mut r2, mut r1) = (
            Vec::with_capacity(rounds),
            Vec::with_capacity(rounds),
            Vec::with_capacity(rounds),
        );
        for _ in 0..rounds {
            let t0 = std::time::Instant::now();
            assert!(m3.still(&srgb3).is_some());
            r3.push(t0.elapsed().as_secs_f64() * 1000.0);

            m2.few_hits = 0;
            let t0 = std::time::Instant::now();
            assert!(m2.still_few(&srgb2).is_some());
            r2.push(t0.elapsed().as_secs_f64() * 1000.0);

            m1.few_hits = 0;
            let t0 = std::time::Instant::now();
            assert!(m1.still_few(&srgb1).is_some());
            r1.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        let median = |raw: &[f64]| {
            let mut v = raw.to_vec();
            v.sort_by(f64::total_cmp);
            v[v.len() / 2]
        };
        let (t3, t2, t1) = (median(&r3), median(&r2), median(&r1));

        let mut half_times = Vec::with_capacity(5);
        for _ in 0..5 {
            let mut m = Matcher::default();
            let t0 = std::time::Instant::now();
            let r = m.read(&srgb_e);
            half_times.push(t0.elapsed().as_secs_f64() * 1000.0);
            assert!(r.team.is_none() && r.pad_duo.is_none() && !r.half_skipped);
        }
        let half_mean = half_times.iter().sum::<f64>() / half_times.len() as f64;
        let half_max = half_times.iter().copied().fold(0.0f64, f64::max);
        eprintln!(
            "few_speed median: still3={t3:.3}ms, still2={t2:.3}ms, still1={t1:.3}ms; half_full(empty): mean={half_mean:.2}ms max={half_max:.2}ms (all={half_times:.2?})\n  raw still3={r3:.3?}\n  raw still2={r2:.3?}\n  raw still1={r1:.3?}"
        );
        // 严格按任务单第 5.7 节原线比较：单人、双人原位中位耗时均不得高于三人
        assert!(t2 <= t3, "双人原位比对({t2:.3}ms)慢于三人({t3:.3}ms)");
        assert!(t1 <= t3, "单人原位比对({t1:.3}ms)慢于三人({t3:.3}ms)");
    }
}
