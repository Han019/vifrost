# CI 설계서

## 1. 개요

### 1.1 목적

GitHub Actions에서 Windows Rust 호스트와 macOS 네이티브 게스트의 빌드와 테스트를 검증한다.

### 1.2 설계 원칙

- 호스트와 게스트는 각각 대상 운영체제에서 독립적으로 검증한다.
- `main` 병합 시 성공한 CI를 요구하는 정책은 GitHub 브랜치 보호 또는 규칙 세트에서 설정한다.
- 실제 GPU, 장치 권한, 네트워크 연결 시험은 개발자가 보유한 기기에서 별도로 기록한다.

## 2. 적용 범위

### 2.1 검증 대상

| 대상 | 경로 및 Cargo 패키지 | 운영체제 |
|---|---|---|
| 호스트 (Server) | `server/`, `server` | Windows |
| 게스트 (Client) | `client-macos/`, `client-macos` | macOS |
| 공통 프로토콜 및 로직 | `common/`, `common` | Windows 및 macOS |

워크플로의 Cargo 작업은 루트 `Cargo.toml`, `Cargo.lock`과 위 패키지를 사용한다.

### 2.2 초기 검증 범위

- Ubuntu 공통 작업에서 Rust 포맷을 확인하고 PR의 커밋 메시지를 검증한다.
- 각 대상 OS에서 Clippy, Debug 빌드, 단위·통합 테스트, Release 빌드를 실행한다.
- 의존성 일관성은 Clippy·빌드·테스트의 `--locked` 옵션으로 확인한다.

### 2.3 초기 검증 제외 범위

- 별도 취약점 스캔, 성능·부하, 퍼징 작업은 후속 검토에 둔다.
- 초기 macOS 앱은 개인 Mac에서 빌드해 사용한다. 외부 배포용 패키징, 공증 및 자동 릴리스는 초기 범위에서 제외한다.
- iOS 빌드와 실제 기기 검증은 macOS 게스트 개발 이후 추가한다.

## 3. 실행 환경

| 항목 | 구성 |
|---|---|
| CI 플랫폼 | GitHub Actions |
| Runner 유형 | GitHub-hosted Runner |
| 공통 검사 Runner | `ubuntu-latest` |
| Windows 호스트 Runner | `windows-latest` |
| macOS 게스트 Runner | `macos-latest` |
| 언어·빌드 도구 | Rust stable, Cargo |
| 의존성 캐시 | `Swatinem/rust-cache` |
| Workflow 경로 | [`.github/workflows/ci.yaml`](../.github/workflows/ci.yaml) |

## 4. 실행 조건

| 이벤트 | 대상 | 실행 여부 |
|---|---|---|
| Pull Request | `main` 대상 | 변경 경로에 맞춰 실행하고 커밋 메시지를 검사 |
| Workflow Dispatch | 수동 실행 | 워크플로 검사와 전체 Rust 검사 실행 |

동일한 Git 참조에서 새 실행이 시작되면 진행 중인 실행을 취소한다.

PR은 대상 브랜치와의 공통 조상부터 PR의 최신 커밋까지 변경된 경로를 확인한다. 여러 영역을 수정하면 해당 검사를 함께 실행한다.

| 변경 경로 | 커밋 메시지 검사 외 실행 작업 |
|---|---|
| `client-macos/` | 클라이언트 포맷 검사 및 macOS CI |
| `server/` | 서버 포맷 검사 및 Windows CI |
| `common/` | 공통 패키지 포맷 검사 및 Windows·macOS CI |
| 루트 Cargo·Rust 설정 | 세 패키지 포맷 검사 및 Windows·macOS CI |
| `.github/` | Ubuntu에서 GitHub Actions 워크플로 검사 |
| `docs/`, `README.md` | 커밋 메시지 검사만 실행 |

## 5. 파이프라인 구조

커밋 메시지 검사와 변경 경로 확인은 병렬로 실행한다. 경로 확인이 끝나면 선택된 검사들이 병렬로 실행된다.

| 작업 | 검증 내용 |
|---|---|
| `changes` | PR 변경 경로에 따라 실행할 검사 선택. 수동 실행 시 전체 검사 선택 |
| `commit-check` | PR에 포함된 머지 커밋 외 커밋 제목의 형식 검사 |
| `format-check` | 선택된 Rust 패키지의 포맷 확인 |
| `workflow-check` | `actionlint`로 GitHub Actions 워크플로 검사 |
| `server` | Windows에서 `server`의 Clippy·테스트 및 Debug·Release 빌드. `common`이 선택된 경우 해당 패키지의 Clippy·테스트도 실행 |
| `client` | macOS에서 `client-macos`의 Clippy·테스트 및 Debug·Release 빌드. `common`이 선택된 경우 해당 패키지의 Clippy·테스트도 실행 |

```mermaid
flowchart TD
    A["PR / 수동 실행"] --> B["Detect Changed Files · Ubuntu"]
    A -->|PR만| C["Commit Message Check · Ubuntu"]
    B -->|Rust 패키지| D["Format Check · Ubuntu"]
    B -->|GitHub 설정| E["Workflow Check · Ubuntu"]
    B -->|서버 또는 공통| F["Server CI · Windows"]
    B -->|클라이언트 또는 공통| G["Client CI · macOS"]
```

## 6. 실제 기기 검증

| 환경 | 검증 내용 |
|---|---|
| Windows PC | DXGI 화면 캡처, 하드웨어 H.264 인코딩, WASAPI 오디오, 입력 및 가상 장치. 자체 가상 디스플레이는 드라이버 설치, 물리 모니터 전원 차단 시 캡처, 종료 후 화면 복원을 별도로 검증 |
| 개인 Mac | 네이티브 디코딩과 렌더링, 키보드·마우스, 장치 권한 및 로컬 빌드 실행 |
| Windows PC와 Mac의 LAN | WAN 차단 상태에서 승인, 영상·음성·입력, 끊김 복구 및 지연 측정 |
| Windows PC와 Mac의 서로 다른 네트워크 | Tailscale 직접/릴레이 경로, 접근 정책, 지연 및 재접속. 내장 VPN은 도입 결정 이후 별도 검증 |
| iPhone | macOS 이후 iOS 확장 시 터치·회전, 로컬 네트워크와 장치 권한 검증 |

실제 기기 시험의 환경과 측정 결과는 [개발 로드맵의 테스트 계획](03-development-roadmap.md#5-테스트-계획)에 따라 기록한다.
