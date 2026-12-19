<p align="right"><a href="README.md">English</a> &nbsp; / &nbsp; <strong>한국어</strong></p>

<p align="center">
  <a href="https://choijunhuk.github.io/Kitweft/?lang=ko"><img width="100%" src="docs/brand/banner.svg" alt="Kitweft — Your entire development ecosystem. One place."></a>
</p>

<p align="center">프로젝트, Git, 터미널과 AI 코딩 에이전트를 한곳에서 관리하는 Rust 데스크톱 앱</p>
<p align="center">
  <a href="https://github.com/choijunhuk/Kitweft/releases/download/v0.1.0-dev.6/Kitweft-macos-universal-preview.zip"><img src="docs/brand/download-ko.svg" width="206" alt="Mac용 다운로드"></a>
</p>
<p align="center"><a href="https://choijunhuk.github.io/Kitweft/?lang=ko">홈페이지</a> &nbsp; · &nbsp; <a href="https://choijunhuk.github.io/Kitweft/guide.html?lang=ko">가이드</a> &nbsp; · &nbsp; <a href="https://github.com/choijunhuk/Kitweft/releases/tag/v0.1.0-dev.6">릴리스 노트</a> &nbsp; · &nbsp; <a href="https://github.com/choijunhuk/Kitweft/discussions">토론</a></p>

<p align="center">
  <a href="docs/site/assets/workspace-ko.gif"><img src="docs/site/assets/workspace-ko.png" width="100%" alt="Kitweft 분할 편집기와 Git 터미널"></a>
  <br>
  <a href="docs/site/assets/workspace-ko.gif">▶ 8.5초 작동 예시 보기</a>
</p>

## 시작하기

**v0.1.0-dev.6 · 한정 프리뷰**

[Mac · Apple Silicon ZIP 다운로드](https://github.com/choijunhuk/Kitweft/releases/download/v0.1.0-dev.6/Kitweft-macos-universal-preview.zip) · [SHA-256 확인](https://github.com/choijunhuk/Kitweft/releases/download/v0.1.0-dev.6/Kitweft-macos-universal-preview.zip.sha256) · [설치와 복구](docs/packaging.md#local-installation-and-recovery)

[Windows x64](https://github.com/choijunhuk/Kitweft/releases/download/v0.1.0-dev.6/Kitweft-windows-x64-preview.zip) · [SHA-256](https://github.com/choijunhuk/Kitweft/releases/download/v0.1.0-dev.6/Kitweft-windows-x64-preview.zip.sha256)

[Linux x86_64](https://github.com/choijunhuk/Kitweft/releases/download/v0.1.0-dev.6/Kitweft-linux-x86_64-preview.tar.gz) · [SHA-256](https://github.com/choijunhuk/Kitweft/releases/download/v0.1.0-dev.6/Kitweft-linux-x86_64-preview.tar.gz.sha256)

Windows와 Linux는 GitHub 러너에서만 검증한 미서명 프리뷰입니다. OS 보안 설정을 유지하고 테스트 프로젝트에서 사용하세요.

Apple 공증이 없어 macOS에서 실행이 차단될 수 있습니다. 중요한 작업은 백업하고 테스트 프로젝트부터 열어 보세요. Intel Mac, Windows, Linux는 실기기 검증이 남아 있습니다.

### 프로젝트를 열고 바로 해볼 일

폴더를 열고 홈에 원하는 작업을 적으세요. 설치한 AI를 고른 뒤 **전송 전 확인**을 누르세요. 대상과 내용을 확인하고 **전송 확인**을 눌러야 요청이 전달됩니다. 개발자 기능은 **개발자 설정**에서 펼칠 수 있습니다.

| 작업 | 사용 방법 |
| --- | --- |
| 파일과 프로젝트 전환 | <kbd>⌘ K</kbd> 또는 <kbd>Ctrl K</kbd>를 누르고 열린 작업은 `#`, 최근 프로젝트는 `@`로 찾으세요. |
| 코드 검토 | 파일을 나란히 열고 변경한 줄에 의견을 남긴 뒤 필요한 부분만 AI에 전달하세요. |
| 개발 서버 관리 | 터미널에서 명령을 검토하고 서비스별 포트와 실행 로그를 확인하세요. |
| MCP 서버 연결 | **전체 도구**에서 `MCP`를 찾아 실행 파일을 선택하고 [등록 전 해시를 확인하세요](docs/extensions.md#connect-an-additional-local-mcp-server). |
| AI 작업 분담 | 역할마다 모델을 지정하고 보고된 토큰·비용·한도를 확인하세요. |

**AI 연결** · Codex, Claude Code, Gemini CLI, Antigravity (agy), OpenCode, Aider, Ollama를 지원합니다. 제공자에 따라 설치·인증과 사용료가 필요합니다. [지원 범위](docs/agents.md)

## 소스에서 실행

Rust와 운영체제별 빌드 도구를 준비한 뒤 저장소에서 실행하세요.

```sh
cargo run --locked -p kitweft-desktop -- /path/to/project
```

[한국어 사용 설명서](docs/workspace.ko.md) · [권한 설정](docs/permissions.md) · [빌드 및 패키징](docs/packaging.md) · [검증 기록](docs/verification.md)

---

[문제 신고](https://github.com/choijunhuk/Kitweft/issues) · [제품 기획서](docs/Kitweft.md) · [AGPL-3.0](LICENSE) · [GPUI 입력 예제 라이선스](docs/licenses/GPUI-APACHE-2.0)
