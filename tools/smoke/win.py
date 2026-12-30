"""冒烟测试助手：开一个假的鸣潮窗口，查询自己悬浮窗的位置和样式。不发送任何按键或鼠标。
只碰自己开的那个假窗口（开的时候打了记号）。别的虚幻引擎游戏类名也叫 UnrealWindow，绝不能挪它、关它。

  python win.py fake 图片 x y 宽 高 秒数      开假窗口（类名 UnrealWindow，标题 鸣潮）
  python win.py info | front=game | front=main | at=x,y | move=x,y,w,h | close | grab=文件 | others（别的虚幻窗口有几个）
  python win.py taken=F9,Ctrl+F9    这些键里哪些已被别人占用（试着登记，登记上了立刻放掉）
"""
import ctypes as C
import json
import sys
import time
from ctypes import wintypes as W

sys.stdout.reconfigure(encoding="utf-8")
sys.stderr.reconfigure(encoding="utf-8")

u = C.WinDLL("user32", use_last_error=True)
u.SetProcessDpiAwarenessContext(C.c_void_p(-4))
for f, res, args in [
    ("FindWindowW", W.HWND, [W.LPCWSTR, W.LPCWSTR]), ("FindWindowExW", W.HWND, [W.HWND, W.HWND, W.LPCWSTR, W.LPCWSTR]),
    ("RegisterHotKey", W.BOOL, [W.HWND, C.c_int, W.UINT, W.UINT]), ("UnregisterHotKey", W.BOOL, [W.HWND, C.c_int]),
    ("SetPropW", W.BOOL, [W.HWND, W.LPCWSTR, W.HANDLE]),("GetPropW", W.HANDLE, [W.HWND, W.LPCWSTR]), ("GetForegroundWindow", W.HWND, []), ("SetForegroundWindow", W.BOOL, [W.HWND]),
    ("WindowFromPoint", W.HWND, [W.POINT]), ("GetAncestor", W.HWND, [W.HWND, W.UINT]), ("GetWindowLongW", C.c_long, [W.HWND, C.c_int]),
    ("GetWindowRect", W.BOOL, [W.HWND, C.POINTER(W.RECT)]), ("IsWindowVisible", W.BOOL, [W.HWND]), ("PostMessageW", W.BOOL, [W.HWND, W.UINT, W.WPARAM, W.LPARAM]),
    ("SetWindowPos", W.BOOL, [W.HWND, W.HWND, C.c_int, C.c_int, C.c_int, C.c_int, W.UINT]), ("DefWindowProcW", C.c_ssize_t, [W.HWND, W.UINT, W.WPARAM, W.LPARAM]),
    ("CreateWindowExW", W.HWND, [W.DWORD, W.LPCWSTR, W.LPCWSTR, W.DWORD, C.c_int, C.c_int, C.c_int, C.c_int, W.HWND, W.HMENU, W.HINSTANCE, C.c_void_p]),
]:
    fn = getattr(u, f)
    fn.restype, fn.argtypes = res, args


MARK = "ChaoZhouSmoke"


def unreal():
    """所有虚幻引擎窗口：（自己开的假窗口，别人的）"""
    mine, others, h = None, [], None
    while h := u.FindWindowExW(None, h, "UnrealWindow", None):
        if u.GetPropW(h, MARK):
            mine = mine or h
        else:
            others.append(h)
    return mine, others


def fake(img, x, y, w, h, life):
    from PIL import Image, ImageWin

    class Paint(C.Structure):
        _fields_ = [("hdc", W.HDC), ("e", W.BOOL), ("rc", W.RECT), ("a", W.BOOL), ("b", W.BOOL), ("r", C.c_byte * 32)]

    proc_t = C.WINFUNCTYPE(C.c_ssize_t, W.HWND, W.UINT, W.WPARAM, W.LPARAM)

    class Class(C.Structure):
        _fields_ = [("style", W.UINT), ("proc", proc_t), ("a", C.c_int), ("b", C.c_int), ("inst", W.HINSTANCE), ("icon", W.HICON),
                    ("cur", W.HANDLE), ("br", W.HBRUSH), ("menu", W.LPCWSTR), ("name", W.LPCWSTR)]

    u.BeginPaint.restype, u.BeginPaint.argtypes, u.EndPaint.argtypes = W.HDC, [W.HWND, C.POINTER(Paint)], [W.HWND, C.POINTER(Paint)]
    dib = ImageWin.Dib(Image.open(img).convert("RGB").resize((w, h)))

    def proc(hw, m, a, b):
        if m == 0x0F:  # WM_PAINT
            p = Paint()
            dc = u.BeginPaint(hw, C.byref(p))
            dib.draw(ImageWin.HDC(dc), (0, 0, w, h))
            u.EndPaint(hw, C.byref(p))
            return 0
        if m == 0x02:  # WM_DESTROY
            u.PostQuitMessage(0)
        return u.DefWindowProcW(hw, m, a, b)

    cls = Class(0, proc_t(proc), 0, 0, None, None, None, None, None, "UnrealWindow")
    u.RegisterClassW(C.byref(cls))
    hw = u.CreateWindowExW(0, "UnrealWindow", "鸣潮  ", 0x90000000, x, y, w, h, None, None, None, None)
    u.SetPropW(hw, MARK, 1)
    u.SetTimer(hw, 1, 200, None)
    end, msg = time.time() + life, W.MSG()
    while u.GetMessageW(C.byref(msg), None, 0, 0) > 0 and time.time() < end:
        u.DispatchMessageW(C.byref(msg))


NAMED_VK = {
    "Insert": 0x2D,
    "Delete": 0x2E,
    "Home": 0x24,
    "End": 0x23,
    "PageUp": 0x21,
    "PageDown": 0x22,
}


def taken(key):
    """键有没有被占用：试着登记，报 1409 就是被占了；登记上了立刻放掉。不发送任何按键。支持 F 键与常见功能键。"""
    mods, name = (0x2, key[5:]) if key.startswith("Ctrl+") else (0, key)
    vk = NAMED_VK[name] if name in NAMED_VK else 0x6F + int(name[1:])
    if u.RegisterHotKey(None, 1, mods, vk):
        u.UnregisterHotKey(None, 1)
        return False
    err = C.get_last_error()
    if err != 1409:
        sys.exit(f"查不了 {key}，错误码 {err}")
    return True


def main():
    if sys.argv[1] == "fake":
        return fake(sys.argv[2], *map(int, sys.argv[3:7]), float(sys.argv[7]))
    over, work, (game, others) = u.FindWindowW("Tauri Window", "潮轴悬浮窗"), u.FindWindowW("Tauri Window", "潮轴"), unreal()
    name = {h: n for h, n in [(over, "overlay"), (work, "main"), (game, "game")] if h}

    def rect(h):
        r = W.RECT()
        u.GetWindowRect(h, C.byref(r))
        return [r.left, r.top, r.right - r.left, r.bottom - r.top]

    def idle():  # 距离上次有人动键鼠过了几秒
        class Last(C.Structure):
            _fields_ = [("size", W.UINT), ("time", W.DWORD)]

        x = Last(8, 0)
        u.GetLastInputInfo(C.byref(x))
        return ((C.windll.kernel32.GetTickCount() & 0xFFFFFFFF) - x.time) / 1000

    def cls(h):  # 只报窗口类名，不读别人的标题
        b = C.create_unicode_buffer(64)
        u.GetClassNameW(W.HWND(h), b, 64)
        return b.value

    for a in sys.argv[1:]:
        c, _, v = a.partition("=")
        if c in ("front", "move", "close", "grab") and not (work if v == "main" else game):
            sys.exit("假窗口不在了，什么都不动")
        if c == "others":
            print(len(others))
        elif c == "taken":
            print(json.dumps([k for k in v.split(",") if taken(k)]))
        elif c == "info":
            print(json.dumps({"rect": rect(over), "visible": bool(u.IsWindowVisible(over)), "ex": u.GetWindowLongW(over, -20) & 0xFFFFFFFF, "front": name.get(u.GetForegroundWindow(), "other"), "title": cls(u.GetForegroundWindow()), "idle": idle()}))
        elif c == "front":
            target = game if v == "game" else work
            u.SetForegroundWindow(target)
            time.sleep(0.45)
            for _ in range(3):
                if u.GetForegroundWindow() == target:
                    break
                u.SetForegroundWindow(target)
                time.sleep(0.3)
            fg = u.GetForegroundWindow()
            if fg != target:
                sys.exit(f"前台切不过去（目标 {v}，当前最前类名 {cls(fg)}）")
        elif c == "at":
            print(name.get(u.GetAncestor(u.WindowFromPoint(W.POINT(*map(int, v.split(",")))), 2), "other"))
        elif c == "move":
            u.SetWindowPos(game, None, *map(int, v.split(",")), 0x14)
        elif c == "close":
            u.PostMessageW(game, 0x10, 0, 0)
        elif c == "grab":
            from PIL import ImageGrab
            x, y, w, h = rect(game)
            ImageGrab.grab((x, y, x + w, y + h)).save(v)


main()
