//! 快捷键。只用系统公开的 RegisterHotKey：系统替我们认几个指定的键，不监听键盘，也不发送按键。
//! 只在需要时才占用（见 main.rs 的 wanted_keys），切到别的软件里这些键照常归别人用。

use std::sync::{mpsc, Arc, Mutex};
use windows::Win32::{
    Foundation::{LPARAM, WPARAM},
    System::Threading::GetCurrentThreadId,
    UI::{
        Input::KeyboardAndMouse::{
            RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL,
            MOD_NOREPEAT, MOD_SHIFT,
        },
        WindowsAndMessaging::{
            GetMessageW, PeekMessageW, PostThreadMessageW, MSG, PM_NOREMOVE, WM_APP, WM_HOTKEY,
        },
    },
};

pub const ACTIONS: [&str; 5] = ["show", "cycle", "next", "prev", "edit"];
const WAKE: u32 = WM_APP + 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Key {
    mods: u32,
    vk: u32,
}

fn strip_mods(text: &str) -> (u32, &str) {
    let mut mods = 0;
    let mut rest = text;
    for (name, bit) in [
        ("Ctrl+", MOD_CONTROL.0),
        ("Alt+", MOD_ALT.0),
        ("Shift+", MOD_SHIFT.0),
    ] {
        if let Some(r) = rest.strip_prefix(name) {
            mods |= bit;
            rest = r;
        }
    }
    (mods, rest)
}

/// 是否为系统保留给调试器的 F12 或它的任意组合键
pub fn is_f12(text: &str) -> bool {
    let (_, rest) = strip_mods(text);
    rest.strip_prefix('F')
        .and_then(|n| n.parse::<u32>().ok())
        .is_some_and(|n| n == 12)
}

/// 界面里的写法（F9、Ctrl+F9、Alt+Q）转成系统键码。
/// 单独的字母、数字、空格以及系统保留的 F12 一律不收：登记以后游戏就收不到这个键了。
pub fn parse(text: &str) -> Option<Key> {
    let (mods, rest) = strip_mods(text);
    let named = match rest {
        "Insert" => 0x2D,
        "Delete" => 0x2E,
        "Home" => 0x24,
        "End" => 0x23,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "Pause" => 0x13,
        "ScrollLock" => 0x91,
        _ => 0,
    };
    if named != 0 {
        return Some(Key { mods, vk: named });
    }
    if let Some(n) = rest.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()) {
        return ((1..=24).contains(&n) && n != 12).then_some(Key { mods, vk: 0x6F + n });
    }
    let mut chars = rest.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphanumeric() && mods & (MOD_CONTROL.0 | MOD_ALT.0) != 0 => {
            Some(Key {
                mods,
                vk: c.to_ascii_uppercase() as u32,
            })
        }
        _ => None,
    }
}

pub type Binds = Vec<(String, Key)>;

/// 要登记的全部组合。没写 Shift 的键，按住 Shift 时也算数：游戏里 Shift 是闪避，冲刺中按 F9 不该没反应。
fn expand(binds: &Binds, active: &[&str]) -> Vec<(String, Key, bool)> {
    let mut out = Vec::new();
    for (action, key) in binds.iter().filter(|(a, _)| active.contains(&a.as_str())) {
        out.push((action.clone(), *key, true));
        let with_shift = Key {
            mods: key.mods | MOD_SHIFT.0,
            vk: key.vk,
        };
        if with_shift != *key && !binds.iter().any(|(_, k)| *k == with_shift) {
            out.push((action.clone(), with_shift, false));
        }
    }
    out
}

#[derive(Default)]
struct Want {
    binds: Binds,
    active: Vec<&'static str>,
}

pub struct Keys {
    thread: u32,
    want: Arc<Mutex<Want>>,
}

impl Keys {
    /// on_press 收到动作名；on_failed 收到被别的软件占用、登记不上的动作名。
    pub fn start(
        on_press: impl Fn(&str) + Send + 'static,
        on_failed: impl Fn(Vec<String>) + Send + 'static,
    ) -> Self {
        let want = Arc::new(Mutex::new(Want::default()));
        let (tx, rx) = mpsc::channel();
        let shared = want.clone();
        std::thread::spawn(move || unsafe {
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE); // 先建好消息队列，再把线程号交出去
            let _ = tx.send(GetCurrentThreadId());
            let mut held: Vec<(i32, String, Key)> = Vec::new();
            let mut next_id = 1;
            let mut told: Vec<String> = Vec::new();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                match msg.message {
                    WM_HOTKEY => {
                        if let Some((_, action, _)) =
                            held.iter().find(|h| h.0 == msg.wParam.0 as i32)
                        {
                            on_press(action);
                        }
                    }
                    WAKE => {
                        let (binds, active) = {
                            let w = shared.lock().unwrap();
                            (w.binds.clone(), w.active.clone())
                        };
                        let wanted = expand(&binds, &active);
                        held.retain(|(id, action, key)| {
                            let keep = wanted.iter().any(|(a, k, _)| a == action && k == key);
                            if !keep {
                                let _ = UnregisterHotKey(None, *id);
                            }
                            keep
                        });
                        let mut failed = Vec::new();
                        for (action, key, main) in expand(&binds, &ACTIONS) {
                            if held.iter().any(|(_, a, k)| *a == action && *k == key) {
                                continue;
                            }
                            let keep = wanted.iter().any(|(a, k, _)| *a == action && *k == key);
                            if !keep && !main {
                                continue;
                            }
                            let mods = HOT_KEY_MODIFIERS(key.mods) | MOD_NOREPEAT;
                            if RegisterHotKey(None, next_id, mods, key.vk).is_ok() {
                                if keep {
                                    held.push((next_id, action, key));
                                } else {
                                    let _ = UnregisterHotKey(None, next_id); // 只是试一下有没有被占用
                                }
                                next_id += 1;
                            } else if main {
                                failed.push(action);
                            }
                        }
                        if failed != told {
                            told = failed.clone();
                            on_failed(failed);
                        }
                    }
                    _ => {}
                }
            }
        });
        Keys {
            thread: rx.recv().unwrap_or(0),
            want,
        }
    }

    fn wake(&self) {
        unsafe {
            let _ = PostThreadMessageW(self.thread, WAKE, WPARAM(0), LPARAM(0));
        }
    }

    pub fn set_binds(&self, binds: Binds) {
        self.want.lock().unwrap().binds = binds;
        self.wake();
    }

    pub fn set_active(&self, active: Vec<&'static str>) {
        self.want.lock().unwrap().active = active;
        self.wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_common_keys() {
        assert_eq!(parse("F9"), Some(Key { mods: 0, vk: 0x78 }));
        assert_eq!(parse("F11"), Some(Key { mods: 0, vk: 0x7A }));
        assert_eq!(
            parse("Ctrl+F9"),
            Some(Key {
                mods: MOD_CONTROL.0,
                vk: 0x78
            })
        );
        assert_eq!(
            parse("Ctrl+Alt+Shift+PageUp"),
            Some(Key { mods: 7, vk: 0x21 })
        );
        assert_eq!(
            parse("Alt+q"),
            Some(Key {
                mods: MOD_ALT.0,
                vk: 'Q' as u32
            })
        );
    }

    #[test]
    fn refuses_f12_and_allows_neighbors() {
        for k in ["F12", "Ctrl+F12", "Alt+F12", "Shift+F12", "Alt+Shift+F12"] {
            assert_eq!(parse(k), None, "{k}");
            assert!(is_f12(k), "{k}");
        }
        assert_eq!(parse("F11"), Some(Key { mods: 0, vk: 0x7A }));
        assert_eq!(parse("F13"), Some(Key { mods: 0, vk: 0x7C }));
        assert!(!is_f12("F11"));
        assert!(!is_f12("F13"));
    }

    #[test]
    fn refuses_keys_the_game_needs() {
        for k in [
            "W", "1", " ", "Shift+E", "Tab", "Enter", "ArrowUp", "F25", "F0", "", "Ctrl+",
        ] {
            assert_eq!(parse(k), None, "{k}");
        }
    }

    #[test]
    fn plain_keys_also_work_while_dodging() {
        let binds: Binds = vec![
            ("next".into(), parse("F9").unwrap()),
            ("prev".into(), parse("Ctrl+F9").unwrap()),
        ];
        let all = expand(&binds, &["next"]);
        assert_eq!(all.len(), 2);
        assert!(all.iter().all(|(a, _, _)| a == "next"));
        assert_eq!(all[1].1, parse("Shift+F9").unwrap());
    }

    #[test]
    fn shift_variant_never_steals_another_bind() {
        let binds: Binds = vec![
            ("next".into(), parse("F9").unwrap()),
            ("prev".into(), parse("Shift+F9").unwrap()),
        ];
        let all = expand(&binds, &["next", "prev"]);
        assert_eq!(
            all.iter()
                .filter(|(_, k, _)| *k == parse("Shift+F9").unwrap())
                .count(),
            1
        );
        assert_eq!(
            all.iter()
                .find(|(_, k, _)| *k == parse("Shift+F9").unwrap())
                .unwrap()
                .0,
            "prev"
        );
    }
}
