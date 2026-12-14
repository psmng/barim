# barim

아주 가벼운 macOS 텍스트 편집기. Rust와 AppKit(objc2)으로 만들고, 글자는 CoreText로 직접 그린다.

- 수백 MB 파일도 바로 열고 스크롤 (보이는 줄만 그림)
- 한글 입력기, 탭, 최근 파일, 찾기/바꾸기, 줄 번호
- 인코딩: UTF-8(BOM), UTF-16, CP949(EUC-KR), Shift_JIS, EUC-JP, Latin-1
- 구문 강조: Rust, C/C++, JS/TS, Python, Go, Java, 셸, JSON, TOML/INI, YAML, SQL
- 박스(열) 선택과 다중 커서

## 단축키 (기본 편집 외)

| 동작 | 키 |
|---|---|
| 박스 선택 | ⌥-드래그 |
| 커서 추가/제거 | ⌘-클릭 |
| 위/아래 줄에 커서 추가 | ⌥⌘↑ / ⌥⌘↓ |
| 같은 단어 다음 위치도 선택 | ⌘D |
| 주 커서만 남기기 | Esc |
| 찾기 / 다음 / 이전 / 선택으로 찾기 | ⌘F / ⌘G / ⇧⌘G / ⌘E |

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

## 아이콘

`assets/icon.png`(1024×1024)가 원본이고 번들을 만들 때 icns로 바뀐다.
흰 줄노트에 "바림"을 쓴 모양이고, 글씨는 먹색에서 옥색으로 바림된다.
`scripts/make_icon.py 글꼴.ttf assets/icon.png`로 다시 만들 수 있다
(Pillow 필요, 글꼴은 Google Fonts의 나눔명조 ExtraBold, OFL).
