# Kitweft

[English](README.md) · [제품 기획서](docs/Kitweft.md)

![Kitweft — Your entire development ecosystem. One place.](docs/brand/banner.svg)

Kitweft는 Rust로 만든 로컬 개발 작업 공간입니다. 프로젝트를 탐색하고 코드를 편집한 뒤 Git 변경, 서비스, AI 작업과 사용량을 같은 앱에서 확인합니다.

**[Apple Silicon Mac 다운로드 (ZIP)](https://github.com/choijunhuk/Kitweft/releases/download/v0.1.0-dev/Kitweft-macos-universal-preview.zip)** · [릴리스 안내 및 SHA-256](https://github.com/choijunhuk/Kitweft/releases/tag/v0.1.0-dev) · **Apple Silicon Mac 한정 프리뷰**입니다. 임시 서명된 앱으로 Apple 공증을 받지 않아 macOS에서 실행이 차단될 수 있습니다. Windows·Linux·Intel Mac 실기기 검증은 아직 진행 중입니다.

[Rust 설치·복구](docs/packaging.md#local-installation-and-recovery) · [배포 현황](docs/site/index.html) · [빌드와 패키징](docs/packaging.md) · [검증 기록](docs/verification.md)

![macOS Kitweft에서 Rust 파일을 나란히 열고 터미널로 Git 상태를 확인하는 화면](docs/site/assets/workspace-ko.png)

[8.5초 사용 예시 보기 · 파일 전환, 분할 편집, Git 상태 확인](docs/site/assets/workspace-ko.gif)

[서명된 GitHub 확장 목록](docs/extensions.md#github-extension-catalog) · [역할별 모델 추천](docs/usage.md#match-a-saved-role-to-a-task) · [서비스 복귀](docs/supervisor.md#find-background-services-after-reopening-kitweft) · [업데이트 확인](docs/updates.md)

프로젝트에서 **Include folder**로 제외 경로 안의 폴더 하나만 추가할 수 있습니다. 이동한 폴더는 **다시 연결**로 메모와 그룹을 연결합니다. 같은 디스크에서 일치하는 위치가 하나면 전체 탐색 후 후보를 표시합니다. 경로를 확인한 뒤 저장하세요. 복사본이거나 폴더 식별이 어려운 경우 직접 경로를 입력합니다. 권한과 작업 기록은 자동 이전하지 않습니다. **Scope checks**는 기존 하네스의 진행 기록을 읽습니다.

[AI별 지원 범위](docs/agents.md) · [권한](docs/permissions.md) · [워크플로](docs/workflows.md) · [자동 실행](docs/triggers.md) · [외부 도구](docs/extensions.md) · [비밀값 관리](docs/vault.md) · [성능 측정](docs/benchmarks.md)

도구 모음이나 명령 검색에서 **프로젝트 개요**를 여세요. Git 조회를 허용하면 편집 파일을 유지한 채 로컬 추적 브랜치와 변경 경로 최대 12개를 확인할 수 있습니다. 앞선 커밋과 뒤처진 커밋은 마지막으로 가져온 참조 기준입니다. PR은 최근 GitHub 조회 결과를 사용하며, 실행 중인 서비스와 AI 작업 및 승인 요청으로 이동할 수 있습니다.

Tab과 Shift+Tab으로 버튼과 입력란을 이동하고, 버튼에 포커스가 있을 때 Enter로 실행할 수 있습니다. 첫 실행 시 지원하는 시스템 언어를 따릅니다. 언어 버튼으로 영어·한국어·일본어·중국어 간체를 전환할 수 있습니다. 일부 상태 메시지와 외부 도구 출력은 영어로 표시됩니다.

**명령 검색**은 macOS에서 Cmd+K, Windows와 Linux에서 Ctrl+K로 엽니다. 영어와 현재 언어를 함께 검색할 수 있습니다. **Parent**에서 상위 프로젝트 경로를 지정하거나 비워 관계를 해제합니다. 프로젝트 목록은 표시 중에 30초마다 갱신되며 저사양 모드에서는 2분마다 갱신됩니다.

명령 검색에 `#`을 입력하면 현재 창의 파일·터미널·서비스·미션 역할만 표시합니다. 탐색기 사이드바에서는 승인 대기와 중단된 작업이 먼저 보입니다. 터미널로 이동해도 명령을 다시 실행하지 않습니다.

명령 검색에서 `@`를 입력하면 최근 프로젝트만 표시합니다. ↑·↓로 선택하고 Enter로 열거나 Esc로 취소합니다. 서비스를 선택하면 실행 전에 제어 화면이 열립니다.

**작업 복귀**에서 저장 당시 개수와 현재 창에서 실행 중인 세션을 구분합니다. 실행 중인 세션을 선택하거나 탭을 복원하고 서비스 프로필, Codex 세션, 외부 도구를 검토할 수 있습니다. 종료된 셸은 직접 새로 시작해야 합니다.

**Remember tabs**는 저장한 탭 경로와 활성 탭을 기억합니다. **Restore tabs**로 다시 열 수 있습니다. 미저장 내용을 기록하거나 셸 명령을 다시 실행하지 않습니다.

**Split right**로 다른 탭을 나란히 편집합니다. 선택한 문자열은 Cmd/Ctrl+Shift+L로 최대 500개 위치에서 함께 수정할 수 있습니다. Rust 파일에서 정의·참조·완성과 한 파일 내 이름 변경은 저장한 소스를 신뢰한 뒤 요청합니다. **Update local index**를 선택하면 프로젝트별 검색 인덱스를 만듭니다. 원문 대신 해시를 보관하며 암호화 기능은 아닙니다.

[편집기](docs/editor.md) · [외부 IDE 연결](docs/ide-bridge.md) · [하네스 라이브러리](docs/harness-library.md) · [사용량](docs/usage.md) · [서비스 감독](docs/supervisor.md) · [서비스 시작 순서](docs/service-chains.md) · [릴리스 파일](docs/release-assets.md) · [설정 복구](docs/updates.md)

**Projects**의 **Log days**와 **Cache days**로 권장 보존 기간을 바꿀 수 있습니다. 기본값은 30일입니다. **Size**는 수정 시각 기준으로 검토할 용량만 표시합니다. 자동 삭제는 하지 않습니다. 프로젝트 목록에는 여기서 마지막으로 연 시각을 표시합니다. 용량을 조회하면 인식된 캐시·로그·Git 메타데이터를 제외한 파일의 최근 수정 시각도 확인할 수 있습니다.

## 실행 방법

rustup과 운영체제의 네이티브 빌드 도구를 설치한 환경에서 실행합니다. 이 폴더에 지정한 Rust 버전이 적용됩니다.

```sh
cargo run --locked -p kitweft-desktop -- /프로젝트/경로
```

macOS에서는 Xcode 환경에서 `cargo xtask macos-dev`로 만듭니다. 두 Mac용 Rust 타깃이 설치돼 있으면 `--universal`을 붙일 수 있습니다. 빌드만으로는 창이 열리지 않습니다. 사용하려면 `target/debug/Kitweft.app`을 열 수 있습니다. 로컬 임시 서명만 적용했고 배포용 공증은 받지 않았습니다.

**Open folder**로 폴더를 선택하거나 시작할 때 파일 경로를 전달합니다. 본문에서 여러 줄을 바로 편집합니다. Cmd/Ctrl+S로 저장하고 Cmd/Ctrl+Z로 실행 취소, Cmd/Ctrl+Shift+Z로 다시 실행합니다. **Revert**로 마지막 저장본으로 돌아간 뒤에도 실행 취소할 수 있습니다. 글자를 조합 중이거나 외부에서 파일이 변경되면 저장을 보류합니다. 충돌 후 다시 열기 전에 초안을 따로 보관하세요.

신뢰하는 저장소에서만 **Trust & inspect Git**을 사용하세요. 시스템 Git이 설정된 필터를 실행할 수 있습니다. **Stage**와 **Unstage**는 선택한 파일 전체의 인덱스만 변경하며 커밋과 푸시는 하지 않습니다. Stage와 작업본의 변경이 섞이면 인덱스에만 남은 내용을 보호하기 위해 작업을 차단합니다. 미추적 파일은 Stage 전까지 Diff가 비어 있을 수 있습니다. 외부 변경 후에는 **Refresh**를 누르세요.

## 프로젝트와 편집기

- **Projects**에서 지정한 폴더를 최대 10,000개까지 탐색하고 실제 Git Worktree 관계를 확인합니다. **Group**으로 그룹을 바꾸거나 이름을 비워 자동 그룹으로 복원합니다. 사용자 설정은 `~/.kitweft/groups.json`에 저장합니다.
- **환경**에서 [프로젝트 버전 변경](docs/environment.md#project-versions-and-shared-tool-installations)과 공유 개발 도구 설치·제거를 따로 검토합니다. 공유 도구 명령은 서비스 화면에서 직접 실행해야 시작됩니다.
- **공유 파일**에서 [한 문서의 실시간 편집과 보기](docs/sharing.md#live-editing-in-a-trusted-shared-folder)를 선택할 수 있습니다. 편집 내용은 공유 폴더에 자동으로 게시되며 프로젝트 파일은 별도로 저장합니다.
- **공유 파일**에서 이미 신뢰한 OpenSSH 호스트와 POSIX 프로젝트 절대 경로를 지정해 [원격 개발 터미널](docs/sharing.md#remote-development-terminal)을 열 수 있습니다.
- **프로젝트** 검색에서 `stack:rust tag:backend`처럼 조건을 조합합니다. 스택과 태그는 대소문자 구분 없이 정확히 일치해야 합니다. 스택 이름에 공백이 있으면 `stack:react-native`처럼 하이픈을 사용하세요. `path:`, `group:`, `parent:`, `note:`는 일부만 입력해도 검색됩니다.
- **Remember**로 현재 폴더와 파일 경로를 `~/.kitweft/last-workspace.json`에 기억시킵니다. 경로 인수 없이 시작하면 해당 위치를 복원합니다. 미저장 내용은 보관하지 않으며 셸과 서비스를 자동 실행하지 않습니다. **Harness status**로 로컬 하네스를 확인하고 **Read handoff**로 기존 인계를 읽습니다.
- **Find** 또는 Cmd/Ctrl+F로 열린 파일을 검색합니다. Rust, Python, JS/TS, Markdown의 구문을 줄 단위로 강조합니다. **Trust & diagnose Rust**는 저장된 파일을 rust-analyzer로 진단합니다. 프로젝트의 빌드 코드가 실행될 수 있어 신뢰한 폴더에서만 사용하세요.

## Git과 GitHub

**Hunks**와 **Staged hunks**로 기존 텍스트 파일의 일부 변경만 Stage하거나 해제합니다. **Branches & commit**에서 로컬 브랜치를 만들거나 전환하고, 전체 인덱스를 검토한 후 커밋합니다. 검토 후 브랜치나 인덱스가 달라지면 다시 검토해야 합니다. 서명 또는 커밋 훅이 설정된 저장소는 Git CLI에서 커밋하세요.

**기록 → 임시 저장 검토**에서 추적 중인 파일의 변경 내용을 확인하고 임시 저장할 수 있습니다. [복원](docs/integration.md#save-and-restore-tracked-work)은 작업 폴더가 깨끗할 때 별도로 확인하며, 복원 후에도 원본 Stash가 남습니다.

**Remotes & GitHub**에서 새 하위 폴더로 Clone, Fetch, fast-forward Pull, 대상 확인 후 Push, PR과 CI 조회를 지원합니다. 기존 Git과 gh 인증을 사용합니다. Clone이 중단되면 부분 파일이 남을 수 있습니다.

## 터미널과 서비스

**Start shell**로 프로젝트 루트에서 셸을 열고 **+ Shell**로 탭을 추가합니다. 한 줄을 입력하고 Enter 또는 **Send**를 누릅니다. Ctrl+C 또는 **Interrupt**로 실행 중인 명령을 중단합니다. **Hide**는 셸을 유지하고 **Close tab**은 해당 셸을 종료합니다. 작업 폴더를 바꾸려면 실행 중인 셸과 서비스를 먼저 종료하세요.

**Services**에서 실행 프로필을 불러오거나 직접 입력한 명령을 **Run service**로 실행합니다. 포그라운드에서 동작하는 명령을 사용하세요. **Logs**에서 출력을 보고 **Stop**으로 앱이 만든 그룹만 종료합니다. **Reuse**는 종료된 명령을 입력창으로 복사합니다. TCP 포트 조회는 Unix `lsof`가 필요합니다. 명령과 출력이 화면에 보이므로 비밀값은 입력하지 마세요.

로컬 셸에서 **명령 설명**을 누르고 `깃 상태`, `최근 커밋`, `현재 브랜치`, `현재 경로`, `검사 후 테스트해줘` 등을 입력한 뒤 **명령 초안 만들기**를 누릅니다. Cargo와 npm을 함께 쓰면 앞에 `rust` 또는 `npm`을 붙이세요. 병렬 단계는 워크플로우를 사용합니다. 정해진 명령을 로컬에서 조합하며 AI를 호출하거나 기존 입력을 덮어쓰지 않습니다. 프로젝트 스크립트가 실행될 수 있으므로 현재 셸의 폴더와 명령을 확인한 뒤 전송하세요.

macOS와 Linux에서 tmux가 설치된 경우 복귀 화면의 **지속 셸 열기**로 프로젝트 전용 셸을 만들거나 이어서 사용합니다. **지속 셸 재접속**은 남아 있는 세션에만 연결합니다. 탭이나 앱을 닫아도 명령과 기존 환경 변수는 유지됩니다. 비밀값 입력에 주의하고 종료하려면 셸에 `exit`를 입력하세요. 프로젝트 이동이나 재부팅 후에는 연결되지 않을 수 있습니다. 지속 셸에서는 동시 전송과 AI 로그 전달을 차단합니다. tmux가 화면을 다시 그리면 동일한 줄이 반복될 수 있습니다.

[IDE 연결](docs/ide-bridge.md#project-preferences)에서 프로젝트별 외부 편집기와 새 로컬 셸을 선택합니다. 기본값은 Unix의 /bin/sh와 Windows의 cmd.exe입니다. 현재 PTY는 한 줄에 최대 1,023바이트를 입력받습니다. 일반 텍스트 출력은 최근 1,000줄, 줄당 최대 4,096자를 보관합니다. 전체 화면 프로그램 표시와 종료된 일반 셸 복원은 지원하지 않습니다. Windows 터미널은 컴파일만 검사했습니다.

## AI 세션과 사용량

**Codex**로 현재 폴더의 로컬 세션을 조회합니다. **Usage**는 계정 한도의 구간별 사용률을 표시하고, 세션 토큰은 해당 작업의 사용량 이벤트를 받으면 표시합니다. **Ask**는 읽기 전용으로 요청합니다. **Edit project**는 작업 폴더의 변경을 허용하며 모든 수정에 개별 승인 창이 뜨는 것은 아닙니다. 명령 승인 요청은 샌드박스 밖에서 실행될 수 있으니 내용을 확인하세요. **Interrupt**는 작업 중단을 요청합니다. 최근 12개 턴의 요약부터 불러옵니다. **Load older turns**로 앞선 대화를 읽습니다. 응답 한 건은 4MiB로 제한됩니다.

**AI providers**에서 Claude Code, Gemini CLI, OpenCode, Aider 또는 Ollama를 선택합니다. [도구별 지원 범위와 비용](docs/agents.md)을 확인하세요.

**AI 공급자**에서 도구별로 모델을 지정할 수 있습니다. CLI 모델을 비우면 해당 도구의 기본값을 사용합니다. 도구를 전환하면 전송 대상을 다시 확인합니다.

**AI 공급자 → Ollama → 로컬 모델 찾기**에서 설치한 모델을 선택합니다. 목록 조회 시 프롬프트를 보내지 않습니다. 로컬 Ollama 서버를 먼저 실행하세요.

창을 열지 않는 검사는 `cargo xtask check`로 실행합니다. 내부 문서 링크와 제목만 검사하려면 `cargo xtask docs`를 사용하세요. 의존성·자산의 라이선스 선언은 `cargo xtask licenses`로 확인합니다. 실제 창 테스트는 별도 명령이며 포커스가 이동합니다.

[검증 명령](README.md#checks) 중 창 테스트는 그래픽 세션이 필요합니다. `cargo xtask runtime`의 PTY와 Codex 스키마 시험은 독립 실행되며 실제 창 테스트는 Unix 셸 탭 2개와 서비스 실행도 확인합니다. Codex 창 연결 시험은 KITWEFT_TEST_CODEX=1로 활성화합니다. 큰 UTF-8 파일은 구간별로 편집합니다. 다른 프로그램에서 동시에 수정했다면 저장 전에 변경 내용을 확인하세요. Windows, Linux, Intel Mac은 검증 전입니다.

[AGPL-3.0](LICENSE) · [GPUI 입력 예제의 Apache-2.0 라이선스](docs/licenses/GPUI-APACHE-2.0)
