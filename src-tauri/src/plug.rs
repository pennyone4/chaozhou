//! 潮轴和 ReShade 插件之间的那块共享内存。潮轴启动就建，退出就没。
//! **布局与 `addon/chaozhou.cpp` 里的 `struct Shared` 一一对应，改一边必须改另一边，并改版本号。**
//! 固定布局、小端。潮轴写提词条的图、位置、深浅、不透明度和自己的心跳；插件写心跳、画面大小和队伍栏小块。
//! 序号：改图和不透明度之前先加一成奇数，写完再加一成偶数；插件读到奇数或前后不一就沿用旧图。
//! 队伍栏一问一答：潮轴写好要哪一块再把 ask 加一，插件抄好像素再把 got 写成同一个数。没问就不抄。

use std::sync::atomic::{
    fence, AtomicU32, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};
use std::time::{Duration, Instant};
use windows::core::HSTRING;
use windows::Win32::{
    Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
    System::{
        Memory::{CreateFileMappingW, MapViewOfFile, FILE_MAP_ALL_ACCESS, PAGE_READWRITE},
        Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
    },
};

const MAGIC: u32 = u32::from_le_bytes(*b"CZSP");
const VERSION: u32 = 3;
/// 共享内存名带上版本号：以后改 VERSION，名字里的数字一起改。
/// 旧插件会在游戏里攥着旧大小的那一块，同名就映射不出更大的一块，而潮轴只在启动时建一次。
const SHM_NAME: &str = "Local\\ChaoZhouStrip3";
/// 提词条图片最大多大（像素）。4K 屏、提词条调到最大也够用；src/strip-image.js 里是同一对数
pub const MAX_W: u32 = 5120;
pub const MAX_H: u32 = 1792;
/// 文字像素（RGBA，不预乘）从这里开始；雾（单通道，长宽各为四分之一）接在最大文字图后面
const TEXT_AT: usize = 128;
const MIST_AT: usize = TEXT_AT + (MAX_W * MAX_H * 4) as usize;
/// 队伍栏小块接在最大的雾后面，一行挨一行，每个点最多 8 字节。4K 屏上是 400x880
const PARTY_AT: usize = MIST_AT + (MAX_W.div_ceil(4) * MAX_H.div_ceil(4)) as usize;
const PARTY_W: u32 = 512;
const PARTY_H: u32 = 1024;
/// 动画表（留 1024 字节）接在队伍栏后面，再接起点雾图（1280x448）
const MOVE_AT: usize = PARTY_AT + (PARTY_W * PARTY_H * 8) as usize;
const MIST2_AT: usize = MOVE_AT + 1024;
const SIZE: usize = MIST2_AT + (MAX_W.div_ceil(4) * MAX_H.div_ceil(4)) as usize;
const MAX_PIECES: usize = 10;
/// 插件多久没答就重新问
const PATIENCE: Duration = Duration::from_secs(1);

/// 像素怎么存
pub const RGB10: u32 = 1;
pub const RGBA8: u32 = 2;
pub const BGRA8: u32 = 3;
pub const HALF: u32 = 4;
/// 颜色怎么算
#[cfg_attr(not(test), allow(dead_code))]
pub const SRGB: u32 = 1;
#[cfg(test)]
pub const SCRGB: u32 = 2;
pub const HDR10: u32 = 3;

/// 一小块画面的原始像素，一行挨一行
pub struct Crop {
    pub data: Vec<u8>,
    pub w: usize,
    pub h: usize,
    pub kind: u32,
    pub space: u32,
    /// 从问出去到取走用了多久
    #[cfg_attr(not(feature = "sample"), allow(dead_code))]
    pub wait: Duration,
}

/// 每个点几个字节；不认识的格式是 None
fn bytes_of(kind: u32) -> Option<usize> {
    match kind {
        RGB10 | RGBA8 | BGRA8 => Some(4),
        HALF => Some(8),
        _ => None,
    }
}
/// 网页递来的二进制开头这么长：x y（i32）、宽 高（u32）、压暗、柔化标准差、不透明度（f32）、小图数 count（u32）、
/// body_top / body_bottom / used_top / used_bottom（u32）。
/// 后面是 count 个小图（每个 48 字节），再后面是 used 行的文字像素（见 `runs`），再后面是终点雾，count > 0 时再接起点雾
const ORDER_HEAD: usize = 48;

/// 文字图里有东西的一段：（从第几个点起，这些点的字节）
type Run<'a> = (usize, &'a [u8]);

/// 文字图的省流写法：一段段 {跳过几个点 u32, 接着几个点 u32, 这些点}，正好铺满整张。
/// 给出各段（起点，像素字节）和一共用掉多少字节；对不上就是 None
fn runs(data: &[u8], pixels: usize) -> Option<(Vec<Run<'_>>, usize)> {
    let word =
        |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?) as usize);
    let (mut out, mut used, mut done) = (Vec::new(), 0, 0);
    while done < pixels {
        let (skip, copy) = (word(used)?, word(used + 4)?);
        let from = done + skip;
        if skip + copy == 0 || from + copy > pixels {
            return None;
        }
        out.push((from, data.get(used + 8..used + 8 + copy * 4)?));
        used += 8 + copy * 4;
        done = from + copy;
    }
    Some((out, used))
}

/// 插件画图要用的数
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Look {
    /// 整条的不透明度，0 到 1
    opacity: f32,
    /// 背后压暗多少
    dim: f32,
    /// 背后柔化的高斯标准差（像素）
    sigma: f32,
    /// 图的左上角在游戏画面的哪里（像素，相对客户区）
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    mw: u32,
    mh: u32,
}

/// 动画里的一个小图（48 字节），坐标都是图内像素
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Piece {
    sx: u16,
    sy: u16,
    sw: u16,
    sh: u16,
    x0: f32,
    y0: f32,
    s0: f32,
    a0: f32,
    x1: f32,
    y1: f32,
    s1: f32,
    a1: f32,
    fade_ms: f32,
    pad: u32,
}

/// 切轴动画表（512 字节，留 1024 字节）
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Move {
    count: u32,
    pad: u32,
    born: u64,
    body_top: u32,
    body_bottom: u32,
    used_top: u32,
    used_bottom: u32,
    pieces: [Piece; MAX_PIECES],
}

#[repr(C)]
struct Head {
    magic: u32,
    version: u32,
    seq: AtomicU32,
    /// 图片版本号：像素换了才加，插件据此决定要不要重传贴图
    image: u32,
    look: Look,
    pad: u32,
    /// 潮轴的心跳（系统高精度计数）
    app_beat: AtomicU64,
    /// 插件的心跳：只有真能画时才写
    plug_beat: AtomicU64,
    /// 插件报的后备缓冲宽高
    plug_w: AtomicU32,
    plug_h: AtomicU32,
    /// 潮轴要画面里的哪一块：左 上 宽 高（像素）
    want: [AtomicU32; 4],
    /// 问到第几次，写完 want 才加
    ask: AtomicU32,
    /// 插件答的是第几次，像素和下面四个都写完才写
    got: AtomicU32,
    got_w: AtomicU32,
    got_h: AtomicU32,
    got_kind: AtomicU32,
    got_space: AtomicU32,
    reserved: [u32; 2],
}

fn now() -> u64 {
    let mut t = 0;
    unsafe {
        let _ = QueryPerformanceCounter(&mut t);
    }
    t as u64
}

fn per_second() -> u64 {
    let mut f = 0;
    unsafe {
        let _ = QueryPerformanceFrequency(&mut f);
    }
    f as u64
}

/// 映射住的那一块。整个进程只有一份，进程退出时系统收走
pub struct Plug {
    base: *mut u8,
    /// 问出去还没等到答的，什么时候问的
    asked: Option<Instant>,
}

// 只在持有锁时用
unsafe impl Send for Plug {}

impl Plug {
    pub fn create() -> Option<Plug> {
        unsafe {
            let map = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                SIZE as u32,
                &HSTRING::from(SHM_NAME),
            )
            .ok()?;
            let view = MapViewOfFile(map, FILE_MAP_ALL_ACCESS, 0, 0, SIZE);
            if view.Value.is_null() {
                let _ = CloseHandle(map);
                return None;
            }
            Some(Plug::over(view.Value.cast()))
        }
    }

    /// base 指向至少 SIZE 字节、按 8 对齐的一块内存
    unsafe fn over(base: *mut u8) -> Plug {
        let mut p = Plug { base, asked: None };
        // 插件可能还攥着上一次运行的那块，内容全部作废
        p.write(|look, image, base| {
            *look = Look::default();
            *base.add(MOVE_AT).cast::<Move>() = Move::default();
            *image = image.wrapping_add(1);
        });
        let head = p.head();
        (*head).version = VERSION;
        (*head).plug_beat.store(0, Relaxed);
        p.beat();
        fence(Release);
        (*head).magic = MAGIC;
        p
    }

    fn head(&self) -> *mut Head {
        self.base.cast()
    }

    fn write(&mut self, change: impl FnOnce(&mut Look, &mut u32, *mut u8)) {
        let head = self.head();
        unsafe {
            // 上一个写的人要是半路没了，序号会停在奇数上：照样从奇数开始
            let odd = (*head).seq.load(Relaxed) | 1;
            (*head).seq.store(odd, Relaxed);
            fence(Release);
            change(&mut (*head).look, &mut (*head).image, self.base);
            (*head).seq.store(odd.wrapping_add(1), Release);
        }
    }

    /// 换一张图。data 由网页拼好，长度和尺寸对不上就整张不收
    pub fn image(&mut self, data: &[u8]) -> Result<(), String> {
        let two = |i: usize| [data[i], data[i + 1]];
        let four = |i: usize| [data[i], data[i + 1], data[i + 2], data[i + 3]];
        if data.len() < ORDER_HEAD {
            return Err("图片数据太短".into());
        }
        let (w, h) = (u32::from_le_bytes(four(8)), u32::from_le_bytes(four(12)));
        if w == 0 || h == 0 || w > MAX_W || h > MAX_H {
            return Err(format!("图片尺寸不对 {w}x{h}"));
        }
        let count = u32::from_le_bytes(four(28));
        if count as usize > MAX_PIECES {
            return Err(format!("动画小图太多 {count}"));
        }
        let body_top = u32::from_le_bytes(four(32));
        let body_bottom = u32::from_le_bytes(four(36));
        let used_top = u32::from_le_bytes(four(40));
        let used_bottom = u32::from_le_bytes(four(44));
        if used_top > body_top
            || body_top >= body_bottom
            || body_bottom > used_bottom
            || used_bottom > h
        {
            return Err(format!(
                "行范围不对 body={body_top}..{body_bottom} used={used_top}..{used_bottom} h={h}"
            ));
        }
        let pieces_len = count as usize * std::mem::size_of::<Piece>();
        let after_pieces = ORDER_HEAD + pieces_len;
        if data.len() < after_pieces {
            return Err(format!("动画表太短 {}", data.len()));
        }
        let mut pieces = [Piece::default(); MAX_PIECES];
        for (idx, dst) in pieces.iter_mut().take(count as usize).enumerate() {
            let o = ORDER_HEAD + idx * std::mem::size_of::<Piece>();
            let f = |off: usize| f32::from_le_bytes(four(o + off));
            *dst = Piece {
                sx: u16::from_le_bytes(two(o)),
                sy: u16::from_le_bytes(two(o + 2)),
                sw: u16::from_le_bytes(two(o + 4)),
                sh: u16::from_le_bytes(two(o + 6)),
                x0: f(8),
                y0: f(12),
                s0: f(16),
                a0: f(20),
                x1: f(24),
                y1: f(28),
                s1: f(32),
                a1: f(36),
                fade_ms: f(40),
                pad: 0,
            };
        }
        let (mw, mh) = (w.div_ceil(4), h.div_ceil(4));
        let used_h = used_bottom - used_top;
        let (used_pixels, mist) = ((w * used_h) as usize, (mw * mh) as usize);
        let want_tail = if count > 0 { mist * 2 } else { mist };
        let body = &data[after_pieces..];
        let Some((text, used)) =
            runs(body, used_pixels).filter(|(_, used)| body.len() - used == want_tail)
        else {
            return Err(format!("图片数据对不上 {}", data.len()));
        };
        let finite = |v: f32| if v.is_finite() { v } else { 0.0 };
        let number = |i: usize| finite(f32::from_le_bytes(four(i)));
        let next = Look {
            x: i32::from_le_bytes(four(0)),
            y: i32::from_le_bytes(four(4)),
            w,
            h,
            mw,
            mh,
            dim: number(16).clamp(0.0, 1.0),
            sigma: number(20).clamp(0.0, 100.0),
            opacity: number(24).clamp(0.0, 1.0),
        };
        let born = if count > 0 { now() } else { 0 };
        let mv = Move {
            count,
            pad: 0,
            born,
            body_top,
            body_bottom,
            used_top,
            used_bottom,
            pieces,
        };
        let row_offset = (used_top * w) as usize;
        self.write(|look, image, base| unsafe {
            std::ptr::write_bytes(base.add(TEXT_AT + row_offset * 4), 0, used_pixels * 4);
            for (from, run) in text {
                std::ptr::copy_nonoverlapping(
                    run.as_ptr(),
                    base.add(TEXT_AT + (row_offset + from) * 4),
                    run.len(),
                );
            }
            std::ptr::copy_nonoverlapping(body[used..].as_ptr(), base.add(MIST_AT), mist);
            if count > 0 {
                std::ptr::copy_nonoverlapping(
                    body[used + mist..].as_ptr(),
                    base.add(MIST2_AT),
                    mist,
                );
            }
            *base.add(MOVE_AT).cast::<Move>() = mv;
            *look = next;
            *image = image.wrapping_add(1);
        });
        Ok(())
    }

    /// 只改不透明度，不动图。没变就不写，静止时序号一直不动
    pub fn fade(&mut self, opacity: f32) {
        let opacity = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if unsafe { (*self.head()).look.opacity } != opacity {
            self.write(|look, _, _| look.opacity = opacity);
        }
    }

    pub fn beat(&self) {
        unsafe { (*self.head()).app_beat.store(now(), Release) }
    }

    /// 插件 1 秒内打过心跳：给出它报的画面大小
    pub fn plugin(&self) -> Option<(u32, u32)> {
        let head = self.head();
        unsafe {
            let beat = (*head).plug_beat.load(Acquire);
            let size = ((*head).plug_w.load(Relaxed), (*head).plug_h.load(Relaxed));
            (beat != 0 && now().saturating_sub(beat) < per_second() && size.0 > 0 && size.1 > 0)
                .then_some(size)
        }
    }

    /// 要画面里的一块。上次要的还没到就先不催；太大的不要
    pub fn ask(&mut self, (x, y, w, h): (i32, i32, i32, i32)) {
        if x < 0 || y < 0 || w <= 0 || h <= 0 || w > PARTY_W as i32 || h > PARTY_H as i32 {
            return;
        }
        if self.asked.is_some_and(|at| at.elapsed() < PATIENCE) {
            return;
        }
        let head = self.head();
        unsafe {
            for (to, v) in (*head).want.iter().zip([x, y, w, h]) {
                to.store(v as u32, Relaxed);
            }
            // 接着上次的数往上加，免得撞上插件手里还没答完的旧问题
            (*head)
                .ask
                .store((*head).ask.load(Relaxed).wrapping_add(1), Release);
        }
        self.asked = Some(Instant::now());
    }

    /// 要的那一块到了就取走，只取一次。隔太久才来取的不要了，画面早变了
    pub fn take(&mut self) -> Option<Crop> {
        let wait = self.asked?.elapsed();
        if wait >= PATIENCE {
            return None;
        }
        let head = self.head();
        unsafe {
            if (*head).got.load(Acquire) != (*head).ask.load(Relaxed) {
                return None;
            }
            self.asked = None;
            let (w, h) = ((*head).got_w.load(Relaxed), (*head).got_h.load(Relaxed));
            let (kind, space) = (
                (*head).got_kind.load(Relaxed),
                (*head).got_space.load(Relaxed),
            );
            if w > PARTY_W || h > PARTY_H {
                return None;
            }
            let size = (w * h) as usize * bytes_of(kind)?;
            Some(Crop {
                data: std::slice::from_raw_parts(self.base.add(PARTY_AT), size).to_vec(),
                w: w as usize,
                h: h as usize,
                kind,
                space,
                wait,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn layout_matches_the_addon() {
        assert_eq!(size_of::<Head>(), TEXT_AT);
        assert_eq!(size_of::<Look>(), 36);
        for (field, at) in [
            (offset_of!(Head, magic), 0),
            (offset_of!(Head, version), 4),
            (offset_of!(Head, seq), 8),
            (offset_of!(Head, image), 12),
            (offset_of!(Head, look), 16),
            (offset_of!(Head, look) + offset_of!(Look, x), 28),
            (offset_of!(Head, look) + offset_of!(Look, mh), 48),
            (offset_of!(Head, app_beat), 56),
            (offset_of!(Head, plug_beat), 64),
            (offset_of!(Head, plug_w), 72),
            (offset_of!(Head, plug_h), 76),
            (offset_of!(Head, want), 80),
            (offset_of!(Head, ask), 96),
            (offset_of!(Head, got), 100),
            (offset_of!(Head, got_w), 104),
            (offset_of!(Head, got_h), 108),
            (offset_of!(Head, got_kind), 112),
            (offset_of!(Head, got_space), 116),
        ] {
            assert_eq!(field, at);
        }
        assert_eq!(VERSION, 3);
        assert_eq!(SHM_NAME, format!("Local\\ChaoZhouStrip{VERSION}"));
        assert_eq!(MIST_AT, 128 + 5120 * 1792 * 4);
        assert_eq!(PARTY_AT, MIST_AT + 1280 * 448);
        assert_eq!(MOVE_AT, 41468032);
        assert_eq!(MIST2_AT, 41469056);
        assert_eq!(SIZE, 42042496);
        assert_eq!(size_of::<Piece>(), 48);
        assert_eq!(size_of::<Move>(), 512);
        for (field, at) in [
            (offset_of!(Move, count), 0),
            (offset_of!(Move, born), 8),
            (offset_of!(Move, body_top), 16),
            (offset_of!(Move, body_bottom), 20),
            (offset_of!(Move, used_top), 24),
            (offset_of!(Move, used_bottom), 28),
            (offset_of!(Move, pieces), 32),
            (offset_of!(Piece, sx), 0),
            (offset_of!(Piece, x0), 8),
            (offset_of!(Piece, x1), 24),
            (offset_of!(Piece, fade_ms), 40),
        ] {
            assert_eq!(field, at);
        }
    }

    fn fresh() -> (Vec<u64>, Plug) {
        let mut mem = vec![0u64; SIZE.div_ceil(8)];
        let p = unsafe { Plug::over(mem.as_mut_ptr().cast()) };
        (mem, p)
    }

    fn head(p: &Plug) -> &Head {
        unsafe { &*p.head() }
    }

    fn order_head(
        w: u32,
        h: u32,
        count: u32,
        body_top: u32,
        body_bottom: u32,
        used_top: u32,
        used_bottom: u32,
    ) -> Vec<u8> {
        let mut d = Vec::with_capacity(ORDER_HEAD);
        for v in [(-3i32) as u32, 7, w, h] {
            d.extend(v.to_le_bytes());
        }
        for v in [0.5f32, 13.0, 1.0] {
            d.extend(v.to_le_bytes());
        }
        for v in [count, body_top, body_bottom, used_top, used_bottom] {
            d.extend(v.to_le_bytes());
        }
        d
    }

    fn order(w: u32, h: u32) -> Vec<u8> {
        let mut d = order_head(w, h, 0, 0, h, 0, h);
        // 整张都不透明：一段到底
        for v in [0, w * h] {
            d.extend(v.to_le_bytes());
        }
        d.resize(
            d.len() + (w * h * 4) as usize + (w.div_ceil(4) * h.div_ceil(4)) as usize,
            9,
        );
        d
    }

    fn push_piece(d: &mut Vec<u8>, pc: Piece) {
        for v in [pc.sx, pc.sy, pc.sw, pc.sh] {
            d.extend(v.to_le_bytes());
        }
        for v in [
            pc.x0, pc.y0, pc.s0, pc.a0, pc.x1, pc.y1, pc.s1, pc.a1, pc.fade_ms,
        ] {
            d.extend(v.to_le_bytes());
        }
        d.extend(pc.pad.to_le_bytes());
    }

    #[test]
    fn move_table_writes_and_fade_keeps_it_intact() {
        let (_mem, mut p) = fresh();
        let (w, h) = (16u32, 12u32);
        let pc = Piece {
            sx: 2,
            sy: 2,
            sw: 8,
            sh: 4,
            x0: 2.0,
            y0: 6.0,
            s0: 0.75,
            a0: 0.8,
            x1: 2.0,
            y1: 2.0,
            s1: 1.0,
            a1: 1.0,
            fade_ms: 200.0,
            pad: 0,
        };
        let mut d = order_head(w, h, 1, 2, 8, 2, 10);
        push_piece(&mut d, pc);
        let used_px = w * (10 - 2);
        for v in [0u32, used_px] {
            d.extend(v.to_le_bytes());
        }
        d.resize(d.len() + (used_px * 4) as usize, 5);
        let mist_len = (w.div_ceil(4) * h.div_ceil(4)) as usize;
        d.resize(d.len() + mist_len, 7);
        d.resize(d.len() + mist_len, 3);
        p.image(&d).unwrap();

        let mv = unsafe { *p.base.add(MOVE_AT).cast::<Move>() };
        assert_eq!(mv.count, 1);
        assert!(mv.born > 0);
        assert_eq!(
            (mv.body_top, mv.body_bottom, mv.used_top, mv.used_bottom),
            (2, 8, 2, 10)
        );
        assert_eq!(mv.pieces[0], pc);
        unsafe {
            assert_eq!(*p.base.add(MIST_AT), 7);
            assert_eq!(*p.base.add(MIST2_AT), 3);
            assert_eq!(*p.base.add(TEXT_AT + (2 * w * 4) as usize), 5);
        }

        let before_move = unsafe { std::slice::from_raw_parts(p.base.add(MOVE_AT), 1024).to_vec() };
        p.fade(0.4);
        p.fade(0.0);
        let after_move = unsafe { std::slice::from_raw_parts(p.base.add(MOVE_AT), 1024) };
        assert_eq!(before_move.as_slice(), after_move, "改不透明度不能动动画表");

        // 非法动画表被拒且不改序号
        let seq = head(&p).seq.load(Relaxed);
        let mut bad_count = order_head(w, h, 11, 0, h, 0, h);
        bad_count.resize(bad_count.len() + 64, 0);
        assert!(p.image(&bad_count).is_err());
        let bad_range = order_head(w, h, 0, 8, 4, 0, h);
        assert!(p.image(&bad_range).is_err());
        // 缺少 mist2
        assert!(p.image(&d[..d.len() - mist_len]).is_err());
        assert_eq!(head(&p).seq.load(Relaxed), seq);
    }

    #[test]
    fn transparent_stretches_are_cleared() {
        let (_mem, mut p) = fresh();
        p.image(&order(20, 1)).unwrap();
        // 和 tools/check-web.mjs 里是同一组数
        let mut d = order(20, 1)[..ORDER_HEAD].to_vec();
        for v in [3u32, 2, 0xff000001, 0x80000002, 5, 1, 0x01000003, 9, 0] {
            d.extend(v.to_le_bytes());
        }
        d.resize(d.len() + 5, 4);
        p.image(&d).unwrap();
        let text = unsafe { std::slice::from_raw_parts(p.base.add(TEXT_AT).cast::<u32>(), 20) };
        let mut want = [0u32; 20];
        (want[3], want[4], want[10]) = (0xff000001, 0x80000002, 0x01000003);
        assert_eq!(text, want, "上一张留下的点要清掉");
        unsafe { assert_eq!(*p.base.add(MIST_AT + 4), 4) };

        let seq = head(&p).seq.load(Relaxed);
        for bad in [[21u32, 0], [0, 0], [19, 2]] {
            let mut d = order(20, 1)[..ORDER_HEAD].to_vec();
            for v in bad {
                d.extend(v.to_le_bytes());
            }
            d.resize(d.len() + 13, 0);
            assert!(p.image(&d).is_err(), "{bad:?}");
        }
        assert_eq!(head(&p).seq.load(Relaxed), seq);
    }

    #[test]
    fn every_write_leaves_an_even_sequence() {
        let (_mem, mut p) = fresh();
        assert_eq!(head(&p).magic, MAGIC);
        let (seq, image) = (head(&p).seq.load(Relaxed), head(&p).image);
        assert_eq!(seq % 2, 0);

        p.image(&order(9, 5)).unwrap();
        assert_eq!(head(&p).seq.load(Relaxed), seq + 2);
        assert_eq!(head(&p).image, image + 1);
        let want = Look {
            opacity: 1.0,
            dim: 0.5,
            sigma: 13.0,
            x: -3,
            y: 7,
            w: 9,
            h: 5,
            mw: 3,
            mh: 2,
        };
        assert_eq!(head(&p).look, want);
        unsafe {
            assert_eq!(*p.base.add(TEXT_AT + 9 * 5 * 4 - 1), 9);
            assert_eq!(*p.base.add(MIST_AT + 5), 9);
        }

        p.fade(0.0);
        p.fade(0.0);
        assert_eq!(head(&p).seq.load(Relaxed), seq + 4, "没变的不透明度不写");
        assert_eq!(head(&p).image, image + 1, "改不透明度不算换图");
        assert_eq!(head(&p).look.opacity, 0.0);
    }

    #[test]
    fn oversized_or_short_images_are_refused() {
        let (_mem, mut p) = fresh();
        let seq = head(&p).seq.load(Relaxed);
        for (at, size) in [(8, MAX_W + 1), (12, MAX_H + 1), (8, 0)] {
            let mut d = order(8, 8);
            d[at..at + 4].copy_from_slice(&size.to_le_bytes());
            assert!(p.image(&d).is_err());
        }
        let d = order(8, 8);
        assert!(p.image(&d[..d.len() - 1]).is_err());
        assert!(p.image(&d[..ORDER_HEAD - 1]).is_err());
        assert_eq!(head(&p).seq.load(Relaxed), seq);
    }

    #[test]
    fn the_party_bar_is_asked_for_and_answered_once() {
        let (_mem, mut p) = fresh();
        let answer = |p: &Plug, w: u32, h: u32, kind: u32| {
            let h_ = head(p);
            h_.got_w.store(w, Relaxed);
            h_.got_h.store(h, Relaxed);
            h_.got_kind.store(kind, Relaxed);
            h_.got_space.store(HDR10, Relaxed);
            h_.got.store(h_.ask.load(Relaxed), Release);
        };
        let asks = |p: &Plug| head(p).ask.load(Relaxed);

        assert!(p.take().is_none(), "没问过，没东西可取");
        for bad in [(-1, 0, 9, 9), (0, 0, 0, 9), (0, 0, 513, 9), (0, 0, 9, 1025)] {
            p.ask(bad);
            assert_eq!(asks(&p), 0, "{bad:?} 不该要");
        }
        p.ask((2253, 187, 267, 587));
        assert_eq!(asks(&p), 1);
        let want = [0, 1, 2, 3].map(|i| head(&p).want[i].load(Relaxed));
        assert_eq!(want, [2253, 187, 267, 587]);
        assert!(p.take().is_none(), "还没答");
        p.ask((0, 0, 9, 9));
        assert_eq!(asks(&p), 1, "没等到之前不催");

        unsafe { *p.base.add(PARTY_AT + 267 * 587 * 4 - 1) = 77 };
        answer(&p, 267, 587, RGB10);
        let c = p.take().expect("答了就取得到");
        assert_eq!((c.w, c.h, c.kind, c.space), (267, 587, RGB10, HDR10));
        assert!(c.wait < PATIENCE);
        assert_eq!(
            (c.data.len(), c.data[c.data.len() - 1]),
            (267 * 587 * 4, 77)
        );
        assert!(p.take().is_none(), "只取一次");

        for (w, h, kind) in [(513, 9, RGBA8), (9, 1025, RGBA8), (9, 9, 0), (9, 9, 5)] {
            p.ask((0, 0, 9, 9));
            answer(&p, w, h, kind);
            assert!(p.take().is_none(), "越界或不认识的格式当没有");
        }
        p.ask((0, 0, 9, 9));
        let n = asks(&p);
        p.asked = Instant::now().checked_sub(PATIENCE);
        answer(&p, 9, 9, RGBA8);
        assert!(p.take().is_none(), "隔太久的不要");
        p.ask((0, 0, 9, 9));
        assert_eq!(asks(&p), n + 1, "一直不答就重新问");
    }

    #[test]
    fn shm_name_matches_version_and_addon() {
        let want_name = format!("Local\\ChaoZhouStrip{VERSION}");
        assert_eq!(SHM_NAME, want_name);
        let cpp = include_str!("../../addon/chaozhou.cpp");
        assert!(
            cpp.contains(&format!("constexpr uint32_t VERSION = {VERSION};")),
            "chaozhou.cpp VERSION must match plug.rs"
        );
        assert!(
            cpp.contains(&format!("L\"Local\\\\ChaoZhouStrip{VERSION}\"")),
            "chaozhou.cpp shm name must match plug.rs"
        );
        let plug_py = include_str!("../../tools/smoke/plug.py");
        assert!(
            plug_py.contains(&format!("\"Local\\\\ChaoZhouStrip{VERSION}\"")),
            "plug.py shm name must match plug.rs"
        );
    }

    #[test]
    fn the_plugin_counts_only_while_it_beats() {
        let (_mem, p) = fresh();
        assert_eq!(p.plugin(), None, "从没打过");
        let h = head(&p);
        h.plug_w.store(2560, Relaxed);
        h.plug_h.store(1600, Relaxed);
        h.plug_beat.store(now(), Release);
        assert_eq!(p.plugin(), Some((2560, 1600)));
        h.plug_beat.store(now() - per_second() - 1, Release);
        assert_eq!(p.plugin(), None, "停了超过一秒");
    }
}
