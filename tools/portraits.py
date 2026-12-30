"""把 src/assets/av/ 里的头像做成认队用的数据 src-tauri/src/portraits.bin，顺带导出属性圆标模板 src-tauri/src/icons.bin。头像或属性图有增改时重跑一遍。
取样方法照 _collab/reference/portrait-match.py 与 party-live.py，程序里就不用带图片解码库。

  python tools/portraits.py

格式（小端）：2 字节条数；每条 = 1 字节名字长度 + 名字 + 64x64 明暗 + 64x64 标记（1 = 不透明，2 = 这里能看）。
icons.bin：6 张属性图各缩到 WIDTHS 里的每种宽度，取中间 17x17 的不透明度；先按 ELS 再按宽度排，共 6 x 6 x 17 x 17 字节。
"""
import glob
import os
import struct

import numpy as np
from PIL import Image

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
ASSETS = os.path.join(ROOT, "src", "assets")
AV = os.path.join(ASSETS, "av")
OUT = os.path.join(ROOT, "src-tauri", "src", "portraits.bin")
ICONS_OUT = os.path.join(ROOT, "src-tauri", "src", "icons.bin")
ELS = ("fusion", "glacio", "electro", "aero", "spectro", "havoc")
# 游戏里每种属性的圆标大小不一样（实拍量得 18 到 23.5），只按一种大小做模板，细圈的湮灭会掉到 0.5 以下（B-048）
WIDTHS = (17, 18.5, 20, 21.5, 23, 24.5)
N = 64
yy, xx = np.mgrid[0:N, 0:N] / N


def entry(name, im, see):
    a = np.asarray(im.convert("RGBA").resize((N, N), Image.LANCZOS)).astype(float)
    gray = np.clip(np.rint(a[..., :3] @ [.299, .587, .114]), 0, 255).astype(np.uint8)
    flags = (a[..., 3] > 242).astype(np.uint8) | (see.astype(np.uint8) << 1)
    n = name.encode()
    return struct.pack("<B", len(n)) + n + gray.tobytes() + flags.tobytes()


def main():
    see = (yy < .86) & ~((xx > .78) & (yy > .26))  # 底部血条、右侧协奏与属性图标会压住头像
    out = []
    for f in sorted(glob.glob(os.path.join(AV, "*.webp"))):
        name = os.path.basename(f)[:-5]
        if name != "rover":
            out.append(entry(name, Image.open(f), see))
    # 漂泊者头像是男女合照，拆成单人：左边女，右边男（男的还没有实机样本）
    both = Image.open(os.path.join(AV, "rover.webp")).convert("RGBA")
    out.append(entry("rover_f", both.crop((-4, 18, 95, 117)), (yy < .8) & (xx < .62)))
    out.append(entry("rover_m", both.crop((37, 18, 136, 117)), (yy < .8) & (xx > .36) & ~((xx > .78) & (yy > .26))))
    with open(OUT, "wb") as f:
        f.write(struct.pack("<H", len(out)) + b"".join(out))
    print(f"{len(out)} 条，{os.path.getsize(OUT)} 字节")
    icons = []
    for e in ELS:
        a = Image.open(os.path.join(ASSETS, f"el-{e}.png")).convert("RGBA").getchannel("A")
        for w in WIDTHS:
            r = 8.5 * 90 / w
            crop = a.resize((17, 17), Image.BOX, box=(45 - r, 45 - r, 45 + r, 45 + r))
            icons.append(np.asarray(crop, dtype=np.uint8).tobytes())
    with open(ICONS_OUT, "wb") as f:
        f.write(b"".join(icons))
    print(f"icons: {len(icons)} 张，{os.path.getsize(ICONS_OUT)} 字节")


main()
