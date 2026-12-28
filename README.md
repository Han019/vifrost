# Vifrost

Windows PC에서 실행 중인 게임과 데스크톱을 Mac에서 스트리밍하고 조작하기 위한 개인 프로젝트입니다. Windows 호스트가 화면과 시스템 소리를 보내고, macOS 게스트가 키보드와 마우스 입력을 호스트로 전달합니다.

현재는 설계 및 저장소 초기화 단계입니다. 기획안, 기술 설계서, 로드맵과 GitHub Actions 워크플로가 있으며, 실행 가능한 앱은 Rust 워크스페이스 구성부터 개발합니다.

## 초기 개발 범위

- Windows 11 호스트 1대와 macOS 네이티브 게스트 1대를 LAN에서 연결합니다.
- 호스트에서 게스트 연결을 승인하고, 화면·시스템 소리 전송과 키보드·마우스 입력을 검증합니다.
- WebRTC에서 H.264 영상과 Opus 오디오를 검증합니다. 1080p 60fps는 초기 측정 목표입니다.
- macOS 게스트는 초기에는 개인 Mac에서 빌드해 사용합니다.
- 물리 모니터를 꺼도 스트리밍할 수 있도록 Windows용 가상 디스플레이 드라이버를 자체 개발합니다.

## 개발 순서

1. **LAN MVP** — Windows에서 화면 캡처와 하드웨어 인코딩을 검증하고, Mac에서 영상 수신과 기본 조작을 구현합니다.
2. **Tailscale 외부 접속 검증** — 서로 다른 네트워크에서 영상·소리·입력, 지연, 재접속을 확인합니다.
3. **앱 내장 VPN 검토** — Tailscale 검증 결과를 바탕으로 WireGuard 기반 터널 도입 여부를 결정합니다. 연결 경로 관리를 스트리밍 엔진과 분리해 기존 미디어와 입력 처리를 재사용할 수 있도록 설계합니다.

iOS 게스트는 macOS LAN MVP가 완성된 이후 개발합니다.

## 저장소 구성

| 경로 | 역할 |
| --- | --- |
| `server/` | Windows Rust 호스트. 화면·소리 캡처, 인코딩, 세션, 입력 처리 예정 |
| `client/` | macOS 네이티브 게스트. 영상·소리 수신, 렌더링, 입력 전송 예정 |
| `common/` | 호스트와 게스트가 공유하는 프로토콜 및 메시지 검증용 Rust 라이브러리 예정 |
| [`docs/`](docs/) | 제품 기획, 기술 설계, 개발 및 검증 계획 |
| [`.github/workflows/ci.yaml`](.github/workflows/ci.yaml) | Windows 호스트와 macOS 게스트를 각각 빌드하고 검사하는 GitHub Actions 워크플로 |

CI의 Cargo 검사는 루트 워크스페이스와 세 패키지가 구성된 후 실행할 수 있습니다. GPU 캡처·디코딩, 장치 입력, 네트워크 연결은 실제 Windows PC와 Mac에서 검증합니다.

## 문서

- [제품 기획안](docs/01-product-plan.md)
- [기술 아키텍처](docs/02-technical-architecture.md)
- [개발 로드맵 및 검증 계획](docs/03-development-roadmap.md)
- [CI 설계서](docs/ci.md)
