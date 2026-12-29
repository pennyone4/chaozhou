//! 全屏冻结框选截屏：普通置顶 Win32 选区窗处理自身消息，零底层钩子。
//! 视觉对齐 _collab/golden/m3-import/shots/snip-overlay.png：62% 暗幕 + 原清晰度亮窗 + 纸白细框 + 暖金 L 形四角标尺 + 尺寸标牌 + 顶部提示条。

use crate::save;
use std::{
    ffi::OsStr,
    mem::size_of,
    path::PathBuf,
    ptr::{null, null_mut},
};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{
            BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW,
            CreateRoundRectRgn, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint,
            FillRect, FillRgn, FrameRgn, GdiFlush, GetDC, GetDeviceCaps, GetMonitorInfoW,
            InvalidateRect, MonitorFromPoint, ReleaseDC, SelectObject, SetBkMode, SetTextColor,
            BACKGROUND_MODE, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, DT_CENTER,
            DT_NOCLIP, DT_SINGLELINE, DT_VCENTER, HBITMAP, HBRUSH, HDC, HFONT, HGDIOBJ, HRGN,
            LOGPIXELSX, MONITORINFO, MONITOR_DEFAULTTOPRIMARY, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
        },
        UI::{
            Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE},
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetSystemMetrics,
                GetWindowLongPtrW, LoadCursorW, PostQuitMessage, RegisterClassExW, SetCursor,
                SetForegroundWindow, SetWindowLongPtrW, ShowWindow, TranslateMessage,
                UnregisterClassW, CREATESTRUCTW, GWLP_USERDATA, HCURSOR, IDC_CROSS, MSG,
                SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN,
                SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOW, WM_CAPTURECHANGED, WM_DESTROY,
                WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCCREATE,
                WM_PAINT, WM_RBUTTONDOWN, WM_SETCURSOR, WNDCLASSEXW, WS_EX_TOOLWINDOW,
                WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
            },
        },
    },
};

pub const MIN_SELECT_SIZE: i32 = 12;
const DARKEN_PERCENT: u8 = 62;
const HINT_TEXT: &str = "拖动鼠标框选文字轴区域 · 松手即识别 · Esc 取消";
const CLASS_NAME: PCWSTR = w!("ChaoZhouSnipOverlay");

// 颜色采用 Win32 COLORREF（0x00BBGGRR）
const COL_WHITE_BORDER: COLORREF = COLORREF(0x00EE_EBE9); // #E9EBEE 纸白线
const COL_GOLD_CORNER: COLORREF = COLORREF(0x0086_CEF0); // #F0CE86 暖金 L 形四角标尺
const COL_BADGE_BG: COLORREF = COLORREF(0x001E_1B1A); // #1A1B1E 深底尺寸标牌
const COL_BADGE_BORDER: COLORREF = COLORREF(0x0045_3E3A); // #3A3E45 细描边
const COL_HINT_BG: COLORREF = COLORREF(0x001A_1716); // #16171A 顶部浮条底
const COL_HINT_BORDER: COLORREF = COLORREF(0x0045_3E3B); // #3B3E45 顶部浮条描边
const COL_HINT_SHADOW: COLORREF = COLORREF(0x0010_0E0D); // #0D0E10 浮条外衬
const COL_TEXT: COLORREF = COLORREF(0x00EE_EBE9); // #E9EBEE 文字

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(lp_module_name: *const u16) -> *mut core::ffi::c_void;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl SelRect {
    pub fn width(self) -> i32 {
        (self.right - self.left).max(0)
    }

    pub fn height(self) -> i32 {
        (self.bottom - self.top).max(0)
    }

    pub fn is_valid(self) -> bool {
        self.width() >= MIN_SELECT_SIZE && self.height() >= MIN_SELECT_SIZE
    }

    fn to_win32(self) -> RECT {
        RECT {
            left: self.left,
            top: self.top,
            right: self.right,
            bottom: self.bottom,
        }
    }

    fn union(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    fn inflate(self, dx: i32, dy: i32) -> Self {
        Self {
            left: self.left - dx,
            top: self.top - dy,
            right: self.right + dx,
            bottom: self.bottom + dy,
        }
    }
}

/// 将任意方向拖动坐标规整为左上-右下矩形，并夹紧到目标边界（支持负坐标副屏）
pub fn normalize_rect(x1: i32, y1: i32, x2: i32, y2: i32, bounds: SelRect) -> SelRect {
    let left = x1.min(x2).clamp(bounds.left, bounds.right);
    let right = x1.max(x2).clamp(bounds.left, bounds.right);
    let top = y1.min(y2).clamp(bounds.top, bounds.bottom);
    let bottom = y1.max(y2).clamp(bounds.top, bounds.bottom);
    SelRect {
        left,
        top,
        right,
        bottom,
    }
}

/// 将自顶向下 BGRA 像素按指定百分比压暗写入 dst，保留 255 不透明 alpha
pub fn darken_bgra_into(src: &[u8], dst: &mut [u8], pct_dark: u8) {
    let keep = 100u16.saturating_sub(u16::from(pct_dark.min(100)));
    for (sp, dp) in src
        .as_chunks::<4>()
        .0
        .iter()
        .zip(dst.as_chunks_mut::<4>().0.iter_mut())
    {
        dp[0] = ((u16::from(sp[0]) * keep + 50) / 100) as u8;
        dp[1] = ((u16::from(sp[1]) * keep + 50) / 100) as u8;
        dp[2] = ((u16::from(sp[2]) * keep + 50) / 100) as u8;
        dp[3] = 255;
    }
}

/// 生成压暗后的 BGRA 副本（如 pct_dark=62 表示压暗 62%，保留 38% 亮度）
#[cfg_attr(not(test), allow(dead_code))]
pub fn darken_bgra(src: &[u8], pct_dark: u8) -> Vec<u8> {
    let mut out = vec![0u8; src.len() - (src.len() % 4)];
    darken_bgra_into(src, &mut out, pct_dark);
    out
}

/// 从自顶向下 BGRA 原图中裁出选区，编码为标准 24 位 BI_RGB 自底向上 BMP（4 字节行对齐）
pub fn crop_bgra_to_bmp(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    rect: SelRect,
) -> Result<Vec<u8>, String> {
    let pixels = (src_w as usize)
        .checked_mul(src_h as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| "源图尺寸溢出".to_string())?;
    if src.len() < pixels {
        return Err("源图数据长度不足".into());
    }
    if rect.left < 0
        || rect.top < 0
        || rect.right > src_w as i32
        || rect.bottom > src_h as i32
        || !rect.is_valid()
    {
        return Err("框选区域无效或小于最小尺寸".into());
    }
    let w = rect.width() as usize;
    let h = rect.height() as usize;
    let row_bytes = w.checked_mul(3).ok_or_else(|| "行字节数溢出".to_string())?;
    let row_stride = row_bytes
        .checked_add(3)
        .ok_or_else(|| "行对齐字节数溢出".to_string())?
        & !3;
    let img_bytes = row_stride
        .checked_mul(h)
        .ok_or_else(|| "位图字节数溢出".to_string())?;
    let total_bytes = img_bytes
        .checked_add(54)
        .ok_or_else(|| "BMP 文件大小溢出".to_string())?;
    let bf_size = u32::try_from(total_bytes).map_err(|_| "BMP 文件过大".to_string())?;
    let bi_size_image = u32::try_from(img_bytes).map_err(|_| "BMP 图像数据过大".to_string())?;

    let mut out = Vec::with_capacity(total_bytes);
    // 14 字节 BITMAPFILEHEADER
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&bf_size.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    // 40 字节 BITMAPINFOHEADER（24 位 BI_RGB，正高度表示自底向上）
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(h as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&bi_size_image.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());

    let pad = row_stride - row_bytes;
    let src_stride = src_w as usize * 4;
    let x0 = rect.left as usize;
    let y0 = rect.top as usize;
    for dy in (0..h).rev() {
        let row_start = (y0 + dy) * src_stride + x0 * 4;
        for dx in 0..w {
            let p = row_start + dx * 4;
            out.push(src[p]);
            out.push(src[p + 1]);
            out.push(src[p + 2]);
        }
        if pad > 0 {
            out.extend(std::iter::repeat_n(0u8, pad));
        }
    }
    Ok(out)
}

struct DibSurface {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    w: i32,
    h: i32,
}

impl DibSurface {
    unsafe fn create(ref_dc: HDC, w: i32, h: i32) -> Result<Self, String> {
        let dc = CreateCompatibleDC(Some(ref_dc));
        if dc.is_invalid() {
            return Err("创建内存绘图上下文失败".into());
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // 负高度表示自顶向下
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = null_mut();
        let bmp = CreateDIBSection(Some(ref_dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            .map_err(|_| {
                let _ = DeleteDC(dc);
                "创建屏幕缓冲位图失败".to_string()
            })?;
        if bmp.is_invalid() || bits.is_null() {
            if !bmp.is_invalid() {
                let _ = DeleteObject(bmp.into());
            }
            let _ = DeleteDC(dc);
            return Err("屏幕缓冲位图句柄无效".into());
        }
        let old = SelectObject(dc, bmp.into());
        Ok(Self {
            dc,
            bmp,
            old,
            bits: bits as *mut u8,
            w,
            h,
        })
    }

    fn byte_len(&self) -> Result<usize, String> {
        (self.w as usize)
            .checked_mul(self.h as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| "屏幕缓冲大小溢出".to_string())
    }

    unsafe fn slice(&self) -> &[u8] {
        let len = self.byte_len().unwrap_or(0);
        std::slice::from_raw_parts(self.bits, len)
    }

    unsafe fn slice_mut(&mut self) -> &mut [u8] {
        let len = self.byte_len().unwrap_or(0);
        std::slice::from_raw_parts_mut(self.bits, len)
    }
}

impl Drop for DibSurface {
    fn drop(&mut self) {
        unsafe {
            let _ = SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

struct FontGuard(HFONT);

impl Drop for FontGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteObject(self.0.into());
            }
        }
    }
}

struct ClassGuard {
    hinstance: HINSTANCE,
    registered: bool,
}

impl Drop for ClassGuard {
    fn drop(&mut self) {
        if self.registered {
            unsafe {
                let _ = UnregisterClassW(CLASS_NAME, Some(self.hinstance));
            }
        }
    }
}

struct SnipState {
    orig: DibSurface,
    dark: DibSurface,
    buf: DibSurface,
    vw: i32,
    vh: i32,
    primary_in_client: RECT,
    scale: f32,
    hint_font: FontGuard,
    badge_font: FontGuard,
    cross_cursor: HCURSOR,
    dragging: bool,
    closing: bool,
    anchor: (i32, i32),
    current: (i32, i32),
    last_dirty: Option<SelRect>,
    result: Option<SelRect>,
}

impl SnipState {
    fn px(&self, logical: i32) -> i32 {
        ((logical as f32) * self.scale).round().max(1.0) as i32
    }

    fn client_bounds(&self) -> SelRect {
        SelRect {
            left: 0,
            top: 0,
            right: self.vw,
            bottom: self.vh,
        }
    }

    fn selection(&self) -> Option<SelRect> {
        if !self.dragging {
            return None;
        }
        Some(normalize_rect(
            self.anchor.0,
            self.anchor.1,
            self.current.0,
            self.current.1,
            self.client_bounds(),
        ))
    }

    fn badge_rect(&self, sel: SelRect) -> SelRect {
        let label = format!("{} × {}", sel.width(), sel.height());
        let char_w = self.px(8);
        let pad_x = self.px(12);
        let badge_w = ((label.chars().count() as i32) * char_w + pad_x * 2).max(self.px(74));
        let badge_h = self.px(24);
        let gap = self.px(6);
        let left = sel
            .left
            .clamp(self.px(4), (self.vw - badge_w - self.px(4)).max(self.px(4)));
        let top = if sel.top - badge_h - gap >= self.px(2) {
            sel.top - badge_h - gap
        } else {
            (sel.top + gap).min((self.vh - badge_h - self.px(2)).max(0))
        };
        SelRect {
            left,
            top,
            right: left + badge_w,
            bottom: top + badge_h,
        }
    }

    fn dirty_rect_for(&self, sel: SelRect) -> SelRect {
        let margin = self.px(16);
        let badge = self.badge_rect(sel);
        sel.inflate(margin, margin)
            .union(badge.inflate(self.px(4), self.px(4)))
    }

    fn hint_rect(&self) -> RECT {
        let pw = (self.primary_in_client.right - self.primary_in_client.left).max(320);
        let cx = self.primary_in_client.left + pw / 2;
        let box_w = self.px(384).min((pw - self.px(24)).max(200));
        let box_h = self.px(36);
        let top = self.primary_in_client.top + self.px(20);
        RECT {
            left: cx - box_w / 2,
            top,
            right: cx + box_w / 2,
            bottom: top + box_h,
        }
    }

    unsafe fn paint(&mut self, hwnd: HWND) {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let paint_rc = ps.rcPaint;
        let pw = (paint_rc.right - paint_rc.left).max(0);
        let ph = (paint_rc.bottom - paint_rc.top).max(0);
        if pw == 0 || ph == 0 {
            let _ = EndPaint(hwnd, &ps);
            return;
        }

        let buf_dc = self.buf.dc;
        // 1. 先贴 62% 压暗背景（仅刷新脏区）
        let _ = BitBlt(
            buf_dc,
            paint_rc.left,
            paint_rc.top,
            pw,
            ph,
            Some(self.dark.dc),
            paint_rc.left,
            paint_rc.top,
            SRCCOPY,
        );

        // 2. 若正在框选，原清晰度贴回亮窗 + 纸白细框 + 暖金 L 形四角标尺 + 尺寸标牌
        if let Some(sel) = self.selection() {
            if sel.width() > 0 && sel.height() > 0 {
                let _ = BitBlt(
                    buf_dc,
                    sel.left,
                    sel.top,
                    sel.width(),
                    sel.height(),
                    Some(self.orig.dc),
                    sel.left,
                    sel.top,
                    SRCCOPY,
                );
                let border_w = self.px(2).min(2);
                let white_br = CreateSolidBrush(COL_WHITE_BORDER);
                if !white_br.is_invalid() {
                    let top_bar = RECT {
                        left: sel.left - border_w,
                        top: sel.top - border_w,
                        right: sel.right + border_w,
                        bottom: sel.top,
                    };
                    let bot_bar = RECT {
                        left: sel.left - border_w,
                        top: sel.bottom,
                        right: sel.right + border_w,
                        bottom: sel.bottom + border_w,
                    };
                    let left_bar = RECT {
                        left: sel.left - border_w,
                        top: sel.top,
                        right: sel.left,
                        bottom: sel.bottom,
                    };
                    let right_bar = RECT {
                        left: sel.right,
                        top: sel.top,
                        right: sel.right + border_w,
                        bottom: sel.bottom,
                    };
                    FillRect(buf_dc, &top_bar, white_br);
                    FillRect(buf_dc, &bot_bar, white_br);
                    FillRect(buf_dc, &left_bar, white_br);
                    FillRect(buf_dc, &right_bar, white_br);
                    let _ = DeleteObject(white_br.into());
                }

                // 四角 11px 暖金 L 形标尺（#F0CE86）
                let arm = self.px(11);
                let thick = self.px(2).min(3);
                let gold_br = CreateSolidBrush(COL_GOLD_CORNER);
                if !gold_br.is_invalid() {
                    let l = sel.left - border_w;
                    let t = sel.top - border_w;
                    let r = sel.right + border_w;
                    let b = sel.bottom + border_w;
                    let bars = [
                        // 左上
                        RECT {
                            left: l,
                            top: t,
                            right: l + arm,
                            bottom: t + thick,
                        },
                        RECT {
                            left: l,
                            top: t,
                            right: l + thick,
                            bottom: t + arm,
                        },
                        // 右上
                        RECT {
                            left: r - arm,
                            top: t,
                            right: r,
                            bottom: t + thick,
                        },
                        RECT {
                            left: r - thick,
                            top: t,
                            right: r,
                            bottom: t + arm,
                        },
                        // 左下
                        RECT {
                            left: l,
                            top: b - thick,
                            right: l + arm,
                            bottom: b,
                        },
                        RECT {
                            left: l,
                            top: b - arm,
                            right: l + thick,
                            bottom: b,
                        },
                        // 右下
                        RECT {
                            left: r - arm,
                            top: b - thick,
                            right: r,
                            bottom: b,
                        },
                        RECT {
                            left: r - thick,
                            top: b - arm,
                            right: r,
                            bottom: b,
                        },
                    ];
                    for bar in &bars {
                        FillRect(buf_dc, bar, gold_br);
                    }
                    let _ = DeleteObject(gold_br.into());
                }
            }

            // 尺寸标牌
            let brc = self.badge_rect(sel).to_win32();
            draw_round_pill(
                buf_dc,
                &brc,
                self.px(5),
                COL_BADGE_BG,
                COL_BADGE_BORDER,
                None,
            );
            let old_font = SelectObject(buf_dc, self.badge_font.0.into());
            let old_bk = SetBkMode(buf_dc, TRANSPARENT);
            let _ = SetTextColor(buf_dc, COL_TEXT);
            let mut label: Vec<u16> = format!("{} × {}", sel.width(), sel.height())
                .encode_utf16()
                .collect();
            let mut text_rc = brc;
            let _ = DrawTextW(
                buf_dc,
                &mut label,
                &mut text_rc,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOCLIP,
            );
            if old_bk != 0 {
                let _ = SetBkMode(buf_dc, BACKGROUND_MODE(old_bk as u32));
            }
            let _ = SelectObject(buf_dc, old_font);
        }

        // 3. 主屏顶部居中暗色提示浮条
        let hint_rc = self.hint_rect();
        if rects_intersect(&paint_rc, &hint_rc) {
            draw_round_pill(
                buf_dc,
                &hint_rc,
                self.px(7),
                COL_HINT_BG,
                COL_HINT_BORDER,
                Some(COL_HINT_SHADOW),
            );
            let old_font = SelectObject(buf_dc, self.hint_font.0.into());
            let old_bk = SetBkMode(buf_dc, TRANSPARENT);
            let _ = SetTextColor(buf_dc, COL_TEXT);
            let mut text: Vec<u16> = HINT_TEXT.encode_utf16().collect();
            let mut text_rc = hint_rc;
            let _ = DrawTextW(
                buf_dc,
                &mut text,
                &mut text_rc,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOCLIP,
            );
            if old_bk != 0 {
                let _ = SetBkMode(buf_dc, BACKGROUND_MODE(old_bk as u32));
            }
            let _ = SelectObject(buf_dc, old_font);
        }

        // 4. 双缓冲一次性拷上屏幕
        let _ = BitBlt(
            hdc,
            paint_rc.left,
            paint_rc.top,
            pw,
            ph,
            Some(buf_dc),
            paint_rc.left,
            paint_rc.top,
            SRCCOPY,
        );
        let _ = EndPaint(hwnd, &ps);
    }

    unsafe fn invalidate_selection_change(&mut self, hwnd: HWND) {
        let next = self.selection().map(|s| self.dirty_rect_for(s));
        let invalid = match (self.last_dirty, next) {
            (Some(a), Some(b)) => Some(a.union(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        self.last_dirty = next;
        if let Some(r) = invalid {
            let clamped = RECT {
                left: r.left.max(0),
                top: r.top.max(0),
                right: r.right.min(self.vw),
                bottom: r.bottom.min(self.vh),
            };
            if clamped.right > clamped.left && clamped.bottom > clamped.top {
                let _ = InvalidateRect(Some(hwnd), Some(&clamped), false);
            }
        }
    }

    unsafe fn finish_and_close(&mut self, hwnd: HWND, picked: Option<SelRect>) {
        if self.closing {
            return;
        }
        self.closing = true;
        if self.dragging {
            self.dragging = false;
            let _ = ReleaseCapture();
        }
        self.result = picked;
        let _ = DestroyWindow(hwnd);
    }
}

fn rects_intersect(a: &RECT, b: &RECT) -> bool {
    a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
}

unsafe fn draw_round_pill(
    dc: HDC,
    rc: &RECT,
    radius: i32,
    fill: COLORREF,
    border: COLORREF,
    outer_ring: Option<COLORREF>,
) {
    if let Some(ring_col) = outer_ring {
        let ring_rgn: HRGN = CreateRoundRectRgn(
            rc.left - 1,
            rc.top - 1,
            rc.right + 2,
            rc.bottom + 2,
            radius + 2,
            radius + 2,
        );
        if !ring_rgn.is_invalid() {
            let ring_br: HBRUSH = CreateSolidBrush(ring_col);
            if !ring_br.is_invalid() {
                let _ = FrameRgn(dc, ring_rgn, ring_br, 1, 1);
                let _ = DeleteObject(ring_br.into());
            }
            let _ = DeleteObject(ring_rgn.into());
        }
    }
    let rgn: HRGN =
        CreateRoundRectRgn(rc.left, rc.top, rc.right + 1, rc.bottom + 1, radius, radius);
    if rgn.is_invalid() {
        return;
    }
    let fill_br = CreateSolidBrush(fill);
    if !fill_br.is_invalid() {
        let _ = FillRgn(dc, rgn, fill_br);
        let _ = DeleteObject(fill_br.into());
    }
    let border_br = CreateSolidBrush(border);
    if !border_br.is_invalid() {
        let _ = FrameRgn(dc, rgn, border_br, 1, 1);
        let _ = DeleteObject(border_br.into());
    }
    let _ = DeleteObject(rgn.into());
}

unsafe fn make_ui_font(height: i32, weight: i32) -> FontGuard {
    let face: Vec<u16> = "Microsoft YaHei UI\0".encode_utf16().collect();
    let f = CreateFontW(
        -height,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        windows::Win32::Graphics::Gdi::FONT_CHARSET(134), // GB2312_CHARSET
        windows::Win32::Graphics::Gdi::FONT_OUTPUT_PRECISION(0),
        windows::Win32::Graphics::Gdi::FONT_CLIP_PRECISION(0),
        windows::Win32::Graphics::Gdi::FONT_QUALITY(5), // CLEARTYPE_QUALITY
        0,
        PCWSTR(face.as_ptr()),
    );
    FontGuard(f)
}

#[inline]
fn lo_word_signed(lp: LPARAM) -> i32 {
    ((lp.0 as usize) & 0xFFFF) as u16 as i16 as i32
}

#[inline]
fn hi_word_signed(lp: LPARAM) -> i32 {
    (((lp.0 as usize) >> 16) & 0xFFFF) as u16 as i16 as i32
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SnipState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let state = &mut *ptr;

    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_SETCURSOR => {
            if !state.cross_cursor.is_invalid() {
                SetCursor(Some(state.cross_cursor));
            }
            LRESULT(1)
        }
        WM_PAINT => {
            state.paint(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = lo_word_signed(lparam);
            let y = hi_word_signed(lparam);
            state.dragging = true;
            state.anchor = (x, y);
            state.current = (x, y);
            SetCapture(hwnd);
            state.invalidate_selection_change(hwnd);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if state.dragging {
                state.current = (lo_word_signed(lparam), hi_word_signed(lparam));
                state.invalidate_selection_change(hwnd);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if state.dragging {
                state.current = (lo_word_signed(lparam), hi_word_signed(lparam));
                let sel = normalize_rect(
                    state.anchor.0,
                    state.anchor.1,
                    state.current.0,
                    state.current.1,
                    state.client_bounds(),
                );
                let picked = if sel.is_valid() { Some(sel) } else { None };
                state.finish_and_close(hwnd, picked);
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            state.finish_and_close(hwnd, None);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 == usize::from(VK_ESCAPE.0) {
                state.finish_and_close(hwnd, None);
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CAPTURECHANGED => {
            if state.dragging && !state.closing {
                state.dragging = false;
                state.finish_and_close(hwnd, None);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

struct ScreenDcGuard(HDC);

impl Drop for ScreenDcGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = ReleaseDC(None, self.0);
            }
        }
    }
}

fn capture_region_with_env(fake_env: Option<&OsStr>) -> Result<Vec<u8>, String> {
    if let Some(val) = fake_env.filter(|v| !v.is_empty()) {
        if val == "cancel" {
            return Ok(Vec::new());
        }
        return save::read_picked_file(&PathBuf::from(val));
    }

    unsafe {
        let mut vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let mut vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let mut vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let mut vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if vw <= 0 || vh <= 0 {
            vx = 0;
            vy = 0;
            vw = GetSystemMetrics(SM_CXSCREEN);
            vh = GetSystemMetrics(SM_CYSCREEN);
        }
        if vw <= 0 || vh <= 0 {
            return Err("无法读取屏幕尺寸".into());
        }

        let screen_dc = ScreenDcGuard(GetDC(None));
        if screen_dc.0.is_invalid() {
            return Err("获取屏幕绘图上下文失败".into());
        }

        let dpi = GetDeviceCaps(Some(screen_dc.0), LOGPIXELSX).max(96);
        let scale = (dpi as f32 / 96.0).clamp(1.0, 3.0);

        let orig = DibSurface::create(screen_dc.0, vw, vh)?;
        let mut dark = DibSurface::create(screen_dc.0, vw, vh)?;
        let buf = DibSurface::create(screen_dc.0, vw, vh)?;

        // 一次抓取全虚拟桌面冻结画面
        BitBlt(orig.dc, 0, 0, vw, vh, Some(screen_dc.0), vx, vy, SRCCOPY)
            .map_err(|_| "抓取屏幕画面失败".to_string())?;
        let _ = GdiFlush();

        darken_bgra_into(orig.slice(), dark.slice_mut(), DARKEN_PERCENT);

        // 主屏相对选区窗口客户区的矩形（保证提示浮条居中在主屏顶部）
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let primary_in_client = if GetMonitorInfoW(mon, &mut mi).as_bool() {
            RECT {
                left: mi.rcMonitor.left - vx,
                top: mi.rcMonitor.top - vy,
                right: mi.rcMonitor.right - vx,
                bottom: mi.rcMonitor.bottom - vy,
            }
        } else {
            RECT {
                left: 0,
                top: 0,
                right: vw,
                bottom: vh,
            }
        };

        let hint_font = make_ui_font(((14.0 * scale).round() as i32).max(12), 500);
        let badge_font = make_ui_font(((12.0 * scale).round() as i32).max(11), 600);
        let cross_cursor = LoadCursorW(None, IDC_CROSS).unwrap_or_default();

        let hinstance = HINSTANCE(GetModuleHandleW(null()));
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            hCursor: cross_cursor,
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        let atom = RegisterClassExW(&wc);
        if atom == 0 {
            return Err("注册框选窗口类失败".into());
        }
        let _class_guard = ClassGuard {
            hinstance,
            registered: true,
        };

        let mut state = Box::new(SnipState {
            orig,
            dark,
            buf,
            vw,
            vh,
            primary_in_client,
            scale,
            hint_font,
            badge_font,
            cross_cursor,
            dragging: false,
            closing: false,
            anchor: (0, 0),
            current: (0, 0),
            last_dirty: None,
            result: None,
        });

        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            CLASS_NAME,
            w!("潮轴框选"),
            WS_POPUP | WS_VISIBLE,
            vx,
            vy,
            vw,
            vh,
            None,
            None,
            Some(hinstance),
            Some((&mut *state as *mut SnipState).cast()),
        )
        .map_err(|_| "创建框选遮罩窗口失败".to_string())?;

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
        let _ = InvalidateRect(Some(hwnd), None, false);

        let mut msg = MSG::default();
        while windows::Win32::UI::WindowsAndMessaging::GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let Some(sel) = state.result else {
            return Ok(Vec::new());
        };
        let bmp = crop_bgra_to_bmp(state.orig.slice(), vw as u32, vh as u32, sel)?;
        Ok(save::pack_picked("image/bmp", &bmp))
    }
}

/// 冻结全屏并拉框截图，返回 save::pack_picked("image/bmp", ...)；取消或过小返回空 Vec
pub fn capture_region() -> Result<Vec<u8>, String> {
    let fake = std::env::var_os("CZ_SNIP");
    capture_region_with_env(fake.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn normalize_rect_handles_reverse_drag_negative_coords_and_clamping() {
        // 模拟左副屏（负坐标）+ 主屏的虚拟桌面
        let bounds = SelRect {
            left: -1920,
            top: -120,
            right: 2560,
            bottom: 1600,
        };
        // 反向拖动 + 越界夹紧
        let r = normalize_rect(-500, 300, -2100, -200, bounds);
        assert_eq!(
            r,
            SelRect {
                left: -1920,
                top: -120,
                right: -500,
                bottom: 300
            }
        );
        assert!(r.is_valid());

        // 最小阈值：11×12 无效，12×12 有效
        let small = normalize_rect(100, 100, 111, 112, bounds);
        assert_eq!((small.width(), small.height()), (11, 12));
        assert!(!small.is_valid());

        let exact = normalize_rect(112, 112, 100, 100, bounds);
        assert_eq!((exact.width(), exact.height()), (12, 12));
        assert!(exact.is_valid());
    }

    #[test]
    fn darken_bgra_scales_rgb_and_sets_opaque_alpha() {
        let src = [255u8, 100, 0, 17, 200, 200, 200, 0];
        let dark = darken_bgra(&src, 62);
        // keep = 38%: 255*38%=97, 100*38%=38, 0*38%=0, 200*38%=76
        assert_eq!(dark, vec![97, 38, 0, 255, 76, 76, 76, 255]);
    }

    #[test]
    fn crop_bgra_to_bmp_writes_aligned_bottom_up_24bit_bmp() {
        // 16×14 BGRA：左上角(0,0)红，右上角(12,0)绿，左下角(0,11)蓝，右下角(12,11)黄
        let (sw, sh) = (16u32, 14u32);
        let mut src = vec![0u8; (sw * sh * 4) as usize];
        let mut set_px = |x: u32, y: u32, b: u8, g: u8, r: u8| {
            let idx = ((y * sw + x) * 4) as usize;
            src[idx..idx + 4].copy_from_slice(&[b, g, r, 128]);
        };
        set_px(1, 1, 0, 0, 255); // 选区顶左 -> 红
        set_px(13, 1, 0, 255, 0); // 选区顶右 -> 绿
        set_px(1, 12, 255, 0, 0); // 选区底左 -> 蓝
        set_px(13, 12, 0, 255, 255); // 选区底右 -> 黄

        // 奇宽 13×12：13*3 = 39 字节，4 字节对齐后每行 40 字节（1 字节填充 0）
        let rect = SelRect {
            left: 1,
            top: 1,
            right: 14,
            bottom: 13,
        };
        let bmp = crop_bgra_to_bmp(&src, sw, sh, rect).unwrap();
        assert_eq!(&bmp[0..2], b"BM");
        assert_eq!(bmp.len(), 54 + 40 * 12);
        assert_eq!(
            u32::from_le_bytes(bmp[2..6].try_into().unwrap()),
            bmp.len() as u32
        );
        assert_eq!(u32::from_le_bytes(bmp[10..14].try_into().unwrap()), 54);
        assert_eq!(i32::from_le_bytes(bmp[18..22].try_into().unwrap()), 13);
        assert_eq!(i32::from_le_bytes(bmp[22..26].try_into().unwrap()), 12);
        assert_eq!(u16::from_le_bytes(bmp[28..30].try_into().unwrap()), 24);
        assert_eq!(u32::from_le_bytes(bmp[34..38].try_into().unwrap()), 40 * 12);

        // 第 0 行（自底向上）应是原图底行 (y=12)
        assert_eq!(&bmp[54..57], &[255, 0, 0]);
        assert_eq!(&bmp[54 + 12 * 3..54 + 13 * 3], &[0, 255, 255]);
        assert_eq!(bmp[54 + 39], 0, "行对齐填充字节必须为 0");

        // 第 11 行应是原图顶行 (y=1)
        let top_row = 54 + 11 * 40;
        assert_eq!(&bmp[top_row..top_row + 3], &[0, 0, 255]);
        assert_eq!(&bmp[top_row + 12 * 3..top_row + 13 * 3], &[0, 255, 0]);

        // 拒绝过小选区和越界选区
        assert!(crop_bgra_to_bmp(
            &src,
            sw,
            sh,
            SelRect {
                left: 0,
                top: 0,
                right: 11,
                bottom: 12
            }
        )
        .is_err());
        assert!(crop_bgra_to_bmp(
            &src,
            sw,
            sh,
            SelRect {
                left: 5,
                top: 0,
                right: 17,
                bottom: 12
            }
        )
        .is_err());
    }

    #[test]
    fn cz_snip_env_supports_cancel_and_file_path() {
        assert!(capture_region_with_env(Some(OsStr::new("cancel")))
            .unwrap()
            .is_empty());

        let dir = std::env::temp_dir().join(format!("chaozhou-snip-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("fake.png");
        let payload = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3];
        fs::write(&file, payload).unwrap();

        let packed = capture_region_with_env(Some(file.as_os_str())).unwrap();
        let ml = u16::from_le_bytes([packed[0], packed[1]]) as usize;
        assert_eq!(
            std::str::from_utf8(&packed[2..2 + ml]).unwrap(),
            "image/png"
        );
        assert_eq!(&packed[2 + ml..], &payload);

        fs::remove_dir_all(&dir).unwrap();
    }
}
