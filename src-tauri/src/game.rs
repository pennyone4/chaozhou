//! 找到鸣潮的窗口在哪、多大、是不是在最前面。只问系统窗口信息，不打开游戏进程，不碰它的内存。

use windows::core::{w, PCWSTR};
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::{
        ClientToScreen, GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
    },
    UI::WindowsAndMessaging::{
        FindWindowExW, GetClientRect, GetForegroundWindow, GetWindowTextW, IsIconic,
        IsWindowVisible,
    },
};

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

pub struct Game {
    pub hwnd: isize,
    /// 最小化时没有画面区域
    pub area: Option<Area>,
}

/// 各语言客户端的窗口标题，前后可能带空格
pub fn is_title(text: &str) -> bool {
    matches!(
        text.trim(),
        "鸣潮" | "鳴潮" | "Wuthering Waves" | "鳴潮 - Wuthering Waves" | "명조"
    )
}

pub fn hwnd(v: isize) -> HWND {
    HWND(v as *mut _)
}

pub fn find() -> Option<Game> {
    let mut prev: Option<HWND> = None;
    loop {
        let h = unsafe { FindWindowExW(None, prev, w!("UnrealWindow"), PCWSTR::null()) }.ok()?;
        prev = Some(h);
        let mut buf = [0u16; 64];
        let n = unsafe { GetWindowTextW(h, &mut buf) } as usize;
        if !is_title(&String::from_utf16_lossy(&buf[..n]))
            || !unsafe { IsWindowVisible(h) }.as_bool()
        {
            continue;
        }
        let area = if unsafe { IsIconic(h) }.as_bool() {
            None
        } else {
            client_area(h).filter(|a| a.w >= 640 && a.h >= 360)
        };
        return Some(Game {
            hwnd: h.0 as isize,
            area,
        });
    }
}

fn client_area(h: HWND) -> Option<Area> {
    let mut r = RECT::default();
    let mut p = POINT::default();
    unsafe {
        GetClientRect(h, &mut r).ok()?;
        ClientToScreen(h, &mut p).ok().ok()?;
    }
    Some(Area {
        x: p.x,
        y: p.y,
        w: r.right,
        h: r.bottom,
    })
}

/// 没开游戏时拿整块屏幕当画面，可以先在桌面上看效果
pub fn screen_of(h: HWND) -> Area {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        let _ = GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTOPRIMARY), &mut info);
    }
    let r = info.rcMonitor;
    Area {
        x: r.left,
        y: r.top,
        w: r.right - r.left,
        h: r.bottom - r.top,
    }
}

pub fn foreground() -> isize {
    unsafe { GetForegroundWindow() }.0 as isize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_game_title() {
        assert!(is_title("鸣潮  "));
        assert!(is_title("Wuthering Waves  "));
        assert!(!is_title("鸣潮启动器"));
        assert!(!is_title("鸣潮攻略 - 浏览器"));
        assert!(!is_title(""));
    }
}
