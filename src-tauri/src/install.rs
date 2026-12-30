//! 潮轴内一键装插件：自动找游戏、纯字节识别 ReShade 变体、原子安装/升级/更新/卸载与回滚。
//! 只读注册表与启动器记录、只读写游戏目录下的插件与 ReShade 文件，绝不触碰游戏进程或内存。

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    cmp::Ordering,
    collections::HashSet,
    ffi::OsString,
    fs,
    io::{self, Read, Write},
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};
use windows::{
    core::{PCWSTR, PWSTR},
    Win32::{
        Foundation::ERROR_SUCCESS,
        Globalization::{MultiByteToWideChar, MULTI_BYTE_TO_WIDE_CHAR_FLAGS},
        Storage::FileSystem::{
            GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO,
        },
        System::Registry::{
            RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
            HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY, REG_EXPAND_SZ, REG_SZ,
            REG_VALUE_TYPE,
        },
    },
};

pub const RESHADE_DLL: &[u8] = include_bytes!("../../addon/vendor/ReShade64.dll");
pub const RESHADE_LICENSE: &[u8] = include_bytes!("../../addon/vendor/LICENSE-ReShade.txt");
pub const ADDON_DLL: &[u8] = include_bytes!("../../addon/build/chaozhou.addon64");
pub const RESHADE_SHA256: &str = "0cee63f9c9f13f3ac909c5b4903f4dbb4b719a7ab3b4f13b0deaf83c814b94f7";
pub const BUNDLED_ADDON_VERSION: &str = env!("CARGO_PKG_VERSION");

const ADDON_FILE: &str = "chaozhou.addon64";
const LICENSE_FILE: &str = "LICENSE-ReShade.txt";
const RECORD_FILE: &str = "plugin-install.json";
const RESHADE_CONFIG_FILES: [&str; 3] = ["ReShade.ini", "ReShade.log", "ReShadePreset.ini"];
const MAX_SCAN_BYTES: u64 = 64 * 1024 * 1024;
const MARKER_ADDON: &[u8] = b"Loading add-on from";
const MARKER_STANDARD: &[u8] = b"Skipped loading add-on from";
const MARKER_OPTISCALER: &[u8] = b"OptiScaler";
const MARKER_RESHADE: &[u8] = b"ReShade";
const CANDIDATE_DLLS: [&str; 7] = [
    "dxgi.dll",
    "d3d12.dll",
    "d3d11.dll",
    "winmm.dll",
    "version.dll",
    "dinput8.dll",
    "ReShade64.dll",
];
const GAME_DIR_NAME: &str = "Wuthering Waves Game";

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameEntry {
    pub dir: PathBuf,
    pub win64: PathBuf,
    pub source: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReshadeKind {
    None,
    Addon { dll: String, version: String },
    AddonTooOld { dll: String, version: String },
    Standard { dll: String, version: String },
    UnknownReshade { dll: String, version: String },
    Occupied { dll: String, tool: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddonState {
    NotInstalled,
    Ready,
    Outdated,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PlanAction {
    InstallAddonOnly,
    UpgradeAndInstall,
    InstallBoth,
    UpdateAddon,
    Replace,
    Enable,
    Blocked { reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InspectReport {
    pub game_dir: PathBuf,
    pub win64_dir: PathBuf,
    pub addon_dir: PathBuf,
    pub reshade: ReshadeKind,
    pub addon: AddonState,
    pub installed_addon_version: Option<String>,
    pub bundled_addon_version: String,
    pub disabled_in_ini: bool,
    pub action: PlanAction,
    pub has_record: bool,
    pub can_uninstall: bool,
    pub will_remove_reshade: bool,
    pub has_reshade_config: bool,
    pub entry: String,
    pub owners: Vec<String>,
    pub duplicates: Vec<String>,
    pub pending: Vec<String>,
    pub owned: bool,
    pub rejected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "RenamedRaw")]
pub struct RenamedEntry {
    pub name: String,
    pub sha256: String,
    #[serde(default)]
    pub backup_path: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RenamedRaw {
    Tuple(String, String),
    Obj {
        name: String,
        sha256: String,
        #[serde(default)]
        backup_path: Option<PathBuf>,
    },
}

impl From<RenamedRaw> for RenamedEntry {
    fn from(raw: RenamedRaw) -> Self {
        match raw {
            RenamedRaw::Tuple(name, sha256) => Self {
                name,
                sha256,
                backup_path: None,
            },
            RenamedRaw::Obj {
                name,
                sha256,
                backup_path,
            } => Self {
                name,
                sha256,
                backup_path,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallRecord {
    pub game_dir: PathBuf,
    pub win64_dir: PathBuf,
    pub mode: String,
    pub addon_path: PathBuf,
    pub addon_sha256: String,
    #[serde(default)]
    pub addon_version: Option<String>,
    pub reshade_path: Option<PathBuf>,
    pub reshade_sha256: Option<String>,
    pub backup_path: Option<PathBuf>,
    pub backup_sha256: Option<String>,
    pub license_path: Option<PathBuf>,
    #[serde(default)]
    pub renamed: Vec<RenamedEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpOutcome {
    pub mode: String,
    pub message: String,
    pub notes: Vec<String>,
    pub report: Option<InspectReport>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct FileVersionInfo {
    product_name: String,
    file_version: String,
    major_minor: Option<(u16, u16)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct IniInfo {
    addon_dir: PathBuf,
    disabled_in_ini: bool,
}

// ---------------------------------------------------------------------------
// 纯 Rust SHA-256（FIPS 180-4，零外部依赖）
// ---------------------------------------------------------------------------

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub(crate) struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Sha256 {
    pub(crate) fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (word, &chunk) in w[..16].iter_mut().zip(block.as_chunks::<4>().0) {
            *word = u32::from_be_bytes(chunk);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }

    pub(crate) fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while let Some((block, rest)) = data.split_first_chunk::<64>() {
            self.compress(block);
            data = rest;
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    pub(crate) fn finalize_hex(mut self) -> String {
        let bit_len = self.total_len.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            self.buf[self.buf_len..64].fill(0);
            let block = self.buf;
            self.compress(&block);
            self.buf_len = 0;
        }
        self.buf[self.buf_len..56].fill(0);
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        self.compress(&block);

        let mut out = String::with_capacity(64);
        for word in self.state {
            for b in word.to_be_bytes() {
                const HEX: &[u8; 16] = b"0123456789abcdef";
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0x0F) as usize] as char);
            }
        }
        out
    }
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    h.finalize_hex()
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|e| friendly_read_err(&e))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file.read(&mut buf).map_err(|e| friendly_read_err(&e))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize_hex())
}

fn verify_bundled_reshade() -> Result<(), String> {
    if sha256_hex(RESHADE_DLL) != RESHADE_SHA256 {
        return Err("内置 ReShade 校验未通过，请重新获取潮轴安装包".into());
    }
    Ok(())
}

/// 解析语义版本号（支持可选 v/V 前缀与可选 -pre/+build 后缀），提取 (major, minor, patch)
pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let trimmed = raw.trim();
    let no_prefix = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let core = no_prefix.split(['-', '+']).next().unwrap_or(no_prefix);
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = match parts.next() {
        Some(p) => p.parse::<u64>().ok()?,
        None => 0,
    };
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// 按 (major, minor, patch) 数值比较版本号，支持 `v0.4.1` / `0.4.1`
pub fn compare_semver(a: &str, b: &str) -> Ordering {
    match (parse_semver(a), parse_semver(b)) {
        (Some(ta), Some(tb)) => ta.cmp(&tb),
        (Some(_), None) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        (None, None) => a.trim().cmp(b.trim()),
    }
}

// ---------------------------------------------------------------------------
// 友好错误与原子写入
// ---------------------------------------------------------------------------

pub(crate) fn friendly_read_err(e: &io::Error) -> String {
    match e.raw_os_error() {
        Some(32) => "文件正被其他程序占用".to_string(),
        _ => match e.kind() {
            io::ErrorKind::PermissionDenied => "无权读取目标文件".to_string(),
            io::ErrorKind::NotFound => "找不到目标文件".to_string(),
            _ => format!("读取文件失败（错误码 {}）", e.raw_os_error().unwrap_or(0)),
        },
    }
}

pub(crate) fn friendly_write_err(e: &io::Error) -> String {
    match e.raw_os_error() {
        Some(112) => "磁盘空间不足".to_string(),
        Some(32) => "目标文件正被其他程序占用".to_string(),
        _ => match e.kind() {
            io::ErrorKind::PermissionDenied => "无写入权限，或目标文件为只读".to_string(),
            io::ErrorKind::NotFound => "目标文件夹不存在".to_string(),
            _ => format!("写入文件失败（错误码 {}）", e.raw_os_error().unwrap_or(0)),
        },
    }
}

struct TmpGuard(Option<PathBuf>);

impl Drop for TmpGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = fs::remove_file(p);
        }
    }
}

pub(crate) fn write_atomic_bytes(path: &Path, data: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let base = path
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "目标路径缺少文件名".to_string())?;
    let seq = TMP_SEQ.fetch_add(1, Relaxed);
    let tmp = parent.join(format!(".{base}.{}.{seq}.tmp", std::process::id()));
    let mut guard = TmpGuard(Some(tmp.clone()));
    let mut file = fs::File::create(&tmp).map_err(|e| friendly_write_err(&e))?;
    file.write_all(data).map_err(|e| friendly_write_err(&e))?;
    file.sync_all().map_err(|e| friendly_write_err(&e))?;
    drop(file);
    fs::rename(&tmp, path).map_err(|e| friendly_write_err(&e))?;
    guard.0 = None;
    Ok(())
}

fn restore_optional(path: &Path, prev: &Option<Vec<u8>>) {
    match prev {
        Some(bytes) => {
            let _ = write_atomic_bytes(path, bytes);
        }
        None => {
            let _ = fs::remove_file(path);
        }
    }
}

fn remove_file_checked(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(friendly_write_err(&e)),
    }
}

// ---------------------------------------------------------------------------
// 目录归约与多渠道自动找游戏
// ---------------------------------------------------------------------------

fn win64_of(root: &Path) -> PathBuf {
    root.join("Client").join("Binaries").join("Win64")
}

fn has_game_exe(root: &Path) -> Option<(PathBuf, PathBuf)> {
    let win64 = win64_of(root);
    let exe = win64.join("Client-Win64-Shipping.exe");
    if exe.is_file() {
        Some((clean_path(root), clean_path(&win64)))
    } else {
        None
    }
}

fn clean_path(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    let stripped = s.strip_prefix(r"\\?\").unwrap_or(&s);
    PathBuf::from(stripped).components().collect()
}

fn path_key(path: &Path) -> String {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| clean_path(path));
    let s = resolved.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    let mut normalized = s.replace('/', "\\");
    while normalized.len() > 3 && normalized.ends_with('\\') {
        normalized.pop();
    }
    normalized.to_ascii_lowercase()
}

fn name_eq(path: &Path, expected: &str) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case(expected))
}

/// 把外层启动器目录、游戏根目录或 Client/Binaries/Win64 子目录归约到 (game_dir, win64_dir)
pub fn resolve_game_dir(raw: &Path) -> Option<(PathBuf, PathBuf)> {
    if raw.as_os_str().is_empty() {
        return None;
    }
    let norm = clean_path(raw);
    if let Some(hit) = has_game_exe(&norm) {
        return Some(hit);
    }
    let nested = norm.join(GAME_DIR_NAME);
    if let Some(hit) = has_game_exe(&nested) {
        return Some(hit);
    }
    if name_eq(&norm, "Client") {
        if let Some(root) = norm.parent() {
            if let Some(hit) = has_game_exe(root) {
                return Some(hit);
            }
        }
    }
    if name_eq(&norm, "Binaries") {
        if let Some(client) = norm.parent().filter(|p| name_eq(p, "Client")) {
            if let Some(root) = client.parent() {
                if let Some(hit) = has_game_exe(root) {
                    return Some(hit);
                }
            }
        }
    }
    if name_eq(&norm, "Win64") {
        if let Some(binaries) = norm.parent().filter(|p| name_eq(p, "Binaries")) {
            if let Some(client) = binaries.parent().filter(|p| name_eq(p, "Client")) {
                if let Some(root) = client.parent() {
                    if let Some(hit) = has_game_exe(root) {
                        return Some(hit);
                    }
                }
            }
        }
    }
    None
}

fn expand_env_vars(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '%' {
            if let Some(end_rel) = chars[i + 1..].iter().position(|&c| c == '%') {
                let end = i + 1 + end_rel;
                let name: String = chars[i + 1..end].iter().collect();
                if !name.is_empty() {
                    if let Ok(val) = std::env::var(&name) {
                        out.push_str(&val);
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// 从注册表 UninstallString 和 InstallLocation 提取候选游戏目录
pub fn parse_uninstall_candidates(
    uninstall_string: Option<&str>,
    install_location: Option<&str>,
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(loc) = install_location {
        let trimmed = expand_env_vars(loc.trim())
            .trim_matches('"')
            .trim()
            .to_string();
        if !trimmed.is_empty() {
            out.push(PathBuf::from(trimmed));
        }
    }
    if let Some(raw) = uninstall_string {
        let expanded = expand_env_vars(raw.trim());
        let exe = if let Some(rest) = expanded.strip_prefix('"') {
            rest.split('"').next().unwrap_or("")
        } else {
            let lower = expanded.to_ascii_lowercase();
            let mut end_idx = None;
            let mut search_from = 0;
            while let Some(rel) = lower[search_from..].find(".exe") {
                let end = search_from + rel + 4;
                let boundary = lower[end..].chars().next();
                if boundary.is_none_or(|c| c.is_whitespace() || c == '/') {
                    end_idx = Some(end);
                    break;
                }
                search_from = end;
            }
            if let Some(end) = end_idx {
                &expanded[..end]
            } else {
                expanded.trim()
            }
        };
        let exe = exe.trim();
        if !exe.is_empty() {
            if let Some(parent) = Path::new(exe)
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
            {
                out.push(parent.to_path_buf());
            }
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum VdfToken {
    Str(String),
    LBrace,
    RBrace,
}

fn tokenize_vdf(text: &str) -> Vec<VdfToken> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '{' {
            tokens.push(VdfToken::LBrace);
            i += 1;
        } else if c == '}' {
            tokens.push(VdfToken::RBrace);
            i += 1;
        } else if c == '"' {
            i += 1;
            let mut s = String::new();
            while i < chars.len() && chars[i] != '"' {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    let next = chars[i + 1];
                    match next {
                        '\\' => s.push('\\'),
                        '"' => s.push('"'),
                        'n' => s.push('\n'),
                        't' => s.push('\t'),
                        other => s.push(other),
                    }
                    i += 2;
                } else {
                    s.push(chars[i]);
                    i += 1;
                }
            }
            if i < chars.len() {
                i += 1;
            }
            tokens.push(VdfToken::Str(s));
        } else {
            let mut s = String::new();
            while i < chars.len()
                && !chars[i].is_whitespace()
                && chars[i] != '{'
                && chars[i] != '}'
                && chars[i] != '"'
            {
                s.push(chars[i]);
                i += 1;
            }
            if !s.is_empty() {
                tokens.push(VdfToken::Str(s));
            }
        }
    }
    tokens
}

/// 解析 Steam `libraryfolders.vdf`（兼容新格式 `"path"` 与旧格式数字键）
pub fn parse_steam_library_folders(vdf: &str) -> Vec<PathBuf> {
    let tokens = tokenize_vdf(vdf);
    let mut out = Vec::new();
    let mut depth: usize = 0;
    let mut pending_key: Option<String> = None;

    for tok in tokens {
        match tok {
            VdfToken::LBrace => {
                depth += 1;
                pending_key = None;
            }
            VdfToken::RBrace => {
                depth = depth.saturating_sub(1);
                pending_key = None;
            }
            VdfToken::Str(s) => match pending_key.take() {
                None => pending_key = Some(s),
                Some(key) => {
                    let is_path_key = key.eq_ignore_ascii_case("path");
                    let is_legacy_entry =
                        depth == 1 && !key.is_empty() && key.bytes().all(|b| b.is_ascii_digit());
                    if (is_path_key || is_legacy_entry) && !s.trim().is_empty() {
                        out.push(PathBuf::from(s.trim()));
                    }
                }
            },
        }
    }
    out
}

/// 解析 Steam `appmanifest_3513350.acf` 的 `installdir`
pub fn parse_steam_appmanifest_installdir(acf: &str) -> Option<String> {
    let tokens = tokenize_vdf(acf);
    let mut depth: usize = 0;
    let mut pending_key: Option<String> = None;

    for tok in tokens {
        match tok {
            VdfToken::LBrace => {
                depth += 1;
                pending_key = None;
            }
            VdfToken::RBrace => {
                depth = depth.saturating_sub(1);
                pending_key = None;
            }
            VdfToken::Str(s) => match pending_key.take() {
                None => pending_key = Some(s),
                Some(key) => {
                    if depth == 1 && key.eq_ignore_ascii_case("installdir") {
                        let val = s.trim();
                        if !val.is_empty() {
                            return Some(val.to_string());
                        }
                    }
                }
            },
        }
    }
    None
}

/// 解析 Epic `LauncherInstalled.dat` 的 `InstallationList[].InstallLocation`
pub fn parse_epic_launcher_installed(json_text: &str) -> Vec<PathBuf> {
    let Ok(val) = serde_json::from_str::<Value>(json_text) else {
        return Vec::new();
    };
    let Some(list) = val.get("InstallationList").and_then(Value::as_array) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|item| item.get("InstallLocation").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect()
}

/// 解析 Epic `Manifests/*.item` 的 `InstallLocation`
pub fn parse_epic_manifest_item(json_text: &str) -> Option<PathBuf> {
    let val = serde_json::from_str::<Value>(json_text).ok()?;
    let loc = val.get("InstallLocation")?.as_str()?.trim();
    if loc.is_empty() {
        None
    } else {
        Some(PathBuf::from(loc))
    }
}

struct RegKeyGuard(HKEY);

impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn reg_open(
    root: HKEY,
    subkey: &str,
    wow_flag: windows::Win32::System::Registry::REG_SAM_FLAGS,
) -> Option<RegKeyGuard> {
    let wide = to_wide_null(subkey);
    let mut handle = HKEY::default();
    let status = unsafe {
        RegOpenKeyExW(
            root,
            PCWSTR(wide.as_ptr()),
            None,
            KEY_READ | wow_flag,
            &mut handle,
        )
    };
    if status == ERROR_SUCCESS {
        Some(RegKeyGuard(handle))
    } else {
        None
    }
}

fn reg_read_string(key: HKEY, value_name: &str) -> Option<String> {
    let wide_name = to_wide_null(value_name);
    let mut kind = REG_VALUE_TYPE::default();
    let mut byte_len: u32 = 0;
    let status = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(wide_name.as_ptr()),
            None,
            Some(&mut kind),
            None,
            Some(&mut byte_len),
        )
    };
    if status != ERROR_SUCCESS || byte_len == 0 || (kind != REG_SZ && kind != REG_EXPAND_SZ) {
        return None;
    }
    let mut buf = vec![0u8; byte_len as usize];
    let status = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(wide_name.as_ptr()),
            None,
            Some(&mut kind),
            Some(buf.as_mut_ptr()),
            Some(&mut byte_len),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let words: Vec<u16> = buf[..byte_len as usize]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .collect();
    let end = words.iter().position(|&w| w == 0).unwrap_or(words.len());
    let s = OsString::from_wide(&words[..end])
        .to_string_lossy()
        .into_owned();
    let s = if kind == REG_EXPAND_SZ {
        expand_env_vars(&s)
    } else {
        s
    };
    let trimmed = s.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn reg_enum_subkeys(key: HKEY) -> Vec<String> {
    let mut out = Vec::new();
    let mut index: u32 = 0;
    loop {
        let mut name_buf = vec![0u16; 256];
        let mut len = name_buf.len() as u32;
        let status = unsafe {
            RegEnumKeyExW(
                key,
                index,
                Some(PWSTR(name_buf.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                None,
            )
        };
        if status != ERROR_SUCCESS {
            break;
        }
        out.push(
            OsString::from_wide(&name_buf[..len as usize])
                .to_string_lossy()
                .into_owned(),
        );
        index += 1;
    }
    out
}

fn push_if_game(
    out: &mut Vec<GameEntry>,
    seen: &mut HashSet<String>,
    candidate: &Path,
    source: &str,
) {
    if let Some((dir, win64)) = resolve_game_dir(candidate) {
        let key = path_key(&dir);
        if seen.insert(key) {
            out.push(GameEntry {
                dir,
                win64,
                source: source.to_string(),
            });
        }
    }
}

/// 自动发现本机已安装的《鸣潮》目录（只读注册表与启动器记录，绝不碰游戏进程）
pub fn discover_games() -> Vec<GameEntry> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    // 1. 官方启动器（国服 / 国际服 / Google Play）
    let official_keys = [
        ("KRInstall Wuthering Waves", "官方启动器"),
        ("KRInstall Wuthering Waves Overseas", "国际服启动器"),
        (
            "KRInstall Wuthering Waves Overseas Google",
            "Google Play 启动器",
        ),
    ];
    for (subkey_name, source) in official_keys {
        let full = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{subkey_name}");
        for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
            for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
                if let Some(key) = reg_open(root, &full, view) {
                    let uninst = reg_read_string(key.0, "UninstallString");
                    let loc = reg_read_string(key.0, "InstallLocation");
                    for cand in parse_uninstall_candidates(uninst.as_deref(), loc.as_deref()) {
                        push_if_game(&mut out, &mut seen, &cand, source);
                    }
                }
            }
        }
    }

    // 2. Steam
    let mut steam_roots = Vec::new();
    for (root, sub, val_name) in [
        (HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath"),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\Valve\Steam", "InstallPath"),
    ] {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            if let Some(key) = reg_open(root, sub, view) {
                if let Some(p) = reg_read_string(key.0, val_name) {
                    steam_roots.push(PathBuf::from(p));
                }
            }
        }
    }
    let mut steam_libs = Vec::new();
    let mut lib_seen = HashSet::new();
    for root in steam_roots {
        let root_key = path_key(&root);
        if lib_seen.insert(root_key) {
            steam_libs.push(root.clone());
        }
        let vdf_path = root.join("steamapps").join("libraryfolders.vdf");
        if let Ok(vdf) = fs::read_to_string(&vdf_path) {
            for lib in parse_steam_library_folders(&vdf) {
                if lib_seen.insert(path_key(&lib)) {
                    steam_libs.push(lib);
                }
            }
        }
    }
    for lib in steam_libs {
        let acf_path = lib.join("steamapps").join("appmanifest_3513350.acf");
        if let Ok(acf) = fs::read_to_string(&acf_path) {
            if let Some(installdir) = parse_steam_appmanifest_installdir(&acf) {
                let cand = lib.join("steamapps").join("common").join(installdir);
                push_if_game(&mut out, &mut seen, &cand, "Steam");
            }
        }
    }

    // 3. Epic
    let program_data = std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    let installed_dat = program_data
        .join("Epic")
        .join("UnrealEngineLauncher")
        .join("LauncherInstalled.dat");
    if let Ok(text) = fs::read_to_string(&installed_dat) {
        for cand in parse_epic_launcher_installed(&text) {
            push_if_game(&mut out, &mut seen, &cand, "Epic");
        }
    }
    let manifests_dir = program_data
        .join("Epic")
        .join("EpicGamesLauncher")
        .join("Data")
        .join("Manifests");
    if let Ok(entries) = fs::read_dir(&manifests_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("item"))
            {
                if let Ok(text) = fs::read_to_string(&p) {
                    if let Some(cand) = parse_epic_manifest_item(&text) {
                        push_if_game(&mut out, &mut seen, &cand, "Epic");
                    }
                }
            }
        }
    }

    // 4. WeGame
    for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
        if let Some(rail_key) = reg_open(HKEY_CURRENT_USER, r"Software\Rail", view) {
            for sub in reg_enum_subkeys(rail_key.0) {
                let sub_path = format!(r"Software\Rail\{sub}");
                if let Some(app_key) = reg_open(HKEY_CURRENT_USER, &sub_path, view) {
                    if let Some(install_path) = reg_read_string(app_key.0, "InstallPath") {
                        let base = PathBuf::from(install_path);
                        push_if_game(&mut out, &mut seen, &base, "WeGame");
                        for container in [base.clone(), base.join("rail_apps")] {
                            if let Ok(entries) = fs::read_dir(&container) {
                                for entry in entries.flatten() {
                                    let p = entry.path();
                                    if p.is_dir() {
                                        push_if_game(&mut out, &mut seen, &p, "WeGame");
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    out
}

// ---------------------------------------------------------------------------
// 识别 ReShade 版本变体与解析 ReShade.ini
// ---------------------------------------------------------------------------

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn contains_ascii_icase(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    haystack
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

fn contains_str_icase(haystack: &str, needle: &str) -> bool {
    haystack
        .to_ascii_lowercase()
        .contains(&needle.to_ascii_lowercase())
}

fn query_version_string(buf: &[u8], subblock: &str) -> Option<String> {
    let wide = to_wide_null(subblock);
    let mut ptr = std::ptr::null_mut();
    let mut len: u32 = 0;
    let ok = unsafe {
        VerQueryValueW(
            buf.as_ptr().cast(),
            PCWSTR(wide.as_ptr()),
            &mut ptr,
            &mut len,
        )
    };
    if !ok.as_bool() || ptr.is_null() || len == 0 {
        return None;
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr.cast::<u16>(), len as usize) };
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    let s = OsString::from_wide(&slice[..end])
        .to_string_lossy()
        .trim()
        .to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

/// 潮轴程序文件自带的版本号；不是潮轴或读不出来返回 None
pub fn app_version(path: &Path) -> Option<String> {
    let info = read_pe_version_info(path);
    (info.product_name == "潮轴" && !info.file_version.is_empty()).then_some(info.file_version)
}

fn read_pe_version_info(path: &Path) -> FileVersionInfo {
    let wide_path = to_wide_null(&path.to_string_lossy());
    let mut handle: u32 = 0;
    let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(wide_path.as_ptr()), Some(&mut handle)) };
    if size == 0 {
        return FileVersionInfo::default();
    }
    let mut buf = vec![0u8; size as usize];
    if unsafe {
        GetFileVersionInfoW(
            PCWSTR(wide_path.as_ptr()),
            Some(handle),
            size,
            buf.as_mut_ptr().cast(),
        )
    }
    .is_err()
    {
        return FileVersionInfo::default();
    }

    let mut info = FileVersionInfo::default();
    let root_block = to_wide_null("\\");
    let mut fixed_ptr = std::ptr::null_mut();
    let mut fixed_len: u32 = 0;
    let has_fixed = unsafe {
        VerQueryValueW(
            buf.as_ptr().cast(),
            PCWSTR(root_block.as_ptr()),
            &mut fixed_ptr,
            &mut fixed_len,
        )
    };
    if has_fixed.as_bool()
        && !fixed_ptr.is_null()
        && (fixed_len as usize) >= std::mem::size_of::<VS_FIXEDFILEINFO>()
    {
        let fixed = unsafe { std::ptr::read_unaligned(fixed_ptr.cast::<VS_FIXEDFILEINFO>()) };
        if fixed.dwSignature == 0xFEEF_04BD {
            let major = (fixed.dwFileVersionMS >> 16) as u16;
            let minor = (fixed.dwFileVersionMS & 0xFFFF) as u16;
            let patch = (fixed.dwFileVersionLS >> 16) as u16;
            info.major_minor = Some((major, minor));
            info.file_version = format!("{major}.{minor}.{patch}");
        }
    }

    let mut langs = Vec::new();
    let trans_block = to_wide_null(r"\VarFileInfo\Translation");
    let mut trans_ptr = std::ptr::null_mut();
    let mut trans_len: u32 = 0;
    let has_trans = unsafe {
        VerQueryValueW(
            buf.as_ptr().cast(),
            PCWSTR(trans_block.as_ptr()),
            &mut trans_ptr,
            &mut trans_len,
        )
    };
    if has_trans.as_bool() && !trans_ptr.is_null() && trans_len >= 4 {
        let count = (trans_len as usize) / 4;
        let pairs = unsafe { std::slice::from_raw_parts(trans_ptr.cast::<u16>(), count * 2) };
        for &[lang, cp] in pairs.as_chunks::<2>().0 {
            langs.push((lang, cp));
        }
    }
    langs.extend([(0x0409, 0x04B0), (0x0409, 0x04E4), (0x0000, 0x04B0)]);

    for (lang, cp) in langs {
        if info.product_name.is_empty() {
            let q = format!(r"\StringFileInfo\{lang:04x}{cp:04x}\ProductName");
            if let Some(v) = query_version_string(&buf, &q) {
                info.product_name = v;
            }
        }
        if info.file_version.is_empty() {
            let q = format!(r"\StringFileInfo\{lang:04x}{cp:04x}\FileVersion");
            if let Some(v) = query_version_string(&buf, &q) {
                info.file_version = v.replace(", ", ".");
            }
        }
        if !info.product_name.is_empty() && !info.file_version.is_empty() {
            break;
        }
    }

    if info.major_minor.is_none() && !info.file_version.is_empty() {
        info.major_minor = parse_major_minor(&info.file_version);
    }
    info
}

fn parse_major_minor(version: &str) -> Option<(u16, u16)> {
    let mut parts = version.split(['.', ',', ' ']).filter(|s| !s.is_empty());
    let major = parts.next()?.parse::<u16>().ok()?;
    let minor = parts.next()?.parse::<u16>().ok()?;
    Some((major, minor))
}

fn classify_reshade_bytes(dll: &str, bytes: &[u8], ver: &FileVersionInfo) -> ReshadeKind {
    if contains_ascii_icase(bytes, MARKER_OPTISCALER) {
        return ReshadeKind::Occupied {
            dll: dll.to_string(),
            tool: "OptiScaler".to_string(),
        };
    }

    let has_addon_marker = contains_bytes(bytes, MARKER_ADDON);
    let has_std_marker = contains_bytes(bytes, MARKER_STANDARD);
    let is_reshade = contains_str_icase(&ver.product_name, "ReShade")
        || (contains_ascii_icase(bytes, MARKER_RESHADE) && (has_addon_marker || has_std_marker));

    if !is_reshade {
        return ReshadeKind::Occupied {
            dll: dll.to_string(),
            tool: "其他工具".to_string(),
        };
    }

    let mut version = ver.file_version.clone();
    let mut major_minor = ver.major_minor;
    if major_minor.is_none() && sha256_hex(bytes) == RESHADE_SHA256 {
        major_minor = Some((6, 8));
        version = "6.8.0".to_string();
    }
    let version_label = if version.is_empty() {
        "未知版本".to_string()
    } else {
        version
    };

    match (has_addon_marker, has_std_marker) {
        (true, false) => match major_minor {
            Some(v) if v >= (6, 8) => ReshadeKind::Addon {
                dll: dll.to_string(),
                version: version_label,
            },
            None => ReshadeKind::UnknownReshade {
                dll: dll.into(),
                version: version_label,
            },
            _ => ReshadeKind::AddonTooOld {
                dll: dll.to_string(),
                version: version_label,
            },
        },
        (false, true) => ReshadeKind::Standard {
            dll: dll.into(),
            version: version_label,
        },
        _ => ReshadeKind::UnknownReshade {
            dll: dll.to_string(),
            version: version_label,
        },
    }
}

const WU: &str = "WuWa+";
const DL: &str = "DLSS5 PLUS";

#[derive(Default)]
struct Registry {
    wu: HashSet<String>,
    dl: HashSet<String>,
    pending: Vec<String>,
}

impl Registry {
    fn read(dir: &Path) -> Self {
        let mut r = Self::default();
        for (name, file) in [
            (WU, ".wuwa_gfx_state/pending_journal.json"),
            (DL, ".dlss5_backup/pending_journal.txt"),
        ] {
            if dir.join(file).exists() {
                r.pending.push(name.into());
            }
        }
        if let Ok(bytes) = fs::read(dir.join(".wuwa_gfx_state/installed_state.json")) {
            if let Ok(doc) = serde_json::from_slice::<Value>(&bytes) {
                for f in doc["managed_files"].as_array().into_iter().flatten() {
                    if f["target_root"] == "game_bin" {
                        if let Some(p) = f["relative_path"].as_str() {
                            r.wu.insert(
                                p.trim()
                                    .trim_start_matches(".\\")
                                    .trim_start_matches("./")
                                    .to_ascii_lowercase(),
                            );
                        }
                    }
                }
            }
        }
        if let Ok(bytes) = fs::read(dir.join(".dlss5_backup/manifest.txt")) {
            let text = decode_ini_bytes(&bytes);
            for (k, v) in text
                .trim_start_matches('\u{feff}')
                .lines()
                .filter_map(|l| l.split_once('='))
            {
                if matches!(
                    k.trim().to_ascii_uppercase().as_str(),
                    "RESHADE_HOOK" | "CREATED"
                ) {
                    for file in v.split([',', ';', '|']) {
                        if let Some(name) = Path::new(file.trim().trim_matches('"')).file_name() {
                            r.dl.insert(name.to_string_lossy().to_ascii_lowercase());
                        }
                    }
                }
            }
        }
        r
    }
    fn owners(&self, dll: &str) -> Vec<String> {
        let key = dll.to_ascii_lowercase();
        [(WU, &self.wu), (DL, &self.dl)]
            .into_iter()
            .filter(|(_, set)| set.contains(&key))
            .map(|(name, _)| name.to_string())
            .collect()
    }
}

fn loads_reshade(dir: &Path) -> bool {
    let Ok(bytes) = fs::read(dir.join("OptiScaler.ini")) else {
        return false;
    };
    let mut plugins = false;
    for l in decode_ini_bytes(&bytes).lines() {
        let l = l.split([';', '#']).next().unwrap_or("").trim();
        if l.starts_with('[') {
            plugins = l.eq_ignore_ascii_case("[Plugins]");
        } else if plugins {
            if let Some((k, v)) = l.split_once('=') {
                if k.trim().eq_ignore_ascii_case("LoadReshade") {
                    return v.trim().eq_ignore_ascii_case("true");
                }
            }
        }
    }
    false
}

struct Scan {
    kind: ReshadeKind,
    entry: String,
    duplicates: Vec<String>,
    owners: Vec<String>,
    pending: Vec<String>,
}

fn detect_reshade(dir: &Path) -> Result<Scan, String> {
    let reg = Registry::read(dir);
    let mut active = Vec::new();
    let mut occupied = None;
    let mut opti = false;
    for dll in CANDIDATE_DLLS {
        let path = dir.join(dll);
        if !path.is_file() || (dll == "ReShade64.dll" && !(opti && loads_reshade(dir))) {
            continue;
        }
        let meta = fs::metadata(&path).map_err(|e| friendly_read_err(&e))?;
        let kind = if meta.len() > MAX_SCAN_BYTES {
            ReshadeKind::Occupied {
                dll: dll.into(),
                tool: "其他工具".into(),
            }
        } else {
            let bytes = fs::read(&path).map_err(|e| friendly_read_err(&e))?;
            classify_reshade_bytes(dll, &bytes, &read_pe_version_info(&path))
        };
        if let ReshadeKind::Occupied { tool, .. } = &kind {
            opti |= tool == "OptiScaler";
            if dll == "dxgi.dll" {
                occupied = Some(kind);
            }
        } else {
            active.push((dll, kind));
        }
    }
    let (entry, kind) = if active.is_empty() {
        let entry = if occupied.is_some() && !dir.join("d3d12.dll").exists() {
            "d3d12.dll"
        } else {
            "dxgi.dll"
        };
        (entry, occupied.unwrap_or(ReshadeKind::None))
    } else {
        let index = active
            .iter()
            .position(|(name, _)| !reg.owners(name).is_empty())
            .unwrap_or(0);
        active.remove(index)
    };
    Ok(Scan {
        kind,
        entry: entry.into(),
        duplicates: active.into_iter().map(|(name, _)| name.into()).collect(),
        owners: reg.owners(entry),
        pending: reg.pending,
    })
}

fn decode_ini_bytes(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let words: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .collect();
        return String::from_utf16_lossy(&words);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let words: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_be_bytes(c))
            .collect();
        return String::from_utf16_lossy(&words);
    }
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return utf8.to_string();
    }
    // GBK（代码页 936）容错
    let needed = unsafe { MultiByteToWideChar(936, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, None) };
    if needed > 0 {
        let mut wide = vec![0u16; needed as usize];
        let written = unsafe {
            MultiByteToWideChar(
                936,
                MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0),
                bytes,
                Some(&mut wide),
            )
        };
        if written > 0 {
            return String::from_utf16_lossy(&wide[..written as usize]);
        }
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn parse_reshade_ini(win64_dir: &Path, text: &str) -> IniInfo {
    let mut in_addon = false;
    let mut addon_dir = win64_dir.to_path_buf();
    let mut disabled_in_ini = false;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let sec = line[1..line.len() - 1].trim();
            in_addon = sec.eq_ignore_ascii_case("ADDON");
            continue;
        }
        if !in_addon {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        if key.eq_ignore_ascii_case("AddonPath") {
            let first = val
                .split(',')
                .map(|s| s.trim().trim_matches('"').trim())
                .find(|s| !s.is_empty());
            if let Some(entry) = first {
                let trimmed = entry
                    .trim_end_matches('*')
                    .trim_end_matches(['\\', '/'])
                    .trim();
                if !trimmed.is_empty() {
                    let p = Path::new(trimmed);
                    addon_dir = if p.is_absolute() {
                        clean_path(p)
                    } else {
                        clean_path(&win64_dir.join(p))
                    };
                } else {
                    addon_dir = win64_dir.to_path_buf();
                }
            } else {
                addon_dir = win64_dir.to_path_buf();
            }
        } else if key.eq_ignore_ascii_case("DisabledAddons") {
            for item in val.split(',') {
                let low = item.trim().trim_matches('"').trim().to_ascii_lowercase();
                if matches!(low.as_str(), "chaozhou" | "chaozhou@chaozhou.addon64") {
                    disabled_in_ini = true;
                }
            }
        }
    }

    IniInfo {
        addon_dir,
        disabled_in_ini,
    }
}

fn read_ini_info(win64_dir: &Path) -> IniInfo {
    let ini_path = win64_dir.join("ReShade.ini");
    match fs::read(&ini_path) {
        Ok(bytes) => {
            let text = decode_ini_bytes(&bytes);
            parse_reshade_ini(win64_dir, &text)
        }
        Err(_) => IniInfo {
            addon_dir: win64_dir.to_path_buf(),
            disabled_in_ini: false,
        },
    }
}

fn record_path(data_dir: &Path) -> PathBuf {
    data_dir.join(RECORD_FILE)
}

fn load_record(data_dir: &Path) -> Result<Option<InstallRecord>, String> {
    let path = record_path(data_dir);
    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(friendly_read_err(&e)),
    };
    let rec = serde_json::from_slice::<InstallRecord>(&bytes)
        .map_err(|_| "插件安装记录已损坏，无法读取".to_string())?;
    Ok(Some(rec))
}

fn save_record(data_dir: &Path, rec: &InstallRecord) -> Result<(), String> {
    fs::create_dir_all(data_dir).map_err(|e| friendly_write_err(&e))?;
    let bytes = serde_json::to_vec_pretty(rec).map_err(|_| "写入插件安装记录失败".to_string())?;
    write_atomic_bytes(&record_path(data_dir), &bytes)
}

fn compute_plan(scan: &Scan, addon: &AddonState, disabled: bool) -> PlanAction {
    if !scan.pending.is_empty() {
        return PlanAction::Blocked {
            reason: scan.pending.join("、"),
        };
    }
    match &scan.kind {
        ReshadeKind::None => PlanAction::InstallBoth,
        ReshadeKind::Occupied { .. } if scan.entry == "d3d12.dll" => PlanAction::InstallBoth,
        ReshadeKind::Occupied { .. } | ReshadeKind::UnknownReshade { .. } => PlanAction::Replace,
        ReshadeKind::Standard { .. } | ReshadeKind::AddonTooOld { .. } => {
            PlanAction::UpgradeAndInstall
        }
        ReshadeKind::Addon { .. }
            if disabled && *addon == AddonState::Ready && scan.duplicates.is_empty() =>
        {
            PlanAction::Enable
        }
        ReshadeKind::Addon { .. }
            if *addon == AddonState::Outdated && scan.duplicates.is_empty() =>
        {
            PlanAction::UpdateAddon
        }
        _ => PlanAction::InstallAddonOnly,
    }
}

fn rejected(dir: &Path, kind: &ReshadeKind) -> bool {
    let ReshadeKind::Addon { version, .. } = kind else {
        return false;
    };
    if !parse_major_minor(version).is_some_and(|v| v > (6, 8)) {
        return false;
    }
    let Ok(bytes) = fs::read(dir.join("ReShade.log")) else {
        return false;
    };
    let mut last_failed = false;
    for line in decode_ini_bytes(&bytes).lines() {
        if contains_str_icase(line, "Failed to load add-on from")
            && contains_str_icase(line, ADDON_FILE)
        {
            last_failed = true;
        } else if contains_str_icase(line, r#"Registered add-on "ChaoZhou""#) {
            last_failed = false;
        }
    }
    last_failed
}

/// 检测指定游戏目录的 ReShade 与潮轴插件状态
pub fn inspect_game(data_dir: &Path, game_dir: &Path) -> Result<InspectReport, String> {
    let (resolved_dir, win64_dir) =
        resolve_game_dir(game_dir).ok_or_else(|| "未在该目录下找到鸣潮主程序".to_string())?;
    let scan = detect_reshade(&win64_dir)?;
    let ini = read_ini_info(&win64_dir);
    let addon_path = ini.addon_dir.join(ADDON_FILE);
    let bundled_addon_sha = sha256_hex(ADDON_DLL);
    let bundled_addon_version = BUNDLED_ADDON_VERSION.to_string();
    let rec = load_record(data_dir).ok().flatten();
    let matched_rec = rec
        .as_ref()
        .filter(|r| path_key(&r.game_dir) == path_key(&resolved_dir));
    let (addon, installed_addon_version) = if !addon_path.is_file() {
        (AddonState::NotInstalled, None)
    } else {
        let cur_sha = sha256_file(&addon_path)?;
        let rec_ver = matched_rec
            .filter(|r| r.addon_sha256 == cur_sha)
            .and_then(|r| r.addon_version.clone());
        if cur_sha == bundled_addon_sha {
            let ver = rec_ver
                .filter(|v| compare_semver(v, &bundled_addon_version) != Ordering::Less)
                .unwrap_or_else(|| bundled_addon_version.clone());
            (AddonState::Ready, Some(ver))
        } else {
            (AddonState::Outdated, rec_ver)
        }
    };
    let has_record = matched_rec.is_some();
    let can_uninstall = has_record || matches!(addon, AddonState::Ready);
    let has_reshade_config = has_reshade_config(&win64_dir);
    let will_remove_reshade = matched_rec.is_some_and(will_remove_owned_reshade);
    let action = compute_plan(&scan, &addon, ini.disabled_in_ini);
    let owned = matched_rec
        .and_then(|r| r.reshade_path.as_ref())
        .is_some_and(|p| {
            name_eq(p, &scan.entry) && sha256_file(p).is_ok_and(|hash| hash == RESHADE_SHA256)
        });
    let rejected = addon == AddonState::Ready && rejected(&win64_dir, &scan.kind);

    Ok(InspectReport {
        game_dir: resolved_dir,
        win64_dir,
        addon_dir: ini.addon_dir,
        reshade: scan.kind,
        entry: scan.entry,
        owners: scan.owners,
        duplicates: scan.duplicates,
        pending: scan.pending,
        owned,
        rejected,
        addon,
        installed_addon_version,
        bundled_addon_version,
        disabled_in_ini: ini.disabled_in_ini,
        action,
        has_record,
        can_uninstall,
        will_remove_reshade,
        has_reshade_config,
    })
}

fn ensure_game_closed(game_running: bool) -> Result<(), String> {
    if game_running {
        Err("请先退出鸣潮后再操作".into())
    } else {
        Ok(())
    }
}

fn matching_record(data_dir: &Path, game_dir: &Path) -> Result<Option<InstallRecord>, String> {
    let target_key = path_key(game_dir);
    Ok(load_record(data_dir)?.filter(|r| path_key(&r.game_dir) == target_key))
}

fn ensure_addon_dir(dir: &Path) -> Result<(), String> {
    if !dir.is_dir() {
        fs::create_dir_all(dir).map_err(|e| friendly_write_err(&e))?;
    }
    Ok(())
}

// 用等长 ASCII 投影定位分隔符，原始字节直接拷回，避免重编码其他工具的设置。
fn enabled_ini(bytes: &[u8]) -> Vec<u8> {
    let (start, width, offset) = if bytes.starts_with(&[255, 254]) {
        (2, 2, 0)
    } else if bytes.starts_with(&[254, 255]) {
        (2, 2, 1)
    } else {
        (
            if bytes.starts_with(&[239, 187, 191]) {
                3
            } else {
                0
            },
            1,
            0,
        )
    };
    let text: String = bytes[start..]
        .chunks_exact(width)
        .map(|v| {
            if v[offset].is_ascii() && (width == 1 || v[1 - offset] == 0) {
                v[offset] as char
            } else {
                '?'
            }
        })
        .collect();
    let mut out = bytes[..start].to_vec();
    let mut at = start;
    let mut section = false;
    for line in text.split_inclusive('\n') {
        let raw = &bytes[at..at + line.len() * width];
        at += raw.len();
        if line.trim().starts_with('[') {
            section = line.trim().eq_ignore_ascii_case("[ADDON]");
        }
        if section {
            if let Some((k, v)) = line.split_once('=') {
                if k.trim().eq_ignore_ascii_case("DisabledAddons") {
                    let mut pos = k.len() + 1;
                    let value = v.trim_end_matches(['\r', '\n']);
                    out.extend_from_slice(&raw[..pos * width]);
                    let mut kept = false;
                    for item in value.split(',') {
                        let key = item.trim().trim_matches('"').trim().to_ascii_lowercase();
                        if !matches!(key.as_str(), "chaozhou" | "chaozhou@chaozhou.addon64") {
                            out.extend_from_slice(
                                &raw[(pos - usize::from(kept)) * width..(pos + item.len()) * width],
                            );
                            kept = true;
                        }
                        pos += item.len() + 1;
                    }
                    out.extend_from_slice(&raw[(pos - 1) * width..]);
                    continue;
                }
            }
        }
        out.extend_from_slice(raw);
    }
    out.extend_from_slice(&bytes[at..]);
    out
}

#[derive(Default)]
struct Changes(Vec<(PathBuf, Option<Vec<u8>>)>);
impl Changes {
    fn change(&mut self, path: &Path, next: Option<&[u8]>) -> Result<(), String> {
        let old = match fs::read(path) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(friendly_read_err(&e)),
        };
        if old.as_deref() == next {
            return Ok(());
        }
        if let Some(bytes) = next {
            write_atomic_bytes(path, bytes)?;
        } else {
            remove_file_checked(path)?;
        }
        self.0.push((path.into(), old));
        Ok(())
    }
    fn backup(&mut self, path: &Path) -> Result<(PathBuf, String), String> {
        let bytes = fs::read(path).map_err(|e| friendly_read_err(&e))?;
        let sha = sha256_hex(&bytes);
        for n in 1..=999u32 {
            let dest = backup_path_n(path, n);
            match fs::File::create_new(&dest) {
                Ok(mut file) => {
                    self.0.push((dest.clone(), None));
                    file.write_all(&bytes)
                        .and_then(|_| file.sync_all())
                        .map_err(|e| friendly_write_err(&e))?;
                    return Ok((dest, sha));
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    if sha256_file(&dest).is_ok_and(|existing| existing == sha) {
                        return Ok((dest, sha));
                    }
                }
                Err(e) => return Err(friendly_write_err(&e)),
            }
        }
        Err("备份文件数量过多，请先清理 .chaozhou-bak 备份后重试".into())
    }
    fn commit(mut self) {
        self.0.clear();
    }
}
impl Drop for Changes {
    fn drop(&mut self) {
        for (path, old) in self.0.iter().rev() {
            restore_optional(path, old);
        }
    }
}
fn backup_path_n(path: &Path, n: u32) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    if n == 1 {
        name.push(".chaozhou-bak");
    } else {
        name.push(format!(".chaozhou-bak{n}"));
    }
    name.into()
}

#[cfg(test)]
fn install_plugin(data: &Path, game: &Path, running: bool) -> Result<OpOutcome, String> {
    apply_plugin(data, game, running, false, false)
}

pub fn apply_plugin(
    data: &Path,
    game: &Path,
    running: bool,
    confirmed: bool,
    downgrade: bool,
) -> Result<OpOutcome, String> {
    ensure_game_closed(running)?;
    let report = inspect_game(data, game)?;
    apply_report(data, &report, confirmed, downgrade)
}

fn apply_report(
    data: &Path,
    r: &InspectReport,
    confirmed: bool,
    downgrade: bool,
) -> Result<OpOutcome, String> {
    if let PlanAction::Blocked { reason } = &r.action {
        return Err(reason.clone());
    }
    if (downgrade || r.action == PlanAction::Replace) && !confirmed || downgrade && !r.rejected {
        return Err("ReShade 状态变化，请重新检测".into());
    }
    let mut tx = Changes::default();
    let dir = &r.win64_dir;
    let addon = r.addon_dir.join(ADDON_FILE);
    let mut rec = matching_record(data, &r.game_dir)?.unwrap_or_else(|| InstallRecord {
        game_dir: r.game_dir.clone(),
        win64_dir: dir.clone(),
        mode: "addon_only".into(),
        addon_path: addon.clone(),
        addon_sha256: String::new(),
        addon_version: None,
        reshade_path: None,
        reshade_sha256: None,
        backup_path: None,
        backup_sha256: None,
        license_path: None,
        renamed: vec![],
    });
    if r.action == PlanAction::Enable && !downgrade {
        let ini = dir.join("ReShade.ini");
        let bytes = fs::read(&ini).map_err(|e| friendly_read_err(&e))?;
        tx.change(&ini, Some(&enabled_ini(&bytes)))?;
    } else {
        for name in &r.duplicates {
            let path = dir.join(name);
            let (bak_path, sha) = tx.backup(&path)?;
            tx.change(&path, None)?;
            rec.renamed.push(RenamedEntry {
                name: name.clone(),
                sha256: sha,
                backup_path: Some(bak_path),
            });
        }
        if downgrade
            || matches!(
                r.action,
                PlanAction::Replace | PlanAction::UpgradeAndInstall | PlanAction::InstallBoth
            )
        {
            verify_bundled_reshade()?;
            let path = dir.join(&r.entry);
            if r.action == PlanAction::InstallBoth {
                if path.exists() {
                    return Err("ReShade 状态变化，请重新检测".into());
                }
                rec.mode = "installed_both".into();
            } else {
                let (bak_path, sha) = tx.backup(&path)?;
                rec.backup_sha256 = Some(sha);
                rec.backup_path = Some(bak_path);
                rec.mode = "replaced_standard".into();
            }
            tx.change(&path, Some(RESHADE_DLL))?;
            rec.reshade_path = Some(path);
            rec.reshade_sha256 = Some(RESHADE_SHA256.into());
            let license = dir.join(LICENSE_FILE);
            if !license.exists() {
                tx.change(&license, Some(RESHADE_LICENSE))?;
                rec.license_path = Some(license);
            }
        }
        ensure_addon_dir(&r.addon_dir)?;
        if r.addon != AddonState::Ready {
            tx.change(&addon, Some(ADDON_DLL))?;
            rec.addon_version = Some(BUNDLED_ADDON_VERSION.into());
        } else {
            rec.addon_version = r.installed_addon_version.clone();
        }
        rec.addon_path = addon;
        rec.addon_sha256 = sha256_file(&rec.addon_path)?;
        save_record(data, &rec)?;
    }
    tx.commit();
    Ok(OpOutcome {
        mode: rec.mode,
        message: "已安装潮轴插件".into(),
        notes: vec![],
        report: inspect_game(data, &r.game_dir).ok(),
    })
}

pub fn update_plugin(data: &Path, game: &Path, running: bool) -> Result<OpOutcome, String> {
    ensure_game_closed(running)?;
    let r = inspect_game(data, game)?;
    if r.action != PlanAction::UpdateAddon {
        return Err("ReShade 状态变化，请重新检测".into());
    }
    apply_report(data, &r, false, false)
}

pub fn auto_update(data: &Path, running: bool) -> Result<(), String> {
    if running {
        return Ok(());
    }
    let Some(rec) = load_record(data)? else {
        return Ok(());
    };
    let r = inspect_game(data, &rec.game_dir)?;
    if r.action == PlanAction::UpdateAddon {
        apply_report(data, &r, false, false)?;
    }
    Ok(())
}

fn has_reshade_config(win64_dir: &Path) -> bool {
    RESHADE_CONFIG_FILES
        .iter()
        .any(|name| win64_dir.join(name).is_file())
}

fn in_use(dir: &Path, shaders: bool, ignore: Option<&Path>) -> bool {
    let ignore_key = ignore.map(path_key);
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => return e.kind() != io::ErrorKind::NotFound,
    };
    for entry in entries {
        let Ok(entry) = entry else { return true };
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            return true;
        };
        if shaders {
            if !kind.is_dir() || in_use(&path, true, None) {
                return true;
            }
        } else if !kind.is_dir()
            && path.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("addon64") || ext.eq_ignore_ascii_case("addon")
            })
            && ignore_key.as_deref() != Some(path_key(&path).as_str())
        {
            return true;
        }
    }
    false
}

fn is_reshade_shared(dir: &Path, rs: &Path, rec: &InstallRecord, reg: &Registry) -> bool {
    let name = rs.file_name().unwrap_or_default().to_string_lossy();
    let current = read_ini_info(dir).addon_dir;
    !reg.owners(&name).is_empty()
        || in_use(dir, false, Some(&rec.addon_path))
        || in_use(&current, false, Some(&rec.addon_path))
        || rec
            .addon_path
            .parent()
            .is_some_and(|p| in_use(p, false, Some(&rec.addon_path)))
        || in_use(&dir.join("reshade-shaders"), true, None)
}

fn will_remove_owned_reshade(rec: &InstallRecord) -> bool {
    if rec.mode != "installed_both" {
        return false;
    }
    let Some(rs) = &rec.reshade_path else {
        return false;
    };
    let reg = Registry::read(&rec.win64_dir);
    reg.pending.is_empty()
        && !is_reshade_shared(&rec.win64_dir, rs, rec, &reg)
        && rs.is_file()
        && sha256_file(rs).ok().as_deref() == rec.reshade_sha256.as_deref()
}

fn remove_owned(
    tx: &mut Changes,
    rec: &InstallRecord,
    notes: &mut Vec<String>,
    clean_reshade_config: bool,
) -> Result<(), String> {
    let dir = &rec.win64_dir;
    let reg = Registry::read(dir);
    if !reg.pending.is_empty() {
        return Err(reg.pending.join("、"));
    }
    if rec.addon_path.is_file() {
        tx.change(&rec.addon_path, None)?;
    }
    let Some(rs) = &rec.reshade_path else {
        return Ok(());
    };
    if is_reshade_shared(dir, rs, rec, &reg) {
        return Ok(());
    }
    if !rs.is_file() || Some(sha256_file(rs)?) != rec.reshade_sha256 {
        notes.push("ReShade 文件或备份已被改动，已保留现有文件".into());
        return Ok(());
    }
    let mut removed_reshade = false;
    match rec.mode.as_str() {
        "replaced_standard" => {
            let Some(bak) = &rec.backup_path else {
                return Ok(());
            };
            if !bak.is_file() || Some(sha256_file(bak)?) != rec.backup_sha256 {
                notes.push("ReShade 文件或备份已被改动，已保留现有文件".into());
                return Ok(());
            }
            tx.change(rs, Some(&fs::read(bak).map_err(|e| friendly_read_err(&e))?))?;
            tx.change(bak, None)?;
        }
        "installed_both" => {
            tx.change(rs, None)?;
            removed_reshade = true;
        }
        _ => return Ok(()),
    }
    if let Some(lic) = &rec.license_path {
        if fs::read(lic).is_ok_and(|b| b == RESHADE_LICENSE) {
            tx.change(lic, None)?;
        }
    }
    for entry in &rec.renamed {
        if !CANDIDATE_DLLS
            .iter()
            .any(|c| c.eq_ignore_ascii_case(&entry.name))
        {
            continue;
        }
        let path = dir.join(&entry.name);
        let bak = entry
            .backup_path
            .clone()
            .unwrap_or_else(|| backup_path_n(&path, 1));
        if !path.exists() && bak.is_file() && sha256_file(&bak)? == entry.sha256 {
            tx.change(
                &path,
                Some(&fs::read(&bak).map_err(|e| friendly_read_err(&e))?),
            )?;
            tx.change(&bak, None)?;
        }
    }
    if removed_reshade && clean_reshade_config {
        for name in RESHADE_CONFIG_FILES {
            let cfg = dir.join(name);
            if cfg.is_file() {
                tx.change(&cfg, None)?;
            }
        }
    }
    Ok(())
}
#[cfg(test)]
pub fn uninstall_plugin(
    data_dir: &Path,
    game_dir: Option<&Path>,
    game_running: bool,
) -> Result<OpOutcome, String> {
    uninstall_plugin_opts(data_dir, game_dir, game_running, false)
}

pub fn uninstall_plugin_opts(
    data_dir: &Path,
    game_dir: Option<&Path>,
    game_running: bool,
    clean_reshade_config: bool,
) -> Result<OpOutcome, String> {
    ensure_game_closed(game_running)?;
    let bundled_addon_sha = sha256_hex(ADDON_DLL);
    let stored = load_record(data_dir)?;

    let (active_rec, target_dir) = match game_dir {
        Some(gd) => {
            let resolved = resolve_game_dir(gd)
                .map(|(d, _)| d)
                .unwrap_or_else(|| clean_path(gd));
            let matched = stored.filter(|r| path_key(&r.game_dir) == path_key(&resolved));
            (matched, Some(resolved))
        }
        None => {
            let Some(rec) = stored else {
                return Err("未找到插件安装记录".into());
            };
            let dir = rec.game_dir.clone();
            (Some(rec), Some(dir))
        }
    };

    let mut notes = Vec::new();
    let mode = if let Some(rec) = active_rec {
        let mut tx = Changes::default();
        remove_owned(&mut tx, &rec, &mut notes, clean_reshade_config)?;
        remove_file_checked(&record_path(data_dir))?;
        tx.commit();
        rec.mode
    } else {
        let dir = target_dir
            .as_deref()
            .ok_or_else(|| "未指定鸣潮游戏目录".to_string())?;
        let (_, win64_dir) =
            resolve_game_dir(dir).ok_or_else(|| "未在该目录下找到鸣潮主程序".to_string())?;
        if !Registry::read(&win64_dir).pending.is_empty() {
            return Err("ReShade 状态变化，请重新检测".into());
        }
        let ini = read_ini_info(&win64_dir);
        let addon_path = ini.addon_dir.join(ADDON_FILE);
        if !addon_path.is_file() {
            return Err("未找到可卸载的潮轴插件".into());
        }
        if sha256_file(&addon_path)? == bundled_addon_sha {
            remove_file_checked(&addon_path)?;
        } else {
            return Err("无安装记录且 chaozhou.addon64 与当前内置版本不一致，已保留未删除".into());
        }
        "addon_only".to_string()
    };

    let after = target_dir
        .as_deref()
        .and_then(|d| inspect_game(data_dir, d).ok());
    Ok(OpOutcome {
        mode,
        message: "已卸载潮轴插件".to_string(),
        notes,
        report: after,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempEnv {
        root: PathBuf,
        data: PathBuf,
        game: PathBuf,
        win64: PathBuf,
    }

    impl TempEnv {
        fn new(label: &str) -> Self {
            let seq = TEST_SEQ.fetch_add(1, Relaxed);
            let root = std::env::temp_dir().join(format!(
                "chaozhou-install-test-{label}-{}-{seq}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&root);
            let data = root.join("data");
            let game = root.join(GAME_DIR_NAME);
            let win64 = win64_of(&game);
            fs::create_dir_all(&data).unwrap();
            fs::create_dir_all(&win64).unwrap();
            fs::write(win64.join("Client-Win64-Shipping.exe"), b"fake-exe").unwrap();
            Self {
                root,
                data,
                game,
                win64,
            }
        }
    }

    impl Drop for TempEnv {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn register(env: &TempEnv, wu: bool, dl: bool) {
        if wu {
            fs::create_dir_all(env.win64.join(".wuwa_gfx_state")).unwrap();
            fs::write(
                env.win64.join(".wuwa_gfx_state/installed_state.json"),
                br#"{"managed_files":[{"target_root":"game_bin","relative_path":"DXGI.dll"}]}"#,
            )
            .unwrap();
        }
        if dl {
            fs::create_dir_all(env.win64.join(".dlss5_backup")).unwrap();
            fs::write(
                env.win64.join(".dlss5_backup/manifest.txt"),
                "RESHADE_HOOK=dxgi.dll\r\nCREATED=dxgi.dll\r\n",
            )
            .unwrap();
        }
    }

    #[test]
    fn b033_both_registrations() {
        let env = TempEnv::new("two-tools");
        register(&env, true, true);
        fs::write(env.win64.join("dxgi.dll"), RESHADE_DLL).unwrap();
        let report = inspect_game(&env.data, &env.game).unwrap();
        let s = serde_json::to_value(report).unwrap();
        assert_eq!(s["owners"], serde_json::json!(["WuWa+", "DLSS5 PLUS"]));
    }

    #[test]
    fn b034_registered_after_install() {
        let env = TempEnv::new("late");
        install_plugin(&env.data, &env.game, false).unwrap();
        register(&env, true, false);
        uninstall_plugin(&env.data, Some(&env.game), false).unwrap();
        assert!(
            env.win64.join("dxgi.dll").exists(),
            "shared dxgi.dll removed"
        );
    }

    #[test]
    fn b035_optiscaler_then_reshade() {
        let env = TempEnv::new("opti");
        fs::write(env.win64.join("dxgi.dll"), b"OptiScaler").unwrap();
        fs::write(env.win64.join("d3d12.dll"), RESHADE_DLL).unwrap();
        let report = inspect_game(&env.data, &env.game).unwrap();
        assert_eq!(report.action, PlanAction::InstallAddonOnly);
    }
    fn synthetic_standard_dll() -> Vec<u8> {
        let mut bytes = b"MZ-fake-reshade-standard-".to_vec();
        bytes.extend_from_slice(b"ReShade ");
        bytes.extend_from_slice(MARKER_STANDARD);
        bytes.extend_from_slice(b" tail-bytes-for-backup-check");
        bytes
    }

    fn leftover_tmps(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".tmp"))
            .collect()
    }

    #[test]
    fn sha256_vectors_and_bundled_assets_match() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(sha256_hex(RESHADE_DLL), RESHADE_SHA256);
        assert!(!ADDON_DLL.is_empty(), "内嵌 chaozhou.addon64 不可为空");
        let lic = std::str::from_utf8(RESHADE_LICENSE).expect("许可证应为有效 UTF-8");
        assert!(lic.contains("Patrick Mours"), "许可证必须包含原作者署名");
    }

    #[test]
    fn resolves_game_dir_from_all_levels_and_rejects_invalid() {
        let env = TempEnv::new("resolve");
        let expected_game = clean_path(&env.game);
        let expected_win64 = clean_path(&env.win64);

        for cand in [
            env.root.clone(),
            env.game.clone(),
            env.game.join("Client"),
            env.game.join("Client").join("Binaries"),
            env.win64.clone(),
        ] {
            let got = resolve_game_dir(&cand).unwrap_or_else(|| panic!("应识别目录: {cand:?}"));
            assert_eq!(got, (expected_game.clone(), expected_win64.clone()));
        }

        let empty = env.root.join("unrelated");
        fs::create_dir_all(&empty).unwrap();
        assert!(resolve_game_dir(&empty).is_none());
        assert!(resolve_game_dir(Path::new("")).is_none());
    }

    #[test]
    fn parses_uninstall_steam_and_epic_records() {
        let cands = parse_uninstall_candidates(
            Some(r#""D:\Games\Wuthering Waves\uninst.exe" /S"#),
            Some(r"E:\AltWW"),
        );
        assert_eq!(
            cands,
            vec![
                PathBuf::from(r"E:\AltWW"),
                PathBuf::from(r"D:\Games\Wuthering Waves")
            ]
        );
        let unquoted = parse_uninstall_candidates(Some(r"D:\My Games\WW\uninst.exe --quiet"), None);
        assert_eq!(unquoted, vec![PathBuf::from(r"D:\My Games\WW")]);

        let new_vdf = r#"
        "libraryfolders"
        {
            "0"
            {
                "path"      "C:\\Program Files (x86)\\Steam"
                "apps"
                {
                    "3513350"   "50000000000"
                }
            }
            "1"
            {
                "path"      "D:\\SteamLibrary"
            }
        }"#;
        assert_eq!(
            parse_steam_library_folders(new_vdf),
            vec![
                PathBuf::from(r"C:\Program Files (x86)\Steam"),
                PathBuf::from(r"D:\SteamLibrary")
            ]
        );

        let old_vdf = r#"
        "LibraryFolders"
        {
            "TimeNextStatsReport" "123456"
            "1" "E:\\OldSteamLib"
            "2" "F:\\Steam2"
        }"#;
        assert_eq!(
            parse_steam_library_folders(old_vdf),
            vec![
                PathBuf::from(r"E:\OldSteamLib"),
                PathBuf::from(r"F:\Steam2")
            ]
        );

        let acf = r#"
        "AppState"
        {
            "appid" "3513350"
            "installdir" "Wuthering Waves"
        }"#;
        assert_eq!(
            parse_steam_appmanifest_installdir(acf).as_deref(),
            Some("Wuthering Waves")
        );

        let epic_dat = r#"{
            "InstallationList": [
                { "InstallLocation": "G:\\Epic\\OtherGame" },
                { "InstallLocation": "G:\\Epic\\WutheringWaves" }
            ]
        }"#;
        assert_eq!(
            parse_epic_launcher_installed(epic_dat),
            vec![
                PathBuf::from(r"G:\Epic\OtherGame"),
                PathBuf::from(r"G:\Epic\WutheringWaves")
            ]
        );

        let epic_item = r#"{ "InstallLocation": "H:\\EpicGames\\WW" }"#;
        assert_eq!(
            parse_epic_manifest_item(epic_item),
            Some(PathBuf::from(r"H:\EpicGames\WW"))
        );
    }

    #[test]
    fn inspects_all_reshade_variants_and_ini_options() {
        let env = TempEnv::new("inspect");

        // 1. 无 ReShade
        let r0 = inspect_game(&env.data, &env.game).unwrap();
        assert_eq!(r0.reshade, ReshadeKind::None);
        assert_eq!(r0.addon, AddonState::NotInstalled);
        assert_eq!(r0.action, PlanAction::InstallBoth);

        // 2. 真 6.8.0 插件版
        fs::write(env.win64.join("dxgi.dll"), RESHADE_DLL).unwrap();
        let r1 = inspect_game(&env.data, &env.game).unwrap();
        assert!(matches!(r1.reshade, ReshadeKind::Addon { ref dll, .. } if dll == "dxgi.dll"));
        assert_eq!(r1.action, PlanAction::InstallAddonOnly);

        // 3. 普通版（单字节标记）
        fs::write(env.win64.join("dxgi.dll"), synthetic_standard_dll()).unwrap();
        let r2 = inspect_game(&env.data, &env.game).unwrap();
        assert!(matches!(r2.reshade, ReshadeKind::Standard { ref dll, .. } if dll == "dxgi.dll"));
        assert_eq!(r2.action, PlanAction::UpgradeAndInstall);

        // 4. 两标记同在 -> UnknownReshade
        let mut both = b"ReShade ".to_vec();
        both.extend_from_slice(MARKER_ADDON);
        both.push(b' ');
        both.extend_from_slice(MARKER_STANDARD);
        fs::write(env.win64.join("dxgi.dll"), both).unwrap();
        let r3 = inspect_game(&env.data, &env.game).unwrap();
        assert!(matches!(r3.reshade, ReshadeKind::UnknownReshade { .. }));
        assert!(matches!(r3.action, PlanAction::Replace));

        // 4b. 两标记同缺（有 ProductName=ReShade）-> UnknownReshade
        let ver_reshade = FileVersionInfo {
            product_name: "ReShade".into(),
            file_version: "6.8.0".into(),
            major_minor: Some((6, 8)),
        };
        assert!(matches!(
            classify_reshade_bytes("dxgi.dll", b"no-markers", &ver_reshade),
            ReshadeKind::UnknownReshade { .. }
        ));

        // 4c. 插件版但版本过旧 -> AddonTooOld
        let ver_old = FileVersionInfo {
            product_name: "ReShade".into(),
            file_version: "6.7.3".into(),
            major_minor: Some((6, 7)),
        };
        assert!(matches!(
            classify_reshade_bytes("dxgi.dll", MARKER_ADDON, &ver_old),
            ReshadeKind::AddonTooOld { .. }
        ));

        // 5. OptiScaler 占用
        fs::write(env.win64.join("dxgi.dll"), b"binary optiscaler proxy").unwrap();
        let r4 = inspect_game(&env.data, &env.game).unwrap();
        assert!(matches!(
            r4.reshade,
            ReshadeKind::Occupied { ref tool, .. } if tool == "OptiScaler"
        ));
        assert!(matches!(r4.action, PlanAction::InstallBoth));

        // 6. 非 ReShade 其他 DLL 占用
        fs::write(env.win64.join("dxgi.dll"), b"completely-unknown-dll").unwrap();
        let r5 = inspect_game(&env.data, &env.game).unwrap();
        assert!(matches!(
            r5.reshade,
            ReshadeKind::Occupied { ref tool, .. } if tool == "其他工具"
        ));
        assert!(matches!(r5.action, PlanAction::InstallBoth));

        // ReShade.ini AddonPath（相对/绝对/逗号）与 DisabledAddons
        let rel = parse_reshade_ini(
            &env.win64,
            "[ADDON]\nAddonPath=.\\addons\\*,D:\\Ignored\nDisabledAddons=foo@other.addon64, ChaoZhou@chaozhou.addon64\n",
        );
        assert_eq!(rel.addon_dir, env.win64.join("addons"));
        assert!(rel.disabled_in_ini);

        let abs = parse_reshade_ini(
            &env.win64,
            "[GENERAL]\nFoo=Bar\n[ADDON]\nAddonPath=C:\\CustomAddons\nDisabledAddons=chaozhou\n",
        );
        assert_eq!(abs.addon_dir, PathBuf::from(r"C:\CustomAddons"));
        assert!(abs.disabled_in_ini);

        let enabled = parse_reshade_ini(&env.win64, "[ADDON]\nAddonPath=\nDisabledAddons=other\n");
        assert_eq!(enabled.addon_dir, env.win64);
        assert!(!enabled.disabled_in_ini);
    }

    #[test]
    fn install_update_and_uninstall_addon_only_flow() {
        let env = TempEnv::new("addon-only");
        fs::write(env.win64.join("dxgi.dll"), RESHADE_DLL).unwrap();

        let res = install_plugin(&env.data, &env.game, false).unwrap();
        assert_eq!(res.mode, "addon_only");
        let after = res.report.unwrap();
        assert_eq!(after.addon, AddonState::Ready);
        assert!(after.has_record && after.can_uninstall);
        assert_eq!(fs::read(env.win64.join(ADDON_FILE)).unwrap(), ADDON_DLL);

        // 模拟旧版插件 -> 检测为 Outdated -> update_plugin 更新回 Ready
        fs::write(env.win64.join(ADDON_FILE), b"old-addon-bytes").unwrap();
        let outdated = inspect_game(&env.data, &env.game).unwrap();
        assert_eq!(outdated.addon, AddonState::Outdated);
        assert_eq!(outdated.action, PlanAction::UpdateAddon);

        let upd = update_plugin(&env.data, &env.game, false).unwrap();
        assert_eq!(upd.report.unwrap().addon, AddonState::Ready);
        assert_eq!(fs::read(env.win64.join(ADDON_FILE)).unwrap(), ADDON_DLL);

        // 卸载仅删插件，保留原有 ReShade
        uninstall_plugin(&env.data, Some(&env.game), false).unwrap();
        assert!(!env.win64.join(ADDON_FILE).exists());
        assert!(env.win64.join("dxgi.dll").exists());
        assert!(!record_path(&env.data).exists());
    }

    #[test]
    fn upgrade_standard_install_and_uninstall_restores_exact_bytes() {
        let env = TempEnv::new("upgrade");
        let orig = synthetic_standard_dll();
        fs::write(env.win64.join("dxgi.dll"), &orig).unwrap();

        let res = install_plugin(&env.data, &env.game, false).unwrap();
        assert_eq!(res.mode, "replaced_standard");
        let after = res.report.unwrap();
        assert_eq!(after.addon, AddonState::Ready);
        assert!(matches!(after.reshade, ReshadeKind::Addon { .. }));
        assert_eq!(fs::read(env.win64.join("dxgi.dll")).unwrap(), RESHADE_DLL);
        assert_eq!(
            fs::read(env.win64.join("dxgi.dll.chaozhou-bak")).unwrap(),
            orig
        );
        assert!(env.win64.join(LICENSE_FILE).exists());

        // 卸载精确还原原普通版字节并清掉备份与许可证
        uninstall_plugin(&env.data, Some(&env.game), false).unwrap();
        assert_eq!(fs::read(env.win64.join("dxgi.dll")).unwrap(), orig);
        assert!(!env.win64.join("dxgi.dll.chaozhou-bak").exists());
        assert!(!env.win64.join(ADDON_FILE).exists());
        assert!(!env.win64.join(LICENSE_FILE).exists());
        assert!(!record_path(&env.data).exists());
    }

    #[test]
    fn install_both_uninstall_clean_and_preserves_modified_dxgi() {
        let env = TempEnv::new("both");
        let res = install_plugin(&env.data, &env.game, false).unwrap();
        assert_eq!(res.mode, "installed_both");
        assert!(env.win64.join("dxgi.dll").exists());
        assert!(env.win64.join(ADDON_FILE).exists());
        assert!(env.win64.join(LICENSE_FILE).exists());

        // 模拟插件变旧 -> update_plugin 更新后仍保留 installed_both 记录，卸载可删净 dxgi.dll
        fs::write(env.win64.join(ADDON_FILE), b"older-addon").unwrap();
        let upd = update_plugin(&env.data, &env.game, false).unwrap();
        assert_eq!(upd.mode, "installed_both");
        assert_eq!(upd.report.unwrap().addon, AddonState::Ready);

        // 正常卸载全部删净
        uninstall_plugin(&env.data, Some(&env.game), false).unwrap();
        assert!(!env.win64.join("dxgi.dll").exists());
        assert!(!env.win64.join(ADDON_FILE).exists());
        assert!(!env.win64.join(LICENSE_FILE).exists());
        assert!(!record_path(&env.data).exists());

        // 重装后模拟用户自行替换 dxgi.dll，卸载必须保留用户的 dxgi.dll
        install_plugin(&env.data, &env.game, false).unwrap();
        fs::write(env.win64.join("dxgi.dll"), b"user-custom-dxgi").unwrap();
        let un = uninstall_plugin(&env.data, Some(&env.game), false).unwrap();
        assert_eq!(
            fs::read(env.win64.join("dxgi.dll")).unwrap(),
            b"user-custom-dxgi"
        );
        assert!(!env.win64.join(ADDON_FILE).exists());
        assert!(un.notes.iter().any(|n| n.contains("保留")));
    }

    #[test]
    fn rejects_operations_while_game_running_without_touching_files() {
        let env = TempEnv::new("running");
        let orig = synthetic_standard_dll();
        fs::write(env.win64.join("dxgi.dll"), &orig).unwrap();

        let err1 = install_plugin(&env.data, &env.game, true).unwrap_err();
        assert!(err1.contains("退出鸣潮"));
        let err2 = update_plugin(&env.data, &env.game, true).unwrap_err();
        assert!(err2.contains("退出鸣潮"));
        let err3 = uninstall_plugin(&env.data, Some(&env.game), true).unwrap_err();
        assert!(err3.contains("退出鸣潮"));

        assert_eq!(fs::read(env.win64.join("dxgi.dll")).unwrap(), orig);
        assert!(!env.win64.join(ADDON_FILE).exists());
        assert!(!record_path(&env.data).exists());
    }

    #[test]
    #[allow(clippy::permissions_set_readonly_false)]
    fn write_failure_rolls_back_and_leaves_no_tmp() {
        let env = TempEnv::new("rollback");
        let orig = synthetic_standard_dll();
        let dxgi = env.win64.join("dxgi.dll");
        fs::write(&dxgi, &orig).unwrap();

        // 把 chaozhou.addon64 设为只读，使升级在第 2 步写入失败并触发完整回滚
        let addon = env.win64.join(ADDON_FILE);
        fs::write(&addon, b"locked-addon").unwrap();
        let mut perms = fs::metadata(&addon).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&addon, perms).unwrap();

        let err = install_plugin(&env.data, &env.game, false).unwrap_err();
        assert!(!err.contains("os error"), "报错不可透出英文尾巴: {err}");
        assert_eq!(
            fs::read(&dxgi).unwrap(),
            orig,
            "失败后原 dxgi.dll 必须完好还原"
        );
        assert!(
            !env.win64.join("dxgi.dll.chaozhou-bak").exists(),
            "本轮新创建的备份必须回滚清理"
        );
        assert!(!env.win64.join(LICENSE_FILE).exists());
        assert!(!record_path(&env.data).exists());
        assert!(leftover_tmps(&env.win64).is_empty(), "失败后不可残留 .tmp");

        let mut perms = fs::metadata(&addon).unwrap().permissions();
        perms.set_readonly(false);
        fs::set_permissions(&addon, perms).unwrap();
    }

    #[test]
    fn compare_semver_handles_prefixes_and_numeric_order() {
        assert_eq!(compare_semver("v0.4.1", "0.4.1"), Ordering::Equal);
        assert_eq!(compare_semver("0.4.10", "0.4.2"), Ordering::Greater);
        assert_eq!(compare_semver("0.5.0", "0.4.99"), Ordering::Greater);
        assert_eq!(compare_semver("0.4.0", "v0.4.1"), Ordering::Less);
        assert_eq!(compare_semver("v0.4", "0.4.0"), Ordering::Equal);
        assert!(parse_semver("not-a-ver").is_none());
    }

    #[test]
    fn t_p3_detect_7_entries_7x_and_non_utf8_manifest() {
        for dll in [
            "dxgi.dll",
            "d3d12.dll",
            "d3d11.dll",
            "winmm.dll",
            "version.dll",
            "dinput8.dll",
        ] {
            let env = TempEnv::new(dll);
            fs::write(env.win64.join(dll), RESHADE_DLL).unwrap();
            let rep = inspect_game(&env.data, &env.game).unwrap();
            assert_eq!(rep.entry, dll);
            assert!(matches!(rep.reshade, ReshadeKind::Addon { dll: ref d, .. } if d == dll));
            assert_eq!(rep.action, PlanAction::InstallAddonOnly);
        }

        // ReShade64.dll 仅在 OptiScaler 在场且 LoadReshade=true（不分大小写）时算加载
        let env = TempEnv::new("rs64");
        fs::write(env.win64.join("ReShade64.dll"), RESHADE_DLL).unwrap();
        let r_no_opti = inspect_game(&env.data, &env.game).unwrap();
        assert_eq!(r_no_opti.reshade, ReshadeKind::None);
        assert_eq!(r_no_opti.entry, "dxgi.dll");

        fs::write(env.win64.join("dxgi.dll"), b"OptiScaler").unwrap();
        fs::write(
            env.win64.join("OptiScaler.ini"),
            "[plugins]\r\nloadreshade = false\r\n",
        )
        .unwrap();
        let r_false = inspect_game(&env.data, &env.game).unwrap();
        assert_eq!(r_false.entry, "d3d12.dll");
        assert!(matches!(r_false.reshade, ReshadeKind::Occupied { .. }));

        fs::write(
            env.win64.join("OptiScaler.ini"),
            "[plugins]\r\nloadreshade = TRUE\r\n",
        )
        .unwrap();
        let r_true = inspect_game(&env.data, &env.game).unwrap();
        assert_eq!(r_true.entry, "ReShade64.dll");
        assert_eq!(r_true.action, PlanAction::InstallAddonOnly);

        // 7.x 插件版算可用，不再误判过旧
        let ver_7x = FileVersionInfo {
            product_name: "ReShade".into(),
            file_version: "7.2.0".into(),
            major_minor: Some((7, 2)),
        };
        assert!(matches!(
            classify_reshade_bytes("dxgi.dll", MARKER_ADDON, &ver_7x),
            ReshadeKind::Addon { ref version, .. } if version == "7.2.0"
        ));

        // UTF-16LE BOM 与 GBK 的 DLSS5 PLUS manifest.txt 均能正确读取
        let env_u16 = TempEnv::new("dlss-u16");
        fs::create_dir_all(env_u16.win64.join(".dlss5_backup")).unwrap();
        let mut u16_bytes = vec![0xFFu8, 0xFE];
        for ch in "REM 中文备注\r\nRESHADE_HOOK=dxgi.dll\r\nCREATED=dxgi.dll\r\n".encode_utf16()
        {
            u16_bytes.extend_from_slice(&ch.to_le_bytes());
        }
        fs::write(env_u16.win64.join(".dlss5_backup/manifest.txt"), &u16_bytes).unwrap();
        fs::write(env_u16.win64.join("dxgi.dll"), RESHADE_DLL).unwrap();
        assert_eq!(
            inspect_game(&env_u16.data, &env_u16.game).unwrap().owners,
            vec!["DLSS5 PLUS"]
        );

        let env_gbk = TempEnv::new("dlss-gbk");
        fs::create_dir_all(env_gbk.win64.join(".dlss5_backup")).unwrap();
        let mut gbk_bytes = b"NOTE=".to_vec();
        gbk_bytes.extend_from_slice(&[0xD6, 0xD0, 0xCE, 0xC4]); // GBK "中文"
        gbk_bytes.extend_from_slice(b"\r\nRESHADE_HOOK=dxgi.dll\r\n");
        fs::write(env_gbk.win64.join(".dlss5_backup/manifest.txt"), &gbk_bytes).unwrap();
        fs::write(env_gbk.win64.join("dxgi.dll"), RESHADE_DLL).unwrap();
        assert_eq!(
            inspect_game(&env_gbk.data, &env_gbk.game).unwrap().owners,
            vec!["DLSS5 PLUS"]
        );
    }

    #[test]
    fn t_p3_plan_all_rows_and_exact_bytes() {
        // 1. 中断的安装 -> Blocked，绝不动文件
        for (marker, who) in [
            (".wuwa_gfx_state/pending_journal.json", "WuWa+"),
            (".dlss5_backup/pending_journal.txt", "DLSS5 PLUS"),
        ] {
            let env = TempEnv::new("pending");
            let mp = env.win64.join(marker);
            fs::create_dir_all(mp.parent().unwrap()).unwrap();
            fs::write(&mp, b"pending").unwrap();
            fs::write(env.win64.join("dxgi.dll"), RESHADE_DLL).unwrap();
            let rep = inspect_game(&env.data, &env.game).unwrap();
            assert_eq!(rep.action, PlanAction::Blocked { reason: who.into() });
            assert!(apply_plugin(&env.data, &env.game, false, true, false).is_err());
            assert_eq!(fs::read(env.win64.join("dxgi.dll")).unwrap(), RESHADE_DLL);
            assert!(!env.win64.join(ADDON_FILE).exists());
        }

        // 2a. 两份 ReShade，保留有登记的 d3d12.dll，另一份 dxgi.dll 改名备份
        let env_dup = TempEnv::new("dup-reg");
        let dup_dxgi = RESHADE_DLL.to_vec();
        let dup_d3d12 = RESHADE_DLL.to_vec();
        fs::write(env_dup.win64.join("dxgi.dll"), &dup_dxgi).unwrap();
        fs::write(env_dup.win64.join("d3d12.dll"), &dup_d3d12).unwrap();
        fs::create_dir_all(env_dup.win64.join(".wuwa_gfx_state")).unwrap();
        fs::write(
            env_dup.win64.join(".wuwa_gfx_state/installed_state.json"),
            br#"{"managed_files":[{"target_root":"game_bin","relative_path":"d3d12.dll"}]}"#,
        )
        .unwrap();
        let rep_dup = inspect_game(&env_dup.data, &env_dup.game).unwrap();
        assert_eq!(rep_dup.entry, "d3d12.dll");
        assert_eq!(rep_dup.duplicates, vec!["dxgi.dll"]);
        assert_eq!(rep_dup.owners, vec!["WuWa+"]);
        apply_plugin(&env_dup.data, &env_dup.game, false, false, false).unwrap();
        assert!(!env_dup.win64.join("dxgi.dll").exists());
        assert_eq!(
            fs::read(env_dup.win64.join("dxgi.dll.chaozhou-bak")).unwrap(),
            dup_dxgi
        );
        assert_eq!(
            fs::read(env_dup.win64.join("d3d12.dll")).unwrap(),
            dup_d3d12
        );
        assert_eq!(fs::read(env_dup.win64.join(ADDON_FILE)).unwrap(), ADDON_DLL);
        // 卸载保留有登记的 d3d12.dll 与备份
        uninstall_plugin(&env_dup.data, Some(&env_dup.game), false).unwrap();
        assert!(!env_dup.win64.join(ADDON_FILE).exists());
        assert_eq!(
            fs::read(env_dup.win64.join("d3d12.dll")).unwrap(),
            dup_d3d12
        );
        assert_eq!(
            fs::read(env_dup.win64.join("dxgi.dll.chaozhou-bak")).unwrap(),
            dup_dxgi
        );

        // 2b. 两份 ReShade 都没登记 -> 留 dxgi.dll，备份 d3d12.dll
        let env_dup2 = TempEnv::new("dup-none");
        fs::write(env_dup2.win64.join("dxgi.dll"), RESHADE_DLL).unwrap();
        fs::write(env_dup2.win64.join("d3d12.dll"), RESHADE_DLL).unwrap();
        let rep_dup2 = inspect_game(&env_dup2.data, &env_dup2.game).unwrap();
        assert_eq!(rep_dup2.entry, "dxgi.dll");
        assert_eq!(rep_dup2.duplicates, vec!["d3d12.dll"]);

        // 3. 认不出的 ReShade -> 必须两次确认（confirmed=true），卸载精确还原
        let env_unk = TempEnv::new("unknown");
        let mut unk = b"ReShade ".to_vec();
        unk.extend_from_slice(MARKER_ADDON);
        unk.extend_from_slice(MARKER_STANDARD);
        fs::write(env_unk.win64.join("dxgi.dll"), &unk).unwrap();
        let rep_unk = inspect_game(&env_unk.data, &env_unk.game).unwrap();
        assert_eq!(rep_unk.action, PlanAction::Replace);
        assert!(apply_plugin(&env_unk.data, &env_unk.game, false, false, false).is_err());
        assert_eq!(fs::read(env_unk.win64.join("dxgi.dll")).unwrap(), unk);
        apply_plugin(&env_unk.data, &env_unk.game, false, true, false).unwrap();
        assert_eq!(
            fs::read(env_unk.win64.join("dxgi.dll")).unwrap(),
            RESHADE_DLL
        );
        assert_eq!(
            fs::read(env_unk.win64.join("dxgi.dll.chaozhou-bak")).unwrap(),
            unk
        );
        uninstall_plugin(&env_unk.data, Some(&env_unk.game), false).unwrap();
        assert_eq!(fs::read(env_unk.win64.join("dxgi.dll")).unwrap(), unk);
        assert!(!env_unk.win64.join("dxgi.dll.chaozhou-bak").exists());

        // 4. OptiScaler 在 dxgi.dll、d3d12.dll 空着 -> 装到 d3d12.dll，不动 dxgi.dll
        let env_opti = TempEnv::new("opti-d3d12");
        let opti = b"OptiScaler proxy bytes";
        fs::write(env_opti.win64.join("dxgi.dll"), opti).unwrap();
        let rep_opti = inspect_game(&env_opti.data, &env_opti.game).unwrap();
        assert_eq!(rep_opti.entry, "d3d12.dll");
        assert_eq!(rep_opti.action, PlanAction::InstallBoth);
        apply_plugin(&env_opti.data, &env_opti.game, false, false, false).unwrap();
        assert_eq!(fs::read(env_opti.win64.join("dxgi.dll")).unwrap(), opti);
        assert_eq!(
            fs::read(env_opti.win64.join("d3d12.dll")).unwrap(),
            RESHADE_DLL
        );
        uninstall_plugin(&env_opti.data, Some(&env_opti.game), false).unwrap();
        assert_eq!(fs::read(env_opti.win64.join("dxgi.dll")).unwrap(), opti);
        assert!(!env_opti.win64.join("d3d12.dll").exists());

        // 5. dxgi.dll 与 d3d12.dll 都被占 -> Replace 需两次确认，卸载还原 dxgi.dll 且不动 d3d12.dll
        let env_both_occ = TempEnv::new("both-occ");
        let occ_dxgi = b"OptiScaler dxgi";
        let occ_d3d12 = b"other d3d12 tool";
        fs::write(env_both_occ.win64.join("dxgi.dll"), occ_dxgi).unwrap();
        fs::write(env_both_occ.win64.join("d3d12.dll"), occ_d3d12).unwrap();
        let rep_occ = inspect_game(&env_both_occ.data, &env_both_occ.game).unwrap();
        assert_eq!(rep_occ.entry, "dxgi.dll");
        assert_eq!(rep_occ.action, PlanAction::Replace);
        assert!(apply_plugin(&env_both_occ.data, &env_both_occ.game, false, false, false).is_err());
        assert_eq!(
            fs::read(env_both_occ.win64.join("dxgi.dll")).unwrap(),
            occ_dxgi
        );
        apply_plugin(&env_both_occ.data, &env_both_occ.game, false, true, false).unwrap();
        assert_eq!(
            fs::read(env_both_occ.win64.join("dxgi.dll")).unwrap(),
            RESHADE_DLL
        );
        assert_eq!(
            fs::read(env_both_occ.win64.join("d3d12.dll")).unwrap(),
            occ_d3d12
        );
        uninstall_plugin(&env_both_occ.data, Some(&env_both_occ.game), false).unwrap();
        assert_eq!(
            fs::read(env_both_occ.win64.join("dxgi.dll")).unwrap(),
            occ_dxgi
        );
        assert_eq!(
            fs::read(env_both_occ.win64.join("d3d12.dll")).unwrap(),
            occ_d3d12
        );
    }

    #[test]
    #[allow(clippy::permissions_set_readonly_false)]
    fn t_p3_backup_collision_reuse_and_numbered_suffixes() {
        // 不同内容 -> 依次用 .chaozhou-bak2 / .chaozhou-bak3，旧备份原样保留
        let env = TempEnv::new("bak-num");
        let orig = synthetic_standard_dll();
        let bak1 = b"existing-bak-1";
        let bak2 = b"existing-bak-2";
        fs::write(env.win64.join("dxgi.dll"), &orig).unwrap();
        fs::write(env.win64.join("dxgi.dll.chaozhou-bak"), bak1).unwrap();
        fs::write(env.win64.join("dxgi.dll.chaozhou-bak2"), bak2).unwrap();
        apply_plugin(&env.data, &env.game, false, false, false).unwrap();
        assert_eq!(
            fs::read(env.win64.join("dxgi.dll.chaozhou-bak")).unwrap(),
            bak1
        );
        assert_eq!(
            fs::read(env.win64.join("dxgi.dll.chaozhou-bak2")).unwrap(),
            bak2
        );
        assert_eq!(
            fs::read(env.win64.join("dxgi.dll.chaozhou-bak3")).unwrap(),
            orig
        );
        uninstall_plugin(&env.data, Some(&env.game), false).unwrap();
        assert_eq!(fs::read(env.win64.join("dxgi.dll")).unwrap(), orig);
        assert_eq!(
            fs::read(env.win64.join("dxgi.dll.chaozhou-bak")).unwrap(),
            bak1
        );
        assert_eq!(
            fs::read(env.win64.join("dxgi.dll.chaozhou-bak2")).unwrap(),
            bak2
        );
        assert!(!env.win64.join("dxgi.dll.chaozhou-bak3").exists());

        // 相同内容 -> 沿用已有备份，写入失败回滚时不删已有备份
        let env2 = TempEnv::new("bak-reuse");
        fs::write(env2.win64.join("dxgi.dll"), &orig).unwrap();
        fs::write(env2.win64.join("dxgi.dll.chaozhou-bak"), &orig).unwrap();
        let addon = env2.win64.join(ADDON_FILE);
        fs::write(&addon, b"locked").unwrap();
        let mut perms = fs::metadata(&addon).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&addon, perms).unwrap();
        assert!(apply_plugin(&env2.data, &env2.game, false, false, false).is_err());
        assert_eq!(
            fs::read(env2.win64.join("dxgi.dll.chaozhou-bak")).unwrap(),
            orig
        );
        assert!(!env2.win64.join("dxgi.dll.chaozhou-bak2").exists());
        assert_eq!(fs::read(env2.win64.join("dxgi.dll")).unwrap(), orig);
        let mut perms = fs::metadata(&addon).unwrap().permissions();
        perms.set_readonly(false);
        fs::set_permissions(&addon, perms).unwrap();
    }

    #[test]
    fn t_p3_uninstall_retains_reshade_and_reads_legacy_record() {
        let cases = ["wuwa", "dlss", "other_win64", "other_sub", "shader"];
        for case in cases {
            let env = TempEnv::new(case);
            let orig = synthetic_standard_dll();
            fs::write(env.win64.join("dxgi.dll"), &orig).unwrap();
            if case == "other_sub" {
                fs::create_dir_all(env.win64.join("custom_addons")).unwrap();
                fs::write(
                    env.win64.join("ReShade.ini"),
                    "[ADDON]\nAddonPath=.\\custom_addons\n",
                )
                .unwrap();
            }
            apply_plugin(&env.data, &env.game, false, false, false).unwrap();
            match case {
                "wuwa" => register(&env, true, false),
                "dlss" => register(&env, false, true),
                "other_win64" => fs::write(env.win64.join("other.addon64"), b"other").unwrap(),
                "other_sub" => {
                    fs::write(env.win64.join("custom_addons/other.addon"), b"other").unwrap()
                }
                "shader" => {
                    let sd = env.win64.join("reshade-shaders/Shaders");
                    fs::create_dir_all(&sd).unwrap();
                    fs::write(sd.join("test.fx"), b"fx").unwrap();
                }
                _ => unreachable!(),
            }
            uninstall_plugin(&env.data, Some(&env.game), false).unwrap();
            assert!(!env.win64.join(ADDON_FILE).exists(), "{case}: addon应已删");
            assert_eq!(
                fs::read(env.win64.join("dxgi.dll")).unwrap(),
                RESHADE_DLL,
                "{case}: ReShade应保留"
            );
            assert_eq!(
                fs::read(env.win64.join("dxgi.dll.chaozhou-bak")).unwrap(),
                orig,
                "{case}: 备份应保留"
            );
        }

        // 旧版记录（含旧元组 renamed 与多余 addon_backup 字段）照样读得出、卸得掉
        let env_leg = TempEnv::new("legacy-rec");
        let dup_bytes = b"legacy-d3d12";
        let dup_sha = sha256_hex(dup_bytes);
        fs::write(env_leg.win64.join("dxgi.dll"), RESHADE_DLL).unwrap();
        fs::write(env_leg.win64.join("d3d12.dll.chaozhou-bak"), dup_bytes).unwrap();
        fs::write(env_leg.win64.join(ADDON_FILE), ADDON_DLL).unwrap();
        let legacy = serde_json::json!({
            "game_dir": env_leg.game,
            "win64_dir": env_leg.win64,
            "mode": "installed_both",
            "addon_path": env_leg.win64.join(ADDON_FILE),
            "addon_sha256": sha256_hex(ADDON_DLL),
            "reshade_path": env_leg.win64.join("dxgi.dll"),
            "reshade_sha256": RESHADE_SHA256,
            "backup_path": null,
            "backup_sha256": null,
            "license_path": null,
            "renamed": [["d3d12.dll", dup_sha]],
            "addon_backup": "deadbeef"
        });
        fs::write(
            record_path(&env_leg.data),
            serde_json::to_vec(&legacy).unwrap(),
        )
        .unwrap();
        uninstall_plugin(&env_leg.data, Some(&env_leg.game), false).unwrap();
        assert!(!env_leg.win64.join("dxgi.dll").exists());
        assert!(!env_leg.win64.join(ADDON_FILE).exists());
        assert_eq!(
            fs::read(env_leg.win64.join("d3d12.dll")).unwrap(),
            dup_bytes
        );
        assert!(!env_leg.win64.join("d3d12.dll.chaozhou-bak").exists());
    }

    #[test]
    fn t_p3_enable_ini_preserves_bom_encoding_and_crlf() {
        // UTF-8 BOM + CRLF + 中文备注
        let env = TempEnv::new("ini-u8bom");
        fs::write(env.win64.join("dxgi.dll"), RESHADE_DLL).unwrap();
        apply_plugin(&env.data, &env.game, false, false, false).unwrap();
        let mut raw = vec![0xEFu8, 0xBB, 0xBF];
        raw.extend_from_slice(
            "; 中文注释\r\n[GENERAL]\r\nKey=Val\r\n[ADDON]\r\nDisabledAddons=Other, ChaoZhou@chaozhou.addon64, Third\r\nKeep=1\r\n"
                .as_bytes(),
        );
        let mut expected = vec![0xEFu8, 0xBB, 0xBF];
        expected.extend_from_slice(
            "; 中文注释\r\n[GENERAL]\r\nKey=Val\r\n[ADDON]\r\nDisabledAddons=Other, Third\r\nKeep=1\r\n"
                .as_bytes(),
        );
        fs::write(env.win64.join("ReShade.ini"), &raw).unwrap();
        let rep = inspect_game(&env.data, &env.game).unwrap();
        assert_eq!(rep.action, PlanAction::Enable);
        apply_plugin(&env.data, &env.game, false, false, false).unwrap();
        assert_eq!(fs::read(env.win64.join("ReShade.ini")).unwrap(), expected);

        // UTF-16LE BOM + CRLF + 引号包裹
        let enc_u16 = |s: &str| {
            let mut b = vec![0xFFu8, 0xFE];
            for ch in s.encode_utf16() {
                b.extend_from_slice(&ch.to_le_bytes());
            }
            b
        };
        let u16_in = enc_u16("[ADDON]\r\nDisabledAddons=\"ChaoZhou\", foo@bar.addon64\r\n");
        let u16_want = enc_u16("[ADDON]\r\nDisabledAddons= foo@bar.addon64\r\n");
        fs::write(env.win64.join("ReShade.ini"), &u16_in).unwrap();
        apply_plugin(&env.data, &env.game, false, false, false).unwrap();
        assert_eq!(fs::read(env.win64.join("ReShade.ini")).unwrap(), u16_want);
        assert!(!inspect_game(&env.data, &env.game).unwrap().disabled_in_ini);
    }

    #[test]
    fn t_p3_rejected_log_and_downgrade_flow() {
        let env = TempEnv::new("reject");
        let v7 = ReshadeKind::Addon {
            dll: "dxgi.dll".into(),
            version: "7.0.0".into(),
        };
        let v68 = ReshadeKind::Addon {
            dll: "dxgi.dll".into(),
            version: "6.8.0".into(),
        };
        // 仅第一行（无插件名）不算
        fs::write(
            env.win64.join("ReShade.log"),
            "ERROR | Failed to register add-on, because the requested API version is too old.\r\n",
        )
        .unwrap();
        assert!(!rejected(&env.win64, &v7));

        // 第二行含 chaozhou.addon64 -> 算；6.8.0 不算
        fs::write(
            env.win64.join("ReShade.log"),
            "ERROR | Failed to register add-on, because the requested API version is too old.\r\nERROR | Failed to load add-on from 'D:\\WW\\chaozhou.addon64' with error code 0.\r\n",
        )
        .unwrap();
        assert!(rejected(&env.win64, &v7));
        assert!(!rejected(&env.win64, &v68));

        // 后面又出现 Registered add-on "ChaoZhou" -> 不算
        fs::write(
            env.win64.join("ReShade.log"),
            "ERROR | Failed to load add-on from 'D:\\WW\\chaozhou.addon64' with error code 0.\r\nINFO | Registered add-on \"ChaoZhou\" v1.0.0.\r\n",
        )
        .unwrap();
        assert!(!rejected(&env.win64, &v7));

        // 再后面又失败 -> 算
        fs::write(
            env.win64.join("ReShade.log"),
            "INFO | Registered add-on \"ChaoZhou\" v1.0.0.\r\nERROR | Failed to load add-on from 'D:\\WW\\chaozhou.addon64' with error code 0.\r\n",
        )
        .unwrap();
        assert!(rejected(&env.win64, &v7));

        // downgrade 需 confirmed=true 且 report.rejected=true
        let orig_v7 = synthetic_standard_dll(); // 用于测试无版本资源时构造一个假 7.0.0：直接验证 guard
        fs::write(env.win64.join("dxgi.dll"), RESHADE_DLL).unwrap();
        apply_plugin(&env.data, &env.game, false, false, false).unwrap();
        // 当前是 6.8.0（rejected == false），downgrade 必须报错不动文件
        assert!(apply_plugin(&env.data, &env.game, false, true, true).is_err());
        // 直接调用 apply_report 验证 rejected=true 时 unconfirmed 拒绝、confirmed 备份并换用 6.8.0 且卸载还原
        let mut fake_rep = inspect_game(&env.data, &env.game).unwrap();
        fake_rep.reshade = v7;
        fake_rep.rejected = true;
        fs::write(env.win64.join("dxgi.dll"), &orig_v7).unwrap();
        assert!(apply_report(&env.data, &fake_rep, false, true).is_err());
        assert_eq!(fs::read(env.win64.join("dxgi.dll")).unwrap(), orig_v7);
        apply_report(&env.data, &fake_rep, true, true).unwrap();
        assert_eq!(fs::read(env.win64.join("dxgi.dll")).unwrap(), RESHADE_DLL);
        assert_eq!(
            fs::read(env.win64.join("dxgi.dll.chaozhou-bak")).unwrap(),
            orig_v7
        );
        uninstall_plugin(&env.data, Some(&env.game), false).unwrap();
        assert_eq!(fs::read(env.win64.join("dxgi.dll")).unwrap(), orig_v7);
        assert!(!env.win64.join("dxgi.dll.chaozhou-bak").exists());
    }

    #[test]
    #[allow(clippy::permissions_set_readonly_false)]
    fn t_p3_auto_update_and_duplicate_rollback() {
        let env = TempEnv::new("auto-upd");
        fs::write(env.win64.join("dxgi.dll"), RESHADE_DLL).unwrap();
        apply_plugin(&env.data, &env.game, false, false, false).unwrap();
        let old = b"old-addon-v010";
        fs::write(env.win64.join(ADDON_FILE), old).unwrap();
        let mut rec = load_record(&env.data).unwrap().unwrap();
        rec.addon_sha256 = sha256_hex(old);
        rec.addon_version = Some("0.1.0".into());
        save_record(&env.data, &rec).unwrap();

        auto_update(&env.data, true).unwrap();
        assert_eq!(fs::read(env.win64.join(ADDON_FILE)).unwrap(), old);
        auto_update(&env.data, false).unwrap();
        assert_eq!(fs::read(env.win64.join(ADDON_FILE)).unwrap(), ADDON_DLL);
        assert!(!env.win64.join("chaozhou.addon64.chaozhou-bak").exists());

        // 写入中途失败时，已改名备份的重复 ReShade 必须完整回滚
        let env_rb = TempEnv::new("dup-rb");
        let orig_dxgi = synthetic_standard_dll();
        let orig_d3d12 = RESHADE_DLL.to_vec();
        fs::write(env_rb.win64.join("dxgi.dll"), &orig_dxgi).unwrap();
        fs::write(env_rb.win64.join("d3d12.dll"), &orig_d3d12).unwrap();
        let addon = env_rb.win64.join(ADDON_FILE);
        fs::write(&addon, b"locked").unwrap();
        let mut perms = fs::metadata(&addon).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&addon, perms).unwrap();
        assert!(apply_plugin(&env_rb.data, &env_rb.game, false, false, false).is_err());
        assert_eq!(fs::read(env_rb.win64.join("dxgi.dll")).unwrap(), orig_dxgi);
        assert_eq!(
            fs::read(env_rb.win64.join("d3d12.dll")).unwrap(),
            orig_d3d12
        );
        assert!(!env_rb.win64.join("dxgi.dll.chaozhou-bak").exists());
        assert!(!env_rb.win64.join("d3d12.dll.chaozhou-bak").exists());
        assert!(leftover_tmps(&env_rb.win64).is_empty());
        let mut perms = fs::metadata(&addon).unwrap().permissions();
        perms.set_readonly(false);
        fs::set_permissions(&addon, perms).unwrap();
    }

    #[test]
    fn t_p3_same_version_different_bytes_updates() {
        let env = TempEnv::new("same-ver-diff");
        fs::write(env.win64.join("dxgi.dll"), RESHADE_DLL).unwrap();
        apply_plugin(&env.data, &env.game, false, false, false).unwrap();
        let old = b"different-addon-same-ver";
        fs::write(env.win64.join(ADDON_FILE), old).unwrap();
        let mut rec = load_record(&env.data).unwrap().unwrap();
        rec.addon_sha256 = sha256_hex(old);
        rec.addon_version = Some(BUNDLED_ADDON_VERSION.into());
        save_record(&env.data, &rec).unwrap();

        let report = inspect_game(&env.data, &env.game).unwrap();
        assert_eq!(report.addon, AddonState::Outdated);
        assert_eq!(report.action, PlanAction::UpdateAddon);
        auto_update(&env.data, false).unwrap();
        assert_eq!(fs::read(env.win64.join(ADDON_FILE)).unwrap(), ADDON_DLL);
        assert_eq!(
            inspect_game(&env.data, &env.game).unwrap().addon,
            AddonState::Ready
        );
    }

    #[test]
    fn t_p3_higher_version_different_bytes_updates() {
        let env = TempEnv::new("high-ver-diff");
        fs::write(env.win64.join("dxgi.dll"), RESHADE_DLL).unwrap();
        apply_plugin(&env.data, &env.game, false, false, false).unwrap();
        let old = b"different-addon-higher-ver";
        fs::write(env.win64.join(ADDON_FILE), old).unwrap();
        let mut rec = load_record(&env.data).unwrap().unwrap();
        rec.addon_sha256 = sha256_hex(old);
        rec.addon_version = Some("99.0.0".into());
        save_record(&env.data, &rec).unwrap();

        let report = inspect_game(&env.data, &env.game).unwrap();
        assert_eq!(report.addon, AddonState::Outdated);
        assert_eq!(report.action, PlanAction::UpdateAddon);
        auto_update(&env.data, false).unwrap();
        assert_eq!(fs::read(env.win64.join(ADDON_FILE)).unwrap(), ADDON_DLL);
        assert_eq!(
            inspect_game(&env.data, &env.game).unwrap().addon,
            AddonState::Ready
        );
    }

    #[test]
    fn t_p6_clean_reshade_config_only_for_exclusive_installed_both() {
        // 1. 独占 installed_both：clean_reshade_config = false 保留配置；true 删除配置
        let env = TempEnv::new("p6-clean-cfg-excl");
        install_plugin(&env.data, &env.game, false).unwrap();
        let rep0 = inspect_game(&env.data, &env.game).unwrap();
        assert!(rep0.will_remove_reshade);
        assert!(!rep0.has_reshade_config);

        for name in RESHADE_CONFIG_FILES {
            fs::write(env.win64.join(name), b"cfg").unwrap();
        }
        let rep1 = inspect_game(&env.data, &env.game).unwrap();
        assert!(rep1.will_remove_reshade);
        assert!(rep1.has_reshade_config);

        uninstall_plugin_opts(&env.data, Some(&env.game), false, false).unwrap();
        assert!(!env.win64.join("dxgi.dll").exists());
        for name in RESHADE_CONFIG_FILES {
            assert!(env.win64.join(name).exists(), "未勾选时应保留 {name}");
        }

        install_plugin(&env.data, &env.game, false).unwrap();
        uninstall_plugin_opts(&env.data, Some(&env.game), false, true).unwrap();
        assert!(!env.win64.join("dxgi.dll").exists());
        for name in RESHADE_CONFIG_FILES {
            assert!(!env.win64.join(name).exists(), "勾选且独占时应删除 {name}");
        }

        // 2. 与其他 .addon64 共用时：will_remove_reshade 为 false，即便传 true 也绝不删配置
        let env_sh = TempEnv::new("p6-clean-cfg-shared-addon");
        install_plugin(&env_sh.data, &env_sh.game, false).unwrap();
        fs::write(env_sh.win64.join("other.addon64"), b"other").unwrap();
        for name in RESHADE_CONFIG_FILES {
            fs::write(env_sh.win64.join(name), b"shared").unwrap();
        }
        let rep_sh = inspect_game(&env_sh.data, &env_sh.game).unwrap();
        assert!(!rep_sh.will_remove_reshade);
        assert!(rep_sh.has_reshade_config);
        uninstall_plugin_opts(&env_sh.data, Some(&env_sh.game), false, true).unwrap();
        assert!(env_sh.win64.join("dxgi.dll").exists());
        for name in RESHADE_CONFIG_FILES {
            assert_eq!(fs::read(env_sh.win64.join(name)).unwrap(), b"shared");
        }

        // 3. 有 WuWa+ 登记或 reshade-shaders 共用时同样绝不删配置
        let env_w = TempEnv::new("p6-clean-cfg-wuwa");
        install_plugin(&env_w.data, &env_w.game, false).unwrap();
        fs::create_dir_all(env_w.win64.join(".wuwa_gfx_state")).unwrap();
        fs::write(
            env_w
                .win64
                .join(".wuwa_gfx_state")
                .join("installed_state.json"),
            br#"{"managed_files":[{"target_root":"game_bin","relative_path":"dxgi.dll"}]}"#,
        )
        .unwrap();
        for name in RESHADE_CONFIG_FILES {
            fs::write(env_w.win64.join(name), b"wuwa").unwrap();
        }
        assert!(
            !inspect_game(&env_w.data, &env_w.game)
                .unwrap()
                .will_remove_reshade
        );
        uninstall_plugin_opts(&env_w.data, Some(&env_w.game), false, true).unwrap();
        assert!(env_w.win64.join("dxgi.dll").exists());
        for name in RESHADE_CONFIG_FILES {
            assert_eq!(fs::read(env_w.win64.join(name)).unwrap(), b"wuwa");
        }

        let env_sd = TempEnv::new("p6-clean-cfg-shaders");
        install_plugin(&env_sd.data, &env_sd.game, false).unwrap();
        fs::create_dir_all(env_sd.win64.join("reshade-shaders").join("Shaders")).unwrap();
        fs::write(
            env_sd
                .win64
                .join("reshade-shaders")
                .join("Shaders")
                .join("a.fx"),
            b"fx",
        )
        .unwrap();
        for name in RESHADE_CONFIG_FILES {
            fs::write(env_sd.win64.join(name), b"shader").unwrap();
        }
        assert!(
            !inspect_game(&env_sd.data, &env_sd.game)
                .unwrap()
                .will_remove_reshade
        );
        uninstall_plugin_opts(&env_sd.data, Some(&env_sd.game), false, true).unwrap();
        assert!(env_sd.win64.join("dxgi.dll").exists());
        for name in RESHADE_CONFIG_FILES {
            assert_eq!(fs::read(env_sd.win64.join(name)).unwrap(), b"shader");
        }

        // 4. replaced_standard 还原旧版而非移除 ReShade：绝不删配置
        let env_rep = TempEnv::new("p6-clean-cfg-replaced");
        let orig = synthetic_standard_dll();
        fs::write(env_rep.win64.join("dxgi.dll"), &orig).unwrap();
        install_plugin(&env_rep.data, &env_rep.game, false).unwrap();
        for name in RESHADE_CONFIG_FILES {
            fs::write(env_rep.win64.join(name), b"orig-cfg").unwrap();
        }
        assert!(
            !inspect_game(&env_rep.data, &env_rep.game)
                .unwrap()
                .will_remove_reshade
        );
        uninstall_plugin_opts(&env_rep.data, Some(&env_rep.game), false, true).unwrap();
        assert_eq!(fs::read(env_rep.win64.join("dxgi.dll")).unwrap(), orig);
        for name in RESHADE_CONFIG_FILES {
            assert_eq!(fs::read(env_rep.win64.join(name)).unwrap(), b"orig-cfg");
        }
    }
}
