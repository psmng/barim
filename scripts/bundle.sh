#!/bin/sh
# barim.app 번들을 만든다 (macOS에서 실행).
#
#   scripts/bundle.sh            릴리스 빌드 → target/release/bundle/barim.app (ad-hoc 서명)
#
# 환경 변수 (모두 선택):
#   SIGN_IDENTITY   서명 인증서 이름. 기본 "-"(ad-hoc, 이 Mac에서만 쓰기 좋음).
#                   "Developer ID Application: …"을 주면 hardened runtime + 타임스탬프로 서명.
#   NOTARY_PROFILE  `xcrun notarytool store-credentials`로 저장한 프로필 이름.
#                   주면 공증을 받고 번들에 붙인다 (Developer ID 서명 필요).
#   UNIVERSAL=1     Apple Silicon + Intel 겸용 바이너리 (rustup target add x86_64-apple-darwin 필요).
#
# 결과: target/release/bundle/barim.app 와 배포용 barim-<버전>.zip
set -eu

cd "$(dirname "$0")/.."
NAME=barim
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
OUT=target/release/bundle
APP="$OUT/$NAME.app"
SIGN_IDENTITY=${SIGN_IDENTITY:--}

# 1) 빌드
if [ "${UNIVERSAL:-}" = 1 ]; then
    cargo build --release --target aarch64-apple-darwin
    cargo build --release --target x86_64-apple-darwin
    BIN=target/release/bundle-bin
    mkdir -p "$(dirname "$BIN")"
    lipo -create -output "$BIN" \
        target/aarch64-apple-darwin/release/$NAME \
        target/x86_64-apple-darwin/release/$NAME
else
    cargo build --release
    BIN=target/release/$NAME
fi

# 2) 번들 뼈대
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/$NAME"
sed "s/@VERSION@/$VERSION/g" assets/Info.plist > "$APP/Contents/Info.plist"
printf 'APPL????' > "$APP/Contents/PkgInfo"

# 3) 아이콘: assets/icon.png(1024) → 크기별 PNG → icns (macOS 기본 도구 sips, iconutil)
ICONSET=target/release/$NAME.iconset
rm -rf "$ICONSET"
mkdir -p "$ICONSET"
# 32픽셀 이하는 그림자 없는 assets/icon-small.png로 만든다 (작은 크기에서 판 밖 얼룩 방지).
icon() { # 픽셀 크기, 파일 이름
    src=assets/icon.png
    [ "$1" -le 32 ] && src=assets/icon-small.png
    sips -z "$1" "$1" "$src" --out "$ICONSET/$2" >/dev/null
}
for size in 16 32 128 256 512; do
    icon $size "icon_${size}x${size}.png"
    icon $((size * 2)) "icon_${size}x${size}@2x.png"
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/$NAME.icns"
rm -rf "$ICONSET"

# 4) 서명
if [ "$SIGN_IDENTITY" = "-" ]; then
    codesign --force --sign - "$APP"
else
    codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY" "$APP"
fi
codesign --verify --strict "$APP"

# 5) 배포용 zip (Finder의 "압축"과 같은 형식)
ZIP="$OUT/$NAME-$VERSION.zip"
rm -f "$ZIP"
ditto -c -k --keepParent "$APP" "$ZIP"

# 6) 공증 (선택)
if [ -n "${NOTARY_PROFILE:-}" ]; then
    xcrun notarytool submit "$ZIP" --keychain-profile "$NOTARY_PROFILE" --wait
    xcrun stapler staple "$APP"
    rm -f "$ZIP"
    ditto -c -k --keepParent "$APP" "$ZIP"
fi

echo "만듦: $APP ($(du -sk "$APP" | cut -f1) KB), $ZIP"
