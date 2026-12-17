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
#   MAS=1           Mac App Store에 올릴 .pkg를 만든다 (zip과 공증 대신). 함께 줄 것:
#                   SIGN_IDENTITY="Apple Distribution: 이름 (팀ID)",
#                   INSTALLER_IDENTITY="3rd Party Mac Developer Installer: 이름 (팀ID)"
#                   (Xcode에서는 "Mac Installer Distribution"이라 부르는 인증서),
#                   PROVISION_PROFILE=Mac App Store용 프로비저닝 프로파일(.provisionprofile) 경로,
#                   TEAM_ID=팀 ID. 올리기는 Transporter 앱이나 `xcrun altool --upload-package`.
#   BUILD_NUMBER    Info.plist의 CFBundleVersion (기본: Cargo.toml 버전). 같은 버전을
#                   App Store에 다시 올릴 때 1.0.0.1처럼 올린다.
#
# 앱은 늘 App Sandbox(assets/barim.entitlements)로 서명한다. 네트워크 권한이 없어
# macOS가 barim의 모든 네트워크 연결을 막는다.
#
# 결과: target/release/bundle/barim.app 와 배포용 barim-<버전>.zip (MAS=1이면 barim-<버전>.pkg)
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
sed -e "s/@VERSION@/$VERSION/g" -e "s/@BUILD@/${BUILD_NUMBER:-$VERSION}/g" assets/Info.plist > "$APP/Contents/Info.plist"
printf 'APPL????' > "$APP/Contents/PkgInfo"
cp -R assets/ko.lproj "$APP/Contents/Resources/"
# 개인정보 매니페스트(수집·추적 없음)와, 샌드박스 전 데이터를 컨테이너로 옮기는 목록.
cp assets/PrivacyInfo.xcprivacy assets/container-migration.plist "$APP/Contents/Resources/"
# 정보 창에 나오는 라이선스와 오픈소스 고지 (AppKit이 Credits.rtf를 찾아 보여 준다).
cp assets/Credits.rtf "$APP/Contents/Resources/"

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
#    메모리에서 돌리는 것을 막는다. 권한은 App Sandbox와 사용자가 고른 파일 읽기·쓰기,
#    그 북마크뿐이다 (assets/barim.entitlements).
ENTITLEMENTS=assets/barim.entitlements
if [ "${MAS:-}" = 1 ]; then
    : "${PROVISION_PROFILE:?MAS=1에는 PROVISION_PROFILE이 필요합니다}"
    : "${TEAM_ID:?MAS=1에는 TEAM_ID가 필요합니다}"
    : "${INSTALLER_IDENTITY:?MAS=1에는 INSTALLER_IDENTITY가 필요합니다}"
    if [ "$SIGN_IDENTITY" = "-" ]; then
        echo "MAS=1에는 SIGN_IDENTITY(Apple Distribution)가 필요합니다" >&2
        exit 1
    fi
    BUNDLE_ID=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$APP/Contents/Info.plist")
    # App Store 서명에는 앱 ID와 팀 ID가 권한에 들어가야 한다 (프로파일과 같아야 함).
    ENTITLEMENTS=target/release/mas.entitlements
    cp assets/barim.entitlements "$ENTITLEMENTS"
    /usr/libexec/PlistBuddy \
        -c "Add :com.apple.application-identifier string $TEAM_ID.$BUNDLE_ID" \
        -c "Add :com.apple.developer.team-identifier string $TEAM_ID" \
        "$ENTITLEMENTS"
    cp "$PROVISION_PROFILE" "$APP/Contents/embedded.provisionprofile"
fi
# 내려받은 파일의 격리 표시(com.apple.quarantine) 같은 확장 속성이 남으면 App Store가 거절한다.
xattr -cr "$APP"
if [ "$SIGN_IDENTITY" = "-" ]; then
    codesign --force --options runtime --entitlements "$ENTITLEMENTS" --sign - "$APP"
else
    codesign --force --options runtime --timestamp --entitlements "$ENTITLEMENTS" \
        --sign "$SIGN_IDENTITY" "$APP"
fi
codesign --verify --strict "$APP"

if [ "${MAS:-}" = 1 ]; then
    PKG="$OUT/$NAME-$VERSION.pkg"
    rm -f "$PKG"
    productbuild --component "$APP" /Applications --sign "$INSTALLER_IDENTITY" "$PKG"
    (cd "$OUT" && shasum -a 256 "$NAME-$VERSION.pkg" > "$NAME-$VERSION.pkg.sha256")
    echo "만듦: $APP, $PKG (Transporter로 App Store Connect에 올린다)"
    exit 0
fi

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
