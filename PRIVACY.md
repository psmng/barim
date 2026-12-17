# Privacy Policy / 개인정보 처리방침

Last updated: December 17, 2026 · 마지막 수정: 2026년 12월 17일

## English

barim is a text editor for macOS. **barim does not collect, store on any server, share, or sell any
personal data, and it does not track you.**

- **No network access.** barim contains no networking code and is signed with the App Sandbox without
  the network entitlement, so macOS blocks every network connection from the app. There are no
  analytics, advertising, accounts, update checks, or crash reporters inside barim.
- **Your files stay on your Mac.** barim reads and writes only the files you choose (open and save
  dialogs, drag and drop, the Finder).
- **Data kept on your Mac only.** To restore your work, barim keeps these inside its own sandbox
  container (`~/Library/Containers/io.github.psmng.barim`), readable only by your user account:
  - copies of unsaved text, so it can be recovered after a crash (deleted when you save or close the
    document, and excluded from Time Machine backups);
  - the list of recently opened files and access bookmarks for them;
  - the windows, tabs and cursor positions to reopen at launch (can be turned off in the File menu);
  - your settings (font, tab width, and so on).
  Deleting the app and that folder removes all of it.
- **Clipboard.** Text you copy stays on this Mac by default. If you turn on Edit > Share Clipboard with
  Other Devices, macOS Universal Clipboard may pass it to your other Apple devices.
- **Apple services.** If you choose to share crash reports or analytics with developers in macOS
  System Settings, Apple may provide anonymous crash reports to the developer. This is controlled by
  macOS, not by barim.

The source code is public at <https://github.com/psmng/barim>, so anyone can verify the above.
Questions: <https://github.com/psmng/barim/issues>.

## 한국어

barim은 macOS용 텍스트 편집기입니다. **barim은 어떤 개인정보도 수집하거나, 서버에 보관하거나,
남에게 주거나 팔지 않으며, 사용자를 추적하지 않습니다.**

- **네트워크를 쓰지 않습니다.** barim에는 네트워크 코드가 없고, 네트워크 권한 없이 App Sandbox로
  서명되어 macOS가 앱의 모든 네트워크 연결을 막습니다. 사용 통계, 광고, 계정, 업데이트 확인,
  충돌 보고 기능이 앱 안에 없습니다.
- **파일은 내 Mac에만 있습니다.** barim은 사용자가 고른 파일(열기·저장 창, 끌어다 놓기, Finder)만
  읽고 씁니다.
- **내 Mac에만 남는 것.** 작업을 되살리기 위해 barim은 다음을 자기 샌드박스 컨테이너
  (`~/Library/Containers/io.github.psmng.barim`)에 현재 사용자만 읽을 수 있게 둡니다.
  - 앱이 갑자기 꺼졌을 때 되살릴, 저장하지 않은 글의 사본 (저장하거나 닫으면 지우고,
    Time Machine 백업에서 뺍니다)
  - 최근 연 파일 목록과 그 파일을 다시 열기 위한 접근 북마크
  - 다시 켤 때 열 창·탭·커서 위치 (파일 메뉴에서 끌 수 있습니다)
  - 설정 (글꼴, 탭 너비 등)
  앱과 이 폴더를 지우면 모두 사라집니다.
- **클립보드.** 복사한 글은 기본으로 이 Mac에만 둡니다. 편집 > 다른 기기와 클립보드 공유를
  켜면 macOS 유니버설 클립보드가 다른 Apple 기기로 넘길 수 있습니다.
- **Apple 서비스.** macOS 시스템 설정에서 개발자와 충돌 보고서·분석 정보 공유를 켜 두었다면
  Apple이 익명 충돌 보고서를 개발자에게 줄 수 있습니다. 이것은 barim이 아니라 macOS 설정을 따릅니다.

소스 코드가 <https://github.com/psmng/barim>에 공개되어 있어 누구나 위 내용을 확인할 수 있습니다.
문의: <https://github.com/psmng/barim/issues>
