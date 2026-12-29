//! 排轴卡片存图与选图：拆包校验、文件名清洗、系统另存为/打开弹窗（独立 STA 线程）、原子写盘、原生剪贴板读图兜底。

use std::{
    ffi::OsString,
    fs,
    io::Write,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::Duration,
};
use windows::{
    core::{w, HRESULT, PCWSTR},
    Win32::{
        Foundation::{GlobalFree, ERROR_CANCELLED, HANDLE, HGLOBAL, HWND},
        System::{
            Com::{
                CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
            },
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable,
                OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
            },
            Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE},
            Ole::{CF_DIB, CF_DIBV5, CF_HDROP},
        },
        UI::Shell::{
            Common::COMDLG_FILTERSPEC, DragQueryFileW, FileOpenDialog, FileSaveDialog,
            IFileOpenDialog, IFileSaveDialog, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST,
            FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, HDROP,
            SIGDN_FILESYSPATH,
        },
    },
};

const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
pub const MAX_PICK_BYTES: u64 = 64 * 1024 * 1024;
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// 检查字节开头是否为 PNG 文件头
pub fn is_png(data: &[u8]) -> bool {
    data.len() >= PNG_MAGIC.len() && data[..PNG_MAGIC.len()] == PNG_MAGIC
}

/// 清洗建议文件名：非法字符和换行换 `_`，轴名最多 40 字，确保 `.png` 结尾
pub fn sanitize_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let stem = cleaned
        .strip_suffix(".png")
        .or_else(|| cleaned.strip_suffix(".PNG"))
        .or_else(|| {
            if cleaned.len() >= 4
                && cleaned.is_char_boundary(cleaned.len() - 4)
                && cleaned[cleaned.len() - 4..].eq_ignore_ascii_case(".png")
            {
                Some(&cleaned[..cleaned.len() - 4])
            } else {
                None
            }
        })
        .unwrap_or(&cleaned);
    let trimmed = stem.trim().trim_end_matches('.').trim();
    if trimmed.is_empty() {
        return "潮轴卡片.png".into();
    }
    let mut parts = trimmed.splitn(3, ' ');
    let limited = match (parts.next(), parts.next(), parts.next()) {
        (Some(p1), Some(p2), Some(p3)) if p1 == "潮轴" && !p2.is_empty() => {
            let ax: String = p3.chars().take(40).collect();
            let ax = ax.trim().trim_end_matches('.').trim();
            if ax.is_empty() {
                format!("{p1} {p2}")
            } else {
                format!("{p1} {p2} {ax}")
            }
        }
        _ => trimmed.chars().take(60).collect::<String>(),
    };
    let final_stem = limited.trim().trim_end_matches('.').trim();
    if final_stem.is_empty() {
        return "潮轴卡片.png".into();
    }
    let upper = final_stem.to_ascii_uppercase();
    let reserved = matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if reserved {
        format!("_{final_stem}.png")
    } else {
        format!("{final_stem}.png")
    }
}

/// 拆包二进制参数：头 2 字节小端文件名长度 + UTF-8 文件名 + PNG 数据
pub fn unpack(raw: &[u8]) -> Result<(String, Vec<u8>), String> {
    if raw.len() < 2 {
        return Err("传参不完整".into());
    }
    let name_len = u16::from_le_bytes([raw[0], raw[1]]) as usize;
    let body_at = 2 + name_len;
    if raw.len() < body_at {
        return Err("文件名长度不对".into());
    }
    let name = std::str::from_utf8(&raw[2..body_at]).map_err(|_| "文件名不是有效文字")?;
    let png = &raw[body_at..];
    if !is_png(png) {
        return Err("数据不是 PNG 图片".into());
    }
    Ok((sanitize_name(name), png.to_vec()))
}

struct TmpGuard(Option<PathBuf>);

impl Drop for TmpGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = fs::remove_file(p);
        }
    }
}

fn friendly_io_err(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(112) => "磁盘空间不足".to_string(),
        Some(32) => "目标文件正被其他程序占用".to_string(),
        _ => match e.kind() {
            std::io::ErrorKind::PermissionDenied => "无写入权限，或目标文件为只读".to_string(),
            std::io::ErrorKind::NotFound => "目标文件夹不存在".to_string(),
            _ => format!("写入文件失败（错误码 {}）", e.raw_os_error().unwrap_or(0)),
        },
    }
}

/// 先写同目录临时文件、落盘，再改名；任何一步失败都不留半张图或临时文件
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    if !is_png(data) {
        return Err("数据不是 PNG 图片".into());
    }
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
    let mut file = fs::File::create(&tmp).map_err(|e| friendly_io_err(&e))?;
    file.write_all(data).map_err(|e| friendly_io_err(&e))?;
    file.sync_all().map_err(|e| friendly_io_err(&e))?;
    drop(file);
    fs::rename(&tmp, path).map_err(|e| friendly_io_err(&e))?;
    guard.0 = None;
    Ok(())
}

struct ComSta;

impl Drop for ComSta {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

/// 在当前线程（须是独立新线程）里初始化 STA，弹系统另存为窗口；取消返回 Ok(None)
fn pick_save_path(owner: isize, suggested: &str) -> Result<Option<PathBuf>, String> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
            .ok()
            .map_err(|e| e.to_string())?;
        let _com = ComSta;
        let picked = (|| -> Result<Option<PathBuf>, String> {
            let dlg: IFileSaveDialog =
                CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| e.to_string())?;
            let filter = [COMDLG_FILTERSPEC {
                pszName: w!("PNG 图片"),
                pszSpec: w!("*.png"),
            }];
            dlg.SetFileTypes(&filter).map_err(|e| e.to_string())?;
            dlg.SetFileTypeIndex(1).map_err(|e| e.to_string())?;
            dlg.SetDefaultExtension(w!("png"))
                .map_err(|e| e.to_string())?;
            let opts = dlg.GetOptions().map_err(|e| e.to_string())?;
            dlg.SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_OVERWRITEPROMPT | FOS_PATHMUSTEXIST)
                .map_err(|e| e.to_string())?;
            let wide: Vec<u16> = suggested.encode_utf16().chain(Some(0)).collect();
            dlg.SetFileName(PCWSTR(wide.as_ptr()))
                .map_err(|e| e.to_string())?;
            let hwnd = if owner != 0 {
                Some(HWND(owner as *mut _))
            } else {
                None
            };
            match dlg.Show(hwnd) {
                Ok(()) => {}
                Err(e) if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => return Ok(None),
                Err(e) => return Err(e.to_string()),
            }
            let item = dlg.GetResult().map_err(|e| e.to_string())?;
            let pwstr = item
                .GetDisplayName(SIGDN_FILESYSPATH)
                .map_err(|e| e.to_string())?;
            let out = pwstr.to_string().map_err(|e| e.to_string());
            CoTaskMemFree(Some(pwstr.0 as *const _));
            Ok(Some(PathBuf::from(out?)))
        })();
        picked
    }
}

/// 存一张卡片 PNG：若设了 CZ_SAVE 环境变量则直接写到该路径；否则开独立 STA 线程弹另存为窗口。
/// 返回最终存到的路径，取消返回空字符串。
pub fn save_png(owner: isize, suggested: &str, png: &[u8]) -> Result<String, String> {
    if !is_png(png) {
        return Err("数据不是 PNG 图片".into());
    }
    let path = match std::env::var_os("CZ_SAVE").filter(|v| !v.is_empty()) {
        Some(p) => PathBuf::from(p),
        None => match pick_save_path(owner, suggested)? {
            Some(p) => p,
            None => return Ok(String::new()),
        },
    };
    write_atomic(&path, png)?;
    Ok(path.to_string_lossy().into_owned())
}

fn friendly_read_err(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(32) => "文件正被其他程序占用".to_string(),
        _ => match e.kind() {
            std::io::ErrorKind::PermissionDenied => "无权读取该文件".to_string(),
            std::io::ErrorKind::NotFound => "找不到该文件".to_string(),
            _ => format!("读取文件失败（错误码 {}）", e.raw_os_error().unwrap_or(0)),
        },
    }
}

fn mime_from_magic(data: &[u8]) -> Option<&'static str> {
    if is_png(data) {
        return Some("image/png");
    }
    if data.len() >= 3 && data[0] == 0xFF && data[1] == 0xD8 && data[2] == 0xFF {
        return Some("image/jpeg");
    }
    if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if data.len() >= 6 && (&data[0..6] == b"GIF87a" || &data[0..6] == b"GIF89a") {
        return Some("image/gif");
    }
    if data.len() >= 2 && &data[0..2] == b"BM" {
        return Some("image/bmp");
    }
    None
}

fn mime_from_ext(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        "bmp" => Some("image/bmp"),
        _ => None,
    }
}

/// 优先看文件头魔数，再看扩展名，推断图片 MIME 类型
pub fn mime_from_bytes_or_path(path: &Path, data: &[u8]) -> &'static str {
    mime_from_magic(data)
        .or_else(|| mime_from_ext(path))
        .unwrap_or("application/octet-stream")
}

/// 打包选到的图片：2 字节小端 MIME 长度 + UTF-8 MIME + 原始文件字节
pub fn pack_picked(mime: &str, data: &[u8]) -> Vec<u8> {
    let mb = mime.as_bytes();
    let ml = mb.len().min(u16::MAX as usize);
    let mut out = Vec::with_capacity(2 + ml + data.len());
    out.extend_from_slice(&(ml as u16).to_le_bytes());
    out.extend_from_slice(&mb[..ml]);
    out.extend_from_slice(data);
    out
}

/// 读取用户选定的本地图片并打包成二进制响应（上限 64 MiB）
pub fn read_picked_file(path: &Path) -> Result<Vec<u8>, String> {
    let meta = fs::metadata(path).map_err(|e| friendly_read_err(&e))?;
    if !meta.is_file() {
        return Err("选中的不是有效文件".into());
    }
    if meta.len() > MAX_PICK_BYTES {
        return Err("图片文件超过 64 MB 限制".into());
    }
    let data = fs::read(path).map_err(|e| friendly_read_err(&e))?;
    let mime = mime_from_bytes_or_path(path, &data);
    Ok(pack_picked(mime, &data))
}

/// 在独立 STA 线程里弹系统打开文件窗口（管理员提权模式下同样可用）；取消返回 Ok(None)
fn pick_open_path(owner: isize) -> Result<Option<PathBuf>, String> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
            .ok()
            .map_err(|e| format!("初始化系统选图窗口失败（{}）", e.code().0))?;
        let _com = ComSta;
        let picked = (|| -> Result<Option<PathBuf>, String> {
            let dlg: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| format!("创建系统选图窗口失败（{}）", e.code().0))?;
            let filters = [
                COMDLG_FILTERSPEC {
                    pszName: w!("图片文件"),
                    pszSpec: w!("*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.gif"),
                },
                COMDLG_FILTERSPEC {
                    pszName: w!("所有文件"),
                    pszSpec: w!("*.*"),
                },
            ];
            dlg.SetFileTypes(&filters)
                .map_err(|e| format!("设置文件类型筛选失败（{}）", e.code().0))?;
            dlg.SetFileTypeIndex(1)
                .map_err(|e| format!("设置默认文件类型失败（{}）", e.code().0))?;
            let opts = dlg
                .GetOptions()
                .map_err(|e| format!("读取窗口选项失败（{}）", e.code().0))?;
            dlg.SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST | FOS_PATHMUSTEXIST)
                .map_err(|e| format!("设置窗口选项失败（{}）", e.code().0))?;
            let hwnd = if owner != 0 {
                Some(HWND(owner as *mut _))
            } else {
                None
            };
            match dlg.Show(hwnd) {
                Ok(()) => {}
                Err(e) if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => return Ok(None),
                Err(e) => return Err(format!("打开系统选图窗口失败（{}）", e.code().0)),
            }
            let item = dlg
                .GetResult()
                .map_err(|e| format!("读取选中结果失败（{}）", e.code().0))?;
            let pwstr = item
                .GetDisplayName(SIGDN_FILESYSPATH)
                .map_err(|e| format!("读取文件路径失败（{}）", e.code().0))?;
            let out = pwstr
                .to_string()
                .map_err(|_| "文件路径不是有效文字".to_string());
            CoTaskMemFree(Some(pwstr.0 as *const _));
            Ok(Some(PathBuf::from(out?)))
        })();
        picked
    }
}

/// 选一张图片并读回字节：若设了 CZ_PICK 环境变量则直接读该路径（冒烟测试用）；取消返回空 Vec
pub fn pick_image(owner: isize) -> Result<Vec<u8>, String> {
    if let Some(p) = std::env::var_os("CZ_PICK").filter(|v| !v.is_empty()) {
        if p == "cancel" {
            return Ok(Vec::new());
        }
        return read_picked_file(&PathBuf::from(p));
    }
    match pick_open_path(owner)? {
        Some(p) => read_picked_file(&p),
        None => Ok(Vec::new()),
    }
}

/// 在独立 STA 线程里弹支持多选的系统打开文件窗口；取消返回空 Vec，最多取 limit 张
fn pick_open_paths(owner: isize, limit: usize) -> Result<Vec<PathBuf>, String> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
            .ok()
            .map_err(|e| format!("初始化系统选图窗口失败（{}）", e.code().0))?;
        let _com = ComSta;
        let picked = (|| -> Result<Vec<PathBuf>, String> {
            let dlg: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| format!("创建系统选图窗口失败（{}）", e.code().0))?;
            let filters = [
                COMDLG_FILTERSPEC {
                    pszName: w!("图片文件"),
                    pszSpec: w!("*.png;*.jpg;*.jpeg;*.webp;*.bmp;*.gif"),
                },
                COMDLG_FILTERSPEC {
                    pszName: w!("所有文件"),
                    pszSpec: w!("*.*"),
                },
            ];
            dlg.SetFileTypes(&filters)
                .map_err(|e| format!("设置文件类型筛选失败（{}）", e.code().0))?;
            dlg.SetFileTypeIndex(1)
                .map_err(|e| format!("设置默认文件类型失败（{}）", e.code().0))?;
            let opts = dlg
                .GetOptions()
                .map_err(|e| format!("读取窗口选项失败（{}）", e.code().0))?;
            dlg.SetOptions(
                opts | FOS_ALLOWMULTISELECT
                    | FOS_FORCEFILESYSTEM
                    | FOS_FILEMUSTEXIST
                    | FOS_PATHMUSTEXIST,
            )
            .map_err(|e| format!("设置窗口选项失败（{}）", e.code().0))?;
            let hwnd = if owner != 0 {
                Some(HWND(owner as *mut _))
            } else {
                None
            };
            match dlg.Show(hwnd) {
                Ok(()) => {}
                Err(e) if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => {
                    return Ok(Vec::new());
                }
                Err(e) => return Err(format!("打开系统选图窗口失败（{}）", e.code().0)),
            }
            let items = dlg
                .GetResults()
                .map_err(|e| format!("读取选中结果失败（{}）", e.code().0))?;
            let count = items
                .GetCount()
                .map_err(|e| format!("读取选中数量失败（{}）", e.code().0))?;
            let take = (count as usize).min(limit);
            let mut out = Vec::with_capacity(take);
            for i in 0..take {
                let item = items
                    .GetItemAt(i as u32)
                    .map_err(|e| format!("读取第 {} 张图片失败（{}）", i + 1, e.code().0))?;
                let pwstr = item
                    .GetDisplayName(SIGDN_FILESYSPATH)
                    .map_err(|e| format!("读取文件路径失败（{}）", e.code().0))?;
                let path_res = pwstr
                    .to_string()
                    .map_err(|_| "文件路径不是有效文字".to_string());
                CoTaskMemFree(Some(pwstr.0 as *const _));
                out.push(PathBuf::from(path_res?));
            }
            Ok(out)
        })();
        picked
    }
}

fn pick_images_from_env(val: &str, max_count: usize) -> Result<Vec<Vec<u8>>, String> {
    let limit = max_count.clamp(1, 4);
    if val == "cancel" {
        return Ok(Vec::new());
    }
    let mut items = Vec::new();
    for raw in val.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        if items.len() >= limit {
            break;
        }
        items.push(read_picked_file(Path::new(raw))?);
    }
    Ok(items)
}

/// 多选图片（上限夹紧至 1..=4）：支持 CZ_PICK_MULTI（分号分隔路径或 "cancel"）；正式走独立 STA 线程 IFileOpenDialog 多选
pub fn pick_images(owner: isize, max_count: usize) -> Result<Vec<Vec<u8>>, String> {
    let limit = max_count.clamp(1, 4);
    if let Some(raw) = std::env::var_os("CZ_PICK_MULTI").filter(|v| !v.is_empty()) {
        return pick_images_from_env(&raw.to_string_lossy(), limit);
    }
    let paths = pick_open_paths(owner, limit)?;
    let mut out = Vec::with_capacity(paths.len());
    for p in paths {
        out.push(read_picked_file(&p)?);
    }
    Ok(out)
}

/// 打包多张选图结果：空返回空 Vec，非空按小端 [u32 count][u32 len][bytes]... 编码
pub fn pack_multi_picked(items: &[Vec<u8>]) -> Vec<u8> {
    if items.is_empty() {
        return Vec::new();
    }
    let total = 4 + items.iter().map(|b| 4 + b.len()).sum::<usize>();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&(items.len() as u32).to_le_bytes());
    for item in items {
        out.extend_from_slice(&(item.len() as u32).to_le_bytes());
        out.extend_from_slice(item);
    }
    out
}

/// 在独立 STA 线程里弹系统选文件夹窗口（管理员提权模式下同样可用）；取消返回 Ok(None)
fn pick_folder_dialog(owner: isize) -> Result<Option<PathBuf>, String> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
            .ok()
            .map_err(|e| format!("初始化系统选目录窗口失败（{}）", e.code().0))?;
        let _com = ComSta;
        let picked = (|| -> Result<Option<PathBuf>, String> {
            let dlg: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| format!("创建系统选目录窗口失败（{}）", e.code().0))?;
            let opts = dlg
                .GetOptions()
                .map_err(|e| format!("读取窗口选项失败（{}）", e.code().0))?;
            dlg.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
                .map_err(|e| format!("设置窗口选项失败（{}）", e.code().0))?;
            dlg.SetTitle(w!("选择鸣潮游戏目录"))
                .map_err(|e| format!("设置窗口标题失败（{}）", e.code().0))?;
            let hwnd = if owner != 0 {
                Some(HWND(owner as *mut _))
            } else {
                None
            };
            match dlg.Show(hwnd) {
                Ok(()) => {}
                Err(e) if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => return Ok(None),
                Err(e) => return Err(format!("打开系统选目录窗口失败（{}）", e.code().0)),
            }
            let item = dlg
                .GetResult()
                .map_err(|e| format!("读取选中结果失败（{}）", e.code().0))?;
            let pwstr = item
                .GetDisplayName(SIGDN_FILESYSPATH)
                .map_err(|e| format!("读取目录路径失败（{}）", e.code().0))?;
            let out = pwstr
                .to_string()
                .map_err(|_| "目录路径不是有效文字".to_string());
            CoTaskMemFree(Some(pwstr.0 as *const _));
            Ok(Some(PathBuf::from(out?)))
        })();
        picked
    }
}

/// 选一个文件夹：若设了 CZ_PICK_DIR 环境变量则直接返回（冒烟测试用）；值为 "cancel" 或取消返回 Ok(None)
pub fn pick_folder(owner: isize) -> Result<Option<PathBuf>, String> {
    if let Some(p) = std::env::var_os("CZ_PICK_DIR").filter(|v| !v.is_empty()) {
        if p == "cancel" {
            return Ok(None);
        }
        return Ok(Some(PathBuf::from(p)));
    }
    pick_folder_dialog(owner)
}

/// 将 Windows 剪贴板里的 DIB / DIBV5 字节封装为标准 BMP 文件字节，供前端 createImageBitmap 直接解码
pub fn dib_to_bmp(dib: &[u8]) -> Option<Vec<u8>> {
    if dib.len() < 40 {
        return None;
    }
    let bi_size = u32::from_le_bytes(dib[0..4].try_into().ok()?);
    if bi_size < 40 || (bi_size as usize) > dib.len() {
        return None;
    }
    let bi_bit_count = u16::from_le_bytes(dib[14..16].try_into().ok()?);
    let bi_compression = u32::from_le_bytes(dib[16..20].try_into().ok()?);
    let bi_clr_used = u32::from_le_bytes(dib[32..36].try_into().ok()?);

    let extra: u64 = if bi_bit_count <= 8 {
        if bi_bit_count == 0 {
            return None;
        }
        let colors = if bi_clr_used > 0 {
            u64::from(bi_clr_used)
        } else {
            1u64 << bi_bit_count
        };
        colors.checked_mul(4)?
    } else if bi_size == 40 && bi_compression == 3 {
        // BITMAPINFOHEADER + BI_BITFIELDS 后面跟 3 个 DWORD 色彩掩码
        12
    } else if bi_size == 40 && bi_compression == 6 {
        // BITMAPINFOHEADER + BI_ALPHABITFIELDS 后面跟 4 个 DWORD 掩码
        16
    } else {
        u64::from(bi_clr_used).checked_mul(4)?
    };

    let data_offset = u64::from(bi_size).checked_add(extra)?;
    if data_offset > dib.len() as u64 {
        return None;
    }
    let total_size = 14u64.checked_add(dib.len() as u64)?;
    let bf_size = u32::try_from(total_size).ok()?;
    let bf_off_bits = u32::try_from(14u64.checked_add(data_offset)?).ok()?;

    let mut out = Vec::with_capacity(total_size as usize);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&bf_size.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&bf_off_bits.to_le_bytes());
    out.extend_from_slice(dib);
    Some(out)
}

struct ClipboardGuard;

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

unsafe fn copy_clipboard_global(fmt: u32) -> Option<Vec<u8>> {
    if IsClipboardFormatAvailable(fmt).is_err() {
        return None;
    }
    let handle = GetClipboardData(fmt).ok()?;
    let hmem = HGLOBAL(handle.0);
    let size = GlobalSize(hmem);
    if size == 0 || (size as u64) > MAX_PICK_BYTES {
        return None;
    }
    let ptr = GlobalLock(hmem);
    if ptr.is_null() {
        return None;
    }
    let slice = std::slice::from_raw_parts(ptr as *const u8, size);
    let out = slice.to_vec();
    let _ = GlobalUnlock(hmem);
    Some(out)
}

enum ClipHit {
    File(PathBuf),
    Packed(Vec<u8>),
    Empty,
}

/// 读取系统剪贴板里的图片（兜底：支持资源管理器复制的文件 CF_HDROP、PNG 格式、CF_DIBV5/CF_DIB）。
/// 若设了 CZ_CLIP 环境变量则只读该路径（不存在或为 "none" 时返回空），避免冒烟测试受宿主剪贴板干扰。
pub fn read_clipboard_image() -> Result<Vec<u8>, String> {
    if let Some(p) = std::env::var_os("CZ_CLIP").filter(|v| !v.is_empty()) {
        if p == "none" {
            return Ok(Vec::new());
        }
        let path = PathBuf::from(p);
        if !path.is_file() {
            return Ok(Vec::new());
        }
        return read_picked_file(&path);
    }

    let hit = unsafe {
        let mut opened = false;
        for _ in 0..5 {
            if OpenClipboard(None).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        if !opened {
            return Ok(Vec::new());
        }
        let _guard = ClipboardGuard;

        // 1. 优先查资源管理器复制的文件（CF_HDROP）
        if IsClipboardFormatAvailable(CF_HDROP.0 as u32).is_ok() {
            if let Ok(handle) = GetClipboardData(CF_HDROP.0 as u32) {
                let hdrop = HDROP(handle.0);
                let count = DragQueryFileW(hdrop, u32::MAX, None);
                if count > 0 {
                    let len = DragQueryFileW(hdrop, 0, None) as usize;
                    if len > 0 && len < 32_768 {
                        let mut buf = vec![0u16; len + 1];
                        let got = DragQueryFileW(hdrop, 0, Some(&mut buf)) as usize;
                        let path = PathBuf::from(OsString::from_wide(&buf[..got]));
                        if path.is_file() {
                            ClipHit::File(path)
                        } else {
                            ClipHit::Empty
                        }
                    } else {
                        ClipHit::Empty
                    }
                } else {
                    ClipHit::Empty
                }
            } else {
                ClipHit::Empty
            }
        } else {
            // 2. 再查浏览器/聊天软件写入的原始 PNG 格式
            let png_fmt = RegisterClipboardFormatW(w!("PNG"));
            if png_fmt != 0 {
                if let Some(data) = copy_clipboard_global(png_fmt) {
                    if is_png(&data) {
                        ClipHit::Packed(pack_picked("image/png", &data))
                    } else {
                        ClipHit::Empty
                    }
                } else {
                    ClipHit::Empty
                }
            } else {
                ClipHit::Empty
            }
        }
    };

    match hit {
        ClipHit::Packed(v) => return Ok(v),
        ClipHit::File(path) => {
            // 只有扩展名像图片、或文件头确实是图片魔数时才当作图片粘贴，避免误把普通文档塞进读图
            if mime_from_ext(&path).is_some() {
                return read_picked_file(&path);
            }
            if let Ok(mut f) = fs::File::open(&path) {
                let mut head = [0u8; 16];
                if let Ok(n) = std::io::Read::read(&mut f, &mut head) {
                    if mime_from_magic(&head[..n]).is_some() {
                        return read_picked_file(&path);
                    }
                }
            }
            return Ok(Vec::new());
        }
        ClipHit::Empty => {}
    }

    // 3. 最后查标准 Windows 位图（CF_DIBV5 / CF_DIB）
    unsafe {
        let mut opened = false;
        for _ in 0..5 {
            if OpenClipboard(None).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        if !opened {
            return Ok(Vec::new());
        }
        let _guard = ClipboardGuard;
        for fmt in [CF_DIBV5.0 as u32, CF_DIB.0 as u32] {
            if let Some(dib) = copy_clipboard_global(fmt) {
                if let Some(bmp) = dib_to_bmp(&dib) {
                    return Ok(pack_picked("image/bmp", &bmp));
                }
            }
        }
    }

    Ok(Vec::new())
}

struct GlobalMemGuard(Option<HGLOBAL>);

impl Drop for GlobalMemGuard {
    fn drop(&mut self) {
        if let Some(h) = self.0.take() {
            unsafe {
                let _ = GlobalFree(Some(h));
            }
        }
    }
}

/// 将 RGBA8 编码为 40 字节 BITMAPINFOHEADER + 24 位 BI_RGB 自底向上像素（白底预合成、4 字节行对齐）
pub fn rgba_to_dib24(w: u32, h: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    if w == 0 || h == 0 || w > crate::ocr::MAX_DIM || h > crate::ocr::MAX_DIM {
        return Err(format!("图片尺寸超出支持范围（{w}×{h}）"));
    }
    let pixels = (w as usize)
        .checked_mul(h as usize)
        .ok_or_else(|| "图片像素总数溢出".to_string())?;
    if pixels > crate::ocr::MAX_PIXELS {
        return Err(format!("图片像素数超出限制（{w}×{h}）"));
    }
    let expected = pixels
        .checked_mul(4)
        .ok_or_else(|| "图片数据长度溢出".to_string())?;
    if rgba.len() != expected {
        return Err("图片像素数据长度与尺寸不匹配".into());
    }
    let uw = w as usize;
    let uh = h as usize;
    let row_bytes = uw
        .checked_mul(3)
        .ok_or_else(|| "行字节数溢出".to_string())?;
    let row_stride = row_bytes
        .checked_add(3)
        .ok_or_else(|| "行对齐字节数溢出".to_string())?
        & !3;
    let img_bytes = row_stride
        .checked_mul(uh)
        .ok_or_else(|| "位图字节数溢出".to_string())?;
    let total = img_bytes
        .checked_add(40)
        .ok_or_else(|| "DIB 大小溢出".to_string())?;
    let bi_size_image = u32::try_from(img_bytes).map_err(|_| "位图数据过大".to_string())?;

    let mut out = Vec::with_capacity(total);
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
    let src_stride = uw * 4;
    for y in (0..uh).rev() {
        let row_start = y * src_stride;
        for x in 0..uw {
            let p = row_start + x * 4;
            let a = rgba[p + 3];
            out.push(crate::ocr::blend_on_white(rgba[p + 2], a));
            out.push(crate::ocr::blend_on_white(rgba[p + 1], a));
            out.push(crate::ocr::blend_on_white(rgba[p], a));
        }
        if pad > 0 {
            out.extend(std::iter::repeat_n(0u8, pad));
        }
    }
    Ok(out)
}

/// 将 Raw 二进制 RGBA 图片（[0..4] w、[4..8] h、[8..] RGBA8）以 CF_DIB 写入系统剪贴板
pub fn write_clipboard_image(rgba_payload: &[u8]) -> Result<(), String> {
    let (w, h, rgba) = crate::ocr::parse_rgba(rgba_payload)?;
    let dib = rgba_to_dib24(w, h, rgba)?;

    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE, dib.len())
            .map_err(|e| format!("分配剪贴板内存失败（0x{:08X}）", e.code().0 as u32))?;
        let mut mem_guard = GlobalMemGuard(Some(hmem));
        let dst = GlobalLock(hmem);
        if dst.is_null() {
            return Err("锁定剪贴板内存失败".into());
        }
        std::ptr::copy_nonoverlapping(dib.as_ptr(), dst as *mut u8, dib.len());
        let _ = GlobalUnlock(hmem);

        let mut opened = false;
        for _ in 0..5 {
            if OpenClipboard(None).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        if !opened {
            return Err("剪贴板正被其他程序占用，请稍后重试".into());
        }
        let _clip = ClipboardGuard;
        EmptyClipboard().map_err(|e| format!("清空剪贴板失败（0x{:08X}）", e.code().0 as u32))?;
        SetClipboardData(CF_DIB.0 as u32, Some(HANDLE(hmem.0)))
            .map_err(|e| format!("写入剪贴板失败（0x{:08X}）", e.code().0 as u32))?;
        // 交由系统接管该全局内存，禁止再释放
        mem_guard.0 = None;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_png() -> Vec<u8> {
        let mut v = PNG_MAGIC.to_vec();
        v.extend_from_slice(b"test-card-payload");
        v
    }

    fn pack(name: &[u8], body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(2 + name.len() + body.len());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn sanitizes_suggested_file_names() {
        assert_eq!(
            sanitize_name("潮轴 爱达千 聚爆标准轴.png"),
            "潮轴 爱达千 聚爆标准轴.png"
        );
        assert_eq!(
            sanitize_name("潮轴 爱达千 a\\b/c:d*e?f\"g<h>i|j\nk\rl.png"),
            "潮轴 爱达千 a_b_c_d_e_f_g_h_i_j_k_l.png"
        );
        let long_axis = "轴".repeat(55);
        let got = sanitize_name(&format!("潮轴 爱达千 {long_axis}.png"));
        assert_eq!(got, format!("潮轴 爱达千 {}.png", "轴".repeat(40)));
        assert_eq!(sanitize_name("   .png"), "潮轴卡片.png");
        assert_eq!(sanitize_name("CON.png"), "_CON.png");
    }

    #[test]
    fn unpack_rejects_bad_length_and_non_png() {
        assert!(unpack(&[]).is_err(), "空数据应拒绝");
        assert!(unpack(&[1]).is_err(), "不足 2 字节应拒绝");
        assert!(
            unpack(&[10, 0, b'a', b'b']).is_err(),
            "文件名长度超界应拒绝"
        );
        assert!(
            unpack(&pack(&[0xFF, 0xFE], &fake_png())).is_err(),
            "非法 UTF-8 应拒绝"
        );
        assert!(
            unpack(&pack("潮轴 爱达千 测试.png".as_bytes(), b"not a png")).is_err(),
            "非 PNG 数据应拒绝"
        );
        let (name, png) = unpack(&pack("潮轴 爱达千 a:b.png".as_bytes(), &fake_png())).unwrap();
        assert_eq!(name, "潮轴 爱达千 a_b.png");
        assert_eq!(png, fake_png());
    }

    #[test]
    #[allow(clippy::permissions_set_readonly_false)]
    fn write_atomic_fails_on_readonly_target_without_leaving_tmp() {
        let dir = std::env::temp_dir().join(format!("chaozhou-save-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("readonly.png");
        fs::write(&target, b"old-content").unwrap();
        let mut perms = fs::metadata(&target).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&target, perms).unwrap();

        let res = write_atomic(&target, &fake_png());
        assert!(res.is_err(), "写到只读文件必须报错");
        let err = res.unwrap_err();
        assert!(err.contains("无写入权限"), "报错应为中文提示: {err}");
        assert!(!err.contains("os error"), "报错不可透出英文尾巴: {err}");
        assert_eq!(fs::read(&target).unwrap(), b"old-content", "原文件不可破坏");
        let leftover: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".tmp"))
            .collect();
        assert!(leftover.is_empty(), "失败后不可残留临时文件: {leftover:?}");

        let mut perms = fs::metadata(&target).unwrap().permissions();
        perms.set_readonly(false);
        fs::set_permissions(&target, perms).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn write_atomic_succeeds_and_leaves_no_tmp() {
        let dir =
            std::env::temp_dir().join(format!("chaozhou-save-ok-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("card.png");
        let data = fake_png();
        write_atomic(&target, &data).unwrap();
        assert_eq!(fs::read(&target).unwrap(), data);
        let leftover: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftover.is_empty(), "成功后也不应残留临时文件");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn detects_image_mime_and_packs_picked_file() {
        assert_eq!(
            mime_from_bytes_or_path(Path::new("x.bin"), &fake_png()),
            "image/png"
        );
        assert_eq!(
            mime_from_bytes_or_path(Path::new("x.bin"), &[0xFF, 0xD8, 0xFF, 0xE0]),
            "image/jpeg"
        );
        assert_eq!(
            mime_from_bytes_or_path(Path::new("x.bin"), b"RIFF1234WEBP"),
            "image/webp"
        );
        assert_eq!(
            mime_from_bytes_or_path(Path::new("x.bin"), b"GIF89a"),
            "image/gif"
        );
        assert_eq!(
            mime_from_bytes_or_path(Path::new("x.bin"), b"BM\x00\x00"),
            "image/bmp"
        );
        assert_eq!(
            mime_from_bytes_or_path(Path::new("card.jpg"), b"not-magic"),
            "image/jpeg"
        );
        assert_eq!(
            mime_from_bytes_or_path(Path::new("unknown.dat"), b"hello"),
            "application/octet-stream"
        );

        let dir = std::env::temp_dir().join(format!("chaozhou-pick-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let img = dir.join("sample.png");
        let body = fake_png();
        fs::write(&img, &body).unwrap();

        let packed = read_picked_file(&img).unwrap();
        let ml = u16::from_le_bytes([packed[0], packed[1]]) as usize;
        assert_eq!(
            std::str::from_utf8(&packed[2..2 + ml]).unwrap(),
            "image/png"
        );
        assert_eq!(&packed[2 + ml..], body.as_slice());

        let missing = read_picked_file(&dir.join("no-such.png")).unwrap_err();
        assert!(
            missing.contains("找不到该文件"),
            "缺失文件应报中文: {missing}"
        );
        let is_dir = read_picked_file(&dir).unwrap_err();
        assert!(is_dir.contains("不是有效文件"), "目录应拒绝: {is_dir}");

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn converts_dib_headers_to_valid_bmp_and_rejects_malformed() {
        assert!(dib_to_bmp(&[]).is_none());
        assert!(dib_to_bmp(&[0u8; 39]).is_none());

        // 24 位 BI_RGB 1x1
        let mut dib24 = vec![0u8; 44];
        dib24[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib24[4..8].copy_from_slice(&1i32.to_le_bytes());
        dib24[8..12].copy_from_slice(&1i32.to_le_bytes());
        dib24[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib24[14..16].copy_from_slice(&24u16.to_le_bytes());
        let bmp24 = dib_to_bmp(&dib24).expect("24位 DIB 应成功转 BMP");
        assert_eq!(&bmp24[0..2], b"BM");
        assert_eq!(
            u32::from_le_bytes(bmp24[2..6].try_into().unwrap()),
            (14 + dib24.len()) as u32
        );
        assert_eq!(
            u32::from_le_bytes(bmp24[10..14].try_into().unwrap()),
            14 + 40
        );
        assert_eq!(&bmp24[14..], dib24.as_slice());

        // 32 位 BITMAPINFOHEADER + BI_BITFIELDS（带 12 字节掩码）
        let mut dib_bf = vec![0u8; 40 + 12 + 4];
        dib_bf[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib_bf[14..16].copy_from_slice(&32u16.to_le_bytes());
        dib_bf[16..20].copy_from_slice(&3u32.to_le_bytes());
        let bmp_bf = dib_to_bmp(&dib_bf).expect("BI_BITFIELDS 应成功转 BMP");
        assert_eq!(
            u32::from_le_bytes(bmp_bf[10..14].try_into().unwrap()),
            14 + 40 + 12
        );

        // 8 位 2 色调色板
        let mut dib8 = vec![0u8; 40 + 8 + 4];
        dib8[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib8[14..16].copy_from_slice(&8u16.to_le_bytes());
        dib8[32..36].copy_from_slice(&2u32.to_le_bytes());
        let bmp8 = dib_to_bmp(&dib8).expect("8位调色板 DIB 应成功转 BMP");
        assert_eq!(
            u32::from_le_bytes(bmp8[10..14].try_into().unwrap()),
            14 + 40 + 8
        );

        // biSize 超过数据长度应拒绝
        let mut bad = vec![0u8; 44];
        bad[0..4].copy_from_slice(&124u32.to_le_bytes());
        assert!(dib_to_bmp(&bad).is_none());
    }

    #[test]
    fn rgba_to_dib24_aligns_odd_width_and_roundtrips_with_dib_to_bmp() {
        // 3×2 奇宽：每行 3*3=9 字节，4 字节对齐后 12 字节（填充 3 字节 0）
        // 顶行：(0,0) 透明黑 -> 白；(1,0) 红；(2,0) 半透明蓝
        // 底行：(0,1) 绿；(1,1) 白；(2,1) 黑
        let rgba = [
            0, 0, 0, 0, 255, 0, 0, 255, 0, 0, 255, 128, // y=0
            0, 255, 0, 255, 255, 255, 255, 255, 0, 0, 0, 255, // y=1
        ];
        let dib = rgba_to_dib24(3, 2, &rgba).unwrap();
        assert_eq!(dib.len(), 40 + 12 * 2);
        assert_eq!(i32::from_le_bytes(dib[4..8].try_into().unwrap()), 3);
        assert_eq!(i32::from_le_bytes(dib[8..12].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(dib[14..16].try_into().unwrap()), 24);
        assert_eq!(u32::from_le_bytes(dib[20..24].try_into().unwrap()), 24);

        // 第 0 行是原图底行 y=1
        assert_eq!(&dib[40..49], &[0, 255, 0, 255, 255, 255, 0, 0, 0]);
        assert_eq!(&dib[49..52], &[0, 0, 0], "行尾填充字节必须为 0");

        // 第 1 行是原图顶行 y=0
        assert_eq!(&dib[52..61], &[255, 255, 255, 0, 0, 255, 255, 127, 127]);
        assert_eq!(&dib[61..64], &[0, 0, 0], "行尾填充字节必须为 0");

        // 送回 dib_to_bmp 应还原合法 24 位 BMP
        let bmp = dib_to_bmp(&dib).expect("rgba_to_dib24 输出应可被 dib_to_bmp 还原");
        assert_eq!(&bmp[0..2], b"BM");
        assert_eq!(bmp.len(), 14 + dib.len());
        assert_eq!(u32::from_le_bytes(bmp[10..14].try_into().unwrap()), 54);
        assert_eq!(&bmp[14..], dib.as_slice());

        assert!(rgba_to_dib24(0, 2, &[]).is_err());
        assert!(rgba_to_dib24(2, 2, &[0u8; 4]).is_err());
    }

    #[test]
    fn pack_multi_picked_encodes_count_and_lengths() {
        assert!(pack_multi_picked(&[]).is_empty());
        let a = pack_picked("image/png", b"abc");
        let b = pack_picked("image/bmp", b"12345");
        let packed = pack_multi_picked(&[a.clone(), b.clone()]);
        assert_eq!(u32::from_le_bytes(packed[0..4].try_into().unwrap()), 2);
        let len_a = u32::from_le_bytes(packed[4..8].try_into().unwrap()) as usize;
        assert_eq!(len_a, a.len());
        assert_eq!(&packed[8..8 + len_a], a.as_slice());
        let off_b = 8 + len_a;
        let len_b = u32::from_le_bytes(packed[off_b..off_b + 4].try_into().unwrap()) as usize;
        assert_eq!(len_b, b.len());
        assert_eq!(&packed[off_b + 4..off_b + 4 + len_b], b.as_slice());
        assert_eq!(off_b + 4 + len_b, packed.len());
    }

    #[test]
    fn pick_images_from_env_clamps_to_four_and_handles_cancel() {
        assert!(pick_images_from_env("cancel", 4).unwrap().is_empty());

        let dir =
            std::env::temp_dir().join(format!("chaozhou-pick-multi-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut paths = Vec::new();
        for i in 0..6 {
            let p = dir.join(format!("img{i}.png"));
            fs::write(&p, fake_png()).unwrap();
            paths.push(p.to_string_lossy().into_owned());
        }
        let joined = paths.join(";");

        assert_eq!(pick_images_from_env(&joined, 9).unwrap().len(), 4);
        assert_eq!(pick_images_from_env(&joined, 2).unwrap().len(), 2);
        assert_eq!(pick_images_from_env(&joined, 0).unwrap().len(), 1);

        fs::remove_dir_all(&dir).unwrap();
    }
}
