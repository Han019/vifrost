# Vifrost

Windows PC에서 실행 중인 게임과 데스크톱을 Mac에서 스트리밍하고 조작하기 위한 개인 프로젝트입니다. Windows 호스트가 화면과 시스템 소리를 보내고, macOS 게스트가 키보드와 마우스 입력을 호스트로 전달합니다.

현재는 Windows 화면을 WebRTC로 전송하고 실제 Mac에서 H.264 영상을 재생하는 기술 검증(PoC)까지 마쳤습니다. Windows에서는 DXGI로 물리 모니터와 `Vifrost` 가상 모니터의 프레임을 캡처하는 것도 확인했습니다.

## Windows 화면 캡처 실행

Rust MSVC 환경의 Windows PC에서 잠금이 풀린 바탕화면으로 로그인하고, 저장소 루트에서 실행합니다.

```powershell
cargo build -p server --locked
cargo run -p server
```

기본 실행에서는 주 모니터를 캡처합니다. Windows가 `Vifrost`를 주 모니터로 전환했거나, 기존 주 모니터의 DXGI 출력이 끊겼을 때 `Vifrost`가 활성 상태라면 가상 모니터를 사용합니다. 특정 화면을 지정하려면 `cargo run -p server -- --display Vifrost`를 실행합니다.

캡처에 성공하면 GPU 이름, 캡처 대상 해상도, 프레임 크기와 픽셀 형식이 출력됩니다. `Vifrost`를 캡처하면 디스플레이 이름과 Windows가 보고하는 주사율도 확인할 수 있습니다. CLI는 프레임 한 장을 GPU 텍스처로 가져와 로그를 출력하고 종료합니다.

### 연속 캡처 측정

물리 모니터와 가상 모니터를 각각 **1920×1080 / 60Hz**로 설정합니다. 측정할 화면에서 같은 60fps 영상을 재생하고 마우스를 움직이지 않은 상태로 아래 명령을 각각 실행합니다.

```powershell
cargo run -p server --release -- --benchmark-seconds 10
cargo run -p server --release -- --display Vifrost --benchmark-seconds 10
```

첫 번째 명령은 기본 디스플레이 선택을 사용합니다. 물리 모니터를 비교 대상으로 삼을 때는 해당 모니터가 주 모니터인지 확인합니다.

측정 결과에는 새 데스크톱 프레임 수, 실제 캡처 FPS, DXGI 화면 갱신 타임스탬프 기준 프레임 간격 P50·P95, 한 프레임에 합쳐진 추가 갱신 수, 캡처 대기 타임아웃 횟수가 포함됩니다. 마우스 포인터만 바뀐 이벤트는 프레임 수에서 제외합니다. 정지 화면에서는 갱신이 줄어들며 프레임 간격을 계산할 표본이 부족할 수 있습니다.

### 물리 모니터를 끈 상태에서 확인

별도로 빌드·등록한 Microsoft IddCx 샘플의 `IddSampleApp.exe`를 실행한 채, Windows의 **설정 → 시스템 → 디스플레이**에서 `Vifrost`를 활성화하고 **1920×1080 / 60Hz**로 설정합니다. 아래 명령을 실행하고 대기 중에 물리 모니터 전원을 끕니다. 캡처가 끝난 뒤 모니터를 다시 켜서 로그를 확인합니다.

```powershell
Start-Sleep -Seconds 15
cargo run -p server
```

실제 Windows PC에서 물리 모니터의 전원을 끈 뒤 `--display` 옵션 없이 실행해 `Vifrost`가 자동으로 선택되고 1920×1080 BGRA8 프레임이 캡처되는 것을 확인했습니다. [실제 기기 로그](docs/03-development-roadmap.md#가상-모니터-검증-기록)

## 하드웨어 H.264 인코더 확인

```powershell
cargo run -p server -- --list-encoders
```

Windows Media Foundation에 등록된 하드웨어 H.264 비디오 인코더의 개수와 이름을 출력합니다. 이 명령은 인코더 목록만 조회합니다.

### H.264 테스트 영상 녹화

Windows 11 25H2 이상에서 실행합니다. 캡처할 디스플레이의 GPU에 Media Foundation 하드웨어 H.264 인코더가 등록되어 있어야 합니다.

```powershell
cargo run -p server --release -- --record capture.mp4
```

`--display Vifrost`를 추가하면 활성 상태인 가상 모니터를 선택합니다. D3D11에서 화면을 NV12로 변환하고, Media Foundation의 하드웨어 H.264 인코더로 **1920×1080, 30fps, 3초** 분량의 무음 MP4를 만듭니다. 이미 있는 파일은 덮어쓰지 않습니다.

### WebRTC 실시간 송신

```powershell
cargo run -p server --release -- --stream 127.0.0.1:8080
```

`--display Vifrost`로 캡처 대상을 지정할 수 있습니다. 수신기가 연결되면 Windows 호스트에서 화면을 캡처해 720p 30fps H.264로 하드웨어 인코딩하고, 각 프레임을 즉시 WebRTC 영상 트랙으로 보냅니다.

- 수신기가 H.264 영상 수신용 SDP offer를 만들고 ICE 후보 수집을 완료합니다.
- `POST /offer`에 `{"type":"offer","sdp":"…"}`를 JSON으로 보내면 서버가 ICE 후보를 포함한 SDP answer를 반환합니다.
- 동시에 수신기 한 대를 연결할 수 있습니다. 로컬 검증에는 루프백 주소를 쓰고, LAN에서 검증할 때는 신뢰하는 네트워크의 Windows 호스트 IP를 지정합니다. 이 테스트용 시그널링에는 기기 인증이 없습니다.

### macOS에서 영상 받기

Windows 서버를 Mac에서 접근할 수 있는 Windows 주소와 포트로 실행합니다.
Mac의 저장소 루트에 Git이 무시하는 `vifrost.local.toml`을 만들고, 예시 주소를 실제 Windows 주소와 포트로 바꿉니다.

```toml
[client]
host_url = "http://192.0.2.10:8080"
```

같은 디렉터리에서 `cargo run -p client-macos --locked`를 실행한 뒤, Vifrost 창에서 **연결**을 누릅니다. 이 클라이언트의 범위는 영상 재생과 연결 종료입니다. 오디오, 키보드·마우스 입력, 기기 인증은 후속 작업입니다.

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
| `server/` | Windows Rust 호스트. DXGI 화면 캡처, 하드웨어 H.264 녹화와 WebRTC 영상 송신 |
| `client-macos/` | macOS 게스트 (Cargo 패키지 `client-macos`). WebKit을 사용한 WebRTC 영상 수신·재생 PoC |
| `common/` | 호스트와 게스트가 공유하는 프로토콜 및 메시지 검증용 Rust 라이브러리 예정 |
| [`docs/`](docs/) | 제품 기획, 기술 설계, 개발 및 검증 계획 |
| [`.github/workflows/ci.yaml`](.github/workflows/ci.yaml) | Windows 호스트와 macOS 게스트를 각각 빌드하고 검사하는 GitHub Actions 워크플로 |

CI는 루트 워크스페이스의 세 패키지를 검사합니다. GPU 캡처·디코딩, 장치 입력, 네트워크 연결은 실제 Windows PC와 Mac에서 검증합니다.

## 문서

- [제품 기획안](docs/01-product-plan.md)
- [기술 아키텍처](docs/02-technical-architecture.md)
- [개발 로드맵 및 검증 계획](docs/03-development-roadmap.md)
- [CI 설계서](docs/ci.md)
