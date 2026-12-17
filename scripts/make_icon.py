#!/usr/bin/env python3
"""barim 앱 아이콘: 검은 판에 바탕체 "바림"과 옥색 밑줄 커서 (1024×1024 PNG). Pillow 필요.

글씨는 이름처럼 흰색에서 옥색으로 바림(번지듯 옅어짐)된다.
쓰는 법: python3 scripts/make_icon.py 명조.ttf 고정폭.ttf assets/icon.png
글꼴은 저장소에 넣지 않는다. 지금 아이콘은 Google Fonts의
나눔명조 ExtraBold와 JetBrains Mono(가변 글꼴 기본 굵기)로 만들었다 (둘 다 OFL).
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


def main(serif_path, mono_path, out_path, text="바림"):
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

    # 판: 먹색, 아래로 아주 살짝 더 어두워진다
    plate = gradient(S, S, (26, 26, 28, 255), (10, 10, 12, 255), False)
    d = ImageDraw.Draw(plate)

    # 글씨: 폭 560, 높이 340 안에 맞춘다
    td = ImageDraw.Draw(Image.new("L", (8, 8)))
    size = sc(300)
    for _ in range(4):
        font = ImageFont.truetype(serif_path, size)
        box = td.textbbox((0, 0), text, font=font)
        w, h = box[2] - box[0], box[3] - box[1]
        size = int(size * min(sc(560) / w, sc(340) / h))
    font = ImageFont.truetype(serif_path, size)
    box = td.textbbox((0, 0), text, font=font)
    w, h = box[2] - box[0], box[3] - box[1]
    x, cy = (S - w) // 2 - sc(30), sc(500)  # 커서 자리만큼 왼쪽으로
    tm = Image.new("L", (S, S), 0)
    ImageDraw.Draw(tm).text((x - box[0], cy - h // 2 - box[1]), text, font=font, fill=255)
    plate.paste(gradient(S, S, (245, 244, 238, 255), (120, 220, 200, 255), True), (0, 0), tm)

    # 옥색 밑줄 커서 (글씨 바닥선에 맞춤)
    cx = x + w + sc(24)
    d.rectangle((cx, cy + h // 2 - sc(26), cx + sc(90), cy + h // 2), fill=(54, 190, 170, 255))

    # 아래 상태 줄
    mono = ImageFont.truetype(mono_path, sc(44))
    d.text((S // 2, sc(800)), "plain text · utf-8", font=mono, fill=(96, 100, 108, 255), anchor="mm")

    img.paste(plate, (0, 0), mask)
    img.resize((1024, 1024), Image.LANCZOS).save(out_path)


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2], sys.argv[3])
