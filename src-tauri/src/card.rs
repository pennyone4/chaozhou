//! 读取排轴卡片里的二维码：子进程隔离执行，支持五档双三次放大与超时强停。
//! 通信格式：stdin/IPC 二进制为 4 字节小端宽 + 4 字节小端高 + 8 位灰度像素；子进程 stdout 输出 JSON。

use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    io::{self, Read, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering::SeqCst},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW};

pub const READ_CARD_ARG: &str = "--read-card";
pub const READ_CARD_TIMEOUT_ARG: &str = "--read-card-timeout-ms";
pub const MAX_PIXELS: usize = 40_000_000;
const SUBPROCESS_TIMEOUT: Duration = Duration::from_secs(8);
// 子进程自保时限略大于主程序超时，主程序活着时由主程序先报超时；主程序没了子进程也能自己退
const WORKER_DEFAULT_TIMEOUT: Duration = Duration::from_millis(8_500);
const LOG_MAX_LINES: usize = 100;
const LOG_MAX_CHARS: usize = 300;

/// 放大的几档，按这个次序试，读出来就停（照搬参考实现）
const STEPS: [f32; 5] = [1.0, 2.0, 3.0, 1.5, 2.5];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadResult {
    pub text: String,
    pub seen: bool,
    /// 成功读出的是第几档（1 到 5）；未读出为 0
    #[serde(default)]
    pub step: u8,
    /// 读码本身出错时的短中文原因（带系统错误号或退出码）；正常及无码/读不全时为空
    #[serde(default)]
    pub why: String,
    /// 被新图或关窗主动取消
    #[serde(default)]
    pub cancelled: bool,
}

fn err_res(why: String) -> ReadResult {
    ReadResult {
        why,
        ..Default::default()
    }
}

fn os_err(e: &io::Error) -> String {
    match e.raw_os_error() {
        Some(code) => format!("系统错误 {code}"),
        None => e.to_string(),
    }
}

fn format_timeout(d: Duration) -> String {
    let ms = d.as_millis();
    if ms.is_multiple_of(1000) {
        format!("{} 秒", ms / 1000)
    } else {
        format!("{:.1} 秒", d.as_secs_f32())
    }
}

/// 去掉换行、控制字符换空格，并按字符数截断至 300 字
pub fn sanitize_log_line(line: &str) -> String {
    line.chars()
        .filter(|&c| c != '\r' && c != '\n')
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(LOG_MAX_CHARS)
        .collect()
}

/// Unix 秒转 UTC 时间串（Howard Hinnant 日历算法，零额外依赖）
fn format_utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let tod = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let mut y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    if m <= 2 {
        y += 1;
    }
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}Z",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}

/// 往 import.log 追加一行，最多保留最近 100 行；任何读写错误都静默忽略
pub fn append_log(path: &Path, line: &str) {
    let clean = sanitize_log_line(line);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| format_utc(d.as_secs()))
        .unwrap_or_else(|_| "0000-00-00 00:00:00Z".into());
    let mut lines: Vec<String> = match std::fs::read_to_string(path) {
        Ok(s) => s.lines().map(ToOwned::to_owned).collect(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(_) => return,
    };
    lines.push(format!("{ts} {clean}"));
    if lines.len() > LOG_MAX_LINES {
        let drop_n = lines.len() - LOG_MAX_LINES;
        lines.drain(0..drop_n);
    }
    if let Some(dir) = path.parent() {
        if std::fs::create_dir_all(dir).is_err() {
            return;
        }
    }
    let mut body = lines.join("\n");
    body.push('\n');
    let _ = std::fs::write(path, body);
}

/// 管理当前读码子进程（同一时刻最多 1 个，新图或关窗立刻终止旧进程）与 import.log 串行写入
#[derive(Clone)]
pub struct Runner {
    active: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    spawn_lock: Arc<Mutex<()>>,
    log_lock: Arc<Mutex<()>>,
    log_path: PathBuf,
}

impl Runner {
    pub fn new(log_path: PathBuf) -> Self {
        Self {
            active: Arc::new(Mutex::new(None)),
            spawn_lock: Arc::new(Mutex::new(())),
            log_lock: Arc::new(Mutex::new(())),
            log_path,
        }
    }

    /// 通知正在跑的读码子进程立刻停止
    pub fn cancel(&self) {
        if let Some(flag) = self.active.lock().unwrap_or_else(|e| e.into_inner()).take() {
            flag.store(true, SeqCst);
        }
    }

    /// 追加一条导入记录（失败静默）
    pub fn log(&self, line: &str) {
        let _g = self.log_lock.lock().unwrap_or_else(|e| e.into_inner());
        append_log(&self.log_path, line);
    }

    /// 校验传参，取消旧任务，并串行拉起自身 `--read-card` 子进程
    pub fn read(&self, payload: &[u8]) -> Result<ReadResult, String> {
        parse_gray(payload)?;
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(prev) = active.replace(cancel.clone()) {
                prev.store(true, SeqCst);
            }
        }
        let exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => {
                self.clear_if_same(&cancel);
                return Ok(err_res(format!("找不到程序路径（{}）", os_err(&e))));
            }
        };
        let res = {
            let _g = self.spawn_lock.lock().unwrap_or_else(|e| e.into_inner());
            if cancel.load(SeqCst) {
                ReadResult {
                    cancelled: true,
                    ..Default::default()
                }
            } else {
                run_sub_cancellable(
                    &exe,
                    &[READ_CARD_ARG],
                    payload,
                    SUBPROCESS_TIMEOUT,
                    Some(&cancel),
                )
            }
        };
        self.clear_if_same(&cancel);
        Ok(res)
    }

    fn clear_if_same(&self, cancel: &Arc<AtomicBool>) {
        let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if active.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, cancel)) {
            *active = None;
        }
    }
}

/// 解析 `--read-card-timeout-ms <毫秒>`，没传就用默认 8.5 秒
pub fn worker_timeout_from_args(args: &[OsString]) -> Duration {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == READ_CARD_TIMEOUT_ARG {
            if let Some(v) = it
                .next()
                .and_then(|s| s.to_str())
                .and_then(|s| s.parse::<u64>().ok())
            {
                return Duration::from_millis(v.max(50));
            }
        }
    }
    WORKER_DEFAULT_TIMEOUT
}

/// 校验并拆解二进制灰度图：宽、高各 4 字节小端，后面是 w*h 字节灰度
pub fn parse_gray(data: &[u8]) -> Result<(usize, usize, &[u8]), String> {
    if data.len() < 8 {
        return Err("传参不完整".into());
    }
    let w = u32::from_le_bytes(data[0..4].try_into().unwrap()) as usize;
    let h = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
    if w == 0 || h == 0 {
        return Err("图片宽高不能为 0".into());
    }
    let pixels = w.checked_mul(h).ok_or_else(|| "图片尺寸溢出".to_string())?;
    if pixels > MAX_PIXELS {
        return Err("图片超过 4000 万像素".into());
    }
    if data.len() != 8 + pixels {
        return Err("灰度数据长度对不上".into());
    }
    Ok((w, h, &data[8..]))
}

/// 双三次（Catmull-Rom）放大，格子的边不糊（照搬参考实现）
fn zoom(px: &[u8], w: usize, h: usize, k: f32) -> (Vec<u8>, usize, usize) {
    let taps = |i: usize, n: usize| {
        let c = (i as f32 + 0.5) / k - 0.5;
        let b = c.floor();
        let t = c - b;
        let f = [
            ((-0.5 * t + 1.0) * t - 0.5) * t,
            (1.5 * t - 2.5) * t * t + 1.0,
            ((-1.5 * t + 2.0) * t + 0.5) * t,
            (0.5 * t - 0.5) * t * t,
        ];
        let at = [0, 1, 2, 3].map(|j| (b as isize - 1 + j).clamp(0, n as isize - 1) as usize);
        (at, f)
    };
    let (nw, nh) = ((w as f32 * k) as usize, (h as f32 * k) as usize);
    let cols: Vec<_> = (0..nw).map(|x| taps(x, w)).collect();
    let mut mid = vec![0f32; nw * h];
    for y in 0..h {
        for (x, (a, f)) in cols.iter().enumerate() {
            mid[y * nw + x] = (0..4).map(|j| px[y * w + a[j]] as f32 * f[j]).sum();
        }
    }
    let mut out = vec![0u8; nw * nh];
    for y in 0..nh {
        let (a, f) = taps(y, h);
        for x in 0..nw {
            let v: f32 = (0..4).map(|j| mid[a[j] * nw + x] * f[j]).sum();
            out[y * nw + x] = v.round().clamp(0.0, 255.0) as u8;
        }
    }
    (out, nw, nh)
}

/// 单档扫图：返回 (CZ 开头内容, 是否见过二维码格子却解不出)
fn scan_step(px: &[u8], w: usize, h: usize) -> (Option<String>, bool) {
    let mut img = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| px[y * w + x]);
    let grids = img.detect_grids();
    let mut saw_bad = false;
    for g in &grids {
        match g.decode() {
            Ok((_, s)) if s.starts_with("CZ") => return (Some(s), false),
            Ok(_) => {}
            Err(_) => saw_bad = true,
        }
    }
    (None, saw_bad)
}

/// 按五档次序读图，读到 CZ 开头即停；放大后超过 4000 万像素的那一档跳过
pub fn scan_gray(px: &[u8], w: usize, h: usize) -> ReadResult {
    let mut seen = false;
    for (idx, &k) in STEPS.iter().enumerate() {
        let same = (k - 1.0).abs() < f32::EPSILON;
        let (nw, nh) = if same {
            (w, h)
        } else {
            ((w as f32 * k) as usize, (h as f32 * k) as usize)
        };
        if nw == 0 || nh == 0 || nw.saturating_mul(nh) > MAX_PIXELS {
            continue;
        }
        let (hit, bad) = if same {
            scan_step(px, w, h)
        } else {
            let (z, zw, zh) = zoom(px, w, h, k);
            scan_step(&z, zw, zh)
        };
        if let Some(text) = hit {
            return ReadResult {
                text,
                seen: false,
                step: (idx + 1) as u8,
                why: String::new(),
                cancelled: false,
            };
        }
        seen |= bad;
    }
    ReadResult {
        text: String::new(),
        seen,
        step: 0,
        why: String::new(),
        cancelled: false,
    }
}

/// `--read-card` 子进程入口：先起自保定时器，再从标准输入读灰度、标准输出写 JSON
pub fn run_worker(timeout: Duration) {
    std::thread::spawn(move || {
        std::thread::sleep(timeout);
        std::process::exit(2);
    });
    let mut buf = Vec::new();
    let cap = (8 + MAX_PIXELS + 1) as u64;
    if io::stdin().take(cap).read_to_end(&mut buf).is_err() {
        std::process::exit(1);
    }
    let Ok((w, h, px)) = parse_gray(&buf) else {
        std::process::exit(1);
    };
    let res = scan_gray(px, w, h);
    let mut out = io::stdout().lock();
    if serde_json::to_writer(&mut out, &res).is_err() || out.flush().is_err() {
        std::process::exit(1);
    }
}

/// 在低优先级无窗口子进程中执行读码，支持超时/取消强停并返回可读的失败原因
pub fn run_sub_cancellable(
    exe: &Path,
    args: &[&str],
    payload: &[u8],
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> ReadResult {
    let flags = CREATE_NO_WINDOW.0 | BELOW_NORMAL_PRIORITY_CLASS.0;
    let mut child = match Command::new(exe)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(flags)
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return err_res(format!("读码进程起不来（{}）", os_err(&e))),
    };

    let writer = child.stdin.take().map(|mut stdin| {
        let data = payload.to_vec();
        std::thread::spawn(move || {
            let _ = stdin.write_all(&data);
            let _ = stdin.flush();
        })
    });
    let reader = child.stdout.take().map(|mut stdout| {
        std::thread::spawn(move || {
            let mut out = Vec::new();
            let _ = stdout.by_ref().take(1_048_576).read_to_end(&mut out);
            out
        })
    });

    let deadline = Instant::now() + timeout;
    let outcome = loop {
        if cancel.is_some_and(|c| c.load(SeqCst)) {
            let _ = child.kill();
            let _ = child.wait();
            break Err(ReadResult {
                cancelled: true,
                ..Default::default()
            });
        }
        match child.try_wait() {
            Ok(Some(st)) => break Ok(st),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(err_res(format!("超时（{}）", format_timeout(timeout))));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(err_res(format!("等待读码进程出错（{}）", os_err(&e))));
            }
        }
    };

    if let Some(w) = writer {
        let _ = w.join();
    }
    let raw_out = reader.and_then(|r| r.join().ok()).unwrap_or_default();

    match outcome {
        Err(res) => res,
        Ok(st) if !st.success() => {
            let code = st
                .code()
                .map_or_else(|| "无".to_string(), |c| c.to_string());
            err_res(format!("读码进程异常退出（退出码 {code}）"))
        }
        Ok(_) => serde_json::from_slice(&raw_out)
            .unwrap_or_else(|_| err_res(format!("读码结果读不懂（{} 字节）", raw_out.len()))),
    }
}

/// 在低优先级无窗口子进程中执行读码
#[cfg(test)]
pub fn run_sub(exe: &Path, args: &[&str], payload: &[u8], timeout: Duration) -> ReadResult {
    run_sub_cancellable(exe, args, payload, timeout, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn repo(rel: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(rel)
    }

    fn pack_gray(w: u32, h: u32, px: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + px.len());
        out.extend_from_slice(&w.to_le_bytes());
        out.extend_from_slice(&h.to_le_bytes());
        out.extend_from_slice(px);
        out
    }

    fn load_png_rgb_and_gray(rel: &str) -> (usize, usize, Vec<[u8; 3]>, Vec<u8>) {
        let file = std::fs::File::open(repo(rel)).expect("打不开测试图片");
        let mut dec = png::Decoder::new(std::io::BufReader::new(file));
        dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = dec.read_info().unwrap();
        let mut buf = vec![0u8; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        let (w, h) = (info.width as usize, info.height as usize);
        let raw = &buf[..info.buffer_size()];
        let mut rgb = Vec::with_capacity(w * h);
        let mut gray = Vec::with_capacity(w * h);
        let blend = |c: u8, a: u8| -> u8 {
            let af = f32::from(a) / 255.0;
            (f32::from(c) * af + 255.0 * (1.0 - af))
                .round()
                .clamp(0.0, 255.0) as u8
        };
        let to_gray = |r: u8, g: u8, b: u8| -> u8 {
            (f32::from(r) * 0.299 + f32::from(g) * 0.587 + f32::from(b) * 0.114)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        match info.color_type {
            png::ColorType::Rgb => {
                for &[r, g, b] in raw.as_chunks::<3>().0 {
                    rgb.push([r, g, b]);
                    gray.push(to_gray(r, g, b));
                }
            }
            png::ColorType::Rgba => {
                for &[r0, g0, b0, a] in raw.as_chunks::<4>().0 {
                    let (r, g, b) = (blend(r0, a), blend(g0, a), blend(b0, a));
                    rgb.push([r, g, b]);
                    gray.push(to_gray(r, g, b));
                }
            }
            png::ColorType::Grayscale => {
                for &v in raw {
                    rgb.push([v, v, v]);
                    gray.push(v);
                }
            }
            png::ColorType::GrayscaleAlpha => {
                for &[v0, a] in raw.as_chunks::<2>().0 {
                    let v = blend(v0, a);
                    rgb.push([v, v, v]);
                    gray.push(v);
                }
            }
            other => panic!("未处理的色彩类型: {other:?}"),
        }
        (w, h, rgb, gray)
    }

    #[test]
    fn reads_four_golden_cards_and_rejects_plain_screenshot() {
        let (w1, h1, _, g1) = load_png_rgb_and_gray("_collab/golden/m2-card/shots/card-tall.png");
        let (w2, h2, _, g2) = load_png_rgb_and_gray("_collab/golden/m2-card/shots/card-wide.png");
        let (w3, h3, _, g3) =
            load_png_rgb_and_gray("_collab/golden/m2-card/shots/card-tall-long.png");
        let (w4, h4, _, g4) =
            load_png_rgb_and_gray("_collab/golden/m2-card/shots/card-wide-long.png");

        let r1 = scan_gray(&g1, w1, h1);
        let r2 = scan_gray(&g2, w2, h2);
        let r3 = scan_gray(&g3, w3, h3);
        let r4 = scan_gray(&g4, w4, h4);

        for (name, r) in [
            ("card-tall", &r1),
            ("card-wide", &r2),
            ("card-tall-long", &r3),
            ("card-wide-long", &r4),
        ] {
            assert!(
                r.text.starts_with("CZ1:"),
                "{name} 应读出 CZ1:，实际: {r:?}"
            );
            assert!(!r.seen, "{name} 读出后 seen 应为 false");
        }
        assert_eq!(r1.text, r2.text, "同一条轴的竖版与横版码内容应完全相同");
        assert_eq!(r3.text, r4.text, "超长轴的竖版与横版码内容应完全相同");

        let (ws, hs, _, gs) =
            load_png_rgb_and_gray("_collab/golden/m0-ui-v3/shots/workbench-edit.png");
        let rs = scan_gray(&gs, ws, hs);
        assert!(rs.text.is_empty(), "无码截图不应读出内容: {rs:?}");
        assert!(!rs.seen, "无码截图 seen 应为 false");
    }

    #[test]
    fn damaged_qr_sets_seen_true_and_text_empty() {
        let (w, h, rgb, mut gray) =
            load_png_rgb_and_gray("_collab/golden/m2-card/shots/card-tall.png");
        let (mut x0, mut x1, mut y0, mut y1) = (w, 0usize, h, 0usize);
        for y in 0..h {
            for x in 0..w {
                if rgb[y * w + x] == [241, 242, 244] {
                    x0 = x0.min(x);
                    x1 = x1.max(x);
                    y0 = y0.min(y);
                    y1 = y1.max(y);
                }
            }
        }
        assert!(x1 > x0 && y1 > y0, "应能定位到卡片里的二维码浅底框");
        let (bw, bh) = (x1 - x0 + 1, y1 - y0 + 1);
        // 保留三个定位角，涂坏中右下数据区让格子能认到但纠错不过
        let rx0 = x0 + (bw * 32) / 100;
        let ry0 = y0 + (bh * 32) / 100;
        let rx1 = (rx0 + (bw * 56) / 100).min(x1);
        let ry1 = (ry0 + (bh * 56) / 100).min(y1);
        for y in ry0..=ry1 {
            for x in rx0..=rx1 {
                gray[y * w + x] = 20;
            }
        }
        let res = scan_gray(&gray, w, h);
        assert!(res.text.is_empty(), "码盖坏后 text 应为空: {res:?}");
        assert!(res.seen, "码盖坏后 seen 应为 true: {res:?}");
    }

    #[test]
    fn validates_params_and_handles_1x1_cleanly() {
        assert!(parse_gray(&[]).is_err(), "空数据应拒绝");
        assert!(parse_gray(&[1, 0, 0, 0]).is_err(), "不足 8 字节应拒绝");
        assert!(parse_gray(&pack_gray(0, 10, &[])).is_err(), "宽为 0 应拒绝");
        assert!(parse_gray(&pack_gray(10, 0, &[])).is_err(), "高为 0 应拒绝");
        assert!(
            parse_gray(&pack_gray(2, 2, &[1, 2, 3])).is_err(),
            "长度不足应拒绝"
        );
        assert!(
            parse_gray(&pack_gray(2, 2, &[1, 2, 3, 4, 5])).is_err(),
            "长度超出应拒绝"
        );
        // 超 4000 万像素（只带头部也先被像素上限拦截）
        let mut huge = Vec::with_capacity(8);
        huge.extend_from_slice(&8000u32.to_le_bytes());
        huge.extend_from_slice(&5001u32.to_le_bytes());
        assert!(parse_gray(&huge).is_err(), "超过 4000 万像素应拒绝");

        let one = pack_gray(1, 1, &[128]);
        let (w, h, px) = parse_gray(&one).expect("1x1 应合法");
        assert_eq!((w, h, px), (1, 1, &[128u8][..]));
        assert_eq!(scan_gray(px, w, h), ReadResult::default());
    }

    #[test]
    fn subprocess_reports_four_failure_reasons() {
        let payload = pack_gray(1, 1, &[42]);

        let missing_path = std::env::temp_dir()
            .join("chaozhou-no-such-dir-9f8e7d")
            .join("missing.exe");
        let missing = run_sub(&missing_path, &[], &payload, Duration::from_secs(2));
        assert!(missing.text.is_empty(), "起不来 text 应为空");
        assert!(
            missing.why.contains("起不来") && missing.why.contains("系统错误"),
            "起不来原因应含系统错误号，实际: {}",
            missing.why
        );

        let start = Instant::now();
        let timed = run_sub(
            Path::new("powershell.exe"),
            &["-NoProfile", "-Command", "Start-Sleep -Seconds 30"],
            &payload,
            Duration::from_millis(350),
        );
        let took = start.elapsed();
        assert!(timed.text.is_empty(), "超时 text 应为空");
        assert!(
            timed.why.contains("超时"),
            "超时原因应含超时: {}",
            timed.why
        );
        assert!(
            took < Duration::from_secs(3),
            "超时强停不应卡住，实际耗时 {took:?}"
        );

        let failed = run_sub(
            Path::new("cmd.exe"),
            &["/C", "exit", "7"],
            &payload,
            Duration::from_secs(2),
        );
        assert!(failed.text.is_empty(), "非零退出 text 应为空");
        assert!(
            failed.why.contains("退出码 7"),
            "非零退出原因应含退出码，实际: {}",
            failed.why
        );

        let garbled = run_sub(
            Path::new("cmd.exe"),
            &["/C", "echo", "not-json"],
            &payload,
            Duration::from_secs(2),
        );
        assert!(garbled.text.is_empty(), "坏输出 text 应为空");
        assert!(
            garbled.why.contains("读不懂"),
            "坏输出原因应含读不懂，实际: {}",
            garbled.why
        );
    }

    #[test]
    fn import_log_caps_at_100_lines_and_sanitizes() {
        let d = std::env::temp_dir().join(format!("chaozhou-log-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = d.join("import.log");
        for i in 1..=118 {
            append_log(&p, &format!("第{i}条"));
        }
        append_log(&p, "带\r\n换行\t字段");
        let long: String = "字".repeat(400);
        append_log(&p, &long);

        let raw = std::fs::read_to_string(&p).expect("应能读到 import.log");
        let lines: Vec<&str> = raw.lines().collect();
        assert_eq!(lines.len(), 100, "应只留最近 100 行");
        assert!(
            lines[0].ends_with(" 第21条"),
            "最早应为第 21 条: {}",
            lines[0]
        );
        assert!(
            lines[98].ends_with(" 带换行 字段"),
            "换行应去掉、控制符换空格: {}",
            lines[98]
        );
        let last_msg = lines[99].split_once("Z ").map(|x| x.1).unwrap_or("");
        assert_eq!(last_msg.chars().count(), 300, "单条记录应截到 300 字");
        // 目录路径不可写时应静默忽略，不崩溃
        append_log(&d, "写不进去");
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(format_utc(0), "1970-01-01 00:00:00Z");
    }

    #[test]
    fn cancel_stops_running_subprocess_promptly() {
        let payload = pack_gray(1, 1, &[1]);
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(250));
            flag.store(true, SeqCst);
        });
        let start = Instant::now();
        let res = run_sub_cancellable(
            Path::new("powershell.exe"),
            &["-NoProfile", "-Command", "Start-Sleep -Seconds 30"],
            &payload,
            Duration::from_secs(10),
            Some(&cancel),
        );
        assert!(res.cancelled && res.why.is_empty(), "应标记为取消: {res:?}");
        assert!(start.elapsed() < Duration::from_secs(3), "取消应尽快停下");
    }

    #[test]
    fn worker_exits_on_its_own_without_parent_killing_it() {
        // 测试当前编译出的 run_worker：被拉起时按传参时限起自保表，即使 stdin 一直不关也会自己退出
        if let Some(ms) = std::env::var("CZ_TEST_WORKER_TIMEOUT_MS")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
        {
            run_worker(Duration::from_millis(ms));
            return;
        }
        assert_eq!(
            worker_timeout_from_args(&[READ_CARD_ARG.into()]),
            WORKER_DEFAULT_TIMEOUT
        );
        assert_eq!(
            worker_timeout_from_args(&[
                READ_CARD_ARG.into(),
                READ_CARD_TIMEOUT_ARG.into(),
                "450".into()
            ]),
            Duration::from_millis(450)
        );

        let exe = std::env::current_exe().expect("应能取得当前测试程序路径");
        let mut child = Command::new(exe)
            .args([
                "--exact",
                "card::tests::worker_exits_on_its_own_without_parent_killing_it",
                "--nocapture",
            ])
            .env("CZ_TEST_WORKER_TIMEOUT_MS", "450")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()
            .expect("应能起自保子进程");
        let _keep_stdin = child.stdin.take();
        let start = Instant::now();
        let exited = loop {
            if let Some(st) = child.try_wait().unwrap() {
                break Some(st);
            }
            if start.elapsed() > Duration::from_secs(3) {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let st = exited.expect("子进程应在自保时限内自己退出");
        assert_eq!(st.code(), Some(2), "自保退出码应为 2");
        assert!(start.elapsed() >= Duration::from_millis(350));
    }
}
