#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! 潮轴主程序：两个窗口（工作台、悬浮窗）、快捷键、游戏窗口跟随、存档。
//! 界面逻辑都在 ../src 里，这里只做网页做不到的事。

mod card;
mod eye;
mod face;
mod game;
mod install;
mod keys;
mod ocr;
mod plug;
mod save;
mod snip;
mod standby;
mod store;
mod updater;

use game::{hwnd, Area};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering::SeqCst},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tauri::{
    menu::{CheckMenuItem, MenuBuilder, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, RunEvent, State, WebviewWindow, WebviewWindowBuilder, WindowEvent,
    Wry,
};
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{COLORREF, HINSTANCE, LPARAM, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
            WindowsAndMessaging::{
                GetSystemMetrics, GetWindowLongPtrW, LoadImageW, SendMessageW, SetForegroundWindow,
                SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindow,
                GWL_EXSTYLE, HWND_TOPMOST, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTCOLOR,
                LR_SHARED, LWA_ALPHA, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON,
                SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, WM_SETICON,
                WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
            },
        },
    },
};

/// 两个窗口都要知道的现状，有变化才广播一次
#[derive(Clone, Copy, Default, PartialEq, Debug, Serialize)]
struct Env {
    /// 悬浮窗开着
    live: bool,
    /// 正在调整位置
    editing: bool,
    /// 找到鸣潮窗口了
    found: bool,
    /// 此刻该露出来（切到别的软件时先藏起来）
    shown: bool,
    front: Front,
    area: Area,
    /// 游戏里装着插件、正在打心跳：提词条交给它画，自己不开窗口也不截屏
    plug: bool,
    missing_heartbeat: bool,
    /// 插件报的画面大小（像素）
    back: (u32, u32),
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
enum Front {
    Game,
    Overlay,
    Main,
    #[default]
    Other,
}

struct TrayHandles {
    toggle: CheckMenuItem<Wry>,
}

struct App {
    data_dir: PathBuf,
    store: Mutex<store::Store>,
    keys: keys::Keys,
    env: Mutex<Env>,
    failed: Mutex<Vec<String>>,
    live: AtomicBool,
    editing: AtomicBool,
    game: AtomicIsize,
    /// 两个窗口的句柄，按需创建/销毁时更新，没有时为 0
    main: AtomicIsize,
    /// 工作台窗口代次：每次新建加一，防关闭兜底定时器误伤半秒内重开的新窗口
    main_gen: AtomicU64,
    overlay: AtomicIsize,
    poke: Mutex<Sender<()>>,
    /// 自动认队开关
    auto: AtomicBool,
    /// 切人跟轴开关
    follow: AtomicBool,
    /// 后台待命开关
    standby: AtomicBool,
    /// 真正退出的标记（防止最后一个窗口关闭时 Tauri 默认退出）
    exiting: AtomicBool,
    /// 进鸣潮自动出现状态机
    reveal: Mutex<standby::AutoReveal>,
    /// 当前“显示隐藏”快捷键文案，给托盘菜单用
    show_key: Mutex<String>,
    /// 托盘菜单项句柄
    tray: Mutex<Option<TrayHandles>>,
    /// 旧的让位时要启动的新 exe（exe, args, cwd）
    yield_to: Mutex<Option<(PathBuf, Vec<String>, PathBuf)>>,
    /// 让位交接互斥量句柄，保持到进程结束
    yield_guard: Mutex<Option<usize>>,
    eye: eye::Eye,
    /// 认到的队伍，按号位排，空着的是没认出
    team: Mutex<Option<eye::Seen>>,
    /// 当前确定的在场号位（1 到 3），没确定就是 None
    field: Mutex<Option<u8>>,
    /// 给插件的共享内存；建不起来就当没有插件
    plug: eye::Shared,
    /// 排轴卡片读码器（单进程并发限制 + 取消 + 导入记录）
    card: card::Runner,
    /// 在线更新器（单任务并发限制 + 取消）
    updater: updater::Updater,
}

impl App {
    /// 有事发生，别等下一次轮询
    fn poke(&self) {
        let _ = self.poke.lock().unwrap().send(());
    }
}

fn raw(app: &AppHandle, label: &str) -> isize {
    app.get_webview_window(label)
        .and_then(|w| w.hwnd().ok())
        .map_or(0, |h| h.0 as isize)
}

const TRAY_ID: &str = "standby";

fn ensure_overlay(app: &AppHandle) {
    let st = app.state::<App>();
    if app.get_webview_window("overlay").is_some() {
        let h = raw(app, "overlay");
        if h != 0 {
            st.overlay.store(h, SeqCst);
        }
        return;
    }
    let Some(conf) = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == "overlay")
        .cloned()
    else {
        return;
    };
    if WebviewWindowBuilder::from_config(app, &conf)
        .and_then(|b| b.build())
        .is_ok()
    {
        let h = raw(app, "overlay");
        st.overlay.store(h, SeqCst);
        if h != 0 {
            overlay_style(h, false);
        }
    }
}

fn destroy_overlay(app: &AppHandle) {
    let st = app.state::<App>();
    if let Some(w) = app.get_webview_window("overlay") {
        let _ = w.destroy();
    }
    st.overlay.store(0, SeqCst);
    if let Some(p) = st.plug.lock().unwrap().as_mut() {
        p.fade(0.0);
    };
}

const MAIN_TARGET_SIZE: (f64, f64) = (1380.0, 860.0);
const MAIN_MIN_SIZE: (f64, f64) = (1080.0, 640.0);
const MAIN_WORK_MARGIN: f64 = 24.0;

/// 按可用工作区逻辑尺寸夹紧主窗初始尺寸与最小尺寸，预留四周 24px 边距
fn clamp_main_window_size(
    target: (f64, f64),
    min: (f64, f64),
    work_logical: (f64, f64),
) -> ((f64, f64), (f64, f64)) {
    let avail_w = (work_logical.0 - MAIN_WORK_MARGIN * 2.0).max(1.0);
    let avail_h = (work_logical.1 - MAIN_WORK_MARGIN * 2.0).max(1.0);
    let clamped_min = (min.0.min(avail_w), min.1.min(avail_h));
    let size = (
        target.0.min(avail_w).max(clamped_min.0),
        target.1.min(avail_h).max(clamped_min.1),
    );
    (size, clamped_min)
}

fn fit_main_window(w: &WebviewWindow) {
    let mon = w
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| w.primary_monitor().ok().flatten());
    let Some(mon) = mon else {
        return;
    };
    let scale = mon.scale_factor();
    if !scale.is_finite() || scale <= 0.0 {
        return;
    }
    let wa = mon.work_area();
    let work_logical = (wa.size.width as f64 / scale, wa.size.height as f64 / scale);
    let (size, min) = clamp_main_window_size(MAIN_TARGET_SIZE, MAIN_MIN_SIZE, work_logical);
    let phys_w = (size.0 * scale).round() as i32;
    let phys_h = (size.1 * scale).round() as i32;
    let x = wa.position.x + ((wa.size.width as i32 - phys_w) / 2).max(0);
    let y = wa.position.y + ((wa.size.height as i32 - phys_h) / 2).max(0);
    let _ = w.set_min_size(Some(tauri::LogicalSize::new(min.0, min.1)));
    let _ = w.set_size(tauri::LogicalSize::new(size.0, size.1));
    let _ = w.set_position(tauri::PhysicalPosition::new(x, y));
}

/// tauri-build 嵌入 EXE 的应用图标资源 ID（与 winres / IDI_APPLICATION 一致）
const APP_ICON_RES_ID: usize = 32512;

/// 按窗口真实 DPI 从 EXE 内嵌的多尺寸 ICO 资源加载原生 HICON，避免任务栏和标题栏图标被系统拉伸发糊。
fn apply_window_icons(h: isize) {
    if h == 0 {
        return;
    }
    let wnd = hwnd(h);
    let Ok(module) = (unsafe { GetModuleHandleW(PCWSTR::null()) }) else {
        return;
    };
    let inst = Some(HINSTANCE::from(module));
    let dpi = unsafe { GetDpiForWindow(wnd) };
    let metric = |idx| {
        let v = unsafe {
            if dpi > 0 {
                GetSystemMetricsForDpi(idx, dpi)
            } else {
                GetSystemMetrics(idx)
            }
        };
        v.max(16)
    };
    let big = unsafe {
        LoadImageW(
            inst,
            PCWSTR(APP_ICON_RES_ID as *const u16),
            IMAGE_ICON,
            metric(SM_CXICON),
            metric(SM_CYICON),
            LR_DEFAULTCOLOR | LR_SHARED,
        )
    };
    if let Ok(icon) = big {
        if !icon.is_invalid() {
            unsafe {
                let _ = SendMessageW(
                    wnd,
                    WM_SETICON,
                    Some(WPARAM(ICON_BIG as usize)),
                    Some(LPARAM(icon.0 as isize)),
                );
            }
        }
    }
    let small = unsafe {
        LoadImageW(
            inst,
            PCWSTR(APP_ICON_RES_ID as *const u16),
            IMAGE_ICON,
            metric(SM_CXSMICON),
            metric(SM_CYSMICON),
            LR_DEFAULTCOLOR | LR_SHARED,
        )
    };
    if let Ok(icon) = small {
        if !icon.is_invalid() {
            unsafe {
                let _ = SendMessageW(
                    wnd,
                    WM_SETICON,
                    Some(WPARAM(ICON_SMALL as usize)),
                    Some(LPARAM(icon.0 as isize)),
                );
            }
        }
    }
}

/// 按系统托盘小图标真实像素尺寸加载精确帧（100%=16、125%=20、150%=24、200%=32），避免托盘缩放发糊。
fn load_tray_icon(app: &AppHandle) -> Option<tauri::image::Image<'_>> {
    let sm = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16) as u32;
    tauri::image::Image::from_app_icon_resource(sm)
        .ok()
        .or_else(|| app.default_window_icon().cloned())
}

fn ensure_main(app: &AppHandle) {
    let st = app.state::<App>();
    ensure_overlay(app);
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let h = raw(app, "main");
        apply_window_icons(h);
        st.main.store(h, SeqCst);
        activate(h);
        st.poke();
        return;
    }
    let Some(conf) = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == "main")
        .cloned()
    else {
        return;
    };
    let ver = st.main_gen.fetch_add(1, SeqCst) + 1;
    if let Ok(w) = WebviewWindowBuilder::from_config(app, &conf).and_then(|b| b.build()) {
        fit_main_window(&w);
        let h = raw(app, "main");
        apply_window_icons(h);
        st.main.store(h, SeqCst);
        let late = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(3));
            if late.state::<App>().main_gen.load(SeqCst) != ver {
                return;
            }
            if let Some(w) = late.get_webview_window("main") {
                if !w.is_visible().unwrap_or(true) {
                    let _ = w.show();
                }
            }
        });
        st.poke();
    }
}

fn refresh_tray(app: &AppHandle) {
    let st = app.state::<App>();
    let env = *st.env.lock().unwrap();
    let waiting = st.standby.load(SeqCst) && st.reveal.lock().unwrap().waiting();
    let key = st.show_key.lock().unwrap().clone();
    let view = standby::tray_view(env.found, env.live, waiting, &key);
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(view.tooltip));
    }
    // 先把菜单项克隆出来放开锁，再调 UI 接口，防止与主线程托盘事件互等死锁
    let toggle = st.tray.lock().unwrap().as_ref().map(|h| h.toggle.clone());
    if let Some(toggle) = toggle {
        let _ = toggle.set_text(&view.toggle_text);
        let _ = toggle.set_checked(view.toggle_checked);
        let _ = toggle.set_enabled(view.toggle_enabled);
    }
}

fn install_tray(app: &AppHandle) {
    if app.tray_by_id(TRAY_ID).is_some() {
        refresh_tray(app);
        return;
    }
    let st = app.state::<App>();
    let env = *st.env.lock().unwrap();
    let waiting = st.reveal.lock().unwrap().waiting();
    let key = st.show_key.lock().unwrap().clone();
    let view = standby::tray_view(env.found, env.live, waiting, &key);

    let Ok(open_item) = MenuItem::with_id(app, "open", "打开工作台", true, None::<&str>)
    else {
        return;
    };
    let Ok(toggle_item) = CheckMenuItem::with_id(
        app,
        "toggle",
        &view.toggle_text,
        view.toggle_enabled,
        view.toggle_checked,
        None::<&str>,
    ) else {
        return;
    };
    let Ok(sep) = PredefinedMenuItem::separator(app) else {
        return;
    };
    let Ok(quit_item) = MenuItem::with_id(app, "quit", "退出潮轴", true, None::<&str>) else {
        return;
    };
    let Ok(menu) = MenuBuilder::new(app)
        .items(&[&open_item, &toggle_item, &sep, &quit_item])
        .build()
    else {
        return;
    };

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip(view.tooltip)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, ev| match ev.id().as_ref() {
            "open" => ensure_main(app),
            "toggle" => press(app, "show"),
            "quit" => begin_exit(app, None),
            _ => {}
        })
        .on_tray_icon_event(|tray, ev| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = ev
            {
                ensure_main(tray.app_handle());
            }
        });
    if let Some(icon) = load_tray_icon(app) {
        builder = builder.icon(icon);
    }
    if builder.build(app).is_ok() {
        *st.tray.lock().unwrap() = Some(TrayHandles {
            toggle: toggle_item,
        });
    }
}

fn remove_tray(app: &AppHandle) {
    let st = app.state::<App>();
    *st.tray.lock().unwrap() = None;
    let _ = app.remove_tray_by_id(TRAY_ID);
}

fn finish_exit(app: &AppHandle) {
    static FINISHED: AtomicBool = AtomicBool::new(false);
    if FINISHED.swap(true, SeqCst) {
        return;
    }
    let st = app.state::<App>();
    st.card.cancel();
    st.updater.cancel();
    if let Some(p) = st.plug.lock().unwrap().as_mut() {
        p.fade(0.0);
    }
    remove_tray(app);
    let next = st.yield_to.lock().unwrap().take();
    if let Some((exe, args, cwd)) = next {
        // 不释放 yield_guard，由内核在进程彻底结束时自动释放，确保新进程不撞单实例锁
        let mut cmd = Command::new(&exe);
        cmd.arg(standby::WAIT_YIELD_ARG).args(&args);
        if cwd.exists() {
            cmd.current_dir(&cwd);
        }
        if cmd.spawn().is_err() {
            let guard = st.yield_guard.lock().unwrap().take();
            standby::release_yield_handle(guard);
        }
    }
    app.exit(0);
}

fn begin_exit(app: &AppHandle, yield_to: Option<(PathBuf, Vec<String>, PathBuf)>) {
    let st = app.state::<App>();
    if st.exiting.swap(true, SeqCst) {
        return;
    }
    st.card.cancel();
    st.updater.cancel();
    if let Some(target) = yield_to {
        *st.yield_guard.lock().unwrap() = standby::hold_yield_lock();
        *st.yield_to.lock().unwrap() = Some(target);
    }
    if let Some(p) = st.plug.lock().unwrap().as_mut() {
        p.fade(0.0);
    }
    if app.get_webview_window("main").is_some() {
        let _ = app.emit("closing", ());
        let later = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            finish_exit(&later);
        });
    } else {
        finish_exit(app);
    }
}

/// 把窗口切到最前面。不许用框架自带的那个：它切不过去时会模拟按一下 Alt（tao 的 force_window_active），踩红线。
fn activate(h: isize) {
    unsafe {
        let _ = SetForegroundWindow(hwnd(h));
    }
}

/// 此刻要占用哪几个快捷键。工作台在前面时交给网页自己处理；游戏开着但人在别的软件里，一个都不占。
fn wanted_keys(e: &Env) -> Vec<&'static str> {
    match e.front {
        Front::Main => vec![],
        Front::Other if e.found => vec![],
        _ if e.live => keys::ACTIONS.to_vec(),
        _ if e.found => vec!["show"],
        _ => vec![],
    }
}

/// 调整位置时悬浮窗铺满画面、会接住鼠标。人一走开就得收，不能留一块看不见的窗口挡着：
/// 拿到过焦点又丢了，立刻收；一直没拿到焦点、人又不在游戏里，等一秒也收。
fn must_stop_editing(last: Front, now: Front, since: Duration) -> bool {
    match now {
        Front::Overlay => false,
        _ if last == Front::Overlay => true,
        Front::Game => false,
        _ => since > Duration::from_secs(1),
    }
}

fn look(app: &AppHandle, last: &Env) -> Env {
    let st = app.state::<App>();
    let live = st.live.load(SeqCst);
    let editing = live && st.editing.load(SeqCst);
    let found = game::find();
    st.game.store(found.as_ref().map_or(0, |g| g.hwnd), SeqCst);
    let fg = game::foreground();
    let (main, overlay) = (st.main.load(SeqCst), st.overlay.load(SeqCst));
    let front = match fg {
        0 => last.front, // 两个窗口交接的一瞬间，系统会说谁都不在前面
        f if f == main => Front::Main,
        f if f == overlay => Front::Overlay,
        f if found.as_ref().is_some_and(|g| g.hwnd == f) => Front::Game,
        _ => Front::Other,
    };
    let (area, visible) = match &found {
        Some(g) => (
            g.area.unwrap_or(last.area),
            g.area.is_some() && front != Front::Other,
        ),
        None => (game::screen_of(hwnd(main)), true),
    };
    // 顺手打自己的心跳：插件超过一秒没见到就当潮轴关了
    let plugin = st.plug.lock().unwrap().as_ref().and_then(|p| {
        p.beat();
        p.plugin()
    });
    let back = plugin.filter(|_| found.is_some());
    let waiting = st.standby.load(SeqCst) && st.reveal.lock().unwrap().waiting();
    Env {
        live,
        editing,
        found: found.is_some(),
        shown: live && visible && !waiting && (found.is_none() || back.is_some() || editing),
        front,
        area,
        plug: back.is_some(),
        missing_heartbeat: false,
        back: back.unwrap_or_default(),
    }
}

#[derive(Default)]
struct HeartbeatWatch {
    since: Option<Instant>,
    connected: bool,
    missing: bool,
}
impl HeartbeatWatch {
    fn observe(&mut self, now: Instant, env: &Env, started: bool) -> bool {
        if started {
            *self = Self::default();
        }
        self.connected |= env.plug;
        if self.connected {
            self.missing = false;
        }
        if env.found && env.front == Front::Game && !self.connected {
            let start = *self.since.get_or_insert(now);
            self.missing |= now.duration_since(start) >= Duration::from_secs(60);
        } else {
            self.since = None;
        }
        self.missing
    }
}

fn watch(app: AppHandle, rx: Receiver<()>) {
    let mut last = Env::default();
    let mut first = true;
    let mut edit_since = Instant::now();
    let mut heartbeat = HeartbeatWatch::default();
    loop {
        let st = app.state::<App>();
        let standby_on = st.standby.load(SeqCst);
        let mut now = look(&app, &last);
        now.missing_heartbeat = heartbeat.observe(Instant::now(), &now, now.found && !last.found);
        let auto = st.auto.load(SeqCst);
        let follow = auto && st.follow.load(SeqCst);

        // 后台待命：鸣潮从无到有，自动打开悬浮窗（自动认队开着先不露面，认到队才露）
        if standby_on && !last.found && now.found {
            let open_auto = st
                .reveal
                .lock()
                .unwrap()
                .on_game_appear(true, auto, now.live);
            if open_auto {
                ensure_overlay(&app);
                st.live.store(true, SeqCst);
                last.found = true;
                continue;
            }
        }

        // 游戏关了，悬浮窗跟着关，不留在桌面上；后台待命恢复下次自动打开
        if last.found && !now.found {
            st.reveal.lock().unwrap().on_game_gone();
            if now.live {
                last.found = false;
                set_live_internal(&app, false, false);
                continue;
            }
        }

        // 后台待命下按需建/销悬浮窗：只有工作台或鸣潮开着时才保留网页进程
        if standby_on {
            let need_overlay = now.found || st.main.load(SeqCst) != 0;
            let has_overlay = st.overlay.load(SeqCst) != 0;
            if need_overlay && !has_overlay {
                ensure_overlay(&app);
            } else if !need_overlay && has_overlay {
                destroy_overlay(&app);
            }
        }

        st.eye.aim(eye::Aim {
            at: eye::sight(&now, auto, st.game.load(SeqCst)),
            keep: auto && now.found,
            follow,
        });
        if !now.editing {
            edit_since = Instant::now();
        } else if must_stop_editing(last.front, now.front, edit_since.elapsed()) {
            set_editing(&app, false);
            continue;
        }
        if now != last || first {
            if first || wanted_keys(&now) != wanted_keys(&last) {
                st.keys.set_active(wanted_keys(&now));
            }
            // 游戏刚回到最前面时重新压到它上面。插件画的时候自己的窗口不许盖上去
            let ov = st.overlay.load(SeqCst);
            if ov != 0
                && now.shown
                && (now.front != last.front || !last.shown)
                && (!now.plug || now.editing)
            {
                unsafe {
                    let _ = SetWindowPos(
                        hwnd(ov),
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
            }
            *st.env.lock().unwrap() = now;
            if standby_on {
                refresh_tray(&app);
            }
            let _ = app.emit("env", now);
            last = now;
            first = false;
        }
        let idle_standby = standby_on && !now.found && st.main.load(SeqCst) == 0;
        let wait_ms = if idle_standby { 1000 } else { 200 };
        match rx.recv_timeout(Duration::from_millis(wait_ms)) {
            Ok(()) => while rx.try_recv().is_ok() {},
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// 平时：鼠标穿透、不抢焦点、不进任务栏和 Alt+Tab。调整位置时才能点到。
fn overlay_style(h: isize, touchable: bool) {
    let fixed = (WS_EX_LAYERED | WS_EX_TOOLWINDOW).0 as isize;
    let pass = (WS_EX_TRANSPARENT | WS_EX_NOACTIVATE).0 as isize;
    unsafe {
        let now = GetWindowLongPtrW(hwnd(h), GWL_EXSTYLE);
        SetWindowLongPtrW(
            hwnd(h),
            GWL_EXSTYLE,
            if touchable {
                (now | fixed) & !pass
            } else {
                now | fixed | pass
            },
        );
        let _ = SetLayeredWindowAttributes(hwnd(h), COLORREF(0), 255, LWA_ALPHA);
    }
}

const DEFAULT_BINDS: [(&str, &str); 5] = [
    ("show", "End"),
    ("cycle", "Delete"),
    ("next", "F9"),
    ("prev", "Ctrl+F9"),
    ("edit", "F10"),
];
const FALLBACK_BINDS: [&str; 9] = [
    "End", "F9", "F10", "F11", "F8", "Ctrl+F9", "Ctrl+F10", "Ctrl+F11", "Ctrl+F8",
];

/// 旧存档若绑了 F12（或组合），先换回默认键；默认键被占用时按固定候选表取第一个空的。
fn repair_f12_binds(raw: &Value) -> Option<serde_json::Map<String, Value>> {
    let obj = raw.as_object()?;
    let has_f12 = keys::ACTIONS.iter().any(|a| {
        obj.get(*a)
            .and_then(Value::as_str)
            .is_some_and(keys::is_f12)
    });
    if !has_f12 {
        return None;
    }
    let mut out = obj.clone();
    let mut used: Vec<keys::Key> = Vec::new();
    for (action, def) in DEFAULT_BINDS {
        match obj.get(action).and_then(Value::as_str) {
            Some(s) if keys::is_f12(s) => {}
            Some(s) => {
                if let Some(k) = keys::parse(s) {
                    used.push(k);
                }
            }
            None => {
                if let Some(k) = keys::parse(def) {
                    used.push(k);
                }
            }
        }
    }
    for (action, def) in DEFAULT_BINDS {
        if !obj
            .get(action)
            .and_then(Value::as_str)
            .is_some_and(keys::is_f12)
        {
            continue;
        }
        let picked = std::iter::once(def)
            .chain(FALLBACK_BINDS)
            .find(|cand| keys::parse(cand).is_some_and(|k| !used.contains(&k)))
            .unwrap_or(def);
        if let Some(k) = keys::parse(picked) {
            used.push(k);
        }
        out.insert(action.to_string(), json!(picked));
    }
    Some(out)
}

/// 老存档缺少新增动作（如切同队轴 cycle）时，自动补默认键；若默认键已被别的动作占用，按候选表避让。
fn fill_missing_binds(raw: &Value) -> Option<serde_json::Map<String, Value>> {
    let obj = raw.as_object()?;
    let missing = DEFAULT_BINDS.iter().any(|(action, _)| {
        !obj.get(*action)
            .and_then(Value::as_str)
            .is_some_and(|s| keys::parse(s).is_some())
    });
    if !missing {
        return None;
    }
    let mut out = obj.clone();
    let mut used: Vec<keys::Key> = DEFAULT_BINDS
        .iter()
        .filter_map(|(action, _)| obj.get(*action)?.as_str().and_then(keys::parse))
        .collect();
    for (action, def) in DEFAULT_BINDS {
        if obj
            .get(action)
            .and_then(Value::as_str)
            .is_some_and(|s| keys::parse(s).is_some())
        {
            continue;
        }
        let picked = std::iter::once(def)
            .chain(FALLBACK_BINDS)
            .find(|cand| keys::parse(cand).is_some_and(|k| !used.contains(&k)))
            .unwrap_or(def);
        if let Some(k) = keys::parse(picked) {
            used.push(k);
        }
        out.insert(action.to_string(), json!(picked));
    }
    Some(out)
}

fn binds_of(doc: &Value) -> keys::Binds {
    keys::ACTIONS
        .iter()
        .filter_map(|a| Some((a.to_string(), keys::parse(doc.get(a)?.as_str()?)?)))
        .collect()
}

/// 存档里没写就是开着
fn auto_of(auto: Option<&Value>) -> bool {
    auto.and_then(|a| a.get("team")?.as_bool()).unwrap_or(true)
}

/// 切人跟轴开关：存档里没写就是开着
fn follow_of(auto: Option<&Value>) -> bool {
    auto.and_then(|a| a.get("follow")?.as_bool())
        .unwrap_or(true)
}

fn show_key_of(doc: Option<&Value>) -> String {
    doc.and_then(|d| d.get("show")?.as_str())
        .unwrap_or("End")
        .to_string()
}

fn press(app: &AppHandle, action: &str) {
    let st = app.state::<App>();
    if action == "show" {
        let cur_live = st.live.load(SeqCst);
        let found = st.env.lock().unwrap().found;
        let next = st.reveal.lock().unwrap().on_toggle_show(cur_live, found);
        set_live_internal(app, next, false);
    } else if st.live.load(SeqCst) {
        let _ = app.emit("act", action);
    }
}

fn set_live(app: &AppHandle, on: bool) {
    set_live_internal(app, on, true);
}

fn set_live_internal(app: &AppHandle, on: bool, manual: bool) {
    let st = app.state::<App>();
    if manual {
        let found = st.env.lock().unwrap().found;
        st.reveal.lock().unwrap().on_manual_live(on, found);
    }
    if on {
        ensure_overlay(app);
    }
    if !on && st.editing.load(SeqCst) {
        set_editing(app, false);
    }
    st.live.store(on, SeqCst);
    if st.standby.load(SeqCst) {
        refresh_tray(app);
    }
    st.poke();
}

fn set_editing(app: &AppHandle, on: bool) {
    let st = app.state::<App>();
    let h = st.overlay.load(SeqCst);
    if h == 0 {
        st.editing.store(false, SeqCst);
        return;
    }
    st.editing.store(on, SeqCst);
    overlay_style(h, on);
    let latest = st.editing.load(SeqCst);
    if latest != on {
        overlay_style(h, latest);
    }
    if latest {
        activate(h);
    } else {
        // 把焦点还给游戏，不用再点一下
        let back = match st.game.load(SeqCst) {
            0 => st.main.load(SeqCst),
            g => g,
        };
        if game::foreground() == h {
            activate(back);
        }
    }
    st.poke();
}

#[tauri::command]
fn backup(st: State<App>) -> Result<(), String> {
    st.store.lock().unwrap().backup()
}

#[tauri::command]
fn load(st: State<App>) -> Value {
    let store = st.store.lock().unwrap();
    json!({
        "doc": store.doc,
        "readonly": store.readonly(),
        "env": *st.env.lock().unwrap(),
        "failed": *st.failed.lock().unwrap(),
        "team": *st.team.lock().unwrap(),
        "field": *st.field.lock().unwrap(),
        "appVersion": env!("CARGO_PKG_VERSION"),
        "rev": concat!(env!("CARGO_PKG_VERSION"), " (", env!("CZ_REV"), ")"),
    })
}

/// 存一项，并告诉另一个窗口
#[tauri::command]
fn put(
    app: AppHandle,
    win: WebviewWindow,
    st: State<App>,
    key: String,
    value: Value,
) -> Result<(), String> {
    if key == "binds" {
        st.keys.set_binds(binds_of(&value));
        *st.show_key.lock().unwrap() = show_key_of(Some(&value));
        if st.standby.load(SeqCst) {
            refresh_tray(&app);
        }
    }
    if key == "auto" {
        let auto = auto_of(Some(&value));
        let follow = follow_of(Some(&value));
        st.auto.store(auto, SeqCst);
        st.follow.store(follow, SeqCst);
        st.reveal.lock().unwrap().on_auto_team_changed(auto);
        if !auto || !follow {
            *st.field.lock().unwrap() = None;
        }
        st.poke();
    }
    let _ = app.emit(
        "put",
        json!({"from": win.label(), "key": key, "value": value}),
    );
    st.store.lock().unwrap().put(&key, value)
}

#[tauri::command]
fn bindable(text: String) -> bool {
    keys::parse(&text).is_some()
}

#[tauri::command]
fn live(app: AppHandle, on: bool) {
    set_live(&app, on);
}

#[tauri::command]
fn act(app: AppHandle, name: String) {
    press(&app, &name);
}

#[tauri::command]
fn edit(app: AppHandle, on: bool) {
    set_editing(&app, on);
}

/// 悬浮窗摆到屏幕的哪一块；不给就藏起来
#[tauri::command]
fn place(st: State<App>, area: Option<Area>) {
    let raw_h = st.overlay.load(SeqCst);
    if raw_h == 0 {
        return;
    }
    let h = hwnd(raw_h);
    unsafe {
        match area {
            Some(a) => {
                // 跨到缩放不同的屏幕时，第一次会被系统改尺寸，再摆一次就准
                for _ in 0..2 {
                    let _ = SetWindowPos(
                        h,
                        Some(HWND_TOPMOST),
                        a.x,
                        a.y,
                        a.w,
                        a.h,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                }
            }
            None => {
                let _ = ShowWindow(h, SW_HIDE);
            }
        }
    }
}

/// 给插件换一张提词条图（二进制，格式见 plug.rs）
#[tauri::command]
fn plug_strip(st: State<App>, request: tauri::ipc::Request) -> Result<(), String> {
    let tauri::ipc::InvokeBody::Raw(data) = request.body() else {
        return Err("图片要按二进制传".into());
    };
    match st.plug.lock().unwrap().as_mut() {
        Some(p) => p.image(data),
        None => Ok(()),
    }
}

/// 只改插件那份的不透明度
#[tauri::command]
fn plug_fade(st: State<App>, opacity: f32) {
    if let Some(p) = st.plug.lock().unwrap().as_mut() {
        p.fade(opacity);
    }
}

/// 存一张排轴卡片 PNG（二进制：2 字节小端文件名长度 + UTF-8 文件名 + PNG）
#[tauri::command]
async fn save_card(st: State<'_, App>, request: tauri::ipc::Request<'_>) -> Result<String, String> {
    let tauri::ipc::InvokeBody::Raw(data) = request.body() else {
        return Err("图片要按二进制传".into());
    };
    let (name, png) = save::unpack(data)?;
    let owner = st.main.load(SeqCst);
    tauri::async_runtime::spawn_blocking(move || {
        std::thread::spawn(move || save::save_png(owner, &name, &png))
            .join()
            .map_err(|_| "保存窗口异常退出".to_string())?
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 打开系统原生选择图片窗口并读回字节（独立 STA 线程，管理员提权下同样可用；取消返回空二进制）
#[tauri::command]
async fn pick_card(st: State<'_, App>) -> Result<tauri::ipc::Response, String> {
    let owner = st.main.load(SeqCst);
    let bytes = tauri::async_runtime::spawn_blocking(move || {
        std::thread::spawn(move || save::pick_image(owner))
            .join()
            .map_err(|_| "选择图片窗口异常退出".to_string())?
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(tauri::ipc::Response::new(bytes))
}

/// 读系统剪贴板里的图片（CF_HDROP 文件 / PNG / DIB 兜底；无图返回空二进制）
#[tauri::command]
async fn read_clipboard_image() -> Result<tauri::ipc::Response, String> {
    let bytes = tauri::async_runtime::spawn_blocking(save::read_clipboard_image)
        .await
        .map_err(|e| e.to_string())??;
    Ok(tauri::ipc::Response::new(bytes))
}

struct RestoreMainGuard {
    app: AppHandle,
    fallback_hwnd: isize,
    active: bool,
}

impl Drop for RestoreMainGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        if let Some(st) = self.app.try_state::<App>() {
            if st.exiting.load(SeqCst) {
                return;
            }
        }
        if let Some(w) = self.app.get_webview_window("main") {
            let _ = w.show();
            let h = w.hwnd().ok().map_or(self.fallback_hwnd, |h| h.0 as isize);
            if h != 0 {
                activate(h);
            }
        }
    }
}

/// 全屏冻结框选截屏：未设 CZ_SNIP 时先隐藏主窗等 ~120ms，RAII 保证无论成功/取消/异常均恢复显示并激活
#[tauri::command]
async fn snip_screen(app: AppHandle, st: State<'_, App>) -> Result<tauri::ipc::Response, String> {
    let is_fake = std::env::var_os("CZ_SNIP").is_some_and(|v| !v.is_empty());
    let main_hwnd = st.main.load(SeqCst);
    let was_visible = if !is_fake {
        if let Some(w) = app.get_webview_window("main") {
            let vis = w.is_visible().unwrap_or(true);
            if vis {
                let _ = w.hide();
            }
            vis
        } else {
            false
        }
    } else {
        false
    };
    let app_for_guard = app.clone();
    let bytes = tauri::async_runtime::spawn_blocking(move || {
        let _restore = RestoreMainGuard {
            app: app_for_guard,
            fallback_hwnd: main_hwnd,
            active: was_visible,
        };
        if was_visible {
            std::thread::sleep(Duration::from_millis(120));
        }
        snip::capture_region()
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(tauri::ipc::Response::new(bytes))
}

/// 本地 WinRT OCR 识字（二进制：4 字节小端宽 + 4 字节小端高 + RGBA8）
#[tauri::command]
async fn ocr_image(request: tauri::ipc::Request<'_>) -> Result<ocr::OcrOutcome, String> {
    let tauri::ipc::InvokeBody::Raw(data) = request.body() else {
        return Err("图片要按二进制传".into());
    };
    ocr::parse_rgba(data)?;
    let payload = data.to_vec();
    tauri::async_runtime::spawn_blocking(move || ocr::recognize_rgba(&payload))
        .await
        .map_err(|e| e.to_string())?
}

/// 多选本地图片（上限夹紧 1..=4，独立 STA 线程原生 COM 弹窗，返回 [u32 count][u32 len][bytes]...）
#[tauri::command]
async fn pick_cards(
    st: State<'_, App>,
    max_count: Option<usize>,
) -> Result<tauri::ipc::Response, String> {
    let owner = st.main.load(SeqCst);
    let limit = max_count.unwrap_or(4);
    let items = tauri::async_runtime::spawn_blocking(move || {
        std::thread::spawn(move || save::pick_images(owner, limit))
            .join()
            .map_err(|_| "选择图片窗口异常退出".to_string())?
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(tauri::ipc::Response::new(save::pack_multi_picked(&items)))
}

/// 将 RGBA8 图片写入系统剪贴板（二进制：4 字节小端宽 + 4 字节小端高 + RGBA8）
#[tauri::command]
async fn copy_image_clipboard(request: tauri::ipc::Request<'_>) -> Result<(), String> {
    let tauri::ipc::InvokeBody::Raw(data) = request.body() else {
        return Err("图片要按二进制传".into());
    };
    ocr::parse_rgba(data)?;
    let payload = data.to_vec();
    tauri::async_runtime::spawn_blocking(move || save::write_clipboard_image(&payload))
        .await
        .map_err(|e| e.to_string())?
}

/// 读排轴卡片里的二维码（二进制：4 字节小端宽 + 4 字节小端高 + 8 位灰度）
#[tauri::command]
async fn read_card(
    st: State<'_, App>,
    request: tauri::ipc::Request<'_>,
) -> Result<card::ReadResult, String> {
    let tauri::ipc::InvokeBody::Raw(data) = request.body() else {
        return Err("图片要按二进制传".into());
    };
    card::parse_gray(data)?;
    let payload = data.to_vec();
    let runner = st.card.clone();
    tauri::async_runtime::spawn_blocking(move || runner.read(&payload))
        .await
        .map_err(|e| e.to_string())?
}

/// 取消正在跑的读码子进程（关窗或清空时调）
#[tauri::command]
fn cancel_card(st: State<App>) {
    st.card.cancel();
}

/// 写入一条导入记录到存档目录的 import.log（最多 100 行，单条 300 字去换行，失败静默）
#[tauri::command]
fn import_log(st: State<App>, line: String) {
    st.card.log(&line);
}

#[derive(Clone, Serialize)]
struct GameChoice {
    dir: String,
    source: String,
}

#[derive(Serialize)]
struct PluginScanResult {
    games: Vec<GameChoice>,
    active_dir: Option<String>,
    active_source: Option<String>,
    report: Option<install::InspectReport>,
    error: Option<String>,
}

#[derive(Serialize)]
struct PluginInspectResult {
    active_dir: String,
    active_source: String,
    report: install::InspectReport,
}

fn norm_path_key(path: &Path) -> String {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = resolved.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    let mut normalized = s.replace('/', "\\");
    while normalized.len() > 3 && normalized.ends_with('\\') {
        normalized.pop();
    }
    normalized.to_ascii_lowercase()
}

fn discover_plugin_games() -> Vec<GameChoice> {
    if let Some(raw) = std::env::var_os("CZ_GAME_DIRS") {
        let s = raw.to_string_lossy();
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            if trimmed.eq_ignore_ascii_case("none") {
                return Vec::new();
            }
            let mut out = Vec::new();
            let mut seen = HashSet::new();
            for part in trimmed.split(';') {
                let p = part.trim();
                if p.is_empty() {
                    continue;
                }
                if let Some((resolved, _)) = install::resolve_game_dir(Path::new(p)) {
                    let key = norm_path_key(&resolved);
                    if seen.insert(key) {
                        out.push(GameChoice {
                            dir: resolved.to_string_lossy().into_owned(),
                            source: "自动检测".to_string(),
                        });
                    }
                }
            }
            return out;
        }
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for entry in install::discover_games() {
        let key = norm_path_key(&entry.dir);
        if seen.insert(key) {
            out.push(GameChoice {
                dir: entry.dir.to_string_lossy().into_owned(),
                source: entry.source,
            });
        }
    }
    out
}

fn read_record_game_dir(data_dir: &Path) -> Option<PathBuf> {
    let bytes = fs::read(data_dir.join("plugin-install.json")).ok()?;
    let val = serde_json::from_slice::<Value>(&bytes).ok()?;
    let raw = val.get("game_dir")?.as_str()?;
    install::resolve_game_dir(Path::new(raw)).map(|(resolved, _)| resolved)
}

fn read_store_plugin_dir(st: &State<'_, App>) -> Option<PathBuf> {
    let raw = st
        .store
        .lock()
        .unwrap()
        .doc
        .get("plugin_dir")
        .and_then(Value::as_str)
        .map(str::to_string)?;
    install::resolve_game_dir(Path::new(&raw)).map(|(resolved, _)| resolved)
}

fn remember_plugin_dir(st: &State<'_, App>, dir: &Path) {
    let s = dir.to_string_lossy().into_owned();
    let _ = st.store.lock().unwrap().put("plugin_dir", json!(s));
}

#[tauri::command]
async fn plugin_scan(st: State<'_, App>) -> Result<PluginScanResult, String> {
    let data_dir = st.data_dir.clone();
    let stored_dir = read_store_plugin_dir(&st);
    tauri::async_runtime::spawn_blocking(move || {
        let mut games = discover_plugin_games();
        let saved_pick = read_record_game_dir(&data_dir)
            .map(|d| (d, "安装记录".to_string()))
            .or_else(|| stored_dir.map(|d| (d, "手动选择".to_string())));

        let active = if let Some((saved_dir, saved_src)) = saved_pick {
            let key = norm_path_key(&saved_dir);
            if let Some(found) = games
                .iter()
                .find(|g| norm_path_key(Path::new(&g.dir)) == key)
            {
                Some(found.clone())
            } else {
                let choice = GameChoice {
                    dir: saved_dir.to_string_lossy().into_owned(),
                    source: saved_src,
                };
                games.insert(0, choice.clone());
                Some(choice)
            }
        } else {
            games.first().cloned()
        };

        let (active_dir, active_source, report, error) = match active {
            Some(c) => match install::inspect_game(&data_dir, Path::new(&c.dir)) {
                Ok(rep) => (Some(c.dir), Some(c.source), Some(rep), None),
                Err(err) => (Some(c.dir), Some(c.source), None, Some(err)),
            },
            None => (None, None, None, None),
        };

        PluginScanResult {
            games,
            active_dir,
            active_source,
            report,
            error,
        }
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn plugin_inspect(st: State<'_, App>, dir: String) -> Result<PluginInspectResult, String> {
    let data_dir = st.data_dir.clone();
    let (resolved_dir, win64_source, report) = tauri::async_runtime::spawn_blocking(move || {
        let (resolved, _) = install::resolve_game_dir(Path::new(&dir))
            .ok_or_else(|| "所选目录中未找到鸣潮主程序（Client-Win64-Shipping.exe）".to_string())?;
        let report = install::inspect_game(&data_dir, &resolved)?;
        let key = norm_path_key(&resolved);
        let source = discover_plugin_games()
            .into_iter()
            .find(|g| norm_path_key(Path::new(&g.dir)) == key)
            .map(|g| g.source)
            .unwrap_or_else(|| "手动选择".to_string());
        Ok::<_, String>((resolved, source, report))
    })
    .await
    .map_err(|e| e.to_string())??;
    remember_plugin_dir(&st, &resolved_dir);
    Ok(PluginInspectResult {
        active_dir: resolved_dir.to_string_lossy().into_owned(),
        active_source: win64_source,
        report,
    })
}

#[tauri::command]
async fn plugin_pick_dir(st: State<'_, App>) -> Result<Option<PluginInspectResult>, String> {
    let owner = st.main.load(SeqCst);
    let data_dir = st.data_dir.clone();
    let picked = tauri::async_runtime::spawn_blocking(move || {
        let chosen = std::thread::spawn(move || save::pick_folder(owner))
            .join()
            .map_err(|_| "选择目录窗口异常退出".to_string())??;
        let Some(folder) = chosen else {
            return Ok::<_, String>(None);
        };
        let (resolved, _) = install::resolve_game_dir(&folder)
            .ok_or_else(|| "所选目录中未找到鸣潮主程序（Client-Win64-Shipping.exe）".to_string())?;
        let report = install::inspect_game(&data_dir, &resolved)?;
        Ok(Some((resolved, report)))
    })
    .await
    .map_err(|e| e.to_string())??;
    match picked {
        Some((resolved, report)) => {
            remember_plugin_dir(&st, &resolved);
            Ok(Some(PluginInspectResult {
                active_dir: resolved.to_string_lossy().into_owned(),
                active_source: "手动选择".to_string(),
                report,
            }))
        }
        None => Ok(None),
    }
}

#[tauri::command]
async fn plugin_install(
    st: State<'_, App>,
    dir: String,
    confirmed: Option<bool>,
    downgrade: Option<bool>,
) -> Result<install::OpOutcome, String> {
    let data_dir = st.data_dir.clone();
    let downgrade = downgrade.unwrap_or_default();
    if downgrade && !st.env.lock().unwrap().missing_heartbeat {
        return Err("ReShade 状态变化，请重新检测".into());
    }
    let dir_clone = dir.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        install::apply_plugin(
            &data_dir,
            Path::new(&dir_clone),
            game::find().is_some(),
            confirmed.unwrap_or_default(),
            downgrade,
        )
    })
    .await
    .map_err(|e| e.to_string())??;
    if let Some(rep) = &outcome.report {
        remember_plugin_dir(&st, &rep.game_dir);
    } else if let Some((resolved, _)) = install::resolve_game_dir(Path::new(&dir)) {
        remember_plugin_dir(&st, &resolved);
    }
    Ok(outcome)
}

#[tauri::command]
async fn plugin_update(st: State<'_, App>, dir: String) -> Result<install::OpOutcome, String> {
    let data_dir = st.data_dir.clone();
    let game_running = game::find().is_some();
    let dir_clone = dir.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        install::update_plugin(&data_dir, Path::new(&dir_clone), game_running)
    })
    .await
    .map_err(|e| e.to_string())??;
    if let Some(rep) = &outcome.report {
        remember_plugin_dir(&st, &rep.game_dir);
    } else if let Some((resolved, _)) = install::resolve_game_dir(Path::new(&dir)) {
        remember_plugin_dir(&st, &resolved);
    }
    Ok(outcome)
}

#[tauri::command]
async fn plugin_uninstall(
    app: AppHandle,
    st: State<'_, App>,
    dir: Option<String>,
    clean_reshade_config: Option<bool>,
    clean_app_config: Option<bool>,
) -> Result<install::OpOutcome, String> {
    let data_dir = st.data_dir.clone();
    let game_running = game::find().is_some();
    let clean_rs = clean_reshade_config.unwrap_or(false);
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        install::uninstall_plugin_opts(
            &data_dir,
            dir.as_deref().map(Path::new),
            game_running,
            clean_rs,
        )
    })
    .await
    .map_err(|e| e.to_string())??;
    if clean_app_config == Some(true) {
        if st.standby.load(SeqCst) {
            let _ = standby::disable();
            st.standby.store(false, SeqCst);
            remove_tray(&app);
            st.reveal.lock().unwrap().on_auto_team_changed(false);
            st.poke();
        }
        st.store.lock().unwrap().clear_all()?;
    }
    Ok(outcome)
}

#[tauri::command]
fn update_info(st: State<App>) -> Value {
    let store = st.store.lock().unwrap();
    let cfg = store.doc.get("update");
    let route =
        updater::Route::parse_lossy(cfg.and_then(|v| v.get("route")).and_then(Value::as_str));
    let auto_check = cfg
        .and_then(|v| v.get("auto_check"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let last_checked_at = cfg
        .and_then(|v| v.get("last_checked_at"))
        .and_then(Value::as_u64);
    json!({
        "app_version": env!("CARGO_PKG_VERSION"),
        "rev": concat!(env!("CARGO_PKG_VERSION"), " (", env!("CZ_REV"), ")"),
        "route": route.as_str(),
        "auto_check": auto_check,
        "last_checked_at": last_checked_at,
    })
}

#[tauri::command]
async fn update_check(
    st: State<'_, App>,
    route: Option<String>,
) -> Result<updater::UpdateCheckResult, String> {
    let chosen_route = match route.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => updater::Route::parse_strict(raw)?,
        None => {
            let store = st.store.lock().unwrap();
            updater::Route::parse_lossy(
                store
                    .doc
                    .get("update")
                    .and_then(|v| v.get("route"))
                    .and_then(Value::as_str),
            )
        }
    };
    let result =
        tauri::async_runtime::spawn_blocking(move || updater::check_for_updates(chosen_route))
            .await
            .map_err(|e| e.to_string())??;
    Ok(result)
}

fn home_exe(store: &store::Store) -> Option<PathBuf> {
    store
        .doc
        .get(standby::HOME_KEY)
        .and_then(Value::as_str)
        .map(PathBuf::from)
}

/// 记住桌面程序在哪，后台副本更新时要换的是它（B-050）。副本自己不记；存档只读时记不了，不打扰用户
fn remember_home(store: &mut store::Store, exe: &Path) {
    if !standby::same_path(exe, &standby::copy_path()) {
        let _ = store.put(standby::HOME_KEY, json!(exe.to_string_lossy()));
    }
}

#[tauri::command]
async fn update_download_app(
    app: AppHandle,
    st: State<'_, App>,
    route: String,
) -> Result<updater::AppUpdateOutcome, String> {
    if game::find().is_some() {
        return Err("请先退出鸣潮后再操作".into());
    }
    let chosen_route = updater::Route::parse_strict(&route)?;
    let standby_on = st.standby.load(SeqCst);
    let data_dir = st.data_dir.clone();
    let updater = st.updater.clone();
    let current_exe = std::env::current_exe().map_err(|e| format!("无法定位当前程序（{e}）"))?;
    let home = home_exe(&st.store.lock().unwrap());
    let target =
        standby::update_target(&current_exe, &standby::copy_path(), home.as_deref(), |p| {
            install::app_version(p).is_some()
        });
    // 换的是桌面那份时，副本正在跑、写不进去，由新版重开后自己同步
    let sync_now = standby_on && target == current_exe;
    let is_test_mode = std::env::var_os("CZ_DATA").is_some();
    let app_for_ev = app.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        updater.download_and_stage_app(
            chosen_route,
            &data_dir,
            &target,
            sync_now,
            !is_test_mode,
            move |ev| {
                let _ = app_for_ev.emit("update-progress", ev);
            },
        )
    })
    .await
    .map_err(|e| e.to_string())??;
    if outcome.restart_triggered {
        begin_exit(&app, None);
    }
    Ok(outcome)
}

#[tauri::command]
fn update_cancel(st: State<App>) {
    st.updater.cancel();
}

#[tauri::command]
fn ready(app: AppHandle, win: WebviewWindow) {
    let _ = win.show();
    activate(raw(&app, win.label()));
    // 走到这里说明这一版确实打得开，更新时留的旧版备份可以清掉了
    std::thread::spawn(|| {
        if let Ok(exe) = std::env::current_exe() {
            updater::remove_old_backup(&exe, updater::OLD_BACKUP_RETRY_LIMIT);
        }
    });
}

#[tauri::command]
fn set_standby(app: AppHandle, st: State<App>, on: bool) -> Result<(), String> {
    if on {
        standby::enable()?;
    } else {
        standby::disable()?;
    }
    {
        let mut store = st.store.lock().unwrap();
        store.put("standby", json!(on))?;
        if let (true, Ok(exe)) = (on, std::env::current_exe()) {
            remember_home(&mut store, &exe);
        }
    }
    st.standby.store(on, SeqCst);
    if on {
        install_tray(&app);
    } else {
        remove_tray(&app);
        st.reveal.lock().unwrap().on_auto_team_changed(false);
    }
    st.poke();
    Ok(())
}

#[tauri::command]
fn restart(app: AppHandle) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let args: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| a != standby::WAIT_YIELD_ARG && a != standby::STANDBY_ARG)
        .collect();
    let cwd = std::env::current_dir().unwrap_or_default();
    begin_exit(&app, Some((exe, args, cwd)));
    Ok(())
}

#[tauri::command]
fn quit(app: AppHandle, st: State<App>) {
    if st.exiting.load(SeqCst) || !st.standby.load(SeqCst) {
        st.exiting.store(true, SeqCst);
        finish_exit(&app);
        return;
    }
    // 后台待命开着：关掉工作台只是收起（销毁网页释放内存），进程留在托盘里
    st.card.cancel();
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.destroy();
    }
    st.main.store(0, SeqCst);
    st.poke();
}

fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if args.iter().any(|a| a == card::READ_CARD_ARG) {
        card::run_worker(card::worker_timeout_from_args(&args));
        return;
    }
    standby::wait_if_yielding();
    let start_standby = std::env::args().any(|a| a == standby::STANDBY_ARG);
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            let cur = std::env::current_exe().unwrap_or_default();
            let is_older = |p: &Path| {
                install::app_version(p)
                    .is_some_and(|v| install::compare_semver(&v, env!("CARGO_PKG_VERSION")).is_lt())
            };
            match standby::decide_second_instance(&cur, &args, &cwd, is_older) {
                standby::InstanceAction::OpenMain => ensure_main(app),
                standby::InstanceAction::OpenSame(exe) => {
                    if let Some(st) = app.try_state::<App>() {
                        remember_home(&mut st.store.lock().unwrap(), &exe);
                    }
                    ensure_main(app);
                }
                standby::InstanceAction::OpenNewer(exe) => {
                    // 可能是用户特意留的旧版：已经记着一份还在的桌面程序，就不改记它
                    if let Some(st) = app.try_state::<App>() {
                        let mut store = st.store.lock().unwrap();
                        if !home_exe(&store).is_some_and(|h| h.is_file()) {
                            remember_home(&mut store, &exe);
                        }
                    }
                    ensure_main(app);
                }
                standby::InstanceAction::YieldTo { exe, args, cwd } => {
                    begin_exit(app, Some((exe, args, cwd)));
                }
            }
        }))
        .invoke_handler(tauri::generate_handler![
            load,
            backup,
            put,
            bindable,
            live,
            act,
            edit,
            place,
            plug_strip,
            plug_fade,
            save_card,
            pick_card,
            pick_cards,
            read_clipboard_image,
            copy_image_clipboard,
            snip_screen,
            ocr_image,
            read_card,
            cancel_card,
            import_log,
            plugin_scan,
            plugin_inspect,
            plugin_pick_dir,
            plugin_install,
            plugin_update,
            plugin_uninstall,
            update_info,
            update_check,
            update_download_app,
            update_cancel,
            set_standby,
            ready,
            restart,
            quit
        ])
        .setup(move |app| {
            let h = app.handle().clone();
            // CZ_DATA：自动测试用独立目录，不碰用户的轴
            let dir = match std::env::var_os("CZ_DATA") {
                Some(d) => d.into(),
                None => app.path().app_data_dir()?,
            };
            let dir: std::path::PathBuf = dir;
            let _ = install::auto_update(&dir, game::find().is_some());
            let mut store = store::Store::open(dir.join("data.json"));
            if let Some(repaired) = store.doc.get("binds").and_then(repair_f12_binds) {
                store.patch_in_memory("binds", Value::Object(repaired));
            }
            if let Some(filled) = store.doc.get("binds").and_then(fill_missing_binds) {
                store.patch_in_memory("binds", Value::Object(filled));
            }
            let card = card::Runner::new(dir.join("import.log"));
            let (a, b) = (h.clone(), h.clone());
            let keys = keys::Keys::start(
                move |action| press(&a, action),
                move |failed| {
                    if let Some(st) = b.try_state::<App>() {
                        *st.failed.lock().unwrap() = failed.clone();
                    }
                    let _ = b.emit("failed", failed);
                },
            );
            let binds = store.doc.get("binds").map(binds_of);
            let show_key = show_key_of(store.doc.get("binds"));
            let auto = auto_of(store.doc.get("auto"));
            let follow = follow_of(store.doc.get("auto"));
            let standby_on = store
                .doc
                .get("standby")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || start_standby;
            if let (true, Ok(exe)) = (standby_on, std::env::current_exe()) {
                remember_home(&mut store, &exe);
            }
            let c = h.clone();
            let plug = Arc::new(Mutex::new(plug::Plug::create()));
            let eye = eye::Eye::start(dir.clone(), plug.clone(), move |ev| match ev {
                eye::EyeEvent::Team(team) => {
                    if let Some(st) = c.try_state::<App>() {
                        let mut cur = st.team.lock().unwrap();
                        if *cur != team {
                            *st.field.lock().unwrap() = None;
                        }
                        *cur = team;
                        if team.is_some() && st.reveal.lock().unwrap().on_team_seen() {
                            st.poke();
                        }
                    }
                    let _ = c.emit("team", team);
                }
                eye::EyeEvent::Field(info) => {
                    if let Some(st) = c.try_state::<App>() {
                        *st.field.lock().unwrap() = Some(info.slot);
                    }
                    let _ = c.emit("field", info);
                }
                eye::EyeEvent::Gap(kind) => {
                    let _ = c.emit("gap", kind);
                }
            });
            let (tx, rx) = mpsc::channel();
            app.manage(App {
                data_dir: dir,
                store: Mutex::new(store),
                keys,
                env: Mutex::default(),
                failed: Mutex::default(),
                live: AtomicBool::new(false),
                editing: AtomicBool::new(false),
                game: AtomicIsize::new(0),
                main: AtomicIsize::new(0),
                main_gen: AtomicU64::new(0),
                overlay: AtomicIsize::new(0),
                poke: Mutex::new(tx),
                auto: AtomicBool::new(auto),
                follow: AtomicBool::new(follow),
                standby: AtomicBool::new(standby_on),
                exiting: AtomicBool::new(false),
                reveal: Mutex::default(),
                show_key: Mutex::new(show_key),
                tray: Mutex::default(),
                yield_to: Mutex::default(),
                yield_guard: Mutex::default(),
                eye,
                team: Mutex::default(),
                field: Mutex::default(),
                plug,
                card,
                updater: updater::Updater::new(),
            });
            let st = app.state::<App>();
            if let Some(b) = binds {
                st.keys.set_binds(b);
            }
            if standby_on {
                install_tray(&h);
                std::thread::spawn(standby::sync_copy_if_needed);
            }
            // 后台状态就绪后才建窗口（墓碑-10）；待命启动时不建任何网页窗口，也不起 3 秒强制显示保险
            if !start_standby {
                ensure_main(&h);
            }
            std::thread::spawn(move || watch(h, rx));
            Ok(())
        })
        .on_window_event(|win, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                if win.label() == "main" {
                    let app = win.app_handle().clone();
                    let st = app.state::<App>();
                    let _ = app.emit("closing", ());
                    if st.standby.load(SeqCst) && !st.exiting.load(SeqCst) {
                        let ver = st.main_gen.load(SeqCst);
                        std::thread::spawn(move || {
                            std::thread::sleep(Duration::from_millis(500));
                            let st = app.state::<App>();
                            // 只销毁发起关闭时的那一代工作台，不误伤半秒内重开的新窗口
                            if st.main_gen.load(SeqCst) != ver {
                                return;
                            }
                            if let Some(w) = app.get_webview_window("main") {
                                let _ = w.destroy();
                            }
                            if st.main_gen.load(SeqCst) == ver {
                                st.main.store(0, SeqCst);
                                st.poke();
                            }
                        });
                    } else {
                        st.exiting.store(true, SeqCst);
                        std::thread::spawn(move || {
                            std::thread::sleep(Duration::from_millis(500));
                            finish_exit(&app);
                        });
                    }
                }
            }
            WindowEvent::Destroyed => {
                let app = win.app_handle();
                if let Some(st) = app.try_state::<App>() {
                    match win.label() {
                        "main" => {
                            st.main.store(0, SeqCst);
                            st.card.cancel();
                            st.poke();
                        }
                        "overlay" => {
                            st.overlay.store(0, SeqCst);
                            st.poke();
                        }
                        _ => {}
                    }
                }
            }
            WindowEvent::ScaleFactorChanged { .. } if win.label() == "main" => {
                apply_window_icons(raw(win.app_handle(), "main"));
            }
            _ => {}
        })
        .build(tauri::generate_context!())
        .expect("潮轴启动失败");

    app.run(|app, event| {
        if let RunEvent::ExitRequested { api, .. } = event {
            let st = app.state::<App>();
            if !st.exiting.load(SeqCst) && st.standby.load(SeqCst) {
                api.prevent_exit();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(live: bool, found: bool, front: Front) -> Env {
        Env {
            live,
            found,
            front,
            ..Default::default()
        }
    }

    #[test]
    fn keys_are_only_taken_when_needed() {
        assert!(
            wanted_keys(&env(true, true, Front::Other)).is_empty(),
            "切到浏览器就放开"
        );
        assert!(
            wanted_keys(&env(true, true, Front::Main)).is_empty(),
            "工作台自己处理"
        );
        assert_eq!(wanted_keys(&env(true, true, Front::Game)).len(), 5);
        assert_eq!(wanted_keys(&env(true, true, Front::Overlay)).len(), 5);
        assert_eq!(wanted_keys(&env(false, true, Front::Game)), ["show"]);
        assert!(
            wanted_keys(&env(false, false, Front::Other)).is_empty(),
            "没开游戏也没开悬浮窗"
        );
        assert_eq!(
            wanted_keys(&env(true, false, Front::Other)).len(),
            5,
            "没开游戏时在桌面上试"
        );
    }

    #[test]
    fn editing_never_leaves_an_invisible_wall() {
        let (soon, late) = (Duration::from_millis(300), Duration::from_millis(1500));
        assert!(
            !must_stop_editing(Front::Game, Front::Overlay, late),
            "正在调整"
        );
        assert!(
            must_stop_editing(Front::Overlay, Front::Other, soon),
            "切走了"
        );
        assert!(
            must_stop_editing(Front::Overlay, Front::Game, soon),
            "点回游戏"
        );
        assert!(
            !must_stop_editing(Front::Game, Front::Game, late),
            "没拿到焦点但还在游戏里，再按一次快捷键能退"
        );
        assert!(
            !must_stop_editing(Front::Game, Front::Other, soon),
            "刚开始，等焦点过来"
        );
        assert!(
            must_stop_editing(Front::Other, Front::Other, late),
            "一直没拿到焦点，人在别处"
        );
        assert!(must_stop_editing(Front::Main, Front::Main, late));
    }

    #[test]
    fn bad_binds_are_dropped() {
        let b = binds_of(&json!({"show": "F11", "next": "W", "prev": "Ctrl+F9"}));
        assert_eq!(
            b.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(),
            ["show", "prev"]
        );
    }

    #[test]
    fn repairs_f12_binds_with_default_then_fallback() {
        assert!(repair_f12_binds(&json!({"show": "End", "next": "F9"})).is_none());

        let free_def = repair_f12_binds(
            &json!({"show": "F12", "next": "F9", "prev": "Ctrl+F9", "edit": "F10"}),
        )
        .unwrap();
        assert_eq!(free_def["show"], "End");

        let busy_def = repair_f12_binds(
            &json!({"show": "F12", "next": "End", "prev": "Ctrl+F9", "edit": "F10"}),
        )
        .unwrap();
        assert_eq!(busy_def["show"], "F9");

        let combo_f12 = repair_f12_binds(
            &json!({"show": "Ctrl+F12", "next": "End", "prev": "F9", "edit": "F10"}),
        )
        .unwrap();
        assert_eq!(combo_f12["show"], "F11");

        let two_f12 =
            repair_f12_binds(&json!({"show": "F12", "next": "F12", "prev": "F9", "edit": "F10"}))
                .unwrap();
        assert_eq!(two_f12["show"], "End");
        assert_eq!(two_f12["next"], "F11");

        let partial = repair_f12_binds(&json!({"show": "F12"})).unwrap();
        assert_eq!(partial["show"], "End");
    }

    #[test]
    fn fills_missing_cycle_bind_and_avoids_conflict() {
        assert!(fill_missing_binds(&json!({
            "show": "End",
            "next": "F9",
            "prev": "Ctrl+F9",
            "cycle": "Delete",
            "edit": "F10"
        }))
        .is_none());

        let legacy = fill_missing_binds(&json!({
            "show": "End",
            "next": "F9",
            "prev": "Ctrl+F9",
            "edit": "F10"
        }))
        .unwrap();
        assert_eq!(legacy["cycle"], "Delete");

        let busy = fill_missing_binds(&json!({
            "show": "Delete",
            "next": "F9",
            "prev": "Ctrl+F9",
            "edit": "F10"
        }))
        .unwrap();
        assert_eq!(busy["show"], "Delete");
        assert_eq!(busy["cycle"], "End");
    }

    #[test]
    fn heartbeat_watch_persists_after_exit_and_resets_properly() {
        let mut w = HeartbeatWatch::default();
        let t0 = Instant::now();
        let game = env(false, true, Front::Game);
        let gone = env(false, false, Front::Other);
        let mut plugged = env(false, true, Front::Game);
        plugged.plug = true;

        assert!(!w.observe(t0, &game, true));
        assert!(!w.observe(t0 + Duration::from_secs(59), &game, false));
        assert!(w.observe(t0 + Duration::from_secs(60), &game, false));
        // 退出游戏后仍保留 missing_heartbeat，方便用户点“换用 6.8.0”
        assert!(w.observe(t0 + Duration::from_secs(65), &gone, false));
        // 下次游戏启动重新开始计时
        assert!(!w.observe(t0 + Duration::from_secs(70), &game, true));
        assert!(!w.observe(t0 + Duration::from_secs(120), &game, false));
        assert!(w.observe(t0 + Duration::from_secs(130), &game, false));
        // 插件一旦接上就清掉
        assert!(!w.observe(t0 + Duration::from_secs(131), &plugged, false));
        assert!(!w.observe(t0 + Duration::from_secs(200), &gone, false));
    }

    #[test]
    fn clamp_main_window_size_fits_all_monitor_specs() {
        let cases = [
            // (名称, 工作区逻辑尺寸, 期望尺寸, 期望最小尺寸)
            (
                "1080p@125%",
                (1536.0, 816.0),
                (1380.0, 768.0),
                (1080.0, 640.0),
            ),
            (
                "1080p@150%",
                (1280.0, 672.0),
                (1232.0, 624.0),
                (1080.0, 624.0),
            ),
            (
                "16:10 1920x1200@125%",
                (1536.0, 912.0),
                (1380.0, 860.0),
                (1080.0, 640.0),
            ),
            (
                "16:10 2560x1600@150%",
                (1706.0, 1018.0),
                (1380.0, 860.0),
                (1080.0, 640.0),
            ),
            (
                "2K 2560x1440@100%",
                (2560.0, 1392.0),
                (1380.0, 860.0),
                (1080.0, 640.0),
            ),
            (
                "4K 3840x2160@150%",
                (2560.0, 1392.0),
                (1380.0, 860.0),
                (1080.0, 640.0),
            ),
            (
                "4K 3840x2160@200%",
                (1920.0, 1032.0),
                (1380.0, 860.0),
                (1080.0, 640.0),
            ),
            (
                "21:9 3440x1440@100%",
                (3440.0, 1392.0),
                (1380.0, 860.0),
                (1080.0, 640.0),
            ),
            (
                "32:9 5120x1440@100%",
                (5120.0, 1392.0),
                (1380.0, 860.0),
                (1080.0, 640.0),
            ),
        ];
        for (name, work, want_size, want_min) in cases {
            let (size, min) = clamp_main_window_size(MAIN_TARGET_SIZE, MAIN_MIN_SIZE, work);
            assert_eq!(size, want_size, "{name} 尺寸不符");
            assert_eq!(min, want_min, "{name} 最小尺寸不符");
            assert!(
                size.0 <= work.0 - MAIN_WORK_MARGIN * 2.0 + 0.01,
                "{name} 宽越界"
            );
            assert!(
                size.1 <= work.1 - MAIN_WORK_MARGIN * 2.0 + 0.01,
                "{name} 高越界"
            );
            assert!(size.0 >= min.0 && size.1 >= min.1, "{name} 小于最小尺寸");
        }
    }
}
