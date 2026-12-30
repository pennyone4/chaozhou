//! 后台待命（ADR-016）：开机计划任务、受保护副本同步、单实例让位、进游戏自动出现状态机、托盘状态。
//! 设了 CZ_DATA 时全部落在那个测试目录里，绝不碰系统计划任务和 Program Files。

use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows::{
    core::{w, Interface, BSTR},
    Win32::{
        Foundation::{CloseHandle, HANDLE, RPC_E_CHANGED_MODE, VARIANT_FALSE, VARIANT_TRUE},
        System::{
            Com::{
                CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
                COINIT_MULTITHREADED,
            },
            TaskScheduler::{
                IExecAction, ILogonTrigger, ITaskService, TaskScheduler, TASK_ACTION_EXEC,
                TASK_CREATE_OR_UPDATE, TASK_INSTANCES_IGNORE_NEW, TASK_LOGON_INTERACTIVE_TOKEN,
                TASK_RUNLEVEL_HIGHEST, TASK_TRIGGER_LOGON,
            },
            Threading::{CreateMutexW, WaitForSingleObject},
            Variant::VARIANT,
        },
    },
};

pub const TASK_NAME: &str = "ChaoZhouStandby";
pub const STANDBY_ARG: &str = "--standby";
pub const WAIT_YIELD_ARG: &str = "--wait-yield";
const YIELD_MUTEX: windows::core::PCWSTR = w!("Local\\ChaoZhouYield");
const COPY_RETRY_INTERVAL: Duration = Duration::from_millis(500);
const COPY_RETRY_LIMIT: Duration = Duration::from_secs(5);

/// 计划任务的全部冻结字段（测试与真实 COM 登记共用同一份）
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskSpec {
    pub name: String,
    pub exe: PathBuf,
    pub args: String,
    pub trigger_logon_current_user: bool,
    pub highest_privileges: bool,
    pub ignore_new_instance: bool,
    pub disallow_start_if_on_batteries: bool,
    pub stop_if_going_on_batteries: bool,
    pub execution_time_limit: String,
    pub priority: i32,
}

impl TaskSpec {
    pub fn for_exe(exe: PathBuf) -> Self {
        TaskSpec {
            name: TASK_NAME.to_string(),
            exe,
            args: STANDBY_ARG.to_string(),
            trigger_logon_current_user: true,
            highest_privileges: true,
            ignore_new_instance: true,
            disallow_start_if_on_batteries: false,
            stop_if_going_on_batteries: false,
            execution_time_limit: "PT0S".to_string(),
            priority: 5,
        }
    }
}

/// 测试模式（设了 CZ_DATA）落盘到测试目录，不碰真实系统
fn sandbox_dir() -> Option<PathBuf> {
    std::env::var_os("CZ_DATA").map(|d| PathBuf::from(d).join("standby"))
}

/// 副本目标路径：平时是 %ProgramFiles%\潮轴\潮轴.exe；测的时候放 CZ_DATA\standby\潮轴.exe
pub fn copy_path() -> PathBuf {
    if let Some(dir) = sandbox_dir() {
        return dir.join("潮轴.exe");
    }
    let base = std::env::var_os("ProgramFiles")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
    base.join("潮轴").join("潮轴.exe")
}

/// 两个路径是否指着同一个文件（大小写不敏感，规整化）
pub fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        fs::canonicalize(p)
            .unwrap_or_else(|_| p.to_path_buf())
            .to_string_lossy()
            .to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

/// 两个文件内容是否逐字节完全一致
pub fn same_file(a: &Path, b: &Path) -> std::io::Result<bool> {
    if same_path(a, b) {
        return Ok(true);
    }
    let (ma, mb) = (fs::metadata(a)?, fs::metadata(b)?);
    if ma.len() != mb.len() {
        return Ok(false);
    }
    let (mut fa, mut fb) = (File::open(a)?, File::open(b)?);
    let (mut ba, mut bb) = ([0u8; 65536], [0u8; 65536]);
    loop {
        let na = fa.read(&mut ba)?;
        let nb = fb.read(&mut bb)?;
        if na != nb || ba[..na] != bb[..nb] {
            return Ok(false);
        }
        if na == 0 {
            return Ok(true);
        }
    }
}

/// 把当前程序复制到目标副本。被占用时每半秒重试，最多 5 秒
pub fn copy_with_retry(src: &Path, dst: &Path) -> Result<(), String> {
    if same_path(src, dst) {
        return Ok(());
    }
    if dst.exists() && same_file(src, dst).unwrap_or(false) {
        return Ok(());
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| friendly_io_err("无法创建程序副本目录", &e))?;
    }
    let start = Instant::now();
    loop {
        match fs::copy(src, dst) {
            Ok(_) => return Ok(()),
            Err(e) => {
                let busy = e.raw_os_error() == Some(32)
                    || e.kind() == std::io::ErrorKind::PermissionDenied;
                if busy && start.elapsed() < COPY_RETRY_LIMIT {
                    std::thread::sleep(COPY_RETRY_INTERVAL);
                    continue;
                }
                return Err(friendly_io_err("同步程序副本失败", &e));
            }
        }
    }
}

fn friendly_io_err(prefix: &str, e: &std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        "无权写入 Program Files，请以管理员身份运行潮轴。".to_string()
    } else {
        format!("{prefix}（{e}）")
    }
}

fn current_user_id() -> Option<String> {
    let user = std::env::var("USERNAME").ok()?;
    if user.is_empty() {
        return None;
    }
    match std::env::var("USERDOMAIN") {
        Ok(dom) if !dom.is_empty() => Some(format!("{dom}\\{user}")),
        _ => Some(user),
    }
}

/// 用系统 COM 接口登记计划任务（绝不调命令行）
fn register_com(spec: &TaskSpec) -> Result<(), String> {
    unsafe {
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        let need_uninit = hr.is_ok();
        if hr.is_err() && hr != RPC_E_CHANGED_MODE {
            return Err(format!("初始化系统接口失败（{hr:?}）"));
        }
        let res = (|| -> windows::core::Result<()> {
            let service: ITaskService =
                CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
            service.Connect(
                &VARIANT::default(),
                &VARIANT::default(),
                &VARIANT::default(),
                &VARIANT::default(),
            )?;
            let folder = service.GetFolder(&BSTR::from("\\"))?;
            let def = service.NewTask(0)?;

            let principal = def.Principal()?;
            principal.SetLogonType(TASK_LOGON_INTERACTIVE_TOKEN)?;
            if spec.highest_privileges {
                principal.SetRunLevel(TASK_RUNLEVEL_HIGHEST)?;
            }

            let settings = def.Settings()?;
            settings.SetEnabled(VARIANT_TRUE)?;
            settings.SetDisallowStartIfOnBatteries(if spec.disallow_start_if_on_batteries {
                VARIANT_TRUE
            } else {
                VARIANT_FALSE
            })?;
            settings.SetStopIfGoingOnBatteries(if spec.stop_if_going_on_batteries {
                VARIANT_TRUE
            } else {
                VARIANT_FALSE
            })?;
            settings.SetExecutionTimeLimit(&BSTR::from(&spec.execution_time_limit))?;
            settings.SetPriority(spec.priority)?;
            if spec.ignore_new_instance {
                settings.SetMultipleInstances(TASK_INSTANCES_IGNORE_NEW)?;
            }

            let triggers = def.Triggers()?;
            let trigger: ILogonTrigger = triggers.Create(TASK_TRIGGER_LOGON)?.cast()?;
            trigger.SetEnabled(VARIANT_TRUE)?;
            if spec.trigger_logon_current_user {
                if let Some(uid) = current_user_id() {
                    trigger.SetUserId(&BSTR::from(uid))?;
                }
            }

            let actions = def.Actions()?;
            let action: IExecAction = actions.Create(TASK_ACTION_EXEC)?.cast()?;
            action.SetPath(&BSTR::from(spec.exe.to_string_lossy().as_ref()))?;
            action.SetArguments(&BSTR::from(&spec.args))?;

            folder.RegisterTaskDefinition(
                &BSTR::from(&spec.name),
                &def,
                TASK_CREATE_OR_UPDATE.0,
                &VARIANT::default(),
                &VARIANT::default(),
                TASK_LOGON_INTERACTIVE_TOKEN,
                &VARIANT::default(),
            )?;
            Ok(())
        })();
        if need_uninit {
            CoUninitialize();
        }
        res.map_err(|e| format!("系统拒绝注册开机自启任务（{}）", e.message()))
    }
}

fn unregister_com(name: &str) -> Result<(), String> {
    unsafe {
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        let need_uninit = hr.is_ok();
        if hr.is_err() && hr != RPC_E_CHANGED_MODE {
            return Err(format!("初始化系统接口失败（{hr:?}）"));
        }
        let res = (|| -> windows::core::Result<()> {
            let service: ITaskService =
                CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
            service.Connect(
                &VARIANT::default(),
                &VARIANT::default(),
                &VARIANT::default(),
                &VARIANT::default(),
            )?;
            let folder = service.GetFolder(&BSTR::from("\\"))?;
            match folder.DeleteTask(&BSTR::from(name), 0) {
                Ok(()) => Ok(()),
                // ERROR_FILE_NOT_FOUND (0x80070002): 任务本来就不存在，算删成功
                Err(e) if e.code().0 == -2147024894 => Ok(()),
                Err(e) => Err(e),
            }
        })();
        if need_uninit {
            CoUninitialize();
        }
        res.map_err(|e| format!("无法移除开机自启任务（{}）", e.message()))
    }
}

/// 打开后台待命：先复制副本，再登记开机任务
pub fn enable() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("找不到当前程序（{e}）"))?;
    let dst = copy_path();
    copy_with_retry(&exe, &dst)?;
    let spec = TaskSpec::for_exe(dst);
    if let Some(dir) = sandbox_dir() {
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let text = serde_json::to_string_pretty(&spec).map_err(|e| e.to_string())?;
        fs::write(dir.join("task.json"), text).map_err(|e| e.to_string())?;
        return Ok(());
    }
    register_com(&spec)
}

/// 关掉后台待命：删掉开机任务与副本（正从副本运行就先留着副本，不报错）
pub fn disable() -> Result<(), String> {
    let dst = copy_path();
    if let Some(dir) = sandbox_dir() {
        let _ = fs::remove_file(dir.join("task.json"));
    } else {
        unregister_com(TASK_NAME)?;
    }
    if let Ok(cur) = std::env::current_exe() {
        if !same_path(&cur, &dst) {
            let _ = fs::remove_file(&dst);
            if let Some(parent) = dst.parent() {
                let _ = fs::remove_dir(parent);
            }
        }
    }
    Ok(())
}

/// 开关开着、手动启动的新 exe 与副本内容不同时，自动更新副本
pub fn sync_copy_if_needed() {
    let Ok(cur) = std::env::current_exe() else {
        return;
    };
    let dst = copy_path();
    if same_path(&cur, &dst) {
        return;
    }
    if !dst.exists() || !same_file(&cur, &dst).unwrap_or(false) {
        let _ = copy_with_retry(&cur, &dst);
    }
}

/* ---------- 单实例让位（第 3 节） ---------- */

/// 存档里记桌面程序位置的键（B-050）
pub const HOME_KEY: &str = "home_exe";

/// 更新该换哪一份：从后台副本里更新时换桌面那份，它重开后会自己同步副本；
/// 没记过、文件不在了或不是潮轴，就照旧换正在跑的这份
pub fn update_target(
    current: &Path,
    copy: &Path,
    home: Option<&Path>,
    is_app: impl Fn(&Path) -> bool,
) -> PathBuf {
    match home {
        Some(h) if same_path(current, copy) && !same_path(h, copy) && h.is_file() && is_app(h) => {
            h.to_path_buf()
        }
        _ => current.to_path_buf(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstanceAction {
    /// 找不到或读不了双击的那个文件：直接打开工作台
    OpenMain,
    /// 内容一样：直接打开工作台，双击的就是桌面程序
    OpenSame(PathBuf),
    /// 双击的比正在跑的旧：打开正在跑的新版，不让位（B-050）
    OpenNewer(PathBuf),
    /// 内容不一样：旧的让位，启动新的那份并退出
    YieldTo {
        exe: PathBuf,
        args: Vec<String>,
        cwd: PathBuf,
    },
}

/// 判定第二个实例来了该打开工作台还是旧的让位
pub fn decide_second_instance(
    current_exe: &Path,
    args: &[String],
    cwd: &str,
    is_older: impl Fn(&Path) -> bool,
) -> InstanceAction {
    let Some(first) = args.first().filter(|s| !s.is_empty()) else {
        return InstanceAction::OpenMain;
    };
    let raw = PathBuf::from(first);
    let cwd_path = PathBuf::from(cwd);
    let candidate = if raw.is_absolute() {
        raw
    } else {
        cwd_path.join(raw)
    };
    if !candidate.exists() {
        return InstanceAction::OpenMain;
    }
    match same_file(current_exe, &candidate) {
        Ok(true) => InstanceAction::OpenSame(candidate),
        Ok(false) if is_older(&candidate) => InstanceAction::OpenNewer(candidate),
        Ok(false) => {
            let forward: Vec<String> = args
                .iter()
                .skip(1)
                .filter(|a| a.as_str() != WAIT_YIELD_ARG)
                .cloned()
                .collect();
            InstanceAction::YieldTo {
                exe: candidate,
                args: forward,
                cwd: cwd_path,
            }
        }
        Err(_) => InstanceAction::OpenMain,
    }
}

/// 旧进程让位前持有交接互斥量，一直拿到进程退出由内核释放，保证新进程不撞单实例锁
pub fn hold_yield_lock() -> Option<usize> {
    unsafe {
        CreateMutexW(None, true, YIELD_MUTEX)
            .ok()
            .map(|h| h.0 as usize)
    }
}

/// 新进程带 --wait-yield 启动时，等旧进程彻底退出再进入单实例插件
pub fn wait_if_yielding() {
    if !std::env::args().any(|a| a == WAIT_YIELD_ARG) {
        return;
    }
    unsafe {
        if let Ok(h) = CreateMutexW(None, false, YIELD_MUTEX) {
            let _ = WaitForSingleObject(h, 5000);
            let _ = CloseHandle(h);
        }
    }
    // 稍微等系统清理完旧进程的单实例窗口
    std::thread::sleep(Duration::from_millis(120));
}

pub fn release_yield_handle(raw: Option<usize>) {
    if let Some(v) = raw {
        unsafe {
            let _ = CloseHandle(HANDLE(v as *mut core::ffi::c_void));
        }
    }
}

/* ---------- 进鸣潮自动出现状态机（第 5 节） ---------- */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AutoReveal {
    /// 这次游戏会话里是否允许自动打开（用户手动关掉后置 false，直到鸣潮重开）
    armed: bool,
    /// 自动打开了，但还没认到队伍、先不露面
    waiting: bool,
}

impl Default for AutoReveal {
    fn default() -> Self {
        AutoReveal {
            armed: true,
            waiting: false,
        }
    }
}

impl AutoReveal {
    pub fn waiting(&self) -> bool {
        self.waiting
    }

    /// 鸣潮窗口从无到有：返回是否应自动打开悬浮窗（true = 设为 live）
    pub fn on_game_appear(&mut self, standby: bool, auto_team: bool, live: bool) -> bool {
        if !standby || !self.armed || live {
            return false;
        }
        self.waiting = auto_team;
        true
    }

    /// 鸣潮窗口关了：悬浮窗跟着关，回到待命，下次重开恢复自动打开
    pub fn on_game_gone(&mut self) {
        self.armed = true;
        self.waiting = false;
    }

    /// 第一次认到队伍：立刻露面
    pub fn on_team_seen(&mut self) -> bool {
        if self.waiting {
            self.waiting = false;
            true
        } else {
            false
        }
    }

    /// 自动认队开关被关掉：若正在等认队，直接露面
    pub fn on_auto_team_changed(&mut self, auto_team: bool) -> bool {
        if !auto_team && self.waiting {
            self.waiting = false;
            true
        } else {
            false
        }
    }

    /// 按显示键或托盘“显示提词条”：返回新的 live 状态。还没露面时按显示键是立刻露面，不是关掉
    pub fn on_toggle_show(&mut self, live: bool, found: bool) -> bool {
        if live && self.waiting {
            self.waiting = false;
            return true;
        }
        if live {
            self.waiting = false;
            if found {
                self.armed = false;
            }
            false
        } else {
            self.waiting = false;
            true
        }
    }

    /// 工作台手动开关悬浮窗
    pub fn on_manual_live(&mut self, on: bool, found: bool) {
        self.waiting = false;
        if !on && found {
            self.armed = false;
        }
    }
}

/* ---------- 托盘菜单与提示（第 6 节） ---------- */

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayView {
    pub tooltip: &'static str,
    pub toggle_text: String,
    pub toggle_checked: bool,
    pub toggle_enabled: bool,
}

pub fn tray_view(found: bool, live: bool, waiting: bool, show_key: &str) -> TrayView {
    let showing = found && live && !waiting;
    let tooltip = if !found {
        "潮轴 · 等待鸣潮启动"
    } else if showing {
        "潮轴 · 提词运行中"
    } else {
        "潮轴 · 提词已隐藏"
    };
    let toggle_text = if show_key.is_empty() {
        "显示提词条".to_string()
    } else {
        format!("显示提词条\t{show_key}")
    };
    TrayView {
        tooltip,
        toggle_text,
        toggle_checked: showing,
        toggle_enabled: found,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 第 2 节第 2、3 条逐项检查
    #[test]
    fn task_spec_sets_every_required_flag_and_overrides_bad_defaults() {
        let exe = PathBuf::from(r"C:\Program Files\潮轴\潮轴.exe");
        let spec = TaskSpec::for_exe(exe.clone());
        assert_eq!(spec.exe, exe);
        assert_eq!(spec.args, "--standby");
        assert!(spec.trigger_logon_current_user, "当前用户登录触发");
        assert!(spec.highest_privileges, "最高权限");
        assert!(spec.ignore_new_instance, "已在运行不重复启动");
        // 四个必须改掉的系统默认值
        assert!(!spec.disallow_start_if_on_batteries, "用电池也要启动");
        assert!(!spec.stop_if_going_on_batteries, "拔电不停");
        assert_eq!(spec.execution_time_limit, "PT0S", "不限 72 小时");
        assert_eq!(spec.priority, 5, "正常优先级，不低于正常");
    }

    /// 第 3 节两种情况：内容一样开工作台；内容不一样（含相对路径拼 cwd）旧的让位
    #[test]
    fn second_instance_opens_main_when_same_and_yields_when_different() {
        let dir = std::env::temp_dir().join(format!("cz-standby-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let a = dir.join("old.exe");
        let b = dir.join("same.exe");
        let c = dir.join("new.exe");
        fs::write(&a, b"binary-content-v1").unwrap();
        fs::write(&b, b"binary-content-v1").unwrap();
        fs::write(&c, b"binary-content-v1!").unwrap();

        let cwd = dir.to_string_lossy().into_owned();
        // 内容一样 -> 打开工作台
        assert_eq!(
            decide_second_instance(&a, &["same.exe".into()], &cwd, |_| true),
            InstanceAction::OpenSame(b.clone())
        );
        // 文件不在 -> 只打开工作台
        assert_eq!(
            decide_second_instance(&a, &["gone.exe".into()], &cwd, |_| true),
            InstanceAction::OpenMain
        );
        // 双击的更旧 -> 不让位（B-050）
        assert_eq!(
            decide_second_instance(&a, &["new.exe".into()], &cwd, |p| p == c),
            InstanceAction::OpenNewer(c.clone())
        );
        // 内容不一样 + 相对路径 -> 拼上 cwd 后让位
        assert_eq!(
            decide_second_instance(
                &a,
                &["new.exe".into(), "--standby".into(), WAIT_YIELD_ARG.into()],
                &cwd,
                |_| false
            ),
            InstanceAction::YieldTo {
                exe: c.clone(),
                args: vec!["--standby".into()],
                cwd: dir.clone(),
            }
        );

        let _ = fs::remove_dir_all(&dir);
    }

    /// B-050：副本里更新要换桌面那份；其余情况换正在跑的这份
    #[test]
    fn update_from_the_copy_replaces_the_desktop_exe() {
        let dir = std::env::temp_dir().join(format!("cz-target-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let [copy, home, gone] = ["copy.exe", "home.exe", "gone.exe"].map(|n| dir.join(n));
        fs::write(&copy, b"MZ").unwrap();
        fs::write(&home, b"MZ").unwrap();
        let pick =
            |cur: &Path, h: Option<&Path>, ours: bool| update_target(cur, &copy, h, |_| ours);
        assert_eq!(pick(&copy, Some(&home), true), home);
        assert_eq!(pick(&copy, None, true), copy, "没记过");
        assert_eq!(pick(&copy, Some(&gone), true), copy, "文件不在了");
        assert_eq!(pick(&copy, Some(&home), false), copy, "已经不是潮轴");
        assert_eq!(pick(&copy, Some(&copy), true), copy);
        let other = dir.join("other.exe");
        assert_eq!(pick(&other, Some(&home), true), other, "不是副本就换自己");
        let _ = fs::remove_dir_all(&dir);
    }

    /// 第 5 节每句一例：自动打开先不露面认到队才露、自动认队关着直接露、未露面按显示键立刻露、手动关掉不再自动开直到重开、游戏关了回待命
    #[test]
    fn auto_reveal_covers_every_rule() {
        // 1. 开关开着、鸣潮从无到有、自动认队开着：自动打开但先不露面，认到队才露
        let mut r = AutoReveal::default();
        assert!(r.on_game_appear(true, true, false));
        assert!(r.waiting(), "认到队伍前先不露面");
        assert!(r.on_team_seen(), "第一次认到队伍立刻露面");
        assert!(!r.waiting());
        assert!(!r.on_team_seen(), "露面后再收队伍不重复触发");

        // 1b. 自动认队关着：直接露面
        let mut r = AutoReveal::default();
        assert!(r.on_game_appear(true, false, false));
        assert!(!r.waiting(), "自动认队关着直接露面");

        // 1c. 后台待命关着：不自动打开
        let mut r = AutoReveal::default();
        assert!(!r.on_game_appear(false, true, false));

        // 2. 还没露面时按显示键：立刻露面，不是关掉
        let mut r = AutoReveal::default();
        assert!(r.on_game_appear(true, true, false));
        assert!(r.waiting());
        assert!(
            r.on_toggle_show(true, true),
            "未露面按显示键应保持 live=true"
        );
        assert!(!r.waiting(), "立刻露面");

        // 3. 这次游戏里用户手动关掉过，不再自动打开，直到鸣潮重开
        assert!(!r.on_toggle_show(true, true), "露面后按显示键关掉");
        assert!(!r.on_game_appear(true, true, false), "手动关过不再自动开");

        // 4. 鸣潮关了再重开：恢复自动打开
        r.on_game_gone();
        assert!(
            r.on_game_appear(true, true, false),
            "鸣潮重开后恢复自动打开"
        );
        assert!(r.waiting());

        // 自动认队半路关掉：正在等认队时直接露面
        assert!(r.on_auto_team_changed(false));
        assert!(!r.waiting());
    }

    /// 第 6 节：托盘菜单与提示的每种状态
    #[test]
    fn tray_view_covers_every_state() {
        let idle = tray_view(false, false, false, "F11");
        assert_eq!(idle.tooltip, "潮轴 · 等待鸣潮启动");
        assert_eq!(idle.toggle_text, "显示提词条\tF11");
        assert!(!idle.toggle_checked);
        assert!(!idle.toggle_enabled, "没开鸣潮时变灰");

        let waiting = tray_view(true, true, true, "End");
        assert_eq!(waiting.tooltip, "潮轴 · 提词已隐藏");
        assert_eq!(waiting.toggle_text, "显示提词条\tEnd");
        assert!(!waiting.toggle_checked);
        assert!(waiting.toggle_enabled);

        let hidden = tray_view(true, false, false, "End");
        assert_eq!(hidden.tooltip, "潮轴 · 提词已隐藏");
        assert!(!hidden.toggle_checked);
        assert!(hidden.toggle_enabled);

        let shown = tray_view(true, true, false, "End");
        assert_eq!(shown.tooltip, "潮轴 · 提词运行中");
        assert!(shown.toggle_checked);
        assert!(shown.toggle_enabled);
    }
}
