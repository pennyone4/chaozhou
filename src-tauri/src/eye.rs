//! 认队用的眼睛：独立线程，只看鸣潮画面里队伍栏那一小块。画面只在内存里算，不上传。
//! 只向已连接的插件要画面。
//! 开关关着或游戏不在前面时，既不截也不要。

use crate::{
    face::{person, resample, Gray, Matcher, Reading, Squad, Taps, STRIP_H, STRIP_W},
    game::{self, Area},
    plug::{Crop, Plug, BGRA8, HALF, HDR10, RGB10},
    Env, Front,
};
use serde::Serialize;
use std::{
    path::PathBuf,
    sync::{
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
};

/// 多久取一帧（普通认队 / 开着切人跟轴且认出过整队）
const TICK: Duration = Duration::from_millis(250);
const FAST_TICK: Duration = Duration::from_millis(100);
/// 插件模式等图时的轮询步长与超时重问间隔（略大于 plug::PATIENCE 的 1 秒）
const POLL_STEP: Duration = Duration::from_millis(10);
const ASK_TIMEOUT: Duration = Duration::from_millis(1020);
/// 多久认一次：有人还没认准、一个都看不到、已经认准只是复查
const SOON: Duration = Duration::from_millis(500);
const IDLE: Duration = Duration::from_secs(1);
const LATER: Duration = Duration::from_secs(2);
/// 放宽搜索的间隔
const RETRY: Duration = Duration::from_secs(5);
/// 有人认准、有人认不准，这样持续多久才说出去
const DOUBT: Duration = Duration::from_secs(3);
/// 正在凑单人、双人证据时，“有人没认出”推迟到最多这么久再报
const FEW_DOUBT: Duration = Duration::from_secs(10);
/// 认出过整队之后，队伍栏整个消失连续满这么久，再有人认不准或换别的单人/双人才报
const GONE: Duration = Duration::from_secs(6);
/// 单人、双人（非手柄双人）：连续时长、空位分数变化次数、变化门槛、断开重来时长
const FEW_HOLD: Duration = Duration::from_secs(4);
const FEW_MOVES: u32 = 3;
const FEW_SHIFT: f64 = 0.02;
const FEW_BREAK: Duration = Duration::from_millis(2500);
/// 消失与重开判定阈值（照 _collab/reference/gap-rule.py）
const DARK: f32 = 20.0;
const BLACKS: u32 = 2;
const MOVE: f32 = 4.0;
const PART: f32 = 0.01;
const HOLD: f32 = 1.0;
const HOLD1: f32 = 1.5;
const STALL: f32 = 0.3;
const FLAT: f32 = 20.0;
const LONG: f32 = 7.0;
/// 有的副本加载图一直在动（终焉矩阵，B-045）：变动的格子不到 15% 算“缓动”，要比定住更久才作数；
/// 只黑 1 拍时再久一点。加载图很暗，明暗差 10 以上就不算整屏一个颜色
const DRIFT_PART: f32 = 0.15;
const DRIFT_FLAT: f32 = 10.0;
const DRIFT: f32 = 1.5;
const DRIFT1: f32 = 1.8;
/// 一拍黑都没看到时，回来后这么久以内看清是换了人，才当成重开（B-053）
const SWAP_WAIT: Duration = Duration::from_secs(1);

/// 按号位排的认队结果：三人长度 3（没认出的是 None），双人长度 2，单人长度 1（均无 None）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    slots: [Option<&'static str>; 3],
    len: u8,
}

impl Seen {
    pub fn three(slots: [Option<&'static str>; 3]) -> Self {
        Self { slots, len: 3 }
    }

    pub fn from_squad(squad: Squad) -> Self {
        let mut slots = [None; 3];
        for (dst, &name) in slots.iter_mut().zip(squad.as_slice()) {
            *dst = Some(name);
        }
        Self {
            slots,
            len: squad.len() as u8,
        }
    }

    pub fn as_slice(&self) -> &[Option<&'static str>] {
        &self.slots[..self.len as usize]
    }

    #[cfg_attr(not(any(test, feature = "sample")), allow(dead_code))]
    pub fn len(&self) -> usize {
        self.len as usize
    }

    #[cfg(feature = "sample")]
    fn display(&self) -> String {
        self.as_slice()
            .iter()
            .map(|s| s.unwrap_or("？"))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

impl From<[Option<&'static str>; 3]> for Seen {
    fn from(slots: [Option<&'static str>; 3]) -> Self {
        Self::three(slots)
    }
}

impl Serialize for Seen {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        self.as_slice().serialize(serializer)
    }
}

/// 在场号位变化（1 到 3）
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct FieldInfo {
    pub slot: u8,
    pub moved: bool,
    pub dt: Option<f32>,
}

/// 队伍栏消失又回来后的结论
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GapKind {
    Restart,
    Suspect,
}

/// 认队与快看上报的事件
#[derive(Clone, Debug, PartialEq)]
pub enum EyeEvent {
    Team(Option<Seen>),
    Field(FieldInfo),
    Gap(GapKind),
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct GapReport {
    kind: Option<GapKind>,
    #[cfg_attr(not(feature = "sample"), allow(dead_code))]
    gone: f32,
    #[cfg_attr(not(feature = "sample"), allow(dead_code))]
    black: u32,
    #[cfg_attr(not(feature = "sample"), allow(dead_code))]
    hold: f32,
    #[cfg_attr(not(feature = "sample"), allow(dead_code))]
    drift: f32,
    #[cfg_attr(not(feature = "sample"), allow(dead_code))]
    stall: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct TickOut {
    gap: Option<GapReport>,
    field: Option<FieldInfo>,
    just_gone: bool,
    #[cfg_attr(not(feature = "sample"), allow(dead_code))]
    in_gap: bool,
    /// 正常在场且头一拍看到和已确定不同的号位（消失期间与刚回来均为 false）
    can_boost: bool,
    /// 已确认号位或连续稳定在已确定号位上（可解除防连补锁）
    settled_ok: bool,
}

/// 插件快看取图节奏（纯逻辑，不碰系统）：给时刻和结果，答何时再问
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PaceAction {
    Ask,
    Wait(Duration),
}

#[derive(Default, Debug)]
struct PlugPace {
    in_flight: Option<Instant>,
    next_ask: Option<Instant>,
    boosted: bool,
}

impl PlugPace {
    fn next(&self, now: Instant) -> PaceAction {
        if let Some(asked_at) = self.in_flight {
            let expire = asked_at + ASK_TIMEOUT;
            if now >= expire {
                return PaceAction::Ask;
            }
            return PaceAction::Wait(expire.saturating_duration_since(now).min(POLL_STEP));
        }
        match self.next_ask {
            Some(at) if now < at => PaceAction::Wait(at.saturating_duration_since(now)),
            _ => PaceAction::Ask,
        }
    }

    fn on_ask(&mut self, now: Instant) {
        self.in_flight = Some(now);
        self.next_ask = Some(now + FAST_TICK);
    }

    /// 收到并算完一张图：返回 true 表示应立刻补看一次
    fn on_result(&mut self, now: Instant, can_boost: bool, settled_ok: bool) -> bool {
        self.in_flight = None;
        if settled_ok {
            self.boosted = false;
        }
        if can_boost && !self.boosted {
            self.boosted = true;
            self.next_ask = Some(now);
            return true;
        }
        false
    }

    fn on_discard(&mut self) {
        self.in_flight = None;
    }

    fn reset(&mut self) {
        self.in_flight = None;
        self.next_ask = None;
        self.boosted = false;
    }

    /// 切出了游戏：清空，隔一拍再看。监视线程要过一会儿才发现人走了，这期间不许空转
    fn leave(&mut self, now: Instant) {
        self.reset();
        self.next_ask = Some(now + FAST_TICK);
    }
}

/// 画面和参照那张比，变动的格子一直少于某个比例，最长持续了多久
#[derive(Default)]
struct Still {
    ref_cell: Option<Vec<f32>>,
    from: Duration,
    odd: bool,
    best: f32,
}

impl Still {
    /// spread = 这张最亮与最暗 1% 的差；不到 flat 就是整屏一个颜色，不算
    fn look(&mut self, c: &[f32], spread: f32, gt: Duration, part: f32, flat: f32) {
        if spread < flat {
            self.ref_cell = None;
            return;
        }
        if let Some(r) = &self.ref_cell {
            let moved = c.iter().zip(r).filter(|(a, b)| (**a - **b).abs() > MOVE);
            if (moved.count() as f32) / (c.len() as f32) < part {
                self.odd = false;
                self.best = self.best.max(gt.saturating_sub(self.from).as_secs_f32());
                return;
            }
            // 只有一拍不一样，先不打断：加载画面偶尔会闪一下
            if !self.odd {
                self.odd = true;
                return;
            }
        }
        self.ref_cell = Some(c.to_vec());
        self.from = gt;
        self.odd = false;
    }
}

struct GapTrack {
    at: Duration,
    run: u32,
    black: u32,
    hold: Still,
    drift: Still,
    stall: f32,
    back: u8,
    back_at: Duration,
}

/// 切人与消失重开状态机（纯逻辑，不碰系统）
struct Watcher {
    team_size: usize,
    game_time: Duration,
    last_real: Option<Instant>,
    gap: Option<GapTrack>,
    /// 连续两次的候选号位；拿不准跳过不清零，脸不在了清零
    cand: Option<u8>,
    /// 当前连续在场已报出的号位；脸不在了清零
    settled: Option<u8>,
    /// 上一次确定的号位（用来区分看清与切人）
    confirmed: Option<u8>,
    /// 上一次确定的游戏内时刻（第一次、消失过、切出过游戏置 None）
    confirmed_at: Option<Duration>,
    /// 队伍栏消失前的那个时刻：回来还是同一个人就接着算，放大招的动画也算站场（B-051）
    carry: Option<Duration>,
    /// 一拍黑都没看到、但画面定住够久：等看清是不是换了人再定。回来的时刻、当时的读数（B-053）
    maybe: Option<(Duration, GapReport)>,
}

impl Default for Watcher {
    fn default() -> Self {
        Self {
            team_size: 3,
            game_time: Duration::ZERO,
            last_real: None,
            gap: None,
            cand: None,
            settled: None,
            confirmed: None,
            confirmed_at: None,
            carry: None,
            maybe: None,
        }
    }
}

impl Watcher {
    fn set_team_size(&mut self, n: usize) {
        self.team_size = n;
    }
    fn advance(&mut self, now: Instant) -> (Duration, f32) {
        let wait = if let Some(prev) = self.last_real {
            let d = now.saturating_duration_since(prev);
            self.game_time += d;
            d.as_secs_f32()
        } else {
            0.0
        };
        self.last_real = Some(now);
        (self.game_time, wait)
    }

    fn confirm(&mut self, slot: Option<u8>, gt: Duration) -> Option<FieldInfo> {
        let s = slot?;
        if self.cand == Some(s) {
            if self.settled != Some(s) {
                let moved = self.confirmed.is_some_and(|c| c != s);
                let dt = self
                    .confirmed_at
                    .map(|t0| gt.saturating_sub(t0).as_secs_f32());
                // 还是同一个人、中间没断过，只是重报：站场从原来那一刻接着算
                if moved || self.confirmed_at.is_none() {
                    self.confirmed_at = self.carry.filter(|_| !moved).or(Some(gt));
                }
                self.carry = None;
                self.confirmed = Some(s);
                self.settled = Some(s);
                return Some(FieldInfo { slot: s, moved, dt });
            }
        } else {
            self.cand = Some(s);
        }
        None
    }

    /// 看清场上是谁了：和消失前不是同一个人，刚才那次就是重开。开菜单再关掉不会换人
    fn settle_maybe(&mut self, out: &mut TickOut, gt: Duration) {
        let Some((at, mut rep)) = self.maybe else {
            return;
        };
        if gt.saturating_sub(at) > SWAP_WAIT {
            self.maybe = None;
        } else if let Some(f) = out.field {
            self.maybe = None;
            if f.moved {
                rep.kind = Some(GapKind::Restart);
                out.gap = Some(rep);
            }
        }
    }

    fn tick(
        &mut self,
        faces: usize,
        slot: Option<u8>,
        top: f32,
        cell: impl FnOnce() -> Vec<f32>,
        now: Instant,
        mut other_team: impl FnMut() -> bool,
    ) -> TickOut {
        let (gt, wait) = self.advance(now);
        let mut out = TickOut::default();

        if self.gap.is_none() {
            if faces == 0 {
                self.carry = self.confirmed_at.take().or(self.carry);
                self.maybe = None;
                self.cand = None;
                self.settled = None;
                self.gap = Some(GapTrack {
                    at: gt,
                    run: 0,
                    black: 0,
                    hold: Still::default(),
                    drift: Still::default(),
                    stall: 0.0,
                    back: 0,
                    back_at: gt,
                });
                out.just_gone = true;
            } else if faces < 2 {
                self.cand = None;
                self.settled = None;
                return out;
            } else {
                let prev_cand = self.cand;
                let first_change = slot.is_some_and(|s| {
                    self.confirmed.is_some_and(|c| c != s) && prev_cand != Some(s)
                });
                let still_settled = slot.is_some() && self.settled == slot && prev_cand == slot;
                out.field = self.confirm(slot, gt);
                out.can_boost = first_change && out.field.is_none();
                out.settled_ok = out.field.is_some() || still_settled;
                self.settle_maybe(&mut out, gt);
                return out;
            }
        }

        let back_done = {
            let g = self.gap.as_mut().unwrap();
            g.stall = g.stall.max(wait);
            if faces >= 2 {
                g.back += 1;
                if g.back == 1 {
                    g.back_at = gt;
                    if slot.is_some() {
                        self.cand = slot;
                    }
                }
                g.back >= 2
            } else {
                g.back = 0;
                self.cand = None;
                self.settled = None;
                false
            }
        };

        if back_done {
            if faces < self.team_size && other_team() {
                self.reset_team();
                return out;
            }
            let g = self.gap.take().unwrap();
            let gone = g.back_at.saturating_sub(g.at).as_secs_f32();
            let (hold, drift) = (g.hold.best, g.drift.best);
            let (need_hold, need_drift) = if g.black >= BLACKS {
                (HOLD, DRIFT)
            } else {
                (HOLD1, DRIFT1)
            };
            let kind = if g.black >= 1 && (hold >= need_hold - 1e-5 || drift >= need_drift - 1e-5) {
                Some(GapKind::Restart)
            } else if g.black >= 1
                || gone >= LONG - 1e-5
                || (g.stall >= STALL - 1e-5 && (hold >= HOLD1 - 1e-5 || drift >= DRIFT1 - 1e-5))
            {
                Some(GapKind::Suspect)
            } else {
                None
            };
            let rep = GapReport {
                kind,
                gone,
                black: g.black,
                hold,
                drift,
                stall: g.stall,
            };
            out.gap = Some(rep);
            if kind == Some(GapKind::Restart) {
                self.carry = None;
            }
            let still = hold >= HOLD1 - 1e-5 || drift >= DRIFT1 - 1e-5;
            self.maybe = (g.black == 0 && still).then_some((gt, rep));
            self.confirmed_at = None;
            self.settled = None;
            out.field = self.confirm(slot, gt);
            self.settle_maybe(&mut out, gt);
            return out;
        }

        out.in_gap = true;
        if faces >= 2 {
            return out;
        }

        let g = self.gap.as_mut().unwrap();
        if top < DARK {
            g.run += 1;
            if g.run == 1 && g.black == 0 {
                // 头一次黑：前面定住的不算数，重新量
                g.hold = Still::default();
                g.drift = Still::default();
            }
            g.black = g.black.max(g.run);
        } else {
            g.run = 0;
        }
        let c = cell();
        let spread = spread(&c);
        g.hold.look(&c, spread, gt, PART, FLAT);
        g.drift.look(&c, spread, gt, DRIFT_PART, DRIFT_FLAT);
        out
    }

    /// 切出游戏：暂停计时（切出时间不计），之后第一次确定的站场秒数为空
    fn away(&mut self) {
        self.last_real = None;
        self.cand = None;
        self.settled = None;
        self.confirmed_at = None;
        self.carry = None;
        self.maybe = None;
    }

    /// 换队或清队：所有状态归零
    fn reset_team(&mut self) {
        self.last_real = None;
        self.gap = None;
        self.cand = None;
        self.settled = None;
        self.confirmed = None;
        self.confirmed_at = None;
        self.carry = None;
        self.maybe = None;
    }

    /// 报过队伍后（哪怕仍是同一队，如“没认出→认回原队”），下一次确定要重报一次在场号位（moved 按原规则算）
    fn on_team_reported(&mut self, changed: bool) {
        if changed {
            self.reset_team();
        } else {
            self.settled = None;
        }
    }

    /// 刚消失时提前整队识别发现是同一队（如键鼠/手柄切换挪位），不是真消失
    fn cancel_gap(&mut self) {
        if self.gap.take().is_some() {
            self.confirmed_at = self.carry.take();
        }
    }
}

/// 最亮的 1%（PQ 码，隔点抽样，256 桶直方图）
fn top_bright(pq_img: &Gray) -> f32 {
    let mut hist = [0u32; 256];
    let mut total = 0u32;
    for y in (0..pq_img.h).step_by(2) {
        let row = &pq_img.px[y * pq_img.w..(y + 1) * pq_img.w];
        for x in (0..pq_img.w).step_by(2) {
            let b = row[x].round().clamp(0.0, 255.0) as usize;
            hist[b] += 1;
            total += 1;
        }
    }
    let need = (total as f32 * 0.01).floor() as u32;
    let mut acc = 0u32;
    for b in (0..256).rev() {
        acc += hist[b];
        if acc > need {
            return b as f32;
        }
    }
    0.0
}

#[cfg(test)]
fn is_black(pq_img: &Gray) -> bool {
    top_bright(pq_img) < DARK
}

/// 4x4 合一（50x110），给“定住”判定用
fn cells4x4(pq_img: &Gray) -> Vec<f32> {
    let (cw, ch) = (pq_img.w / 4, pq_img.h / 4);
    let mut out = Vec::with_capacity(cw * ch);
    for y in 0..ch {
        let r0 = &pq_img.px[(y * 4) * pq_img.w..];
        let r1 = &pq_img.px[(y * 4 + 1) * pq_img.w..];
        let r2 = &pq_img.px[(y * 4 + 2) * pq_img.w..];
        let r3 = &pq_img.px[(y * 4 + 3) * pq_img.w..];
        for x in 0..cw {
            let o = x * 4;
            let sum = r0[o]
                + r0[o + 1]
                + r0[o + 2]
                + r0[o + 3]
                + r1[o]
                + r1[o + 1]
                + r1[o + 2]
                + r1[o + 3]
                + r2[o]
                + r2[o + 1]
                + r2[o + 2]
                + r2[o + 3]
                + r3[o]
                + r3[o + 1]
                + r3[o + 2]
                + r3[o + 3];
            out.push(sum * (1.0 / 16.0));
        }
    }
    out
}

/// 最亮 1% 与最暗 1% 相差多少；差得太少就是整屏一个颜色
fn spread(cell: &[f32]) -> f32 {
    if cell.is_empty() {
        return 0.0;
    }
    let mut v = cell.to_vec();
    let n = v.len();
    let lo_idx = ((n - 1) as f64 * 0.01).round() as usize;
    let hi_idx = ((n - 1) as f64 * 0.99).round() as usize;
    let (_, hi, _) = v.select_nth_unstable_by(hi_idx, f32::total_cmp);
    let hi_val = *hi;
    let (_, lo, _) = v[..=hi_idx].select_nth_unstable_by(lo_idx, f32::total_cmp);
    hi_val - *lo
}

/// 看哪里
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Sight {
    /// 鸣潮的窗口
    pub hwnd: isize,
    /// 画面在屏幕哪里。问插件要时只有宽高有用，是插件报的画面大小
    pub area: Area,
}

/// 五样都满足才看：ADR-020 游戏内只经 ReShade 插件取队伍栏画面，未连插件一律返回 None，绝不开系统截屏会话。
pub fn sight(env: &Env, auto: bool, hwnd: isize) -> Option<Sight> {
    let on = auto && env.live && env.found && env.front == Front::Game && env.plug;
    let area = Area {
        x: 0,
        y: 0,
        w: env.back.0 as i32,
        h: env.back.1 as i32,
    };
    on.then_some(Sight { hwnd, area })
}

/// 监视线程递过来的现状
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Aim {
    /// 现在该看哪里；没有就既不截也不要
    pub at: Option<Sight>,
    /// 认到的队伍还留不留（开关开着、游戏开着）
    pub keep: bool,
    /// 切人跟轴开关（连同自动认队一起开才为真）
    pub follow: bool,
}

pub struct Eye {
    tx: Sender<Aim>,
    last: Mutex<Aim>,
}

/// 和插件之间的那块共享内存；建不起来就是 None，当没有插件
pub type Shared = Arc<Mutex<Option<Plug>>>;

impl Eye {
    /// dir = 应用数据目录；plugin = 问插件要画面走这里；tell = 队伍、在场或消失事件
    pub fn start(dir: PathBuf, plugin: Shared, tell: impl Fn(EyeEvent) + Send + 'static) -> Eye {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || run(rx, dir, plugin, tell));
        Eye {
            tx,
            last: Mutex::default(),
        }
    }

    pub fn aim(&self, aim: Aim) {
        let mut last = self.last.lock().unwrap();
        if *last != aim {
            *last = aim;
            let _ = self.tx.send(aim);
        }
    }
}

#[derive(Clone, Copy)]
struct FewTrack {
    squad: Squad,
    layout: usize,
    since: Instant,
    last_at: Instant,
    moves: u32,
    last_void: [f32; 2],
}

/// 什么时候才把结果说出去
#[derive(Default)]
struct Steady {
    /// 上一次整队读数（三人队或手柄双人），连续两次一样才算数
    last: Option<Squad>,
    /// 最近一次认出来的整支队伍（1/2/3 人）
    team: Option<Squad>,
    told: Option<Seen>,
    /// 从什么时候起有人认不准，这期间一共认准了谁（三人视角）
    doubt: Option<(Instant, [Option<&'static str>; 3])>,
    /// 认出过整队后，常规三格和半格都认不准从何时起连续持续
    gone_since: Option<Instant>,
    /// 队伍栏是否已经连续消失满 6 秒
    was_gone: bool,
    /// 报过没认出来之后，连续几次都是“认不准的那位最像原队”（仅三人队）
    back: u8,
    /// 单人、双人（非手柄双人）的持续时长与空位变化计数
    few: Option<FewTrack>,
}

impl Steady {
    /// 确实变了才返回新结果。
    /// 三人队或手柄双人：连续两次一样就算数；其余单人、双人：连续满 4 秒且空位分数一起变过 3 次才算；
    /// 有人认不准：一直这样满 3 秒才说（正在凑单/双人证据时推迟到 10 秒）
    fn feed(&mut self, read: &Reading, now: Instant) -> Option<Seen> {
        // 单人、双人原位快速复核命中：还是当前这队
        if let Some(held) = read.held_few {
            if self.team == Some(held) {
                self.last = None;
                self.doubt = None;
                self.gone_since = None;
                self.was_gone = false;
                self.back = 0;
                self.few = None;
                return None;
            }
        }
        // 三人队认全：不论当前是空、单人、双人还是三人，只要连续两次认全同一三人队即认出
        if let Some(team3) = read.team {
            let squad = Squad::three(team3);
            let twice = self.last == Some(squad);
            self.last = Some(squad);
            self.doubt = None;
            self.gone_since = None;
            self.was_gone = false;
            self.back = 0;
            self.few = None;
            return if twice { self.settle(squad) } else { None };
        }
        // 手柄双人半格位置认出两位不同人：连续两次实际搜索一样即认出
        if let Some(duo) = read.pad_duo {
            let squad = Squad::duo(person(duo[0].name), person(duo[1].name));
            self.doubt = None;
            self.back = 0;
            self.few = None;
            if self.team == Some(squad) {
                self.last = Some(squad);
                self.gone_since = None;
                self.was_gone = false;
                return if self.told != Some(Seen::from_squad(squad)) {
                    self.settle(squad)
                } else {
                    None
                };
            }
            let twice = self.last == Some(squad);
            self.last = Some(squad);
            self.gone_since = None;
            return if twice { self.settle(squad) } else { None };
        }
        // 隔次主动跳过半格搜索：仅跳过手柄双人半格，常规三格已经查过；
        // 保留手柄双人首次命中且不凭跳过帧起算单/双人消失，但已确认三人队三格全空须即刻起算消失
        if read.half_skipped {
            let keep_duo = self.last.is_some_and(|s| s.len() == 2);
            if !keep_duo {
                self.last = None;
            }
            self.doubt = None;
            self.back = 0;
            self.few = None;
            let since = if self.team.is_some_and(|t| t.is_three()) && read.known() == 0 && !keep_duo
            {
                Some(*self.gone_since.get_or_insert(now))
            } else {
                self.gone_since
            };
            if let Some(since) = since {
                if now.duration_since(since) >= GONE {
                    self.was_gone = true;
                }
            }
            return None;
        }

        self.last = None;
        let seen = read.slots.map(|s| s.sure().then(|| person(s.name)));
        if seen == [None; 3] {
            self.doubt = None;
            self.back = 0;
            self.few = None;
            if self.team.is_some() {
                let since = *self.gone_since.get_or_insert(now);
                if now.duration_since(since) >= GONE {
                    self.was_gone = true;
                }
            }
            return None;
        }
        self.gone_since = None;
        // 三人队：认不准的那位，最像的还是原来的人（比如倒下变灰了）：队伍没变；报过没认出来后连着两次这样就认回原队
        if let Some(t3) = self.team.and_then(Squad::as_three) {
            if (0..3).all(|i| person(read.slots[i].name) == t3[i]) {
                self.doubt = None;
                self.was_gone = false;
                self.few = None;
                let full_seen = Seen::from_squad(Squad::three(t3));
                if self.told != Some(full_seen) {
                    self.back += 1;
                    if self.back >= 2 {
                        return self.settle(Squad::three(t3));
                    }
                } else {
                    self.back = 0;
                }
                return None;
            }
        }
        // 单人、双人队：同一队（周期完整识别或手柄键鼠切换挪位）不重报队伍
        if let Some(cur) = self.team.filter(|t| !t.is_three()) {
            if read.few_cand().is_some_and(|c| c.squad == cur) {
                self.doubt = None;
                self.was_gone = false;
                self.back = 0;
                self.few = None;
                return if self.told != Some(Seen::from_squad(cur)) {
                    self.settle(cur)
                } else {
                    None
                };
            }
        }
        self.back = 0;
        // 其余三种单人、双人：排法对 + 空位全 < 0.45 + 连续满 4 秒 + 空位分数一起变过 3 次
        if let Some(c) = read.few_cand() {
            let keep = self.few.is_some_and(|f| {
                f.squad == c.squad
                    && f.layout == c.layout
                    && now.duration_since(f.last_at) <= FEW_BREAK
            });
            if keep {
                let f = self.few.as_mut().unwrap();
                let shifted = (0..c.void_len as usize).all(|i| {
                    (f64::from(c.voids[i]) - f64::from(f.last_void[i])).abs() >= FEW_SHIFT - 1e-6
                });
                if shifted {
                    f.moves += 1;
                }
                f.last_at = now;
                f.last_void = c.voids;
            } else {
                self.few = Some(FewTrack {
                    squad: c.squad,
                    layout: c.layout,
                    since: now,
                    last_at: now,
                    moves: 0,
                    last_void: c.voids,
                });
            }
            let f = self.few.unwrap();
            if now.duration_since(f.since) >= FEW_HOLD && f.moves >= FEW_MOVES {
                return self.settle(f.squad);
            }
        } else {
            self.few = None;
        }
        if self.team.is_some() && !self.was_gone {
            self.doubt = None;
            return None;
        }

        let (since, sum) = self.doubt.get_or_insert((now, seen));
        for (old, new) in sum.iter_mut().zip(seen) {
            if old.is_some() && new.is_some() && *old != new {
                self.doubt = Some((now, seen));
                return None;
            }
            *old = old.or(new);
        }
        let (since, sum) = (*since, *sum);
        // 几次加起来三个人都认准过，满 3 秒也算认出来了
        if let [Some(a), Some(b), Some(c)] = sum {
            if now.duration_since(since) < DOUBT {
                return None;
            }
            return if a != b && b != c && a != c {
                self.settle(Squad::three([a, b, c]))
            } else {
                None
            };
        }
        let wait = if self.few.is_some() { FEW_DOUBT } else { DOUBT };
        let report = Seen::three(sum);
        if now.duration_since(since) < wait || self.told == Some(report) {
            return None;
        }
        self.told = Some(report);
        self.told
    }

    fn settle(&mut self, squad: Squad) -> Option<Seen> {
        self.team = Some(squad);
        self.gone_since = None;
        self.was_gone = false;
        self.back = 0;
        self.doubt = None;
        self.few = None;
        let seen = Seen::from_squad(squad);
        if self.told == Some(seen) {
            return None;
        }
        self.told = Some(seen);
        self.told
    }

    /// 隔多久再认一次
    fn pause(&self, read: &Reading) -> Duration {
        let same = self
            .team
            .is_some_and(|cur| self.told == Some(Seen::from_squad(cur)) && read.matches_squad(cur));
        if same {
            LATER
        } else if read.half_skipped && self.last.is_some_and(|s| s.len() == 2) {
            SOON
        } else if read.known() == 0 {
            IDLE
        } else {
            SOON
        }
    }

    /// 断开了一阵，还没凑够的不算；已经消失满 6 秒的结论保留
    fn restart(&mut self) {
        self.last = None;
        self.doubt = None;
        self.gone_since = None;
        self.back = 0;
        self.few = None;
    }

    /// 返回原来有没有认到
    fn forget(&mut self) -> bool {
        std::mem::take(self).told.is_some()
    }
}

/// 队伍栏那一块在画面里占哪些像素：x、y、宽、高。队伍栏贴着顶边排，不管画面多高
fn party(area: Area) -> (i32, i32, i32, i32) {
    let u = (area.w as f32 / 1920.0).min(area.h as f32 / 1080.0);
    let px = |v: usize| (v as f32 * u).round() as i32;
    (area.w - px(230), px(140), px(STRIP_W), px(STRIP_H))
}

fn half(h: u16) -> f32 {
    let (e, m) = (u32::from(h >> 10 & 31), u32::from(h & 1023));
    let v = match e {
        0 => m as f32 / 16_777_216.0,
        31 => 0.0,
        _ => f32::from_bits((e + 112) << 23 | m << 13),
    };
    if h & 0x8000 != 0 {
        -v
    } else {
        v
    }
}

/// 线性亮度（1.0 = 80 尼特）过 PQ 曲线变成 0 到 255。查表，免得每个点算两次乘方
fn pq(v: f32) -> f32 {
    const LOW: f32 = 1.0 / 16384.0;
    const HIGH: f32 = 125.0;
    static TABLE: OnceLock<Vec<f32>> = OnceLock::new();
    let index = |v: f32| ((v.to_bits() - LOW.to_bits()) >> 16) as usize;
    let table = TABLE.get_or_init(|| {
        (0..=index(HIGH))
            .map(|i| {
                let mid = f32::from_bits(LOW.to_bits() + ((i as u32) << 16) + 0x8000);
                let l = (f64::from(mid) * 80.0 / 10000.0)
                    .min(1.0)
                    .powf(2610.0 / 16384.0);
                let e = (3424.0 / 4096.0 + 2413.0 / 128.0 * l) / (1.0 + 2392.0 / 128.0 * l);
                (e.powf(2523.0 / 32.0) * 255.0) as f32
            })
            .collect()
    });
    table[index(v.clamp(LOW, HIGH))]
}

/// 线性亮度（1.0 = 80 尼特）过普通屏曲线（sRGB），203 尼特对应 255，更亮的顺着往上不截断。查表
fn srgb(v: f32) -> f32 {
    const LOW: f32 = 1.0 / 16384.0;
    const HIGH: f32 = 125.0;
    static TABLE: OnceLock<Vec<f32>> = OnceLock::new();
    let index = |v: f32| ((v.to_bits() - LOW.to_bits()) >> 16) as usize;
    let table = TABLE.get_or_init(|| {
        (0..=index(HIGH))
            .map(|i| {
                let mid = f32::from_bits(LOW.to_bits() + ((i as u32) << 16) + 0x8000);
                let l = f64::from(mid) * 80.0 / 203.0;
                let s = if l <= 0.0031308 {
                    l * 12.92
                } else {
                    1.055 * l.powf(1.0 / 2.4) - 0.055
                };
                (s * 255.0) as f32
            })
            .collect()
    });
    table[index(v.clamp(LOW, HIGH))]
}

/// 上面那条曲线倒过来：0 到 1 的 PQ 码换回线性亮度（1.0 = 80 尼特）
fn from_pq(v: f64) -> f64 {
    let e = v.powf(32.0 / 2523.0);
    let l = (e - 3424.0 / 4096.0).max(0.0) / (2413.0 / 128.0 - 2392.0 / 128.0 * e);
    l.powf(16384.0 / 2610.0) * 10000.0 / 80.0
}

fn from_srgb(v: f64) -> f64 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn lut(kind: u32, space: u32) -> &'static [f32] {
    static PQ10: OnceLock<Vec<f32>> = OnceLock::new();
    static PQ8: OnceLock<Vec<f32>> = OnceLock::new();
    static SRGB10: OnceLock<Vec<f32>> = OnceLock::new();
    static SRGB8: OnceLock<Vec<f32>> = OnceLock::new();
    let make = |top: u32, curve: fn(f64) -> f64| -> Vec<f32> {
        (0..=top)
            .map(|i| curve(f64::from(i) / f64::from(top)) as f32)
            .collect()
    };
    match (kind == RGB10, space == HDR10) {
        (true, true) => PQ10.get_or_init(|| make(1023, from_pq)),
        (false, true) => PQ8.get_or_init(|| make(255, from_pq)),
        (true, false) => SRGB10.get_or_init(|| make(1023, from_srgb)),
        (false, false) => SRGB8.get_or_init(|| make(255, from_srgb)),
    }
}

/// 逐点换成线性红绿蓝（1.0 = 80 尼特），交给 f。格式和插件那边一一对应
fn each<T>(c: &Crop, f: impl Fn([f32; 3]) -> T) -> Vec<T> {
    if c.kind == HALF {
        let v = |p: &[u8; 8], i: usize| half(u16::from_le_bytes([p[i], p[i + 1]]));
        let px = c.data.as_chunks::<8>().0.iter();
        return px.map(|p| f([v(p, 0), v(p, 2), v(p, 4)])).collect();
    }
    let top = if c.kind == RGB10 { 1023u32 } else { 255 };
    let table = lut(c.kind, c.space);
    let at = |v: u32| table[(v & top) as usize];
    let px = c.data.as_chunks::<4>().0.iter();
    px.map(|&p| {
        let v = u32::from_le_bytes(p);
        f(match c.kind {
            RGB10 => [at(v), at(v >> 10), at(v >> 20)],
            BGRA8 => [at(v >> 16), at(v >> 8), at(v)],
            _ => [at(v), at(v >> 8), at(v >> 16)],
        })
    })
    .collect()
}

/// 缩到 1080p 单位
fn fit(px: Vec<f32>, w: usize, h: usize) -> Vec<f32> {
    let img = Gray { w, h, px };
    let (tx, ty) = (Taps::new(w as f32, STRIP_W), Taps::new(h as f32, STRIP_H));
    resample(&img, 0, 0, &tx, &ty)
}

fn luma_weights(space: u32) -> [f32; 3] {
    if space == HDR10 {
        [0.2627, 0.6780, 0.0593]
    } else {
        [0.2126, 0.7152, 0.0722]
    }
}

/// 换成明暗图（普通屏曲线）。HDR10 的三原色和普通屏不同，各占多少亮度也不同
fn gray(c: &Crop) -> Gray {
    let k = luma_weights(c.space);
    let y = each(c, |p| srgb(k[0] * p[0] + k[1] * p[1] + k[2] * p[2]));
    Gray {
        w: STRIP_W,
        h: STRIP_H,
        px: fit(y, c.w, c.h),
    }
}

/// 换成 PQ 码明暗图（0 到 255）：圆标、判黑、定住都用它
fn pq_gray(c: &Crop) -> Gray {
    let k = luma_weights(c.space);
    let y = each(c, |p| pq(k[0] * p[0] + k[1] * p[1] + k[2] * p[2]));
    Gray {
        w: STRIP_W,
        h: STRIP_H,
        px: fit(y, c.w, c.h),
    }
}

/// PQ 码明暗图查表换回普通屏明暗图，省掉第二次缩放
fn pq_to_srgb_gray(pq_img: &Gray) -> Gray {
    const N: usize = 2048;
    static TABLE: OnceLock<Vec<f32>> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        (0..N)
            .map(|i| {
                let v = i as f64 / (N - 1) as f64;
                srgb(from_pq(v) as f32)
            })
            .collect()
    });
    let k = (N - 1) as f32 / 255.0;
    Gray {
        w: pq_img.w,
        h: pq_img.h,
        px: pq_img
            .px
            .iter()
            .map(|&v| table[(v.clamp(0.0, 255.0) * k).round() as usize])
            .collect(),
    }
}
/// 是否进入切人跟轴快看循环：只有 2 人或 3 人队才进，单人队不跟轴、不判重开
fn is_fast(aim: &Aim, steady: &Steady, matcher: &Matcher) -> bool {
    aim.follow && steady.team.is_some_and(|t| t.len() >= 2) && matcher.has_anchor()
}

/// 喂一次认队读数并同步原位与切人状态；快看与慢看两条运行路径共用
fn feed_team(
    steady: &mut Steady,
    matcher: &mut Matcher,
    watcher: &mut Watcher,
    read: &Reading,
    now: Instant,
) -> (Option<Seen>, bool) {
    let prev_team = steady.team;
    let reported = steady.feed(read, now);
    let changed = steady.team != prev_team;
    if let Some(squad) = steady.team {
        if changed {
            matcher.accept_anchor(read, squad);
            watcher.set_team_size(squad.len());
        } else if !matcher.has_anchor() {
            matcher.sync_anchor(read, squad);
        }
    }
    if reported.is_some() {
        watcher.on_team_reported(changed);
    }
    (reported, changed)
}

fn run(rx: Receiver<Aim>, dir: PathBuf, plugin: Shared, tell: impl Fn(EyeEvent)) {
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
    #[cfg(feature = "sample")]
    let mut book = sample::Book::open(dir.join("samples"));
    #[cfg(not(feature = "sample"))]
    drop(dir);
    let mut aim = Aim::default();
    let mut strip: Option<Crop> = None;
    let mut matcher = Matcher::default();
    let mut steady = Steady::default();
    let mut watcher = Watcher::default();
    let mut pace = PlugPace::default();
    let (mut next_read, mut next_wide) = (Instant::now(), Instant::now());
    let mut wide_slot = 0;
    loop {
        let fast = is_fast(&aim, &steady, &matcher);
        let got = match aim.at {
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(_) if fast => match pace.next(Instant::now()) {
                PaceAction::Ask => rx.try_recv().map_err(|e| match e {
                    mpsc::TryRecvError::Empty => RecvTimeoutError::Timeout,
                    mpsc::TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
                }),
                PaceAction::Wait(d) => rx.recv_timeout(d),
            },
            Some(_) => rx.recv_timeout(TICK),
        };
        let was_follow = aim.follow;
        match got {
            Ok(a) => {
                aim = a;
                while let Ok(a) = rx.try_recv() {
                    aim = a;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if !aim.keep {
            if steady.forget() {
                tell(EyeEvent::Team(None));
            }
            matcher.clear_anchor();
            watcher.reset_team();
            watcher.set_team_size(3);
            pace.reset();
        } else if was_follow && !aim.follow {
            watcher.reset_team();
            pace.reset();
        }
        // 游戏不在前面就立刻收，不等监视线程发现
        let target = aim.at.filter(|s| {
            let front = game::foreground();
            front == 0 || front == s.hwnd
        });
        let Some(Sight { area, .. }) = target else {
            strip = None;
            steady.restart();
            watcher.away();
            pace.leave(Instant::now());
            continue;
        };
        let fast = is_fast(&aim, &steady, &matcher);
        if !fast {
            pace.reset();
        }
        let part = party(area);
        if let Some(p) = plugin.lock().unwrap().as_mut() {
            if let Some(c) = p.take() {
                // 改分辨率的一瞬间，拿到的可能还是旧的那块
                if (c.w as i32, c.h as i32) == (part.2, part.3) {
                    strip = Some(c);
                } else if fast {
                    pace.on_discard();
                }
            }
            if fast {
                if strip.is_none() {
                    let ask_now = Instant::now();
                    if matches!(pace.next(ask_now), PaceAction::Ask) {
                        p.ask(part);
                        pace.on_ask(ask_now);
                    }
                }
            } else if strip.is_none() && Instant::now() + TICK >= next_read {
                // 提前一拍要，该认的时候手里正好是新的
                p.ask(part);
            }
        } else if fast {
            pace.on_ask(Instant::now());
        }

        let now = Instant::now();
        if fast {
            let Some(crop) = strip.as_ref() else {
                continue;
            };
            let pq_img = pq_gray(crop);
            let srgb_img = pq_to_srgb_gray(&pq_img);
            let (faces, slot, scores) = matcher.field(&srgb_img, &pq_img);
            let top = top_bright(&pq_img);
            let mut early_read: Option<Reading> = None;
            let cur_team = steady.team;
            let mut tick_out = watcher.tick(
                faces,
                slot,
                top,
                || cells4x4(&pq_img),
                now,
                || {
                    let r = matcher.read(&srgb_img);
                    let is_other = r.full_squad().is_some_and(|s| Some(s) != cur_team);
                    early_read = Some(r);
                    if is_other {
                        next_read = now;
                    }
                    is_other
                },
            );
            // 刚消失时提前做一次整队识别：手柄和键鼠一换，头像会整体挪位，不是真消失
            if tick_out.just_gone && early_read.is_none() {
                let r = matcher.read(&srgb_img);
                if cur_team.is_some_and(|cur| r.matches_squad(cur)) {
                    watcher.cancel_gap();
                    tick_out.in_gap = false;
                }
                early_read = Some(r);
            }
            if let Some(rep) = tick_out.gap {
                #[cfg(feature = "sample")]
                book.log_gap(&rep);
                if let Some(kind) = rep.kind {
                    tell(EyeEvent::Gap(kind));
                }
            }
            if let Some(f) = tick_out.field {
                #[cfg(feature = "sample")]
                if f.moved {
                    book.log_switch(
                        f.slot,
                        scores,
                        cur_team.map_or(3, |t| t.len()),
                        f.dt,
                        crop.wait,
                    );
                }
                #[cfg(not(feature = "sample"))]
                let _ = scores;
                tell(EyeEvent::Field(f));
            }
            #[cfg(feature = "sample")]
            if tick_out.in_gap {
                book.offer_gone(crop);
            }

            if early_read.is_some() || now >= next_read {
                #[cfg(feature = "sample")]
                let began = Instant::now();
                let mut read = early_read.unwrap_or_else(|| matcher.read(&srgb_img));
                #[cfg(feature = "sample")]
                book.log_read(&read, began.elapsed());
                if read.known() == 0 && Instant::now() >= next_wide {
                    next_wide = Instant::now() + RETRY;
                    if let Some(found) = matcher.widen(&srgb_img, wide_slot) {
                        read = found;
                        #[cfg(feature = "sample")]
                        book.log("放宽后认出来了");
                    }
                    wide_slot = (wide_slot + 1) % 3;
                }
                #[cfg(feature = "sample")]
                book.offer(&read, &srgb_img, crop);
                let (reported, changed) = feed_team(
                    &mut steady,
                    &mut matcher,
                    &mut watcher,
                    &read,
                    Instant::now(),
                );
                if changed {
                    pace.boosted = false;
                }
                if let Some(seen) = reported {
                    #[cfg(feature = "sample")]
                    book.log(&format!("报出去 {}人 {}", seen.len(), seen.display()));
                    tell(EyeEvent::Team(Some(seen)));
                }
                #[cfg(feature = "sample")]
                if let Some(cur) = steady.team.filter(|t| t.len() <= 2) {
                    if read.matches_squad(cur) {
                        book.offer_few(cur.len(), &srgb_img, crop);
                    }
                }
                next_read = Instant::now() + steady.pause(&read);
            }
            strip = None;
            let after_now = Instant::now();
            let boost = pace.on_result(after_now, tick_out.can_boost, tick_out.settled_ok);
            if is_fast(&aim, &steady, &matcher) {
                if boost || matches!(pace.next(after_now), PaceAction::Ask) {
                    if let Some(p) = plugin.lock().unwrap().as_mut() {
                        p.ask(part);
                        pace.on_ask(after_now);
                    }
                }
            } else {
                pace.reset();
            }
            continue;
        }

        let Some(crop) = strip.as_ref().filter(|_| now >= next_read) else {
            continue;
        };
        #[cfg(feature = "sample")]
        let began = Instant::now();
        let img = gray(crop);
        let mut read = matcher.read(&img);
        #[cfg(feature = "sample")]
        book.log_read(&read, began.elapsed());
        if read.known() == 0 && Instant::now() >= next_wide {
            next_wide = Instant::now() + RETRY;
            if let Some(found) = matcher.widen(&img, wide_slot) {
                read = found;
                #[cfg(feature = "sample")]
                book.log("放宽后认出来了");
            }
            wide_slot = (wide_slot + 1) % 3;
        }
        #[cfg(feature = "sample")]
        book.offer(&read, &img, crop);
        let (reported, _) = feed_team(
            &mut steady,
            &mut matcher,
            &mut watcher,
            &read,
            Instant::now(),
        );
        if let Some(seen) = reported {
            #[cfg(feature = "sample")]
            book.log(&format!("报出去 {}人 {}", seen.len(), seen.display()));
            tell(EyeEvent::Team(Some(seen)));
        }
        #[cfg(feature = "sample")]
        if let Some(cur) = steady.team.filter(|t| t.len() <= 2) {
            if read.matches_squad(cur) {
                book.offer_few(cur.len(), &img, crop);
            }
        }
        next_read = Instant::now() + steady.pause(&read);
        strip = None;
    }
}
/// 只进试玩版：有人认不准时、手柄界面时存队伍栏小图，用来补头像的大小；顺便记认队、切人与消失日志
#[cfg(feature = "sample")]
mod sample {
    use super::{each, fit, pq, GapKind, GapReport};
    use crate::{
        face::{Gray, Reading, LAYOUT, STRIP_H, STRIP_W},
        plug::Crop,
    };
    use std::{
        fs,
        io::Write,
        path::PathBuf,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    const LIMIT: usize = 120;
    const GONE_LIMIT: usize = 40;
    const DUO_LIMIT: usize = 20;

    pub struct Book {
        dir: PathBuf,
        count: usize,
        last: Option<(Vec<f32>, Instant)>,
        gone_count: usize,
        gone_last: Option<Instant>,
        solo_count: usize,
        duo_count: usize,
        duo_last: Option<(Vec<f32>, Instant)>,
    }

    fn now() -> u128 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis())
    }

    /// 4x4 合一，只用来比画面变没变
    fn small(img: &Gray) -> Vec<f32> {
        (0..img.h / 4)
            .flat_map(|y| (0..img.w / 4).map(move |x| (x, y)))
            .map(|(x, y)| {
                let row = |j: usize| &img.px[(y * 4 + j) * img.w + x * 4..][..4];
                (0..4).flat_map(row).sum::<f32>() / 16.0
            })
            .collect()
    }

    /// 24 位位图，自下而上
    fn bmp(w: usize, h: usize, rgb: &[Vec<f32>; 3]) -> Vec<u8> {
        let row = (w * 3 + 3) & !3;
        let mut out = Vec::with_capacity(54 + row * h);
        out.extend_from_slice(b"BM");
        for v in [(54 + row * h) as u32, 0, 54, 40, w as u32, h as u32] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&[1, 0, 24, 0]);
        for v in [0, (row * h) as u32, 2835, 2835, 0, 0] {
            out.extend_from_slice(&u32::to_le_bytes(v));
        }
        for y in (0..h).rev() {
            for x in 0..w {
                for c in [2, 1, 0] {
                    out.push(rgb[c][y * w + x].round().clamp(0.0, 255.0) as u8);
                }
            }
            out.resize(out.len() + row - w * 3, 0);
        }
        out
    }

    fn channels(c: &Crop) -> [Vec<f32>; 3] {
        [0, 1, 2].map(|i| fit(each(c, |p| pq(p[i])), c.w, c.h))
    }
    impl Book {
        pub fn open(dir: PathBuf) -> Book {
            let _ = fs::create_dir_all(&dir);
            // 连以前存的一起数；单人/双人 -duo-strip.bmp 和原来的名额分开算
            let (mut count, mut gone_count, mut solo_count, mut duo_count) = (0, 0, 0, 0);
            if let Ok(d) = fs::read_dir(&dir) {
                for name in d
                    .filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                {
                    if name.ends_with("-few-strip.bmp") {
                        count += 1;
                    } else if name.contains("-gone-") {
                        gone_count += 1;
                    } else if name.ends_with("-1-duo-strip.bmp") {
                        solo_count += 1;
                    } else if name.ends_with("-2-duo-strip.bmp") {
                        duo_count += 1;
                    }
                }
            }
            Book {
                dir,
                count,
                last: None,
                gone_count,
                gone_last: None,
                solo_count,
                duo_count,
                duo_last: None,
            }
        }

        pub fn log(&self, line: &str) {
            let file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.dir.join("log.txt"));
            if let Ok(mut f) = file {
                let _ = writeln!(f, "{} {line}", now());
            }
        }

        pub fn log_read(&self, r: &Reading, took: Duration) {
            let status = match r.full_squad() {
                Some(s) => format!("认出 {}人", s.len()),
                None => "没认出".to_string(),
            };
            let detail = if let Some(duo) = r.pad_duo {
                duo.map(|s| {
                    format!(
                        "{} {:.2}（第二 {} {:.2}）",
                        s.name, s.score, s.second, s.second_score
                    )
                })
                .join(" / ")
            } else {
                r.slots
                    .map(|s| {
                        format!(
                            "{} {:.2}（第二 {} {:.2}）",
                            s.name, s.score, s.second, s.second_score
                        )
                    })
                    .join(" / ")
            };
            self.log(&format!(
                "插件 {} {} {}，{:.1} 毫秒",
                LAYOUT[r.layout],
                status,
                detail,
                took.as_secs_f64() * 1000.0
            ));
        }

        /// 看得见队伍栏但有人认不准，或者是手柄界面，才存；和上一张差不多的不存
        pub fn offer(&mut self, r: &Reading, img: &Gray, c: &Crop) {
            let odd = r.known() > 0 && (r.full_squad().is_none() || r.layout == 0);
            if !odd || self.count >= LIMIT {
                return;
            }
            let shrunk = small(img);
            let same = self.last.as_ref().is_some_and(|(old, at)| {
                let moved = old
                    .iter()
                    .zip(&shrunk)
                    .filter(|(a, b)| (**a - **b).abs() > 24.0)
                    .count() as f32
                    / shrunk.len() as f32;
                moved < 0.08 || at.elapsed() < Duration::from_millis(1500)
            });
            if same {
                return;
            }
            self.last = Some((shrunk, Instant::now()));
            let _ = fs::write(
                self.dir.join(format!("{}-few-strip.bmp", now())),
                bmp(STRIP_W, STRIP_H, &channels(c)),
            );
            self.count += 1;
        }

        /// 认出单人、双人时各存最多 20 张小图，文件名结尾 -duo-strip.bmp，和原来的名额分开算
        pub fn offer_few(&mut self, team_len: usize, img: &Gray, c: &Crop) {
            let counter = match team_len {
                1 => &mut self.solo_count,
                2 => &mut self.duo_count,
                _ => return,
            };
            if *counter >= DUO_LIMIT {
                return;
            }
            let shrunk = small(img);
            let same = self.duo_last.as_ref().is_some_and(|(old, at)| {
                let moved = old
                    .iter()
                    .zip(&shrunk)
                    .filter(|(a, b)| (**a - **b).abs() > 24.0)
                    .count() as f32
                    / shrunk.len() as f32;
                moved < 0.08 || at.elapsed() < Duration::from_millis(1500)
            });
            if same {
                return;
            }
            self.duo_last = Some((shrunk, Instant::now()));
            let _ = fs::write(
                self.dir.join(format!("{}-{team_len}-duo-strip.bmp", now())),
                bmp(STRIP_W, STRIP_H, &channels(c)),
            );
            *counter += 1;
        }

        pub fn log_switch(
            &self,
            slot: u8,
            scores: [f32; 3],
            team_len: usize,
            dt: Option<f32>,
            wait: Duration,
        ) {
            let dt_str = dt.map_or_else(|| "无".into(), |v| format!("{v:.2} 秒"));
            let wait_str = format!("{:.0} 毫秒", wait.as_secs_f64() * 1000.0);
            let icon_str = if team_len == 2 {
                format!("{:.2}/{:.2}", scores[0], scores[1])
            } else {
                format!("{:.2}/{:.2}/{:.2}", scores[0], scores[1], scores[2])
            };
            self.log(&format!(
                "切人 {} 号（{}人），圆标 {}，站场 {}，取图 {}",
                slot, team_len, icon_str, dt_str, wait_str
            ));
        }

        pub fn log_gap(&self, r: &GapReport) {
            let what = match r.kind {
                Some(GapKind::Restart) => "重开",
                Some(GapKind::Suspect) => "可疑",
                None => "不报",
            };
            self.log(&format!(
                "消失 {:.1} 秒，黑 {} 拍，最长定住 {:.1} 秒，缓动 {:.1} 秒，断档 {:.2} 秒，结论 {}",
                r.gone, r.black, r.hold, r.drift, r.stall, what
            ));
        }

        /// 消失期间每秒最多存一张小图，文件名带 -gone-，单独限 40 张
        pub fn offer_gone(&mut self, c: &Crop) {
            if self.gone_count >= GONE_LIMIT {
                return;
            }
            if self
                .gone_last
                .is_some_and(|at| at.elapsed() < Duration::from_secs(1))
            {
                return;
            }
            self.gone_last = Some(Instant::now());
            let _ = fs::write(
                self.dir.join(format!("{}-gone-strip.bmp", now())),
                bmp(STRIP_W, STRIP_H, &channels(c)),
            );
            self.gone_count += 1;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::plug::{RGBA8, SCRGB, SRGB};

    #[test]
    fn looks_only_when_all_five_hold() {
        let fronts = [Front::Game, Front::Overlay, Front::Main, Front::Other];
        let area = Area {
            x: 5,
            y: 6,
            w: 1600,
            h: 900,
        };
        let mut yes = 0;
        for bits in 0..16 {
            for front in fronts {
                let (auto, live, found, plug) =
                    (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0, bits & 8 != 0);
                let env = Env {
                    live,
                    found,
                    front,
                    plug,
                    area,
                    back: (2560, 1600),
                    ..Default::default()
                };
                let got = sight(&env, auto, 9);
                let want = auto && live && found && front == Front::Game && plug;
                assert_eq!(got.is_some(), want, "{auto} {env:?}");
                if let Some(s) = got {
                    assert_eq!(s.hwnd, 9, "ADR-020 仅在连接插件时取图");
                    assert_eq!((s.area.w, s.area.h), (2560, 1600));
                    yes += 1;
                }
            }
        }
        assert_eq!(yes, 1);
    }

    fn after(s: f32) -> Instant {
        static START: OnceLock<Instant> = OnceLock::new();
        *START.get_or_init(Instant::now) + Duration::from_secs_f32(s)
    }

    const ABC: crate::face::Team = ["xin", "rover", "suisui"];

    fn seen3(a: [Option<&'static str>; 3]) -> Seen {
        Seen::three(a)
    }

    #[test]
    fn a_team_needs_two_matching_reads() {
        let team = |t| Reading::fake(t, [true; 3]);
        let none = Reading::fake(ABC, [false; 3]);
        let b = ["rover", "xin", "suisui"];
        let mut s = Steady::default();
        let mut feed = |r: &Reading| s.feed(r, after(0.0));
        assert_eq!(feed(&team(ABC)), None);
        assert_eq!(feed(&none), None, "中间认不出，重新数");
        assert_eq!(feed(&team(ABC)), None);
        assert_eq!(feed(&team(ABC)), Some(seen3(ABC.map(Some))));
        assert_eq!(feed(&team(ABC)), None, "没变就不再说");
        assert_eq!(feed(&none), None, "认不出保持原样");
        assert_eq!(s.pause(&team(ABC)), LATER);
        assert_eq!(s.pause(&none), IDLE);
        assert_eq!(s.pause(&team(b)), SOON);
        assert_eq!(s.feed(&team(b), after(0.0)), None);
        assert_eq!(
            s.feed(&team(b), after(0.0)),
            Some(seen3(b.map(Some))),
            "换了号位也算变"
        );
        assert!(s.forget());
        assert!(!s.forget());
    }

    #[test]
    fn someone_unknown_is_told_after_three_seconds() {
        let odd = Reading::fake(["kakaluo", "rover", "suisui"], [false, true, true]);
        let want = seen3([None, Some("rover"), Some("suisui")]);
        let mut s = Steady::default();
        for t in [0.0, 1.0, 2.9] {
            assert_eq!(s.feed(&odd, after(t)), None, "{t} 秒还不说");
        }
        assert_eq!(s.feed(&odd, after(3.0)), Some(want));
        assert_eq!(s.feed(&odd, after(9.0)), None, "说过就不再说");

        // 队伍栏没了又回来，重新数，但同样的话不说第二遍
        s.feed(&Reading::fake(ABC, [false; 3]), after(10.0));
        assert_eq!(s.feed(&odd, after(11.0)), None);
        assert_eq!(s.feed(&odd, after(15.0)), None);

        // 后来认全了照样说；认全之后须队伍栏整个消失满 6 秒，再有人认不准才说
        let full = Reading::fake(ABC, [true; 3]);
        s.feed(&full, after(16.0));
        assert_eq!(s.feed(&full, after(17.0)), Some(seen3(ABC.map(Some))));
        let none = Reading::fake(ABC, [false; 3]);
        s.feed(&none, after(18.0));
        s.feed(&none, after(24.0));
        assert_eq!(s.feed(&odd, after(25.0)), None);
        assert_eq!(s.feed(&odd, after(28.0)), Some(want));
    }

    #[test]
    fn unknown_needs_six_seconds_gone_after_full_team() {
        let full = Reading::fake(ABC, [true; 3]);
        let none = Reading::fake(ABC, [false; 3]);
        let odd = Reading::fake(["kakaluo", "rover", "suisui"], [false, true, true]);
        let want = seen3([None, Some("rover"), Some("suisui")]);
        let mut s = Steady::default();
        s.feed(&full, after(0.0));
        assert_eq!(s.feed(&full, after(1.0)), Some(seen3(ABC.map(Some))));

        // 没消失过，被别的面板盖住：持续多久都不报
        for t in [2.0, 4.0, 8.0, 15.0] {
            assert_eq!(s.feed(&odd, after(t)), None, "{t} 秒不应报");
        }
        // 消失不到 6 秒：不报
        s.feed(&none, after(20.0));
        s.feed(&none, after(25.9));
        for t in [26.0, 29.0, 35.0] {
            assert_eq!(s.feed(&odd, after(t)), None, "消失 5.9 秒不应报");
        }
        // 消失 4 秒被非全空打断，再消失 3 秒（不连续）：不报
        s.feed(&none, after(40.0));
        s.feed(&none, after(44.0));
        s.feed(&odd, after(45.0));
        s.feed(&none, after(46.0));
        s.feed(&none, after(49.0));
        for t in [50.0, 54.0] {
            assert_eq!(s.feed(&odd, after(t)), None, "中断后不应累加");
        }
        // 连续消失满 6 秒后，有人认不准满 3 秒才报
        s.feed(&none, after(60.0));
        s.feed(&none, after(66.0));
        assert_eq!(s.feed(&odd, after(67.0)), None);
        assert_eq!(s.feed(&odd, after(69.9)), None);
        assert_eq!(s.feed(&odd, after(70.0)), Some(want));
    }

    #[test]
    fn seeing_team_again_resets_six_second_timer() {
        let full = Reading::fake(ABC, [true; 3]);
        let none = Reading::fake(ABC, [false; 3]);
        let dim = Reading::fake(ABC, [false, true, true]);
        let odd = Reading::fake(["kakaluo", "rover", "suisui"], [false, true, true]);

        // 满 6 秒后又认出整队：重新算
        let mut s = Steady::default();
        s.feed(&full, after(0.0));
        s.feed(&full, after(1.0));
        s.feed(&none, after(2.0));
        s.feed(&none, after(8.0));
        s.feed(&full, after(9.0));
        assert_eq!(s.feed(&odd, after(10.0)), None);
        assert_eq!(s.feed(&odd, after(14.0)), None);

        // 满 6 秒后认不准的那位最像的仍是原来的人：也重新算
        let mut s = Steady::default();
        s.feed(&full, after(0.0));
        s.feed(&full, after(1.0));
        s.feed(&none, after(2.0));
        s.feed(&none, after(8.0));
        s.feed(&dim, after(9.0));
        assert_eq!(s.feed(&odd, after(10.0)), None);
        assert_eq!(s.feed(&odd, after(14.0)), None);
    }

    #[test]
    fn new_full_team_switches_without_six_second_wait() {
        let full = Reading::fake(ABC, [true; 3]);
        let other = ["aimisi", "linnai", "moning"];
        let full2 = Reading::fake(other, [true; 3]);
        let mut s = Steady::default();
        s.feed(&full, after(0.0));
        assert_eq!(s.feed(&full, after(1.0)), Some(seen3(ABC.map(Some))));
        assert_eq!(s.feed(&full2, after(2.0)), None);
        assert_eq!(s.feed(&full2, after(3.0)), Some(seen3(other.map(Some))));
    }

    #[test]
    fn recovering_original_team_after_unknown_reports_again() {
        let full = Reading::fake(ABC, [true; 3]);
        let none = Reading::fake(ABC, [false; 3]);
        let odd = Reading::fake(["kakaluo", "rover", "suisui"], [false, true, true]);
        let dim = Reading::fake(ABC, [false, true, true]);
        let mut s = Steady::default();
        s.feed(&full, after(0.0));
        assert_eq!(s.feed(&full, after(1.0)), Some(seen3(ABC.map(Some))));
        s.feed(&none, after(2.0));
        s.feed(&none, after(8.0));
        s.feed(&odd, after(9.0));
        assert_eq!(
            s.feed(&odd, after(12.0)),
            Some(seen3([None, Some("rover"), Some("suisui")]))
        );
        // 连续两次都最像原队才重报；中间断了不算
        assert_eq!(s.feed(&dim, after(13.0)), None);
        assert_eq!(s.feed(&none, after(14.0)), None);
        assert_eq!(s.feed(&dim, after(15.0)), None);
        assert_eq!(s.feed(&dim, after(16.0)), Some(seen3(ABC.map(Some))));
        // 重报过就不再报
        assert_eq!(s.feed(&dim, after(17.0)), None);
        assert_eq!(s.feed(&dim, after(18.0)), None);
    }

    #[test]
    fn restart_resets_gone_progress_but_keeps_six_second_flag() {
        let full = Reading::fake(ABC, [true; 3]);
        let none = Reading::fake(ABC, [false; 3]);
        let odd = Reading::fake(["kakaluo", "rover", "suisui"], [false, true, true]);
        let want = seen3([None, Some("rover"), Some("suisui")]);

        // 还没满 6 秒切出去再回来：消失时间从头数
        let mut s = Steady::default();
        s.feed(&full, after(0.0));
        s.feed(&full, after(1.0));
        s.feed(&none, after(2.0));
        s.feed(&none, after(6.0));
        s.restart();
        s.feed(&none, after(7.0));
        s.feed(&none, after(10.0));
        assert_eq!(s.feed(&odd, after(11.0)), None);
        assert_eq!(s.feed(&odd, after(15.0)), None);

        // 已经满 6 秒切出去再回来：结论保留
        let mut s = Steady::default();
        s.feed(&full, after(0.0));
        s.feed(&full, after(1.0));
        s.feed(&none, after(2.0));
        s.feed(&none, after(8.0));
        s.restart();
        assert_eq!(s.feed(&odd, after(10.0)), None);
        assert_eq!(s.feed(&odd, after(13.0)), Some(want));
    }

    #[test]
    fn a_dimmed_teammate_is_not_a_new_team() {
        let mut s = Steady::default();
        let full = Reading::fake(ABC, [true; 3]);
        s.feed(&full, after(0.0));
        s.feed(&full, after(1.0));
        // 第一位认不准了，但最像的还是原来的人
        let dim = Reading::fake(ABC, [false, true, true]);
        for t in 2..20 {
            assert_eq!(s.feed(&dim, after(t as f32)), None);
        }
    }

    #[test]
    fn reads_that_complete_each_other_count_as_a_team() {
        let mut s = Steady::default();
        let left = Reading::fake(["xin", "rover", "zhezhi"], [true, true, false]);
        let right = Reading::fake(["zhezhi", "rover", "suisui"], [false, true, true]);
        s.feed(&left, after(0.0));
        s.feed(&right, after(2.0));
        assert_eq!(s.feed(&left, after(4.0)), Some(seen3(ABC.map(Some))));

        // 前后认准的人不一样：正在换人，重新数。
        // 唯一例外（T-M4E-1 4.2.4）：other 恰好像键鼠双人，3 秒时先不报“有人没认出”，满 10 秒没凑够再照旧报
        let mut s = Steady::default();
        s.feed(&left, after(0.0));
        let other = Reading::fake(["chun", "rover", "zhezhi"], [true, true, false]);
        assert_eq!(s.feed(&other, after(3.5)), None);
        assert_eq!(s.feed(&other, after(6.5)), None);
        assert_eq!(
            s.feed(&other, after(13.5)),
            Some(seen3([Some("chun"), Some("rover"), None]))
        );
    }

    #[test]
    fn finds_the_party_bar_at_any_size() {
        let at = |w, h| party(Area { x: 0, y: 0, w, h });
        assert_eq!(at(1920, 1080), (1690, 140, 200, 440));
        assert_eq!(at(3840, 2160), (3380, 280, 400, 880));
        assert_eq!(at(2560, 1600), (2253, 187, 267, 587), "16:10 也从顶边算");
        assert_eq!(at(3440, 1440), (3133, 187, 267, 587));
    }

    #[test]
    fn half_floats_and_the_pq_curve() {
        assert_eq!(half(0x3C00), 1.0);
        assert_eq!(half(0xC000), -2.0);
        assert_eq!(half(0), 0.0);
        // 80 尼特约 0.4858，203 尼特约 0.5807
        assert!((pq(1.0) - 0.4858 * 255.0).abs() < 1.0, "{}", pq(1.0));
        assert!((pq(203.0 / 80.0) - 0.5807 * 255.0).abs() < 1.0);
        assert!(pq(0.0) < 10.0 && pq(1000.0) > 254.0);
        assert!((from_pq(0.5807) - 203.0 / 80.0).abs() < 0.01);
        // 普通屏曲线：203 尼特对应 255，更亮的顺着往上不截断
        assert!(
            (srgb(203.0 / 80.0) - 255.0).abs() < 1.0,
            "{}",
            srgb(203.0 / 80.0)
        );
        assert!(srgb(0.0) < 1.0 && srgb(125.0) > 1000.0);
    }

    /// 同一块颜色，不管插件给的是哪种格式，换出来的明暗要一样
    #[test]
    fn every_pixel_format_gives_the_same_gray() {
        let flat = |px: &[u8], kind, space| {
            let c = Crop {
                data: px.repeat(20 * 44),
                w: 20,
                h: 44,
                kind,
                space,
                wait: Duration::ZERO,
            };
            let g = gray(&c);
            assert_eq!(
                (g.w, g.h, g.px.len()),
                (STRIP_W, STRIP_H, STRIP_W * STRIP_H)
            );
            g.px[STRIP_W * 7 + 9]
        };
        // 203 尼特的白：scRGB 2.5375，HDR10 的 PQ 码 0.5807，普通屏曲线下都是 255
        let code = (0.5807f64 * 1023.0).round() as u32;
        let ten = |r: u32, g: u32, b: u32| (r | g << 10 | b << 20 | 3 << 30).to_le_bytes();
        let white = flat(&ten(code, code, code), RGB10, HDR10);
        let h = 0x4113u16.to_le_bytes(); // 2.537
        let same = flat(&[h[0], h[1], h[0], h[1], h[0], h[1], 0, 0x3C], HALF, SCRGB);
        assert!((white - same).abs() < 1.0, "{white} {same}");
        assert!((white - 255.0).abs() < 1.0, "{white}");

        // 普通屏：橙色 (240, 120, 30)，红绿蓝摆放的次序不能弄反
        let rgba = flat(&[240, 120, 30, 255], RGBA8, SRGB);
        let bgra = flat(&[30, 120, 240, 255], BGRA8, SRGB);
        let ten = flat(&ten(963, 481, 120), RGB10, SRGB);
        let y = 0.2126 * from_srgb(240.0 / 255.0)
            + 0.7152 * from_srgb(120.0 / 255.0)
            + 0.0722 * from_srgb(30.0 / 255.0);
        for v in [rgba, bgra, ten] {
            assert!((v - srgb(y as f32)).abs() < 1.0, "{rgba} {bgra} {ten}");
        }
        let red = flat(&[255, 0, 0, 255], RGBA8, SRGB);
        let blue = flat(&[0, 0, 255, 255], RGBA8, SRGB);
        assert!(red > blue + 10.0);
    }

    fn root(p: &str) -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join(p)
    }

    fn load_pq_png(path: &std::path::Path, pad_offset: bool) -> Gray {
        let mut reader =
            png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()))
                .read_info()
                .unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        if !pad_offset {
            assert_eq!((info.width, info.height), (STRIP_W as u32, STRIP_H as u32));
            return Gray {
                w: STRIP_W,
                h: STRIP_H,
                px: buf[..STRIP_W * STRIP_H]
                    .iter()
                    .map(|&v| f32::from(v))
                    .collect(),
            };
        }
        let ch = info.color_type.samples();
        let mut px = vec![0.0f32; STRIP_W * STRIP_H];
        for y in 0..STRIP_H {
            for x in 0..STRIP_W {
                let sx = (x as i32).clamp(0, info.width as i32 - 1) as usize;
                let sy = (y as i32 - 20).clamp(0, info.height as i32 - 1) as usize;
                let p = &buf[(sy * info.width as usize + sx) * ch..];
                px[y * STRIP_W + x] =
                    0.299 * f32::from(p[0]) + 0.587 * f32::from(p[1]) + 0.114 * f32::from(p[2]);
            }
        }
        Gray {
            w: STRIP_W,
            h: STRIP_H,
            px,
        }
    }

    /// 3 张 black 判黑，其余 33 张不判黑
    #[test]
    fn black_frame_detection_matches_all_36_reference_shots() {
        let (mut total, mut blacks, mut wrong) = (0, 0, Vec::new());
        for dir in [
            "_collab/reference/party-live",
            "_collab/reference/party-live-pad",
        ] {
            for f in std::fs::read_dir(root(dir)).unwrap() {
                let path = f.unwrap().path();
                let name = path.file_stem().unwrap().to_string_lossy().into_owned();
                let want = name.starts_with("black_");
                if want {
                    blacks += 1;
                }
                let img = load_pq_png(&path, false);
                let got = is_black(&img);
                if got != want {
                    wrong.push(format!(
                        "{name}: got {got}, want {want}, top={:.1}",
                        top_bright(&img)
                    ));
                }
                total += 1;
            }
        }
        for name in ["party-pad.png", "party-pad-hdr.png"] {
            let img = load_pq_png(&root("_collab/reference").join(name), true);
            if is_black(&img) {
                wrong.push(format!("{name}: 误判为黑"));
            }
            total += 1;
        }
        assert_eq!(total, 36);
        assert_eq!(blacks, 3);
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    fn pattern_cell(seed: usize) -> Vec<f32> {
        // 带梯度的非纯色 50x110 画面（99% 与 1% 差约 160，远大于 FLAT=20）
        (0..50 * 110)
            .map(|i| {
                let (x, y) = (i % 50, i / 50);
                (((x * 3 + y + seed * 37) % 180) + 30) as f32
            })
            .collect()
    }

    fn flat_cell(v: f32) -> Vec<f32> {
        vec![v; 50 * 110]
    }

    /// 第 4 节第 4、5 条每句一例：连两次才算、拿不准跳过不清零、脸不在了清零、看清 vs 切人、站场秒数与三次置空
    #[test]
    fn field_confirmation_and_stay_duration_rules() {
        let mut w = Watcher::default();
        let step = |w: &mut Watcher, t: f32, faces: usize, slot: Option<u8>| {
            w.tick(faces, slot, 120.0, || pattern_cell(0), after(t), || false)
        };

        // 第一次：只一拍不算，连续两次才算，是“看清”（moved=false）且站场秒数为空
        assert_eq!(step(&mut w, 0.0, 3, Some(1)).field, None);
        assert_eq!(
            step(&mut w, 0.1, 3, Some(1)).field,
            Some(FieldInfo {
                slot: 1,
                moved: false,
                dt: None
            })
        );
        // 持续在场不重复上报
        assert_eq!(step(&mut w, 0.2, 3, Some(1)).field, None);

        // 切到 2 号，中间夹一拍拿不准：跳过不清零，站场秒数 = 两次确定之间（2.3 - 0.1 = 2.2）
        assert_eq!(step(&mut w, 2.1, 3, Some(2)).field, None);
        assert_eq!(step(&mut w, 2.2, 3, None).field, None, "拿不准跳过不清零");
        let f2 = step(&mut w, 2.3, 3, Some(2))
            .field
            .expect("应确定切到 2 号");
        assert_eq!(f2.slot, 2);
        assert!(f2.moved, "换了人是切人");
        assert!(
            (f2.dt.unwrap() - 2.2).abs() < 0.01,
            "站场秒数应约 2.2，实际 {:?}",
            f2.dt
        );

        // 脸不在了（< 2 张）清零候选：之前单拍 3 号不算，回来后单拍 3 号也不算，连两拍才算
        assert_eq!(step(&mut w, 3.0, 3, Some(3)).field, None);
        assert_eq!(step(&mut w, 3.1, 1, None).field, None, "脸不在了清零");
        assert_eq!(
            step(&mut w, 3.2, 3, Some(3)).field,
            None,
            "被清零后需重新连两次"
        );
        let f3 = step(&mut w, 3.3, 3, Some(3))
            .field
            .expect("连两次确定 3 号");
        assert_eq!(f3.slot, 3);
        assert!(f3.moved);
        assert!((f3.dt.unwrap() - 1.0).abs() < 0.01);

        // 脸短暂不在（非消失）后回来还是同一人：报“看清”（moved=false）
        assert_eq!(step(&mut w, 4.0, 1, None).field, None);
        assert_eq!(step(&mut w, 4.1, 3, Some(3)).field, None);
        let f3_again = step(&mut w, 4.2, 3, Some(3)).field.expect("同一人是看清");
        assert_eq!(f3_again.slot, 3);
        assert!(!f3_again.moved, "和上次确定的是同一人就是看清");

        // 队伍栏消失过之后的那一次，站场秒数为空
        step(&mut w, 5.0, 0, None);
        step(&mut w, 5.1, 0, None);
        assert_eq!(
            step(&mut w, 5.2, 3, Some(1)).field,
            None,
            "回来第 1 拍还不算"
        );
        let after_gap = step(&mut w, 5.3, 3, Some(1));
        assert!(after_gap.gap.is_some());
        assert_eq!(
            after_gap.field,
            Some(FieldInfo {
                slot: 1,
                moved: true,
                dt: None
            }),
            "消失过之后的那一次站场秒数为空"
        );

        // 之后再切人，又有正常站场秒数
        assert_eq!(step(&mut w, 6.2, 3, Some(2)).field, None);
        let f_ok = step(&mut w, 6.3, 3, Some(2)).field.unwrap();
        assert!(f_ok.moved && (f_ok.dt.unwrap() - 1.0).abs() < 0.01);

        // 切出过游戏之后的那一次，站场秒数为空
        w.away();
        assert_eq!(step(&mut w, 20.0, 3, Some(3)).field, None);
        assert_eq!(
            step(&mut w, 20.1, 3, Some(3)).field,
            Some(FieldInfo {
                slot: 3,
                moved: true,
                dt: None
            }),
            "切出游戏后那一次站场秒数为空"
        );
    }

    /// party-gap/ 五段录像样本，按 gap-rule.py 的三种交图方式各换 3 个起始时刻（共 45 项）。
    /// matrix 两段的加载图一直在动（B-045）。各再分回来还是同一个人、换了人两种（B-053，共 90 项）
    #[test]
    fn gap_rule_matches_party_gap_recordings() {
        for name in ["ult", "retry", "reenter", "matrix-retry", "matrix-reenter"] {
            let dir = root("_collab/reference/party-gap");
            let meta: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(dir.join(format!("{name}.json"))).unwrap(),
            )
            .unwrap();
            let cols = meta["cols"].as_u64().unwrap() as usize;
            let fps = meta["fps"].as_f64().unwrap();
            let step = (fps * 0.1).round() as usize;
            let faces: Vec<usize> = meta["faces"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_u64().unwrap() as usize)
                .collect();
            let tops: Vec<f32> = meta["top"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_f64().unwrap() as f32)
                .collect();

            let mut reader = png::Decoder::new(std::io::BufReader::new(
                std::fs::File::open(dir.join(format!("{name}.png"))).unwrap(),
            ))
            .read_info()
            .unwrap();
            let mut buf = vec![0; reader.output_buffer_size().unwrap()];
            let info = reader.next_frame(&mut buf).unwrap();
            let img_w = info.width as usize;
            let ch = info.color_type.samples();
            let cut = |idx: usize| -> Vec<f32> {
                let (r0, c0) = ((idx / cols) * 110, (idx % cols) * 50);
                let mut out = Vec::with_capacity(50 * 110);
                for y in 0..110 {
                    for x in 0..50 {
                        let p = &buf[((r0 + y) * img_w + (c0 + x)) * ch..];
                        out.push(f32::from(p[0]));
                    }
                }
                out
            };

            let gone = faces.iter().position(|&f| f == 0).unwrap();
            let mut failures = Vec::new();
            for (keep, how, swapped) in [
                (None, "黑屏全交", false),
                (Some(1usize), "每段黑屏只交一张", false),
                (Some(0usize), "黑屏一张没交", false),
                (None, "黑屏全交、换了人", true),
                (Some(1), "每段黑屏只交一张、换了人", true),
                (Some(0), "黑屏一张没交、换了人", true),
            ] {
                let before = if swapped { 3 } else { 1 };
                let wants = if name == "ult" {
                    vec![None, Some(GapKind::Suspect)]
                } else if keep == Some(0) && !swapped {
                    vec![Some(GapKind::Suspect)]
                } else {
                    vec![Some(GapKind::Restart)]
                };
                for start in 0..step {
                    let raw: Vec<(f32, usize)> = (start..faces.len())
                        .step_by(step)
                        .map(|idx| (idx as f32 / (step as f32 / 0.1), idx))
                        .collect();
                    let ticks: Vec<(f32, usize)> = match keep {
                        None => raw,
                        Some(k) => {
                            let mut dark: Vec<bool> =
                                raw.iter().map(|&(_, idx)| tops[idx] < DARK).collect();
                            dark.push(false);
                            raw.into_iter()
                                .enumerate()
                                .filter(|&(n, _)| !dark[n] || (k > 0 && !dark[n + 1]))
                                .map(|(_, x)| x)
                                .collect()
                        }
                    };
                    let mut w = Watcher::default();
                    let mut reports = Vec::new();
                    for (t, idx) in ticks {
                        let slot = match faces[idx] {
                            0 | 1 => None,
                            _ if idx < gone => Some(before),
                            _ => Some(1),
                        };
                        let out =
                            w.tick(faces[idx], slot, tops[idx], || cut(idx), after(t), || false);
                        if let Some(rep) = out.gap {
                            reports.push(rep);
                        }
                    }
                    let ok = reports.len() == 1 && wants.contains(&reports[0].kind);
                    if !ok {
                        failures.push(format!(
                            "{name} {how} start={start}: got {reports:?}, want {wants:?}"
                        ));
                    }
                }
            }
            assert!(failures.is_empty(), "失败项：\n{}", failures.join("\n"));
        }
    }

    /// 任务单第 7 节表 ⑥：用拼出来的画面逐条补齐
    #[test]
    fn gap_rule_synthetic_table() {
        let run_case = |frames: &[(f32, Vec<f32>)], back_other_team: bool| -> Option<GapKind> {
            let mut w = Watcher::default();
            // 消失前正常在场
            w.tick(3, Some(1), 150.0, || pattern_cell(0), after(0.0), || false);
            w.tick(3, Some(1), 150.0, || pattern_cell(0), after(0.1), || false);
            let mut t = 0.2f32;
            for (top, cell) in frames {
                let o = w.tick(0, None, *top, || cell.clone(), after(t), || false);
                assert!(o.gap.is_none());
                t += 0.1;
            }
            // 回来：第 1 拍不报，第 2 拍下结论（或若换队则不报）
            let back_faces = if back_other_team { 2 } else { 3 };
            let o1 = w.tick(
                back_faces,
                Some(1),
                150.0,
                || pattern_cell(0),
                after(t),
                || back_other_team,
            );
            assert!(o1.gap.is_none());
            t += 0.1;
            let o2 = w.tick(
                back_faces,
                Some(1),
                150.0,
                || pattern_cell(0),
                after(t),
                || back_other_team,
            );
            o2.gap.and_then(|r| r.kind)
        };

        let moving = |n: usize, start: usize| -> Vec<(f32, Vec<f32>)> {
            (0..n).map(|i| (150.0, pattern_cell(start + i))).collect()
        };
        let black =
            |n: usize| -> Vec<(f32, Vec<f32>)> { (0..n).map(|_| (5.0, flat_cell(5.0))).collect() };
        let still = |n: usize, seed: usize| -> Vec<(f32, Vec<f32>)> {
            (0..n).map(|_| (150.0, pattern_cell(seed))).collect()
        };
        let white = |n: usize| -> Vec<(f32, Vec<f32>)> {
            (0..n).map(|_| (250.0, flat_cell(250.0))).collect()
        };

        // 1. 画面一直在动，4 秒 -> 不报
        assert_eq!(run_case(&moving(40, 1), false), None, "动 4 秒");
        // 2. 一直在动，中间黑 1 拍 / 黑 5 拍 / 有一拍纯白 -> 可疑 / 可疑 / 不报
        let mut c = moving(10, 1);
        c.extend(black(1));
        c.extend(moving(10, 20));
        assert_eq!(run_case(&c, false), Some(GapKind::Suspect), "动中黑 1 拍");
        let mut c = moving(10, 1);
        c.extend(black(5));
        c.extend(moving(10, 20));
        assert_eq!(run_case(&c, false), Some(GapKind::Suspect), "动中黑 5 拍");
        let mut c = moving(10, 1);
        c.extend(white(1));
        c.extend(moving(10, 20));
        assert_eq!(run_case(&c, false), None, "动中白 1 拍");
        // 3. 黑 1 拍，后面定住 3 秒 -> 重开（ADR-017：只黑 1 拍需定住满 1.5 秒）
        let mut c = black(1);
        c.extend(still(31, 99));
        assert_eq!(
            run_case(&c, false),
            Some(GapKind::Restart),
            "黑 1 拍后定住 3 秒"
        );
        // 3b. 黑 1 拍后定住 1.4 秒 / 1.6 秒 -> 可疑 / 重开
        let mut c = black(1);
        c.extend(still(15, 99)); // 15 拍 = 跨度 1.4 秒
        assert_eq!(
            run_case(&c, false),
            Some(GapKind::Suspect),
            "黑 1 拍后定住 1.4 秒"
        );
        let mut c = black(1);
        c.extend(still(17, 99)); // 17 拍 = 跨度 1.6 秒
        assert_eq!(
            run_case(&c, false),
            Some(GapKind::Restart),
            "黑 1 拍后定住 1.6 秒"
        );
        // 3c. 先定住 3 秒、再黑 1 拍、马上回来 -> 可疑（头一次黑清零前面的定住）
        let mut c = still(31, 99);
        c.extend(black(1));
        assert_eq!(
            run_case(&c, false),
            Some(GapKind::Suspect),
            "先定住 3 秒再黑 1 拍马上回来"
        );
        // 4. 黑 3 拍，后面定住 0.9 秒 / 1.1 秒 -> 可疑 / 重开
        let mut c = black(3);
        c.extend(still(10, 99)); // 10 拍 = 跨度 0.9 秒
        assert_eq!(
            run_case(&c, false),
            Some(GapKind::Suspect),
            "黑 3 拍后定住 0.9 秒"
        );
        let mut c = black(3);
        c.extend(still(12, 99)); // 12 拍 = 跨度 1.1 秒
        assert_eq!(
            run_case(&c, false),
            Some(GapKind::Restart),
            "黑 3 拍后定住 1.1 秒"
        );
        // 5. 黑 3 拍，后面整屏白 3 秒 / 一直黑 3 秒 -> 可疑 / 可疑
        let mut c = black(3);
        c.extend(white(31));
        assert_eq!(
            run_case(&c, false),
            Some(GapKind::Suspect),
            "黑 3 拍后整屏白 3 秒"
        );
        let mut c = black(3);
        c.extend(black(31));
        assert_eq!(
            run_case(&c, false),
            Some(GapKind::Suspect),
            "黑 3 拍后一直黑 3 秒"
        );
        // 6. 黑 3 拍，后面定住 2 秒，中间有 1 拍不一样 -> 重开
        let mut c = black(3);
        c.extend(still(10, 99));
        c.push((150.0, pattern_cell(777)));
        c.extend(still(10, 99));
        assert_eq!(
            run_case(&c, false),
            Some(GapKind::Restart),
            "黑 3 拍后定住 2 秒中间 1 拍不一样"
        );
        // 7. 没黑过，定住 3 秒 / 定住 8 秒 -> 不报 / 可疑
        assert_eq!(run_case(&still(30, 99), false), None, "没黑过定住 3 秒");
        assert_eq!(
            run_case(&still(80, 99), false),
            Some(GapKind::Suspect),
            "没黑过定住 8 秒"
        );
        // 7b. 加载图一直有小块在挪（和哪一拍比都有约 10% 的格子变）：黑 3 拍后 1.4 / 1.6 秒，黑 1 拍后 1.7 / 1.9 秒
        let drifting = |n: usize| -> Vec<(f32, Vec<f32>)> {
            (0..n)
                .map(|i| {
                    let mut c = pattern_cell(99);
                    c.iter_mut()
                        .skip(i % 20)
                        .step_by(20)
                        .for_each(|v| *v += 30.0);
                    (150.0, c)
                })
                .collect()
        };
        for (blacks, ticks, want) in [
            (3, 15, GapKind::Suspect),
            (3, 17, GapKind::Restart),
            (1, 18, GapKind::Suspect),
            (1, 20, GapKind::Restart),
        ] {
            let mut c = black(blacks);
            c.extend(drifting(ticks));
            assert_eq!(
                run_case(&c, false),
                Some(want),
                "黑 {blacks} 拍后缓动 {ticks} 拍"
            );
        }
        assert_eq!(run_case(&drifting(40), false), None, "没黑过缓动 4 秒");
        // 8. 黑 3 拍又定住 3 秒，回来是别的队 -> 只报队伍（不报 gap）
        let mut c = black(3);
        c.extend(still(31, 99));
        assert_eq!(run_case(&c, true), None, "回来是别的队不报 gap");

        // 9. 没黑过、断档 0.5 秒、定住 1.6 秒 -> 可疑；切出游戏不算断档 -> 不报
        let run_timed =
            |frames: &[(f32, f32, Vec<f32>)], away_at: Option<usize>| -> Option<GapKind> {
                let mut w = Watcher::default();
                w.tick(3, Some(1), 150.0, || pattern_cell(0), after(0.0), || false);
                w.tick(3, Some(1), 150.0, || pattern_cell(0), after(0.1), || false);
                for (i, (t, top, cell)) in frames.iter().enumerate() {
                    if away_at == Some(i) {
                        w.away();
                    }
                    let o = w.tick(0, None, *top, || cell.clone(), after(*t), || false);
                    assert!(o.gap.is_none());
                }
                let last_t = frames.last().map_or(0.1, |x| x.0);
                let o1 = w.tick(
                    3,
                    Some(1),
                    150.0,
                    || pattern_cell(0),
                    after(last_t + 0.1),
                    || false,
                );
                assert!(o1.gap.is_none());
                let o2 = w.tick(
                    3,
                    Some(1),
                    150.0,
                    || pattern_cell(0),
                    after(last_t + 0.2),
                    || false,
                );
                o2.gap.and_then(|r| r.kind)
            };
        let stalled_still: Vec<(f32, f32, Vec<f32>)> = (0..17)
            .map(|i| (0.6 + i as f32 * 0.1, 150.0, pattern_cell(99)))
            .collect(); // 第一拍距 0.1 为 0.5 秒断档，随后定住 1.6 秒
        assert_eq!(
            run_timed(&stalled_still, None),
            Some(GapKind::Suspect),
            "没黑过断档 0.5 秒定住 1.6 秒"
        );
        assert_eq!(
            run_timed(&stalled_still, Some(0)),
            None,
            "切出游戏造成的间隔不算断档"
        );
    }

    /// 按 (几张脸, 号位, 画面, 拍数) 每 0.1 秒喂一拍，记下每拍报了什么
    fn play(w: &mut Watcher, parts: &[(usize, Option<u8>, Vec<f32>, usize)]) -> Vec<TickOut> {
        let mut outs = Vec::new();
        for (faces, slot, cell, n) in parts {
            for _ in 0..*n {
                let t = after(outs.len() as f32 * 0.1);
                let top = if *faces == 0 && cell[0] < DARK {
                    5.0
                } else {
                    150.0
                };
                outs.push(w.tick(*faces, *slot, top, || cell.clone(), t, || false));
            }
        }
        outs
    }

    /// B-051：放大招时队伍栏消失，回来还是同一个人，站场要接着消失前的算；
    /// 只算动画后那一点会被当成临时切人，退回这个人的上一段
    #[test]
    fn stay_carries_over_an_ultimate_animation() {
        let on = |s: u8, n: usize| (3, Some(s), pattern_cell(0), n);
        let moving = |n: usize| -> Vec<(usize, Option<u8>, Vec<f32>, usize)> {
            (0..n).map(|i| (0, None, pattern_cell(i + 1), 1)).collect()
        };
        let last_dt = |outs: &[TickOut]| outs.iter().rev().find_map(|o| o.field).unwrap();

        // 在场 5 秒、动画 3 秒、回来 0.5 秒后切走：约 8.5 秒
        let mut parts = vec![on(1, 50)];
        parts.extend(moving(30));
        parts.extend([on(1, 5), on(2, 2)]);
        let outs = play(&mut Watcher::default(), &parts);
        let f = last_dt(&outs);
        assert!(f.slot == 2 && f.moved, "{f:?}");
        assert!((f.dt.unwrap() - 8.5).abs() < 0.11, "动画也算站场 {f:?}");

        // 连放两次动画，中间没来得及看清是谁：照样接着算
        let mut parts = vec![on(1, 50)];
        parts.extend(moving(10));
        parts.push((3, None, pattern_cell(0), 3));
        parts.extend(moving(10));
        parts.extend([on(1, 5), on(2, 2)]);
        let f = last_dt(&play(&mut Watcher::default(), &parts));
        assert!((f.dt.unwrap() - 7.8).abs() < 0.11, "两次动画 {f:?}");

        // 回来换了人：新上场的人从头算
        let mut parts = vec![on(1, 50)];
        parts.extend(moving(30));
        parts.extend([on(2, 10), on(3, 2)]);
        let f = last_dt(&play(&mut Watcher::default(), &parts));
        assert!(
            f.slot == 3 && (f.dt.unwrap() - 0.9).abs() < 0.21,
            "换了人 {f:?}"
        );

        // 判了重开：同一个人也从头算
        let parts = [
            on(1, 50),
            (0, None, flat_cell(5.0), 3),
            (0, None, pattern_cell(99), 25),
            on(1, 10),
            on(2, 2),
        ];
        let outs = play(&mut Watcher::default(), &parts);
        assert!(outs
            .iter()
            .any(|o| o.gap.is_some_and(|g| g.kind == Some(GapKind::Restart))));
        let f = last_dt(&outs);
        assert!((f.dt.unwrap() - 0.9).abs() < 0.21, "重开 {f:?}");

        // 切出过游戏：不接着算
        let mut w = Watcher::default();
        play(&mut w, &[on(1, 50), (0, None, pattern_cell(1), 1)]);
        w.away();
        let outs = play(&mut w, &[on(1, 10), on(2, 2)]);
        assert!(last_dt(&outs).dt.is_none_or(|d| d < 1.2), "切出过游戏");
    }

    /// B-053：一拍黑都没看到，但画面定住够久、回来又换了人，就是重开。没换人和开菜单分不开，照旧
    #[test]
    fn still_picture_and_someone_else_back_is_a_restart() {
        let on = |s: Option<u8>, n: usize| (3, s, pattern_cell(0), n);
        let still = |n: usize| (0, None, pattern_cell(99), n);
        let kinds = |parts: &[(usize, Option<u8>, Vec<f32>, usize)]| -> Vec<Option<GapKind>> {
            let outs = play(&mut Watcher::default(), parts);
            for o in &outs {
                if o.gap.is_some_and(|g| g.kind == Some(GapKind::Restart)) {
                    assert!(o.field.is_some_and(|f| f.moved && f.dt.is_none()), "{o:?}");
                }
            }
            outs.iter().filter_map(|o| o.gap).map(|g| g.kind).collect()
        };
        let restart = Some(GapKind::Restart);
        assert_eq!(
            kinds(&[on(Some(3), 9), still(26), on(Some(1), 5)]),
            [restart]
        );
        // 回来后过几拍才看清是谁：先照旧规则说，看清了再报重开
        let late = |n: usize| kinds(&[on(Some(3), 9), still(26), on(None, n), on(Some(1), 5)]);
        assert_eq!(late(4), [None, restart]);
        assert_eq!(late(20), [None], "隔太久，是后来自己切的");
        // 开菜单 3 秒再关掉，人没换；之后再切人也不算
        assert_eq!(
            kinds(&[on(Some(3), 9), still(30), on(Some(3), 4), on(Some(1), 5)]),
            [None]
        );
        // 定住不够久
        assert_eq!(kinds(&[on(Some(3), 9), still(14), on(Some(1), 5)]), [None]);
        // 动画一直在动，放完就换人
        let mut parts = vec![on(Some(3), 9)];
        parts.extend((0..30).map(|i| (0, None, pattern_cell(i + 1), 1)));
        parts.push(on(Some(1), 5));
        assert_eq!(kinds(&parts), [None]);
    }

    /// 闪回 0.07 秒：带节奏器模拟任何起始时刻都只算一次消失、不误补看
    #[test]
    fn flashback_70ms_never_splits_gap_at_any_start_offset() {
        for deliver_ms in [10u64, 30, 50] {
            for start_ms in 0..100u64 {
                let mut w = Watcher::default();
                let mut pace = PlugPace::default();
                let mut reports = Vec::new();
                let mut boosted_in_gap = false;
                let mut t = Duration::from_millis(start_ms);
                let end = Duration::from_millis(4200);
                let mut ready_at: Option<Duration> = None;

                // 时间轴：0..500ms 1号在场；500..3500ms 消失（600..1100ms 黑屏，1200..3500ms 定住），
                // 中间 1500..1570ms 闪回 0.07 秒（故意给 3 张脸、2 号位测试是否误触发补看）；3500ms 起真回来
                let sample_at = |at: Duration| -> (usize, Option<u8>, f32, Vec<f32>) {
                    let ms = at.as_millis() as u64;
                    if ms < 500 {
                        (3, Some(1), 150.0, pattern_cell(0))
                    } else if (1500..1570).contains(&ms) {
                        (3, Some(2), 150.0, pattern_cell(5))
                    } else if ms < 3500 {
                        if (600..1100).contains(&ms) {
                            (0, None, 5.0, flat_cell(5.0))
                        } else {
                            (0, None, 150.0, pattern_cell(99))
                        }
                    } else {
                        (3, Some(1), 150.0, pattern_cell(0))
                    }
                };

                while t <= end {
                    let now = after(t.as_secs_f32());
                    if let Some(ra) = ready_at.filter(|&ra| t >= ra) {
                        let _ = ra;
                        ready_at = None;
                        let (faces, slot, top, cell) = sample_at(t);
                        let was_in_gap = w.gap.is_some();
                        let out = w.tick(faces, slot, top, || cell, now, || false);
                        if let Some(rep) = out.gap {
                            reports.push(rep);
                        }
                        let boost = pace.on_result(now, out.can_boost, out.settled_ok);
                        if boost && (was_in_gap || out.in_gap || out.gap.is_some()) {
                            boosted_in_gap = true;
                        }
                        if boost || matches!(pace.next(now), PaceAction::Ask) {
                            pace.on_ask(now);
                            ready_at = Some(t + Duration::from_millis(deliver_ms));
                        }
                    } else if matches!(pace.next(now), PaceAction::Ask) {
                        pace.on_ask(now);
                        ready_at = Some(t + Duration::from_millis(deliver_ms));
                    }
                    match pace.next(now) {
                        PaceAction::Ask => t += Duration::from_millis(1),
                        PaceAction::Wait(d) => t += d.max(Duration::from_millis(1)),
                    }
                }
                assert!(
                    !boosted_in_gap,
                    "deliver={deliver_ms}ms start={start_ms}ms 消失期间或刚回来不许补看"
                );
                assert_eq!(
                    reports.len(),
                    1,
                    "deliver={deliver_ms}ms start={start_ms}ms 闪回 0.07 秒只应算一次消失，实际 {reports:?}"
                );
                assert_eq!(reports[0].kind, Some(GapKind::Restart));
            }
        }
    }

    /// 节奏单测：静止 1 秒 <=10 次且非等图不空转；切人只多 1 次；消失期间不多问；号位来回抖不连补
    #[test]
    fn plug_pace_rules_cover_idle_switch_gap_and_jitter() {
        fn sim(
            deliver_ms: u64,
            dur_ms: u64,
            mut feed: impl FnMut(u64, usize) -> (usize, Option<u8>, f32, Vec<f32>),
        ) -> (usize, usize, Duration, Option<u64>, Vec<FieldInfo>) {
            let mut w = Watcher::default();
            let mut pace = PlugPace::default();
            // 先预热确定 1 号在场
            w.tick(3, Some(1), 150.0, || pattern_cell(0), after(0.0), || false);
            let init = w.tick(3, Some(1), 150.0, || pattern_cell(0), after(0.1), || false);
            assert_eq!(init.field.map(|f| f.slot), Some(1));

            let base_ms = 200u64;
            let mut t_ms = base_ms;
            let end_ms = base_ms + dur_ms;
            let mut ready_at: Option<u64> = None;
            let (mut asks, mut boosts, mut seq) = (0usize, 0usize, 0usize);
            let mut max_wait = Duration::ZERO;
            let mut first_field_ms = None;
            let mut fields = Vec::new();

            while t_ms < end_ms {
                let now = after(t_ms as f32 / 1000.0);
                if ready_at.is_some_and(|ra| t_ms >= ra) {
                    ready_at = None;
                    let (faces, slot, top, cell) = feed(t_ms - base_ms, seq);
                    seq += 1;
                    let out = w.tick(faces, slot, top, || cell, now, || false);
                    if let Some(f) = out.field {
                        if first_field_ms.is_none() {
                            first_field_ms = Some(t_ms - base_ms);
                        }
                        fields.push(f);
                    }
                    let boost = pace.on_result(now, out.can_boost, out.settled_ok);
                    if boost {
                        boosts += 1;
                    }
                    if boost || matches!(pace.next(now), PaceAction::Ask) {
                        pace.on_ask(now);
                        asks += 1;
                        ready_at = Some(t_ms + deliver_ms);
                    }
                } else if matches!(pace.next(now), PaceAction::Ask) {
                    pace.on_ask(now);
                    asks += 1;
                    ready_at = Some(t_ms + deliver_ms);
                }
                match pace.next(now) {
                    PaceAction::Ask => t_ms += 1,
                    PaceAction::Wait(d) => {
                        max_wait = max_wait.max(d);
                        t_ms += (d.as_millis() as u64).max(1);
                    }
                }
            }
            (asks, boosts, max_wait, first_field_ms, fields)
        }

        // 1. 静止 1 秒：问不超过 10 次，且没在等图时一次睡到位（> POLL_STEP）
        let (idle_asks, idle_boosts, idle_wait, _, _) =
            sim(30, 1000, |_, _| (3, Some(1), 150.0, pattern_cell(0)));
        assert!(idle_asks <= 10, "静止 1 秒应 <=10 次，实际 {idle_asks}");
        assert_eq!(idle_boosts, 0);
        assert!(
            idle_wait >= Duration::from_millis(60),
            "没在等图时不许空转，最大单次等待应约 70ms，实际 {idle_wait:?}"
        );

        // 2. 切人只多 1 次，且补看拿不准回到平时节奏
        let (sw_asks, sw_boosts, _, sw_at, sw_fields) = sim(30, 1000, |ms, _| {
            let slot = if ms >= 210 { Some(2) } else { Some(1) };
            (3, slot, 150.0, pattern_cell(0))
        });
        assert_eq!(sw_boosts, 1, "单次切人只补看 1 次");
        assert!(
            sw_asks <= idle_asks + 1 && sw_asks <= 11,
            "切人 1 秒问次只应多 1 次，静止 {idle_asks} 切人 {sw_asks}"
        );
        assert_eq!(sw_fields.len(), 1);
        assert_eq!(sw_fields[0].slot, 2);
        assert!(
            sw_at.unwrap() < 300,
            "补看应立刻触发不等 100ms，确认时刻 {:?}",
            sw_at
        );

        // 2b. 补看那次拿不准 -> 回到平时节奏，不连补，下一拍确认
        let (uncertain_asks, uncertain_boosts, _, _, uncertain_fields) =
            sim(30, 1000, |ms, seq| {
                if ms < 210 {
                    (3, Some(1), 150.0, pattern_cell(0))
                } else if seq == 3 {
                    (3, Some(2), 150.0, pattern_cell(0))
                } else if seq == 4 {
                    (3, None, 150.0, pattern_cell(0)) // 补看那次拿不准
                } else {
                    (3, Some(2), 150.0, pattern_cell(0))
                }
            });
        assert_eq!(uncertain_boosts, 1, "补看拿不准也不再补");
        assert!(uncertain_asks <= 11);
        assert_eq!(uncertain_fields.len(), 1);

        // 3. 消失期间（含刚回来换号位）不多问
        let (gap_asks, gap_boosts, _, _, _) = sim(30, 1000, |ms, _| {
            if ms < 100 {
                (3, Some(1), 150.0, pattern_cell(0))
            } else if ms < 800 {
                (0, None, 5.0, flat_cell(5.0))
            } else {
                // 刚回来直接是 2 号
                (3, Some(2), 150.0, pattern_cell(0))
            }
        });
        assert_eq!(gap_boosts, 0, "消失期间与刚回来不许补看");
        assert!(gap_asks <= 10, "消失期间不多问，实际 {gap_asks}");

        // 4. 号位来回抖也不会连着补（2/3 来回抖、2/1 来回抖、2/None/3/None 抖）
        for (label, pattern) in [
            ("2/3 抖", &[Some(2), Some(3)][..]),
            ("2/1 抖", &[Some(2), Some(1)][..]),
            ("2/None/3/None 抖", &[Some(2), None, Some(3), None][..]),
        ] {
            let (j_asks, j_boosts, _, _, _) = sim(30, 1000, |_, seq| {
                (3, pattern[seq % pattern.len()], 150.0, pattern_cell(0))
            });
            assert_eq!(j_boosts, 1, "{label} 1 秒内只应补 1 次，实际 {j_boosts}");
            assert!(j_asks <= 11, "{label} 1 秒内问次应 <=11，实际 {j_asks}");
        }

        // 5. 切出游戏、监视线程还没发现时，循环每一圈都要歇满一拍，不许空转；回来后照常能问
        let mut pace = PlugPace::default();
        pace.on_ask(after(0.0));
        let mut now = after(0.03);
        for lap in 1..=3 {
            pace.leave(now);
            assert_eq!(
                pace.next(now),
                PaceAction::Wait(FAST_TICK),
                "切出游戏后第 {lap} 圈不许空转"
            );
            now += FAST_TICK;
        }
        assert_eq!(pace.next(now), PaceAction::Ask, "歇够了就能再问");
    }

    /// NIT 4：有人没认出、随后认回原队，报过队伍后下一次确定要重报一次在场号位（moved 按原规则算）
    #[test]
    fn nit4_reemits_field_after_same_team_reported_again() {
        let full = Reading::fake(ABC, [true; 3]);
        let none = Reading::fake(ABC, [false; 3]);
        let odd = Reading::fake(["kakaluo", "rover", "suisui"], [false, true, true]);
        let mut s = Steady::default();
        let mut w = Watcher::default();

        // 1. 认全原队并确定 1 号在场
        assert_eq!(s.feed(&full, after(0.0)), None);
        let prev = s.team;
        assert_eq!(s.feed(&full, after(1.0)), Some(seen3(ABC.map(Some))));
        w.on_team_reported(s.team != prev);
        assert_eq!(
            w.tick(3, Some(1), 150.0, || pattern_cell(0), after(1.1), || false)
                .field,
            None
        );
        let f0 = w
            .tick(3, Some(1), 150.0, || pattern_cell(0), after(1.2), || false)
            .field
            .expect("首次确定 1 号");
        assert_eq!(f0.slot, 1);
        assert!(!f0.moved);

        // 2. 消失满 6 秒后持续 3 秒有人没认出 -> 报出带 None 的队伍（steady.team 仍是原队）
        let prev = s.team;
        assert_eq!(s.feed(&none, after(2.0)), None);
        assert_eq!(s.feed(&none, after(8.0)), None);
        assert_eq!(s.feed(&odd, after(9.0)), None);
        let reported_odd = s.feed(&odd, after(12.0));
        assert_eq!(
            reported_odd,
            Some(seen3([None, Some("rover"), Some("suisui")]))
        );
        assert_eq!(s.team, prev);
        w.on_team_reported(s.team != prev);

        // 3. 随后连续两次认回原队 -> 再报原队（steady.team 仍未变），下一次确定必须重报 1 号且 moved=false
        let prev = s.team;
        assert_eq!(s.feed(&full, after(13.0)), None);
        let recovered = s.feed(&full, after(14.0));
        assert_eq!(recovered, Some(seen3(ABC.map(Some))));
        assert_eq!(s.team, prev);
        w.on_team_reported(s.team != prev);

        let reemit = w
            .tick(3, Some(1), 150.0, || pattern_cell(0), after(14.1), || false)
            .field
            .expect("认回原队后下一次确定应重报在场号位");
        assert_eq!(reemit.slot, 1);
        assert!(!reemit.moved, "仍是同一人，moved 按原规则应为 false");

        // 4. 若报队后实际已切到 2 号，则重报 2 号且 moved=true
        w.on_team_reported(false);
        assert_eq!(
            w.tick(3, Some(2), 150.0, || pattern_cell(0), after(14.2), || false,)
                .field,
            None
        );
        let switched = w
            .tick(3, Some(2), 150.0, || pattern_cell(0), after(14.3), || false)
            .field
            .expect("换了人连两拍后应报 2 号");
        assert_eq!(switched.slot, 2);
        assert!(switched.moved, "换了人，moved 按原规则应为 true");
        // 5. 重报不算重新上场：1 号从 1.2 秒站到 14.3 秒，站场秒数要从头算起
        assert!(
            (switched.dt.unwrap() - 13.1).abs() < 0.01,
            "站场秒数应约 13.1，实际 {:?}",
            switched.dt
        );
    }

    /// 耗时（正式包，2560x1600 的 267x587 HDR10 块）：快看一次中位不超过 3 毫秒
    #[test]
    fn fast_look_2560x1600_within_3ms() {
        let pq_ref = load_pq_png(
            &root("_collab/reference/party-live-pad/aimisi-linnai-moning_1_065002.png"),
            false,
        );
        let (_, _, w, h) = party(Area {
            x: 0,
            y: 0,
            w: 2560,
            h: 1600,
        });
        let (w, h) = (w as usize, h as usize);
        assert_eq!((w, h), (267, 587));
        let mut data = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            let sy = (y * STRIP_H / h).min(STRIP_H - 1);
            for x in 0..w {
                let sx = (x * STRIP_W / w).min(STRIP_W - 1);
                let code = ((pq_ref.px[sy * STRIP_W + sx] / 255.0) * 1023.0).round() as u32;
                let px = code | (code << 10) | (code << 20) | (3 << 30);
                data.extend_from_slice(&px.to_le_bytes());
            }
        }
        let crop = Crop {
            data,
            w,
            h,
            kind: RGB10,
            space: HDR10,
            wait: Duration::ZERO,
        };
        let mut matcher = Matcher::default();
        let srgb0 = gray(&crop);
        assert_eq!(
            matcher.read(&srgb0).team,
            Some(["aimisi", "linnai", "moning"])
        );
        // 预热查表与模板
        let pq0 = pq_gray(&crop);
        let sr0 = pq_to_srgb_gray(&pq0);
        let (faces0, slot0, _) = matcher.field(&sr0, &pq0);
        assert!(
            faces0 >= 2 && slot0 == Some(1),
            "预热失败 faces={faces0} slot={slot0:?}"
        );

        let mut times = Vec::with_capacity(11);
        for _ in 0..11 {
            let t0 = Instant::now();
            let pq_img = pq_gray(&crop);
            let srgb_img = pq_to_srgb_gray(&pq_img);
            let (faces, slot, _) = matcher.field(&srgb_img, &pq_img);
            let top = top_bright(&pq_img);
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            assert!(faces >= 2 && slot == Some(1) && top >= DARK);
            times.push(ms);
        }
        times.sort_by(f64::total_cmp);
        let median = times[times.len() / 2];
        eprintln!("fast_look 2560x1600 median={median:.2}ms (all={times:.2?}, <=3ms)");
        #[cfg(not(debug_assertions))]
        assert!(median <= 3.0, "快看一次超时: {median:.2}ms");
    }

    fn make_slot(name: &'static str, score: f32, second_score: f32) -> crate::face::Slot {
        let mut s = crate::face::Slot::default();
        s.name = name;
        s.score = score;
        s.second_score = second_score;
        s
    }

    fn make_reading(layout: usize, slots: [crate::face::Slot; 3]) -> Reading {
        let names = slots.map(|s| person(s.name));
        let ok = slots.iter().all(|s| s.sure())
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

    /// 任务单 5.2：reads.tsv 全部 3275 次实机读数按时间喂给 Steady：
    /// 标 3 的部分 0 次误报单人/双人；标 1、2 的 4 段每段在 8 秒内报出（第 4 段是同一单人队手柄切键鼠，连续流中不重报，独立段同样在 8 秒内报出）
    #[test]
    fn reads_tsv_replay_zero_false_few_and_all_four_segments_fast() {
        let text = std::fs::read_to_string(root("_collab/reference/party-few/reads.tsv")).unwrap();
        let rows: Vec<(f64, usize, usize, Reading)> = text
            .lines()
            .map(|line| {
                let v: Vec<&str> = line.split('\t').collect();
                let t = v[0].parse::<f64>().unwrap() / 1000.0;
                let layout = if v[1] == "pad" { 0 } else { 1 };
                let real = v[11].parse::<usize>().unwrap();
                let mk = |i: usize| {
                    let name: &'static str = Box::leak(v[i].to_string().into_boxed_str());
                    make_slot(name, v[i + 1].parse().unwrap(), v[i + 2].parse().unwrap())
                };
                (t, layout, real, make_reading(layout, [mk(2), mk(5), mk(8)]))
            })
            .collect();
        assert_eq!(rows.len(), 3275);

        let origin = Instant::now();
        let at = |sec: f64| origin + Duration::from_secs_f64(sec);

        // 1) 全程连续回放
        let mut s = Steady::default();
        let mut real3_reads = 0usize;
        let mut wrong_few_on_3 = Vec::new();
        let mut continuous_hits: Vec<(usize, usize, f64)> = Vec::new();
        let mut seg_start: Option<(usize, usize, f64)> = None;
        for &(t, layout, real, ref r) in &rows {
            if real == 3 {
                real3_reads += 1;
            }
            if real == 1 || real == 2 {
                if seg_start.is_none_or(|(sr, sl, _)| sr != real || sl != layout) {
                    seg_start = Some((real, layout, t));
                }
            } else {
                seg_start = None;
            }
            if let Some(seen) = s.feed(r, at(t)) {
                if seen.len() < 3 {
                    if real == 3 {
                        wrong_few_on_3.push((t, seen));
                    } else if let Some((sr, sl, t0)) = seg_start {
                        continuous_hits.push((sr, sl, t - t0));
                    }
                }
            }
        }
        assert_eq!(real3_reads, 2992);
        assert!(
            wrong_few_on_3.is_empty(),
            "三人队期间误报单/双人: {wrong_few_on_3:?}"
        );
        // 连续流里：第 1 段 pad 1人、第 2 段 key 2人、第 3 段 pad 1人 均报出且 <= 8 秒；
        // 第 4 段 key 1人 是同一单人队 xin 从手柄换键鼠，按 4.2.5 不重报
        assert_eq!(
            continuous_hits.len(),
            3,
            "连续流应报 3 次（第 4 段同队切键鼠不重报）: {continuous_hits:?}"
        );
        assert_eq!(
            continuous_hits
                .iter()
                .map(|&(r, l, _)| (r, l))
                .collect::<Vec<_>>(),
            vec![(1, 0), (2, 1), (1, 0)]
        );
        for &(_, _, dt) in &continuous_hits {
            assert!(dt <= 8.0, "报出耗时超过 8 秒: {dt:.2}s");
        }

        // 2) 标 1、2 的 4 个有效段（连续 >= 4 秒的段）各自从空状态喂给 Steady，每段均须在 8 秒内报出
        let mut segs: Vec<(usize, usize, usize, usize)> = Vec::new();
        for (i, &(_, layout, real, _)) in rows.iter().enumerate() {
            if real == 1 || real == 2 {
                if let Some(last) = segs
                    .last_mut()
                    .filter(|s| s.0 == real && s.1 == layout && s.3 + 1 == i)
                {
                    last.3 = i;
                } else {
                    segs.push((real, layout, i, i));
                }
            }
        }
        let main_segs: Vec<_> = segs
            .into_iter()
            .filter(|&(_, _, a, b)| rows[b].0 - rows[a].0 >= 4.0)
            .collect();
        assert_eq!(main_segs.len(), 4, "应正好 4 段单/双人: {main_segs:?}");
        let mut seg_results = Vec::new();
        for &(real, layout, a, b) in &main_segs {
            let mut st = Steady::default();
            let t0 = rows[a].0;
            let mut got_dt = None;
            for &(t, _, _, ref r) in &rows[a..=b] {
                if let Some(seen) = st.feed(r, at(t)) {
                    if seen.len() == real {
                        got_dt = Some(t - t0);
                        break;
                    }
                }
            }
            let dt = got_dt.unwrap_or_else(|| panic!("段 real={real} layout={layout} 未报出"));
            assert!(
                dt <= 8.0,
                "段 real={real} layout={layout} 超过 8 秒: {dt:.2}s"
            );
            seg_results.push((real, layout, dt));
        }
        eprintln!("reads.tsv 4 segments (real, layout, sec): {seg_results:.2?}");
    }

    /// 任务单 5.4：反例全拦住（只认准第 3 格、分数不变 30 秒、手柄只认准第 1 格、三人队倒下一位变灰）
    #[test]
    fn few_negative_cases_never_report_solo_or_duo() {
        // 1. 只认准第 3 格（键鼠与手柄），30 秒不断变化空位分数 -> 绝不报单人/双人
        for layout in [0, 1] {
            let mut s = Steady::default();
            for step in 0..60 {
                let v = 0.15 + (step % 4) as f32 * 0.05;
                let r = make_reading(
                    layout,
                    [
                        make_slot("taoqi", v, 0.1),
                        make_slot("youhu", v + 0.03, 0.1),
                        make_slot("xin", 0.78, 0.2),
                    ],
                );
                if let Some(seen) = s.feed(&r, after(step as f32 * 0.5)) {
                    assert_eq!(seen.len(), 3, "只认准第 3 格不许报单/双人: {seen:?}");
                }
            }
        }

        // 2. 符合键鼠单人形状但空位分数一直不变：30 秒不报单人队；且“有人没认出”推迟到 10 秒才报
        {
            let mut s = Steady::default();
            let r = make_reading(
                1,
                [
                    make_slot("xin", 0.80, 0.2),
                    make_slot("taoqi", 0.20, 0.15),
                    make_slot("youhu", 0.22, 0.15),
                ],
            );
            let mut doubt_at = None;
            for step in 0..61 {
                let t = step as f32 * 0.5;
                if let Some(seen) = s.feed(&r, after(t)) {
                    assert_eq!(seen.len(), 3, "分数不变不许报单人队: {seen:?}");
                    doubt_at = Some(t);
                }
            }
            assert_eq!(
                doubt_at,
                Some(10.0),
                "正在凑单人证据时应在满 10 秒才报未认出"
            );
        }

        // 3. 手柄只认准第 1 格（即使空位分数不断变）：绝不报单人队
        {
            let mut s = Steady::default();
            for step in 0..30 {
                let v = 0.15 + (step % 4) as f32 * 0.05;
                let r = make_reading(
                    0,
                    [
                        make_slot("xin", 0.80, 0.2),
                        make_slot("taoqi", v, 0.1),
                        make_slot("youhu", v + 0.02, 0.1),
                    ],
                );
                if let Some(seen) = s.feed(&r, after(step as f32 * 0.5)) {
                    assert_eq!(seen.len(), 3, "手柄只认准第 1 格不许报单人队: {seen:?}");
                }
            }
        }

        // 4. 三人队倒下一位变灰（第 3 位分数跌到 0.30 且波动，但最像的还是原来的人）：绝不报双人或未认出
        {
            let mut s = Steady::default();
            let full = Reading::fake(ABC, [true; 3]);
            assert_eq!(s.feed(&full, after(0.0)), None);
            assert_eq!(s.feed(&full, after(0.5)), Some(seen3(ABC.map(Some))));
            // 即使先消失 6 秒再出现倒下变灰的三人队，也不报双人
            let none = Reading::fake(ABC, [false; 3]);
            s.feed(&none, after(1.0));
            s.feed(&none, after(7.5));
            for step in 0..20 {
                let v = 0.18 + (step % 4) as f32 * 0.05;
                let dim = make_reading(
                    1,
                    [
                        make_slot("xin", 0.80, 0.2),
                        make_slot("rover_f", 0.82, 0.2),
                        make_slot("suisui", v, 0.1),
                    ],
                );
                assert_eq!(
                    s.feed(&dim, after(8.0 + step as f32 * 0.5)),
                    None,
                    "三人队倒下一位变灰不应误报"
                );
            }
        }
    }

    /// 任务单 5.5 & 4.4 & B-032：短消失下三人/双人/单人互切畅通、仍守 4 秒与 3 次变化门槛、同队切布局不重报与 JSON 长度
    #[test]
    fn team_switches_between_three_two_one_and_json_lengths() {
        let full3 = Reading::fake(ABC, [true; 3]);
        let none = Reading::fake(ABC, [false; 3]);
        let solo_key = |step: usize, who: &'static str| {
            let v = 0.15 + (step % 4) as f32 * 0.05;
            make_reading(
                1,
                [
                    make_slot(who, 0.80, 0.2),
                    make_slot("taoqi", v, 0.1),
                    make_slot("youhu", v + 0.03, 0.1),
                ],
            )
        };
        let duo_key = |step: usize| {
            let v = 0.15 + (step % 4) as f32 * 0.05;
            make_reading(
                1,
                [
                    make_slot("xin", 0.80, 0.2),
                    make_slot("rover_f", 0.82, 0.2),
                    make_slot("youhu", v, 0.1),
                ],
            )
        };

        // 1) 三人 -> 单人：未满 6 秒也可切，但须凑够 4 秒 + 3 次变化才报长度为 1
        let mut s = Steady::default();
        s.feed(&full3, after(0.0));
        let rep3 = s.feed(&full3, after(0.5)).unwrap();
        assert_eq!(
            serde_json::to_value(rep3).unwrap(),
            serde_json::json!(["xin", "rover", "suisui"])
        );
        // 短消失 2 秒（未满 6 秒）
        s.feed(&none, after(1.0));
        s.feed(&none, after(2.5));
        assert!(!s.was_gone);
        let mut rep1 = None;
        for step in 0..12 {
            if let Some(seen) = s.feed(&solo_key(step, "xin"), after(3.0 + step as f32 * 0.5)) {
                assert!(step >= 8, "未满 4 秒不应提前报出单人队: step={step}");
                rep1 = Some(seen);
                break;
            }
        }
        let rep1 = rep1.expect("短消失后凑够 4 秒 + 3 次变化应认出单人队");
        assert_eq!(
            serde_json::to_value(rep1).unwrap(),
            serde_json::json!(["xin"])
        );
        assert_eq!(s.pause(&solo_key(0, "xin")), LATER);

        // 同单人队从键鼠切手柄（位置变、人没变）：不重报
        let solo_pad = make_reading(
            0,
            [
                make_slot("taoqi", 0.20, 0.1),
                make_slot("xin", 0.78, 0.2),
                make_slot("youhu", 0.22, 0.1),
            ],
        );
        assert_eq!(s.feed(&solo_pad, after(12.0)), None);
        assert_eq!(s.pause(&solo_pad), LATER);

        // 2) 单人 -> 三人：未满 6 秒（含 0 秒直切）连续两次认全即报三人
        assert_eq!(s.feed(&full3, after(13.0)), None);
        assert_eq!(
            s.feed(&full3, after(13.5)),
            Some(seen3(ABC.map(Some))),
            "单人短消失/直切后连续两次认全应报三人"
        );

        // 3) 认出双人后 -> 短消失 2 秒变单人：凑够 4 秒 + 3 次变化报长度为 1
        let mut s2 = Steady::default();
        let mut rep2 = None;
        for step in 0..12 {
            if let Some(seen) = s2.feed(&duo_key(step), after(step as f32 * 0.5)) {
                rep2 = Some(seen);
                break;
            }
        }
        let rep2 = rep2.expect("空状态应认出键鼠双人队");
        assert_eq!(
            serde_json::to_value(rep2).unwrap(),
            serde_json::json!(["xin", "rover"])
        );
        s2.feed(&none, after(10.0));
        s2.feed(&none, after(11.5));
        assert!(!s2.was_gone);
        let mut back1 = None;
        for step in 0..12 {
            if let Some(seen) = s2.feed(&solo_key(step, "xin"), after(12.0 + step as f32 * 0.5)) {
                assert!(step >= 8, "双人切单人未满 4 秒不应提前报出: step={step}");
                back1 = Some(seen);
                break;
            }
        }
        assert_eq!(
            serde_json::to_value(back1.unwrap()).unwrap(),
            serde_json::json!(["xin"])
        );

        // 4) 单人 -> 手柄双人换队：短消失 2 秒后连续两次报长度为 2
        let pad_duo = Reading {
            team: None,
            slots: [crate::face::Slot::default(); 3],
            layout: 0,
            pad_duo: Some([make_slot("aimisi", 0.8, 0.2), make_slot("linnai", 0.8, 0.2)]),
            held_few: None,
            half_skipped: false,
        };
        s2.feed(&none, after(20.0));
        s2.feed(&none, after(21.5));
        assert!(!s2.was_gone);
        assert_eq!(s2.feed(&pad_duo, after(22.0)), None);
        let rep_pad_duo = s2
            .feed(&pad_duo, after(22.5))
            .expect("短消失后手柄双人连续两次应报");
        assert_eq!(
            serde_json::to_value(rep_pad_duo).unwrap(),
            serde_json::json!(["aimisi", "linnai"])
        );
    }

    /// 任务单 5.6：单人队不进快看循环、不产生 Field/Gap；双人队切人与重开正常工作
    #[test]
    fn solo_no_follow_and_duo_switch_and_restart() {
        // 单人队：即使开着 follow 且有 anchor，is_fast 仍为 false（不进快看，不产生 Field / Gap）
        let mut s = Steady::default();
        let mut m = Matcher::default();
        let pq_solo = load_pq_png(&root("_collab/reference/party-few/xin_1_29_key.png"), false);
        let srgb_solo = pq_to_srgb_gray(&pq_solo);
        let r = m.read(&srgb_solo);
        let cand = r.few_cand().expect("应识别为键鼠单人候选");
        m.accept_anchor(&r, cand.squad);
        s.settle(cand.squad);
        let aim = Aim {
            at: None,
            keep: true,
            follow: true,
        };
        assert!(!is_fast(&aim, &s, &m), "单人队绝不进快看循环");
        assert_eq!(m.field(&srgb_solo, &pq_solo).1, None, "单人队不报在场");

        // 双人队：进快看循环，切人（1 -> 2）与重开（黑 2 拍 + 定住 1.2 秒 -> 2 张脸回来）
        let pq_duo = load_pq_png(
            &root("_collab/reference/party-few/xin-rover_1_13_key.png"),
            false,
        );
        let srgb_duo = pq_to_srgb_gray(&pq_duo);
        let mut m2 = Matcher::default();
        let r2 = m2.read(&srgb_duo);
        let cand2 = r2.few_cand().expect("应识别为键鼠双人候选");
        m2.accept_anchor(&r2, cand2.squad);
        s.settle(cand2.squad);
        assert!(is_fast(&aim, &s, &m2), "双人队应进快看循环");

        let mut w = Watcher::default();
        w.set_team_size(2);
        // 1 号在场连续 2 拍确定
        assert_eq!(
            w.tick(2, Some(1), 150.0, || pattern_cell(0), after(0.0), || false)
                .field,
            None
        );
        let f1 = w
            .tick(2, Some(1), 150.0, || pattern_cell(0), after(0.1), || false)
            .field
            .expect("双人 1 号确定");
        assert_eq!((f1.slot, f1.moved), (1, false));

        // 切到 2 号：首拍触发 can_boost，次拍报 moved=true
        let o_sw1 = w.tick(2, Some(2), 150.0, || pattern_cell(0), after(1.0), || false);
        assert!(o_sw1.can_boost && o_sw1.field.is_none());
        let f2 = w
            .tick(2, Some(2), 150.0, || pattern_cell(0), after(1.1), || false)
            .field
            .expect("双人切到 2 号");
        assert_eq!((f2.slot, f2.moved), (2, true));
        assert!((f2.dt.unwrap() - 1.0).abs() < 0.02);

        // 重开：消失（faces=0）-> 黑 3 拍 -> 定住 1.2 秒 -> 2 张脸回来（faces=2 == team_size，不误调 other_team）
        let mut called_other = false;
        assert!(
            w.tick(0, None, 5.0, || flat_cell(5.0), after(2.0), || false)
                .just_gone
        );
        w.tick(0, None, 5.0, || flat_cell(5.0), after(2.1), || false);
        w.tick(0, None, 5.0, || flat_cell(5.0), after(2.2), || false);
        for i in 0..13 {
            w.tick(
                0,
                None,
                150.0,
                || pattern_cell(77),
                after(2.3 + i as f32 * 0.1),
                || false,
            );
        }
        assert!(w
            .tick(
                2,
                Some(1),
                150.0,
                || pattern_cell(0),
                after(3.7),
                || {
                    called_other = true;
                    false
                }
            )
            .gap
            .is_none());
        let rep = w
            .tick(
                2,
                Some(1),
                150.0,
                || pattern_cell(0),
                after(3.8),
                || {
                    called_other = true;
                    false
                },
            )
            .gap
            .expect("双人重开回来第 2 拍应出结论");
        assert_eq!(rep.kind, Some(GapKind::Restart));
        assert!(!called_other, "双人 2 张脸全在原位回来不应调用 other_team");
    }

    /// R-M4E-1 BLOCKER 1：互补读数拼齐三人换队时，旧位置立即失效，首张完整帧恢复原位和在场判断且不重报队伍
    #[test]
    fn complementary_trio_invalidates_old_anchor_and_restores_field() {
        let pq_solo = load_pq_png(&root("_collab/reference/party-few/xin_1_29_key.png"), false);
        let srgb_solo = pq_to_srgb_gray(&pq_solo);
        let pq_duo = load_pq_png(
            &root("_collab/reference/party-few/xin-rover_1_13_key.png"),
            false,
        );
        let srgb_duo = pq_to_srgb_gray(&pq_duo);
        let pq_trio = load_pq_png(
            &root("_collab/reference/party-live/xin-rover-suisui_1_000.png"),
            false,
        );
        let srgb_trio = pq_to_srgb_gray(&pq_trio);
        let pq_empty = load_pq_png(&root("_collab/reference/party-live/none_0_093.png"), false);
        let srgb_empty = pq_to_srgb_gray(&pq_empty);

        let mut mask_slot3 = Gray {
            w: srgb_trio.w,
            h: srgb_trio.h,
            px: srgb_trio.px.clone(),
        };
        mask_slot3.px[310 * STRIP_W..].fill(0.0);
        let mut mask_slot1 = Gray {
            w: srgb_trio.w,
            h: srgb_trio.h,
            px: srgb_trio.px.clone(),
        };
        mask_slot1.px[..175 * STRIP_W].fill(0.0);

        let mut fresh = Matcher::default();
        assert_eq!(fresh.read(&srgb_trio).team, Some(ABC));
        let fresh_field = fresh.field(&srgb_trio, &pq_trio);
        assert_eq!((fresh_field.0, fresh_field.1), (3, Some(1)));

        let pq_trio_pad = load_pq_png(
            &root("_collab/reference/party-live-pad/aimisi-linnai-moning_1_065002.png"),
            false,
        );
        let srgb_trio_pad = pq_to_srgb_gray(&pq_trio_pad);
        let mut mask_pad_slot3 = Gray {
            w: srgb_trio_pad.w,
            h: srgb_trio_pad.h,
            px: srgb_trio_pad.px.clone(),
        };
        mask_pad_slot3.px[295 * STRIP_W..].fill(0.0);
        let mut mask_pad_slot1 = Gray {
            w: srgb_trio_pad.w,
            h: srgb_trio_pad.h,
            px: srgb_trio_pad.px.clone(),
        };
        mask_pad_slot1.px[..155 * STRIP_W].fill(0.0);

        let alm: crate::face::Team = ["aimisi", "linnai", "moning"];
        let mut fresh_pad = Matcher::default();
        assert_eq!(fresh_pad.read(&srgb_trio_pad).team, Some(alm));
        let fresh_pad_field = fresh_pad.field(&srgb_trio_pad, &pq_trio_pad);
        assert_eq!((fresh_pad_field.0, fresh_pad_field.1), (3, Some(1)));

        let aim = Aim {
            at: None,
            keep: true,
            follow: true,
        };

        // 覆盖两条路径：非快看路径（单人->互补三人）与快看路径（双人->互补不同三人）
        for (label, init_srgb, expect_init_fast, want_team, m_s3, m_s1, full_srgb, full_pq) in [
            (
                "非快看路径(单人->互补三人)",
                &srgb_solo,
                false,
                ABC,
                &mask_slot3,
                &mask_slot1,
                &srgb_trio,
                &pq_trio,
            ),
            (
                "快看路径(双人->互补三人)",
                &srgb_duo,
                true,
                alm,
                &mask_pad_slot3,
                &mask_pad_slot1,
                &srgb_trio_pad,
                &pq_trio_pad,
            ),
        ] {
            let mut m = Matcher::default();
            let mut s = Steady::default();
            let mut w = Watcher::default();
            let r0 = m.read(init_srgb);
            let cand = r0.few_cand().expect(label);
            s.settle(cand.squad);
            m.accept_anchor(&r0, cand.squad);
            w.set_team_size(cand.squad.len());
            assert_eq!(is_fast(&aim, &s, &m), expect_init_fast, "{label}");

            let step = |m: &mut Matcher,
                        s: &mut Steady,
                        w: &mut Watcher,
                        img: &Gray,
                        t: f32|
             -> Option<Seen> {
                let r = m.read(img);
                feed_team(s, m, w, &r, after(t)).0
            };

            assert_eq!(
                step(&mut m, &mut s, &mut w, &srgb_empty, 0.0),
                None,
                "{label}"
            );
            assert_eq!(
                step(&mut m, &mut s, &mut w, &srgb_empty, 6.0),
                None,
                "{label}"
            );
            assert_eq!(step(&mut m, &mut s, &mut w, m_s3, 7.0), None, "{label}");
            assert_eq!(step(&mut m, &mut s, &mut w, m_s1, 9.0), None, "{label}");
            assert_eq!(
                step(&mut m, &mut s, &mut w, m_s3, 11.0),
                Some(seen3(want_team.map(Some))),
                "{label} 11 秒互补读数应报三人"
            );
            assert!(
                !m.has_anchor() && !is_fast(&aim, &s, &m),
                "{label} 互补帧换队后旧位置应立即失效"
            );
            assert_eq!(
                m.field(full_srgb, full_pq).1,
                None,
                "{label} 尚未拿到完整帧前不应拿旧位置判在场"
            );

            // 12–15 秒连续 4 张完整图：首张即恢复原位与在场判断，且全程不重报队伍
            for t in [12.0, 13.0, 14.0, 15.0] {
                assert_eq!(
                    step(&mut m, &mut s, &mut w, full_srgb, t),
                    None,
                    "{label} {t}s 不应重报队伍"
                );
                assert!(is_fast(&aim, &s, &m), "{label} {t}s 应恢复进入快看");
                let (faces, on, _) = m.field(full_srgb, full_pq);
                assert_eq!(
                    (faces, on),
                    (3, Some(1)),
                    "{label} {t}s 应恢复三人原位与在场判断"
                );
            }
        }
    }

    /// R-M4E-1 BLOCKER 4：手柄双人隔次搜索下，主动跳过不清除首个命中也不误算消失；真实未命中照常清零；禁止换队时仍严格隔次
    #[test]
    fn pad_duo_alternating_half_search_steady_confirmation_and_blocked_switch() {
        let pq_pad = load_pq_png(
            &root("_collab/reference/party-live-pad/aimisi-linnai-moning_1_065002.png"),
            false,
        );
        let shift = (131.5f32 * 0.5).round() as usize;
        let mut shifted = vec![0.0f32; STRIP_W * STRIP_H];
        let cut = 52 + (131.5f32 * 1.85).round() as usize;
        for y in 0..cut.min(STRIP_H - shift) {
            shifted[(y + shift) * STRIP_W..(y + shift + 1) * STRIP_W]
                .copy_from_slice(&pq_pad.px[y * STRIP_W..(y + 1) * STRIP_W]);
        }
        let srgb_pad_duo = pq_to_srgb_gray(&Gray {
            w: STRIP_W,
            h: STRIP_H,
            px: shifted,
        });
        let srgb_empty = pq_to_srgb_gray(&load_pq_png(
            &root("_collab/reference/party-live/none_0_093.png"),
            false,
        ));
        let srgb_solo = pq_to_srgb_gray(&load_pq_png(
            &root("_collab/reference/party-few/xin_1_29_key.png"),
            false,
        ));

        // 1. 初次识别手柄双人：第 1 次命中 -> 第 2 次隔次跳过（不清除首命中、pause=SOON）-> 第 3 次命中即确认
        {
            let mut m = Matcher::default();
            let mut s = Steady::default();
            let r1 = m.read(&srgb_pad_duo);
            assert!(r1.pad_duo.is_some() && !r1.half_skipped);
            assert_eq!(s.feed(&r1, after(0.0)), None);
            assert_eq!(s.pause(&r1), SOON);

            let r2 = m.read(&srgb_pad_duo);
            assert!(r2.pad_duo.is_none() && r2.half_skipped);
            assert_eq!(s.feed(&r2, after(0.5)), None);
            assert_eq!(s.pause(&r2), SOON, "跳过帧等待二次确认时仍应 SOON");

            let r3 = m.read(&srgb_pad_duo);
            assert!(r3.pad_duo.is_some() && !r3.half_skipped);
            let rep = s
                .feed(&r3, after(1.0))
                .expect("隔次跳过后第 2 次实际搜索命中应确认手柄双人");
            assert_eq!(
                serde_json::to_value(rep).unwrap(),
                serde_json::json!(["aimisi", "linnai"])
            );

            // 确认后进入原位比对 5 次 -> 第 6 次回退完整识别且恰逢跳过半格：绝不误起算消失，第 7 次重新挂回原位且不重报
            m.accept_anchor(&r3, Squad::duo("aimisi", "linnai"));
            for i in 1..=5 {
                let r = m.read(&srgb_pad_duo);
                assert_eq!(
                    r.held_few,
                    Some(Squad::duo("aimisi", "linnai")),
                    "第 {i} 次应走原位"
                );
                assert_eq!(s.feed(&r, after(1.0 + i as f32 * 4.0)), None);
            }
            let r6 = m.read(&srgb_pad_duo);
            assert!(r6.held_few.is_none() && r6.pad_duo.is_none() && r6.half_skipped);
            assert_eq!(s.feed(&r6, after(25.0)), None);
            assert!(
                s.gone_since.is_none() && !s.was_gone,
                "第 6 次跳过半格不得误算消失"
            );
            let r7 = m.read(&srgb_pad_duo);
            assert!(r7.pad_duo.is_some() && !r7.half_skipped);
            assert_eq!(s.feed(&r7, after(26.0)), None, "同队复核不应重报队伍");
            assert_eq!(
                m.read(&srgb_pad_duo).held_few,
                Some(Squad::duo("aimisi", "linnai")),
                "第 7 次复核后应恢复原位省事路"
            );
        }

        // 2. 两次命中之间夹杂一次真实未命中：必须清零首命中，不可把下一次当成连续第二次
        {
            let mut m = Matcher::default();
            let mut s = Steady::default();
            let r1 = m.read(&srgb_pad_duo); // 命中 #1
            assert!(r1.pad_duo.is_some());
            assert_eq!(s.feed(&r1, after(0.0)), None);
            let r2 = m.read(&srgb_pad_duo); // 跳过
            assert!(r2.half_skipped);
            assert_eq!(s.feed(&r2, after(0.5)), None);
            let r3 = m.read(&srgb_empty); // 真实空画面未命中 -> 清零首命中
            assert!(r3.pad_duo.is_none() && !r3.half_skipped);
            assert_eq!(s.feed(&r3, after(1.0)), None);
            let r4 = m.read(&srgb_pad_duo); // 跳过
            assert!(r4.half_skipped);
            assert_eq!(s.feed(&r4, after(1.5)), None);
            let r5 = m.read(&srgb_pad_duo); // 重新算第 1 次命中，不得直接确认
            assert!(r5.pad_duo.is_some());
            assert_eq!(
                s.feed(&r5, after(2.0)),
                None,
                "中间出现真实未命中后不可一次命中就确认"
            );
            let r6 = m.read(&srgb_pad_duo); // 跳过
            assert!(r6.half_skipped);
            assert_eq!(s.feed(&r6, after(2.5)), None);
            let r7 = m.read(&srgb_pad_duo); // 连续第 2 次实际搜索命中 -> 确认
            assert!(r7.pad_duo.is_some());
            assert!(s.feed(&r7, after(3.0)).is_some());
        }

        // 3. 未消失满 6 秒从单人切到手柄双人：仍严格隔次搜索半格、跳过帧不误算消失，第 2 次实际命中即切队且后续同队不重报
        {
            let mut m = Matcher::default();
            let mut s = Steady::default();
            let rs = m.read(&srgb_solo);
            let sq = rs.few_cand().unwrap().squad;
            s.settle(sq);
            m.accept_anchor(&rs, sq);

            let mut hits = Vec::new();
            let mut switched = Vec::new();
            for i in 0..8 {
                let r = m.read(&srgb_pad_duo);
                hits.push((r.pad_duo.is_some(), r.half_skipped));
                if let Some(seen) = s.feed(&r, after(i as f32 * 1.2)) {
                    switched.push((i, serde_json::to_value(seen).unwrap()));
                }
                assert!(
                    s.gone_since.is_none() && !s.was_gone,
                    "切换及复核期间跳过半格绝不可误算消失"
                );
            }
            assert_eq!(
                switched,
                vec![(2, serde_json::json!(["aimisi", "linnai"]))],
                "单人直切手柄双人应在隔次跳过后的第 2 次实际命中确认且不重报"
            );
            assert_eq!(
                hits,
                vec![
                    (true, false),
                    (false, true),
                    (true, false),
                    (false, true),
                    (true, false),
                    (false, true),
                    (true, false),
                    (false, true),
                ],
                "切换及复核期间须严格隔次搜索半格"
            );
        }
    }

    fn after_ms(ms: u64) -> Instant {
        static START_MS: OnceLock<Instant> = OnceLock::new();
        *START_MS.get_or_init(Instant::now) + Duration::from_millis(ms)
    }

    fn b027_fixtures() -> (Gray, Gray, Gray, Gray, Gray) {
        let zero = Gray {
            w: STRIP_W,
            h: STRIP_H,
            px: vec![0.0; STRIP_W * STRIP_H],
        };
        let srgb_old = pq_to_srgb_gray(&load_pq_png(
            &root("_collab/reference/party-live/xin-rover-suisui_1_000.png"),
            false,
        ));
        let srgb_new = pq_to_srgb_gray(&load_pq_png(
            &root("_collab/reference/party-live/feixue-luosela-suisui_1_197.png"),
            false,
        ));
        let mut mask_a = Gray {
            w: srgb_new.w,
            h: srgb_new.h,
            px: srgb_new.px.clone(),
        };
        mask_a.px[..175 * STRIP_W].fill(0.0);
        let mut mask_b = Gray {
            w: srgb_new.w,
            h: srgb_new.h,
            px: srgb_new.px.clone(),
        };
        mask_b.px[177 * STRIP_W..310 * STRIP_W].fill(0.0);
        (zero, srgb_old, srgb_new, mask_a, mask_b)
    }

    fn b027_assert_masks(mask_a: &Gray, mask_b: &Gray) {
        let mut ma = Matcher::default();
        let ra = ma.read(mask_a);
        assert_eq!(
            ra.slots.map(|s| s.sure().then(|| person(s.name))),
            [None, Some("luosela"), Some("suisui")],
            "[0,175) 置零应只认准第 2、3 格"
        );
        assert!(ra.few_cand().is_none());

        let mut mb = Matcher::default();
        let rb = mb.read(mask_b);
        assert_eq!(
            rb.slots.map(|s| s.sure().then(|| person(s.name))),
            [Some("feixue"), None, Some("suisui")],
            "[177,310) 置零应只认准第 1、3 格"
        );
        assert!(rb.few_cand().is_none());
    }

    fn b027_confirm_old_trio(
        leading_zero: bool,
        zero: &Gray,
        srgb_old: &Gray,
    ) -> (Matcher, Steady, Watcher) {
        let mut m = Matcher::default();
        let mut s = Steady::default();
        let mut w = Watcher::default();
        if leading_zero {
            let r0 = m.read(zero);
            assert!(!r0.half_skipped, "乙组 0ms 首张空图应执行半格搜索");
            assert_eq!(feed_team(&mut s, &mut m, &mut w, &r0, after_ms(0)).0, None);
        }
        let r1 = m.read(srgb_old);
        assert_eq!(
            feed_team(&mut s, &mut m, &mut w, &r1, after_ms(1500)).0,
            None
        );
        let r2 = m.read(srgb_old);
        assert_eq!(
            feed_team(&mut s, &mut m, &mut w, &r2, after_ms(2100)).0,
            Some(seen3(ABC.map(Some))),
            "2100ms 应报出原三人队"
        );
        (m, s, w)
    }

    /// B-027 核心对照回归：三人换三人时，开头多一张全零图（导致消失首帧跳过半格）也必须在同一时刻报出新队
    #[test]
    fn b027_trio_switch_with_leading_blank_matches_without_blank() {
        let (zero, srgb_old, _srgb_new, mask_a, mask_b) = b027_fixtures();
        b027_assert_masks(&mask_a, &mask_b);
        let want_new = seen3([Some("feixue"), Some("luosela"), Some("suisui")]);

        let mut summary = Vec::new();
        for (label, leading_zero, expect_first_skip) in [
            ("甲组(无0ms空图)", false, false),
            ("乙组(有0ms空图)", true, true),
        ] {
            let (mut m, mut s, mut w) = b027_confirm_old_trio(leading_zero, &zero, &srgb_old);

            let mut first_half_skipped = None;
            let mut gone_at_10500 = false;
            let mut gone_at_11600 = false;
            for i in 0..7u64 {
                let t = 5000 + i * 1100;
                let r = m.read(&zero);
                if i == 0 {
                    first_half_skipped = Some(r.half_skipped);
                }
                let (rep, _) = feed_team(&mut s, &mut m, &mut w, &r, after_ms(t));
                assert_eq!(rep, None, "{label} {t}ms 全零图不应报队");
                if t == 10500 {
                    gone_at_10500 = s.was_gone;
                }
                if t == 11600 {
                    gone_at_11600 = s.was_gone;
                }
            }

            let mut reports: Vec<(u64, Seen)> = Vec::new();
            for i in 0..15u64 {
                let t = 12700 + i * 600;
                let img = if i % 2 == 0 { &mask_a } else { &mask_b };
                let r = m.read(img);
                if let (Some(rep), _) = feed_team(&mut s, &mut m, &mut w, &r, after_ms(t)) {
                    reports.push((t, rep));
                }
            }
            println!(
                "[B-027对照] {label}: first_half_skipped={:?}, was_gone@10500={gone_at_10500}, was_gone@11600={gone_at_11600}, reports={reports:?}",
                first_half_skipped
            );
            summary.push((
                label,
                expect_first_skip,
                first_half_skipped,
                gone_at_10500,
                gone_at_11600,
                reports,
            ));
        }

        for (label, expect_first_skip, first_skip, gone_10500, gone_11600, reports) in summary {
            assert_eq!(
                first_skip,
                Some(expect_first_skip),
                "{label} 5000ms 首张空图半格跳过标志不符"
            );
            assert!(!gone_10500, "{label} 10500ms 时尚未满 6 秒");
            assert!(gone_11600, "{label} 11600ms 时必须已满 6 秒");
            assert_eq!(
                reports,
                vec![(15700, want_new)],
                "{label} 须在 15700ms 恰好报出新三人队且后续不重报"
            );
        }
    }

    /// B-027 边界回归：两种起点下 5900ms 恢复局部读数不换队、中途有效读数不累加两段空白、恰满 6000ms 均放行
    #[test]
    fn b027_trio_blank_boundary_5900_blocks_and_6000_allows() {
        let (zero, srgb_old, _srgb_new, mask_a, mask_b) = b027_fixtures();
        let want_new = seen3([Some("feixue"), Some("luosela"), Some("suisui")]);

        for (label, leading_zero, expect_first_skip) in [
            ("甲组(无0ms空图)", false, false),
            ("乙组(有0ms空图)", true, true),
        ] {
            // 1. 连续空白 5900ms 后恢复局部读数：两起点均不得换队
            {
                let (mut m, mut s, mut w) = b027_confirm_old_trio(leading_zero, &zero, &srgb_old);
                let r0 = m.read(&zero);
                assert_eq!(r0.half_skipped, expect_first_skip, "{label}");
                assert_eq!(
                    feed_team(&mut s, &mut m, &mut w, &r0, after_ms(5000)).0,
                    None
                );
                let r1 = m.read(&zero);
                assert_eq!(
                    feed_team(&mut s, &mut m, &mut w, &r1, after_ms(10900)).0,
                    None
                );
                assert!(!s.was_gone, "{label} 5900ms 不应满 6 秒");
                // 恢复局部读数，持续交替读取也不得换队
                for i in 0..8u64 {
                    let t = 11000 + i * 600;
                    let img = if i % 2 == 0 { &mask_a } else { &mask_b };
                    let r = m.read(img);
                    assert_eq!(
                        feed_team(&mut s, &mut m, &mut w, &r, after_ms(t)).0,
                        None,
                        "{label} 5900ms 后恢复局部读数在 {t}ms 不应换队"
                    );
                }
                assert!(s.gone_since.is_none() && !s.was_gone, "{label}");
            }

            // 2. 中途出现有效局部读数：不能把前后两段空白（各 3500ms）相加当作 6000ms
            {
                let (mut m, mut s, mut w) = b027_confirm_old_trio(leading_zero, &zero, &srgb_old);
                let r0 = m.read(&zero);
                assert_eq!(r0.half_skipped, expect_first_skip, "{label}");
                assert_eq!(
                    feed_team(&mut s, &mut m, &mut w, &r0, after_ms(5000)).0,
                    None
                );
                let r1 = m.read(&zero);
                assert_eq!(
                    feed_team(&mut s, &mut m, &mut w, &r1, after_ms(8500)).0,
                    None
                );
                let r_mid = m.read(&mask_a);
                assert_eq!(
                    feed_team(&mut s, &mut m, &mut w, &r_mid, after_ms(9000)).0,
                    None
                );
                assert!(s.gone_since.is_none() && !s.was_gone, "{label}");
                let r2 = m.read(&zero);
                assert_eq!(
                    feed_team(&mut s, &mut m, &mut w, &r2, after_ms(9500)).0,
                    None
                );
                let r3 = m.read(&zero);
                assert_eq!(
                    feed_team(&mut s, &mut m, &mut w, &r3, after_ms(13000)).0,
                    None
                );
                assert!(
                    !s.was_gone,
                    "{label} 两段 3500ms 空白被有效读数隔开不应满 6 秒"
                );
                for i in 0..8u64 {
                    let t = 13600 + i * 600;
                    let img = if i % 2 == 0 { &mask_a } else { &mask_b };
                    let r = m.read(img);
                    assert_eq!(
                        feed_team(&mut s, &mut m, &mut w, &r, after_ms(t)).0,
                        None,
                        "{label} 隔断空白后在 {t}ms 不应换队"
                    );
                }
            }

            // 3. 连续空白恰满 6000ms：两起点均放行并在互补满 3000ms 报出新队，后续不重报
            {
                let (mut m, mut s, mut w) = b027_confirm_old_trio(leading_zero, &zero, &srgb_old);
                let r0 = m.read(&zero);
                assert_eq!(r0.half_skipped, expect_first_skip, "{label}");
                assert_eq!(
                    feed_team(&mut s, &mut m, &mut w, &r0, after_ms(5000)).0,
                    None
                );
                let r1 = m.read(&zero);
                assert_eq!(
                    feed_team(&mut s, &mut m, &mut w, &r1, after_ms(11000)).0,
                    None
                );
                assert!(s.was_gone, "{label} 恰满 6000ms 必须置位 was_gone");

                let mut reports = Vec::new();
                for i in 0..10u64 {
                    let t = 12000 + i * 600;
                    let img = if i % 2 == 0 { &mask_a } else { &mask_b };
                    let r = m.read(img);
                    if let (Some(rep), _) = feed_team(&mut s, &mut m, &mut w, &r, after_ms(t)) {
                        reports.push((t, rep));
                    }
                }
                println!("[B-027-6000ms] {label}: reports={reports:?}");
                assert_eq!(
                    reports,
                    vec![(15000, want_new)],
                    "{label} 恰满 6000ms 后须在 15000ms 报出新队且不重报"
                );
            }
        }
    }

    /// B-027 反例回归：保留断开重置与已满 6 秒保留语义，以及手柄双人跨跳过帧保留首命中/真实未命中清零/周期复查不误算消失
    #[test]
    fn b027_restart_and_pad_duo_counterexamples() {
        let (zero, srgb_old, _srgb_new, mask_a, mask_b) = b027_fixtures();
        let want_new = seen3([Some("feixue"), Some("luosela"), Some("suisui")]);

        // 1. 两种起点下：未满 6 秒断开重置从头算；已满 6 秒断开保留放行
        for (label, leading_zero, expect_first_skip) in [
            ("甲组(无0ms空图)", false, false),
            ("乙组(有0ms空图)", true, true),
        ] {
            // 未满 6 秒断开
            {
                let (mut m, mut s, mut w) = b027_confirm_old_trio(leading_zero, &zero, &srgb_old);
                let r0 = m.read(&zero);
                assert_eq!(r0.half_skipped, expect_first_skip, "{label}");
                assert_eq!(
                    feed_team(&mut s, &mut m, &mut w, &r0, after_ms(5000)).0,
                    None
                );
                let r1 = m.read(&zero);
                assert_eq!(
                    feed_team(&mut s, &mut m, &mut w, &r1, after_ms(9000)).0,
                    None
                );
                assert!(!s.was_gone, "{label}");
                s.restart();
                let r2 = m.read(&zero);
                assert_eq!(
                    feed_team(&mut s, &mut m, &mut w, &r2, after_ms(10000)).0,
                    None
                );
                let r3 = m.read(&zero);
                assert_eq!(
                    feed_team(&mut s, &mut m, &mut w, &r3, after_ms(14000)).0,
                    None
                );
                assert!(!s.was_gone, "{label} 断开前 4s + 断开后 4s 不应累加满 6s");
                for i in 0..8u64 {
                    let t = 14600 + i * 600;
                    let img = if i % 2 == 0 { &mask_a } else { &mask_b };
                    let r = m.read(img);
                    assert_eq!(
                        feed_team(&mut s, &mut m, &mut w, &r, after_ms(t)).0,
                        None,
                        "{label} 断开重置后不应提前换队"
                    );
                }
            }

            // 已满 6 秒断开保留
            {
                let (mut m, mut s, mut w) = b027_confirm_old_trio(leading_zero, &zero, &srgb_old);
                let r0 = m.read(&zero);
                assert_eq!(r0.half_skipped, expect_first_skip, "{label}");
                assert_eq!(
                    feed_team(&mut s, &mut m, &mut w, &r0, after_ms(5000)).0,
                    None
                );
                let r1 = m.read(&zero);
                assert_eq!(
                    feed_team(&mut s, &mut m, &mut w, &r1, after_ms(11000)).0,
                    None
                );
                assert!(s.was_gone, "{label} 满 6s 应置位 was_gone");
                s.restart();
                assert!(
                    s.was_gone && s.gone_since.is_none(),
                    "{label} restart 须保留 was_gone"
                );
                let mut reports = Vec::new();
                for i in 0..8u64 {
                    let t = 12000 + i * 600;
                    let img = if i % 2 == 0 { &mask_a } else { &mask_b };
                    let r = m.read(img);
                    if let (Some(rep), _) = feed_team(&mut s, &mut m, &mut w, &r, after_ms(t)) {
                        reports.push((t, rep));
                    }
                }
                assert_eq!(
                    reports,
                    vec![(15000, want_new)],
                    "{label} 满 6s 后 restart 仍须在 15000ms 报出新队"
                );
            }
        }

        // 2. 手柄双人反例：跨跳过帧保留首命中、真实未命中清零、周期复查跳过不误算消失、不重报同队
        let pq_pad = load_pq_png(
            &root("_collab/reference/party-live-pad/aimisi-linnai-moning_1_065002.png"),
            false,
        );
        let shift = (131.5f32 * 0.5).round() as usize;
        let mut shifted = vec![0.0f32; STRIP_W * STRIP_H];
        let cut = 52 + (131.5f32 * 1.85).round() as usize;
        for y in 0..cut.min(STRIP_H - shift) {
            shifted[(y + shift) * STRIP_W..(y + shift + 1) * STRIP_W]
                .copy_from_slice(&pq_pad.px[y * STRIP_W..(y + 1) * STRIP_W]);
        }
        let srgb_pad_duo = pq_to_srgb_gray(&Gray {
            w: STRIP_W,
            h: STRIP_H,
            px: shifted,
        });
        let want_duo = Seen::from_squad(Squad::duo("aimisi", "linnai"));

        // 2a. 跨跳过帧确认 + 周期复查跳过不误算消失 + 不重报同队
        {
            let mut m = Matcher::default();
            let mut s = Steady::default();
            let mut w = Watcher::default();
            let r1 = m.read(&srgb_pad_duo);
            assert!(r1.pad_duo.is_some() && !r1.half_skipped);
            assert_eq!(feed_team(&mut s, &mut m, &mut w, &r1, after_ms(0)).0, None);

            let r2 = m.read(&srgb_pad_duo);
            assert!(r2.pad_duo.is_none() && r2.half_skipped);
            assert_eq!(
                feed_team(&mut s, &mut m, &mut w, &r2, after_ms(500)).0,
                None
            );

            let r3 = m.read(&srgb_pad_duo);
            assert!(r3.pad_duo.is_some() && !r3.half_skipped);
            assert_eq!(
                feed_team(&mut s, &mut m, &mut w, &r3, after_ms(1000)).0,
                Some(want_duo)
            );

            for i in 1..=5u64 {
                let r = m.read(&srgb_pad_duo);
                assert_eq!(r.held_few, Some(Squad::duo("aimisi", "linnai")));
                assert_eq!(
                    feed_team(&mut s, &mut m, &mut w, &r, after_ms(1000 + i * 4000)).0,
                    None
                );
            }
            let r6 = m.read(&srgb_pad_duo);
            assert!(r6.held_few.is_none() && r6.pad_duo.is_none() && r6.half_skipped);
            assert_eq!(
                feed_team(&mut s, &mut m, &mut w, &r6, after_ms(25000)).0,
                None
            );
            assert!(
                s.gone_since.is_none() && !s.was_gone,
                "手柄双人周期复查跳过半格绝不可起算消失"
            );
            let r7 = m.read(&srgb_pad_duo);
            assert!(r7.pad_duo.is_some() && !r7.half_skipped);
            assert_eq!(
                feed_team(&mut s, &mut m, &mut w, &r7, after_ms(26000)).0,
                None,
                "同队复核不得重报"
            );
        }

        // 2b. 真实未命中清零首命中
        {
            let mut m = Matcher::default();
            let mut s = Steady::default();
            let mut w = Watcher::default();
            let r1 = m.read(&srgb_pad_duo);
            assert!(r1.pad_duo.is_some());
            assert_eq!(feed_team(&mut s, &mut m, &mut w, &r1, after_ms(0)).0, None);
            let r2 = m.read(&srgb_pad_duo);
            assert!(r2.half_skipped);
            assert_eq!(
                feed_team(&mut s, &mut m, &mut w, &r2, after_ms(500)).0,
                None
            );
            let r3 = m.read(&zero);
            assert!(r3.pad_duo.is_none() && !r3.half_skipped);
            assert_eq!(
                feed_team(&mut s, &mut m, &mut w, &r3, after_ms(1000)).0,
                None
            );
            let r4 = m.read(&srgb_pad_duo);
            assert!(r4.half_skipped);
            assert_eq!(
                feed_team(&mut s, &mut m, &mut w, &r4, after_ms(1500)).0,
                None
            );
            let r5 = m.read(&srgb_pad_duo);
            assert!(r5.pad_duo.is_some());
            assert_eq!(
                feed_team(&mut s, &mut m, &mut w, &r5, after_ms(2000)).0,
                None,
                "真实未命中清零后首命中不得直接确认"
            );
            let r6 = m.read(&srgb_pad_duo);
            assert!(r6.half_skipped);
            assert_eq!(
                feed_team(&mut s, &mut m, &mut w, &r6, after_ms(2500)).0,
                None
            );
            let r7 = m.read(&srgb_pad_duo);
            assert!(r7.pad_duo.is_some());
            assert_eq!(
                feed_team(&mut s, &mut m, &mut w, &r7, after_ms(3000)).0,
                Some(want_duo)
            );
        }
    }

    /// B-032 回归：大世界短消失（2 秒 < 6 秒）及 0 秒直切下，三人 ↔ 双人 ↔ 单人与手柄双人全部互切畅通
    #[test]
    fn b032_open_world_short_gap_switches_all_directions() {
        let load_srgb = |rel: &str| pq_to_srgb_gray(&load_pq_png(&root(rel), false));
        let load_pair = |rel: &str| {
            let pq = load_pq_png(&root(rel), false);
            let srgb = pq_to_srgb_gray(&pq);
            (pq, srgb)
        };
        let aim = Aim {
            at: None,
            keep: true,
            follow: true,
        };
        let empty = load_srgb("_collab/reference/party-live/none_0_093.png");
        let (pq_alm, srgb_alm) =
            load_pair("_collab/reference/party-live-pad/aimisi-linnai-moning_1_064326.png");
        let (pq_xrs, srgb_xrs) =
            load_pair("_collab/reference/party-live/xin-rover-suisui_1_000.png");
        let (pq_fls, srgb_fls) =
            load_pair("_collab/reference/party-live/feixue-luosela-suisui_1_197.png");

        let duo_key_names = [
            "xin-rover_1_13_key.png",
            "xin-rover_1_14_key.png",
            "xin-rover_1_15_key.png",
            "xin-rover_1_16_key.png",
            "xin-rover_1_17_key.png",
            "xin-rover_1_18_key.png",
            "xin-rover_1_19_key.png",
            "xin-rover_1_20_key.png",
            "xin-rover_1_21_key.png",
            "xin-rover_1_22_key.png",
        ];
        let duo_key: Vec<(Gray, Gray)> = duo_key_names
            .iter()
            .map(|n| load_pair(&format!("_collab/reference/party-few/{n}")))
            .collect();
        let solo_pad_names = [
            "xin_1_00_pad.png",
            "xin_1_02_pad.png",
            "xin_1_04_pad.png",
            "xin_1_05_pad.png",
            "xin_1_06_pad.png",
            "xin_1_08_pad.png",
            "xin_1_09_pad.png",
            "xin_1_23_pad.png",
            "xin_1_25_pad.png",
            "xin_1_28_pad.png",
        ];
        let solo_pad: Vec<Gray> = solo_pad_names
            .iter()
            .map(|n| load_srgb(&format!("_collab/reference/party-few/{n}")))
            .collect();
        let solo_key_names = [
            "xin_1_29_key.png",
            "xin_1_30_key.png",
            "xin_1_31_key.png",
            "xin_1_32_key.png",
            "xin_1_33_key.png",
            "xin_1_35_key.png",
        ];
        let solo_key: Vec<Gray> = solo_key_names
            .iter()
            .map(|n| load_srgb(&format!("_collab/reference/party-few/{n}")))
            .collect();

        // 构造手柄双人拼图（复用 R-M4E-1 同一素材与半格偏移）
        let pq_pad_base = load_pq_png(
            &root("_collab/reference/party-live-pad/aimisi-linnai-moning_1_065002.png"),
            false,
        );
        let shift = (131.5f32 * 0.5).round() as usize;
        let mut shifted = vec![0.0f32; STRIP_W * STRIP_H];
        let cut = 52 + (131.5f32 * 1.85).round() as usize;
        for y in 0..cut.min(STRIP_H - shift) {
            shifted[(y + shift) * STRIP_W..(y + shift + 1) * STRIP_W]
                .copy_from_slice(&pq_pad_base.px[y * STRIP_W..(y + 1) * STRIP_W]);
        }
        let srgb_pad_duo = pq_to_srgb_gray(&Gray {
            w: STRIP_W,
            h: STRIP_H,
            px: shifted,
        });

        let feed_gap_2s = |m: &mut Matcher, s: &mut Steady, w: &mut Watcher, t: &mut u64| {
            let r1 = m.read(&empty);
            assert_eq!(feed_team(s, m, w, &r1, after_ms(*t)).0, None);
            *t += 1000;
            let r2 = m.read(&empty);
            assert_eq!(feed_team(s, m, w, &r2, after_ms(*t)).0, None);
            *t += 1000;
            assert!(!s.was_gone, "2 秒短消失不得置位 was_gone");
        };
        let confirm_trio = |m: &mut Matcher,
                            s: &mut Steady,
                            w: &mut Watcher,
                            img: &Gray,
                            want: [&'static str; 3],
                            t: &mut u64,
                            label: &str| {
            let r1 = m.read(img);
            assert_eq!(
                feed_team(s, m, w, &r1, after_ms(*t)).0,
                None,
                "{label} 首读"
            );
            *t += 500;
            let r2 = m.read(img);
            let rep = feed_team(s, m, w, &r2, after_ms(*t))
                .0
                .unwrap_or_else(|| panic!("{label} 连续两次认全应立即报出三人队"));
            assert_eq!(rep, seen3(want.map(Some)), "{label}");
            assert_eq!(rep.len(), 3, "{label}");
            *t += 500;
        };
        let feed_few_seq = |m: &mut Matcher,
                            s: &mut Steady,
                            w: &mut Watcher,
                            imgs: &[Gray],
                            want_len: usize,
                            want_json: serde_json::Value,
                            t: &mut u64,
                            label: &str| {
            let t0 = *t;
            let mut got = None;
            for i in 0..16usize {
                let r = m.read(&imgs[i % imgs.len()]);
                if let (Some(rep), changed) = feed_team(s, m, w, &r, after_ms(*t)) {
                    assert!(changed, "{label} 应真正切队");
                    got = Some((rep, *t - t0));
                    *t += 500;
                    break;
                }
                *t += 500;
            }
            let (rep, dt) = got.unwrap_or_else(|| panic!("{label} 未在 8 秒内切队"));
            assert_eq!(rep.len(), want_len, "{label}");
            assert_eq!(serde_json::to_value(rep).unwrap(), want_json, "{label}");
            assert!(
                (4000..=6000).contains(&dt),
                "{label} 应在约 4–5 秒内报出，实际 {dt}ms"
            );
        };
        let duo_key_srgb: Vec<Gray> = duo_key
            .iter()
            .map(|(_, s)| Gray {
                w: s.w,
                h: s.h,
                px: s.px.clone(),
            })
            .collect();

        // 1. 三人(aimisi-linnai-moning) -> 2s -> 键鼠双人(xin-rover) -> 2s -> 另一三人(feixue-luosela-suisui)
        {
            let mut m = Matcher::default();
            let mut s = Steady::default();
            let mut w = Watcher::default();
            let mut t = 0u64;
            confirm_trio(
                &mut m,
                &mut s,
                &mut w,
                &srgb_alm,
                ["aimisi", "linnai", "moning"],
                &mut t,
                "初始三人 alm",
            );
            assert_eq!(
                (m.field(&srgb_alm, &pq_alm).0, m.field(&srgb_alm, &pq_alm).1),
                (3, Some(1))
            );

            feed_gap_2s(&mut m, &mut s, &mut w, &mut t);
            feed_few_seq(
                &mut m,
                &mut s,
                &mut w,
                &duo_key_srgb,
                2,
                serde_json::json!(["xin", "rover"]),
                &mut t,
                "三人alm->2s->键鼠双人",
            );
            assert!(is_fast(&aim, &s, &m), "键鼠双人应进快看");
            let (f2, on2, _) = m.field(&duo_key[0].1, &duo_key[0].0);
            assert_eq!((f2, on2), (2, Some(1)), "键鼠双人应立即恢复双人在场判断");

            feed_gap_2s(&mut m, &mut s, &mut w, &mut t);
            confirm_trio(
                &mut m,
                &mut s,
                &mut w,
                &srgb_fls,
                ["feixue", "luosela", "suisui"],
                &mut t,
                "双人->2s->三人fls",
            );
            assert!(is_fast(&aim, &s, &m), "切回三人应进快看");
            let (f3, on3, _) = m.field(&srgb_fls, &pq_fls);
            assert_eq!(
                (f3, on3),
                (3, Some(1)),
                "切回三人应立即恢复 3 张脸与在场号位"
            );
        }

        // 2. 三人(xin-rover-suisui) -> 2s -> 子集键鼠双人(xin-rover) -> 2s -> 超集三人(xin-rover-suisui)
        {
            let mut m = Matcher::default();
            let mut s = Steady::default();
            let mut w = Watcher::default();
            let mut t = 0u64;
            confirm_trio(
                &mut m,
                &mut s,
                &mut w,
                &srgb_xrs,
                ABC,
                &mut t,
                "初始三人 xrs",
            );
            feed_gap_2s(&mut m, &mut s, &mut w, &mut t);
            feed_few_seq(
                &mut m,
                &mut s,
                &mut w,
                &duo_key_srgb,
                2,
                serde_json::json!(["xin", "rover"]),
                &mut t,
                "三人xrs->2s->子集双人",
            );
            feed_gap_2s(&mut m, &mut s, &mut w, &mut t);
            confirm_trio(
                &mut m,
                &mut s,
                &mut w,
                &srgb_xrs,
                ABC,
                &mut t,
                "双人->2s->超集三人xrs",
            );
            let (f3, on3, _) = m.field(&srgb_xrs, &pq_xrs);
            assert_eq!((f3, on3), (3, Some(1)), "超集三人应恢复 3 张脸与 1 号在场");
        }

        // 3. 三人 -> 2s -> 手柄单人 -> 2s -> 三人；三人 -> 2s -> 键鼠单人 -> 2s -> 三人
        for (label, seq) in [("手柄单人", &solo_pad), ("键鼠单人", &solo_key)] {
            let mut m = Matcher::default();
            let mut s = Steady::default();
            let mut w = Watcher::default();
            let mut t = 0u64;
            confirm_trio(
                &mut m,
                &mut s,
                &mut w,
                &srgb_xrs,
                ABC,
                &mut t,
                &format!("初始三人({label})"),
            );
            feed_gap_2s(&mut m, &mut s, &mut w, &mut t);
            feed_few_seq(
                &mut m,
                &mut s,
                &mut w,
                seq,
                1,
                serde_json::json!(["xin"]),
                &mut t,
                &format!("三人->2s->{label}"),
            );
            assert!(!is_fast(&aim, &s, &m), "{label} is_fast 必须为 false");
            feed_gap_2s(&mut m, &mut s, &mut w, &mut t);
            confirm_trio(
                &mut m,
                &mut s,
                &mut w,
                &srgb_alm,
                ["aimisi", "linnai", "moning"],
                &mut t,
                &format!("{label}->2s->三人alm"),
            );
            assert!(
                is_fast(&aim, &s, &m),
                "{label} 回三人后 is_fast 必须恢复 true"
            );
        }

        // 4. 键鼠双人 <-> 键鼠单人（2s 短消失）以及 0 秒直切（三人 -> 键鼠双人 -> 三人）
        {
            let mut m = Matcher::default();
            let mut s = Steady::default();
            let mut w = Watcher::default();
            let mut t = 0u64;
            confirm_trio(
                &mut m,
                &mut s,
                &mut w,
                &srgb_alm,
                ["aimisi", "linnai", "moning"],
                &mut t,
                "0s直切初始三人",
            );
            feed_few_seq(
                &mut m,
                &mut s,
                &mut w,
                &duo_key_srgb,
                2,
                serde_json::json!(["xin", "rover"]),
                &mut t,
                "三人->0s->键鼠双人",
            );
            feed_gap_2s(&mut m, &mut s, &mut w, &mut t);
            feed_few_seq(
                &mut m,
                &mut s,
                &mut w,
                &solo_key,
                1,
                serde_json::json!(["xin"]),
                &mut t,
                "键鼠双人->2s->键鼠单人",
            );
            assert!(!is_fast(&aim, &s, &m));
            feed_gap_2s(&mut m, &mut s, &mut w, &mut t);
            feed_few_seq(
                &mut m,
                &mut s,
                &mut w,
                &duo_key_srgb,
                2,
                serde_json::json!(["xin", "rover"]),
                &mut t,
                "键鼠单人->2s->键鼠双人",
            );
            assert!(is_fast(&aim, &s, &m));
            confirm_trio(
                &mut m,
                &mut s,
                &mut w,
                &srgb_fls,
                ["feixue", "luosela", "suisui"],
                &mut t,
                "键鼠双人->0s->三人fls",
            );
            assert_eq!(
                (m.field(&srgb_fls, &pq_fls).0, m.field(&srgb_fls, &pq_fls).1),
                (3, Some(1))
            );
        }

        // 5. 三人 -> 2s -> 手柄双人拼图（经隔次跳过帧在第 3 次读数确认 length=2）
        {
            let mut m = Matcher::default();
            let mut s = Steady::default();
            let mut w = Watcher::default();
            let mut t = 0u64;
            confirm_trio(
                &mut m,
                &mut s,
                &mut w,
                &srgb_xrs,
                ABC,
                &mut t,
                "手柄双人前初始三人",
            );
            feed_gap_2s(&mut m, &mut s, &mut w, &mut t);
            let r1 = m.read(&srgb_pad_duo);
            assert!(
                r1.pad_duo.is_some() && !r1.half_skipped,
                "第 1 次读数应实际搜到半格"
            );
            assert_eq!(feed_team(&mut s, &mut m, &mut w, &r1, after_ms(t)).0, None);
            t += 500;
            let r2 = m.read(&srgb_pad_duo);
            assert!(
                r2.pad_duo.is_none() && r2.half_skipped,
                "第 2 次读数应隔次跳过半格"
            );
            assert_eq!(feed_team(&mut s, &mut m, &mut w, &r2, after_ms(t)).0, None);
            t += 500;
            let r3 = m.read(&srgb_pad_duo);
            assert!(
                r3.pad_duo.is_some() && !r3.half_skipped,
                "第 3 次读数应再次搜到半格"
            );
            let rep = feed_team(&mut s, &mut m, &mut w, &r3, after_ms(t))
                .0
                .expect("第 3 次读数应确认手柄双人");
            assert_eq!(
                serde_json::to_value(rep).unwrap(),
                serde_json::json!(["aimisi", "linnai"])
            );
            assert!(is_fast(&aim, &s, &m));
        }
    }

    /// B-032 回归：把 reads.tsv 全部 real==0 间隙压成 2 秒空图后喂给 Steady：2992 次三人读数误报单/双人为 0，且全部连续切换正确报出
    #[test]
    fn b032_reads_tsv_compressed_short_gaps_zero_false_few() {
        let text = std::fs::read_to_string(root("_collab/reference/party-few/reads.tsv")).unwrap();
        let rows: Vec<(f64, usize, usize, Reading)> = text
            .lines()
            .map(|line| {
                let v: Vec<&str> = line.split('\t').collect();
                let t = v[0].parse::<f64>().unwrap() / 1000.0;
                let layout = if v[1] == "pad" { 0 } else { 1 };
                let real = v[11].parse::<usize>().unwrap();
                let mk = |i: usize| {
                    let name: &'static str = Box::leak(v[i].to_string().into_boxed_str());
                    make_slot(name, v[i + 1].parse().unwrap(), v[i + 2].parse().unwrap())
                };
                (t, layout, real, make_reading(layout, [mk(2), mk(5), mk(8)]))
            })
            .collect();
        assert_eq!(rows.len(), 3275);

        let empty = Reading::fake(ABC, [false; 3]);
        let origin = Instant::now();
        let at = |sec: f64| origin + Duration::from_secs_f64(sec);

        let mut s = Steady::default();
        let mut cur_t = 0.0f64;
        let mut prev_orig_t: Option<f64> = None;
        let mut in_gap = false;
        let mut just_left_gap = false;
        let mut real3_reads = 0usize;
        let mut wrong_few_on_3 = Vec::new();
        let mut switches: Vec<(serde_json::Value, f64)> = Vec::new();
        let mut seg_start = 0.0f64;
        let mut prev_real = 0usize;
        let mut after_gap_switches: Vec<(serde_json::Value, f64)> = Vec::new();

        for &(orig_t, _, real, ref r) in &rows {
            if real == 0 {
                if !in_gap {
                    in_gap = true;
                    cur_t += 0.5;
                    let _ = s.feed(&empty, at(cur_t));
                    cur_t += 1.0;
                    let _ = s.feed(&empty, at(cur_t));
                    cur_t += 0.5;
                }
                prev_orig_t = None;
                continue;
            }
            if in_gap {
                in_gap = false;
                just_left_gap = true;
                seg_start = cur_t;
                prev_real = real;
            } else if let Some(pt) = prev_orig_t {
                cur_t += (orig_t - pt).max(0.0);
                if real != prev_real {
                    seg_start = cur_t;
                    prev_real = real;
                }
            } else {
                seg_start = cur_t;
                prev_real = real;
            }
            prev_orig_t = Some(orig_t);
            if real == 3 {
                real3_reads += 1;
            }
            if let Some(seen) = s.feed(r, at(cur_t)) {
                let val = serde_json::to_value(seen).unwrap();
                let dt = cur_t - seg_start;
                if real == 3 && seen.len() < 3 {
                    wrong_few_on_3.push((cur_t, seen));
                }
                switches.push((val.clone(), dt));
                if just_left_gap {
                    if real == 1 || real == 2 {
                        assert!(dt <= 8.0, "real={real} 切换超时: {dt:.2}s ({val})");
                    } else if real == 3 {
                        assert!(dt <= 3.0, "切回三人超时: {dt:.2}s ({val})");
                    }
                    after_gap_switches.push((val, dt));
                    just_left_gap = false;
                }
            }
        }
        assert_eq!(real3_reads, 2992);
        assert!(
            wrong_few_on_3.is_empty(),
            "压成 2 秒间隙后三人期间误报单/双人: {wrong_few_on_3:?}"
        );
        let got_teams: Vec<serde_json::Value> =
            after_gap_switches.iter().map(|(v, _)| v.clone()).collect();
        assert_eq!(
            got_teams,
            vec![
                serde_json::json!(["xin"]),
                serde_json::json!(["xin", "rover", "suisui"]),
                serde_json::json!(["xin", "rover"]),
                serde_json::json!(["xin"]),
                serde_json::json!(["anna", "suoming", "moning"]),
            ],
            "压成 2 秒间隙后的 5 次跨间隙切换序列不符: {after_gap_switches:?} (all={})",
            switches.len()
        );
    }

    /// B-032 护栏：未消失满 6 秒时，静态单/双人形状遮挡与缺格均不得报单/双人或未识别；满 6 秒后分别按 3 秒 / 10 秒报未识别
    #[test]
    fn b032_static_occlusion_and_doubt_still_blocked_without_six_second_gap() {
        let full3 = Reading::fake(ABC, [true; 3]);
        let none = Reading::fake(ABC, [false; 3]);
        let static_solo = make_reading(
            1,
            [
                make_slot("xin", 0.80, 0.2),
                make_slot("taoqi", 0.20, 0.15),
                make_slot("youhu", 0.22, 0.15),
            ],
        );
        let static_duo = make_reading(
            1,
            [
                make_slot("xin", 0.80, 0.2),
                make_slot("rover_f", 0.82, 0.2),
                make_slot("youhu", 0.20, 0.15),
            ],
        );
        let miss_slot1 = Reading::fake(["taoqi", "rover", "suisui"], [false, true, true]);
        let only_slot3 = Reading::fake(["taoqi", "youhu", "suisui"], [false, false, true]);

        // 1) 未消失满 6 秒：静态单人、静态双人持续 30 秒，均不报任何结果
        for (label, occ) in [
            ("静态单人遮挡", &static_solo),
            ("静态双人遮挡", &static_duo),
        ] {
            let mut s = Steady::default();
            assert_eq!(s.feed(&full3, after(0.0)), None);
            assert_eq!(s.feed(&full3, after(0.5)), Some(seen3(ABC.map(Some))));
            for step in 0..61 {
                assert_eq!(
                    s.feed(occ, after(1.0 + step as f32 * 0.5)),
                    None,
                    "{label} 未消失满 6 秒不应误报"
                );
            }
        }

        // 2) 未消失满 6 秒：缺第 1 格或只剩第 3 格持续 15 秒，均不报未识别
        for (label, partial) in [("缺第1格", &miss_slot1), ("只剩第3格", &only_slot3)] {
            let mut s = Steady::default();
            assert_eq!(s.feed(&full3, after(0.0)), None);
            assert_eq!(s.feed(&full3, after(0.5)), Some(seen3(ABC.map(Some))));
            for step in 0..31 {
                assert_eq!(
                    s.feed(partial, after(1.0 + step as f32 * 0.5)),
                    None,
                    "{label} 未消失满 6 秒不应报未识别"
                );
            }
        }

        // 3) 连续消失满 6 秒后：非单/双人缺格满 3 秒报未识别
        {
            let mut s = Steady::default();
            s.feed(&full3, after(0.0));
            s.feed(&full3, after(0.5));
            s.feed(&none, after(1.0));
            s.feed(&none, after(7.0));
            assert!(s.was_gone);
            let mut doubt_at = None;
            for step in 0..10 {
                let dt = step as f32 * 0.5;
                if let Some(rep) = s.feed(&miss_slot1, after(7.5 + dt)) {
                    assert_eq!(rep, seen3([None, Some("rover"), Some("suisui")]));
                    doubt_at = Some(dt);
                    break;
                }
            }
            assert_eq!(doubt_at, Some(3.0), "满 6 秒后缺格应满 3 秒才报未识别");
        }

        // 4) 连续消失满 6 秒后：静态单人形状遮挡满 10 秒才报未识别
        {
            let mut s = Steady::default();
            s.feed(&full3, after(0.0));
            s.feed(&full3, after(0.5));
            s.feed(&none, after(1.0));
            s.feed(&none, after(7.0));
            assert!(s.was_gone);
            let mut doubt_at = None;
            for step in 0..25 {
                let dt = step as f32 * 0.5;
                if let Some(rep) = s.feed(&static_solo, after(7.5 + dt)) {
                    assert_eq!(rep, seen3([Some("xin"), None, None]));
                    doubt_at = Some(dt);
                    break;
                }
            }
            assert_eq!(
                doubt_at,
                Some(10.0),
                "满 6 秒后静态单人遮挡应满 10 秒才报未识别"
            );
        }
    }
}
