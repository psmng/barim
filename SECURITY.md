# 보안 정책 / Security Policy

## 제보 / Reporting

취약점은 공개 이슈 대신 GitHub의 [비공개 취약점 제보](https://github.com/psmng/barim/security/advisories/new)로 알려 주세요.
재현 방법(파일, macOS 버전, barim 버전)을 적어 주시면 확인 후 답하고, 고친 판을 낸 뒤 공개합니다.

Please report vulnerabilities privately through
[GitHub private vulnerability reporting](https://github.com/psmng/barim/security/advisories/new),
not public issues. Include steps to reproduce (file, macOS version, barim version).

## 지원 버전 / Supported versions

가장 최근 릴리스만 고칩니다. / Only the latest release receives fixes.

## 설계 / Design

- 네트워크를 쓰지 않는다 (코드와 의존성에 네트워크 호출 없음). / No network access: no network code in barim or its dependencies.
- App Sandbox(네트워크 권한 없음)와 hardened runtime으로 서명. 파일은 사용자가 고른 것만. / Signed with the App Sandbox (no network entitlement) and the hardened runtime; only files the user picks are accessible.
- 앱 데이터(복구 파일, 세션, 최근 목록)는 사용자만 읽을 수 있게 저장. / App data is stored readable only by the user.

확인 방법은 [README](README.md#보안과-개인정보). / See the README for how to verify.
