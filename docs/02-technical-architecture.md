# 기술 아키텍처 및 설계안

- 상태: Proposed v0.2
- 전제: Windows 11 Rust 호스트, macOS 네이티브 게스트 1대, 초기 LAN, H.264 SDR 1080p60
- 목표: 캡처·인코딩·입력 및 WebRTC 세션을 유지하면서 IP 연결 경로를 확장할 수 있는 설계

## 1. 아키텍처

```mermaid
flowchart LR
  subgraph HOST["Windows 호스트 (사용자 세션)"]
    GPU["게임 / Desktop"]
    CAP["DXGI Capture"]
    PRE["GPU BGRA → NV12"]
    ENC["H.264 HW Encoder"]
    MIX["WASAPI Loopback"]
    OP["Opus Encoder"]
    RTC["WebRTC Transport"]
    CTRL["Session / Pairing"]
    IN["Input Router"]
    VD["Virtual Device Adapters"]
    GUI["Tauri GUI / Tray"]
    GPU --> CAP --> PRE --> ENC --> RTC
    MIX --> OP --> RTC
    RTC --> IN --> GPU
    RTC --> VD --> GPU
    GUI -->|"Local IPC"| CTRL
    CTRL --> RTC
  end
  subgraph GUEST["macOS 게스트"]
    WEB["WebRTC Receiver"]
    AV["Video / Audio"]
    INPUT["Mouse / Keyboard / Pad"]
    MIC["Microphone"]
    WEB --> AV
    INPUT --> WEB
    MIC --> WEB
  end
  PATH["IP 연결 경로<br/>LAN → Tailscale → 앱 내장 VPN 검토"]
  RTC <-->|"WebRTC 미디어 / DataChannel"| PATH
  CTRL <-->|"HTTPS / WSS 시그널링"| PATH
  PATH <--> WEB
```

Rust는 비즈니스 로직, OS API 연결, 프레임 큐, 장치 상태 및 네트워크 전송을 담당한다. 게임 자체는 그대로 호스트에서 실행된다. 영상 인코딩은 GPU 전용 하드웨어로 맡긴다. 윈도우 API 호출에는 안전한 래퍼를 사용하고 불가피한 FFI/unsafe는 별도 모듈에 제한한다.

## 2. 핵심 기술 선택

| 계층 | 초기 권장 | 대안 또는 검증 필요 |
|---|---|---|
| OS 연동 | microsoft/windows-rs | Win32/COM 직접 호출 |
| 화면 캡처 | DXGI Desktop Duplication + D3D11 | Windows Graphics Capture (창 선택 등에 적합) |
| 색상 변환 | GPU D3D11 video processor, BGRA → NV12 | shader 변환 |
| 인코딩 | Media Foundation H.264 MFT, 하드웨어 인코더 우선 | GPU별 NVENC, Intel QSV, AMD AMF |
| 오디오 출력 캡처 | WASAPI loopback | 별도 가상 오디오 출력은 후순위 |
| 오디오 구간 | PCM → Opus (48kHz, 10/20ms 프레임 실험) | Opus FFI 및 리샘플러 |
| 전송 | webrtc-rs 기술 검증 | GStreamer webrtcbin / libdatachannel |
| 시그널링 | Axum + Tokio + rustls, WebSocket | 로컬 신뢰 인증서 방식 검증 |
| 호스트 GUI | Tauri + React/TypeScript | egui/eframe, Slint |
| 네이티브 입력 | windows-rs SendInput | 게임별 입력 호환성 검증 |
| 장치 탐색 | IP 직접 입력 | LAN mDNS/DNS-SD 후속 추가 |
| 로그/메트릭 | tracing / 네이티브 WebRTC 통계 | 로컬 JSON 진단 |
| 저장 | serde + 파일 + OS 보안 저장소 | SQLite는 필요해질 때만 |

웹 관리 GUI도 대안이다. Rust CLI와 로컬 HTTP 관리 화면만으로 빠르게 개발할 수 있지만 트레이, 설치, OS 통합 및 게스트 제어 권한 분리를 감안하면 Tauri를 추천한다. egui는 Rust 단일 언어로 구현이 쉬운 편이며 개발자용 도구에 적합하다. Slint는 네이티브 UI를 추구할 때 후보지만 라이선스 및 배포 요건을 확인해야 한다.

Tauri의 WebView에는 설정·상태 UI만 올린다. 비디오 프레임을 Tauri IPC나 JS로 복사하여 전달하지 않는다. 초기 엔진과 GUI를 단일 앱으로 패키징하더라도 코어는 독립 Cargo crate/실행 파일로 유지한다. GUI 종료와 호스트 종료를 분리하고, 초기는 사용자 세션 내 트레이 프로세스가 엔진을 관리한다. Windows 서비스화 시 Session 0과 로그인 세션 격리를 고려하여 서비스와 사용자 세션 에이전트를 분리한다.

## 3. 전송 방식 비교 및 선택

| 방식 | 장점 | 단점 | 적용 |
|---|---|---|---|
| WebRTC | 네이티브 수신, 암호화, RTP/RTCP, 데이터 채널, 오디오 역방향 모두 활용 | 실시간 미디어 협상, 외부 인코더 연동, 게스트 SDK별 버퍼·코덱 편차 | 초기 추천 |
| 자체 UDP/RTP | FEC/재전송/지연 정책 세밀한 제어 | 암호화, 손실 복구, 순서, 혼잡 제어, 클라이언트 전부 구현 | 성능 한계가 검증된 후 검토 |
| QUIC Datagram | 현대적인 암호화 전송, 신뢰형 스트림과 비신뢰 메시지 조합 | 미디어 계층과 클라이언트 플레이어 별도 구축, 브라우저 직접 P2P 모델 아님 | 선택적 신규 전송 백엔드 |
| TCP/WebSocket 영상 | 빠른 실험 | 패킷 손실 시 후속 데이터 지연, 영상 버퍼 증가 가능 | 디버그용 프레임 전송 한정 |

WebRTC는 캡처 또는 GPU 인코딩까지 자동으로 처리해 주는 Rust 라이브러리가 아니다. webrtc-rs에서 송신 트랙으로 사전 인코딩 H.264 액세스 유닛을 넘기는 경로, RTP packetizer, SDP profile-level-id/packetization-mode, RTCP 피드백, 오디오 타임스탬프를 직접 연결하고 검증한다. 초기 스파이크에서 실패할 경우 미디어 전송 모듈을 GStreamer 또는 libdatachannel 기반 구현으로 교체하되 Rust 세션/입력 엔진은 유지한다. 라이브러리 버전은 POC 검증 후 고정한다.

LAN에서는 외부 STUN/TURN 없이 host ICE 후보를 교환하여 직접 접속하는 구성을 우선한다. 호스트와 macOS 게스트의 다중 NIC 환경에서 ICE 후보와 방화벽 정책을 검증한다. WebRTC용 공용 STUN/TURN은 LAN MVP에 구성하지 않는다. Tailscale의 직접 연결과 릴레이 경로 검증은 별도 단계에서 수행한다.

## 4. 영상 경로

현재 호스트 CLI는 선택한 디스플레이 출력이 연결된 어댑터로 D3D11 장치를 만들고 DXGI Desktop Duplication으로 한 프레임을 획득한다. 프레임을 별도의 GPU 텍스처에 복사한 뒤 DXGI 프레임을 해제한다. CLI에는 GPU 이름, 모니터 해상도와 프레임 크기·픽셀 형식을 출력하며, 이름을 확인한 출력의 경우 Windows가 보고하는 주사율도 표시한다.

`--display <이름>`을 지정하면 Windows의 활성 디스플레이 경로에서 표시 이름을 찾고, 해당 경로의 GDI 소스 이름으로 DXGI 출력을 선택한다. 기본 실행은 주 모니터를 시도하고, DXGI 출력이 없거나 장치 또는 출력에 대한 접근을 잃으면 활성 `Vifrost`를 찾아 한 번 다시 캡처한다. Windows가 이미 `Vifrost`를 주 모니터로 지정했다면 첫 캡처에서 사용한다. 이 선택은 단일 프레임 CLI 실행 시점에 수행한다.

1. DXGI로 프레임의 GPU 텍스처 획득. 모니터 선택과 회전, 해상도, 커서 메타데이터 처리.
2. D3D11에서 스케일 및 BGRA → NV12 변환. CPU readback 최소화.
3. Media Foundation을 통해 하드웨어 H.264 인코더 검색. D3D11 입력 지원과 실제 복사 횟수 검증. GPU별 백엔드 추후 추가.
4. 낮은 지연을 위해 B-frame 및 lookahead 비활성화/제한, low latency 설정 지원 여부 확인.
5. H.264 access unit을 RTP로 packetize하고 SRTP 전송. 신규 연결·PLI/FIR 등에 IDR 요청, 필요한 SPS/PPS 제공.
6. macOS PoC는 WebKit의 WebRTC로 H.264를 수신하고 재생한다. 하드웨어 디코딩 사용 여부는 별도로 측정한다.
7. 송신 비트레이트는 유실률, RTT, 전송 피드백, 큐 및 실제 수신 상태에 따라 조절한다. WebRTC 라이브러리가 외부 인코더 설정까지 자동 변경한다고 가정하지 않는다.

### 자체 가상 디스플레이

현재 PoC에서는 별도로 빌드한 Microsoft IddCx C++/WDK 샘플과 `IddSampleApp.exe`로 `Vifrost` 가상 모니터 한 대를 등록한다. Rust 호스트 CLI는 이미 활성화된 이 화면을 기존 DXGI 경로로 캡처한다. 이후 연결이 승인된 세션에서 호스트가 가상 화면을 생성·정리하고, 선택한 화면을 인코딩 경로에 연결한다.

가상 화면의 단일 프레임 캡처는 1080p 60Hz SDR 구성에서 검증했다. 물리 모니터의 전원을 끈 상태에서 옵션 없이 CLI를 실행해 `Vifrost` 자동 선택과 프레임 획득도 확인했다. 창과 디스플레이 구성이 세션 종료 후 정상적으로 복원되는지 확인하고, Mac에 맞춘 해상도·주사율 자동 설정은 기본 동작을 검증한 뒤 추가한다.

### 프레임 처리 정책

캡처/인코딩 경로는 전용 worker 스레드에 둔다. COM 객체와 D3D11 컨텍스트의 스레드 소유권을 지킨다. Tokio는 시그널링, 세션, 비동기 전송에 사용한다. 캡처 후 큐는 작은 bounded queue로 유지하며 인코딩 이전 최신 프레임 우선 정책을 적용한다. 인코딩된 참조 프레임을 임의로 삭제하지 않는다. 부하가 크면 해상도/FPS/비트레이트를 줄이고 필요 시 새 IDR로 회복한다.

| 프리셋 | 해상도/FPS | 초기 비트레이트 |
|---|---|---|
| 절약 | 720p30 | 4-6 Mbps |
| 표준 | 1080p60 | 10-20 Mbps |
| 고화질 (확장) | 1440p60 | 20-35 Mbps |
| 고성능 (확장) | 4K60 / 1080p120 | 30-80 Mbps, 기기별 실험 |

수치는 설계 초기값이며 권장 인터넷 상품 속도가 아니다. 로컬 Wi-Fi의 실제 처리량 및 지연 분포로 검증한다. 해상도 변경은 인코더 재설정·코덱 재협상 필요성을 확인한다.

## 5. 오디오와 가상 마이크

### 호스트 소리 → 게스트

```
Windows 출력 장치 → WASAPI Loopback → PCM → 리샘플링 → Opus → WebRTC → 게스트 스피커
```

오디오 출력 장치 변경을 추적하고 A/V 타임스탬프를 단조 시계 기준으로 관리한다. 호스트 소리 음소거 정책과 캡처는 별개로 검증한다. 가상 출력 라우팅은 별도 확장이다.

### 게스트 마이크 → 호스트

```
게스트 마이크 → 권한 확인 → Opus/WebRTC 역방향 트랙
  → 호스트 수신/디코딩(PCM) → 가상 오디오 장치의 render endpoint
  → 연결된 capture endpoint → Windows 게임 / Discord 등의 마이크 입력
```

마이크 소리의 네트워크 전송과 Windows가 인식하는 마이크 장치 생성은 별개다. WASAPI loopback만으로는 가상 마이크가 생기지 않는다.

- 1단계: 역방향 트랙으로 PCM을 받아 레벨/테스트 파일(명시적 동의 시)에 출력.
- 2단계: 사용자가 설치한 가상 오디오 케이블과 연결하여 Windows 사운드 설정에서 capture endpoint 확인.
- 3단계: 게임, Discord, 녹음기에서 실제 인식 및 지연/잡음 검증.
- 4단계: 필요하면 서명된 자체 가상 오디오 드라이버 검토(SysVAD 참조). Rust 호스트와 드라이버 구현은 별도 문제다.

기본 마이크는 끄고 명시적으로 활성화한 세션만 수신한다. 사용자가 장치와 음소거를 제어하도록 하고 종료 시 스트림을 제거한다. 메아리/피드백을 줄이기 위해 게스트 이어폰, AEC 적용 여부, 호스트 loopback이 가상 케이블을 다시 캡처하지 않는지 검증한다.

## 6. 키보드 / 마우스 / 터치 / 게임패드

| 장치 | 게스트 | 호스트 |
|---|---|---|
| 키보드 | macOS 물리 키 코드 | Windows scan code, SendInput, modifier 관리 |
| 마우스 | 절대 좌표/상대 delta, 스크롤 | SendInput, 모니터 위치와 DPI 적용 |
| 터치 | iOS 확장 단계에서 제스처 및 터치 클릭 | 마우스 입력 변환 검토 |
| 게임패드 | 네이티브 컨트롤러 API | 가상 XInput/HID 장치 |
| 마이크 | macOS 마이크 캡처 및 권한 | 가상 오디오 장치 |

화면 절대 좌표는 실제 영상 콘텐츠 영역을 기준으로 0-65535로 정규화하고 letterbox 영역의 클릭을 제외한다. FPS 게임에서는 상대 입력을 사용한다. macOS에서 상대 마우스 모드와 시스템 단축키 충돌을 검증하고 창 포커스를 잃으면 입력을 해제한다. SendInput은 UIPI 및 운영체제 정책 제한이 있고 일부 게임의 Raw Input/anti-cheat에서 다르게 동작할 수 있다.

게임패드 MVP는 표준 ABXY, D-pad, 스틱, 트리거와 버튼 상태를 전송한다. 게스트 패드가 호스트의 진짜 컨트롤러처럼 보이려면 가상 장치 백엔드가 필요하다. ViGEmBus는 종료된 프로젝트이므로 장기 기본 의존성으로 채택하지 않는다. 제한된 로컬 실험 후보로만 평가하고 서명, 지원 상태, OS 호환성, 배포 라이선스를 확인한다. 지원되는 백엔드/드라이버 확보 실패 시 해당 기능을 미지원으로 표시한다. 진동, 자이로, 터치패드 및 특수 햅틱은 later scope이다.

입력 상태는 세션마다 추적한다. disconnect, 권한 변경, 포커스 손실, heartbeat timeout 시 눌린 키/버튼 해제 및 스틱 중립화. 게스트에서 포커스가 돌아올 때 전체 상태 동기화.

## 7. 네트워크/프로토콜 초안

제품 첫 버전은 포트 하나의 HTTPS/WSS 서비스 + ICE를 통해 협상되는 미디어 UDP 포트로 시작한다. 아래 포트는 예정값이며 방화벽 설치 정책은 구현 검증 후 확정한다.

| 용도 | 전송 | 접근 |
|---|---|---|
| GUI 관리 IPC | Windows Named Pipe (ACL 적용) | 호스트 로컬 사용자만 |
| 페어링, 시그널링 | TCP 8443 HTTPS/WSS | 허용 LAN 인터페이스 |
| WebRTC 미디어/데이터 | ICE UDP 후보 포트 (가능하면 지정 범위 예: 50000-50100) | 연결된 게스트 |
| 자동 검색 | mDNS UDP 5353 | 선택 기능, 공개 식별 정보만 |

포트 범위 지정은 선택한 전송 라이브러리 지원 여부를 확인 후 적용한다. 게스트에 호스트 관리 IPC/API를 노출하지 않는다.

### 연결 경로와 스트리밍 엔진의 경계

| 단계 | 연결 경로 | 검증 범위 |
|---|---|---|
| LAN | 호스트 LAN IP 직접 입력. LAN 검색은 후속 추가 | WAN 차단, 기기 승인, 영상·음성·입력, 연결 끊김과 재연결 |
| Tailscale | 호스트와 게스트 OS의 Tailscale 클라이언트로 연결하고 호스트의 Tailscale 주소 사용 | 서로 다른 네트워크의 실제 기기에서 직접/릴레이 경로, 접근 정책, 시그널링 및 ICE, 지연·손실·재연결 확인. LAN과의 성능 차이 기록 |
| 앱 내장 VPN 검토 | 기존 WireGuard 구현과 플랫폼 터널 API를 사용해 앱에서 연결 수명 주기 관리 검토 | 피어 등록과 폐기, 키 보호, 주소·라우팅, NAT/릴레이 필요성, 권한 및 macOS/iOS 배포 요건 검토 |

연결 경로 관리 모듈은 호스트의 접속 주소, 사용 가능한 로컬 주소·인터페이스, 경로 상태를 시그널링 및 WebRTC 모듈에 전달한다. 경로 변경이나 연결 복구가 발생하면 허용된 ICE 후보를 다시 수집하고, 필요에 따라 ICE 재협상 또는 세션 재연결을 수행한다. 전송 중단 시에는 기존 세션의 입력 해제 정책을 적용한다.

캡처·인코딩·오디오·입력 모듈은 기존 프레임 및 메시지 인터페이스를 사용한다. H.264/Opus, DataChannel 메시지, 페어링과 세션 권한은 연결 경로와 독립적으로 유지한다. 경로별로 시그널링과 ICE에 사용되는 인터페이스 및 방화벽 범위를 확인한다. 내장 VPN의 도입 여부는 Tailscale 검증 결과를 바탕으로 결정한다.

### HTTP/시그널링 예시 (제안)

| Method | Path | 기능 | 권한 |
|---|---|---|---|
| GET | /v1/info | 프로토콜 버전, 호스트 이름, 공개 ID | 공개 최소 정보 |
| POST | /v1/pair/request | 기기 페어링 요청 | 미등록 가능, rate limit |
| POST | /v1/pair/complete | 승인된 요청과 기기 공개키 소유 검증 | 일회성 challenge |
| POST | /v1/session | 품질/기능 협상, 단기 세션 발급 | 등록 기기 인증 |
| GET | /v1/signal | offer/answer/ICE 교환 (WebSocket) | 세션 인증 |
| DELETE | /v1/session/{id} | 연결 종료 | 세션 소유자 |

위 API는 계약 초안이다. 네이티브 게스트는 HTTPS에서 발급된 단회성 접속 권한을 시그널링 연결에 사용한다. 토큰을 URL/로그에 저장하지 않는다. JSON 시그널링 메시지에는 version, session_id, type, payload, request_id를 포함한다.

### DataChannel 정의

| 라벨 | 전송 정책 | 메시지 |
|---|---|---|
| control | reliable, ordered | KeyDown/Up, PointerButton, ResetInput, 설정 변경, 권한, 오류 |
| pointer | unordered, maxRetransmits=0 | 절대 위치/상대 움직임, 최신 상태 |
| gamepad | unordered, maxRetransmits=0 | 전체 패드 상태, seq |
| telemetry | partial reliability | 지연/프레임/손실 통계 |

상대 mouse delta는 패킷 손실로 이동량이 누락될 수 있으므로 coalescing/누적 카운터 복구 정책을 검토한다. 순서가 중요한 클릭·키 입력은 신뢰 채널로 보낸다. 신뢰 채널이 막혀도 watchdog이 입력을 해제할 수 있어야 한다. 게임패드 전체 상태는 정기 갱신으로 손실을 복구하며 버튼 순간 이벤트 누락 여부를 테스트한다.

초기는 JSON으로 디버깅하고 데이터 채널의 고빈도 입력을 고정 길이 바이너리 메시지로 전환한다.
- 예: {v:1,type:"pointer",seq:120,dx:3,dy:-2,mode:"relative"}
- 예: {v:1,type:"key",seq:121,code:"KeyW",down:true}
- 예: {v:1,type:"pad",seq:122,buttons:16,lx:1200,ly:-300,lt:0,rt:230}

호스트는 메시지 크기·범위·프로토콜 버전·권한·중복 여부를 검증한다. 전송 지연에는 기기 간 동기화되지 않은 벽시계를 사용하지 않는다. RTT는 왕복, 단방향 지연은 동기화된 시계 또는 외부 카메라로 측정한다.

### 연결 상태 머신

```mermaid
stateDiagram-v2
    [*] --> Disconnected
    Disconnected --> Pairing: new device
    Pairing --> Paired: host approves + device verified
    Pairing --> Disconnected: deny / expire
    Disconnected --> Paired: known device authenticates
    Paired --> Connecting: request session
    Connecting --> Streaming: ICE + DTLS + media ready
    Connecting --> Disconnected: timeout
    Streaming --> Reconnecting: transport loss
    Reconnecting --> Streaming: new transport / keyframe
    Reconnecting --> Disconnected: timeout
    Streaming --> Disconnected: stop / revoke
```

새 세션이 기존 세션의 제어권을 암묵적으로 빼앗지 못하도록 호스트 승인/정책을 적용한다. reconnect 진입 시에도 입력을 해제하며, 이전 세션 패킷을 거부한다.

## 8. 클라이언트 전략

macOS는 첫 네이티브 게스트다. 영상 재생 PoC는 Cargo의 `client-macos`로 실행한다. Rust가 `vifrost.local.toml`의 `[client].host_url`을 읽고, 루프백에서 제공하는 뷰어의 SDP 요청을 Windows 호스트의 `POST /offer`로 전달한다. 영상은 WebRTC로 수신하고 macOS 창에 내장된 WebKit에서 재생한다. 로컬 설정 파일은 Git에서 제외한다.

| 플랫폼 | 개발 순서 | 확인 항목 |
|---|---|---|
| macOS | 초기 게스트 | H.264/Opus 수신, 렌더 지연, 상대 마우스, 키보드 및 장치 권한 |
| iOS | macOS 게스트 개발 이후 | Swift/SwiftUI 후보, 터치·회전, 로컬 네트워크 권한, 오디오 세션·컨트롤러 및 마이크 |
| Android·Windows·웹 | 후순위 검토 | 필요성이 확인되면 별도 범위 정의 |

정식 앱의 UI와 미디어 백엔드는 지연 및 호환성 측정 후 결정한다. 필요하면 네이티브 WebRTC SDK나 VideoToolbox 직접 연결을 검토한다. 서버와 클라이언트의 메시지 계약은 `common`에서 공유하고, 디코딩과 입력은 플랫폼에 맞게 구현한다. LAN 발견과 장치 권한은 해당 Apple 기기에서 검증한다. 공개 설치 패키지, 공증, 스토어 배포는 후속 결정으로 둔다.

## 9. 보안 설계

LAN과 VPN 접속 여부에 관계없이 앱에서 기기를 승인하고 세션 권한을 검증한다. 같은 네트워크에 연결된 등록되지 않은 기기의 원격 제어 요청도 거부한다.

- 초기 페어링: 신뢰되는 호스트 TLS 인증 또는 네이티브 앱에서 호스트 키 지문 확인, 기기 공개키 등록, 사용자 승인 및 짧은 만료시간의 일회성 확인 코드. PIN 자체만으로 서버를 인증하지 않는다.
- 인증: 승인된 기기 키로 서명한 challenge를 검증하여 단기 세션 자격 발행. macOS 게스트는 Keychain을 사용하고 기기 폐기 동작을 검증한다.
- 전송: HTTPS/WSS 시그널링 및 WebRTC DTLS-SRTP. SDP의 키 지문 교환 또한 인증된 시그널링에 의존한다.
- 권한: view / keyboard_mouse / gamepad / microphone 권한을 분리. 초기에는 명시적으로 허용한 권한만 적용.
- 관리: 새 기기 승인, 연결 끊기, 기기 폐기, 즉시 권한 취소. 페어링 요청과 입력 메시지 rate limit. 원격 접속 UI에 공유 중 표시.
- 시스템: 관리자 권한 최소화, LAN 기본 방화벽 범위는 허용 LAN NIC로 제한하고, 외부망 검증 시 승인한 VPN 인터페이스의 접근 범위를 별도로 검증. 기본 WAN 노출, UPnP, 파일 전송 및 임의 원격 명령 제외.
- 저장: 장기 키는 DPAPI/Credential Manager 등 OS 보호 수단 이용. 영상/음성/키 입력 자체를 기본 녹화·로깅하지 않는다.
- 실패: 잠금/로그아웃, 데스크톱 전환 또는 UAC 보호 창 등에서 안전하게 세션 중지/복구 안내. 권한 우회 금지.

## 10. 관측 및 성능 검증

각 프레임에 내부 ID와 캡처/인코딩/송신 시각을 붙이고 큐 길이, 캡처 FPS, 인코딩 시간, 전송 상태를 집계한다. 네이티브 WebRTC 통계에서 framesDecoded, framesDropped, jitterBufferDelay, RTT, packetsLost 등 지원되는 필드를 수집한다. 원본 패킷/프레임 저장 없이 숫자만 기록한다.

예상 설계 지연 분해: 캡처 대기 + GPU 변환 + 인코딩 + 전송 + 지터 버퍼 + 디코딩 + 화면 표시. 측정 시각은 계층마다 다르므로 RTT를 단순히 전체 영상 지연으로 간주하지 않는다. 기준 실험 환경(유선 호스트, 동일 AP, GPU/OS/게스트 빌드/주사율, 해상도 및 비트레이트)을 기록하고 재현 테스트를 반복한다.

## 11. 기술 근거 및 참고 자료

공식 문서 및 프로젝트 문서 확인 기준일: 2026-12-22. 라이브러리 지원과 드라이버 배포 정책은 구현 시 재확인한다.

- Microsoft Desktop Duplication: https://learn.microsoft.com/en-us/windows-hardware/drivers/display/desktop-duplication-api
- windows-rs: https://github.com/microsoft/windows-rs/
- Media Foundation low latency: https://learn.microsoft.com/en-us/windows/win32/medfound/codecapi-avlowlatencymode
- NVIDIA Video Codec SDK: https://developer.nvidia.com/video-codec-sdk
- WASAPI loopback: https://learn.microsoft.com/en-us/windows/win32/coreaudio/loopback-recording
- SendInput: https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput
- SysVAD: https://learn.microsoft.com/en-us/windows-hardware/drivers/samples/audio-driver-samples
- ViGEmBus 종료 안내: https://github.com/nefarius/ViGEmBus
- webrtc-rs: https://docs.rs/webrtc/latest/webrtc/
- libdatachannel: https://github.com/paullouisageneau/libdatachannel
- Tauri Architecture: https://v2.tauri.app/concept/architecture/
- Apple Local Network Privacy: https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy
