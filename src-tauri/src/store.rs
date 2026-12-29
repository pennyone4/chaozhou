//! 存档：一个 JSON 文件，放在本机应用数据目录。界面按键名整块存取，这里不关心里面是什么。

use serde_json::{Map, Value};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub struct Store {
    path: PathBuf,
    pub doc: Map<String, Value>,
    /// 原件读不出来、又挪不开时记下原因：本次只读，绝不碰磁盘
    locked: Option<String>,
    /// 内存里的内容是否已经在磁盘上（上一次写盘成功）
    saved: bool,
}

impl Store {
    pub fn open(path: PathBuf) -> Self {
        let (doc, locked) = match load(&path) {
            Ok(doc) => (doc, None),
            Err(e) => (Map::new(), Some(e.to_string())),
        };
        Store {
            path,
            doc,
            locked,
            saved: true,
        }
    }

    pub fn readonly(&self) -> bool {
        self.locked.is_some()
    }

    /// 仅在内存里修旧字段（如启动时替换禁用的 F12），不碰磁盘；后续可写时 put 会重新落盘
    pub fn patch_in_memory(&mut self, key: &str, value: Value) {
        self.doc.insert(key.into(), value);
        self.saved = false;
    }

    pub fn backup(&self) -> Result<(), String> {
        if let Some(why) = &self.locked {
            return Err(why.clone());
        }
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.to_string()),
        };
        write_bytes(&self.path.with_extension("json.bak"), &bytes).map_err(|e| e.to_string())
    }

    pub fn put(&mut self, key: &str, value: Value) -> Result<(), String> {
        if let Some(why) = &self.locked {
            return Err(why.clone());
        }
        if self.saved && self.doc.get(key) == Some(&value) {
            return Ok(());
        }
        self.doc.insert(key.into(), value);
        let done = write(&self.path, &self.doc);
        self.saved = done.is_ok();
        done.map_err(|e| e.to_string())
    }

    /// 清除本机潮轴配置文件与本地缓存；若目录已空则顺手删掉空目录
    pub fn clear_all(&mut self) -> Result<(), String> {
        if let Some(why) = &self.locked {
            return Err(why.clone());
        }
        if let Some(dir) = self.path.parent() {
            if let Ok(entries) = fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    let p = entry.path();
                    if p == self.path
                        || name == "data.json"
                        || name == "data.json.bak"
                        || name == "import.log"
                        || (name.starts_with("data.broken-") && name.ends_with(".json"))
                    {
                        match fs::remove_file(&p) {
                            Ok(()) => {}
                            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                            Err(e) => return Err(e.to_string()),
                        }
                    } else if name == "updates" && p.is_dir() {
                        fs::remove_dir_all(&p).map_err(|e| e.to_string())?;
                    }
                }
            }
            let _ = fs::remove_dir(dir);
        }
        self.doc.clear();
        self.saved = true;
        Ok(())
    }
}

/// 只有文件不存在才算没有存档。出错表示磁盘上那份原件还在原处，不能覆盖。
fn load(path: &Path) -> io::Result<Map<String, Value>> {
    let mut tries = 0;
    let bytes = loop {
        match fs::read(path) {
            Ok(bytes) => break bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Map::new()),
            // 多半是杀毒或网盘一时占着，等一等再读
            Err(e) if tries == 10 => return Err(e),
            Err(_) => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    };
    if let Ok(doc) = serde_json::from_slice(&bytes) {
        return Ok(doc);
    }
    // 文件坏了就留一份原件，绝不直接覆盖用户的轴
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    fs::rename(path, path.with_extension(format!("broken-{t}.json")))?;
    Ok(Map::new())
}

/// 先写临时文件、落盘，再替换：写到一半断电，也还留着上一份完整的
fn write(path: &Path, doc: &Map<String, Value>) -> io::Result<()> {
    write_bytes(path, &serde_json::to_vec_pretty(doc)?)
}

fn write_bytes(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    let mut file = fs::File::create(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::windows::fs::OpenOptionsExt;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("chaozhou-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn backup_preserves_exact_bytes_and_replaces_old_copy() {
        let original = b"{  \"axes\": [] }\r\n";
        let (d, p) = with_file("backup", original);
        let mut s = Store::open(p);
        let bak = d.join("data.json.bak");
        fs::write(&bak, b"old").unwrap();
        s.backup().unwrap();
        s.put("axes", json!([1])).unwrap();
        assert_eq!(fs::read(bak).unwrap(), original);
        assert_eq!(fs::read_dir(&d).unwrap().count(), 2);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn backup_without_save_is_a_noop() {
        let d = dir("missing");
        Store::open(d.join("data.json")).backup().unwrap();
        assert!(!d.exists());
    }

    #[test]
    fn backup_respects_read_only_lock() {
        let (d, p) = with_file("locked-backup", b"{}");
        let mut s = Store::open(p.clone());
        s.locked = Some("locked".into());
        assert!(s.backup().is_err());
        assert_eq!(fs::read(p).unwrap(), b"{}");
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn saves_and_reads_back() {
        let d = dir("roundtrip");
        let p = d.join("data.json");
        let mut s = Store::open(p.clone());
        s.put("axes", json!([{"name": "站场轴"}])).unwrap();
        s.put("cur", json!("a1")).unwrap();
        let again = Store::open(p);
        assert_eq!(again.doc["axes"][0]["name"], "站场轴");
        assert_eq!(again.doc["cur"], "a1");
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn keeps_a_copy_of_a_broken_file() {
        let d = dir("broken");
        fs::create_dir_all(&d).unwrap();
        let p = d.join("data.json");
        fs::write(&p, b"{ not json").unwrap();
        let mut s = Store::open(p);
        assert!(s.doc.is_empty());
        s.put("cur", json!("x")).unwrap();
        let kept = fs::read_dir(&d).unwrap().filter_map(|e| e.ok()).any(|e| {
            e.file_name().to_string_lossy().contains("broken")
                && fs::read(e.path()).unwrap() == b"{ not json"
        });
        assert!(kept);
        fs::remove_dir_all(d).unwrap();
    }

    /// 模拟杀毒、网盘把文件占着。share：别人还能做什么（0 什么都不行，1 只能读）
    fn hold(p: &Path, share: u32) -> fs::File {
        fs::OpenOptions::new()
            .read(true)
            .share_mode(share)
            .open(p)
            .unwrap()
    }

    fn with_file(name: &str, bytes: &[u8]) -> (PathBuf, PathBuf) {
        let d = dir(name);
        fs::create_dir_all(&d).unwrap();
        let p = d.join("data.json");
        fs::write(&p, bytes).unwrap();
        (d, p)
    }

    #[test]
    fn waits_for_a_briefly_busy_file() {
        let (d, p) = with_file("brief", br#"{"cur":"a1"}"#);
        let held = hold(&p, 0);
        let free = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(held);
        });
        assert_eq!(Store::open(p).doc["cur"], "a1");
        free.join().unwrap();
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn never_overwrites_a_save_it_could_not_read() {
        let original = br#"{"axes":[1]}"#;
        let (d, p) = with_file("locked", original);
        let held = hold(&p, 0);
        let mut s = Store::open(p.clone());
        drop(held);
        assert!(s.put("cur", json!("x")).is_err());
        assert_eq!(fs::read(&p).unwrap(), original);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn never_overwrites_a_broken_file_it_could_not_set_aside() {
        let (d, p) = with_file("stuck", b"{ not json");
        let held = hold(&p, 1);
        let mut s = Store::open(p.clone());
        drop(held);
        assert!(s.put("cur", json!("x")).is_err());
        assert_eq!(fs::read(&p).unwrap(), b"{ not json");
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn reports_readonly_flag_accurately() {
        let d_missing = dir("ro-missing");
        assert!(!Store::open(d_missing.join("data.json")).readonly());

        let (d_broken, p_broken) = with_file("ro-broken", b"{ not json");
        assert!(!Store::open(p_broken).readonly());
        fs::remove_dir_all(d_broken).unwrap();

        let (d_busy, p_busy) = with_file("ro-busy", br#"{"axes":[1]}"#);
        let held_busy = hold(&p_busy, 0);
        assert!(Store::open(p_busy).readonly());
        drop(held_busy);
        fs::remove_dir_all(d_busy).unwrap();

        let (d_stuck, p_stuck) = with_file("ro-stuck", b"{ not json");
        let held_stuck = hold(&p_stuck, 1);
        assert!(Store::open(p_stuck).readonly());
        drop(held_stuck);
        fs::remove_dir_all(d_stuck).unwrap();
    }

    #[test]
    fn never_reports_a_failed_save_as_done() {
        let (d, p) = with_file("busy", br#"{"cur":"old"}"#);
        let mut s = Store::open(p.clone());
        let held = hold(&p, 0);
        assert!(s.put("cur", json!("new")).is_err());
        assert!(
            s.put("cur", json!("new")).is_err(),
            "磁盘上还是旧的，不能说存好了"
        );
        drop(held);
        s.put("cur", json!("new")).unwrap();
        assert_eq!(Store::open(p).doc["cur"], "new");
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn clear_all_removes_config_files_and_empty_dir() {
        let d = dir("clear-all");
        let p = d.join("data.json");
        let mut s = Store::open(p.clone());
        s.put("cur", json!("a1")).unwrap();
        s.backup().unwrap();
        fs::write(d.join("import.log"), b"log").unwrap();
        fs::write(d.join("data.broken-123.json"), b"broken").unwrap();
        fs::create_dir_all(d.join("updates")).unwrap();
        fs::write(d.join("updates").join("app.tmp"), b"bin").unwrap();

        s.clear_all().unwrap();
        assert!(s.doc.is_empty());
        assert!(s.saved);
        assert!(!d.exists(), "仅含潮轴配置时应清空并删掉空目录");
    }

    #[test]
    fn clear_all_keeps_non_empty_dir_and_respects_readonly() {
        let d = dir("clear-keep");
        let p = d.join("data.json");
        let mut s = Store::open(p.clone());
        s.put("cur", json!("a1")).unwrap();
        fs::write(d.join("other.txt"), b"keep").unwrap();

        s.clear_all().unwrap();
        assert!(!p.exists());
        assert!(d.join("other.txt").exists());
        assert!(d.exists());

        fs::write(&p, b"{}").unwrap();
        s.locked = Some("locked".into());
        assert!(s.clear_all().is_err());
        assert!(p.exists());
        fs::remove_dir_all(d).unwrap();
    }
}
