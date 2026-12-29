//! Windows 原生 WinRT OCR 引擎：校验 RGBA 像素、白底预合成转 Bgra8、优先匹配简体中文识字组件。

use serde::Serialize;
use windows::{
    core::HSTRING,
    Globalization::Language,
    Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::{OcrEngine, OcrLine},
    Security::Cryptography::CryptographicBuffer,
    Win32::{
        Foundation::RPC_E_CHANGED_MODE,
        System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
    },
};

pub const MAX_DIM: u32 = 8192;
pub const MAX_PIXELS: usize = 16_000_000;
pub const NO_LANG_WHY: &str = "未检测到系统简体中文识字组件";

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct OcrOutcome {
    pub status: String,
    pub text: String,
    pub lines: Vec<String>,
    /// 每行文字在图里的位置 [左, 上, 宽, 高]，和 lines 一一对应；组件会把一行拆成几块且顺序不定，前端按位置重排
    pub boxes: Vec<[f32; 4]>,
    pub language: String,
    pub available_languages: Vec<String>,
    pub why: String,
}

/// 校验并拆解 Raw 二进制载荷：[0..4] 小端宽、[4..8] 小端高、[8..] 连续 RGBA8 像素
pub fn parse_rgba(raw: &[u8]) -> Result<(u32, u32, &[u8]), String> {
    if raw.len() < 8 {
        return Err("图片数据不完整".into());
    }
    let w = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
    let h = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
    if w == 0 || h == 0 || w > MAX_DIM || h > MAX_DIM {
        return Err(format!("图片尺寸超出支持范围（{w}×{h}）"));
    }
    let pixels = (w as usize)
        .checked_mul(h as usize)
        .ok_or_else(|| "图片像素总数溢出".to_string())?;
    if pixels > MAX_PIXELS {
        return Err(format!("图片像素数超出限制（{w}×{h}）"));
    }
    let expected = pixels
        .checked_mul(4)
        .and_then(|n| n.checked_add(8))
        .ok_or_else(|| "图片数据长度溢出".to_string())?;
    if raw.len() != expected {
        return Err("图片像素数据长度与尺寸不匹配".into());
    }
    Ok((w, h, &raw[8..]))
}

#[inline]
pub(crate) fn blend_on_white(channel: u8, alpha: u8) -> u8 {
    match alpha {
        255 => channel,
        0 => 255,
        a => {
            let fg = u16::from(channel) * u16::from(a);
            let bg = 255u16 * u16::from(255 - a);
            ((fg + bg + 127) / 255) as u8
        }
    }
}

/// 将 RGBA8 按白底预合成并转为不透明 Bgra8，消除透明区域干扰识字
pub fn rgba_to_bgra_on_white(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len());
    for px in rgba.as_chunks::<4>().0 {
        let a = px[3];
        out.push(blend_on_white(px[2], a));
        out.push(blend_on_white(px[1], a));
        out.push(blend_on_white(px[0], a));
        out.push(255);
    }
    out
}

/// 从系统已安装语言列表中优先挑出简体中文标签（不回退英文或繁体，避免乱识）
pub fn pick_zh_hans_language(tags: &[String]) -> Option<String> {
    let mut tier_hans: Option<&str> = None;
    let mut tier_hans_sub: Option<&str> = None;
    let mut tier_sg: Option<&str> = None;

    for tag in tags {
        let lower = tag.trim().to_ascii_lowercase();
        if lower == "zh-hans-cn" || lower == "zh-cn" {
            return Some(tag.clone());
        }
        if lower == "zh-hans" && tier_hans.is_none() {
            tier_hans = Some(tag.as_str());
        } else if lower.starts_with("zh-hans-") && tier_hans_sub.is_none() {
            tier_hans_sub = Some(tag.as_str());
        } else if (lower == "zh-sg" || lower.starts_with("zh-sg-")) && tier_sg.is_none() {
            tier_sg = Some(tag.as_str());
        }
    }

    tier_hans.or(tier_hans_sub).or(tier_sg).map(str::to_string)
}

fn error_outcome(why: String, available_languages: Vec<String>) -> OcrOutcome {
    OcrOutcome {
        status: "error".into(),
        available_languages,
        why,
        ..Default::default()
    }
}

fn fake_outcome(raw_fake: &str) -> OcrOutcome {
    let trimmed = raw_fake.trim();
    if trimmed == "no_lang" {
        return OcrOutcome {
            status: "no_lang".into(),
            why: NO_LANG_WHY.into(),
            ..Default::default()
        };
    }
    if trimmed == "empty" {
        return OcrOutcome {
            status: "empty".into(),
            language: "fake".into(),
            available_languages: vec!["fake".into()],
            ..Default::default()
        };
    }
    let lines: Vec<String> = raw_fake
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if lines.is_empty() {
        return OcrOutcome {
            status: "empty".into(),
            language: "fake".into(),
            available_languages: vec!["fake".into()],
            ..Default::default()
        };
    }
    OcrOutcome {
        status: "ok".into(),
        text: lines.join("\n"),
        lines,
        boxes: Vec::new(),
        language: "fake".into(),
        available_languages: vec!["fake".into()],
        why: String::new(),
    }
}

struct RoGuard(bool);

impl Drop for RoGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                RoUninitialize();
            }
        }
    }
}

/// 一行里所有字的外框；读不到位置时给全 0，前端就不重排
fn line_box(line: &OcrLine) -> [f32; 4] {
    let Ok(words) = line.Words() else {
        return [0.0; 4];
    };
    let rects: Vec<[f32; 4]> = (0..words.Size().unwrap_or(0))
        .filter_map(|i| words.GetAt(i).and_then(|w| w.BoundingRect()).ok())
        .map(|r| [r.X, r.Y, r.X + r.Width, r.Y + r.Height])
        .collect();
    outer_box(&rects)
}

fn outer_box(rects: &[[f32; 4]]) -> [f32; 4] {
    let Some(first) = rects.first() else {
        return [0.0; 4];
    };
    let o = rects.iter().fold(*first, |a, r| {
        [
            a[0].min(r[0]),
            a[1].min(r[1]),
            a[2].max(r[2]),
            a[3].max(r[3]),
        ]
    });
    [o[0], o[1], o[2] - o[0], o[3] - o[1]]
}

fn run_winrt_ocr(w: u32, h: u32, bgra: Vec<u8>) -> OcrOutcome {
    let init_owned = match unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
        Ok(()) => true,
        Err(e) if e.code() == RPC_E_CHANGED_MODE => false,
        Err(e) => {
            return error_outcome(
                format!("初始化系统识字环境失败（0x{:08X}）", e.code().0 as u32),
                Vec::new(),
            );
        }
    };
    let _ro = RoGuard(init_owned);

    let max_dim = OcrEngine::MaxImageDimension().unwrap_or(MAX_DIM);
    if w > max_dim || h > max_dim {
        return error_outcome(
            format!("图片边长超过系统识字上限（{w}×{h}，上限 {max_dim}）"),
            Vec::new(),
        );
    }

    let avail_view = match OcrEngine::AvailableRecognizerLanguages() {
        Ok(v) => v,
        Err(e) => {
            return error_outcome(
                format!("读取系统识字语言列表失败（0x{:08X}）", e.code().0 as u32),
                Vec::new(),
            );
        }
    };
    let mut available_languages = Vec::new();
    let count = avail_view.Size().unwrap_or(0);
    for i in 0..count {
        if let Ok(lang) = avail_view.GetAt(i) {
            if let Ok(tag) = lang.LanguageTag() {
                available_languages.push(tag.to_string());
            }
        }
    }

    let Some(chosen) = pick_zh_hans_language(&available_languages) else {
        return OcrOutcome {
            status: "no_lang".into(),
            available_languages,
            why: NO_LANG_WHY.into(),
            ..Default::default()
        };
    };

    let lang = match Language::CreateLanguage(&HSTRING::from(&chosen)) {
        Ok(l) => l,
        Err(e) => {
            return error_outcome(
                format!("创建识字语言对象失败（0x{:08X}）", e.code().0 as u32),
                available_languages,
            );
        }
    };

    let engine = match OcrEngine::TryCreateFromLanguage(&lang) {
        Ok(eng) => eng,
        Err(e) => {
            return error_outcome(
                format!("启动系统识字引擎失败（0x{:08X}）", e.code().0 as u32),
                available_languages,
            );
        }
    };

    let buf = match CryptographicBuffer::CreateFromByteArray(&bgra) {
        Ok(b) => b,
        Err(e) => {
            return error_outcome(
                format!("创建图像缓冲区失败（0x{:08X}）", e.code().0 as u32),
                available_languages,
            );
        }
    };

    let bitmap = match SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
        &buf,
        BitmapPixelFormat::Bgra8,
        w as i32,
        h as i32,
        BitmapAlphaMode::Ignore,
    ) {
        Ok(bm) => bm,
        Err(e) => {
            return error_outcome(
                format!("构造识字位图失败（0x{:08X}）", e.code().0 as u32),
                available_languages,
            );
        }
    };

    let op = match engine.RecognizeAsync(&bitmap) {
        Ok(op) => op,
        Err(e) => {
            return error_outcome(
                format!("发起识字任务失败（0x{:08X}）", e.code().0 as u32),
                available_languages,
            );
        }
    };

    let result = match op.join() {
        Ok(r) => r,
        Err(e) => {
            return error_outcome(
                format!("系统识字执行失败（0x{:08X}）", e.code().0 as u32),
                available_languages,
            );
        }
    };

    let ocr_lines = match result.Lines() {
        Ok(l) => l,
        Err(e) => {
            return error_outcome(
                format!("读取识字结果失败（0x{:08X}）", e.code().0 as u32),
                available_languages,
            );
        }
    };

    let mut lines = Vec::new();
    let mut boxes = Vec::new();
    let line_count = ocr_lines.Size().unwrap_or(0);
    for i in 0..line_count {
        if let Ok(line) = ocr_lines.GetAt(i) {
            if let Ok(raw_text) = line.Text() {
                let text = raw_text.to_string();
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    lines.push(trimmed.to_string());
                    boxes.push(line_box(&line));
                }
            }
        }
    }

    if lines.is_empty() {
        return OcrOutcome {
            status: "empty".into(),
            language: chosen,
            available_languages,
            ..Default::default()
        };
    }

    OcrOutcome {
        status: "ok".into(),
        text: lines.join("\n"),
        lines,
        boxes,
        language: chosen,
        available_languages,
        why: String::new(),
    }
}

fn recognize_rgba_with_fake(raw: &[u8], fake: Option<&str>) -> Result<OcrOutcome, String> {
    let (w, h, rgba) = parse_rgba(raw)?;
    if let Some(val) = fake.filter(|s| !s.is_empty()) {
        return Ok(fake_outcome(val));
    }
    let bgra = rgba_to_bgra_on_white(rgba);
    let outcome = std::thread::spawn(move || run_winrt_ocr(w, h, bgra))
        .join()
        .map_err(|_| "系统识字线程异常退出".to_string())?;
    Ok(outcome)
}

/// 对 Tauri Raw 二进制载荷执行本地 WinRT OCR 识字（支持 CZ_OCR_FAKE 环境变量）
pub fn recognize_rgba(raw: &[u8]) -> Result<OcrOutcome, String> {
    let fake = std::env::var("CZ_OCR_FAKE").ok();
    recognize_rgba_with_fake(raw, fake.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outer_box_covers_all_words_and_empty_is_zero() {
        assert_eq!(outer_box(&[]), [0.0; 4]);
        assert_eq!(
            outer_box(&[[10.0, 5.0, 20.0, 15.0], [30.0, 4.0, 42.0, 16.0]]),
            [10.0, 4.0, 32.0, 12.0]
        );
    }

    fn pack_rgba(w: u32, h: u32, pixels: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + pixels.len());
        out.extend_from_slice(&w.to_le_bytes());
        out.extend_from_slice(&h.to_le_bytes());
        out.extend_from_slice(pixels);
        out
    }

    #[test]
    fn parse_rgba_validates_header_and_bounds() {
        assert!(parse_rgba(&[]).is_err());
        assert!(parse_rgba(&[1, 0, 0, 0, 1, 0, 0]).is_err());
        assert!(parse_rgba(&pack_rgba(0, 1, &[])).is_err());
        assert!(parse_rgba(&pack_rgba(1, 0, &[])).is_err());
        assert!(parse_rgba(&pack_rgba(8193, 1, &[])).is_err());
        assert!(parse_rgba(&pack_rgba(1, 8193, &[])).is_err());
        assert!(parse_rgba(&pack_rgba(5000, 5000, &[])).is_err());
        assert!(parse_rgba(&pack_rgba(2, 2, &[0u8; 12])).is_err());
        assert!(parse_rgba(&pack_rgba(2, 2, &[0u8; 20])).is_err());

        let px = [10u8, 20, 30, 255, 40, 50, 60, 128];
        let payload = pack_rgba(2, 1, &px);
        let (w, h, got) = parse_rgba(&payload).unwrap();
        assert_eq!((w, h), (2, 1));
        assert_eq!(got, &px);
    }

    #[test]
    fn rgba_to_bgra_blends_on_white_and_swaps_rb() {
        // 像素1：纯透明黑 -> 纯白 (255,255,255,255)
        // 像素2：不透明红 (200,50,10,255) -> BGRA (10,50,200,255)
        // 像素3：半透明蓝 (0,0,255,128) -> R=127, G=127, B=255, A=255
        let src = [0u8, 0, 0, 0, 200, 50, 10, 255, 0, 0, 255, 128];
        let dst = rgba_to_bgra_on_white(&src);
        assert_eq!(
            dst,
            vec![255, 255, 255, 255, 10, 50, 200, 255, 255, 127, 127, 255]
        );
    }

    #[test]
    fn picks_only_simplified_chinese_tags() {
        assert_eq!(pick_zh_hans_language(&[]), None);
        assert_eq!(
            pick_zh_hans_language(&["en-US".into(), "zh-Hant-TW".into(), "ja-JP".into()]),
            None
        );
        assert_eq!(
            pick_zh_hans_language(&["en-US".into(), "zh-Hans-CN".into()]),
            Some("zh-Hans-CN".into())
        );
        assert_eq!(
            pick_zh_hans_language(&["zh-sg".into(), "zh-hans".into(), "zh-CN".into()]),
            Some("zh-CN".into())
        );
        assert_eq!(
            pick_zh_hans_language(&["zh-SG".into(), "zh-Hans-HK".into(), "zh-Hans".into()]),
            Some("zh-Hans".into())
        );
        assert_eq!(
            pick_zh_hans_language(&["en-US".into(), "ZH-SG".into()]),
            Some("ZH-SG".into())
        );
    }

    #[test]
    fn fake_hook_handles_no_lang_empty_and_multiline() {
        let valid = pack_rgba(1, 1, &[255, 255, 255, 255]);
        assert!(recognize_rgba_with_fake(&[1, 2, 3], Some("ok")).is_err());

        let no_lang = recognize_rgba_with_fake(&valid, Some("no_lang")).unwrap();
        assert_eq!(no_lang.status, "no_lang");
        assert_eq!(no_lang.why, NO_LANG_WHY);

        let empty = recognize_rgba_with_fake(&valid, Some("empty")).unwrap();
        assert_eq!(empty.status, "empty");
        assert_eq!(empty.language, "fake");

        let ok =
            recognize_rgba_with_fake(&valid, Some("  启动轴 \r\n\n 穗穗：E AAA R Q  ")).unwrap();
        assert_eq!(ok.status, "ok");
        assert_eq!(ok.language, "fake");
        assert_eq!(ok.lines, vec!["启动轴", "穗穗：E AAA R Q"]);
        assert_eq!(ok.text, "启动轴\n穗穗：E AAA R Q");
    }

    #[test]
    fn real_winrt_ocr_smoke_does_not_panic() {
        let px = vec![255u8; 64 * 32 * 4];
        let payload = pack_rgba(64, 32, &px);
        let outcome = recognize_rgba(&payload).expect("真实 WinRT OCR 调用不应崩溃");
        assert!(
            matches!(
                outcome.status.as_str(),
                "ok" | "no_lang" | "empty" | "error"
            ),
            "非法状态: {outcome:?}"
        );
        println!(
            "[ocr-smoke] status={} lang={} avail={:?} why={} text={:?}",
            outcome.status,
            outcome.language,
            outcome.available_languages,
            outcome.why,
            outcome.text
        );
    }
}
