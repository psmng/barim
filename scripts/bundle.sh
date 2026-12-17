#!/bin/sh
# barim.app 번들을 만든다 (macOS에서 실행).
#
#   scripts/bundle.sh            릴리스 빌드 → target/release/bundle/barim.app (ad-hoc 서명)
#
# 환경 변수 (모두 선택):
#   SIGN_IDENTITY   서명 인증서 이름. 기본 "-"(ad-hoc, 이 Mac에서만 쓰기 좋음).
#                   "Developer ID Application: …"을 주면 타임스탬프까지 붙여 서명.
#                   어느 쪽이든 hardened runtime을 켠다 (다른 코드 끼워 넣기 차단).
#   NOTARY_PROFILE  `xcrun notarytool store-credentials`로 저장한 프로필 이름.
#                   주면 공증을 받고 번들에 붙인다 (Developer ID 서명 필요).
#   NOTARY_KEY_FILE, NOTARY_KEY_ID, NOTARY_ISSUER
#                   프로필 대신 App Store Connect API 키(.p8)로 공증 (CI에서 쓴다).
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

# 1) 빌드. 바이너리에 남는 소스 경로(패닉 위치 등)에서 이 Mac의 홈 폴더(사용자 이름)를
#    지운다: ~/.cargo → /cargo, 저장소 → /barim. 공백이 든 경로도 되게 인코딩된 형식으로 준다.
if [ -z "${CARGO_ENCODED_RUSTFLAGS:-}" ] && [ -z "${RUSTFLAGS:-}" ]; then
    SEP=$(printf '\037')
    CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo${SEP}--remap-path-prefix=$(pwd)=/barim"
    export CARGO_ENCODED_RUSTFLAGS
fi
if [ "${UNIVERSAL:-}" = 1 ]; then
    cargo build --release --locked --target aarch64-apple-darwin
    cargo build --release --locked --target x86_64-apple-darwin
    BIN=target/release/bundle-bin
    mkdir -p "$(dirname "$BIN")"
    lipo -create -output "$BIN" \
        target/aarch64-apple-darwin/release/$NAME \
        target/x86_64-apple-darwin/release/$NAME
else
    cargo build --release --locked
    BIN=target/release/$NAME
fi

# 2) 번들 뼈대
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/$NAME"
sed "s/@VERSION@/$VERSION/g" assets/Info.plist > "$APP/Contents/Info.plist"
printf 'APPL????' > "$APP/Contents/PkgInfo"
cp -R assets/ko.lproj "$APP/Contents/Resources/"

# 3) 아이콘: assets/icon.png(1024) → 크기별 PNG → icns (macOS 기본 도구 sips, iconutil)
ICONSET=target/release/$NAME.iconset
rm -rf "$ICONSET"
mkdir -p "$ICONSET"
# 1x 16·32픽셀과 16@2x는 넣지 않는다. 넣으면 macOS(27에서 확인)가 작은 크기에
# 회색 판을 씌운다. 빼면 64픽셀 그림을 줄여 써서 판 없이 또렷하게 나온다.
icon() { # 픽셀 크기, 파일 이름
    sips -z "$1" "$1" assets/icon.png --out "$ICONSET/$2" >/dev/null
}
icon 64 icon_32x32@2x.png
for size in 128 256 512; do
    icon $size "icon_${size}x${size}.png"
    icon $((size * 2)) "icon_${size}x${size}@2x.png"
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/$NAME.icns"
rm -rf "$ICONSET"

# 4) 서명. hardened runtime(--options runtime)은 ad-hoc에도 켠다: DYLD_INSERT_LIBRARIES 같은
#    환경 변수로 다른 라이브러리를 끼워 넣거나, 디버거가 붙거나, 서명 안 된 코드를
#    메모리에서 돌리는 것을 막는다. 권한(entitlements)은 하나도 주지 않는다.
if [ "$SIGN_IDENTITY" = "-" ]; then
    codesign --force --options runtime --sign - "$APP"
else
    codesign --force --options runtime --timestamp --sign "$SIGN_IDENTITY" "$APP"
fi
codesign --verify --strict "$APP"

# 5) 배포용 zip (Finder의 "압축"과 같은 형식)
ZIP="$OUT/$NAME-$VERSION.zip"
rm -f "$ZIP"
ditto -c -k --keepParent "$APP" "$ZIP"

# 6) 공증 (선택)
if [ -n "${NOTARY_PROFILE:-}" ] || [ -n "${NOTARY_KEY_FILE:-}" ]; then
    if [ -n "${NOTARY_PROFILE:-}" ]; then
        xcrun notarytool submit "$ZIP" --keychain-profile "$NOTARY_PROFILE" --wait
    else
        xcrun notarytool submit "$ZIP" --key "$NOTARY_KEY_FILE" \
            --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER" --wait
    fi
    xcrun stapler staple "$APP"
    rm -f "$ZIP"
    ditto -c -k --keepParent "$APP" "$ZIP"
fi

# 7) 받은 사람이 확인할 SHA-256 (shasum -a 256 -c barim-<버전>.zip.sha256)
(cd "$OUT" && shasum -a 256 "$NAME-$VERSION.zip" > "$NAME-$VERSION.zip.sha256")

echo "만듦: $APP ($(du -sk "$APP" | cut -f1) KB), $ZIP"
