# barim

아주 가벼운 macOS 텍스트 편집기. Rust와 AppKit(objc2)으로 만들고, 글자는 CoreText로 직접 그린다.

*A super lightweight text editor for macOS, written in Rust with AppKit (objc2) and CoreText. The menus and messages are in Korean or English, following the system language.*

- 수백 MB 파일도 바로 열고 스크롤 (보이는 줄만 그림)
- 한글 입력기, 탭, 최근 파일, 찾기/바꾸기(정규식), 줄 번호
- 인코딩: UTF-8(BOM), UTF-16, CP949(EUC-KR), Shift_JIS, EUC-JP, Latin-1
- 구문 강조: Rust, C/C++, JS/TS, Python, Go, Java, 셸, JSON, TOML/INI, YAML, SQL
- 박스(열) 선택과 다중 커서
- vi 모드 (편집 > vi 모드)

## 보안과 개인정보

barim은 네트워크를 쓰지 않는다. 업데이트 확인, 사용 통계, 충돌 보고, 원격 글꼴 같은 것이 없고,
코드와 의존성(objc2 계열, bitflags, regex-lite)에 소켓이나 URL 요청이 한 줄도 없다.
게다가 App Sandbox로 서명하면서 네트워크 권한을 주지 않아, 코드에 무엇이 들어오든 macOS가
barim의 네트워크 연결을 막는다. 파일도 사용자가 열기·저장 창, 끌어다 놓기, Finder로 고른 것만
읽고 쓸 수 있다. 직접 확인하려면:

```sh
nm -u barim.app/Contents/MacOS/barim | grep -Ei 'socket|connect|getaddrinfo|nw_|CFNetwork|NSURLSession'   # 아무것도 안 나옴
otool -L barim.app/Contents/MacOS/barim                                                                   # AppKit·Foundation·CoreText·CoreGraphics·CoreFoundation과 시스템 라이브러리뿐
codesign -dv barim.app 2>&1 | grep flags                                                                   # runtime (hardened runtime)
codesign -d --entitlements - barim.app                                                                     # app-sandbox, user-selected.read-write, bookmarks.app-scope, print뿐 (network 없음)
```

- 복사한 글은 기본으로 이 Mac에만 둔다 (유니버설 클립보드로 iPhone 등에 넘어가지 않음).
  편집 > 다른 기기와 클립보드 공유를 켜면 넘어간다.
- 저장하지 않은 글의 복구 파일, 세션, 최근 목록과 그 파일들의 북마크는 앱 컨테이너
  (`~/Library/Containers/io.github.psmng.barim/Data/Library/Application Support/barim`)에
  나만 읽을 수 있게(폴더 700, 파일 600) 두고, 복구 폴더는 Time Machine 백업에서 뺀다.
  저장하거나 닫으면 복구 파일은 지운다. 샌드박스 전 판의 데이터는 처음 켤 때 macOS가 옮긴다.
- 저장은 매번 다른 이름의 임시 파일을 새로 만들어(이미 있으면 따라가지 않음) 다 쓴 뒤 바꿔 단다.
  덮어쓰는 파일의 내용은 다 쓸 때까지 나만 읽을 수 있다.
- FIFO나 장치 파일은 열지 않는다. 앱은 hardened runtime과 App Sandbox로 서명된다.
  샌드박스 앱이 저장한 파일에는 macOS가 격리 표시(`com.apple.quarantine`)를 붙인다
  (터미널에서 셸 스크립트를 실행하는 데는 지장이 없다).
- 개인정보 매니페스트(`PrivacyInfo.xcprivacy`)에 추적 없음, 수집하는 데이터 없음을 적어 둔다.
- 릴리스 zip에는 SHA-256과 GitHub 빌드 출처 증명이 붙는다:
  `shasum -a 256 -c barim-버전.zip.sha256`, `gh attestation verify barim-버전.zip --repo psmng/barim`.

macOS 자체 기능(받아쓰기, 찾아보기, 열기 창의 iCloud Drive, 충돌 보고서 공유, Gatekeeper 확인)은
시스템 설정을 따른다. 취약점 제보는 [SECURITY.md](SECURITY.md).

## 단축키 (기본 편집 외)

| 동작 | 키 |
|---|---|
| 박스 선택 | ⌥-드래그 |
| 커서 추가/제거 | ⌘-클릭 |
| 위/아래 줄에 커서 추가 | ⌥⌘↑ / ⌥⌘↓ |
| 같은 단어 다음 위치도 선택 | ⌘D |
| 주 커서만 남기기 | Esc |
| 찾기 / 다음 / 이전 / 선택으로 찾기 | ⌘F / ⌘G / ⇧⌘G / ⌘E |
| 줄로 이동 (`줄` 또는 `줄:칸`) | ⌘L |
| 들여쓰기 / 내어쓰기 | ⌘] / ⌘[ (여러 줄 선택이면 Tab / ⇧Tab도) |
| 주석 넣기/빼기 (언어의 줄 주석) | ⌘/ |
| 줄 복제 | ⇧⌘D |
| 줄을 위로 / 아래로 | ⌥↑ / ⌥↓ |
| 글자 크게 / 작게 / 기본 크기 | ⌘+ (⌘=) / ⌘- / ⌘0 |
| 글꼴 고르기 (고정폭만) | ⌘T |
| 인쇄 / 페이지 설정 | ⌘P / ⇧⌘P |

줄을 바꾸면 윗줄 들여쓰기를 따른다 (편집 > 자동 들여쓰기로 끌 수 있다). 공백뿐인 줄에서 다시 줄을 바꾸면 그 줄 공백은 지운다.
보기 메뉴에서 공백 보기(공백 `·`, 탭 `→`, 전각 공백 `□`, 줄 끝 `↵`), 탭 너비(2·4·8칸), 들여쓰기(탭, 공백 2·4·8칸)를 고른다. 글꼴·크기·탭 너비·공백 보기는 모든 창에 바로 적용되고 기억된다.
보기 > 자동 줄바꿈을 켜면 긴 줄을 창 폭에서 공백 뒤(한자·가나는 글자 사이, 긴 낱말은 아무 데서나) 접어 보여 준다. 위·아래 화살표와 줄 처음/끝(Home End, ⌘← ⌘→)은 화면 줄 단위로 움직이고, 줄 번호는 각 줄의 첫 화면 줄에만 붙는다. 자동 줄바꿈 중에는 ⌥ 박스 선택을 쓰지 않는다. 8 MB보다 큰 파일은 창 크기 조절을 마친 뒤 다시 접는다.
파일을 열면 앞부분의 들여쓰기를 보고 탭인지 공백 몇 칸인지 알아내 따른다 (알 수 없으면 설정대로). 지금 문서의 들여쓰기는 상태 표시줄 오른쪽에 보인다.
인쇄하면 긴 줄은 종이 폭에서 접고, 머리말에 파일 이름, 꼬리말에 쪽 번호가 붙는다 (글자 크기는 8–11pt 사이로 맞춘다). 파일 > 저장된 상태로 되돌리기는 저장하지 않은 변경을 버린다.
파일을 창(글 영역이나 줄 번호)에 끌어다 놓으면 탭으로 연다 (여러 개도).
다른 프로그램이 연 파일을 바꾸면 그 창으로 돌아올 때 알아챈다. 이 창에서 고친 것이 없으면 조용히 다시 읽고(커서와 보던 자리는 그대로), 있으면 다시 읽을지 내 것을 둘지 묻는다. 창을 떠나지 않은 채 바뀐 파일을 저장하려 하면 덮어쓸지 묻는다. 파일이 지워졌으면 알리고, 저장하면 다시 만든다. 파일을 계속 지켜보지는 않는다 (창이 앞으로 올 때만 본다).
고친 문서는 몇 초마다 앱 컨테이너의 `Library/Application Support/barim/recovery/`에 따로 적어 둔다 (큰 문서는 크기에 비례해 덜 자주, 뒤쪽 스레드에서). 앱이 갑자기 꺼지면 다음에 켤 때 그 글을 되살려 탭으로 연다 (원래 파일이 있으면 그 경로로, 저장할 것이 있는 상태로). 저장하거나 버리면 지운다.
끝낼 때 열려 있던 창과 탭, 커서와 보던 자리를 기억했다가 다시 켤 때 연다 (파일 > 끝낼 때 열린 파일 기억으로 끌 수 있다). 새 문서(파일 없는 것)는 기억하지 않는다.
메뉴와 알림은 시스템 언어를 따라 한국어 또는 영어로 나온다 (선호 언어 목록에서 둘 중 앞에 있는 쪽, 둘 다 없으면 영어). 앱만 다른 언어로 쓰려면 시스템 설정 > 일반 > 언어 및 지역 > 응용 프로그램에서 barim을 고른다.
VoiceOver로 글을 읽고 커서·선택을 따라갈 수 있다 (글 영역으로 보인다). 2 MB보다 큰 문서는 커서 위아래 1,000줄씩만 VoiceOver에 보인다.
파일 > 줄바꿈에서 LF / CRLF를 고르면 모든 줄 끝을 바꾼다 (실행 취소 한 번으로 되돌림). 창 부제목에 지금 방식이 보인다.

찾기 창에서 "정규식"을 켜면 `\d+`, `^\s*$`, `(\w+)=(\w+)` 같은 식으로 찾고, 바꾸기에 `$1` `${이름}`, 줄바꿈 `\n`, 탭 `\t`를 쓸 수 있다.
`^` `$`는 줄마다 맞는다. `\w` `\b`와 대소문자 무시는 영문만 본다 (한글은 `[가-힣]`처럼 쓴다).

## vi 모드

편집 > vi 모드로 켜고 끈다 (다음 실행에도 기억). 창 아래 상태 표시줄에 모드, 입력 중인 키, 명령줄이 보인다.
노멀 모드의 키는 자판 위치로 읽으므로 한글 입력기를 켠 채로 `ㅓ`를 눌러도 `j`로 움직인다.

- 이동: `h j k l` `w b e ge W B E gE` `0 ^ $ g_` `f F t T ; ,` `gg G {n}G` `{ }` `%` `H M L` `Ctrl-d/u/f/b/e/y`
- 연산자: `d c y > < ~ g~ gu gU` + 이동·텍스트 객체 (`iw aw iW aW i" a' i( a{ i[ a< ip ap` 등), `dd cc yy`, 숫자 반복 (`3dw`, `d3w`)
- 그 밖: `x X D C Y s S r J gJ p P u Ctrl-r .` `i a I A o O` `m{a-z}` `` `{a-z} '{a-z} ``
- 비주얼: `v V Ctrl-v`, 박스에서 `I A c`로 여러 줄에 한 번에 넣기
- 레지스터: `"a`–`"z`(대문자는 덧붙이기), `"0`–`"9`, `"-`, `"_`, `"+`/`"*`(시스템 클립보드)
- 찾기: `/ ? n N * #` (vim 패턴: `\(\) \| \+ \= \{n,m} \< \>`, `\v`, `\c` `\C`)
- 바꾸기: `:s/패턴/글/[g i I n e]`, `:%s`, `:'<,'>s`, `:2,5s`, `:.,+3s`, 다시 하기 `&` `:&&`. 글에서 `\1` `&`, 줄바꿈 `\r`
- 명령: `:w :q :q! :wq :x :{줄} :$ :u :red :noh`, `:set ic scs et sw=4 cb=unnamed` (설정은 기억)

## 설치

[Releases](https://github.com/psmng/barim/releases)에서 `barim-버전.zip`을 받아 풀고 `barim.app`을 `/Applications`로 옮긴다
(Apple Silicon과 Intel 겸용). Developer ID 서명이 없는 판이면 처음 열 때 macOS가 막는다:
한 번 열어 본 뒤 시스템 설정 > 개인정보 보호 및 보안에서 "그래도 열기"를 누르면 된다.
`barim --version`은 창을 띄우지 않고 버전만 찍는다. 터미널에서 파일을 열 때는 `open -a barim 파일`을 쓴다
(샌드박스라 실행 파일에 경로만 넘기면 그 파일을 읽을 권한이 없다).

## 빌드

macOS 11 이상, [rustup](https://rustup.rs)으로 설치한 Rust가 필요하다.

```sh
cargo run --release -- 파일.txt     # 번들 없이 바로 실행
scripts/bundle.sh                   # target/release/bundle/barim.app 과 배포용 zip
```

`barim.app`을 `/Applications`로 옮기면 Finder의 "다음으로 열기"에 나온다.

### 서명과 공증

`scripts/bundle.sh`는 기본으로 ad-hoc 서명을 한다. 직접 만든 Mac에서는 그대로 쓸 수 있지만,
다른 Mac에 zip으로 보내면 Gatekeeper가 막는다 (받은 쪽에서 앱을 우클릭 → 열기로 한 번 허용).
배포하려면 Apple Developer ID 인증서로 서명하고 공증을 받는다.

```sh
xcrun notarytool store-credentials barim-notary   # 한 번만: Apple ID, 팀 ID, 앱 암호 저장
SIGN_IDENTITY="Developer ID Application: 이름 (팀ID)" NOTARY_PROFILE=barim-notary scripts/bundle.sh
```

`UNIVERSAL=1`을 주면 Intel Mac용까지 든 겸용 바이너리를 만든다
(`rustup target add x86_64-apple-darwin` 필요).

### Mac App Store

Apple Developer Program 가입 뒤 Apple Distribution 인증서, Mac Installer Distribution 인증서,
Mac App Store용 프로비저닝 프로파일(번들 ID `io.github.psmng.barim`)을 받고 App Store Connect에 앱을 만든다.

```sh
MAS=1 UNIVERSAL=1 TEAM_ID=팀ID \
SIGN_IDENTITY="Apple Distribution: 이름 (팀ID)" \
INSTALLER_IDENTITY="3rd Party Mac Developer Installer: 이름 (팀ID)" \
PROVISION_PROFILE=~/Downloads/barim_MAS.provisionprofile scripts/bundle.sh
```

나온 `target/release/bundle/barim-버전.pkg`를 Transporter 앱으로 올린다. 올릴 때마다 `CFBundleVersion`이 달라야 한다
(같으면 거절된다). 버전을 그대로 두고 다시 올릴 때는 `BUILD_NUMBER=1.0.0.1`처럼 빌드 번호만 올린다.

### CI와 릴리스

- `.github/workflows/ci.yml`: develop에 올릴 때와 master로 가는 PR마다 맥에서 서식, clippy, 테스트,
  vi 무작위 키 시험, Intel 빌드, 번들을 검사하고 바이너리 크기를 요약에 적는다. 만든 앱 zip은 7일간 받을 수 있다.
- `.github/workflows/release.yml`: `Cargo.toml`의 버전과 같은 태그(예: `v1.0.0`)를 올리면 겸용 앱을 만들어
  GitHub 릴리스에 올린다. 설명은 `CHANGELOG.md`의 그 버전 부분이다.
  저장소 Secrets에 `MACOS_CERT_P12`, `MACOS_CERT_PASSWORD`(Developer ID 인증서)가 있으면 그것으로 서명하고,
  `NOTARY_KEY`, `NOTARY_KEY_ID`, `NOTARY_ISSUER`(App Store Connect API 키)까지 있으면 공증도 받는다.
  없으면 ad-hoc 서명이다. zip 옆에 SHA-256 파일을 올리고 빌드 출처 증명(attestation)을 남긴다.
- 두 워크플로 모두 액션을 커밋 SHA로 고정하고, 의존성은 `Cargo.lock` 그대로(`--locked`) 빌드한다.

새 버전을 낼 때: `Cargo.toml` 버전과 `CHANGELOG.md`를 고쳐 master에 합친 뒤 `git tag v버전 && git push origin v버전`.

## 아이콘

`assets/icon.png`(1024×1024)가 원본이고 번들을 만들 때 icns로 바뀐다.
검은 판에 바탕체로 "바림"을 쓰고 옥색 밑줄 커서를 붙인 모양이고, 글씨는 흰색에서 옥색으로 바림된다.
`scripts/make_icon.py 글꼴.ttf assets/icon.png`로 다시 만들 수 있다
(Pillow 필요, 글꼴은 Google Fonts의 나눔명조 ExtraBold, OFL).

## 라이선스

[GNU GPL 3.0](LICENSE). 쓰는 오픈소스(objc2 계열, regex-lite, bitflags, Rust 표준 라이브러리)의 고지는
[assets/Credits.rtf](assets/Credits.rtf)에 있고, 앱의 정보 창(barim에 관하여)에도 나온다.
개인정보 처리방침은 [PRIVACY.md](PRIVACY.md).
