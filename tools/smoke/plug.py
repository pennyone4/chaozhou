"""冒烟测试助手：假装 ReShade 插件。只打开潮轴自己建的那块共享内存，不碰别的进程。布局见 src-tauri/src/plug.rs。

  python plug.py beat 宽 高 秒数 [画面.jpg]   一直打心跳并报画面大小；打上第一下时印一行 beating。
                                      给了画面就当它是游戏画面（拉到 宽x高），潮轴问哪一块就给哪一块
  python plug.py read [图.png]        读现在的设置和图，印一行 JSON；给了文件名就把图叠在灰底上存出来
  python plug.py party [图.png]       潮轴问到第几次、答到第几次，要的是哪一块；给了文件名就把答的那块存出来（只认每点 4 字节的）
  python plug.py scene 截图 输出         把 16:9 截图的队伍栏拉到本机屏幕的大小，存成假游戏 game12 认的格式（环境变量 GAME_PIC）
  python plug.py ruler 尺子           把现在的图连位置存成文件
  python plug.py check 截图.png 尺子  游戏截图里，实心白字处和只有雾处的平均亮度
"""
import ctypes as C
import hashlib
import json
import struct
import sys
import threading
import time
from ctypes import wintypes as W

k = C.WinDLL("kernel32", use_last_error=True)
k.OpenFileMappingW.restype, k.OpenFileMappingW.argtypes = W.HANDLE, [W.DWORD, W.BOOL, W.LPCWSTR]
k.MapViewOfFile.restype, k.MapViewOfFile.argtypes = C.c_void_p, [W.HANDLE, W.DWORD, W.DWORD, W.DWORD, C.c_size_t]
k.UnmapViewOfFile.restype, k.UnmapViewOfFile.argtypes = W.BOOL, [C.c_void_p]
k.CloseHandle.restype, k.CloseHandle.argtypes = W.BOOL, [W.HANDLE]

MAX_W, MAX_H = 5120, 1792
TEXT_AT = 128
MIST_AT = TEXT_AT + MAX_W * MAX_H * 4
PARTY_AT = MIST_AT + (MAX_W // 4) * (MAX_H // 4)
MOVE_AT = PARTY_AT + 512 * 1024 * 8
MIST2_AT = MOVE_AT + 1024
SIZE = MIST2_AT + (MAX_W // 4) * (MAX_H // 4)
BENCH_MAGIC = 0x4E425A43


def open_shared():
    for _ in range(200):
        handle = k.OpenFileMappingW(0x0006, False, "Local\\ChaoZhouStrip3")  # 读和写；与 VERSION 一致，改版本时一起改
        if handle:
            base = k.MapViewOfFile(handle, 0x0006, 0, 0, 0)
            if base and C.string_at(base, 4) == b"CZSP":
                return base
        time.sleep(0.02)
    sys.exit("没有潮轴那块共享内存")


def read_bench():
    handle = k.OpenFileMappingW(0x0006, False, "Local\\ChaoZhouBench")
    if not handle:
        return {}
    base = k.MapViewOfFile(handle, 0x0006, 0, 0, 48)
    if not base:
        k.CloseHandle(handle)
        return {}
    try:
        magic, _slow, frames, cost_sum, cost_max, moved, freq = struct.unpack_from("<IIQQQQQ", C.string_at(base, 48), 0)
        if magic != BENCH_MAGIC or not freq:
            return {}
        C.c_uint64.from_address(base + 8).value = 0
        C.c_uint64.from_address(base + 16).value = 0
        C.c_uint64.from_address(base + 24).value = 0
        avg_us = round(cost_sum * 1e6 / freq / frames, 1) if frames else 0.0
        max_us = round(cost_max * 1e6 / freq, 1)
        return {"cost_avg": avg_us, "cost_max": max_us, "moved": moved}
    finally:
        k.UnmapViewOfFile(base)
        k.CloseHandle(handle)


def set_slow(factor):
    handle = k.OpenFileMappingW(0x0006, False, "Local\\ChaoZhouBench")
    if not handle:
        sys.exit("没有测量共享内存")
    base = k.MapViewOfFile(handle, 0x0006, 0, 0, 48)
    if not base:
        k.CloseHandle(handle)
        sys.exit("映射测量共享内存失败")
    try:
        C.c_uint32.from_address(base + 4).value = max(1, int(factor))
    finally:
        k.UnmapViewOfFile(base)
        k.CloseHandle(handle)


def answer(base, scene):
    """潮轴问了就把那一块给它，写法和真插件一样：像素、宽高、格式都写完，最后写答到第几次"""
    ask = C.c_uint32.from_address(base + 96).value
    if ask == C.c_uint32.from_address(base + 100).value:
        return False
    x, y, w, h = struct.unpack("<IIII", C.string_at(base + 80, 16))
    part = scene.crop((x, y, x + w, y + h)).tobytes()
    C.memmove(base + PARTY_AT, part, len(part))
    C.memmove(base + 104, struct.pack("<IIII", w, h, 2, 1), 16)  # 8 位红绿蓝，普通屏
    C.c_uint32.from_address(base + 100).value = ask
    return True


def party(png=None):
    base = open_shared()
    x, y, w, h, ask, got, gw, gh, kind, space = struct.unpack("<IIIIIIIIII", C.string_at(base + 80, 40))
    if png and kind in (1, 2, 3):
        from PIL import Image

        raw = C.string_at(base + PARTY_AT, gw * gh * 4)
        if kind == 1:  # 10 位的只留高 8 位，够看就行
            raw = b"".join(struct.pack("<BBBB", v >> 2 & 255, v >> 12 & 255, v >> 22 & 255, 255) for (v,) in struct.iter_unpack("<I", raw))
        Image.frombuffer("RGBA", (gw, gh), raw, "raw", "BGRA" if kind == 3 else "RGBA", 0, 1).convert("RGB").save(png)
    print(json.dumps({"want": [x, y, w, h], "ask": ask, "got": got, "size": [gw, gh], "kind": kind, "space": space}))


def scene(shot, out):
    """左 上 宽 高（像素）接红绿蓝像素。队伍栏贴着右边和顶边，单位换算和潮轴的一样"""
    from PIL import Image

    u = C.WinDLL("user32")
    u.SetProcessDpiAwarenessContext(C.c_void_p(-4))
    sw, sh = u.GetSystemMetrics(0), u.GetSystemMetrics(1)
    im, k = Image.open(shot).convert("RGBA"), min(sw / 1920, sh / 1080)
    s = im.width / 1920
    w, h = round(240 * k), round(470 * k)
    x, y = sw - w, round(125 * k)
    part = im.resize((w, h), Image.BILINEAR, box=(im.width - w / k * s, y / k * s, im.width, (y + h) / k * s))
    with open(out, "wb") as f:
        f.write(struct.pack("<IIII", x, y, w, h) + part.tobytes())


def plain_lut():
    """PQ 码（0 到 255）换成普通屏 8 位明暗，照 _collab/reference/party-live.py 的 plain"""
    out = []
    for a in range(256):
        e = (a / 255.0) ** (32.0 / 2523.0)
        l = max(e - 3424.0 / 4096.0, 0.0) / (2413.0 / 128.0 - 2392.0 / 128.0 * e)
        l = (l ** (16384.0 / 2610.0)) * 10000.0 / 203.0
        s = l * 12.92 if l <= 0.0031308 else 1.055 * (l ** (1.0 / 2.4)) - 0.055
        out.append(max(0, min(255, int(round(s * 255.0)))))
    return out


def make_scene(w, h, spec, lut):
    from PIL import Image

    u = min(w / 1920.0, h / 1080.0)
    px, py = w - round(230 * u), round(140 * u)
    pw, ph = round(200 * u), round(440 * u)
    parts = spec.strip().split(" ", 1)
    cmd = parts[0]
    arg = parts[1].strip() if len(parts) > 1 else ""
    if cmd == "black":
        return Image.new("RGBA", (w, h), (0, 0, 0, 255))
    if cmd == "pattern":
        seed = int(arg or "1")
        strip = Image.new("L", (200, 440))
        strip.putdata([((x * 3 + y + seed * 41) % 180) + 35 for y in range(440) for x in range(200)])
        im = Image.new("RGBA", (w, h), (60, 60, 60, 255))
        im.paste(strip.convert("RGBA").resize((pw, ph), Image.BILINEAR), (px, py))
        return im
    if cmd == "strip_pq":
        raw = Image.open(arg).convert("L")
        if raw.getextrema()[1] < 20:
            return Image.new("RGBA", (w, h), (0, 0, 0, 255))
        mapped = raw.point(lut).convert("RGBA").resize((pw, ph), Image.BILINEAR)
        im = Image.new("RGBA", (w, h), (40, 40, 40, 255))
        im.paste(mapped, (px, py))
        return im
    if cmd == "strip_duo_key":
        # 保留键鼠前两格真实头像与圆标，第 3 格区域换成低分背景，用于测键鼠双人切人
        raw = Image.open(arg).convert("L")
        bg = Image.new("L", (200, 130), 42)
        raw = raw.copy()
        raw.paste(bg, (0, 310))
        mapped = raw.point(lut).convert("RGBA").resize((pw, ph), Image.BILINEAR)
        im = Image.new("RGBA", (w, h), (40, 40, 40, 255))
        im.paste(mapped, (px, py))
        return im
    if cmd == "strip_duo_pad":
        # 把手柄前两格整体下移半格（+66px），用于测手柄双人半格位置与切人
        raw = Image.open(arg).convert("L")
        out = Image.new("L", (200, 440), 42)
        out.paste(raw.crop((0, 0, 200, 270)), (0, round(131.5 * 0.5)))
        mapped = out.point(lut).convert("RGBA").resize((pw, ph), Image.BILINEAR)
        im = Image.new("RGBA", (w, h), (40, 40, 40, 255))
        im.paste(mapped, (px, py))
        return im
    if cmd == "image":
        return Image.open(arg).convert("RGBA").resize((w, h))
    return None


def beat(w, h, life, scene=None):
    state = {"scene": None, "paused": False, "allow": 0}
    lock = threading.Lock()
    if scene:
        from PIL import Image

        state["scene"] = Image.open(scene).convert("RGBA").resize((w, h))
    lut = plain_lut()

    def listen():
        while True:
            raw = sys.stdin.buffer.readline()
            if not raw:
                break
            line = raw.decode("utf-8", "replace").strip()
            if not line:
                continue
            if line == "pause":
                with lock:
                    state["paused"] = True
                    state["allow"] = 0
                print("paused", flush=True)
                continue
            if line == "resume":
                with lock:
                    state["paused"] = False
                    state["allow"] = 0
                print("resumed", flush=True)
                continue
            if line == "once":
                with lock:
                    state["paused"] = True
                    state["allow"] = 1
                continue
            im = make_scene(w, h, line, lut)
            if im is not None:
                with lock:
                    state["scene"] = im
                print("swapped", flush=True)

    threading.Thread(target=listen, daemon=True).start()
    base = open_shared()
    C.c_uint32.from_address(base + 72).value = w
    C.c_uint32.from_address(base + 76).value = h
    stamp, t = C.c_uint64.from_address(base + 64), C.c_int64()
    end, said = time.time() + life, False
    while time.time() < end:
        k.QueryPerformanceCounter(C.byref(t))
        stamp.value = t.value
        with lock:
            cur = state["scene"]
            can_answer = (not state["paused"]) or (state["allow"] > 0)
            was_once = state["paused"] and state["allow"] > 0
        if cur is not None and can_answer and answer(base, cur):
            if was_once:
                with lock:
                    state["allow"] = max(0, state["allow"] - 1)
                print("answered", flush=True)
        if not said:
            print("beating", flush=True)
            said = True
        time.sleep(0.01)


def snapshot():
    """一份前后一致的设置和图（v3 只保留 body 范围内的文字，留白里的退场小图清零）"""
    base = open_shared()
    for _ in range(500):
        head = C.string_at(base, 56)
        version, seq, image = struct.unpack_from("<III", head, 4)
        opacity, dim, sigma, x, y, w, h, mw, mh = struct.unpack_from("<fffiiIIII", head, 16)
        if seq % 2 == 0 and w <= MAX_W and h <= MAX_H:
            text, mist = C.string_at(base + TEXT_AT, w * h * 4), C.string_at(base + MIST_AT, mw * mh)
            mv_info = None
            if version >= 3:
                mv_raw = C.string_at(base + MOVE_AT, 512)
                cnt, _pad, born, btop, bbot, utop, ubot = struct.unpack_from("<IIQIIII", mv_raw, 0)
                pieces = []
                for idx in range(min(cnt, 10)):
                    sx, sy, sw, sh, x0, y0, s0, a0, x1, y1, s1, a1, fade_ms, _p = struct.unpack_from("<HHHHfffffffffI", mv_raw, 32 + idx * 48)
                    pieces.append({"sx": sx, "sy": sy, "sw": sw, "sh": sh, "x0": round(x0, 2), "y0": round(y0, 2), "s0": round(s0, 4), "a0": round(a0, 4), "x1": round(x1, 2), "y1": round(y1, 2), "s1": round(s1, 4), "a1": round(a1, 4), "fade_ms": round(fade_ms, 1)})
                mv_info = {"count": cnt, "born": born, "body_top": btop, "body_bottom": bbot, "used_top": utop, "used_bottom": ubot, "pieces": pieces}
            if C.c_uint32.from_address(base + 8).value == seq:
                break
        time.sleep(0.005)
    else:
        sys.exit("一直读不到前后一致的一份")
    if mv_info and h > 0 and 0 <= mv_info["body_top"] < mv_info["body_bottom"] <= h:
        btop, bbot = mv_info["body_top"], mv_info["body_bottom"]
        if btop > 0 or bbot < h:
            row = w * 4
            text = (b"\x00" * (btop * row)) + text[btop * row : bbot * row] + (b"\x00" * ((h - bbot) * row))
    info = {"seq": seq, "image": image, "opacity": round(opacity, 3), "dim": round(dim, 3), "sigma": round(sigma, 2), "x": x, "y": y, "w": w, "h": h, "mw": mw, "mh": mh}
    if mv_info is not None:
        info["move"] = mv_info
    return info, text, mist


def anim_pos(png, path, sx, sy, sw, sh, exp_x, exp_y, scale):
    """在游戏截图里用指定小图的实心白字掩膜做垂直互相关，返回最佳 y 与期望 y 的差（像素）"""
    from PIL import Image

    data = open(path, "rb").read()
    x, y, w, h, _mw, _mh = struct.unpack_from("<iiIIII", data, 0)
    raw = data[24 : 24 + w * h * 4]
    pts = []
    # 只取实心亮白字点（每 2 点采样提速，点数足够多且精度更高）
    for py in range(sy, sy + sh, 2):
        row = py * w * 4
        for px in range(sx, sx + sw, 2):
            i = row + px * 4
            a = raw[i + 3]
            if a == 255 and raw[i] > 235 and raw[i + 1] > 235 and raw[i + 2] > 235:
                pts.append(((px - sx) * scale, (py - sy) * scale))
    if not pts:
        print(json.dumps({"error": "no white pixels", "n": 0}))
        return
    shot = Image.open(png).convert("L")
    sw_im, sh_im = shot.size
    pix = shot.load()

    def score_at(cy):
        s = 0.0
        n = 0
        for u, v in pts:
            gx = int(round(x + exp_x + u))
            gy = int(round(y + cy + v))
            if 0 <= gx < sw_im and 0 <= gy < sh_im:
                s += pix[gx, gy]
                n += 1
        return s / n if n else 0.0

    best_y, best_s = exp_y, -1.0
    lo, hi = int(round(exp_y)) - 80, int(round(exp_y)) + 80
    for cy in range(lo, hi + 1):
        sc = score_at(float(cy))
        if sc > best_s:
            best_s, best_y = sc, float(cy)
    # 半像素精修
    coarse = best_y
    for step in range(-4, 5):
        cy = coarse + step * 0.5
        sc = score_at(cy)
        if sc > best_s:
            best_s, best_y = sc, cy
    print(json.dumps({"best_y": round(best_y, 2), "expected_y": round(exp_y, 2), "diff": round(abs(best_y - exp_y), 2), "peak": round(best_s, 1), "n": len(pts)}))


def same_shot(png_a, png_b, path):
    """比对两张游戏截图在提词条实心不透明像素（alpha=255）处的逐点最大差"""
    from PIL import Image

    data = open(path, "rb").read()
    x, y, w, h, _mw, _mh = struct.unpack_from("<iiIIII", data, 0)
    raw = data[24 : 24 + w * h * 4]
    im_a = Image.open(png_a).convert("RGB")
    im_b = Image.open(png_b).convert("RGB")
    pa, pb = im_a.load(), im_b.load()
    sw_im, sh_im = im_a.size
    max_d, sum_d, n = 0, 0, 0
    for py in range(h):
        gy = y + py
        if gy < 0 or gy >= sh_im:
            continue
        row = py * w * 4
        for px in range(w):
            if raw[row + px * 4 + 3] != 255:
                continue
            gx = x + px
            if gx < 0 or gx >= sw_im:
                continue
            ca, cb = pa[gx, gy], pb[gx, gy]
            d = max(abs(ca[0] - cb[0]), abs(ca[1] - cb[1]), abs(ca[2] - cb[2]))
            if d > max_d:
                max_d = d
            sum_d += d
            n += 1
    print(json.dumps({"n": n, "max_diff": max_d, "mean_diff": round(sum_d / n, 3) if n else 999}))


def bad_move():
    """把当前图的动画表改成越界值并递增 image，供测试验证插件拒画越界动画而直接画终点"""
    base = open_shared()
    seq = C.c_uint32.from_address(base + 8).value
    odd = seq | 1
    C.c_uint32.from_address(base + 8).value = odd
    C.c_uint32.from_address(base + MOVE_AT).value = 1
    C.c_uint64.from_address(base + MOVE_AT + 8).value = C.c_uint64.from_address(base + 56).value
    # 故意把 sx/sw 设为 60000 越界
    C.memmove(base + MOVE_AT + 32, struct.pack("<HHHHfffffffffI", 60000, 0, 100, 100, 0, 0, 1, 1, 0, 0, 1, 1, 200, 0), 48)
    img = C.c_uint32.from_address(base + 12).value
    C.c_uint32.from_address(base + 12).value = img + 1
    C.c_uint32.from_address(base + 8).value = odd + 1


def ruler(path):
    head, text, mist = snapshot()
    with open(path, "wb") as f:
        f.write(struct.pack("<iiIIII", head["x"], head["y"], head["w"], head["h"], head["mw"], head["mh"]) + text + mist)


def check(png, path):
    from PIL import Image, ImageChops, ImageStat

    data = open(path, "rb").read()
    x, y, w, h, mw, mh = struct.unpack_from("<iiIIII", data, 0)
    ink = Image.frombytes("RGBA", (w, h), data[24 : 24 + w * h * 4])
    fog = Image.frombytes("L", (mw, mh), data[24 + w * h * 4 :]).resize((w, h), Image.BILINEAR)
    solid = ImageChops.multiply(ink.getchannel("A").point(lambda v: 255 if v == 255 else 0), ink.convert("L").point(lambda v: 255 if v > 240 else 0))
    only = ImageChops.multiply(ink.getchannel("A").point(lambda v: 255 if v == 0 else 0), fog.point(lambda v: 255 if v > 200 else 0))
    full = Image.open(png).convert("L")
    shot = full.crop((x, y, x + w, y + h))
    # 只算落在画面里的点：伸出去的部分截图上是黑的，算进去会让对比虚高
    inside = Image.new("L", (w, h), 0)
    inside.paste(255, (max(0, -x), max(0, -y), min(w, full.width - x), min(h, full.height - y)))
    out = {}
    for name, mask in (("ink", solid), ("fog", only)):
        mask = ImageChops.multiply(mask, inside)
        n = mask.histogram()[255]
        out[name], out["n_" + name] = (round(ImageStat.Stat(shot, mask).mean[0], 1) if n else 0), n
    print(json.dumps(out))


def read(png=None):
    head, text, mist = snapshot()
    w, h, mw, mh, dim = head["w"], head["h"], head["mw"], head["mh"], head["dim"]
    alpha = text[3::4]
    if png and w and h:
        from PIL import Image

        ink = Image.frombytes("RGBA", (w, h), text)
        fog = Image.frombytes("L", (mw, mh), mist).resize((w, h), Image.BILINEAR).point(lambda v: int(v * dim))
        back = Image.composite(Image.new("RGB", (w, h)), Image.new("RGB", (w, h), (110, 118, 132)), fog).convert("RGBA")
        Image.alpha_composite(back, ink).save(png)
    print(json.dumps({**head, "ink": len(alpha) - alpha.count(0), "fog": len(mist) - mist.count(0), "hash": hashlib.sha1(text).hexdigest()[:12], **read_bench()}))


if sys.argv[1] == "beat":
    beat(int(sys.argv[2]), int(sys.argv[3]), float(sys.argv[4]), *sys.argv[5:6])
elif sys.argv[1] == "scene":
    scene(sys.argv[2], sys.argv[3])
elif sys.argv[1] == "party":
    party(*sys.argv[2:3])
elif sys.argv[1] == "ruler":
    ruler(sys.argv[2])
elif sys.argv[1] == "check":
    check(sys.argv[2], sys.argv[3])
elif sys.argv[1] == "slow":
    set_slow(sys.argv[2])
elif sys.argv[1] == "bad_move":
    bad_move()
elif sys.argv[1] == "anim_pos":
    anim_pos(sys.argv[2], sys.argv[3], int(sys.argv[4]), int(sys.argv[5]), int(sys.argv[6]), int(sys.argv[7]), float(sys.argv[8]), float(sys.argv[9]), float(sys.argv[10]))
elif sys.argv[1] == "same_shot":
    same_shot(sys.argv[2], sys.argv[3], sys.argv[4])
else:
    read(*sys.argv[2:3])
