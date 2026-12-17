# barim

아주 가벼운 macOS 텍스트 편집기. Rust와 AppKit(objc2)으로 만들고, 글자는 CoreText로 직접 그린다.

- 수백 MB 파일도 바로 열고 스크롤 (보이는 줄만 그림)
- 한글 입력기, 탭, 최근 파일, 찾기/바꾸기(정규식), 줄 번호
- 인코딩: UTF-8(BOM), UTF-16, CP949(EUC-KR), Shift_JIS, EUC-JP, Latin-1
- 구문 강조: Rust, C/C++, JS/TS, Python, Go, Java, 셸, JSON, TOML/INI, YAML, SQL
- 박스(열) 선택과 다중 커서
- vi 모드 (편집 > vi 모드)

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

줄을 바꾸면 윗줄 들여쓰기를 따른다 (편집 > 자동 들여쓰기로 끌 수 있다). 공백뿐인 줄에서 다시 줄을 바꾸면 그 줄 공백은 지운다.
보기 메뉴에서 공백 보기(공백 `·`, 탭 `→`, 전각 공백 `□`, 줄 끝 `↵`), 탭 너비(2·4·8칸), 들여쓰기(탭, 공백 2·4·8칸)를 고른다. 글꼴·크기·탭 너비·공백 보기는 모든 창에 바로 적용되고 기억된다.
파일을 열면 앞부분의 들여쓰기를 보고 탭인지 공백 몇 칸인지 알아내 따른다 (알 수 없으면 설정대로). 지금 문서의 들여쓰기는 상태 표시줄 오른쪽에 보인다.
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
(Pillow 필요, 글꼴은 Google Fonts의 고운바탕 Bold, OFL).
