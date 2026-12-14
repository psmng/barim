#!/usr/bin/env python3
"""barim 앱 아이콘(assets/icon.png, 1024×1024)을 만든다. Pillow 필요.

바림(색이 번지듯 옅어지는 기법)처럼 글줄이 먹색에서 옥색으로 옅어진다.
쓰는 법: python3 scripts/make_icon.py assets/icon.png
        python3 scripts/make_icon.py --small assets/icon-small.png  (16·32픽셀용: 그림자 없음)
"""
import sys
from PIL import Image, ImageDraw, ImageFilter
S = 2048  # 2x supersample of 1024
def sc(v): return int(v * S / 1024)

def vgrad(w, h, top, bottom):
    g = Image.new("RGB", (1, h))
    for y in range(h):
        t = y / (h - 1)
        g.putpixel((0, y), tuple(int(top[i] + (bottom[i] - top[i]) * t) for i in range(3)))
    return g.resize((w, h))

def hgrad(w, h, left, right, a_left=255, a_right=255):
    g = Image.new("RGBA", (w, 1))
    for x in range(w):
        t = x / max(1, w - 1)
        c = tuple(int(left[i] + (right[i] - left[i]) * t) for i in range(3))
        a = int(a_left + (a_right - a_left) * t)
        g.putpixel((x, 0), c + (a,))
    return g.resize((w, h))

def rr_mask(size, box, r):
    m = Image.new("L", size, 0)
    ImageDraw.Draw(m).rounded_rectangle(box, r, fill=255)
    return m

SMALL = "--small" in sys.argv
img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
body = (sc(100), sc(100), sc(924), sc(924))
# 아주 작은 크기에서는 번진 그림자가 판 밖의 반투명 얼룩이 되므로 뺀다.
if not SMALL:
    sh = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    ImageDraw.Draw(sh).rounded_rectangle((body[0], body[1] + sc(12), body[2], body[3] + sc(12)), sc(185), fill=(0, 0, 0, 90))
    sh = sh.filter(ImageFilter.GaussianBlur(sc(18)))
    img.alpha_composite(sh)
# background gradient (ink to jade)
bg = vgrad(S, S, (34, 40, 92), (36, 132, 128)).convert("RGBA")
img.paste(bg, (0, 0), rr_mask((S, S), body, sc(185)))
# page
page = (sc(250), sc(200), sc(774), sc(824))
psh = Image.new("RGBA", (S, S), (0, 0, 0, 0))
ImageDraw.Draw(psh).rounded_rectangle((page[0], page[1] + sc(10), page[2], page[3] + sc(10)), sc(44), fill=(0, 0, 0, 80))
psh = psh.filter(ImageFilter.GaussianBlur(sc(14)))
img.alpha_composite(psh)
ImageDraw.Draw(img).rounded_rectangle(page, sc(44), fill=(250, 249, 245, 255))
# text lines with gradation (바림): ink fading to transparent
lines = [(300, 560), (300, 690), (340, 610), (340, 520), (300, 640), (300, 470)]
y = 290
d = ImageDraw.Draw(img)
for i, (x0, x1) in enumerate(lines):
    h = 34
    w = sc(x1 - x0)
    bar = hgrad(w, sc(h), (40, 52, 120), (40, 150, 140), 255, 70)
    m = rr_mask((w, sc(h)), (0, 0, w - 1, sc(h) - 1), sc(h // 2))
    layer = Image.new("RGBA", (w, sc(h)), (0, 0, 0, 0))
    layer.paste(bar, (0, 0), m)
    img.alpha_composite(layer, (sc(x0), sc(y)))
    if i == 3:
        cx = sc(x1 + 20)
        d.rounded_rectangle((cx, sc(y - 18), cx + sc(14), sc(y + h + 18)), sc(7), fill=(236, 112, 60, 255))
    y += 78
out = img.resize((1024, 1024), Image.LANCZOS)
out.save(sys.argv[-1])
