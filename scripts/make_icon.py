#!/usr/bin/env python3
"""barim 앱 아이콘: 흰 노트에 "바림"을 쓴 모양 (1024×1024 PNG). Pillow 필요.

글씨는 이름처럼 먹색에서 옥색으로 바림(번지듯 옅어짐)된다.
쓰는 법: python3 scripts/make_icon.py 글꼴.ttf assets/icon.png
글꼴은 저장소에 넣지 않는다 (예: Google Fonts의 나눔명조 ExtraBold, OFL).
"""
import sys
from PIL import Image, ImageDraw, ImageFilter, ImageFont

S = 2048  # 2배로 그린 뒤 줄여 가장자리를 매끄럽게


def sc(v):
    return int(v * S / 1024)


def lerp(a, b, t):
    return tuple(int(a[i] + (b[i] - a[i]) * t) for i in range(len(a)))


def gradient(w, h, a, b, horizontal):
    n = w if horizontal else h
    strip = Image.new("RGBA", (n, 1) if horizontal else (1, n))
    for i in range(n):
        strip.putpixel((i, 0) if horizontal else (0, i), lerp(a, b, i / max(1, n - 1)))
    return strip.resize((w, h))


def main(font_path, out_path, text="바림"):
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    body = (sc(100), sc(100), sc(924), sc(924))
    radius = sc(185)
    mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(mask).rounded_rectangle(body, radius, fill=255)

    # 그림자
    shadow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    ImageDraw.Draw(shadow).rounded_rectangle(
        (body[0], body[1] + sc(12), body[2], body[3] + sc(12)), radius, fill=(0, 0, 0, 80))
    img.alpha_composite(shadow.filter(ImageFilter.GaussianBlur(sc(18))))

    # 종이: 흰 노트, 아래로 아주 살짝 어두워진다
    paper = gradient(S, S, (253, 252, 248, 255), (238, 236, 228, 255), False)
    d = ImageDraw.Draw(paper)
    # 위쪽 띠 (메모장 제본)
    band_bottom = sc(250)
    paper.paste(gradient(S, band_bottom, (34, 46, 100, 255), (38, 128, 124, 255), True), (0, 0))
    # 줄
    for y in range(330, 900, 78):
        d.rectangle((0, sc(y), S, sc(y) + sc(4)), fill=(196, 212, 224, 255))
    # 왼쪽 여백 선
    d.rectangle((sc(232), band_bottom, sc(238), S), fill=(232, 150, 140, 255))
    img.paste(paper, (0, 0), mask)

    # 글씨: 먹색 → 옥색 바림
    # 여백 선 오른쪽 칸 가운데에, 글꼴마다 폭 약 540으로 맞춘다 (높이는 340까지).
    tm = Image.new("L", (S, S), 0)
    td = ImageDraw.Draw(tm)
    size = sc(300)
    for _ in range(3):
        font = ImageFont.truetype(font_path, size)
        box = td.textbbox((0, 0), text, font=font)
        w, h = box[2] - box[0], box[3] - box[1]
        size = int(size * min(sc(540) / w, sc(340) / h))
    font = ImageFont.truetype(font_path, size)
    box = td.textbbox((0, 0), text, font=font)
    w, h = box[2] - box[0], box[3] - box[1]
    cx, cy = sc(582), sc(590)
    td.text((cx - w // 2 - box[0], cy - h // 2 - box[1]), text, font=font, fill=255)
    ink = gradient(S, S, (24, 30, 74, 255), (30, 140, 132, 255), True)
    img.paste(ink, (0, 0), tm)

    img.resize((1024, 1024), Image.LANCZOS).save(out_path)


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
