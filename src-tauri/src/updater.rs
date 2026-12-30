//! 在线更新后台引擎（ADR-023）：国内 Gitee / 国际 GitHub 双路线、WinHTTP 流式下载、
//! 进度回调、原子取消、SHA-256 强校验、插件在线更新与工作台原子自更新脚本。
//! 零重型 HTTP 依赖，零违禁 API，单元测试全部通过本地 127.0.0.1 模拟服完成。

use crate::{install, standby};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    fs::{self, File},
    io::Write,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
        Arc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::GetLastError,
        Networking::WinHttp::{
            WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
            WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
            WinHttpSetOption, WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_ACCESS_TYPE_NO_PROXY,
            WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2,
            WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3, WINHTTP_OPEN_REQUEST_FLAGS,
            WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_OPTION_SECURE_PROTOCOLS,
            WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION,
            WINHTTP_QUERY_STATUS_CODE,
        },
    },
};

pub const DEFAULT_MANIFEST_GITEE: &str =
    "https://gitee.com/pennyone/chaozhou/releases/download/latest/manifest.json";
pub const DEFAULT_MANIFEST_GITHUB: &str =
    "https://github.com/pennyone4/chaozhou/releases/latest/download/manifest.json";

pub const ENV_MANIFEST_GITEE: &str = "CZ_UPDATE_MANIFEST_GITEE";
pub const ENV_MANIFEST_GITHUB: &str = "CZ_UPDATE_MANIFEST_GITHUB";

const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
const MAX_APP_BYTES: u64 = 128 * 1024 * 1024;
const CHUNK_SIZE: usize = 64 * 1024;
const MAX_REDIRECTS: usize = 8;

const RESOLVE_TIMEOUT_MS: i32 = 8_000;
const CONNECT_TIMEOUT_MS: i32 = 8_000;
const SEND_TIMEOUT_MS: i32 = 15_000;
const RECEIVE_TIMEOUT_MS: i32 = 25_000;

const PROGRESS_MIN_INTERVAL: Duration = Duration::from_millis(80);
const STANDBY_SYNC_RETRY_INTERVAL: Duration = Duration::from_millis(500);
const STANDBY_SYNC_RETRY_LIMIT: Duration = Duration::from_secs(5);
pub const OLD_BACKUP_RETRY_LIMIT: Duration = Duration::from_secs(5);

const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const USER_AGENT: &str = concat!("ChaoZhou/", env!("CARGO_PKG_VERSION"));

const UPDATE_SCRIPT_BODY: &str = concat!(
    "@echo off\r\n",
    "setlocal EnableExtensions\r\n",
    "set \"PID=%~1\"\r\n",
    "set \"STAGED=%~2\"\r\n",
    "set \"TARGET=%~3\"\r\n",
    "set \"MODE=%~4\"\r\n",
    "if \"%PID%\"==\"\" exit /b 2\r\n",
    "if \"%STAGED%\"==\"\" exit /b 2\r\n",
    "if \"%TARGET%\"==\"\" exit /b 2\r\n",
    "set \"OLD=%TARGET%.old\"\r\n",
    "set /a TRIES=0\r\n",
    ":wait_pid\r\n",
    "set \"ALIVE=0\"\r\n",
    "for /f \"tokens=2 delims=,\" %%A in ('tasklist /FI \"PID eq %PID%\" /FO CSV /NH 2^>nul') do (\r\n",
    "  if \"%%~A\"==\"%PID%\" set \"ALIVE=1\"\r\n",
    ")\r\n",
    "if \"%ALIVE%\"==\"0\" goto pid_gone\r\n",
    "set /a TRIES+=1\r\n",
    "if %TRIES% GEQ 30 goto pid_gone\r\n",
    "ping -n 2 127.0.0.1 >nul\r\n",
    "goto wait_pid\r\n",
    ":pid_gone\r\n",
    "if not exist \"%STAGED%\" exit /b 3\r\n",
    "if exist \"%OLD%\" del /f /q \"%OLD%\" >nul 2>nul\r\n",
    "set /a MTRIES=0\r\n",
    ":move_old\r\n",
    "if not exist \"%TARGET%\" goto move_new\r\n",
    "move /y \"%TARGET%\" \"%OLD%\" >nul 2>nul\r\n",
    "if not errorlevel 1 goto move_new\r\n",
    "set /a MTRIES+=1\r\n",
    "if %MTRIES% GEQ 10 exit /b 4\r\n",
    "ping -n 2 127.0.0.1 >nul\r\n",
    "goto move_old\r\n",
    ":move_new\r\n",
    "move /y \"%STAGED%\" \"%TARGET%\" >nul 2>nul\r\n",
    "if not errorlevel 1 goto done_ok\r\n",
    "if exist \"%OLD%\" move /y \"%OLD%\" \"%TARGET%\" >nul 2>nul\r\n",
    "exit /b 5\r\n",
    ":done_ok\r\n",
    "if /i not \"%MODE%\"==\"dryrun\" start \"\" \"%TARGET%\"\r\n",
    "exit /b 0\r\n",
);

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Route {
    #[default]
    Gitee,
    GitHub,
}

impl Route {
    pub fn as_str(self) -> &'static str {
        match self {
            Route::Gitee => "gitee",
            Route::GitHub => "github",
        }
    }

    pub fn parse_lossy(raw: Option<&str>) -> Self {
        match raw.map(str::trim) {
            Some(s) if s.eq_ignore_ascii_case("github") => Route::GitHub,
            _ => Route::Gitee,
        }
    }

    pub fn parse_strict(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("gitee") {
            Ok(Route::Gitee)
        } else if trimmed.eq_ignore_ascii_case("github") {
            Ok(Route::GitHub)
        } else {
            Err("未知更新线路，仅支持国内 Gitee 或国际 GitHub".into())
        }
    }

    pub fn manifest_url(self) -> String {
        let env_val = match self {
            Route::Gitee => std::env::var(ENV_MANIFEST_GITEE).ok(),
            Route::GitHub => std::env::var(ENV_MANIFEST_GITHUB).ok(),
        };
        self.manifest_url_with_override(env_val.as_deref())
    }

    pub fn manifest_url_with_override(self, override_url: Option<&str>) -> String {
        if let Some(u) = override_url.map(str::trim).filter(|s| !s.is_empty()) {
            return u.to_string();
        }
        match self {
            Route::Gitee => DEFAULT_MANIFEST_GITEE.to_string(),
            Route::GitHub => DEFAULT_MANIFEST_GITHUB.to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub schema: u32,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub app: Option<ManifestApp>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestApp {
    pub version: String,
    pub sha256: String,
    pub size: u64,
    pub url: String,
    #[serde(default)]
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetUpdate {
    pub version: String,
    pub sha256: String,
    pub size: u64,
    pub url: String,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateCheckResult {
    pub route: Route,
    pub checked_at: u64,
    pub current_app_version: String,
    pub app_update: Option<AssetUpdate>,
    pub manifest_published_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressEvent {
    pub target: String,
    pub downloaded: u64,
    pub total: u64,
    pub percent: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppUpdateOutcome {
    pub version: String,
    pub staged_path: PathBuf,
    pub script_path: PathBuf,
    pub target_path: PathBuf,
    pub standby_synced: bool,
    pub restart_triggered: bool,
    pub message: String,
}

/// 并发互斥与原子取消句柄，供主程序与异步任务共享。
#[derive(Clone, Default)]
pub struct Updater {
    busy: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
}

struct BusyGuard {
    busy: Arc<AtomicBool>,
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.busy.store(false, SeqCst);
    }
}

impl Updater {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.cancel.store(true, SeqCst);
    }

    fn begin_download(&self) -> Result<(BusyGuard, Arc<AtomicBool>), String> {
        if self
            .busy
            .compare_exchange(false, true, SeqCst, SeqCst)
            .is_err()
        {
            return Err("已有更新任务正在进行，请稍候或先取消".into());
        }
        self.cancel.store(false, SeqCst);
        Ok((
            BusyGuard {
                busy: self.busy.clone(),
            },
            self.cancel.clone(),
        ))
    }

    pub fn download_and_stage_app<F>(
        &self,
        route: Route,
        data_dir: &Path,
        current_exe: &Path,
        standby_enabled: bool,
        launch_and_restart: bool,
        on_progress: F,
    ) -> Result<AppUpdateOutcome, String>
    where
        F: FnMut(ProgressEvent),
    {
        let manifest_url = route.manifest_url();
        self.download_and_stage_app_from_url(
            &manifest_url,
            data_dir,
            current_exe,
            standby_enabled,
            true,
            launch_and_restart,
            on_progress,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn download_and_stage_app_from_url<F>(
        &self,
        manifest_url: &str,
        data_dir: &Path,
        current_exe: &Path,
        standby_enabled: bool,
        require_manifest: bool,
        launch_and_restart: bool,
        mut on_progress: F,
    ) -> Result<AppUpdateOutcome, String>
    where
        F: FnMut(ProgressEvent),
    {
        let (_guard, cancel) = self.begin_download()?;
        let manifest = fetch_manifest(manifest_url, &cancel)?;
        let app = manifest
            .app
            .ok_or_else(|| "当前更新清单中未包含工作台更新".to_string())?;
        let clean_ver = normalize_version(&app.version)?;

        let updates_dir = data_dir.join("updates");
        fs::create_dir_all(&updates_dir).map_err(|e| install::friendly_write_err(&e))?;
        let part_path = updates_dir.join(format!("chaozhou-{clean_ver}.exe.part"));
        let staged_path = updates_dir.join(format!("chaozhou-{clean_ver}.exe"));
        let mut part_guard = TempFileGuard(Some(part_path.clone()));

        download_to_file_verified(
            &app.url,
            &part_path,
            app.size,
            &app.sha256,
            MAX_APP_BYTES,
            &cancel,
            "app",
            &mut on_progress,
        )?;
        let bytes = fs::read(&part_path).map_err(|e| install::friendly_read_err(&e))?;
        verify_exe_bytes(&bytes, require_manifest)?;
        fs::rename(&part_path, &staged_path).map_err(|e| install::friendly_write_err(&e))?;
        part_guard.0 = None;

        let standby_synced = if standby_enabled {
            sync_standby_copy_atomic(current_exe, &bytes)
        } else {
            false
        };
        let script_path = write_update_script(&updates_dir)?;
        let restart_triggered = if launch_and_restart {
            spawn_update_script(&script_path, std::process::id(), &staged_path, current_exe)?;
            true
        } else {
            false
        };
        let message = if restart_triggered {
            format!("新版 v{clean_ver} 已就绪，正在退出并完成替换")
        } else {
            format!("新版 v{clean_ver} 已下载并校验完成，替换脚本已就绪")
        };

        Ok(AppUpdateOutcome {
            version: clean_ver,
            staged_path,
            script_path,
            target_path: current_exe.to_path_buf(),
            standby_synced,
            restart_triggered,
            message,
        })
    }
}

struct TempFileGuard(Option<PathBuf>);

impl TempFileGuard {
    fn remove_now(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = fs::remove_file(p);
        }
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        self.remove_now();
    }
}

struct WinHttpHandle(*mut core::ffi::c_void);

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ParsedUrl {
    is_https: bool,
    host: String,
    port: u16,
    path_and_query: String,
}

impl ParsedUrl {
    fn is_loopback(&self) -> bool {
        self.host == "127.0.0.1" || self.host.eq_ignore_ascii_case("localhost")
    }
}

fn parse_url(raw: &str) -> Result<ParsedUrl, String> {
    let s = raw.trim();
    if s.is_empty() || s.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("下载地址格式异常".into());
    }
    let s = s.split('#').next().unwrap_or(s);
    let (is_https, rest, default_port) = if let Some(r) = s.strip_prefix("https://") {
        (true, r, 443u16)
    } else if let Some(r) = s.strip_prefix("http://") {
        (false, r, 80u16)
    } else {
        return Err("下载地址协议不受支持".into());
    };
    let (authority, path_and_query) = match rest.find(['/', '?']) {
        Some(idx) => {
            let tail = &rest[idx..];
            let pq = if tail.starts_with('?') {
                format!("/{tail}")
            } else {
                tail.to_string()
            };
            (&rest[..idx], pq)
        }
        None => (rest, "/".to_string()),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err("下载地址格式异常".into());
    }
    let (host, port) = if let Some((h, p)) = authority.rsplit_once(':') {
        if h.is_empty() || p.is_empty() {
            return Err("下载地址格式异常".into());
        }
        let port = p
            .parse::<u16>()
            .map_err(|_| "下载地址端口无效".to_string())?;
        (h.to_string(), port)
    } else {
        (authority.to_string(), default_port)
    };
    if host.is_empty() {
        return Err("下载地址缺少主机名".into());
    }
    Ok(ParsedUrl {
        is_https,
        host,
        port,
        path_and_query,
    })
}

/// 仅允许 https:// 或本机回环 http://127.0.0.1 / http://localhost
pub fn is_allowed_url(raw: &str) -> bool {
    let Ok(parsed) = parse_url(raw) else {
        return false;
    };
    parsed.is_https || parsed.is_loopback()
}

fn resolve_redirect_url(base: &ParsedUrl, location: &str) -> Result<String, String> {
    let loc = location.trim();
    if loc.starts_with("https://") || loc.starts_with("http://") {
        return Ok(loc.to_string());
    }
    let scheme = if base.is_https { "https" } else { "http" };
    let default_port = if base.is_https { 443 } else { 80 };
    let origin = if base.port == default_port {
        format!("{scheme}://{}", base.host)
    } else {
        format!("{scheme}://{}:{}", base.host, base.port)
    };
    if let Some(rest) = loc.strip_prefix("//") {
        return Ok(format!("{scheme}://{rest}"));
    }
    if loc.starts_with('/') {
        return Ok(format!("{origin}{loc}"));
    }
    let base_path = base.path_and_query.split('?').next().unwrap_or("/");
    let parent = match base_path.rfind('/') {
        Some(idx) => &base_path[..=idx],
        None => "/",
    };
    Ok(format!("{origin}{parent}{loc}"))
}

pub fn is_valid_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn normalize_version(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let clean = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    if install::parse_semver(clean).is_none()
        || !clean
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+'))
    {
        return Err("更新清单版本号格式异常".into());
    }
    Ok(clean.to_string())
}

fn validate_asset_fields(
    version: &str,
    sha256: &str,
    size: u64,
    url: &str,
    max_size: u64,
    label: &str,
) -> Result<(), String> {
    normalize_version(version)?;
    if !is_valid_sha256(sha256) {
        return Err(format!("更新清单中{label}校验值格式异常"));
    }
    if size > max_size {
        return Err(format!("更新清单中{label}体积超出上限"));
    }
    if !is_allowed_url(url) {
        return Err(format!("更新清单中{label}下载地址不安全"));
    }
    Ok(())
}

/// 解析并校验 manifest.json；旧清单的 addon 字段由 serde 忽略
pub fn parse_manifest(bytes: &[u8]) -> Result<Manifest, String> {
    let manifest: Manifest =
        serde_json::from_slice(bytes).map_err(|_| "更新清单格式异常，请稍后重试".to_string())?;
    if manifest.schema != 1 {
        return Err("更新清单版本不受支持，请前往发布页手动下载".into());
    }
    if let Some(app) = &manifest.app {
        validate_asset_fields(
            &app.version,
            &app.sha256,
            app.size,
            &app.url,
            MAX_APP_BYTES,
            "工作台",
        )?;
    }
    Ok(manifest)
}

/// 校验工作台可执行文件格式与纯 ASCII requireAdministrator 清单
pub fn verify_exe_bytes(bytes: &[u8], require_manifest: bool) -> Result<(), String> {
    if bytes.len() < 64 || !bytes.starts_with(b"MZ") {
        return Err("下载的安装程序格式异常，已自动丢弃".into());
    }
    if !require_manifest {
        return Ok(());
    }
    const NEEDLE: &[u8] = b"requireAdministrator";
    let Some(pos) = bytes.windows(NEEDLE.len()).position(|w| w == NEEDLE) else {
        return Err("下载的安装程序缺少管理员清单，已自动丢弃".into());
    };
    let start_tag = b"<requestedPrivileges";
    let end_tag = b"</requestedPrivileges>";
    let before = &bytes[..pos];
    let after = &bytes[pos..];
    let Some(rel_start) = before
        .windows(start_tag.len())
        .rposition(|w| w == start_tag)
    else {
        return Err("下载的安装程序清单结构异常，已自动丢弃".into());
    };
    let Some(rel_end) = after.windows(end_tag.len()).position(|w| w == end_tag) else {
        return Err("下载的安装程序清单结构异常，已自动丢弃".into());
    };
    let block = &bytes[rel_start..pos + rel_end + end_tag.len()];
    if !block.iter().all(u8::is_ascii) {
        return Err("下载的安装程序清单含非英文字符，已自动丢弃".into());
    }
    Ok(())
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn check_for_updates(route: Route) -> Result<UpdateCheckResult, String> {
    let url = route.manifest_url();
    check_manifest_url(route, &url)
}

pub fn check_manifest_url(route: Route, manifest_url: &str) -> Result<UpdateCheckResult, String> {
    let cancel = AtomicBool::new(false);
    let manifest = fetch_manifest(manifest_url, &cancel)?;
    let current_app_version = env!("CARGO_PKG_VERSION").to_string();
    let app_update = manifest.app.and_then(|app| {
        if install::compare_semver(&app.version, &current_app_version) == Ordering::Greater {
            Some(AssetUpdate {
                version: app.version,
                sha256: app.sha256.to_ascii_lowercase(),
                size: app.size,
                url: app.url,
                notes: app.notes,
            })
        } else {
            None
        }
    });
    Ok(UpdateCheckResult {
        route,
        checked_at: unix_now(),
        current_app_version,
        app_update,
        manifest_published_at: manifest.published_at,
    })
}

fn fetch_manifest(manifest_url: &str, cancel: &AtomicBool) -> Result<Manifest, String> {
    let mut buf = Vec::new();
    http_get_stream(manifest_url, MAX_MANIFEST_BYTES, cancel, |chunk, _| {
        buf.extend_from_slice(chunk);
        Ok(())
    })?;
    parse_manifest(&buf)
}

#[allow(clippy::too_many_arguments)]
fn download_to_file_verified<F>(
    url: &str,
    part_path: &Path,
    expected_size: u64,
    expected_sha256: &str,
    max_bytes: u64,
    cancel: &AtomicBool,
    target: &str,
    on_progress: &mut F,
) -> Result<(), String>
where
    F: FnMut(ProgressEvent),
{
    let mut file = File::create(part_path).map_err(|e| install::friendly_write_err(&e))?;
    let mut hasher = install::Sha256::new();
    let mut downloaded = 0u64;
    let mut last_percent = u8::MAX;
    let mut last_emit = Instant::now()
        .checked_sub(PROGRESS_MIN_INTERVAL)
        .unwrap_or_else(Instant::now);

    http_get_stream(url, max_bytes, cancel, |chunk, content_len| {
        file.write_all(chunk)
            .map_err(|e| install::friendly_write_err(&e))?;
        hasher.update(chunk);
        downloaded = downloaded.saturating_add(chunk.len() as u64);
        let total = if expected_size > 0 {
            expected_size
        } else {
            content_len.unwrap_or(0)
        };
        let percent = downloaded
            .saturating_mul(100)
            .checked_div(total)
            .map_or(0, |v| v.min(100) as u8);
        let finished = total > 0 && downloaded >= total;
        if finished || percent != last_percent || last_emit.elapsed() >= PROGRESS_MIN_INTERVAL {
            last_percent = percent;
            last_emit = Instant::now();
            on_progress(ProgressEvent {
                target: target.to_string(),
                downloaded,
                total,
                percent,
            });
        }
        Ok(())
    })?;

    file.sync_all()
        .map_err(|e| install::friendly_write_err(&e))?;
    drop(file);

    if expected_size > 0 && downloaded != expected_size {
        return Err("下载文件大小与清单不一致，已自动丢弃，请重试".into());
    }
    let actual_sha = hasher.finalize_hex();
    if actual_sha != expected_sha256.to_ascii_lowercase() {
        return Err("下载文件校验未通过，已自动丢弃，请重试".into());
    }
    let final_total = if expected_size > 0 {
        expected_size
    } else {
        downloaded
    };
    if last_percent != 100 {
        on_progress(ProgressEvent {
            target: target.to_string(),
            downloaded,
            total: final_total,
            percent: 100,
        });
    }
    Ok(())
}

fn sync_standby_copy_atomic(current_exe: &Path, new_bytes: &[u8]) -> bool {
    let dst = standby::copy_path();
    if standby::same_path(current_exe, &dst) {
        return false;
    }
    if let Some(parent) = dst.parent() {
        if fs::create_dir_all(parent).is_err() {
            return false;
        }
    }
    let start = Instant::now();
    loop {
        match install::write_atomic_bytes(&dst, new_bytes) {
            Ok(()) => return true,
            Err(_) if start.elapsed() < STANDBY_SYNC_RETRY_LIMIT => {
                std::thread::sleep(STANDBY_SYNC_RETRY_INTERVAL);
            }
            Err(_) => return false,
        }
    }
}

pub fn write_update_script(updates_dir: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(updates_dir).map_err(|e| install::friendly_write_err(&e))?;
    let script_path = updates_dir.join("apply-update.cmd");
    let seq = TMP_SEQ.fetch_add(1, SeqCst);
    let tmp = updates_dir.join(format!(".apply-update.{}.{seq}.tmp", std::process::id()));
    let mut guard = TempFileGuard(Some(tmp.clone()));
    fs::write(&tmp, UPDATE_SCRIPT_BODY.as_bytes()).map_err(|e| install::friendly_write_err(&e))?;
    fs::rename(&tmp, &script_path).map_err(|e| install::friendly_write_err(&e))?;
    guard.0 = None;
    Ok(script_path)
}

/// 直接启动脚本文件，由标准库负责引号与转义。不许改回自己拼 cmd /C：路径带空格或 & 时引号会被剥掉（B-021）
fn update_script_command(
    script_path: &Path,
    pid: u32,
    staged_path: &Path,
    target_exe: &Path,
) -> Command {
    let mut cmd = Command::new(script_path);
    cmd.arg(pid.to_string()).arg(staged_path).arg(target_exe);
    cmd
}

fn spawn_update_script(
    script_path: &Path,
    pid: u32,
    staged_path: &Path,
    target_exe: &Path,
) -> Result<(), String> {
    update_script_command(script_path, pid, staged_path, target_exe)
        .creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| {
            format!(
                "无法启动更新替换脚本（错误码 {}）",
                e.raw_os_error().unwrap_or(0)
            )
        })?;
    Ok(())
}

/// 与替换脚本里的 `%TARGET%.old` 同名：完整文件名后面加 .old，不是换扩展名
fn old_backup_path(exe: &Path) -> PathBuf {
    let mut name = exe.as_os_str().to_owned();
    name.push(".old");
    PathBuf::from(name)
}

/// 新版工作台已经打开，旧版备份用不上了：只删程序旁同名那一个普通文件，删不掉就留到下次（ADR-041）。
/// 刚换下来的旧程序常被杀毒软件占住片刻，所以在 `limit` 内重试；返回是否真的删了
pub fn remove_old_backup(exe: &Path, limit: Duration) -> bool {
    let old = old_backup_path(exe);
    let start = Instant::now();
    loop {
        if !fs::symlink_metadata(&old).is_ok_and(|m| m.is_file()) {
            return false;
        }
        if fs::remove_file(&old).is_ok() {
            return true;
        }
        if start.elapsed() >= limit {
            return false;
        }
        std::thread::sleep(STANDBY_SYNC_RETRY_INTERVAL);
    }
}

// ---------------------------------------------------------------------------
// WinHTTP 客户端（自动系统代理、手动重定向校验、流式读取与取消）
// ---------------------------------------------------------------------------

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn winhttp_error_message() -> String {
    let code = unsafe { GetLastError().0 };
    match code {
        12002 => "网络请求超时，请检查网络或切换更新路线".into(),
        12007 => "无法解析更新服务器地址，请检查网络或切换更新路线".into(),
        12017 => "已取消下载".into(),
        12029 => "无法连接更新服务器，请检查网络或切换更新路线".into(),
        12030 => "网络连接中断，请重试".into(),
        12037 | 12038 | 12044 | 12045 | 12157 | 12175 => {
            "安全连接建立失败，请检查系统时间或代理设置".into()
        }
        _ => format!("网络请求失败（错误码 {code}）"),
    }
}

fn open_session(loopback: bool) -> Result<WinHttpHandle, String> {
    let ua = to_wide_null(USER_AGENT);
    let session = unsafe {
        if loopback {
            WinHttpOpen(
                PCWSTR(ua.as_ptr()),
                WINHTTP_ACCESS_TYPE_NO_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            )
        } else {
            let auto = WinHttpOpen(
                PCWSTR(ua.as_ptr()),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            );
            if !auto.is_null() {
                auto
            } else {
                WinHttpOpen(
                    PCWSTR(ua.as_ptr()),
                    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    0,
                )
            }
        }
    };
    if session.is_null() {
        return Err(winhttp_error_message());
    }
    let handle = WinHttpHandle(session);
    unsafe {
        let _ = WinHttpSetTimeouts(
            handle.0,
            RESOLVE_TIMEOUT_MS,
            CONNECT_TIMEOUT_MS,
            SEND_TIMEOUT_MS,
            RECEIVE_TIMEOUT_MS,
        );
    }
    Ok(handle)
}

fn query_status_code(request: *mut core::ffi::c_void) -> Result<u32, String> {
    let mut status = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast()),
            &mut size,
            std::ptr::null_mut(),
        )
    };
    if ok.is_err() {
        return Err(winhttp_error_message());
    }
    Ok(status)
}

fn query_header_string(request: *mut core::ffi::c_void, query: u32) -> Option<String> {
    let mut byte_len = 0u32;
    let _ = unsafe {
        WinHttpQueryHeaders(
            request,
            query,
            PCWSTR::null(),
            None,
            &mut byte_len,
            std::ptr::null_mut(),
        )
    };
    if byte_len == 0 {
        return None;
    }
    let mut buf = vec![0u16; (byte_len as usize).div_ceil(2) + 1];
    let mut cap = (buf.len() * 2) as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            request,
            query,
            PCWSTR::null(),
            Some(buf.as_mut_ptr().cast()),
            &mut cap,
            std::ptr::null_mut(),
        )
    };
    if ok.is_err() {
        return None;
    }
    let words = (cap as usize) / 2;
    let end = buf[..words].iter().position(|&w| w == 0).unwrap_or(words);
    let s = String::from_utf16_lossy(&buf[..end]).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn http_get_stream<F>(
    initial_url: &str,
    max_bytes: u64,
    cancel: &AtomicBool,
    mut on_chunk: F,
) -> Result<(), String>
where
    F: FnMut(&[u8], Option<u64>) -> Result<(), String>,
{
    let mut current_url = initial_url.to_string();
    for _hop in 0..=MAX_REDIRECTS {
        if cancel.load(SeqCst) {
            return Err("已取消下载".into());
        }
        if !is_allowed_url(&current_url) {
            return Err("下载地址不安全，已中止请求".into());
        }
        let parsed = parse_url(&current_url)?;
        let session = open_session(parsed.is_loopback())?;
        let host_w = to_wide_null(&parsed.host);
        let conn = unsafe { WinHttpConnect(session.0, PCWSTR(host_w.as_ptr()), parsed.port, 0) };
        if conn.is_null() {
            return Err(winhttp_error_message());
        }
        let conn_handle = WinHttpHandle(conn);

        let method_w = to_wide_null("GET");
        let path_w = to_wide_null(&parsed.path_and_query);
        let flags = if parsed.is_https {
            WINHTTP_FLAG_SECURE
        } else {
            WINHTTP_OPEN_REQUEST_FLAGS(0)
        };
        let req = unsafe {
            WinHttpOpenRequest(
                conn_handle.0,
                PCWSTR(method_w.as_ptr()),
                PCWSTR(path_w.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                flags,
            )
        };
        if req.is_null() {
            return Err(winhttp_error_message());
        }
        let req_handle = WinHttpHandle(req);

        // 禁用自动重定向，逐跳校验目标地址是否合规
        let disable_redirect: u32 = WINHTTP_DISABLE_REDIRECTS;
        unsafe {
            let _ = WinHttpSetOption(
                Some(req_handle.0),
                WINHTTP_OPTION_DISABLE_FEATURE,
                Some(&disable_redirect.to_ne_bytes()),
            );
            if parsed.is_https {
                let tls_both: u32 =
                    WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;
                if WinHttpSetOption(
                    Some(req_handle.0),
                    WINHTTP_OPTION_SECURE_PROTOCOLS,
                    Some(&tls_both.to_ne_bytes()),
                )
                .is_err()
                {
                    let tls12: u32 = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2;
                    let _ = WinHttpSetOption(
                        Some(req_handle.0),
                        WINHTTP_OPTION_SECURE_PROTOCOLS,
                        Some(&tls12.to_ne_bytes()),
                    );
                }
            }
        }

        let send_ok = unsafe { WinHttpSendRequest(req_handle.0, None, None, 0, 0, 0) };
        if send_ok.is_err() {
            return Err(winhttp_error_message());
        }
        if cancel.load(SeqCst) {
            return Err("已取消下载".into());
        }
        let recv_ok = unsafe { WinHttpReceiveResponse(req_handle.0, std::ptr::null_mut()) };
        if recv_ok.is_err() {
            return Err(winhttp_error_message());
        }

        let status = query_status_code(req_handle.0)?;
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let loc = query_header_string(req_handle.0, WINHTTP_QUERY_LOCATION)
                .ok_or_else(|| "服务器重定向缺少目标地址".to_string())?;
            current_url = resolve_redirect_url(&parsed, &loc)?;
            continue;
        }
        if status != 200 {
            return Err(format!("服务器返回异常状态（HTTP {status}）"));
        }

        let content_len = query_header_string(req_handle.0, WINHTTP_QUERY_CONTENT_LENGTH)
            .and_then(|s| s.parse::<u64>().ok());
        if let Some(len) = content_len {
            if len > max_bytes {
                return Err("下载文件超过大小上限".into());
            }
        }

        let mut buf = vec![0u8; CHUNK_SIZE];
        let mut total_read = 0u64;
        loop {
            if cancel.load(SeqCst) {
                return Err("已取消下载".into());
            }
            let mut bytes_read = 0u32;
            let read_ok = unsafe {
                WinHttpReadData(
                    req_handle.0,
                    buf.as_mut_ptr().cast(),
                    buf.len() as u32,
                    &mut bytes_read,
                )
            };
            if read_ok.is_err() {
                return Err(winhttp_error_message());
            }
            if cancel.load(SeqCst) {
                return Err("已取消下载".into());
            }
            if bytes_read == 0 {
                return Ok(());
            }
            total_read = total_read.saturating_add(bytes_read as u64);
            if total_read > max_bytes {
                return Err("下载文件超过大小上限".into());
            }
            on_chunk(&buf[..bytes_read as usize], content_len)?;
        }
    }
    Err("重定向次数过多，请稍后重试".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{self, BufRead, BufReader},
        net::TcpListener,
        os::windows::fs::OpenOptionsExt,
        sync::Mutex,
        thread,
    };

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let seq = TEST_SEQ.fetch_add(1, SeqCst);
            let dir = std::env::temp_dir().join(format!(
                "chaozhou-updater-test-{label}-{}-{seq}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[derive(Clone)]
    struct MockReply {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
        chunk_size: Option<usize>,
        delay_per_chunk: Duration,
    }

    impl MockReply {
        fn ok(body: Vec<u8>, content_type: &str) -> Self {
            Self {
                status: 200,
                headers: vec![("Content-Type".into(), content_type.into())],
                body,
                chunk_size: None,
                delay_per_chunk: Duration::ZERO,
            }
        }

        fn redirect(location: String) -> Self {
            Self {
                status: 302,
                headers: vec![("Location".into(), location)],
                body: Vec::new(),
                chunk_size: None,
                delay_per_chunk: Duration::ZERO,
            }
        }

        fn status(code: u16) -> Self {
            Self {
                status: code,
                headers: Vec::new(),
                body: Vec::new(),
                chunk_size: None,
                delay_per_chunk: Duration::ZERO,
            }
        }
    }

    struct MockServer {
        base_url: String,
        stop: Arc<AtomicBool>,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl MockServer {
        fn start<F>(handler: F) -> Self
        where
            F: Fn(&str) -> MockReply + Send + Sync + 'static,
        {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let addr = listener.local_addr().unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let stop_bg = stop.clone();
            let handler = Arc::new(handler);
            let handle = thread::spawn(move || {
                while !stop_bg.load(SeqCst) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                            let mut reader = BufReader::new(stream.try_clone().unwrap());
                            let mut first_line = String::new();
                            if reader.read_line(&mut first_line).is_err() || first_line.is_empty() {
                                continue;
                            }
                            let path = first_line
                                .split_whitespace()
                                .nth(1)
                                .unwrap_or("/")
                                .to_string();
                            loop {
                                let mut line = String::new();
                                match reader.read_line(&mut line) {
                                    Ok(0) | Err(_) => break,
                                    Ok(_) if line == "\r\n" || line == "\n" => break,
                                    Ok(_) => {}
                                }
                            }
                            let reply = handler(&path);
                            let reason = match reply.status {
                                200 => "OK",
                                302 => "Found",
                                404 => "Not Found",
                                _ => "Error",
                            };
                            let mut head = format!(
                                "HTTP/1.1 {} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n",
                                reply.status,
                                reply.body.len()
                            );
                            for (k, v) in &reply.headers {
                                head.push_str(&format!("{k}: {v}\r\n"));
                            }
                            head.push_str("\r\n");
                            if stream.write_all(head.as_bytes()).is_err() {
                                continue;
                            }
                            if let Some(cs) = reply.chunk_size.filter(|&n| n > 0) {
                                for chunk in reply.body.chunks(cs) {
                                    if !reply.delay_per_chunk.is_zero() {
                                        thread::sleep(reply.delay_per_chunk);
                                    }
                                    if stream.write_all(chunk).is_err() {
                                        break;
                                    }
                                    let _ = stream.flush();
                                }
                            } else {
                                let _ = stream.write_all(&reply.body);
                            }
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(10));
                        }
                        Err(_) => break,
                    }
                }
            });
            Self {
                base_url: format!("http://127.0.0.1:{}", addr.port()),
                stop,
                handle: Some(handle),
            }
        }
    }

    impl Drop for MockServer {
        fn drop(&mut self) {
            self.stop.store(true, SeqCst);
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    fn make_fake_exe(payload_size: usize, with_ascii_manifest: bool) -> Vec<u8> {
        let mut bytes = b"MZ\x90\x00".to_vec();
        bytes.resize(128, 0);
        if with_ascii_manifest {
            bytes.extend_from_slice(
                br#"<assembly><trustInfo><security><requestedPrivileges><requestedExecutionLevel level="requireAdministrator" uiAccess="false" /></requestedPrivileges></security></trustInfo></assembly>"#,
            );
        }
        if bytes.len() < payload_size {
            bytes.resize(payload_size, b'A');
        }
        bytes
    }

    #[test]
    fn route_url_override_and_security_validation() {
        assert_eq!(Route::parse_lossy(None), Route::Gitee);
        assert_eq!(Route::parse_lossy(Some("github")), Route::GitHub);
        assert_eq!(Route::parse_strict("Gitee").unwrap(), Route::Gitee);
        assert!(Route::parse_strict("unknown").is_err());

        assert_eq!(
            DEFAULT_MANIFEST_GITEE,
            "https://gitee.com/pennyone/chaozhou/releases/download/latest/manifest.json"
        );
        assert_eq!(
            DEFAULT_MANIFEST_GITHUB,
            "https://github.com/pennyone4/chaozhou/releases/latest/download/manifest.json"
        );
        assert_eq!(
            Route::Gitee.manifest_url_with_override(Some("http://127.0.0.1:9000/m.json")),
            "http://127.0.0.1:9000/m.json"
        );
        assert_eq!(
            Route::GitHub.manifest_url_with_override(Some("   ")),
            DEFAULT_MANIFEST_GITHUB
        );

        assert!(is_allowed_url("https://gitee.com/org/repo/manifest.json"));
        assert!(is_allowed_url("http://127.0.0.1:1234/a.bin"));
        assert!(is_allowed_url("http://localhost:8080/a.bin"));
        assert!(!is_allowed_url("http://example.com/a.bin"));
        assert!(!is_allowed_url("http://127.0.0.1.evil.com/a.bin"));
        assert!(!is_allowed_url("http://localhost.evil.com/a.bin"));
        assert!(!is_allowed_url("http://user@127.0.0.1:80/a.bin"));
        assert!(!is_allowed_url("file:///C:/Windows/System32/cmd.exe"));
    }

    #[test]
    fn manifest_validation_rejects_bad_schema_sha_and_url() {
        let valid_sha = "a".repeat(64);
        let ok_json = serde_json::json!({
            "schema": 1,
            "published_at": "2026-12-25T00:00:00Z",
            "app": { "version": "1.1.0", "sha256": valid_sha, "size": 100, "url": "https://example.com/app.exe", "notes": ["新功能"] },
            "addon": { "version": "0.4.1", "api_version": 20, "sha256": valid_sha, "size": 50, "url": "https://example.com/cz.addon64" }
        });
        assert!(parse_manifest(ok_json.to_string().as_bytes()).is_ok());

        let bad_schema = serde_json::json!({ "schema": 2 });
        assert!(parse_manifest(bad_schema.to_string().as_bytes()).is_err());

        let bad_sha = serde_json::json!({
            "schema": 1,
            "app": { "version": "1.1.0", "sha256": "deadbeef", "size": 100, "url": "https://example.com/app.exe" }
        });
        assert!(parse_manifest(bad_sha.to_string().as_bytes()).is_err());

        let bad_url = serde_json::json!({
            "schema": 1,
            "app": { "version": "1.1.0", "sha256": valid_sha, "size": 100, "url": "http://evil.example/app.exe" }
        });
        assert!(parse_manifest(bad_url.to_string().as_bytes()).is_err());
    }

    #[test]
    fn verify_exe_bytes_checks_mz_and_pure_ascii_manifest() {
        let good = make_fake_exe(256, true);
        assert!(verify_exe_bytes(&good, true).is_ok());

        let no_manifest = make_fake_exe(256, false);
        assert!(verify_exe_bytes(&no_manifest, true).is_err());
        assert!(verify_exe_bytes(&no_manifest, false).is_ok());

        let mut non_ascii = b"MZ\x90\x00".to_vec();
        non_ascii.resize(80, 0);
        non_ascii.extend_from_slice(
            "<requestedPrivileges><requestedExecutionLevel level=\"requireAdministrator\" desc=\"中文\" /></requestedPrivileges>".as_bytes(),
        );
        assert!(verify_exe_bytes(&non_ascii, true).is_err());

        assert!(verify_exe_bytes(b"not-an-exe-at-all", false).is_err());
    }

    #[test]
    fn dual_routes_redirect_ignores_legacy_addon() {
        let addon_sha = install::sha256_hex(b"addon-v042");
        let app_sha = install::sha256_hex(b"app-v050");

        let server = MockServer::start(move |path| {
            match path {
            "/gitee/manifest.json" => MockReply::redirect("/cdn/gitee-manifest.json".into()),
            "/cdn/gitee-manifest.json" => MockReply::ok(
                serde_json::json!({
                    "schema": 1,
                    "published_at": "2026-12-25T01:00:00Z",
                    "app": { "version": "1.1.0", "sha256": app_sha, "size": 8, "url": "https://example.com/app.exe", "notes": ["Gitee"] },
                    "addon": { "version": "0.4.2", "api_version": 20, "sha256": addon_sha, "size": 10, "url": "https://example.com/addon" }
                })
                .to_string()
                .into_bytes(),
                "application/json",
            ),
            "/github/manifest.json" => MockReply::ok(
                serde_json::json!({
                    "schema": 1,
                    "published_at": "2026-12-25T02:00:00Z",
                    "app": { "version": "1.2.0", "sha256": app_sha, "size": 8, "url": "https://example.com/app.exe", "notes": ["GitHub"] },
                    "addon": { "version": "0.9.0", "api_version": 21, "sha256": addon_sha, "size": 10, "url": "https://example.com/addon" }
                })
                .to_string()
                .into_bytes(),
                "application/json",
            ),
            _ => MockReply::status(404),
        }
        });

        let gitee = check_manifest_url(
            Route::Gitee,
            &format!("{}/gitee/manifest.json", server.base_url),
        )
        .unwrap();
        assert_eq!(gitee.route, Route::Gitee);
        assert_eq!(gitee.app_update.as_ref().unwrap().version, "1.1.0");

        let github = check_manifest_url(
            Route::GitHub,
            &format!("{}/github/manifest.json", server.base_url),
        )
        .unwrap();
        assert_eq!(github.route, Route::GitHub);
        assert_eq!(github.app_update.as_ref().unwrap().version, "1.2.0");
    }

    #[test]
    fn download_cancel_aborts_and_removes_part_file() {
        let tmp = TempDir::new("cancel");
        let data = tmp.0.join("data");
        fs::create_dir_all(&data).unwrap();

        let slow_body = vec![0x11u8; 512 * 1024];
        let slow_sha = install::sha256_hex(&slow_body);
        let slow_len = slow_body.len() as u64;
        let base_holder = Arc::new(Mutex::new(String::new()));
        let base_ref = base_holder.clone();

        let server = MockServer::start(move |path| {
            let base = base_ref.lock().unwrap().clone();
            match path {
                "/manifest.json" => MockReply::ok(
                    serde_json::json!({
                        "schema": 1,
                        "app": {
                            "version": "1.0.9",
                            "sha256": slow_sha,
                            "size": slow_len,
                            "url": format!("{base}/slow.bin")
                        }
                    })
                    .to_string()
                    .into_bytes(),
                    "application/json",
                ),
                "/slow.bin" => {
                    let mut rep = MockReply::ok(slow_body.clone(), "application/octet-stream");
                    rep.chunk_size = Some(16 * 1024);
                    rep.delay_per_chunk = Duration::from_millis(80);
                    rep
                }
                _ => MockReply::status(404),
            }
        });
        *base_holder.lock().unwrap() = server.base_url.clone();

        let updater = Updater::new();
        let updater_bg = updater.clone();
        let url = format!("{}/manifest.json", server.base_url);
        let data_bg = data.clone();
        let exe = tmp.0.join("fake.exe");
        let worker = thread::spawn(move || {
            updater_bg.download_and_stage_app_from_url(
                &url,
                &data_bg,
                &exe,
                false,
                false,
                false,
                |_| {},
            )
        });
        thread::sleep(Duration::from_millis(160));
        updater.cancel();
        let err = worker.join().unwrap().unwrap_err();
        assert!(err.contains("已取消"), "unexpected err: {err}");
        assert!(!data
            .join("updates")
            .join("chaozhou-1.0.9.exe.part")
            .exists());
    }

    #[test]
    fn app_stage_and_update_script_replace_and_rollback() {
        let tmp = TempDir::new("app-stage-中文");
        let data = tmp.0.join("data");
        fs::create_dir_all(&data).unwrap();
        let target_exe = tmp.0.join("潮轴.exe");
        let old_content = b"MZ-old-binary-content".to_vec();
        fs::write(&target_exe, &old_content).unwrap();

        let new_exe = make_fake_exe(64 * 1024, true);
        let new_sha = install::sha256_hex(&new_exe);
        let new_len = new_exe.len() as u64;
        let base_holder = Arc::new(Mutex::new(String::new()));
        let base_ref = base_holder.clone();
        let new_exe_srv = new_exe.clone();

        let server = MockServer::start(move |path| {
            let base = base_ref.lock().unwrap().clone();
            match path {
                "/manifest.json" => MockReply::ok(
                    serde_json::json!({
                        "schema": 1,
                        "app": {
                            "version": "1.1.0",
                            "sha256": new_sha,
                            "size": new_len,
                            "url": format!("{base}/chaozhou-1.1.0.exe")
                        }
                    })
                    .to_string()
                    .into_bytes(),
                    "application/json",
                ),
                "/chaozhou-1.1.0.exe" => {
                    MockReply::ok(new_exe_srv.clone(), "application/octet-stream")
                }
                _ => MockReply::status(404),
            }
        });
        *base_holder.lock().unwrap() = server.base_url.clone();

        let updater = Updater::new();
        let staged = updater
            .download_and_stage_app_from_url(
                &format!("{}/manifest.json", server.base_url),
                &data,
                &target_exe,
                false,
                true,
                false,
                |_| {},
            )
            .unwrap();
        assert!(!staged.restart_triggered);
        assert!(staged.staged_path.is_file());
        let script_bytes = fs::read(&staged.script_path).unwrap();
        assert!(
            script_bytes.iter().all(u8::is_ascii),
            "apply-update.cmd 必须为纯 ASCII"
        );

        // 用真实短命子进程 PID 执行 dryrun 替换，确认等待退出、支持中文路径、无 stderr 且保留 .old 备份
        let mut sleeper = Command::new("cmd.exe")
            .args(["/C", "ping -n 2 127.0.0.1 >nul"])
            .spawn()
            .unwrap();
        let sleeper_pid = sleeper.id();
        let out = update_script_command(
            &staged.script_path,
            sleeper_pid,
            &staged.staged_path,
            &target_exe,
        )
        .arg("dryrun")
        .output()
        .unwrap();
        let _ = sleeper.wait();
        assert!(
            out.status.success(),
            "dryrun 替换脚本应成功退出: {:?}, stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            out.stderr.is_empty(),
            "替换脚本不应有 stderr 输出: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(fs::read(&target_exe).unwrap(), new_exe);
        assert_eq!(
            fs::read(tmp.0.join("潮轴.exe.old")).unwrap(),
            old_content,
            "应保留 .old 备份"
        );
        assert!(!staged.staged_path.exists());

        // 回滚场景：staged 存在但被独占打开（无 delete 共享），使 move_new 失败后脚本自动从 .old 还原 target_exe
        let rb_target = tmp.0.join("回滚测试.exe");
        let rb_staged = tmp.0.join("locked-new.exe");
        let rb_old_bytes = b"MZ-rollback-original".to_vec();
        fs::write(&rb_target, &rb_old_bytes).unwrap();
        fs::write(&rb_staged, b"MZ-locked-new").unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&rb_staged)
            .unwrap();
        let fail_out = update_script_command(&staged.script_path, 999_999, &rb_staged, &rb_target)
            .arg("dryrun")
            .output()
            .unwrap();
        drop(held);
        assert_eq!(fail_out.status.code(), Some(5));
        assert_eq!(fs::read(&rb_target).unwrap(), rb_old_bytes);
        assert!(
            !tmp.0.join("回滚测试.exe.old").exists(),
            "回滚后 .old 已被 move 还原回目标 exe"
        );
    }

    /// ADR-041：新版打开后清掉旧版备份，只碰同名那一个，删不掉不报错
    #[test]
    fn old_backup_is_removed_only_beside_the_exe() {
        let tmp = TempDir::new("old-backup-中文");
        let exe = tmp.0.join("潮轴.exe");
        let old = tmp.0.join("潮轴.exe.old");
        let others = ["潮轴.old", "别的.exe.old", "潮轴.exe.old.bak"].map(|n| tmp.0.join(n));
        for p in others.iter().chain([&exe, &old]) {
            fs::write(p, b"MZ").unwrap();
        }
        assert!(remove_old_backup(&exe, Duration::ZERO));
        assert!(!old.exists());
        assert!(exe.exists() && others.iter().all(|p| p.exists()));
        assert!(
            !remove_old_backup(&exe, Duration::ZERO),
            "没有备份就什么也不做"
        );

        // 被别的程序占着：到时间就放弃；中途松开就删掉
        fs::write(&old, b"MZ").unwrap();
        let hold = || {
            fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(&old)
                .unwrap()
        };
        let held = hold();
        assert!(!remove_old_backup(&exe, Duration::ZERO));
        assert!(old.exists());
        drop(held);
        let held = hold();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            drop(held);
        });
        assert!(remove_old_backup(&exe, STANDBY_SYNC_RETRY_LIMIT));
        release.join().unwrap();
        assert!(!old.exists());

        // 同名文件夹不是我们留下的，不碰
        fs::create_dir(&old).unwrap();
        assert!(!remove_old_backup(&exe, Duration::ZERO));
        assert!(old.is_dir());
    }

    /// B-021：Windows 用户名带空格、& 或百分号时，替换脚本也必须真的跑起来
    #[test]
    fn update_script_survives_awkward_paths() {
        let tmp = TempDir::new("update-paths");
        for (i, (user, app)) in [
            ("plain", "app"),
            ("plain", "My Games"),
            ("John Doe", "app"),
            ("John Doe", "app (x86) & b"),
            ("A&B", "潮轴 工具"),
            ("50% off", "app"),
        ]
        .into_iter()
        .enumerate()
        {
            let data = tmp.0.join(i.to_string()).join(user).join("updates");
            let app_dir = tmp.0.join(i.to_string()).join(app);
            fs::create_dir_all(&app_dir).unwrap();
            let script = write_update_script(&data).unwrap();
            let staged = data.join("chaozhou-9.9.9.exe");
            let target = app_dir.join("潮轴.exe");
            fs::write(&staged, b"MZ-new").unwrap();
            fs::write(&target, b"MZ-old").unwrap();
            let out = update_script_command(&script, 999_999, &staged, &target)
                .arg("dryrun")
                .output()
                .unwrap();
            assert!(out.status.success(), "{user} / {app}: {:?}", out.status);
            assert_eq!(fs::read(&target).unwrap(), b"MZ-new", "{user} / {app}");
        }
    }
}
