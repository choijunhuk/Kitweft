# 개발 지침
기존 변경을 보존한다. 생성물과 공급업체 코드는 직접 수정하지 않는다.
## 구조와 책임
- . — Rust
- crates/core — Rust
- crates/desktop — Rust
하위 지침을 먼저 확인한다. 공유 계약 변경 시 소비 모듈까지 검증한다.
참고 README.md
검증 범위가 모호할 때만 project-harness audit으로 현재 모듈을 재확인한다. 인계 시 마지막 검증과 미해결 위험을 남긴다.
이 디렉터리의 검증 후보. 스크립트와 CI를 검토한 후 관련 항목만 실행한다.
- cargo test
- cargo build
실패·미실행·테스트 0건은 통과로 보고하지 않는다.
